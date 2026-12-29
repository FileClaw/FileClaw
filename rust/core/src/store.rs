use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufReader, ErrorKind};
mod conflicts;
pub use conflicts::ConflictScope;
mod journal;
use journal::{append, persist, replay};
use std::os::fd::OwnedFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use fileclaw_sftp::browser::SiteIdentity;
use fileclaw_sftp::transfer::{
    DestinationPolicy, FileStamp, JournalEvent, Recovery, TransferPaths, TreePlan,
};
use rustix::fs::{FlockOperation, Mode, OFlags};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const VERSION: u32 = 4;
/// The journal is folded into the snapshot after this many entries, or after as many
/// entries as there are jobs when that is more, so replaying it stays cheap.
const JOURNAL_ENTRIES: usize = 256;

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct Limits {
    pub transfers: i32,
    pub uploads: i32,
    pub downloads: i32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            transfers: 3,
            uploads: 0,
            downloads: 0,
        }
    }
}

impl Limits {
    pub const MAX: i32 = 10;
    pub fn validate(self) -> Result<()> {
        ensure!(
            (1..=Self::MAX).contains(&self.transfers),
            "Set the total transfer limit to a value from 1 to 10"
        );
        ensure!(
            [self.uploads, self.downloads]
                .iter()
                .all(|value| (0..=Self::MAX).contains(value)),
            "Set each direction's limit to a value from 0 (no limit) to 10"
        );
        Ok(())
    }

    /// Whether another transfer in a direction may start while `running` are active there.
    /// Zero means the direction has no limit of its own.
    pub fn allows(limit: i32, running: usize) -> bool {
        limit == 0 || running < limit as usize
    }
}

/// How much a transfer may exceed the speed limit after idling: the bucket holds 1, 2 or
/// 5 seconds of transfer.
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Burst {
    #[default]
    Normal,
    High,
    VeryHigh,
}

impl Burst {
    pub fn from_index(index: i32) -> Result<Self> {
        match index {
            0 => Ok(Self::Normal),
            1 => Ok(Self::High),
            2 => Ok(Self::VeryHigh),
            _ => anyhow::bail!("Unknown burst tolerance"),
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn duration(self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Self::Normal => 1,
            Self::High => 2,
            Self::VeryHigh => 5,
        })
    }
}

/// Speed limits in KiB/s, the downloaded-name filter and preallocation.
#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct TransferOptions {
    pub speed_limits: bool,
    pub download_kib: u32,
    pub upload_kib: u32,
    pub burst: Burst,
    pub replacement: char,
    pub preallocate: bool,
}

/// Up to 1 GiB/s.
pub const MAX_SPEED_KIB: u32 = 1024 * 1024;

impl Default for TransferOptions {
    fn default() -> Self {
        Self {
            speed_limits: false,
            download_kib: 1000,
            upload_kib: 100,
            burst: Burst::Normal,
            replacement: '_',
            preallocate: false,
        }
    }
}

impl TransferOptions {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [self.download_kib, self.upload_kib]
                .iter()
                .all(|value| (1..=MAX_SPEED_KIB).contains(value)),
            "Set each speed limit to a value from 1 to {MAX_SPEED_KIB} KiB/s"
        );
        ensure!(
            fileclaw_sftp::local_names::valid_replacement(self.replacement),
            "The replacement cannot itself be a character that is replaced"
        );
        Ok(())
    }

    /// Bytes per second for one direction, or 0 without a limit.
    pub fn rate(&self, download: bool) -> u64 {
        if !self.speed_limits {
            return 0;
        }
        u64::from(if download {
            self.download_kib
        } else {
            self.upload_kib
        }) * 1024
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum ConflictAction {
    #[default]
    Ask,
    Overwrite,
    /// Overwrite when the source is newer than the destination, otherwise skip.
    OverwriteIfNewer,
    /// Overwrite when the sizes differ, otherwise skip.
    OverwriteIfSizeDiffers,
    /// Overwrite when the sizes differ or the source is newer, otherwise skip.
    OverwriteIfSizeDiffersOrNewer,
    Rename,
    Skip,
}

impl ConflictAction {
    pub fn from_key(key: &str) -> Result<Self> {
        match key {
            "ask" => Ok(Self::Ask),
            "replace" => Ok(Self::Overwrite),
            "newer" => Ok(Self::OverwriteIfNewer),
            "size" => Ok(Self::OverwriteIfSizeDiffers),
            "size_or_newer" => Ok(Self::OverwriteIfSizeDiffersOrNewer),
            "rename" => Ok(Self::Rename),
            "skip" => Ok(Self::Skip),
            _ => anyhow::bail!("Invalid file exists action"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Overwrite => "replace",
            Self::OverwriteIfNewer => "newer",
            Self::OverwriteIfSizeDiffers => "size",
            Self::OverwriteIfSizeDiffersOrNewer => "size_or_newer",
            Self::Rename => "rename",
            Self::Skip => "skip",
        }
    }

    /// Whether an overwrite action applies to `source` and `target`: Some(true) to
    /// overwrite, Some(false) to skip, None when the stamps cannot tell.
    pub fn overwrites(self, source: FileStamp, target: FileStamp) -> Option<bool> {
        let newer = source
            .modified
            .zip(target.modified)
            .map(|(source, target)| source > target);
        let differs = source
            .size
            .zip(target.size)
            .map(|(source, target)| source != target);
        match self {
            Self::Overwrite => Some(true),
            Self::OverwriteIfNewer => newer,
            Self::OverwriteIfSizeDiffers => differs,
            Self::OverwriteIfSizeDiffersOrNewer => match (differs, newer) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            },
            Self::Ask | Self::Rename | Self::Skip => None,
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub struct ConflictDefaults {
    pub uploads: ConflictAction,
    pub downloads: ConflictAction,
}

#[derive(Clone, PartialEq, Default, Deserialize, Serialize)]
pub struct ConflictHandling {
    #[serde(skip)]
    pub edit_digest: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_session: Option<Uuid>,
    pub batch: Option<Uuid>,
    pub action: ConflictAction,
    /// Only persistent rules survive a failed attempt. Old records default to Ask.
    #[serde(default)]
    pub(crate) retry_action: ConflictAction,
    rename_base: Option<TransferPaths>,
    rename_index: u32,
}

impl ConflictHandling {
    pub fn set_rule(&mut self, action: ConflictAction) {
        self.action = action;
        self.retry_action = action;
    }

    pub fn new(batch: Uuid, action: ConflictAction) -> Self {
        Self {
            batch: Some(batch),
            action,
            retry_action: action,
            ..Self::default()
        }
    }
}

/// How soon a waiting transfer starts: a higher level first, then queue order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Lowest,
    Low,
    #[default]
    Normal,
    High,
    Highest,
}

impl Priority {
    pub const ALL: [Self; 5] = [
        Self::Lowest,
        Self::Low,
        Self::Normal,
        Self::High,
        Self::Highest,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Lowest => "lowest",
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Highest => "highest",
        }
    }

    pub fn from_key(key: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|level| level.key() == key)
            .with_context(|| format!("Invalid priority {key}"))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lowest => "Lowest",
            Self::Low => "Low",
            Self::Normal => "Normal",
            Self::High => "High",
            Self::Highest => "Highest",
        }
    }
}

impl Serialize for Priority {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

/// Reads a level, or the true/false of queues saved when there were only High and Normal.
impl<'de> Deserialize<'de> for Priority {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            High(bool),
            Level(String),
        }
        match Saved::deserialize(deserializer)? {
            Saved::High(true) => Ok(Self::High),
            Saved::High(false) => Ok(Self::Normal),
            Saved::Level(key) => Self::from_key(&key).map_err(serde::de::Error::custom),
        }
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct Job {
    pub id: Uuid,
    pub site: SiteIdentity,
    pub paths: TransferPaths,
    pub size: Option<u64>,
    pub priority: Priority,
    pub policy: DestinationPolicy,
    pub state: State,
    #[serde(default)]
    pub kind: JobKind,
    #[serde(default)]
    pub conflict: ConflictHandling,
    #[serde(default)]
    pub retained_partials: Vec<Vec<u8>>,
    #[serde(default)]
    pub resume: Option<Recovery>,
}

impl Job {
    fn is_temporary_edit(&self) -> bool {
        if self.conflict.edit_session.is_some() {
            return true;
        }
        // Older queues did not store an edit ID. Do not treat every batchless
        // legacy job as temporary.
        let local = match &self.paths {
            TransferPaths::Upload { local, .. } | TransferPaths::Download { local, .. } => local,
        };
        self.conflict.batch.is_none()
            && local.parent().is_some_and(|dir| {
                dir.file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(|v| Uuid::parse_str(v).is_ok())
                    && dir
                        .parent()
                        .and_then(Path::file_name)
                        .is_some_and(|v| v.as_encoded_bytes().starts_with(b"fileclaw-edit-"))
            })
    }

    pub fn accepts_batch_action(&self) -> bool {
        (!self.kind.is_directory() || matches!(self.kind, JobKind::Folder))
            && matches!(
                self.state,
                State::Waiting | State::Active(_) | State::Conflict { .. }
            )
    }

    /// Applies the conflict action to a destination that exists. `source` and `target`
    /// decide the conditional overwrites; when they cannot, the user is asked.
    fn apply_rule(&mut self, replace: bool, source: FileStamp, target: FileStamp) -> Result<()> {
        self.state = State::Conflict {
            replace,
            source,
            target,
        };
        match self.conflict.action {
            ConflictAction::Ask => {}
            ConflictAction::Skip => self.state = State::Skipped,
            action @ (ConflictAction::Overwrite
            | ConflictAction::OverwriteIfNewer
            | ConflictAction::OverwriteIfSizeDiffers
            | ConflictAction::OverwriteIfSizeDiffersOrNewer) => {
                match action.overwrites(source, target) {
                    Some(true) if replace => {
                        self.policy = if action == ConflictAction::Overwrite {
                            DestinationPolicy::Replace
                        } else {
                            DestinationPolicy::IfUnchanged { source, target }
                        };
                        self.state = State::Waiting;
                    }
                    Some(false) => self.state = State::Skipped,
                    // The server cannot replace it, or the stamps cannot tell: ask.
                    _ => {}
                }
            }
            ConflictAction::Rename => {
                if self.conflict.rename_index >= 9_999 {
                    return Ok(());
                }
                let base = self
                    .conflict
                    .rename_base
                    .get_or_insert_with(|| self.paths.clone());
                self.conflict.rename_index += 1;
                self.paths = base.numbered_destination(self.conflict.rename_index)?;
                self.policy = DestinationPolicy::KeepExisting;
                self.state = State::Waiting;
            }
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Default, Deserialize, Serialize)]
pub enum JobKind {
    #[default]
    File,
    Folder,
    Member {
        folder: Uuid,
        root: TransferPaths,
        directory: bool,
    },
}

impl JobKind {
    pub fn parent(&self) -> Option<Uuid> {
        match self {
            Self::Member { folder, .. } => Some(*folder),
            _ => None,
        }
    }

    pub fn is_directory(&self) -> bool {
        matches!(
            self,
            Self::Folder
                | Self::Member {
                    directory: true,
                    ..
                }
        )
    }
}

#[derive(Clone, PartialEq, Default, Deserialize, Serialize)]
pub struct Attempt {
    partial: Option<Vec<u8>>,
    publishing: bool,
    #[serde(default)]
    checkpoint: Option<Recovery>,
}

impl Attempt {
    /// How many bytes the last checkpoint covers.
    pub fn saved_bytes(&self) -> u64 {
        self.checkpoint.as_ref().map_or(0, |saved| saved.offset)
    }

    pub fn from_checkpoint(checkpoint: Option<Recovery>) -> Self {
        Self {
            partial: checkpoint.as_ref().map(|saved| saved.partial.clone()),
            checkpoint,
            publishing: false,
        }
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub enum State {
    Waiting,
    Active(Attempt),
    Expanded {
        skipped: usize,
    },
    Succeeded {
        bytes: u64,
    },
    Failed(String),
    Cancelled,
    Skipped,
    Conflict {
        replace: bool,
        /// The source and the existing destination when the conflict arose.
        #[serde(default)]
        source: FileStamp,
        #[serde(default)]
        target: FileStamp,
    },
    Interrupted {
        partial: Option<Vec<u8>>,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        checkpoint: Option<Recovery>,
    },
    Uncertain {
        reason: String,
        partial: Option<Vec<u8>>,
    },
}

impl State {
    pub fn partial(&self) -> Option<&[u8]> {
        match self {
            Self::Interrupted { partial, .. } | Self::Uncertain { partial, .. } => {
                partial.as_deref()
            }
            _ => None,
        }
    }

    pub fn restartable(&self) -> bool {
        matches!(
            self,
            Self::Failed(_) | Self::Cancelled | Self::Interrupted { .. }
        )
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct QueueFile {
    version: u32,
    jobs: Vec<Job>,
    #[serde(default)]
    limits: Limits,
    #[serde(default)]
    conflict_defaults: ConflictDefaults,
    #[serde(default)]
    options: TransferOptions,
    /// Matches the first line of the journal that continues this snapshot. A journal with
    /// another generation predates the snapshot and is ignored.
    #[serde(default)]
    generation: u64,
}

/// One line of queue.journal. Changes to single jobs are appended there instead of
/// rewriting the whole queue, which costs time in proportion to the queue for every
/// step of every transfer.
#[derive(Deserialize, Serialize)]
enum Entry {
    Generation(u64),
    Put(Box<Job>),
    Settings(Limits, ConflictDefaults),
    Options(TransferOptions),
    Remove(Vec<Uuid>),
    /// A folder job and the member jobs its scan found, inserted right after it.
    Expand(Box<Job>, Vec<Job>),
}

impl Entry {
    fn apply(self, file: &mut QueueFile, index: &JobIndex) -> Result<()> {
        match self {
            Self::Generation(_) => anyhow::bail!("Unexpected journal generation"),
            Self::Settings(limits, defaults) => {
                limits.validate()?;
                file.limits = limits;
                file.conflict_defaults = defaults;
            }
            Self::Options(options) => {
                options.validate()?;
                file.options = options;
            }
            Self::Put(job) => {
                let position = *index
                    .positions
                    .get(&job.id)
                    .context("A journal entry changes a job the queue does not have")?;
                file.jobs[position] = *job;
            }
            Self::Expand(folder, members) => {
                let position = *index
                    .positions
                    .get(&folder.id)
                    .context("A journal entry expands a job the queue does not have")?;
                file.jobs[position] = *folder;
                file.jobs.splice(position + 1..position + 1, members);
            }
            Self::Remove(ids) => {
                let ids: HashSet<_> = ids.into_iter().collect();
                file.jobs.retain(|job| !ids.contains(&job.id));
            }
        }
        Ok(())
    }
    /// How many jobs the entry writes, so the journal is compacted once it holds about
    /// as much as the queue itself.
    fn size(&self) -> usize {
        match self {
            Self::Expand(_, members) => 1 + members.len(),
            _ => 1,
        }
    }
}

mod index;
pub use index::IndexedJobs;
use index::JobIndex;

struct Snapshot {
    index: Arc<JobIndex>,
    file: Arc<QueueFile>,
    write_failed: bool,
    /// Open for appending, or None until the next snapshot starts a journal.
    journal: Option<File>,
    journal_entries: usize,
}

/// Holds the lock that keeps two instances from sharing a queue.
struct QueueLock(OwnedFd);

impl QueueLock {
    fn acquire(directory: &Path) -> Result<Self> {
        let file = rustix::fs::open(
            directory.join("queue.lock"),
            OFlags::CREATE | OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::RUSR | Mode::WUSR,
        )
        .context("Opening the transfer queue lock")?;
        rustix::fs::flock(&file, FlockOperation::NonBlockingLockExclusive).context(
            "Locking the transfer queue. Close the other instance and reopen this window",
        )?;
        Ok(Self(file))
    }
}

impl Drop for QueueLock {
    /// Closing the file is not enough: a child process being started holds a copy of
    /// it until its exec, and the lock lasts until every copy is closed.
    fn drop(&mut self) {
        let _ = rustix::fs::flock(&self.0, FlockOperation::Unlock);
    }
}

pub struct Store {
    directory: PathBuf,
    _lock: QueueLock,
    writer: Mutex<()>,
    snapshot: Mutex<Snapshot>,
}

impl Store {
    pub fn open(directory: PathBuf) -> Result<Self> {
        ensure!(
            directory.is_absolute(),
            "The queue data directory must be absolute"
        );
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .context("Creating the queue data directory")?;
        let lock = QueueLock::acquire(&directory)?;

        let mut file = match File::open(directory.join("queue.json")) {
            Ok(file) => serde_json::from_reader(BufReader::new(file))
                .context("Reading the transfer queue")?,
            Err(error) if error.kind() == ErrorKind::NotFound => QueueFile {
                version: VERSION,
                jobs: Vec::new(),
                limits: Limits::default(),
                conflict_defaults: ConflictDefaults::default(),
                options: TransferOptions::default(),
                generation: 0,
            },
            Err(error) => return Err(error).context("Opening the transfer queue"),
        };
        ensure!(
            (1..=VERSION).contains(&file.version),
            "Unsupported transfer queue version {}",
            file.version
        );
        file.limits.validate().context("Reading transfer limits")?;
        if !fileclaw_sftp::local_names::valid_replacement(file.options.replacement) {
            file.options.replacement = '_';
        }
        let replayed = match File::open(directory.join("queue.journal")) {
            Ok(journal) => {
                replay(&mut file, journal).context("Reading the transfer queue journal")?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => return Err(error).context("Opening the transfer queue journal"),
        };
        let mut ids = HashSet::new();
        let mut recovered = file.version != VERSION || replayed;
        file.version = VERSION;
        for job in &mut file.jobs {
            ensure!(ids.insert(job.id), "Duplicate transfer job {}", job.id);
            if let State::Active(attempt) = &mut job.state {
                let partial = attempt.partial.take();
                job.state = if attempt.publishing {
                    State::Uncertain {
                        reason: "The transfer was interrupted while finalizing the destination file. Check the destination before transferring it again.".into(),
                        partial,
                    }
                } else {
                    State::Interrupted {
                        partial,
                        reason: None,
                        checkpoint: attempt.checkpoint.take(),
                    }
                };
                job.resume = None;
                recovered = true;
            }
            // The editor registry and temporary directory belong to the previous
            // process. Preserve publication uncertainty and all partial paths.
            if job.is_temporary_edit()
                && (job.state.restartable()
                    || matches!(job.state, State::Waiting | State::Conflict { .. }))
            {
                job.state = State::Uncertain {
                    reason: "Editing session ended. Reopen the remote file before editing again."
                        .into(),
                    partial: job
                        .state
                        .partial()
                        .map(<[u8]>::to_vec)
                        .or_else(|| job.resume.as_ref().map(|saved| saved.partial.clone())),
                };
                job.resume = None;
                recovered = true;
            }
        }
        let mut journal = None;
        if recovered {
            file.generation = file.generation.wrapping_add(1);
            journal =
                Some(persist(&directory, &file).context("Updating the recovered transfer queue")?);
        }
        Ok(Self {
            directory,
            _lock: lock,
            writer: Mutex::new(()),
            snapshot: Mutex::new(Snapshot {
                index: Arc::new(JobIndex::build(&file.jobs)),
                file: Arc::new(file),
                write_failed: false,
                journal,
                journal_entries: 0,
            }),
        })
    }

    pub fn jobs(&self) -> Vec<Job> {
        self.with_jobs(|jobs| jobs.to_vec())
    }

    /// Keep a consistent view without holding the publication lock during reads.
    pub fn with_jobs<T>(&self, read: impl FnOnce(&[Job]) -> T) -> T {
        let file = self
            .snapshot
            .lock()
            .expect("queue lock poisoned")
            .file
            .clone();
        read(&file.jobs)
    }

    /// The rows and their indexes must always come from the same commit.
    pub fn with_index<T>(&self, read: impl FnOnce(IndexedJobs<'_>) -> T) -> T {
        let snapshot = self.snapshot.lock().expect("queue lock poisoned");
        let (file, index) = (snapshot.file.clone(), snapshot.index.clone());
        drop(snapshot);
        read(index.view(&file.jobs))
    }

    /// A copy of one job, without copying the queue.
    pub fn job(&self, id: Uuid) -> Option<Job> {
        let snapshot = self.snapshot.lock().expect("queue lock poisoned");
        Some(snapshot.file.jobs[*snapshot.index.positions.get(&id)?].clone())
    }
    /// Each site contributes its first eligible job. Preserve global priority and FIFO.
    pub fn first_waiting<'a, T>(
        &self,
        sites: impl Iterator<Item = &'a SiteIdentity>,
        only: Option<&HashSet<Uuid>>,
        mut select: impl FnMut(&Job) -> Option<T>,
    ) -> Option<T> {
        let snapshot = self.snapshot.lock().expect("queue lock poisoned");
        let (file, index) = (snapshot.file.clone(), snapshot.index.clone());
        drop(snapshot);
        if let Some(ids) = only {
            return ids
                .iter()
                .filter_map(|id| {
                    let i = *index.positions.get(id)?;
                    let row = &file.jobs[i];
                    if !matches!(row.state, State::Waiting) {
                        return None;
                    }
                    select(row).map(|value| ((std::cmp::Reverse(row.priority), i), value))
                })
                .min_by_key(|(key, _)| *key)
                .map(|(_, value)| value);
        }
        sites
            .filter_map(|site| {
                index
                    .waiting
                    .get(site)?
                    .iter()
                    .find_map(|&key| select(&file.jobs[key.1]).map(|value| (key, value)))
            })
            .min_by_key(|(key, _)| *key)
            .map(|(_, value)| value)
    }

    pub fn write_failed(&self) -> bool {
        self.snapshot
            .lock()
            .expect("queue lock poisoned")
            .write_failed
    }

    pub fn limits(&self) -> Limits {
        self.snapshot
            .lock()
            .expect("queue lock poisoned")
            .file
            .limits
    }

    pub fn conflict_defaults(&self) -> ConflictDefaults {
        self.snapshot
            .lock()
            .expect("queue lock poisoned")
            .file
            .conflict_defaults
    }

    pub fn options(&self) -> TransferOptions {
        self.snapshot
            .lock()
            .expect("queue lock poisoned")
            .file
            .options
            .clone()
    }

    pub fn set_options(&self, options: TransferOptions) -> Result<()> {
        options.validate()?;
        let _writer = self.writer.lock().expect("queue writer poisoned");
        self.journal(self.writable()?, Entry::Options(options))
    }

    pub fn set_settings(&self, limits: Limits, conflict_defaults: ConflictDefaults) -> Result<()> {
        limits.validate()?;
        let _writer = self.writer.lock().expect("queue writer poisoned");
        self.journal(self.writable()?, Entry::Settings(limits, conflict_defaults))
    }

    pub fn edit(&self, edit: impl FnOnce(&mut Vec<Job>) -> Result<()>) -> Result<()> {
        self.update(|file| edit(&mut file.jobs))
    }

    fn update(&self, edit: impl FnOnce(&mut QueueFile) -> Result<()>) -> Result<()> {
        let _writer = self.writer.lock().expect("queue writer poisoned");
        let current = self.writable()?.file.clone();
        let mut file = (*current).clone();
        edit(&mut file)?;
        self.replace(file)
    }

    fn writable(&self) -> Result<std::sync::MutexGuard<'_, Snapshot>> {
        let snapshot = self.snapshot.lock().expect("queue lock poisoned");
        ensure!(
            !snapshot.write_failed,
            "Queue writes are disabled until the application is reopened"
        );
        Ok(snapshot)
    }

    /// Write `file` as a new snapshot with an empty journal.
    // The writer lock keeps the source stable while readers continue to use it.
    fn replace(&self, mut file: QueueFile) -> Result<()> {
        file.generation = file.generation.wrapping_add(1);
        let journal = persist(&self.directory, &file).inspect_err(|_| {
            self.snapshot
                .lock()
                .expect("queue lock poisoned")
                .write_failed = true;
        })?;
        self.publish(file, journal, 0);
        Ok(())
    }

    fn publish(&self, file: QueueFile, journal: File, journal_entries: usize) {
        let next = Snapshot {
            index: Arc::new(JobIndex::build(&file.jobs)),
            file: Arc::new(file),
            journal: Some(journal),
            journal_entries,
            write_failed: false,
        };
        let previous = std::mem::replace(
            &mut *self.snapshot.lock().expect("queue lock poisoned"),
            next,
        );
        drop(previous);
    }

    /// Record `entry` in the journal, then `apply` it. Falls back to a new snapshot when
    /// there is no journal yet or it has grown long.
    fn journal(
        &self,
        mut snapshot: std::sync::MutexGuard<'_, Snapshot>,
        entry: Entry,
    ) -> Result<()> {
        let limit = JOURNAL_ENTRIES.max(snapshot.file.jobs.len());
        let settings = matches!(entry, Entry::Settings(..) | Entry::Options(_));
        if snapshot.journal_entries >= limit || (snapshot.journal.is_none() && !settings) {
            let (current, index) = (snapshot.file.clone(), snapshot.index.clone());
            drop(snapshot);
            let mut file = (*current).clone();
            entry.apply(&mut file, &index)?;
            return self.replace(file);
        }
        // Readers keep seeing the last acknowledged state while disk I/O runs.
        let existing = snapshot.journal.take();
        let generation = snapshot.file.generation;
        drop(snapshot);
        let result = (|| {
            let mut journal = match existing {
                Some(journal) => journal,
                None => journal::start(&self.directory, generation)?,
            };
            append(&mut journal, &entry)?;
            Ok::<_, anyhow::Error>(journal)
        })();
        let mut snapshot = self.writable()?;
        let journal = result.inspect_err(|_| snapshot.write_failed = true)?;
        let count = snapshot.journal_entries + entry.size();
        let Snapshot { file, index, .. } = &mut *snapshot;
        if settings && let Some(file) = Arc::get_mut(file) {
            entry.apply(file, index)?;
            snapshot.journal_entries = count;
            snapshot.journal = Some(journal);
            return Ok(());
        }
        // Preserve the cheap single-job path when nobody is reading this version.
        // New readers cannot acquire references until this lock is released.
        if Arc::strong_count(&snapshot.file) == 1
            && Arc::strong_count(&snapshot.index) == 1
            && let Entry::Put(job) = entry
        {
            let snapshot = &mut *snapshot;
            let file = Arc::get_mut(&mut snapshot.file).expect("exclusive queue writer");
            let index = Arc::get_mut(&mut snapshot.index).expect("exclusive index writer");
            let i = index.positions[&job.id];
            index.replace(i, &file.jobs[i], &job);
            file.jobs[i] = *job;
            snapshot.journal_entries = count;
            snapshot.journal = Some(journal);
        } else {
            let (current, index) = (snapshot.file.clone(), snapshot.index.clone());
            drop(snapshot);
            let mut file = (*current).clone();
            entry.apply(&mut file, &index)?;
            self.publish(file, journal, count);
        }
        Ok(())
    }

    pub fn change_job(&self, id: Uuid, edit: impl FnOnce(&mut Job) -> Result<()>) -> Result<()> {
        let _writer = self.writer.lock().expect("queue writer poisoned");
        let snapshot = self.writable()?;
        let index = snapshot
            .index
            .positions
            .get(&id)
            .copied()
            .context("The transfer is no longer available")?;
        let mut job = snapshot.file.jobs[index].clone();
        edit(&mut job)?;
        ensure!(job.id == id, "Cannot change a transfer identifier");

        self.journal(snapshot, Entry::Put(Box::new(job)))
    }

    /// Resolve removal against the current commit under the writer lock.
    pub fn remove_inactive(
        &self,
        select: impl FnOnce(IndexedJobs<'_>) -> HashSet<Uuid>,
    ) -> Result<()> {
        let _writer = self.writer.lock().expect("queue writer poisoned");
        let removed = self.with_index(|view| view.removable(select(view)));
        if removed.is_empty() {
            return Ok(());
        }
        self.journal(self.writable()?, Entry::Remove(removed))
    }

    pub fn remove_successful(&self, ids: HashSet<Uuid>) -> Result<()> {
        self.remove_inactive(|view| {
            ids.into_iter()
                .filter(|id| {
                    view.job(*id)
                        .is_some_and(|job| matches!(job.state, State::Succeeded { .. }))
                })
                .collect()
        })
    }

    pub fn record(&self, id: Uuid, event: JournalEvent) -> Result<()> {
        self.change_job(id, |job| {
            let State::Active(attempt) = &mut job.state else {
                anyhow::bail!("Cannot record a transfer that is not active");
            };
            match event {
                JournalEvent::PartialPlanned(path) => {
                    if attempt.partial.as_ref() != Some(&path) {
                        attempt.checkpoint = None;
                        job.resume = None;
                    }
                    attempt.partial = Some(path);
                }
                JournalEvent::Checkpoint(checkpoint) => {
                    ensure!(
                        attempt.partial.as_ref() == Some(&checkpoint.partial),
                        "The checkpoint location changed"
                    );
                    attempt.checkpoint = Some(checkpoint);
                }

                JournalEvent::Publishing => {
                    ensure!(
                        attempt.partial.is_some(),
                        "The transfer has no recorded partial"
                    );
                    attempt.publishing = true;
                }
            }
            Ok(())
        })
    }

    /// Put a running transfer back in the queue, to go on from its last checkpoint. That is
    /// the one it began with, `before`, if it moved to a new incomplete file and got no
    /// further. With `resume` false, or without any checkpoint, it starts again. The user's
    /// decisions about it stay in force. Returns the incomplete files it has no use for.
    pub fn queue_again(
        &self,
        id: Uuid,
        resume: bool,
        before: Option<Recovery>,
    ) -> Result<Vec<Vec<u8>>> {
        let mut left = Vec::new();
        self.change_job(id, |job| {
            let State::Active(attempt) = &mut job.state else {
                anyhow::bail!("Cannot repeat a transfer that is not active");
            };
            ensure!(
                !attempt.publishing,
                "Cannot repeat a transfer that may have finished"
            );
            left.extend(before.as_ref().map(|saved| saved.partial.clone()));
            left.extend(attempt.partial.take());
            left.dedup();
            job.resume = attempt.checkpoint.take().or(before).filter(|_| resume);
            if let Some(saved) = &job.resume {
                left.retain(|partial| *partial != saved.partial);
            }
            job.retained_partials.extend(left.clone());
            job.state = State::Waiting;
            Ok(())
        })?;
        Ok(left)
    }

    pub fn finish(&self, id: Uuid, state: State) -> Result<()> {
        self.finish_with_digest(id, state, None)
    }

    pub fn finish_with_digest(
        &self,
        id: Uuid,
        state: State,
        digest: Option<[u8; 32]>,
    ) -> Result<()> {
        self.change_job(id, |job| {
            job.conflict.edit_digest = digest;
            let State::Active(attempt) = &job.state else {
                anyhow::bail!("Cannot finish a transfer that is not active");
            };
            let resumed = job.resume.is_some();
            // A preflight conflict leaves the verified partial untouched.
            if attempt.publishing || !matches!(state, State::Conflict { .. }) {
                job.resume = None;
            }
            if resumed
                && matches!(state, State::Cancelled)
                && let Some(partial) = &attempt.partial
            {
                job.retained_partials.push(partial.clone());
            }
            if let State::Conflict {
                replace,
                source,
                target,
            } = state
            {
                // A conditional comparison expired while waiting or streaming.
                // Ask again instead of automatically overwriting the changed destination.
                if matches!(job.policy, DestinationPolicy::IfUnchanged { .. }) {
                    job.policy = DestinationPolicy::KeepExisting;
                    job.conflict.action = ConflictAction::Ask;
                }
                // A batch decision can arrive while a sibling is streaming.
                if let Err(error) = job.apply_rule(replace, source, target) {
                    job.state =
                        State::Failed(format!("Could not rename the destination · {error:#}"));
                }
                return Ok(());
            }
            job.state = match state {
                State::Failed(reason) if !attempt.publishing && attempt.checkpoint.is_some() => {
                    State::Interrupted {
                        reason: Some(reason),
                        partial: attempt.partial.clone(),
                        checkpoint: attempt.checkpoint.clone(),
                    }
                }
                State::Interrupted { reason, .. } => State::Interrupted {
                    reason,
                    partial: attempt.partial.clone(),
                    checkpoint: attempt.checkpoint.clone(),
                },
                State::Uncertain { reason, .. } => State::Uncertain {
                    reason,
                    partial: attempt.partial.clone(),
                },
                state => state,
            };
            Ok(())
        })
    }

    /// Mark the folder job `id` as scanned and queue `tree` after it. This is journalled
    /// like a change to one job, so many folders do not each rewrite a long queue.
    pub fn expand(&self, id: Uuid, tree: TreePlan) -> Result<()> {
        let _writer = self.writer.lock().expect("queue writer poisoned");
        let folder = self.job(id).context("The folder job is unavailable")?;
        ensure!(
            matches!(folder.kind, JobKind::Folder) && matches!(folder.state, State::Active(_)),
            "Only an active folder job can be expanded"
        );
        let children = tree
            .entries
            .into_iter()
            .map(|entry| Job {
                id: Uuid::new_v4(),
                site: folder.site.clone(),
                paths: entry.paths,
                size: entry.size,
                priority: folder.priority,
                policy: DestinationPolicy::KeepExisting,
                state: State::Waiting,
                retained_partials: Vec::new(),
                resume: None,
                conflict: folder.conflict.clone(),
                kind: JobKind::Member {
                    folder: id,
                    root: folder.paths.clone(),
                    directory: entry.directory,
                },
            })
            .collect::<Vec<_>>();
        let mut expanded = folder.clone();
        expanded.state = State::Expanded {
            skipped: tree.skipped,
        };

        self.journal(
            self.writable()?,
            Entry::Expand(Box::new(expanded), children),
        )
    }
}

impl Drop for Store {
    /// Fold the journal into the snapshot, so an older version that does not read the
    /// journal still sees every change.
    fn drop(&mut self) {
        let snapshot = self.snapshot.get_mut().expect("queue lock poisoned");
        if snapshot.journal_entries > 0 && !snapshot.write_failed {
            let mut file = (*snapshot.file).clone();
            file.generation = file.generation.wrapping_add(1);
            let _ = persist(&self.directory, &file);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::io::Write;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    use fileclaw_sftp::browser::RemotePath;
    use fileclaw_sftp::transfer::TreeEntry;

    use super::*;

    fn job(state: State) -> Job {
        Job {
            id: Uuid::new_v4(),
            site: serde_json::from_value(serde_json::json!({
                "endpoint": { "host": "127.0.0.1", "port": 40222, "user": "fixture" },
                "fingerprint": "SHA256:fixture-host-key"
            }))
            .unwrap(),
            paths: TransferPaths::Upload {
                local: PathBuf::from(OsString::from_vec(b"/local/source-\xff.bin".to_vec())),
                remote: RemotePath::from(b"/remote/destination-\xfe.bin".as_slice()),
            },
            size: Some(12),
            priority: Priority::High,
            policy: DestinationPolicy::KeepExisting,
            state,
            kind: JobKind::File,
            retained_partials: Vec::new(),
            resume: None,
            conflict: ConflictHandling::default(),
        }
    }

    #[test]
    fn legacy_edit_recovery_keeps_partial_and_leaves_regular_jobs_alone() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path().to_owned())?;
        let mut edit = job(State::Waiting);
        let TransferPaths::Upload { local, .. } = &mut edit.paths else {
            unreachable!()
        };
        *local = directory
            .path()
            .join("fileclaw-edit-abc")
            .join(Uuid::new_v4().to_string())
            .join("a");
        edit.resume = Some(Recovery {
            ranges: None,
            partial: b"old.part".to_vec(),
            offset: 10,
            prefix: [4; 32],
            source: [5; 32],
            size: 12,
            identity: None,
        });
        store.edit(|jobs| {
            jobs.extend([edit, job(State::Waiting)]);
            Ok(())
        })?;
        drop(store);
        let jobs = Store::open(directory.path().to_owned())?.jobs();
        assert_eq!(jobs[0].state.partial(), Some(b"old.part".as_slice()));
        assert!(jobs[0].resume.is_none() && !jobs[0].state.restartable());
        assert!(matches!(jobs[1].state, State::Waiting));
        Ok(())
    }

    #[test]
    fn a_lost_connection_queues_the_transfer_again_where_it_was() -> Result<()> {
        use std::slice::from_ref;
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path().to_owned())?;
        let partial = b"/remote/.fileclaw-attempt.part".to_vec();
        let checkpoint = Recovery {
            ranges: None,
            partial: partial.clone(),
            offset: 10,
            prefix: [4; 32],
            source: [5; 32],
            size: 12,
            identity: None,
        };
        let mut row = job(State::Active(Attempt::default()));
        row.policy = DestinationPolicy::Replace;
        let id = row.id;
        store.edit(|jobs| {
            jobs.push(row);
            Ok(())
        })?;
        let run = |store: &Store| {
            store.change_job(id, |job| {
                job.state = State::Active(Attempt::from_checkpoint(job.resume.clone()));
                Ok(())
            })
        };
        store.record(id, JournalEvent::PartialPlanned(partial.clone()))?;
        store.record(id, JournalEvent::Checkpoint(checkpoint.clone()))?;
        assert!(store.queue_again(id, true, None)?.is_empty());
        let row = store.job(id).unwrap();
        assert!(matches!(row.state, State::Waiting));
        assert!(row.resume == Some(checkpoint) && row.retained_partials.is_empty());
        assert!(
            row.policy == DestinationPolicy::Replace,
            "already agreed to"
        );

        // Cancelled while it waits: the incomplete file stays known.
        store.change_job(id, |job| {
            let mut cancelled = job.clone();
            cancelled.cancel_waiting();
            assert!(matches!(cancelled.state, State::Cancelled) && cancelled.resume.is_none());
            assert_eq!(cancelled.retained_partials.as_slice(), from_ref(&partial));
            Ok(())
        })?;

        // A parallel upload goes on in a new file. The old one is of use until that has a
        // checkpoint of its own.
        let before = store.job(id).unwrap().resume;
        let moved = b"/remote/.fileclaw-moved.part".to_vec();
        run(&store)?;
        store.record(id, JournalEvent::PartialPlanned(moved.clone()))?;
        let left = store.queue_again(id, true, before.clone())?;
        assert_eq!(left, from_ref(&moved));
        assert!(store.job(id).unwrap().resume == before);
        run(&store)?;
        store.record(id, JournalEvent::PartialPlanned(moved.clone()))?;
        let further = Recovery {
            partial: moved.clone(),
            offset: 11,
            ..before.clone().unwrap()
        };
        store.record(id, JournalEvent::Checkpoint(further.clone()))?;
        assert_eq!(store.queue_again(id, true, before)?, from_ref(&partial));
        assert!(store.job(id).unwrap().resume.as_ref() == Some(&further));

        // From the start, for example because the server refuses to go on.
        run(&store)?;
        let left = store.queue_again(id, false, Some(further))?;
        assert_eq!(left, from_ref(&moved));
        let row = store.job(id).unwrap();
        assert!(matches!(row.state, State::Waiting) && row.resume.is_none());
        assert_eq!(
            row.retained_partials,
            [moved.clone(), partial.clone(), moved]
        );

        // It may already have replaced the destination.
        run(&store)?;
        store.record(id, JournalEvent::PartialPlanned(partial))?;
        store.record(id, JournalEvent::Publishing)?;
        assert!(store.queue_again(id, true, None).is_err());
        assert!(matches!(store.job(id).unwrap().state, State::Active(_)));
        Ok(())
    }

    #[test]
    fn resumed_replacement_needs_new_consent_without_losing_checkpoint() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let checkpoint = Recovery {
            ranges: None,
            partial: b"/remote/.fileclaw-attempt.part".to_vec(),
            offset: 10,
            prefix: [4; 32],
            source: [5; 32],
            size: 12,
            identity: None,
        };
        let mut row = job(State::Interrupted {
            partial: Some(checkpoint.partial.clone()),
            checkpoint: Some(checkpoint.clone()),
            reason: None,
        });
        row.policy = DestinationPolicy::Replace;
        row.conflict.action = ConflictAction::Overwrite;
        row.resume_from_checkpoint().unwrap();
        let id = row.id;
        row.state = State::Active(Attempt::from_checkpoint(row.resume.clone()));
        store
            .edit(|jobs| {
                jobs.push(row);
                Ok(())
            })
            .unwrap();
        store
            .finish(
                id,
                State::Conflict {
                    replace: true,
                    source: FileStamp::default(),
                    target: FileStamp::default(),
                },
            )
            .unwrap();
        store
            .resolve_conflict(id, ConflictAction::Overwrite, "", false)
            .unwrap();
        let row = &store.jobs()[0];
        assert!(
            row.resume.as_ref() == Some(&checkpoint)
                && row.policy == DestinationPolicy::Replace
                && matches!(row.state, State::Waiting)
        );
    }
    #[test]
    fn replay_tracks_non_contiguous_ranges_and_abandoned_uploads() -> Result<()> {
        use fileclaw_sftp::transfer::{RangeMap, SourceIdentity};
        // A child exits without running Store::drop, so restart must use
        // the actual journal and cannot rely on a clean shutdown snapshot.
        const CHILD: &str = "FILECLAW_TEST_RANGE_JOURNAL";
        let Some(directory) = std::env::var_os(CHILD) else {
            for phase in ["planned", "checkpoint", "publishing", "upload", "fallback"] {
                let root = tempfile::tempdir()?;
                let status = std::process::Command::new(std::env::current_exe()?)
                    .args([
                        "--exact",
                        "store::tests::replay_tracks_non_contiguous_ranges_and_abandoned_uploads",
                    ])
                    .env(CHILD, root.path())
                    .env("FILECLAW_TEST_PHASE", phase)
                    .status()?;
                assert_eq!(status.code(), Some(42));
                let reopened = Store::open(root.path().to_owned())?;
                let jobs = reopened.jobs();
                match (&jobs[0].state, phase) {
                    (
                        State::Interrupted {
                            checkpoint: None,
                            partial: Some(path),
                            ..
                        },
                        "fallback",
                    ) => {
                        assert_eq!(path, b"/remote/fresh.part");
                        assert!(jobs[0].resume.is_none());
                    }
                    (
                        State::Interrupted {
                            checkpoint: Some(saved),
                            ..
                        },
                        "checkpoint" | "upload",
                    ) => {
                        let ranges = saved.ranges.as_ref().unwrap();
                        assert_eq!(ranges.completed, [(2 * 1024 * 1024, [9; 32])].into());
                        assert_eq!(saved.offset, 1024 * 1024);
                    }
                    (
                        State::Interrupted {
                            checkpoint: None, ..
                        },
                        "planned",
                    )
                    | (State::Uncertain { .. }, "publishing") => {}
                    _ => panic!("wrong recovery state after {phase}"),
                }
            }
            return Ok(());
        };
        let phase = std::env::var("FILECLAW_TEST_PHASE")?;
        let store = Store::open(directory.into())?;
        let mut row = job(State::Active(Attempt::default()));
        let upload = matches!(phase.as_str(), "upload" | "fallback");
        if !upload {
            row.paths = TransferPaths::Download {
                remote: "/remote/file".into(),
                local: "/local/file".into(),
            };
        }
        let id = row.id;
        store.edit(|jobs| {
            jobs.push(row);
            Ok(())
        })?;
        let size = 3 * 1024 * 1024;
        let checkpoint = Recovery {
            partial: format!(
                "/{}/.fileclaw-{}.part",
                if upload { "remote" } else { "local" },
                Uuid::new_v4()
            )
            .into_bytes(),
            offset: 1024 * 1024,
            prefix: [0; 32],
            source: [0; 32],
            size,
            identity: Some(SourceIdentity {
                size,
                modified: Some(10),
                local: upload.then_some((1, 42, 0, 10, 0)),
            }),
            ranges: Some(Box::new(RangeMap {
                version: 1,
                length: 1024 * 1024,
                device: 1,
                inode: 42,
                completed: [(2 * 1024 * 1024, [9; 32])].into(),
            })),
        };
        store.record(id, JournalEvent::PartialPlanned(checkpoint.partial.clone()))?;
        if phase != "planned" {
            store.record(id, JournalEvent::Checkpoint(checkpoint))?;
        }
        if phase == "fallback" {
            store.record(
                id,
                JournalEvent::PartialPlanned(b"/remote/fresh.part".to_vec()),
            )?;
        }
        if phase == "publishing" {
            store.record(id, JournalEvent::Publishing)?;
        }
        std::process::exit(42)
    }

    #[test]
    fn dropping_the_store_unlocks_a_queue_whose_lock_file_a_child_still_holds() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        // Shares the lock the way a forked child does before its exec.
        let inherited = store._lock.0.try_clone().unwrap();
        assert!(Store::open(directory.path().to_owned()).is_err());
        drop(store);

        let store = Store::open(directory.path().to_owned()).unwrap();
        drop(inherited);
        assert!(Store::open(directory.path().to_owned()).is_err());
        drop(store);
    }

    #[test]
    fn reopens_waiting_and_finished_jobs_and_distinguishes_the_crash_windows() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let waiting = job(State::Waiting);
        let streaming = job(State::Active(Attempt::default()));
        let publishing = job(State::Active(Attempt::default()));
        let finished = job(State::Active(Attempt::default()));
        let streaming_id = streaming.id;
        let publishing_id = publishing.id;
        let finished_id = finished.id;
        let queued_id = waiting.id;
        store
            .edit(|jobs| {
                jobs.extend([waiting, streaming, publishing, finished]);
                Ok(())
            })
            .unwrap();
        let partial = b"/remote/.fileclaw-attempt.part".to_vec();
        store
            .record(streaming_id, JournalEvent::PartialPlanned(partial.clone()))
            .unwrap();
        store
            .record(
                streaming_id,
                JournalEvent::Checkpoint(Recovery {
                    ranges: None,
                    partial: partial.clone(),
                    offset: 10,
                    prefix: [4; 32],
                    source: [5; 32],
                    size: 12,
                    identity: None,
                }),
            )
            .unwrap();
        assert!(
            store
                .record(publishing_id, JournalEvent::Publishing)
                .is_err()
        );
        store
            .record(publishing_id, JournalEvent::PartialPlanned(partial.clone()))
            .unwrap();
        store
            .record(publishing_id, JournalEvent::Publishing)
            .unwrap();
        store
            .finish(finished_id, State::Succeeded { bytes: 12 })
            .unwrap();
        assert!(Store::open(directory.path().to_owned()).is_err());
        drop(store);

        let store = Store::open(directory.path().to_owned()).unwrap();
        let jobs = store.jobs();
        assert_eq!(jobs[0].id, queued_id);
        assert!(jobs[0].priority == Priority::High && matches!(jobs[0].state, State::Waiting));
        let TransferPaths::Upload { local, remote } = &jobs[0].paths else {
            panic!("expected upload")
        };
        assert_eq!(local.as_os_str().as_bytes(), b"/local/source-\xff.bin");
        assert_eq!(remote.as_bytes(), b"/remote/destination-\xfe.bin");
        assert!(matches!(jobs[1].state, State::Interrupted { .. }) && jobs[1].state.restartable());
        assert_eq!(jobs[1].state.partial(), Some(partial.as_slice()));
        assert!(matches!(&jobs[1].state, State::Interrupted {
            checkpoint: Some(saved), ..
        } if saved.offset == 10 && saved.prefix == [4; 32] && saved.source == [5; 32]));
        assert!(matches!(jobs[2].state, State::Uncertain { .. }) && !jobs[2].state.restartable());
        assert_eq!(jobs[2].state.partial(), Some(partial.as_slice()));
        assert!(matches!(jobs[3].state, State::Succeeded { bytes: 12 }));
    }

    #[test]
    fn keeps_transfer_options_and_reads_files_without_them() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("queue.json"),
            r#"{"version":4,"jobs":[],"limits":{"transfers":2,"uploads":1,"downloads":1}}"#,
        )
        .unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let options = store.options();
        assert!(!options.speed_limits && !options.preallocate);
        assert_eq!(
            (
                options.download_kib,
                options.upload_kib,
                options.replacement
            ),
            (1000, 100, '_')
        );
        assert_eq!(store.limits().transfers, 2);

        let changed = TransferOptions {
            speed_limits: true,
            download_kib: 2048,
            upload_kib: 64,
            burst: Burst::VeryHigh,
            replacement: '-',
            preallocate: true,
        };
        assert!(
            store
                .set_options(TransferOptions {
                    replacement: ':',
                    ..changed.clone()
                })
                .is_err()
        );
        assert!(
            store
                .set_options(TransferOptions {
                    upload_kib: 0,
                    ..changed.clone()
                })
                .is_err()
        );
        store.set_options(changed).unwrap();
        drop(store);
        let reopened = Store::open(directory.path().to_owned()).unwrap().options();
        assert!(reopened.speed_limits && reopened.preallocate && reopened.burst == Burst::VeryHigh);
        assert_eq!(
            (
                reopened.download_kib,
                reopened.upload_kib,
                reopened.replacement
            ),
            (2048, 64, '-')
        );
        assert_eq!(reopened.rate(true), 2048 * 1024);
        assert_eq!(TransferOptions::default().rate(true), 0);
    }

    #[test]
    fn leaves_unreadable_or_unsupported_snapshots_in_place() {
        let directory = tempfile::tempdir().unwrap();
        let snapshot = directory.path().join("queue.json");
        for contents in [b"invalid JSON".as_slice(), br#"{"version":42,"jobs":[]}"#] {
            fs::write(&snapshot, contents).unwrap();
            assert!(Store::open(directory.path().to_owned()).is_err());
            assert_eq!(fs::read(&snapshot).unwrap(), contents);
        }
    }

    #[test]
    fn migrates_a_file_queue_without_changing_job_identity() {
        let directory = tempfile::tempdir().unwrap();
        let waiting = job(State::Waiting);
        let id = waiting.id;
        let mut old_job = serde_json::to_value(waiting).unwrap();
        old_job.as_object_mut().unwrap().remove("kind");
        let snapshot = directory.path().join("queue.json");
        fs::write(
            &snapshot,
            serde_json::to_vec(&serde_json::json!({ "version": 1, "jobs": [old_job] })).unwrap(),
        )
        .unwrap();

        let store = Store::open(directory.path().to_owned()).unwrap();
        let jobs = store.jobs();
        assert_eq!(jobs[0].id, id);
        assert!(matches!(jobs[0].kind, JobKind::File));
        let file: QueueFile = serde_json::from_slice(&fs::read(snapshot).unwrap()).unwrap();
        assert_eq!(file.version, VERSION);
    }

    fn stamp(size: u64, modified: i64) -> FileStamp {
        FileStamp {
            size: Some(size),
            modified: Some(modified),
        }
    }

    #[test]
    fn priorities_save_as_levels_and_read_the_old_flag() {
        for level in Priority::ALL {
            let saved = serde_json::to_string(&level).unwrap();
            assert_eq!(saved, format!("\"{}\"", level.key()));
            assert_eq!(serde_json::from_str::<Priority>(&saved).unwrap(), level);
        }
        assert_eq!(
            serde_json::from_str::<Priority>("true").unwrap(),
            Priority::High
        );
        assert_eq!(
            serde_json::from_str::<Priority>("false").unwrap(),
            Priority::Normal
        );
        assert!(serde_json::from_str::<Priority>("\"urgent\"").is_err());
        assert!(Priority::Lowest < Priority::Low && Priority::High < Priority::Highest);
    }

    #[test]
    fn conditional_overwrites_compare_size_and_time() {
        use ConflictAction::*;
        let same = stamp(10, 100);
        let newer = stamp(10, 200);
        let bigger = stamp(20, 100);
        let older_and_bigger = stamp(20, 50);
        let unknown = FileStamp::default();
        let cases = [
            (Overwrite, same, same, Some(true)),
            (OverwriteIfNewer, newer, same, Some(true)),
            (OverwriteIfNewer, same, newer, Some(false)),
            (OverwriteIfNewer, same, same, Some(false)),
            (OverwriteIfNewer, unknown, same, None),
            (OverwriteIfSizeDiffers, bigger, same, Some(true)),
            (OverwriteIfSizeDiffers, newer, same, Some(false)),
            (OverwriteIfSizeDiffers, same, unknown, None),
            (
                OverwriteIfSizeDiffersOrNewer,
                older_and_bigger,
                same,
                Some(true),
            ),
            (OverwriteIfSizeDiffersOrNewer, newer, same, Some(true)),
            (OverwriteIfSizeDiffersOrNewer, same, same, Some(false)),
            // A known difference decides even when the other comparison cannot be made.
            (
                OverwriteIfSizeDiffersOrNewer,
                FileStamp {
                    size: Some(20),
                    modified: None,
                },
                same,
                Some(true),
            ),
            (OverwriteIfSizeDiffersOrNewer, unknown, same, None),
            (Rename, newer, same, None),
        ];
        for (action, source, target, expected) in cases {
            assert_eq!(
                action.overwrites(source, target),
                expected,
                "{} {source:?} {target:?}",
                action.key()
            );
            assert_eq!(ConflictAction::from_key(action.key()).unwrap(), action);
        }
    }

    #[test]
    fn conditional_rules_overwrite_skip_or_ask() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let conflict = |source, target| {
            let mut job = job(State::Active(Attempt::default()));
            job.conflict = ConflictHandling::new(Uuid::new_v4(), ConflictAction::OverwriteIfNewer);
            (job, source, target)
        };
        let cases = [
            conflict(stamp(1, 200), stamp(1, 100)),
            conflict(stamp(1, 100), stamp(1, 200)),
            conflict(FileStamp::default(), stamp(1, 200)),
        ];
        let ids: Vec<_> = cases.iter().map(|(job, ..)| job.id).collect();
        store
            .edit(|jobs| {
                jobs.extend(cases.iter().map(|(job, ..)| job.clone()));
                Ok(())
            })
            .unwrap();
        for (id, (_, source, target)) in ids.iter().zip(cases) {
            store
                .finish(
                    *id,
                    State::Conflict {
                        replace: true,
                        source,
                        target,
                    },
                )
                .unwrap();
        }
        let jobs = store.jobs();
        assert!(matches!(jobs[0].state, State::Waiting));
        assert!(
            jobs[0].policy
                == DestinationPolicy::IfUnchanged {
                    source: stamp(1, 200),
                    target: stamp(1, 100)
                }
        );
        // Even if the source is still newer, a second change needs a fresh decision.
        store
            .change_job(ids[0], |job| {
                job.state = State::Active(Attempt::default());
                Ok(())
            })
            .unwrap();
        store
            .finish(
                ids[0],
                State::Conflict {
                    source: stamp(1, 200),
                    target: stamp(1, 150),
                    replace: true,
                },
            )
            .unwrap();
        assert!(matches!(store.jobs()[0].state, State::Conflict { .. }));
        assert!(matches!(jobs[1].state, State::Skipped));
        assert!(
            matches!(jobs[2].state, State::Conflict { .. }),
            "unknown times ask"
        );
    }

    #[test]
    fn readers_keep_the_acknowledged_snapshot_during_bulk_edits() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path().to_owned())?;
        store.edit(|jobs| {
            jobs.push(job(State::Waiting));
            assert!(store.snapshot.try_lock().unwrap().file.jobs.is_empty());
            Ok(())
        })?;
        assert_eq!(store.jobs().len(), 1);
        store.with_jobs(|rows| -> Result<()> {
            assert!(store.snapshot.try_lock().is_ok());
            store.change_job(rows[0].id, |job| {
                job.state = State::Cancelled;
                Ok(())
            })?;
            assert!(matches!(rows[0].state, State::Waiting));
            assert!(matches!(store.jobs()[0].state, State::Cancelled));
            Ok(())
        })?;
        store.remove_inactive(|jobs| {
            assert!(store.snapshot.try_lock().is_ok());
            HashSet::from([jobs.rows()[0].id])
        })?;
        assert!(store.jobs().is_empty());
        Ok(())
    }

    #[test]
    fn future_rule_preserves_selected_policy_and_leaves_existing_queue_unchanged() -> Result<()> {
        for action in [
            ConflictAction::Overwrite,
            ConflictAction::OverwriteIfNewer,
            ConflictAction::OverwriteIfSizeDiffers,
            ConflictAction::Rename,
        ] {
            let directory = tempfile::tempdir()?;
            let store = Store::open(directory.path().to_owned())?;
            let source = stamp(6, 200);
            let target = stamp(3, 100);
            let mut selected = job(State::Conflict {
                replace: true,
                source,
                target,
            });
            selected.conflict = ConflictHandling::new(Uuid::new_v4(), ConflictAction::Ask);
            let id = selected.id;
            let mut other = job(State::Waiting);
            other.conflict = ConflictHandling::new(Uuid::new_v4(), ConflictAction::Ask);
            store.edit(|jobs| {
                jobs.extend([selected, other]);
                Ok(())
            })?;
            let before = store.snapshot.lock().unwrap().file.generation;
            store.resolve_with_rule(id, action, ConflictScope::Future)?;
            assert_eq!(store.snapshot.lock().unwrap().file.generation, before + 1);
            drop(store);
            let store = Store::open(directory.path().to_owned())?;
            let row = store.job(id).unwrap();
            assert!(matches!(row.state, State::Waiting));
            match action {
                ConflictAction::Overwrite => assert!(row.policy == DestinationPolicy::Replace),
                ConflictAction::Rename => assert_eq!(row.conflict.rename_index, 1),
                _ => assert!(row.policy == DestinationPolicy::IfUnchanged { source, target }),
            }
            assert_eq!(store.jobs()[1].conflict.action, ConflictAction::Ask);
            let defaults = store.conflict_defaults();
            assert!(defaults.uploads == action && defaults.downloads == action);
        }
        Ok(())
    }

    #[test]
    fn queue_and_future_rules_are_independent_and_cover_both_directions() -> Result<()> {
        for scope in [
            ConflictScope::Queue,
            ConflictScope::Future,
            ConflictScope::QueueAndFuture,
        ] {
            let directory = tempfile::tempdir()?;
            let store = Store::open(directory.path().to_owned())?;
            let mut selected = job(State::Conflict {
                replace: true,
                source: stamp(1, 100),
                target: stamp(1, 200),
            });
            selected.conflict = ConflictHandling::new(Uuid::new_v4(), ConflictAction::Ask);
            let mut upload = job(State::Waiting);
            upload.conflict = selected.conflict.clone();
            let mut download = job(State::Waiting);
            download.conflict = selected.conflict.clone();
            download.paths = TransferPaths::Download {
                remote: RemotePath::from("/remote/file"),
                local: "/local/file".into(),
            };
            let id = selected.id;
            store.edit(|jobs| {
                jobs.extend([selected, upload, download]);
                Ok(())
            })?;
            store.resolve_with_rule(id, ConflictAction::Skip, scope)?;
            let jobs = store.jobs();
            let defaults = store.conflict_defaults();
            let future = scope != ConflictScope::Queue;
            let queue = scope != ConflictScope::Future;
            assert!(matches!(jobs[0].state, State::Skipped));
            let action = |applies| {
                if applies {
                    ConflictAction::Skip
                } else {
                    ConflictAction::Ask
                }
            };
            assert_eq!(jobs[1].conflict.action, action(queue));
            assert_eq!(jobs[2].conflict.action, action(queue));
            assert_eq!(defaults.uploads, action(future));
            assert_eq!(defaults.downloads, action(future));
        }
        Ok(())
    }

    #[test]
    fn failed_rule_write_keeps_previous_queue_and_defaults() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("queue");
        let store = Store::open(path.clone())?;
        let mut selected = job(State::Conflict {
            replace: true,
            source: stamp(1, 1),
            target: stamp(2, 2),
        });
        selected.conflict = ConflictHandling::new(Uuid::new_v4(), ConflictAction::Ask);
        let id = selected.id;
        let mut other = job(State::Waiting);
        other.conflict = ConflictHandling::new(Uuid::new_v4(), ConflictAction::Ask);
        store.edit(|jobs| {
            jobs.extend([selected, other]);
            Ok(())
        })?;
        let saved = directory.path().join("saved");
        fs::rename(&path, &saved)?;
        fs::write(&path, b"block snapshot creation")?;
        assert!(
            store
                .resolve_with_rule(id, ConflictAction::Overwrite, ConflictScope::Future,)
                .is_err()
        );
        let unchanged = |store: &Store| {
            assert!(matches!(
                store.job(id).unwrap().state,
                State::Conflict { .. }
            ));
            assert!(store.jobs()[1].conflict.action == ConflictAction::Ask);
            assert!(store.conflict_defaults().uploads == ConflictAction::Ask);
        };
        unchanged(&store);
        drop(store);
        unchanged(&Store::open(saved)?);
        Ok(())
    }

    #[test]
    fn queue_rule_resolves_pending_upload_and_download_conflicts() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let batch = Uuid::new_v4();
        let conflicted = || {
            let mut job = job(State::Conflict {
                replace: true,
                source: stamp(1, 100),
                target: stamp(1, 200),
            });
            job.conflict = ConflictHandling::new(batch, ConflictAction::Ask);
            job
        };
        let mut waiting = job(State::Waiting);
        waiting.conflict = ConflictHandling::new(batch, ConflictAction::Ask);
        let mut download = conflicted();
        download.paths = TransferPaths::Download {
            remote: RemotePath::from(b"/remote/file".as_slice()),
            local: PathBuf::from("/local/file"),
        };
        let jobs = [conflicted(), waiting, download];
        store
            .edit(|queue| {
                queue.extend(jobs.iter().cloned());
                Ok(())
            })
            .unwrap();
        store
            .resolve_with_rule(
                jobs[0].id,
                ConflictAction::OverwriteIfNewer,
                ConflictScope::Queue,
            )
            .unwrap();
        let jobs = store.jobs();
        assert_eq!(store.conflict_defaults().uploads, ConflictAction::Ask);
        assert_eq!(store.conflict_defaults().downloads, ConflictAction::Ask);
        // The source is older, so the upload conflict is skipped.
        assert!(matches!(jobs[0].state, State::Skipped));
        assert!(jobs[1].conflict.action == ConflictAction::OverwriteIfNewer);
        assert!(matches!(jobs[2].state, State::Skipped));
        assert_eq!(jobs[2].conflict.action, ConflictAction::OverwriteIfNewer);
        assert!(
            store
                .resolve_with_rule(jobs[2].id, ConflictAction::Ask, ConflictScope::Queue,)
                .is_err()
        );
    }

    #[test]
    fn applies_a_batch_choice_to_existing_and_future_conflicts_only_in_that_batch() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let batch = Uuid::new_v4();
        let mut current = job(State::Conflict {
            replace: true,
            source: FileStamp::default(),
            target: FileStamp::default(),
        });
        let mut already_conflicted = job(State::Conflict {
            replace: false,
            source: FileStamp::default(),
            target: FileStamp::default(),
        });
        let mut streaming = job(State::Active(Attempt::default()));
        let mut unrelated = job(State::Conflict {
            replace: true,
            source: FileStamp::default(),
            target: FileStamp::default(),
        });
        for job in [&mut current, &mut already_conflicted, &mut streaming] {
            job.conflict = ConflictHandling::new(batch, ConflictAction::Ask);
        }
        unrelated.conflict = ConflictHandling::new(Uuid::new_v4(), ConflictAction::Ask);
        let id = current.id;
        let streaming_id = streaming.id;
        store
            .edit(|jobs| {
                jobs.extend([current, already_conflicted, streaming, unrelated]);
                Ok(())
            })
            .unwrap();
        store
            .resolve_conflict(id, ConflictAction::Rename, "chosen.bin", true)
            .unwrap();
        store
            .finish(
                streaming_id,
                State::Conflict {
                    replace: true,
                    source: FileStamp::default(),
                    target: FileStamp::default(),
                },
            )
            .unwrap();
        let jobs = store.jobs();
        for (job, expected) in jobs.iter().zip([
            b"/remote/chosen.bin".as_slice(),
            b"/remote/destination-\xfe (1).bin",
            b"/remote/destination-\xfe (1).bin",
        ]) {
            assert!(matches!(job.state, State::Waiting));
            assert!(job.policy == DestinationPolicy::KeepExisting);
            let TransferPaths::Upload { remote, .. } = &job.paths else {
                panic!("expected upload")
            };
            assert_eq!(remote.as_bytes(), expected);
        }
        assert!(matches!(
            jobs[3].state,
            State::Conflict { replace: true, .. }
        ));
    }

    #[test]
    fn overwrite_rule_waits_for_a_conflict_and_holds_unsupported_replacements() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let mut upload = job(State::Active(Attempt::default()));
        let id = upload.id;
        upload.conflict = ConflictHandling::new(Uuid::new_v4(), ConflictAction::Overwrite);
        assert!(upload.policy == DestinationPolicy::KeepExisting);
        store
            .edit(|jobs| {
                jobs.push(upload);
                Ok(())
            })
            .unwrap();
        store
            .finish(
                id,
                State::Conflict {
                    replace: true,
                    source: FileStamp::default(),
                    target: FileStamp::default(),
                },
            )
            .unwrap();
        assert!(matches!(store.jobs()[0].state, State::Waiting));
        assert!(store.jobs()[0].policy == DestinationPolicy::Replace);
        store
            .change_job(id, |job| {
                job.state = State::Active(Attempt::default());
                Ok(())
            })
            .unwrap();
        store
            .finish(
                id,
                State::Conflict {
                    replace: false,
                    source: FileStamp::default(),
                    target: FileStamp::default(),
                },
            )
            .unwrap();
        assert!(matches!(
            store.jobs()[0].state,
            State::Conflict { replace: false, .. }
        ));
        assert!(
            store
                .resolve_conflict(id, ConflictAction::Overwrite, "", false)
                .is_err()
        );
    }

    /// The queue files as a crash would leave them: copied while `store` is still open,
    /// so its journal has not been folded into the snapshot.
    fn crash_copy(from: &Path) -> tempfile::TempDir {
        let copy = tempfile::tempdir().unwrap();
        for name in ["queue.json", "queue.journal"] {
            if from.join(name).exists() {
                fs::copy(from.join(name), copy.path().join(name)).unwrap();
            }
        }
        copy
    }

    fn journal_lines(directory: &Path) -> usize {
        fs::read(directory.join("queue.journal"))
            .unwrap()
            .split(|b| *b == b'\n')
            .count()
            - 1
    }

    #[test]
    fn indexed_folder_selection_keeps_running_members_and_unrelated_jobs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().into())?;
        let mut folder = job(State::Expanded { skipped: 0 });
        folder.kind = JobKind::Folder;
        let parent = folder.id;
        let member = |state| Job {
            kind: JobKind::Member {
                folder: parent,
                root: folder.paths.clone(),
                directory: false,
            },
            ..job(state)
        };
        let waiting = member(State::Waiting);
        let running = member(State::Active(Attempt::default()));
        let (first, active) = (waiting.id, running.id);
        store.edit(|jobs| {
            jobs.extend([folder, waiting, running]);
            jobs.extend((0..2048).map(|_| job(State::Succeeded { bytes: 42 })));
            Ok(())
        })?;
        store.remove_inactive(|view| {
            let mut ids = HashSet::from([parent]);
            view.include_members(&mut ids);
            assert_eq!(ids, HashSet::from([parent, first, active]));
            assert!(std::ptr::eq(view.job(active).unwrap(), &view.rows()[2]));
            ids
        })?;
        assert!(store.job(first).is_none());
        assert!(store.job(active).is_some() && store.job(parent).is_some());
        store.finish(active, State::Succeeded { bytes: 42 })?;
        store.remove_successful(HashSet::from([active]))?;
        assert!(store.job(parent).is_none());
        store.with_jobs(|jobs| assert_eq!(jobs.len(), 2048));
        Ok(())
    }

    #[test]
    fn automatic_removal_writes_one_record_per_burst_and_rechecks_state() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().into())?;
        store.edit(|jobs| {
            jobs.extend((0..4096).map(|_| job(State::Succeeded { bytes: 1 })));
            Ok(())
        })?;
        let ids = store.with_jobs(|jobs| jobs.iter().map(|j| j.id).collect::<HashSet<_>>());
        let again = *ids.iter().next().unwrap();
        store.change_job(again, |j| {
            j.state = State::Waiting;
            Ok(())
        })?;
        let before = journal_lines(dir.path());
        store.remove_successful(ids)?;
        assert_eq!(journal_lines(dir.path()), before + 1);
        store.with_index(|view| {
            assert_eq!(view.rows().len(), 1);
            assert!(matches!(view.job(again).unwrap().state, State::Waiting));
        });
        let copy = crash_copy(dir.path());
        assert_eq!(Store::open(copy.path().into())?.jobs()[0].id, again);
        Ok(())
    }

    #[test]
    fn new_queue_allows_three_transfers_in_any_direction() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().into())?;
        let limits = store.limits();
        assert_eq!(limits.transfers, 3);
        assert_eq!(limits.uploads, 0);
        assert_eq!(limits.downloads, 0);
        Ok(())
    }

    #[test]
    fn settings_journal_replays_without_rewriting_large_snapshot() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().into())?;
        store.edit(|jobs| {
            jobs.extend((0..2048).map(|_| job(State::Waiting)));
            Ok(())
        })?;
        drop(store);
        let store = Store::open(dir.path().into())?;
        let snapshot = fs::read(dir.path().join("queue.json"))?;
        let index = store.snapshot.lock().unwrap().index.clone();
        store.set_settings(
            Limits {
                transfers: 5,
                ..Default::default()
            },
            ConflictDefaults {
                uploads: ConflictAction::Skip,
                ..Default::default()
            },
        )?;
        store.set_options(TransferOptions {
            preallocate: true,
            ..Default::default()
        })?;
        assert_eq!(fs::read(dir.path().join("queue.json"))?, snapshot);
        assert!(Arc::ptr_eq(&index, &store.snapshot.lock().unwrap().index));
        assert_eq!(journal_lines(dir.path()), 3);
        let copy = crash_copy(dir.path());
        let reopened = Store::open(copy.path().into())?;
        assert!(reopened.options().preallocate);
        assert_eq!(reopened.limits().transfers, 5);
        assert!(reopened.conflict_defaults().uploads == ConflictAction::Skip);
        reopened.with_jobs(|jobs| assert_eq!(jobs.len(), 2048));
        Ok(())
    }

    #[test]
    fn disconnected_sites_and_unrequested_edits_are_never_scanned() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().into())?;
        let mut other = job(State::Waiting);
        let mut value = serde_json::to_value(&other.site)?;
        value["endpoint"]["host"] = "offline".into();
        other.site = serde_json::from_value(value)?;
        let online = job(State::Waiting);
        let id = online.id;
        let site = online.site.clone();
        let offline = other.site.clone();
        let other_id = other.id;
        store.edit(|jobs| {
            jobs.extend([other, online]);
            Ok(())
        })?;
        let mut visited = Vec::new();
        store.first_waiting([&site].into_iter(), None, |j| {
            visited.push(j.id);
            Some(())
        });
        assert_eq!(visited, [id]);
        assert_eq!(
            store.first_waiting([&site, &offline].into_iter(), None, |j| Some(j.id)),
            Some(other_id)
        );
        visited.clear();
        store.first_waiting(
            [&site, &offline].into_iter(),
            Some(&HashSet::from([id])),
            |j| {
                visited.push(j.id);
                Some(())
            },
        );
        assert_eq!(visited, [id]);
        Ok(())
    }

    #[test]
    fn waiting_index_tracks_priority_state_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().into()).unwrap();
        let a = job(State::Waiting);
        let b = job(State::Waiting);
        let (first, second) = (a.id, b.id);
        store
            .edit(|jobs| {
                jobs.extend([a, b]);
                Ok(())
            })
            .unwrap();
        let site = store.job(first).unwrap().site;
        let next = || store.first_waiting(std::iter::once(&site), None, |j| Some(j.id));
        assert_eq!(next(), Some(first));
        store
            .change_job(second, |j| {
                j.priority = Priority::Highest;
                Ok(())
            })
            .unwrap();
        assert_eq!(next(), Some(second));
        store
            .change_job(second, |j| {
                j.state = State::Cancelled;
                Ok(())
            })
            .unwrap();
        assert_eq!(next(), Some(first));
        store.remove_inactive(|_| HashSet::from([first])).unwrap();
        assert!(next().is_none() && store.job(first).is_none() && store.job(second).is_some());
    }
    #[test]
    fn single_job_changes_are_journaled_and_replayed_after_a_crash() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let jobs = [
            job(State::Waiting),
            job(State::Waiting),
            job(State::Waiting),
        ];
        let ids = jobs.iter().map(|job| job.id).collect::<Vec<_>>();
        store
            .edit(|queue| {
                queue.extend(jobs);
                Ok(())
            })
            .unwrap();
        let snapshot = fs::read(directory.path().join("queue.json")).unwrap();

        store
            .change_job(ids[0], |job| {
                job.state = State::Active(Attempt::default());
                Ok(())
            })
            .unwrap();
        store
            .record(
                ids[0],
                JournalEvent::PartialPlanned(b"/remote/part".to_vec()),
            )
            .unwrap();
        store
            .change_job(ids[1], |job| {
                job.priority = Priority::Normal;
                Ok(())
            })
            .unwrap();
        store.remove_inactive(|_| HashSet::from([ids[2]])).unwrap();
        // Only the journal grew; the snapshot was not rewritten.
        assert_eq!(
            fs::read(directory.path().join("queue.json")).unwrap(),
            snapshot
        );
        assert_eq!(journal_lines(directory.path()), 5);

        let copy = crash_copy(directory.path());
        let reopened = Store::open(copy.path().to_owned()).unwrap();
        let restored = reopened.jobs();
        assert_eq!(
            restored.iter().map(|job| job.id).collect::<Vec<_>>(),
            ids[..2]
        );
        // The active job was interrupted with its recorded partial.
        assert!(
            matches!(&restored[0].state, State::Interrupted { partial: Some(path), .. } if path == b"/remote/part")
        );
        assert!(restored[1].priority == Priority::Normal);
        // Opening folded the journal into a new snapshot.
        assert_eq!(journal_lines(copy.path()), 1);
    }

    #[test]
    fn folder_expansions_are_journaled_and_replayed_after_a_crash() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let mut folder = job(State::Waiting);
        folder.kind = JobKind::Folder;
        let jobs = [job(State::Waiting), folder, job(State::Waiting)];
        let ids = jobs.iter().map(|job| job.id).collect::<Vec<_>>();
        store
            .edit(|queue| {
                queue.extend(jobs);
                Ok(())
            })
            .unwrap();
        let snapshot = fs::read(directory.path().join("queue.json")).unwrap();
        store
            .change_job(ids[1], |job| {
                job.state = State::Active(Attempt::default());
                Ok(())
            })
            .unwrap();
        let member = |name: &[u8], directory| TreeEntry {
            paths: TransferPaths::Upload {
                local: PathBuf::from(OsStr::from_bytes(name)),
                remote: RemotePath::from(name),
            },
            directory,
            size: None,
        };
        let tree = TreePlan {
            entries: vec![
                member(b"/folder/sub", true),
                member(b"/folder/sub/file", false),
            ],
            skipped: 1,
        };
        store.expand(ids[1], tree).unwrap();
        // Only the journal grew; the snapshot was not rewritten.
        assert_eq!(
            fs::read(directory.path().join("queue.json")).unwrap(),
            snapshot
        );
        assert_eq!(journal_lines(directory.path()), 3);

        let copy = crash_copy(directory.path());
        let restored = Store::open(copy.path().to_owned()).unwrap().jobs();
        assert_eq!(restored.len(), 5);
        assert_eq!(restored[0].id, ids[0]);
        assert_eq!(restored[1].id, ids[1]);
        assert!(matches!(restored[1].state, State::Expanded { skipped: 1 }));
        for (row, directory) in [(2, true), (3, false)] {
            assert!(matches!(
                restored[row].kind,
                JobKind::Member { folder, directory: is_directory, .. }
                    if folder == ids[1] && is_directory == directory
            ));
            assert!(matches!(restored[row].state, State::Waiting));
        }
        assert_eq!(restored[4].id, ids[2]);
        // The live store agrees with the replayed one.
        let live = store.jobs();
        assert_eq!(live.len(), 5);
        assert!(
            live.iter()
                .zip(&restored)
                .all(|(left, right)| left.id == right.id)
        );
    }

    #[test]
    fn a_cut_off_last_line_is_ignored() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let waiting = job(State::Waiting);
        let id = waiting.id;
        store
            .edit(|queue| {
                queue.push(waiting);
                Ok(())
            })
            .unwrap();
        store
            .change_job(id, |job| {
                job.priority = Priority::Normal;
                Ok(())
            })
            .unwrap();
        let copy = crash_copy(directory.path());
        let mut journal = fs::OpenOptions::new()
            .append(true)
            .open(copy.path().join("queue.journal"))
            .unwrap();
        journal.write_all(br#"{"Remove":["#).unwrap();
        drop(journal);
        let reopened = Store::open(copy.path().to_owned()).unwrap();
        assert_eq!(reopened.jobs().len(), 1);
        assert!(reopened.jobs()[0].priority == Priority::Normal);
    }

    #[test]
    fn a_journal_older_than_the_snapshot_is_ignored() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let waiting = job(State::Waiting);
        let id = waiting.id;
        store
            .edit(|queue| {
                queue.push(waiting);
                Ok(())
            })
            .unwrap();
        store
            .change_job(id, |job| {
                job.priority = Priority::Normal;
                Ok(())
            })
            .unwrap();
        let stale = fs::read(directory.path().join("queue.journal")).unwrap();
        // A new snapshot that removes the job, then a crash before its journal replaced the old one.
        store
            .edit(|queue| {
                queue.clear();
                Ok(())
            })
            .unwrap();
        let copy = crash_copy(directory.path());
        fs::write(copy.path().join("queue.journal"), stale).unwrap();
        assert!(
            Store::open(copy.path().to_owned())
                .unwrap()
                .jobs()
                .is_empty()
        );
    }

    #[test]
    fn a_long_journal_is_folded_into_the_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().to_owned()).unwrap();
        let waiting = job(State::Waiting);
        let id = waiting.id;
        store
            .edit(|queue| {
                queue.push(waiting);
                Ok(())
            })
            .unwrap();
        for _ in 0..JOURNAL_ENTRIES + 10 {
            store
                .change_job(id, |job| {
                    job.size = Some(job.size.unwrap_or(0) + 1);
                    Ok(())
                })
                .unwrap();
        }
        assert!(journal_lines(directory.path()) <= 11);
        let copy = crash_copy(directory.path());
        let reopened = Store::open(copy.path().to_owned()).unwrap();
        assert_eq!(
            reopened.jobs()[0].size,
            Some(12 + JOURNAL_ENTRIES as u64 + 10)
        );
        // Closing folds the journal in, for versions that do not read it.
        drop(store);
        let snapshot: QueueFile =
            serde_json::from_slice(&fs::read(directory.path().join("queue.json")).unwrap())
                .unwrap();
        assert_eq!(
            snapshot.jobs[0].size,
            Some(12 + JOURNAL_ENTRIES as u64 + 10)
        );
    }
}
