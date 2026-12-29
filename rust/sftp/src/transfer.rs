use sha2::{Digest, Sha256};
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use russh_sftp::client::{SftpSession, error::Error as SftpError};
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use rustix::fs::{Mode, OFlags};
use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;
use uuid::Uuid;

use crate::browser::RemotePath;
use crate::errors::{no_reply, tidy};
use crate::files::require_basename;

mod recovery;
mod segments;
pub use segments::ParallelOptions;
pub type DownloadOptions = ParallelOptions;
use segments::uploads;
mod tree;
use recovery::Checkpoints;
pub(crate) use recovery::is_partial_name;
pub use recovery::{RangeMap, Recovery, SourceIdentity};
pub use tree::{TransferRequest, TransferResult, TreeEntry, TreePlan};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize)]
pub enum DestinationPolicy {
    KeepExisting,
    Replace,
    IfUnchanged {
        source: FileStamp,
        target: FileStamp,
    },
    Edited([u8; 32]),
}

/// A file's size and modification time, as far as they are known, for comparing an
/// existing destination with its source.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Deserialize, Serialize)]
pub struct FileStamp {
    pub size: Option<u64>,
    /// Seconds since the epoch.
    pub modified: Option<i64>,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub enum TransferPaths {
    Upload {
        #[serde(with = "local_bytes")]
        local: PathBuf,
        #[serde(with = "remote_bytes")]
        remote: RemotePath,
    },
    Download {
        #[serde(with = "remote_bytes")]
        remote: RemotePath,
        #[serde(with = "local_bytes")]
        local: PathBuf,
    },
}

mod local_bytes {
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(path.as_os_str().as_bytes())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        let bytes = Vec::<u8>::deserialize(deserializer)?;
        Ok(PathBuf::from(OsString::from_vec(bytes)))
    }
}

mod remote_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::browser::RemotePath;

    pub fn serialize<S: Serializer>(path: &RemotePath, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(path.as_bytes())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<RemotePath, D::Error> {
        Ok(RemotePath::from(Vec::<u8>::deserialize(deserializer)?))
    }
}

impl TransferPaths {
    /// The direction and the source, for a message.
    pub(crate) fn described(&self) -> (&'static str, String) {
        match self {
            Self::Upload { local, .. } => ("upload", format!("{local:?}")),
            Self::Download { remote, .. } => ("download", format!("{remote:?}")),
        }
    }

    /// The source's and the destination's size and modification time, for a conflict
    /// prompt. A side that cannot be read stays unknown.
    pub async fn stamps(&self, sftp: &SftpSession) -> (FileStamp, FileStamp) {
        async fn remote(sftp: &SftpSession, path: &RemotePath) -> FileStamp {
            sftp.metadata(path).await.map_or_else(
                |_| FileStamp::default(),
                |attrs| FileStamp {
                    size: attrs.size,
                    modified: attrs.mtime.map(i64::from),
                },
            )
        }
        async fn local(path: &Path) -> FileStamp {
            use std::os::unix::fs::MetadataExt;
            tokio::fs::metadata(path).await.map_or_else(
                |_| FileStamp::default(),
                |metadata| FileStamp {
                    size: Some(metadata.len()),
                    modified: Some(metadata.mtime()),
                },
            )
        }
        match self {
            Self::Upload {
                local: source,
                remote: target,
            } => (local(source).await, remote(sftp, target).await),
            Self::Download {
                remote: source,
                local: target,
            } => (remote(sftp, source).await, local(target).await),
        }
    }

    pub fn rename_destination(&mut self, name: &str) -> Result<()> {
        self.rename_destination_bytes(name.as_bytes())
    }

    pub fn numbered_destination(&self, number: u32) -> Result<Self> {
        let name = match self {
            Self::Upload { remote, .. } => remote.as_bytes().rsplit(|byte| *byte == b'/').next(),
            Self::Download { local, .. } => local.file_name().map(OsStrExt::as_bytes),
        }
        .context("The transfer destination has no filename")?;
        require_basename(name)?;
        let suffix = format!(" ({number})");
        let max_base = 255 - suffix.len();
        let extension_at = name
            .iter()
            .rposition(|byte| *byte == b'.')
            .filter(|&index| index > 0 && index + 1 < name.len() && name.len() - index < max_base);
        let (stem, extension) = name.split_at(extension_at.unwrap_or(name.len()));
        let mut length = stem.len().min(max_base - extension.len());
        if let Ok(text) = std::str::from_utf8(stem) {
            while !text.is_char_boundary(length) {
                length -= 1;
            }
        }
        let mut candidate = stem[..length].to_vec();
        candidate.extend_from_slice(suffix.as_bytes());
        candidate.extend_from_slice(extension);
        let mut paths = self.clone();
        paths.rename_destination_bytes(&candidate)?;
        Ok(paths)
    }

    fn rename_destination_bytes(&mut self, name: &[u8]) -> Result<()> {
        require_basename(name)?;
        match self {
            Self::Upload { remote, .. } => *remote = remote_parent(remote)?.join(name),
            Self::Download { local, .. } => local.set_file_name(std::ffi::OsStr::from_bytes(name)),
        }
        Ok(())
    }

    pub(crate) async fn transfer(
        &self,
        sftp: &SftpSession,
        request: TransferRequest<'_>,
        policy: DestinationPolicy,
        control: &TransferControl,
    ) -> Result<TransferResult> {
        match request {
            TransferRequest::File => self
                .transfer_file(sftp, policy, control)
                .await
                .map(TransferResult::Published),
            TransferRequest::ScanTree => {
                let plan = tree::scan(sftp, self, control).await?;
                control.begin_commit(&mut control.state.subscribe()).await?;
                Ok(TransferResult::Expanded(plan))
            }
            TransferRequest::TreeMember { root, directory } => {
                tree::transfer_member(sftp, self, root, directory, policy, control)
                    .await
                    .map(TransferResult::Published)
            }
        }
    }

    async fn transfer_file(
        &self,
        sftp: &SftpSession,
        policy: DestinationPolicy,
        control: &TransferControl,
    ) -> Result<u64> {
        match self {
            Self::Upload { local, remote } => {
                upload_file(sftp, local, remote, policy, control).await
            }
            Self::Download { remote, local } => {
                download_file(sftp, remote, local, policy, control).await
            }
        }
    }
}

#[derive(Debug)]
pub enum TransferIssue {
    ResumeRejected,
    Cancelled,
    ConnectionInterrupted,
    DestinationExists,
    /// The file opened for editing is no longer on the server.
    EditedFileDeleted,
    ReplacementUnavailable,
    PublicationUncertain {
        partial: RemotePath,
        destination: RemotePath,
        cause: SftpError,
    },
    LocalPublicationUncertain {
        destination: PathBuf,
        cause: std::io::Error,
    },
}

impl fmt::Display for TransferIssue {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ResumeRejected => write!(out, "Could not resume the incomplete transfer"),
            Self::Cancelled => write!(out, "Transfer cancelled"),
            Self::ConnectionInterrupted => {
                write!(out, "Connection lost before the transfer finished")
            }
            Self::DestinationExists => write!(
                out,
                "A file with this name already exists at the destination"
            ),
            Self::EditedFileDeleted => write!(out, "The file is no longer on the server"),
            Self::ReplacementUnavailable => write!(
                out,
                "The server cannot safely replace the destination. Choose another name or skip."
            ),
            Self::PublicationUncertain {
                destination, cause, ..
            } => {
                write!(
                    out,
                    "Could not confirm that the upload to {destination:?} finished: {}",
                    crate::errors::client_message(cause)
                )
            }
            Self::LocalPublicationUncertain { destination, cause } => {
                write!(
                    out,
                    "The download to {destination:?} finished, but saving the folder changes failed: {cause}"
                )
            }
        }
    }
}

impl std::error::Error for TransferIssue {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Running,
    Pausing,
    Paused,
    Cancelled,
    Publishing,
}

pub enum JournalEvent {
    Checkpoint(Recovery),
    PartialPlanned(Vec<u8>),
    Publishing,
}

/// How long a cancelled transfer may take to stop before nobody waits for it any longer.
const CANCEL_LIMIT: Duration = Duration::from_secs(2);

type Journal = Arc<dyn Fn(JournalEvent) -> Result<()> + Send + Sync>;

/// One control per transfer. After publication starts, pause and cancel are no longer accepted.
#[derive(Clone)]
pub struct TransferControl {
    state: watch::Sender<State>,
    connections: watch::Sender<(usize, String)>,
    discarded: Arc<std::sync::atomic::AtomicU64>,
    bytes: watch::Sender<u64>,
    pub(crate) scan_channel: Option<Arc<russh_sftp::client::RawSftpSession>>,
    discovered: Arc<std::sync::atomic::AtomicUsize>,
    journal: Option<Journal>,
    edit_digest: Option<Arc<std::sync::OnceLock<[u8; 32]>>>,
    recovery: Option<Recovery>,
    /// The speed limit for this transfer's direction, shared with the other transfers.
    throttle: Option<Arc<crate::throttle::Throttle>>,
    /// Reserve disk space for downloads before writing them.
    preallocate: bool,
    verify_download: bool,
    buffer_size: usize,
    pub(crate) upload: Option<(Arc<crate::browser::BrowserSession>, ParallelOptions)>,
    readback_throttle: Option<Arc<crate::throttle::Throttle>>,
    pub(crate) download: Option<(Arc<crate::browser::BrowserSession>, ParallelOptions)>,
    /// Stands in for characters the local filesystem rejects in downloaded names.
    replacement: char,
}

impl Default for TransferControl {
    fn default() -> Self {
        Self {
            state: watch::channel(State::Running).0,
            discarded: Default::default(),
            connections: watch::channel((1, String::new())).0,
            bytes: watch::channel(0).0,
            scan_channel: None,
            discovered: Default::default(),
            journal: None,
            edit_digest: None,
            recovery: None,
            throttle: None,
            preallocate: false,
            verify_download: false,
            buffer_size: 64 * 1024,
            download: None,
            upload: None,
            readback_throttle: None,
            replacement: '_',
        }
    }
}

impl TransferControl {
    pub fn with_journal(
        journal: impl Fn(JournalEvent) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            journal: Some(Arc::new(journal)),
            ..Self::default()
        }
    }

    pub fn with_throttle(mut self, throttle: Arc<crate::throttle::Throttle>) -> Self {
        self.throttle = Some(throttle);
        self
    }

    pub fn with_upload_workers(
        mut self,
        session: Arc<crate::browser::BrowserSession>,
        options: ParallelOptions,
        readback: Arc<crate::throttle::Throttle>,
    ) -> Self {
        self.upload = Some((session, options));
        self.readback_throttle = Some(readback);
        self
    }

    pub fn with_download_workers(
        mut self,
        session: Arc<crate::browser::BrowserSession>,
        options: ParallelOptions,
    ) -> Self {
        self.download = Some((session, options));
        self
    }

    /// Previously acknowledged payload abandoned during a sequential restart.
    pub fn discarded_bytes(&self) -> u64 {
        self.discarded.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn connection_details(&self) -> watch::Receiver<(usize, String)> {
        self.connections.subscribe()
    }
    fn connections(&self, count: usize, reason: &str) {
        self.connections.send_replace((count, reason.into()));
    }
    pub fn with_buffer_size(mut self, bytes: usize) -> Self {
        self.buffer_size = bytes.clamp(4096, 1024 * 1024);
        self
    }

    pub fn with_download_verification(mut self, enabled: bool) -> Self {
        self.verify_download = enabled;
        self
    }

    pub fn with_preallocation(mut self, preallocate: bool) -> Self {
        self.preallocate = preallocate;
        self
    }

    pub fn with_replacement(mut self, replacement: char) -> Self {
        if crate::local_names::valid_replacement(replacement) {
            self.replacement = replacement;
        }
        self
    }

    pub(crate) fn replacement(&self) -> char {
        self.replacement
    }

    pub fn track_edit(&mut self) {
        self.edit_digest = Some(Arc::default());
    }

    pub fn edit_digest(&self) -> Option<[u8; 32]> {
        self.edit_digest.as_ref()?.get().copied()
    }

    pub fn resume_from(mut self, recovery: Recovery) -> Self {
        self.recovery = Some(recovery);
        self
    }

    pub(crate) fn is_resuming(&self) -> bool {
        self.recovery.is_some()
    }

    async fn record(&self, event: JournalEvent) -> Result<()> {
        if let Some(journal) = self.journal.clone() {
            let state = self.state.clone();
            tokio::task::spawn_blocking(move || {
                // Its job may already be over, or even running again.
                if *state.borrow() == State::Cancelled {
                    return Err(TransferIssue::Cancelled.into());
                }
                journal(event)
            })
            .await??;
        }
        Ok(())
    }

    pub fn pause(&self) -> bool {
        self.set_if(State::Pausing, |state| state == State::Running)
    }

    pub fn resume(&self) -> bool {
        self.set_if(State::Running, |state| {
            matches!(state, State::Pausing | State::Paused)
        })
    }

    pub fn cancel(&self) -> bool {
        self.set_if(State::Cancelled, |state| {
            matches!(state, State::Running | State::Pausing | State::Paused)
        })
    }

    pub fn is_cancelled(&self) -> bool {
        *self.state.borrow() == State::Cancelled
    }

    /// Returns once this transfer was cancelled and has had time to stop, which it cannot
    /// while the server does not answer. The caller may then leave it to itself: it can no
    /// longer publish or record anything, and removes its incomplete file when it can.
    pub async fn cancel_overdue(&self) {
        // Nothing follows cancellation, and the sender in `self` keeps the channel open.
        let _ = self
            .state
            .subscribe()
            .wait_for(|state| *state == State::Cancelled)
            .await;
        tokio::time::sleep(CANCEL_LIMIT).await;
    }

    /// Bytes streamed into the temporary file. Successful publication is reported separately.
    pub fn progress(&self) -> watch::Receiver<u64> {
        self.bytes.subscribe()
    }

    pub fn discovered(&self) -> usize {
        self.discovered.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn is_publishing(&self) -> bool {
        *self.state.borrow() == State::Publishing
    }

    pub fn is_pausing(&self) -> bool {
        *self.state.borrow() == State::Pausing
    }

    pub fn is_paused(&self) -> bool {
        *self.state.borrow() == State::Paused
    }

    pub(crate) async fn wait_running(&self) -> Result<()> {
        self.checkpoint(&mut self.state.subscribe()).await
    }

    fn set_if(&self, next: State, predicate: impl FnOnce(State) -> bool) -> bool {
        self.state.send_if_modified(|state| {
            if !predicate(*state) {
                return false;
            }
            *state = next;
            true
        })
    }

    async fn checkpoint(&self, state: &mut watch::Receiver<State>) -> Result<()> {
        self.checkpoint_with(state, None).await
    }

    async fn checkpoint_with(
        &self,
        state: &mut watch::Receiver<State>,
        mut writer: Option<&mut (dyn AsyncWrite + Unpin + Send)>,
    ) -> Result<()> {
        loop {
            let current = *state.borrow_and_update();
            match current {
                State::Running => return Ok(()),
                State::Pausing => {
                    if let Some(writer) = writer.as_deref_mut() {
                        writer
                            .flush()
                            .await
                            .context("Flushing queued writes before pausing")?;
                    }
                    self.set_if(State::Paused, |state| state == State::Pausing);
                }
                State::Paused => state.changed().await?,
                State::Cancelled => return Err(TransferIssue::Cancelled.into()),
                State::Publishing => anyhow::bail!("This transfer is already being finalized"),
            }
        }
    }

    async fn begin_publication(&self, state: &mut watch::Receiver<State>) -> Result<()> {
        self.begin_commit(state).await?;
        self.record(JournalEvent::Publishing).await
    }

    async fn begin_commit(&self, state: &mut watch::Receiver<State>) -> Result<()> {
        loop {
            self.checkpoint(state).await?;
            if self.set_if(State::Publishing, |state| state == State::Running) {
                return Ok(());
            }
        }
    }
}

pub async fn upload_file(
    sftp: &SftpSession,
    source: &Path,
    destination: &RemotePath,
    policy: DestinationPolicy,
    control: &TransferControl,
) -> Result<u64> {
    upload_from(sftp, source, destination, policy, control, false).await
}

async fn upload_from(
    sftp: &SftpSession,
    source: &Path,
    destination: &RemotePath,
    policy: DestinationPolicy,
    control: &TransferControl,
    verify_parent: bool,
) -> Result<u64> {
    let result = upload_attempt(
        sftp,
        source,
        destination,
        policy,
        control,
        verify_parent,
        None,
    )
    .await;
    if let Err(error) = &result
        && let Some(original) = error.downcast_ref::<uploads::UnsafeWrite>()
        && !control.is_publishing()
        && !no_reply(error)
        // Without a connection, the writes are fine and a later attempt can go on from them.
        && sftp.symlink_metadata(&remote_parent(destination)?).await.is_ok()
    {
        let (session, _) = control.upload.as_ref().unwrap();
        session.log_upload(format!(
            "Parallel writes could not be confirmed, restarting with a fresh sequential partial: {}", crate::error_message(error)
        ));
        control.connections(1, "Unconfirmed writes, restarting sequentially");
        let mut retry = control.clone();
        retry.upload = None;
        retry.recovery = None;
        let abandoned = retry.bytes.send_replace(0);
        retry
            .discarded
            .store(abandoned, std::sync::atomic::Ordering::Relaxed);
        return upload_attempt(
            sftp,
            source,
            destination,
            policy,
            &retry,
            verify_parent,
            Some(original.0),
        )
        .await;
    }
    result
}

async fn upload_attempt(
    sftp: &SftpSession,
    source: &Path,
    destination: &RemotePath,
    policy: DestinationPolicy,
    control: &TransferControl,
    verify_parent: bool,
    original: Option<SourceIdentity>,
) -> Result<u64> {
    let mut state = control.state.subscribe();
    control.checkpoint(&mut state).await?;
    let directory = remote_parent(destination)?;
    if policy == DestinationPolicy::KeepExisting && sftp.symlink_metadata(destination).await.is_ok()
    {
        return Err(TransferIssue::DestinationExists.into());
    }
    if matches!(policy, DestinationPolicy::Edited(_)) {
        require_edited_file(sftp, destination).await?;
    }
    let source_path = source.to_owned();
    let mut input = tokio::task::spawn_blocking(move || {
        let fd = rustix::fs::open(
            &source_path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .context("Opening the local upload source")?;
        let file = std::fs::File::from(fd);
        ensure!(
            file.metadata()?.is_file(),
            "The upload source must be a regular file"
        );
        Ok::<_, anyhow::Error>(File::from_std(file))
    })
    .await??;
    control.checkpoint(&mut state).await?;
    let saved = control.recovery.as_ref();
    let partial = if let Some(saved) = saved {
        directory.join(saved.filename()?)
    } else {
        directory.join(format!(".fileclaw-{}.part", Uuid::new_v4()))
    };
    let identity = local_identity(&input).await?;
    ensure!(
        original.is_none_or(|old| old == identity),
        "Upload source changed before fallback"
    );
    let mut checkpoints = Checkpoints::prepare(
        &mut input,
        Some(identity),
        partial.as_bytes().to_vec(),
        control,
    )
    .await?;
    control.wait_running().await?;
    let verify_parent = verify_parent || saved.is_some();
    if verify_parent {
        tree::verify_remote_path(sftp, &directory).await?;
    }
    let old = if saved.is_some_and(|r| r.ranges.is_some()) {
        let stamp = uploads::validate_saved(
            sftp,
            &partial,
            &input,
            control,
            checkpoints
                .as_mut()
                .context("Transfer recovery information is missing")?,
        )
        .await?;
        Some((partial.clone(), stamp))
    } else {
        None
    };
    let pool = uploads::prepare(sftp, &directory, control, identity.size).await?;
    let segmented = pool.is_some();
    let saved = saved.filter(|s| s.ranges.is_none());
    let partial = if old.is_some() {
        let fresh = directory.join(format!(".fileclaw-{}.part", Uuid::new_v4()));
        let checks = checkpoints.as_mut().unwrap();
        checks.record.partial = fresh.as_bytes().to_vec();
        if !segmented {
            checks.record.ranges = None;
            checks.record.offset = 0;
        }
        fresh
    } else {
        partial
    };
    control
        .record(JournalEvent::PartialPlanned(partial.as_bytes().to_vec()))
        .await?;
    control.wait_running().await?;
    let flags = if saved.is_some() {
        let attributes = sftp
            .symlink_metadata(&partial)
            .await
            .context("Inspecting the incomplete upload")?;
        ensure!(
            attributes.file_type().is_file(),
            "The incomplete upload must be a regular file"
        );
        tree::verify_remote_path(sftp, &partial).await?;
        OpenFlags::READ | OpenFlags::WRITE
    } else {
        OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE
    };
    let attributes = FileAttributes {
        permissions: Some(0o600),
        ..FileAttributes::empty()
    };
    let mut output = sftp
        .open_with_flags_and_attributes(&partial, flags, attributes)
        .await
        .with_context(|| format!("Opening temporary upload file {partial:?}"))?;

    if let Some(saved) = saved {
        let length = output
            .metadata()
            .await?
            .size
            .context("The incomplete upload has no size")?;
        checkpoints
            .as_mut()
            .context("Transfer recovery information is missing")?
            .restore(&mut input, &mut output, length, saved, control)
            .await?;
    }
    let streamed = if let Some(pool) = pool {
        uploads::upload(
            pool,
            &partial,
            &mut output,
            &input,
            control,
            checkpoints.as_mut().unwrap(),
        )
        .await
        .map(|stamp| (identity.size, Some(stamp)))
    } else {
        copy(
            &mut input,
            &mut output,
            control,
            &mut state,
            &mut checkpoints,
        )
        .await
        .map(|(bytes, _)| (bytes, None))
    };
    let cleanup_old = async {
        if let Some((path, stamp)) = old {
            tree::verify_remote_path(sftp, &path).await?;
            let now = sftp.symlink_metadata(&path).await?;
            ensure!(
                now.file_type().is_file() && remote_identity(&now) == Some(stamp),
                "Saved remote upload changed during recovery, leaving it untouched"
            );
            sftp.remove_file(&path)
                .await
                .context("Removing the superseded remote upload")?;
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
    let prepared: Result<(u64, Option<SourceIdentity>)> = async {
        cleanup_old?;
        let (bytes, verified) = streamed?;
        ensure!(
            bytes == identity.size && local_identity(&input).await? == identity,
            "The upload source changed during transfer"
        );
        if saved.is_some()
            && checkpoints
                .as_ref()
                .is_some_and(Checkpoints::checks_partial)
        {
            tree::verify_remote_path(sftp, &partial).await?;
            let mut reader = sftp.open(&partial).await?;
            checkpoints
                .as_ref()
                .context("Transfer recovery information is missing")?
                .verify_partial(&mut reader, control)
                .await?;
            reader.shutdown().await?;
        }
        control.begin_publication(&mut state).await?;
        if verify_parent {
            tree::verify_remote_path(sftp, &directory).await?;
        }
        if saved.is_some() {
            tree::verify_remote_path(sftp, &partial).await?;
        }
        if let DestinationPolicy::IfUnchanged {
            source: expected,
            target,
        } = policy
        {
            let paths = TransferPaths::Upload {
                local: source.to_owned(),
                remote: destination.clone(),
            };
            if paths.stamps(sftp).await != (expected, target) {
                return Err(TransferIssue::DestinationExists.into());
            }
        }
        if policy != DestinationPolicy::KeepExisting {
            // Keep the staging file private until publication. Never copy special mode bits.
            match sftp.symlink_metadata(destination).await {
                Ok(attrs) if attrs.file_type().is_file() => {
                    if let Some(mode) = attrs.permissions {
                        output
                            .set_metadata(FileAttributes {
                                permissions: Some(mode & 0o777),
                                ..FileAttributes::empty()
                            })
                            .await
                            .context("Preserving remote file permissions")?;
                    }
                }
                Ok(_) => {}
                Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => {}
                Err(error) => return Err(error).context("Checking remote file permissions"),
            }
        }
        Ok((bytes, verified))
    }
    .await;
    // Close even when validation failed. A failed close also prevents publication.
    let stopped = prepared.as_ref().is_err_and(no_reply);
    let closed = tidy(stopped, output.shutdown())
        .await
        .context("Closing the incomplete remote file");
    drop(output);
    let result: Result<u64> = async {
        let (bytes, verified) = prepared?;
        closed?;
        if let Some(stamp) = verified {
            let meta = sftp.symlink_metadata(&partial).await?;
            ensure!(
                meta.file_type().is_file() && remote_identity(&meta) == Some(stamp),
                "The uploaded file changed before the transfer finished"
            );
        }
        let current = tokio::fs::symlink_metadata(source)
            .await
            .context("Rechecking the upload source")?;
        ensure!(
            current.is_file() && local_metadata(&current) == identity,
            "The source file changed during the upload"
        );
        if let DestinationPolicy::Edited(expected) = policy {
            // Complete staging, permission changes and the durable journal write first.
            require_edited_file(sftp, destination).await?;
            if remote_digest(sftp, destination, control).await?.1 != expected {
                return Err(TransferIssue::DestinationExists.into());
            }
        }
        publish_remote(sftp, &partial, destination, policy).await?;
        Ok(bytes)
    }
    .await;
    if let Err(error) = &result
        && !matches!(
            error.downcast_ref::<TransferIssue>(),
            Some(TransferIssue::PublicationUncertain { .. })
        )
        && (error.is::<uploads::UnsafeWrite>()
            || matches!(error.downcast_ref(), Some(TransferIssue::DestinationExists))
            || control.is_publishing()
            || (saved.is_none() && control.is_cancelled())
            || checkpoints
                .as_ref()
                .is_none_or(|checkpoint| checkpoint.offset() == 0))
    {
        let stopped = no_reply(error);
        if verify_parent
            && let Err(parent_error) =
                tidy(stopped, tree::verify_remote_path(sftp, &directory)).await
        {
            return result.with_context(|| {
                format!(
                    "Could not safely remove incomplete remote file {partial:?}: {}",
                    crate::error_message(&parent_error)
                )
            });
        }
        if let Err(cleanup) = tidy(stopped, sftp.remove_file(&partial)).await
            && !matches!(&cleanup, SftpError::Status(status) if status.status_code == StatusCode::NoSuchFile)
        {
            return result.with_context(|| {
                format!(
                    "Could not remove incomplete remote file {partial:?}: {}",
                    crate::errors::client_message(&cleanup)
                )
            });
        }
    }
    result
}

/// An edit goes back only to a file that is still there. It never brings a deleted one back.
async fn require_edited_file(sftp: &SftpSession, path: &RemotePath) -> Result<()> {
    match sftp.symlink_metadata(path).await {
        Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
            Err(TransferIssue::EditedFileDeleted.into())
        }
        _ => Ok(()),
    }
}

async fn remote_digest(
    sftp: &SftpSession,
    path: &RemotePath,
    control: &TransferControl,
) -> Result<(u64, [u8; 32])> {
    let before = sftp.symlink_metadata(path).await?;
    ensure!(
        before.file_type().is_file(),
        "The remote file is no longer a regular file"
    );
    let mut reader = sftp.open(path).await?;
    let result = recovery::hash_contents(&mut reader, control).await;
    reader.shutdown().await?;
    let digest = result?;
    let after = sftp.symlink_metadata(path).await?;
    ensure!(
        after.file_type().is_file()
            && before.size == after.size
            && before.mtime == after.mtime
            && after.size.is_none_or(|size| size == digest.0),
        "The remote file changed during verification"
    );
    Ok(digest)
}

async fn publish_remote(
    sftp: &SftpSession,
    partial: &RemotePath,
    destination: &RemotePath,
    policy: DestinationPolicy,
) -> Result<()> {
    let result = match policy {
        DestinationPolicy::KeepExisting => sftp.rename(partial, destination).await.map(|()| true),
        _ => sftp.posix_rename(partial, destination).await,
    };
    match result {
        Ok(true) => Ok(()),
        Ok(false) => Err(TransferIssue::ReplacementUnavailable.into()),
        Err(SftpError::Status(status))
            if policy == DestinationPolicy::KeepExisting
                && status.status_code == StatusCode::Failure
                && sftp.symlink_metadata(destination).await.is_ok() =>
        {
            Err(TransferIssue::DestinationExists.into())
        }
        Err(error)
            if matches!(&error, SftpError::Status(status)
            if !matches!(status.status_code, StatusCode::NoConnection | StatusCode::ConnectionLost)) =>
        {
            Err(error).with_context(|| format!("Publishing remote destination {destination:?}"))
        }
        Err(cause) => Err(TransferIssue::PublicationUncertain {
            partial: partial.clone(),
            destination: destination.clone(),
            cause,
        }
        .into()),
    }
}

pub async fn download_file(
    sftp: &SftpSession,
    source: &RemotePath,
    destination: &Path,
    policy: DestinationPolicy,
    control: &TransferControl,
) -> Result<u64> {
    download_into(sftp, source, destination, destination, policy, control).await
}

async fn download_into(
    sftp: &SftpSession,
    source: &RemotePath,
    destination: &Path,
    display_destination: &Path,
    policy: DestinationPolicy,
    control: &TransferControl,
) -> Result<u64> {
    let mut state = control.state.subscribe();
    control.checkpoint(&mut state).await?;
    remote_parent(source)?;
    let name = destination
        .file_name()
        .context("Specify a local destination filename")?;
    require_basename(name.as_bytes())?;
    let directory = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_owned();
    if policy == DestinationPolicy::KeepExisting
        && tokio::fs::symlink_metadata(destination).await.is_ok()
    {
        return Err(TransferIssue::DestinationExists.into());
    }

    let metadata = sftp
        .symlink_metadata(source)
        .await
        .context("Inspecting the remote download source")?;
    ensure!(
        metadata.file_type().is_file(),
        "The download source must be a regular file"
    );
    let mut input = sftp
        .open(source)
        .await
        .context("Opening the remote download source")?;
    let saved = control.recovery.as_ref();
    let partial_name = if let Some(saved) = saved {
        std::str::from_utf8(saved.filename()?)?.to_owned()
    } else {
        format!(".fileclaw-{}.part", Uuid::new_v4())
    };
    let partial = display_destination.with_file_name(&partial_name);
    let identity = remote_identity(&metadata);
    let mut checkpoints = Checkpoints::prepare(
        &mut input,
        identity,
        partial.as_os_str().as_bytes().to_vec(),
        control,
    )
    .await?;
    control
        .record(JournalEvent::PartialPlanned(
            partial.as_os_str().as_bytes().to_vec(),
        ))
        .await?;
    control.wait_running().await?;
    let temporary_directory = directory.clone();
    let saved_partial = saved.is_some();
    let reserve = (control.preallocate && saved.is_none()).then(|| metadata.len());
    let (partial_file, temporary) = tokio::task::spawn_blocking(move || {
        if saved_partial {
            let path = temporary_directory.join(&partial_name);
            let fd = rustix::fs::open(
                &path,
                OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty(),
            )?;
            let file = std::fs::File::from(fd);
            ensure!(
                file.metadata()?.is_file(),
                "The incomplete download must be a regular file"
            );
            return Ok::<_, anyhow::Error>((file, None));
        }
        let temporary = tempfile::Builder::new()
            .prefix(&partial_name)
            .rand_bytes(0)
            .tempfile_in(temporary_directory)
            .context("Creating a temporary file in the destination folder")?;
        let (file, path) = temporary.into_parts();
        if let Some(length) = reserve.filter(|length| *length > 0) {
            // Reserve the blocks without changing the size, which recovery reads as the
            // resume offset. Filesystems without fallocate support just skip this, but a
            // full disk fails now rather than partway through.
            match rustix::fs::fallocate(&file, rustix::fs::FallocateFlags::KEEP_SIZE, 0, length) {
                Err(rustix::io::Errno::NOSPC) | Err(rustix::io::Errno::DQUOT) => {
                    anyhow::bail!("Not enough free space to preallocate the download")
                }
                _ => {}
            }
        }
        Ok((file, Some(path)))
    })
    .await??;
    let mut output = File::from_std(partial_file);
    if let Some(record) = saved
        && let Some(map) = &record.ranges
    {
        map.validate(record.size, record.offset, &output.metadata().await?)?;
    }
    let pool = segments::prepare(control, source, identity).await?;
    let ranged = pool.is_some();
    if !ranged && let Some(saved) = saved {
        let length = output.metadata().await?.len();
        checkpoints
            .as_mut()
            .context("Transfer recovery information is missing")?
            .restore(&mut input, &mut output, length, saved, control)
            .await?;
    }
    let streamed = if let Some(pool) = pool {
        segments::download(
            pool,
            &mut output,
            control,
            checkpoints
                .as_mut()
                .context("Transfer recovery information is missing")?,
        )
        .await
    } else {
        copy(
            &mut input,
            &mut output,
            control,
            &mut state,
            &mut checkpoints,
        )
        .await
    };
    let stopped = streamed.as_ref().is_err_and(no_reply);
    let closed = tidy(stopped, input.shutdown())
        .await
        .context("Closing the remote reader");
    let unchanged = match (&streamed, &checkpoints) {
        (Ok(_), Some(checkpoint)) => match sftp.symlink_metadata(source).await {
            Ok(current) => remote_identity(&current)
                .context("The server no longer reports the source size")
                .and_then(|identity| checkpoint.verify_source(identity)),
            Err(error) => Err(error).context("Inspecting the remote download source"),
        },
        _ => Ok(()),
    };
    let (bytes, digest) = match streamed.and_then(|bytes| closed.and(unchanged).map(|()| bytes)) {
        Ok(bytes) => bytes,
        Err(error) => {
            if !control.is_cancelled()
                && checkpoints
                    .as_ref()
                    .is_some_and(|checkpoint| checkpoint.offset() > 0)
                && let Some(path) = temporary
            {
                path.keep()
                    .context("Keeping the incomplete download for later")?;
            }
            return Err(error);
        }
    };
    let finalized: Result<()> = async {
        output
            .sync_all()
            .await
            .context("Saving the incomplete download")?;
        ensure!(
            output.metadata().await?.len() == bytes,
            "Incomplete local download"
        );
        if control.verify_download {
            let actual = remote_digest(sftp, source, control).await?;
            ensure!(
                actual.0 == bytes && Some(actual.1) == digest,
                "The download source changed during transfer"
            );
        }
        Ok(())
    }
    .await;
    if let Err(error) = finalized {
        if checkpoints
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.offset() > 0)
            && let Some(path) = temporary
        {
            path.keep()
                .context("Keeping the incomplete download for later")?;
        }
        return Err(error);
    }
    let opened = if saved.is_some() || ranged {
        if checkpoints
            .as_ref()
            .is_some_and(Checkpoints::checks_partial)
        {
            output.rewind().await?;
            checkpoints
                .as_ref()
                .context("Transfer recovery information is missing")?
                .verify_partial(&mut output, control)
                .await?;
        }
        Some(output.into_std().await)
    } else {
        drop(output);
        None
    };

    let destination = destination.to_owned();
    let display_destination = display_destination.to_owned();
    control.begin_publication(&mut state).await?;
    if let DestinationPolicy::IfUnchanged {
        source: expected,
        target,
    } = policy
    {
        let paths = TransferPaths::Download {
            local: destination.clone(),
            remote: source.clone(),
        };
        if paths.stamps(sftp).await != (expected, target) {
            return Err(TransferIssue::DestinationExists.into());
        }
    }
    tokio::task::spawn_blocking(move || {
        let parent =
            std::fs::File::open(&directory).context("Opening the local destination directory")?;
        let partial_path = if let Some(opened) = &opened {
            let path = directory.join(partial.file_name().context("Missing partial filename")?);
            let current = std::fs::symlink_metadata(&path)?;
            let expected = opened.metadata()?;
            ensure!(
                current.is_file()
                    && current.ino() == expected.ino()
                    && current.dev() == expected.dev(),
                "The incomplete download moved during the transfer"
            );
            match temporary {
                Some(temp) => temp,
                None => tempfile::TempPath::try_from_path(path)?,
            }
        } else {
            temporary.context("The incomplete download is missing")?
        };
        let publication = match policy {
            DestinationPolicy::KeepExisting => partial_path.persist_noclobber(&destination),
            _ => partial_path.persist(&destination),
        };
        if let Err(failure) = publication {
            let result = if policy == DestinationPolicy::KeepExisting
                && failure.error.kind() == std::io::ErrorKind::AlreadyExists
            {
                Err(TransferIssue::DestinationExists.into())
            } else {
                Err(failure.error).context("Finalizing the download")
            };
            if let Err(cleanup) = failure.path.close() {
                return result.context(format!(
                    "Could not remove the incomplete local file: {cleanup}"
                ));
            }
            return result;
        }
        parent
            .sync_all()
            .map_err(|cause| TransferIssue::LocalPublicationUncertain {
                destination: display_destination,
                cause,
            })?;
        Ok(())
    })
    .await??;
    Ok(bytes)
}

#[cfg(feature = "transfer-metrics")]
#[derive(Debug, Default)]
struct CopyMetrics {
    chunks: usize,
    max_chunk: usize,
    read: std::time::Duration,
    write: std::time::Duration,
    flush: std::time::Duration,
    journal: std::time::Duration,
}

async fn copy(
    input: &mut (impl AsyncRead + Unpin),
    output: &mut (impl AsyncWrite + Unpin + Send),
    control: &TransferControl,
    state: &mut watch::Receiver<State>,
    checkpoints: &mut Option<Checkpoints>,
) -> Result<(u64, Option<[u8; 32]>)> {
    // Compile timing out of normal builds, including the benchmark's timed runs.
    #[cfg(feature = "transfer-metrics")]
    let mut metrics = CopyMetrics::default();
    macro_rules! measure {
        ($field:ident, $operation:expr) => {{
            #[cfg(feature = "transfer-metrics")]
            let start = std::time::Instant::now();
            let result = $operation.await;
            #[cfg(feature = "transfer-metrics")]
            {
                metrics.$field += start.elapsed();
            }
            result
        }};
    }
    let mut extra = (checkpoints.is_none()
        && (control.verify_download || control.edit_digest.is_some()))
    .then(Sha256::new);
    let mut buf = vec![0; control.buffer_size];
    let mut bytes = checkpoints.as_ref().map_or(0, Checkpoints::offset);
    if bytes != 0 {
        control.bytes.send_replace(bytes);
    }
    loop {
        control.checkpoint_with(state, Some(output)).await?;
        let allowed = match &control.throttle {
            Some(throttle) => throttle.grant(buf.len()).await,
            None => buf.len(),
        };
        let count =
            measure!(read, input.read(&mut buf[..allowed])).context("Reading transfer data")?;
        if count == 0 {
            if let Some(checkpoint) = checkpoints {
                checkpoint.verify(bytes)?;
            }
            let digest = checkpoints
                .as_ref()
                .map(Checkpoints::digest)
                .or_else(|| extra.map(|h| h.finalize().into()));
            if let (Some(result), Some(value)) = (&control.edit_digest, digest) {
                let _ = result.set(value);
            }
            // Tokio may defer a write error until flush, even when sync_all succeeds.
            measure!(flush, output.flush()).context("Flushing the completed transfer")?;
            #[cfg(feature = "transfer-metrics")]
            eprintln!("{metrics:?}");
            return Ok((bytes, digest));
        }
        control.checkpoint_with(state, Some(output)).await?;
        measure!(write, output.write_all(&buf[..count])).context("Writing transfer data")?;
        #[cfg(feature = "transfer-metrics")]
        {
            metrics.chunks += 1;
            metrics.max_chunk = metrics.max_chunk.max(count);
        }
        if let Some(hash) = &mut extra {
            hash.update(&buf[..count]);
        }
        bytes += count as u64;
        control.bytes.send_replace(bytes);
        if let Some(checkpoint) = checkpoints {
            checkpoint.feed(&buf[..count]);
            if checkpoint.due(bytes) {
                measure!(flush, output.flush())
                    .context("Saving the incomplete file and transfer progress")?;
                measure!(journal, checkpoint.record(bytes, control))?;
            }
        }
    }
}

/// A local source's size and modification time.
async fn local_identity(file: &File) -> Result<SourceIdentity> {
    let metadata = file
        .metadata()
        .await
        .context("Inspecting the local upload source")?;
    Ok(local_metadata(&metadata))
}

fn local_metadata(metadata: &std::fs::Metadata) -> SourceIdentity {
    SourceIdentity {
        size: metadata.len(),
        modified: Some(metadata.mtime()),
        local: Some((
            metadata.dev(),
            metadata.ino(),
            metadata.mtime_nsec(),
            metadata.ctime(),
            metadata.ctime_nsec(),
        )),
    }
}

/// A remote source's size and modification time, if the server reports its size.
fn remote_identity(metadata: &FileAttributes) -> Option<SourceIdentity> {
    Some(SourceIdentity {
        size: metadata.size?,
        modified: metadata.mtime.map(i64::from),
        local: None,
    })
}

fn remote_parent(path: &RemotePath) -> Result<RemotePath> {
    let bytes = path.as_bytes();
    ensure!(!bytes.contains(&0), "Remote paths cannot contain NUL bytes");
    let separator = bytes.iter().rposition(|byte| *byte == b'/');
    let (parent, name) = match separator {
        Some(index) => (&bytes[..index.max(1)], &bytes[index + 1..]),
        None => (b".".as_slice(), bytes),
    };
    require_basename(name)?;
    Ok(RemotePath::from(parent))
}

#[cfg(test)]
mod sleeping_disk;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn final_buffered_write_failure_prevents_completion() -> Result<()> {
        // /dev/full accepts the open but fails the actual asynchronous write.
        let mut output = File::options().write(true).open("/dev/full").await?;
        let control = TransferControl::default();
        let mut state = control.state.subscribe();
        let error = copy(
            &mut &b"short final chunk"[..],
            &mut output,
            &control,
            &mut state,
            &mut None,
        )
        .await
        .unwrap_err();
        assert!(error.downcast_ref::<std::io::Error>().is_some());
        Ok(())
    }
}
