use std::collections::{HashMap, HashSet};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QString, QStringList, QVariant};
use fileclaw_sftp::browser::{BrowserSession, SiteIdentity};
use fileclaw_sftp::files::{EntryKind, is_basename};
use fileclaw_sftp::transfer::{
    DestinationPolicy, FileStamp, TransferControl, TransferIssue, TransferPaths, TransferRequest,
    TransferResult,
};
use tokio::sync::watch;
use uuid::Uuid;

use crate::{ffi, runtime};

mod edits;

use fileclaw_core::edits::Registry;
use fileclaw_core::queue::{
    Speed, can_requeue, next_job, remove_inactive, reset_job, transfer_failure,
};
use fileclaw_core::store::{
    Attempt, Burst, ConflictAction, ConflictDefaults, ConflictHandling, Job, JobKind, Limits,
    Priority, State, Store, TransferOptions,
};
use fileclaw_sftp::local_names;
use fileclaw_sftp::throttle::Throttle;

#[derive(Default)]
pub(super) struct Queue {
    store: Option<Arc<Store>>,
    active: HashMap<Uuid, Active>,
    remove_after_stop: HashSet<Uuid>,
    auto_remove_successful: bool,
    sessions: HashMap<i32, (Arc<BrowserSession>, Option<i32>)>,
    /// Speed limits shared by every transfer in each direction, across all tabs.
    download_throttle: Arc<Throttle>,
    upload_throttle: Arc<Throttle>,
    /// Show the speed over the last two seconds instead of the average since the start.
    momentary: bool,
    edits: Registry,
    /// Jobs changed since the rows were last published. While transfers run, progress
    /// sampling publishes them, so a burst of small files does not rebuild every row for
    /// each file.
    rows_stale: bool,
    /// The rows last published, the position of each job in them, and how many jobs
    /// share each conflict batch, so progress can replace only the rows of running jobs.
    published: QList<QVariant>,
    groups: [QList<QVariant>; 3],
    /// Each job's position in `published`, its category and its position in that group.
    positions: HashMap<Uuid, (isize, usize, isize)>,
    batches: HashMap<Uuid, usize>,
    /// The rows of jobs that are neither running nor folders, by job, for reuse while
    /// nothing they show has changed: a long queue then rebuilds only what changed.
    cached_rows: HashMap<Uuid, CachedRow>,
}

/// A built row and everything it was built from, apart from the running transfer and
/// folder progress that only running jobs and folders have.
struct CachedRow {
    job: Job,
    processing: bool,
    matching_site: bool,
    /// Whether other jobs share its conflict batch: the row shows only that.
    shares_batch: bool,
    category: usize,
    row: QVariant,
}

/// Whether other jobs share the conflict batch of `job`, so a batch action applies.
fn shares_batch(job: &Job, batches: &HashMap<Uuid, usize>) -> bool {
    job.conflict
        .batch
        .and_then(|batch| batches.get(&batch))
        .is_some_and(|count| *count > 1)
}

/// The categories of `Queue::groups`, published as `queuedTransfers`, `failedTransfers`
/// and `successfulTransfers`.
const CATEGORIES: [&str; 3] = ["queued", "failed", "successful"];

struct Active {
    paths: TransferPaths,
    folder: Option<Uuid>,
    control: TransferControl,
    cancelling: bool,
    session: Arc<BrowserSession>,
    completion: watch::Receiver<bool>,
    bytes: u64,
    progress: watch::Receiver<u64>,
    sampled_at: Instant,
    /// When the transfer began, for the elapsed time.
    started: Instant,
    speed: Speed,
    publishing: bool,
    paused: bool,
}

impl Active {
    fn cancel(&mut self) {
        if self.control.cancel() {
            self.cancelling = true;
        }
    }
}

#[derive(Default)]
struct FolderProgress {
    total: usize,
    done: usize,
    failed: usize,
    can_cancel: bool,
    can_prioritize: bool,
}

impl FolderProgress {
    fn record(&mut self, job: &Job) {
        self.total += 1;
        match job.state {
            State::Waiting => {
                self.can_cancel = true;
                self.can_prioritize = true;
            }
            State::Active(_) => self.can_cancel = true,
            State::Succeeded { .. } | State::Skipped => self.done += 1,
            _ => self.failed += 1,
        }
    }

    fn status(&self, skipped: usize) -> (&'static str, String) {
        let category = if self.done + self.failed < self.total {
            "queued"
        } else if self.failed > 0 {
            "failed"
        } else {
            "successful"
        };
        let mut status = format!("{} of {} folder entries complete", self.done, self.total);
        if self.failed > 0 {
            status.push_str(&format!(" · {} need attention", self.failed));
        }
        if skipped > 0 {
            status.push_str(&format!(
                " · {skipped} symbolic links or special entries skipped"
            ));
        }
        (category, status)
    }
}

impl Queue {
    pub(super) fn retire_session(
        &mut self,
        session: &Arc<BrowserSession>,
    ) -> Vec<watch::Receiver<bool>> {
        self.active
            .values_mut()
            .filter(|active| Arc::ptr_eq(&active.session, session))
            .map(|active| {
                active.cancel();
                active.completion.clone()
            })
            .collect()
    }

    pub(super) fn cancel_active(&mut self) {
        self.active.values_mut().for_each(Active::cancel);
    }

    fn store(&self) -> Result<&Arc<Store>> {
        self.store
            .as_ref()
            .context("The transfer queue is unavailable")
    }

    fn eligible(
        &self,
        site: &SiteIdentity,
        site_limit: Option<i32>,
        jobs: &[Job],
        limits: Limits,
    ) -> Option<Job> {
        let active = self
            .active
            .values()
            .map(|worker| (&worker.paths, worker.session.identity()))
            .collect::<Vec<_>>();
        next_job(jobs, site, site_limit, limits, &active).cloned()
    }

    fn connected_to(&self, site: &SiteIdentity) -> bool {
        self.sessions
            .values()
            .any(|(session, _)| session.identity() == site)
    }

    fn rows(&mut self, processing: bool, jobs: Vec<Job>) -> (QVariant, [QVariant; 3]) {
        let mut folders = HashMap::<Uuid, FolderProgress>::new();
        let mut batches = HashMap::<Uuid, usize>::new();
        for job in &jobs {
            if let Some(batch) = job.conflict.batch.filter(|_| job.accepts_batch_action()) {
                *batches.entry(batch).or_default() += 1;
            }
            if let Some(folder) = job.kind.parent() {
                folders.entry(folder).or_default().record(job);
            }
        }
        let mut rows = QList::<QVariant>::default();
        rows.reserve(jobs.len() as isize);
        let mut groups: [QList<QVariant>; 3] = Default::default();
        let mut positions = HashMap::with_capacity(jobs.len());
        for (position, job) in jobs.into_iter().enumerate() {
            let id = job.id;
            let folder = folders.get(&id);
            let (category, row) = if folder.is_some() || self.active.contains_key(&job.id) {
                self.row(processing, &job, folder, &batches)
            } else {
                let matching_site = self.connected_to(&job.site);
                let shares_batch = shares_batch(&job, &batches);
                match self.cached_rows.get(&id) {
                    Some(entry)
                        if entry.processing == processing
                            && entry.matching_site == matching_site
                            && entry.shares_batch == shares_batch
                            && entry.job == job =>
                    {
                        (entry.category, entry.row.clone())
                    }
                    _ => {
                        let (category, row) = self.row(processing, &job, None, &batches);
                        let entry = CachedRow {
                            job,
                            processing,
                            matching_site,
                            shares_batch,
                            category,
                            row: row.clone(),
                        };
                        self.cached_rows.insert(id, entry);
                        (category, row)
                    }
                }
            };
            positions.insert(id, (position as isize, category, groups[category].len()));
            groups[category].append_clone(&row);
            rows.append(row);
        }
        self.published = rows;
        self.groups = groups;
        self.positions = positions;
        self.batches = batches;
        // Forget the rows of jobs that left the queue.
        let positions = &self.positions;
        self.cached_rows.retain(|id, _| positions.contains_key(id));
        self.published_values()
    }

    /// `transferRows`, then the rows of each category, for the rows last built.
    fn published_values(&self) -> (QVariant, [QVariant; 3]) {
        (
            QVariant::from(&self.published),
            self.groups.each_ref().map(QVariant::from),
        )
    }

    /// The published rows with those of running jobs rebuilt, or None when a running
    /// job has no row yet. Progress changes only those rows.
    fn refresh_active(
        &mut self,
        processing: bool,
        store: &Store,
    ) -> Option<(QVariant, [QVariant; 3])> {
        let mut changes = Vec::with_capacity(self.active.len());
        for id in self.active.keys() {
            let (position, category, index) = *self.positions.get(id)?;
            let job = store.job(*id)?;
            // A running job is never an expanded folder, so it has no folder progress.
            let (now, row) = self.row(processing, &job, None, &self.batches);
            // A row that changes tabs needs every position recomputed.
            if now != category {
                return None;
            }
            changes.push((position, category, index, row));
        }
        for (position, category, index, row) in changes {
            self.published.remove(position);
            self.published.insert_clone(position, &row);
            self.groups[category].remove(index);
            self.groups[category].insert(index, row);
        }
        Some(self.published_values())
    }

    fn row(
        &self,
        processing: bool,
        job: &Job,
        folder: Option<&FolderProgress>,
        batches: &HashMap<Uuid, usize>,
    ) -> (usize, QVariant) {
        let folder_status = match job.state {
            State::Expanded { skipped } => Some(folder.map_or_else(
                || FolderProgress::default().status(skipped),
                |progress| progress.status(skipped),
            )),
            _ => None,
        };
        let matching_site = self.connected_to(&job.site);
        let active = self.active.get(&job.id);
        let cancelling = active.is_some_and(|active| active.cancelling);
        let publishing = active.is_some_and(|active| active.control.is_publishing());
        let paused = active.is_some_and(|active| active.control.is_paused());
        let (category, status) = match &job.state {
            State::Waiting if !matching_site => ("queued", "Waiting for the original site"),
            State::Waiting if job.priority != Priority::Normal => {
                ("queued", queued_at(job.priority))
            }
            State::Waiting => ("queued", "Queued"),
            State::Active(_) if active.is_none() => ("failed", "Transfer outcome needs review"),
            State::Active(_) if cancelling => ("queued", "Cancelling"),
            State::Active(_) if publishing => ("queued", "Finalizing"),
            State::Active(_) if paused => ("queued", "Paused"),
            State::Active(_) if !processing => ("queued", "Pausing"),
            State::Active(_) if matches!(job.kind, JobKind::Folder) => {
                ("queued", "Scanning folder")
            }
            State::Active(_) => ("queued", "Transferring"),
            State::Expanded { .. } => folder_status.as_ref().map_or(
                ("failed", "Folder entries are unavailable"),
                |(category, status)| (*category, status.as_str()),
            ),
            State::Succeeded { .. } => ("successful", "Completed"),
            State::Failed(reason) | State::Uncertain { reason, .. } => ("failed", reason.as_str()),
            State::Interrupted { reason, .. } => (
                "failed",
                reason
                    .as_deref()
                    .unwrap_or("Interrupted before publication"),
            ),
            State::Cancelled => ("failed", "Cancelled"),
            State::Skipped => ("failed", "Skipped"),
            State::Conflict { replace: true, .. } => ("failed", "Destination already exists"),
            State::Conflict { replace: false, .. } => {
                ("failed", "The server cannot safely replace the destination")
            }
        };
        let (direction, source, destination) = match &job.paths {
            TransferPaths::Upload { local, remote } => {
                ("Upload", local.to_string_lossy(), remote.to_string_lossy())
            }
            TransferPaths::Download { remote, local } => (
                "Download",
                remote.to_string_lossy(),
                local.to_string_lossy(),
            ),
        };
        let bytes = match job.state {
            State::Succeeded { bytes } => bytes,
            _ => active.map_or(0, |item| item.bytes),
        };
        let rate = active.map_or(0.0, |item| item.speed.rate(self.momentary));
        // Speed in bytes per second and seconds left; QML formats both.
        let (speed, remaining) =
            if rate > 0.0 && processing && matches!(job.state, State::Active(_)) {
                let remaining = job.size.map_or_else(String::new, |total| {
                    format!("{:.0}", (total.saturating_sub(bytes) as f64 / rate).ceil())
                });
                (format!("{rate:.0}"), remaining)
            } else {
                (String::new(), String::new())
            };
        // Whole seconds since the transfer began, while it runs.
        let elapsed = active
            .filter(|_| matches!(job.state, State::Active(_)))
            .map_or_else(String::new, |item| {
                item.sampled_at
                    .saturating_duration_since(item.started)
                    .as_secs()
                    .to_string()
            });
        let partials = job
            .retained_partials
            .iter()
            .map(Vec::as_slice)
            .chain(job.state.partial())
            .map(String::from_utf8_lossy)
            .collect::<Vec<_>>()
            .join("\n");
        // An existing destination's details, for the conflict prompt.
        let (source_stamp, target_stamp) = match job.state {
            State::Conflict { source, target, .. } => (source, target),
            _ => Default::default(),
        };
        let stamp = |value: Option<i64>| value.map_or_else(String::new, |value| value.to_string());
        let mut row = QMap::<QMapPair_QString_QVariant>::default();
        for (key, value) in [
            ("priority", job.priority.key().into()),
            (
                "sourceSize",
                stamp(source_stamp.size.map(|size| size as i64)),
            ),
            ("sourceModified", stamp(source_stamp.modified)),
            (
                "targetSize",
                stamp(target_stamp.size.map(|size| size as i64)),
            ),
            ("targetModified", stamp(target_stamp.modified)),
            ("id", job.id.to_string()),
            ("category", category.into()),
            ("direction", direction.into()),
            ("source", source.into_owned()),
            ("destination", destination.into_owned()),
            ("site", job.site.label()),
            ("status", status.into()),
            (
                "conflictAction",
                job.conflict
                    .batch
                    .map_or("", |_| job.conflict.action.key())
                    .into(),
            ),
            ("speed", speed),
            ("remaining", remaining),
            ("elapsed", elapsed),
            ("bytes", bytes.to_string()),
            ("partials", partials),
            (
                "total",
                job.size.map_or_else(String::new, |size| size.to_string()),
            ),
        ] {
            row.insert(QString::from(key), QVariant::from(&QString::from(value)));
        }
        for (key, value) in [
            ("isDirectory", job.kind.is_directory()),
            (
                "canRemove",
                !matches!(job.state, State::Active(_) | State::Expanded { .. }),
            ),
            (
                "canCancel",
                folder.is_some_and(|group| group.can_cancel)
                    || !cancelling
                        && !publishing
                        && matches!(job.state, State::Waiting | State::Active(_)),
            ),
            ("canRequeue", can_requeue(job)),
            ("canRetry", matching_site && job.state.restartable()),
            (
                "canResume",
                matching_site
                    && matches!(
                        job.state,
                        State::Interrupted {
                            checkpoint: Some(_),
                            ..
                        }
                    ),
            ),
            (
                "canPrioritize",
                folder.is_some_and(|group| group.can_prioritize)
                    || matches!(job.state, State::Waiting | State::Active(_)),
            ),
            (
                "interrupted",
                matches!(job.state, State::Interrupted { .. }),
            ),
            ("canResolve", matches!(job.state, State::Conflict { .. })),
            ("canApplyBatch", shares_batch(job, batches)),
            (
                "canReplace",
                matches!(job.state, State::Conflict { replace: true, .. }),
            ),
        ] {
            row.insert(QString::from(key), QVariant::from(&value));
        }
        let group = CATEGORIES
            .iter()
            .position(|name| *name == category)
            .unwrap_or(1);
        (group, QVariant::from(&row))
    }
}

impl ffi::ConnectionBrowser {
    // QML supplies a distinct, live tab on the GUI thread. Never retain a QObject pointer.
    pub(super) unsafe fn attach_session(mut self: Pin<&mut Self>, tab: *mut Self, id: i32) {
        let Some(tab) = (unsafe { tab.as_ref() }) else {
            return;
        };
        let Some(session) = tab.rust().session.clone() else {
            return;
        };
        self.as_mut()
            .rust_mut()
            .transfers
            .sessions
            .insert(id, (session, tab.rust().active_site_limit));
        self.dispatch_transfer();
    }

    pub(super) fn detach_session(mut self: Pin<&mut Self>, id: i32) {
        let Some((session, _)) = self.as_mut().rust_mut().transfers.sessions.remove(&id) else {
            return;
        };
        let completions = self.as_mut().rust_mut().transfers.retire_session(&session);
        if let Ok(runtime) = runtime() {
            runtime.spawn(async move {
                for mut completion in completions {
                    let _ = completion.wait_for(|done| *done).await;
                }
                session.disconnect().await;
            });
        }
        self.dispatch_transfer();
    }

    pub(super) unsafe fn queue_selection(
        mut self: Pin<&mut Self>,
        tab: *mut Self,
        local: *mut ffi::LocalBrowser,
        ids: &QStringList,
        external: bool,
        upload: bool,
        start: bool,
    ) {
        if !*self.queue_ready() {
            return;
        }
        // Qt passes a live object on the GUI thread. Copy its selection and paths within this call.
        let Some(local) = (unsafe { local.as_ref() }) else {
            return;
        };
        let Some(tab) = (unsafe { tab.as_ref() }) else {
            return;
        };
        match self.prepare_jobs(tab, local, ids, external, upload) {
            Ok(jobs) => {
                self.as_mut().set_transfer_error(QString::default());
                let saved = self.rust().transfers.store().and_then(|store| {
                    store.edit(|stored| {
                        stored.extend(jobs);
                        Ok(())
                    })
                });
                if let Err(error) = saved {
                    self.storage_error(error);
                    return;
                }
                if start {
                    self.as_mut().set_processing(true);
                    for active in self.rust().transfers.active.values() {
                        active.control.resume();
                    }
                }
                self.dispatch_transfer();
            }
            Err(error) => self.set_transfer_error(QString::from(format!(
                "Could not queue transfer · {error:#}"
            ))),
        }
    }

    fn prepare_jobs(
        &self,
        tab: &Self,
        local: &ffi::LocalBrowser,
        ids: &QStringList,
        external: bool,
        upload: bool,
    ) -> Result<Vec<Job>> {
        ensure!(
            !*tab.busy(),
            "Wait for the remote directory to finish loading"
        );
        ensure!(!ids.is_empty(), "Select files or folders to transfer");
        let state = tab.rust();
        let session = state.session.as_ref().context("Connect to an SFTP site")?;
        ensure!(!tab.remote_path().is_empty(), "Open a remote directory");
        let local_dir = local.transfer_directory()?;
        let remote_dir = &state.current_path;
        let batch = Uuid::new_v4();
        let defaults = self.rust().transfers.store()?.conflict_defaults();
        let options = self.rust().transfers.store()?.options();
        // Folder downloads check each level as they expand; a file is named here.
        let windows_rules = !upload && !external && local_names::uses_windows_rules(local_dir);
        let conflict_action = if upload {
            defaults.uploads
        } else {
            defaults.downloads
        };
        ids.iter()
            .map(|id| {
                let (paths, size, kind) = if external {
                    ensure!(upload, "Only local uploads are supported");
                    let path = PathBuf::from(id.to_string());
                    let name = path.file_name().context("Choose a local file or folder")?;
                    ensure!(
                        path.is_absolute() && is_basename(name.as_bytes()),
                        "Invalid local path"
                    );
                    let metadata = path.symlink_metadata().context("Reading dropped item")?;
                    ensure!(
                        metadata.is_file() || metadata.is_dir(),
                        "Drop regular files or folders only"
                    );
                    (
                        TransferPaths::Upload {
                            remote: remote_dir.join(name.as_bytes()),
                            local: path,
                        },
                        metadata.is_file().then_some(metadata.len()),
                        if metadata.is_file() {
                            EntryKind::File
                        } else {
                            EntryKind::Directory
                        },
                    )
                } else if upload {
                    let entry = local.transfer_entry(id)?;
                    let (source, kind, size) = local.local_source(id)?;
                    ensure!(
                        matches!(kind, EntryKind::File | EntryKind::Directory),
                        "Select regular files or folders to upload"
                    );
                    ensure!(is_basename(entry.name.as_bytes()), "Invalid local filename");
                    (
                        TransferPaths::Upload {
                            local: source,
                            remote: remote_dir.join(entry.name.as_bytes()),
                        },
                        size,
                        kind,
                    )
                } else {
                    let entry = state.entries.entry(id)?;
                    let (remote, kind, size) = state.remote_source(id)?;
                    ensure!(
                        matches!(kind, EntryKind::File | EntryKind::Directory),
                        "Select regular files or folders to download"
                    );
                    let name = entry.name.as_bytes();
                    ensure!(is_basename(name), "Invalid remote filename");
                    let local_name =
                        local_names::local_name(name, windows_rules, options.replacement);
                    (
                        TransferPaths::Download {
                            remote,
                            local: local_dir.join(std::ffi::OsString::from_vec(local_name)),
                        },
                        size,
                        kind,
                    )
                };
                Ok(Job {
                    id: Uuid::new_v4(),
                    site: session.identity().clone(),
                    paths,
                    size,
                    // New transfers queue at normal priority, even when they start the queue.
                    priority: Priority::Normal,
                    policy: DestinationPolicy::KeepExisting,
                    state: State::Waiting,
                    kind: if kind == EntryKind::Directory {
                        JobKind::Folder
                    } else {
                        JobKind::File
                    },
                    conflict: ConflictHandling::new(batch, conflict_action),
                    retained_partials: Vec::new(),
                    resume: None,
                })
            })
            .collect()
    }

    pub(super) fn stop_transfers(mut self: Pin<&mut Self>) {
        self.as_mut().set_processing(false);
        self.as_mut().rust_mut().transfers.cancel_active();
        self.publish_transfers();
    }

    pub(super) fn process_queue(mut self: Pin<&mut Self>, processing: bool) {
        if !*self.queue_ready() {
            return;
        }
        self.as_mut().set_processing(processing);
        for active in self.rust().transfers.active.values() {
            if processing {
                active.control.resume();
            } else {
                active.control.pause();
            }
        }
        self.dispatch_transfer();
    }

    pub(super) fn initialize_queue(self: Pin<&mut Self>, directory: &QString) {
        let path = PathBuf::from(directory.to_string());
        let qt_thread = self.qt_thread();
        let Ok(runtime) = runtime() else {
            self.storage_error(anyhow::anyhow!("Could not start background work"));
            return;
        };
        runtime.spawn_blocking(move || {
            let opened = Store::open(path);
            let _ = qt_thread.queue(move |mut object| match opened {
                Ok(store) => {
                    object
                        .as_mut()
                        .publish_settings(store.limits(), store.conflict_defaults());
                    object.as_mut().publish_options(store.options());
                    object.as_mut().rust_mut().transfers.store = Some(Arc::new(store));
                    object.as_mut().set_queue_ready(true);
                    object.dispatch_transfer();
                }
                Err(error) => object.storage_error(error),
            });
        });
    }

    pub(super) fn cancel_transfer(mut self: Pin<&mut Self>, id: &QString) {
        let Ok(id) = Uuid::parse_str(&id.to_string()) else {
            return;
        };
        let mut state = self.as_mut().rust_mut();
        if let Some(active) = state.transfers.active.get_mut(&id) {
            active.cancel();
            self.publish_transfers();
            return;
        }
        for active in state
            .transfers
            .active
            .values_mut()
            .filter(|active| active.folder == Some(id))
        {
            active.cancel();
        }
        self.edit_queue(|job| {
            if (job.id == id || job.kind.parent() == Some(id))
                && matches!(job.state, State::Waiting)
            {
                job.state = State::Cancelled;
            }
        });
    }

    pub(super) fn retry_transfer(self: Pin<&mut Self>, id: &QString) {
        let Ok(id) = Uuid::parse_str(&id.to_string()) else {
            return;
        };
        let sites = self.rust().transfers.sessions.clone();
        self.edit_job(id, |job| {
            ensure!(
                sites
                    .values()
                    .any(|(session, _)| session.identity() == &job.site),
                "Reconnect to the original site before retrying"
            );
            job.retry()
        });
    }

    pub(super) fn resume_transfer(self: Pin<&mut Self>, id: &QString) {
        let Ok(id) = Uuid::parse_str(&id.to_string()) else {
            return;
        };
        let sites = self.rust().transfers.sessions.clone();
        self.edit_job(id, |job| {
            ensure!(
                sites
                    .values()
                    .any(|(session, _)| session.identity() == &job.site),
                "Reconnect to the original site before resuming"
            );
            job.resume_from_checkpoint()
        });
    }

    pub(super) fn set_auto_remove_successful(mut self: Pin<&mut Self>, enabled: bool) {
        self.as_mut().rust_mut().transfers.auto_remove_successful = enabled;
    }

    pub(super) fn stop_and_remove_all(mut self: Pin<&mut Self>) {
        self.as_mut().set_processing(false);
        {
            let mut state = self.as_mut().rust_mut();
            let queue = &mut state.transfers;
            queue.cancel_active();
            queue.remove_after_stop.extend(queue.active.keys().copied());
        }
        let result = self.rust().transfers.store().and_then(|store| {
            store.edit(|jobs| {
                let waiting = jobs
                    .iter()
                    .filter(|job| matches!(job.state, State::Waiting))
                    .map(|job| job.id)
                    .collect();
                remove_inactive(jobs, &waiting);
                Ok(())
            })
        });
        self.after_job_edit(result);
    }

    pub(super) fn requeue_transfers(self: Pin<&mut Self>, ids: &QStringList) {
        let ids: HashSet<_> = ids
            .iter()
            .filter_map(|id| Uuid::parse_str(&id.to_string()).ok())
            .collect();
        let mut batches = HashMap::new();
        self.edit_queue(|job| {
            if ids.contains(&job.id) && can_requeue(job) {
                let batch = *batches
                    .entry(job.conflict.batch)
                    .or_insert_with(Uuid::new_v4);
                reset_job(job, batch);
            }
        });
    }

    /// Removes the jobs `ids` and the files of any folders among them. Running transfers
    /// are stopped and leave the queue once they have stopped.
    pub(super) fn remove_transfers(mut self: Pin<&mut Self>, ids: &QStringList) {
        let mut ids: HashSet<_> = ids
            .iter()
            .filter_map(|id| Uuid::parse_str(&id.to_string()).ok())
            .collect();
        let jobs = self
            .rust()
            .transfers
            .store
            .as_ref()
            .map(|store| store.jobs())
            .unwrap_or_default();
        // Folders take their entries, and folders within them, along.
        loop {
            let before = ids.len();
            let children: Vec<_> = jobs
                .iter()
                .filter(|job| {
                    job.kind
                        .parent()
                        .is_some_and(|parent| ids.contains(&parent))
                })
                .map(|job| job.id)
                .collect();
            ids.extend(children);
            if ids.len() == before {
                break;
            }
        }
        {
            let mut state = self.as_mut().rust_mut();
            let queue = &mut state.transfers;
            let mut stopping = Vec::new();
            for (id, active) in queue.active.iter_mut().filter(|(id, _)| ids.contains(id)) {
                active.cancel();
                stopping.push(*id);
            }
            queue.remove_after_stop.extend(stopping);
        }
        let result = self.rust().transfers.store().and_then(|store| {
            store.edit(|jobs| {
                remove_inactive(jobs, &ids);
                Ok(())
            })
        });
        self.after_job_edit(result);
    }

    pub(super) fn clear_queue(self: Pin<&mut Self>) -> i32 {
        let mut kept = 0;
        let result = self.rust().transfers.store().and_then(|store| {
            store.edit(|jobs| {
                let ids = jobs.iter().map(|job| job.id).collect();
                remove_inactive(jobs, &ids);
                kept = jobs
                    .iter()
                    .filter(|job| matches!(job.state, State::Active(_)))
                    .count();
                Ok(())
            })
        });
        self.after_job_edit(result);
        kept as i32
    }

    pub(super) fn set_transfer_conflict_action(
        self: Pin<&mut Self>,
        ids: &QStringList,
        action: &QString,
    ) {
        let Ok(action) = ConflictAction::from_key(&action.to_string()) else {
            return;
        };
        let ids: HashSet<_> = ids
            .iter()
            .filter_map(|id| Uuid::parse_str(&id.to_string()).ok())
            .collect();
        self.edit_queue(|job| {
            if (ids.contains(&job.id) || job.kind.parent().is_some_and(|id| ids.contains(&id)))
                && job.conflict.batch.is_some()
                && matches!(job.state, State::Waiting)
            {
                job.conflict.action = action;
                job.policy = DestinationPolicy::KeepExisting;
            }
        });
    }

    /// Sets the priority of `ids`, a level key such as "high".
    pub(super) fn set_transfer_priorities(
        self: Pin<&mut Self>,
        ids: &QStringList,
        level: &QString,
    ) {
        let Ok(level) = Priority::from_key(&level.to_string()) else {
            return;
        };
        let ids: HashSet<_> = ids
            .iter()
            .filter_map(|id| Uuid::parse_str(&id.to_string()).ok())
            .collect();
        self.edit_queue(|job| {
            if (ids.contains(&job.id) || job.kind.parent().is_some_and(|id| ids.contains(&id)))
                && matches!(
                    job.state,
                    State::Waiting | State::Active(_) | State::Expanded { .. }
                )
            {
                job.priority = level;
            }
        });
    }

    pub(super) fn resolve_transfer(
        self: Pin<&mut Self>,
        id: &QString,
        action: &QString,
        name: &QString,
        apply_batch: bool,
    ) {
        let Ok(id) = Uuid::parse_str(&id.to_string()) else {
            return;
        };
        let result = ConflictAction::from_key(&action.to_string()).and_then(|action| {
            self.rust().transfers.store()?.resolve_conflict(
                id,
                action,
                &name.to_string(),
                apply_batch,
            )
        });
        self.after_job_edit(result);
    }

    /// Resolves the conflict `id` with `action` and uses it for the other conflicts too: in
    /// the queue, in uploads and downloads or only in this transfer's direction, and unless
    /// `queue_only`, as the default for transfers queued later.
    pub(super) fn resolve_transfer_always(
        mut self: Pin<&mut Self>,
        id: &QString,
        action: &QString,
        name: &QString,
        queue_only: bool,
        direction_only: bool,
    ) {
        let Ok(uuid) = Uuid::parse_str(&id.to_string()) else {
            return;
        };
        let result = (|| {
            let action = ConflictAction::from_key(&action.to_string())?;
            let store = self.rust().transfers.store()?.clone();
            let upload = store
                .jobs()
                .iter()
                .find(|job| job.id == uuid)
                .map(|job| matches!(job.paths, TransferPaths::Upload { .. }))
                .context("The transfer is no longer available")?;
            let (uploads, downloads) = if direction_only {
                (upload, !upload)
            } else {
                (true, true)
            };
            store.resolve_conflict(uuid, action, &name.to_string(), false)?;
            store.apply_conflict_action(action, uploads, downloads)?;
            if !queue_only {
                let mut defaults = store.conflict_defaults();
                if uploads {
                    defaults.uploads = action;
                }
                if downloads {
                    defaults.downloads = action;
                }
                store.set_settings(store.limits(), defaults)?;
                Ok(Some((store.limits(), defaults)))
            } else {
                Ok(None)
            }
        })();
        match result {
            Ok(settings) => {
                if let Some((limits, defaults)) = settings {
                    self.as_mut().publish_settings(limits, defaults);
                }
                self.after_job_edit(Ok(()));
            }
            Err(error) => self.after_job_edit(Err(error)),
        }
    }

    fn edit_job(self: Pin<&mut Self>, id: Uuid, edit: impl FnOnce(&mut Job) -> Result<()>) {
        let result = self
            .rust()
            .transfers
            .store()
            .and_then(|store| store.change_job(id, edit));
        self.after_job_edit(result);
    }

    fn after_job_edit(self: Pin<&mut Self>, result: Result<()>) {
        match result {
            Ok(()) => self.dispatch_transfer(),
            Err(error) => {
                if self
                    .rust()
                    .transfers
                    .store()
                    .is_ok_and(|store| store.write_failed())
                {
                    self.storage_error(error);
                } else {
                    self.set_transfer_error(QString::from(format!(
                        "Could not update transfer · {error:#}"
                    )));
                }
            }
        }
    }

    fn edit_queue(self: Pin<&mut Self>, mut edit: impl FnMut(&mut Job)) {
        let result = self.rust().transfers.store().and_then(|store| {
            store.edit(|jobs| {
                jobs.iter_mut().for_each(&mut edit);
                Ok(())
            })
        });
        match result {
            Ok(()) => self.dispatch_transfer(),
            Err(error) => self.storage_error(error),
        }
    }

    pub(super) fn apply_transfer_settings(
        mut self: Pin<&mut Self>,
        transfers: i32,
        uploads: i32,
        downloads: i32,
        upload_action: &QString,
        download_action: &QString,
    ) {
        if !*self.queue_ready() {
            return;
        }
        let limits = Limits {
            transfers,
            uploads,
            downloads,
        };
        if let Err(error) = limits.validate() {
            self.report(format!("Could not set transfer limits · {error:#}"));
            return;
        }
        let defaults = (|| {
            Ok::<_, anyhow::Error>(ConflictDefaults {
                uploads: ConflictAction::from_key(&upload_action.to_string())?,
                downloads: ConflictAction::from_key(&download_action.to_string())?,
            })
        })();
        let defaults = match defaults {
            Ok(defaults) => defaults,
            Err(error) => {
                self.report(format!("Could not set file exists actions · {error:#}"));
                return;
            }
        };
        let result = self
            .rust()
            .transfers
            .store()
            .and_then(|store| store.set_settings(limits, defaults));
        match result {
            Ok(()) => {
                self.as_mut().publish_settings(limits, defaults);
                self.dispatch_transfer();
            }
            Err(error) => self.storage_error(error),
        }
    }

    pub(super) fn apply_transfer_options(
        self: Pin<&mut Self>,
        speed_limits: bool,
        download_kib: i32,
        upload_kib: i32,
        burst: i32,
        replacement: &QString,
        preallocate: bool,
    ) {
        if !*self.queue_ready() {
            return;
        }
        let options = (|| {
            let replacement = replacement.to_string();
            let mut characters = replacement.chars();
            let character = characters.next().context("Enter a replacement character")?;
            ensure!(
                characters.next().is_none(),
                "Enter a single replacement character"
            );
            Ok::<_, anyhow::Error>(TransferOptions {
                speed_limits,
                download_kib: u32::try_from(download_kib).unwrap_or(0),
                upload_kib: u32::try_from(upload_kib).unwrap_or(0),
                burst: Burst::from_index(burst)?,
                replacement: character,
                preallocate,
            })
        })();
        let result = options.and_then(|options| {
            self.rust()
                .transfers
                .store()?
                .set_options(options.clone())?;
            Ok(options)
        });
        match result {
            Ok(options) => self.publish_options(options),
            Err(error) => self.report(format!("Could not set transfer options · {error:#}")),
        }
    }

    pub(super) fn set_momentary_speed(mut self: Pin<&mut Self>, momentary: bool) {
        if self.rust().transfers.momentary != momentary {
            self.as_mut().rust_mut().transfers.momentary = momentary;
            self.publish_transfers();
        }
    }

    fn publish_options(mut self: Pin<&mut Self>, options: TransferOptions) {
        let queue = &self.rust().transfers;
        queue
            .download_throttle
            .set(options.rate(true), options.burst.duration());
        queue
            .upload_throttle
            .set(options.rate(false), options.burst.duration());
        self.as_mut().set_speed_limits(options.speed_limits);
        self.as_mut()
            .set_download_speed_limit(options.download_kib as i32);
        self.as_mut()
            .set_upload_speed_limit(options.upload_kib as i32);
        self.as_mut().set_burst_tolerance(options.burst.index());
        self.as_mut()
            .set_invalid_replacement(QString::from(options.replacement.to_string()));
        self.set_preallocate(options.preallocate);
    }

    fn publish_settings(mut self: Pin<&mut Self>, limits: Limits, defaults: ConflictDefaults) {
        self.as_mut().set_transfer_limit(limits.transfers);
        self.as_mut().set_upload_limit(limits.uploads);
        self.as_mut().set_download_limit(limits.downloads);
        self.as_mut()
            .set_upload_conflict_action(QString::from(defaults.uploads.key()));
        self.set_download_conflict_action(QString::from(defaults.downloads.key()));
    }

    fn prompt_conflict(self: Pin<&mut Self>, id: Uuid) {
        let Ok(store) = self.rust().transfers.store() else {
            return;
        };
        let jobs = store.jobs();
        let Some(job) = jobs.iter().find(|job| job.id == id) else {
            return;
        };
        let State::Conflict {
            replace,
            source,
            target,
        } = job.state
        else {
            return;
        };
        if !self.rust().transfers.connected_to(&job.site) {
            return;
        }
        let (upload, origin, destination) = match &job.paths {
            TransferPaths::Upload { local, remote } => {
                (true, local.to_string_lossy(), remote.to_string_lossy())
            }
            TransferPaths::Download { remote, local } => {
                (false, remote.to_string_lossy(), local.to_string_lossy())
            }
        };
        self.transfer_conflict(
            &QString::from(id.to_string()),
            &QString::from(destination.as_ref()),
            upload,
            replace,
            &QString::from(origin.as_ref()),
            &stamp_list(source, target),
        );
    }

    fn storage_error(mut self: Pin<&mut Self>, error: anyhow::Error) {
        self.as_mut().rust_mut().transfers.cancel_active();
        self.as_mut().set_processing(false);
        self.as_mut().set_queue_ready(false);
        self.as_mut()
            .set_transfer_error(QString::from(format!("Transfer queue · {error:#}")));
        self.publish_transfers();
    }

    pub(super) fn dispatch_transfer(self: Pin<&mut Self>) {
        self.dispatch(true);
    }

    /// Start every eligible job, then publish the rows. With `publish_now` false and
    /// transfers still running, the next progress sample publishes them instead.
    fn dispatch(mut self: Pin<&mut Self>, publish_now: bool) {
        if *self.processing() && *self.queue_ready() && !self.as_mut().start_eligible() {
            return;
        }
        if publish_now || self.rust().transfers.active.is_empty() {
            self.publish_transfers();
        } else {
            self.rust_mut().transfers.rows_stale = true;
        }
    }

    /// False after a storage error, which publishes the rows itself.
    fn start_eligible(mut self: Pin<&mut Self>) -> bool {
        let Ok(store) = self.rust().transfers.store().cloned() else {
            return true;
        };
        let Ok(runtime) = runtime() else { return true };
        // Choose across all connected sites in global priority and FIFO order.
        loop {
            let queue = &self.rust().transfers;
            let limits = store.limits();
            // Borrow the jobs: copying a long queue for every started transfer is slow.
            let candidate = store.with_jobs(|jobs| {
                queue
                    .sessions
                    .values()
                    .filter_map(|(session, limit)| {
                        let job = queue.eligible(session.identity(), *limit, jobs, limits)?;
                        let position = jobs.iter().position(|row| row.id == job.id)?;
                        Some((
                            std::cmp::Reverse(job.priority),
                            position,
                            job,
                            session.clone(),
                        ))
                    })
                    .min_by_key(|(level, position, ..)| (*level, *position))
            });
            let Some((_, _, job, session)) = candidate else {
                break;
            };
            if let Err(error) =
                self.as_mut()
                    .start_transfer(runtime, job, session.clone(), store.clone())
            {
                self.storage_error(error);
                return false;
            }
        }
        true
    }

    fn start_transfer(
        mut self: Pin<&mut Self>,
        runtime: &tokio::runtime::Runtime,
        job: Job,
        session: Arc<BrowserSession>,
        store: Arc<Store>,
    ) -> Result<()> {
        let id = job.id;
        store.change_job(id, |job| {
            job.state = State::Active(Attempt::from_checkpoint(job.resume.clone()));
            Ok(())
        })?;

        let journal = store.clone();
        let options = store.options();
        let download = matches!(job.paths, TransferPaths::Download { .. });
        let throttle = if download {
            self.rust().transfers.download_throttle.clone()
        } else {
            self.rust().transfers.upload_throttle.clone()
        };
        let mut control = TransferControl::with_journal(move |event| journal.record(id, event))
            .with_throttle(throttle)
            .with_preallocation(options.preallocate)
            .with_replacement(options.replacement);
        if let Some(checkpoint) = job.resume.clone() {
            control = control.resume_from(checkpoint);
        }
        let (completed, completion) = watch::channel(false);
        self.as_mut().rust_mut().transfers.active.insert(
            id,
            Active {
                paths: job.paths.clone(),
                folder: job.kind.parent(),
                control: control.clone(),
                cancelling: false,
                session: session.clone(),
                completion,
                bytes: 0,
                progress: control.progress(),
                sampled_at: Instant::now(),
                started: Instant::now(),
                speed: Speed::new(Instant::now()),
                publishing: false,
                paused: false,
            },
        );

        let qt_thread = self.qt_thread();
        runtime.spawn(async move {
            let request = match &job.kind {
                JobKind::File => TransferRequest::File,
                JobKind::Folder => TransferRequest::ScanTree,
                JobKind::Member { root, directory, .. } => TransferRequest::TreeMember { root, directory: *directory },
            };
            let result = session.transfer(&job.paths, request, job.policy, &control).await;
            let cancelled = result.as_ref().is_err_and(|error| matches!(error.downcast_ref(),
                Some(TransferIssue::Cancelled)));
            let published = matches!(result, Ok(TransferResult::Published(_)));
            let conflict = result.as_ref().is_err_and(|error| matches!(error.downcast_ref(),
                Some(TransferIssue::DestinationExists | TransferIssue::ReplacementUnavailable)));
            // Both sides' size and time, for conditional overwrites and the prompt.
            let stamps = if conflict { Some(session.stamps(&job.paths).await) } else { None };

            let saved = tokio::task::spawn_blocking(move || match result {
                Ok(TransferResult::Expanded(tree)) => store.expand(id, tree),
                Ok(TransferResult::Published(bytes)) => store.finish(id, State::Succeeded { bytes }),
                Err(error) => {
                    let mut state = transfer_failure(error);
                    if let (State::Conflict { source, target, .. }, Some(stamps)) = (&mut state, stamps) {
                        (*source, *target) = stamps;
                    }
                    store.finish(id, state)
                }
            }).await.context("Recording the transfer outcome").and_then(|result| result);
            completed.send_replace(true);
            let direction = match &job.paths {
                TransferPaths::Upload { .. } => "upload",
                TransferPaths::Download { .. } => "download",
            };
            let _ = qt_thread.queue(move |mut object| {
                object.as_mut().rust_mut().transfers.active.remove(&id);
                if let Err(error) = saved {
                    object.storage_error(error.context("Could not save the transfer outcome. Review the destination after reopening"));
                    return;
                }
                // Consume successful edits before automatic queue removal, even if the tab closed.
                if published {
                    if job.conflict.batch.is_none()
                        && (object.rust().transfers.auto_remove_successful
                            || object.rust().transfers.remove_after_stop.contains(&id))
                        && let Ok(store) = object.rust().transfers.store()
                    {
                        let jobs = store.jobs();
                        object.as_mut().sync_edits(&jobs);
                    }
                    let serial = object.rust().transfers.sessions.iter()
                        .find(|(_, (registered, _))| Arc::ptr_eq(registered, &session))
                        .map(|(serial, _)| *serial);
                    if let Some(serial) = serial {
                        object.as_mut().transfer_completed(&QString::from(direction), serial, &QString::from(id.to_string()));
                    }
                }
                let stopping = object.as_mut().rust_mut().transfers.remove_after_stop.remove(&id);
                let auto_remove = object.rust().transfers.auto_remove_successful;
                if stopping || (published && auto_remove) {
                    let result = object.rust().transfers.store().and_then(|store| {
                        store.remove_inactive(|jobs| {
                            let mut remove = HashSet::new();
                            for row in jobs {
                                if row.id == id && (matches!(row.state, State::Succeeded { .. })
                                    || stopping && matches!(row.state, State::Cancelled | State::Waiting))
                                    || stopping && row.kind.parent() == Some(id) && matches!(row.state, State::Waiting)
                                {
                                    remove.insert(row.id);
                                }
                            }
                            remove
                        })
                    });
                    if let Err(error) = result {
                        object.storage_error(error);
                        return;
                    }
                }
                if conflict && !stopping {
                    object.as_mut().prompt_conflict(id);
                }
                object.as_mut().dispatch(false);
                let queue = &object.rust().transfers;
                if !stopping && !cancelled && job.conflict.batch.is_some() && *object.processing() && *object.queue_ready()
                    && queue.active.is_empty() && queue.store().is_ok_and(|store| {
                        store.jobs().iter().all(|job| !matches!(job.state, State::Waiting | State::Active(_) | State::Conflict { .. }))
                    })
                {
                    object.queue_finished();
                }
            });
        });
        Ok(())
    }

    pub(super) fn sample_transfer_progress(mut self: Pin<&mut Self>) {
        let now = Instant::now();
        let mut changed = false;
        for active in self.as_mut().rust_mut().transfers.active.values_mut() {
            let bytes = *active.progress.borrow();
            let publishing = active.control.is_publishing();
            let paused = active.control.is_paused();
            changed |= active.speed.sample(now, bytes, paused);
            // The elapsed time moves on each second even while no bytes arrive.
            changed |= now.saturating_duration_since(active.started).as_secs()
                != active
                    .sampled_at
                    .saturating_duration_since(active.started)
                    .as_secs();
            changed |=
                active.bytes != bytes || active.publishing != publishing || active.paused != paused;
            active.bytes = bytes;
            active.sampled_at = now;
            active.publishing = publishing;
            active.paused = paused;
        }
        if self.rust().transfers.rows_stale {
            self.publish_transfers();
        } else if changed {
            let processing = *self.processing();
            let store = self.rust().transfers.store.clone();
            let rows = store.and_then(|store| {
                self.as_mut()
                    .rust_mut()
                    .transfers
                    .refresh_active(processing, &store)
            });
            match rows {
                Some((rows, groups)) => self.set_transfer_groups(rows, groups),
                None => self.publish_transfers(),
            }
        }
    }

    pub(super) fn publish_transfers(mut self: Pin<&mut Self>) {
        let jobs = self
            .rust()
            .transfers
            .store
            .as_ref()
            .map(|store| store.jobs())
            .unwrap_or_default();
        self.as_mut().sync_edits(&jobs);
        self.as_mut().rust_mut().transfers.rows_stale = false;
        let processing = *self.processing();
        let (rows, groups) = self.as_mut().rust_mut().transfers.rows(processing, jobs);
        let running = !self.rust().transfers.active.is_empty();
        self.as_mut().set_transfers_running(running);
        self.set_transfer_groups(rows, groups);
    }

    fn set_transfer_groups(mut self: Pin<&mut Self>, rows: QVariant, groups: [QVariant; 3]) {
        let [queued, failed, successful] = groups;
        self.as_mut().set_queued_transfers(queued);
        self.as_mut().set_failed_transfers(failed);
        self.as_mut().set_successful_transfers(successful);
        self.set_transfer_rows(rows);
    }
}

/// A conflict's stamps as QML reads them: source size and time, then the destination's,
/// each a decimal string, empty when unknown.
fn stamp_list(source: FileStamp, target: FileStamp) -> QStringList {
    let text = |value: Option<String>| QString::from(value.unwrap_or_default());
    let mut list = QStringList::default();
    for stamp in [source, target] {
        list.append(text(stamp.size.map(|size| size.to_string())));
        list.append(text(stamp.modified.map(|time| time.to_string())));
    }
    list
}

/// The Status column for a waiting transfer of `priority` other than normal.
fn queued_at(priority: Priority) -> &'static str {
    match priority {
        Priority::Lowest => "Queued · Lowest priority",
        Priority::Low => "Queued · Low priority",
        Priority::Normal => "Queued",
        Priority::High => "Queued · High priority",
        Priority::Highest => "Queued · Highest priority",
    }
}
