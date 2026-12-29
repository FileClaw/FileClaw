use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QString, QStringList, QVariant};
use fileclaw_sftp::browser::{BrowserSession, RemotePath, SiteIdentity};
use fileclaw_sftp::files::{EntryKind, is_basename};
use fileclaw_sftp::transfer::{
    DestinationPolicy, FileStamp, TransferControl, TransferIssue, TransferPaths, TransferRequest,
    TransferResult,
};
use tokio::sync::watch;
use uuid::Uuid;

use crate::{ffi, runtime};

mod edits;
mod presentation;
mod scheduler;
mod writer;

use fileclaw_core::edits::Registry;
use fileclaw_core::queue::{
    Speed, can_requeue, next_eligible, remove_inactive, reset_job, transfer_failure,
};
use fileclaw_core::store::{
    Attempt, Burst, ConflictAction, ConflictDefaults, ConflictHandling, ConflictScope, IndexedJobs,
    Job, JobKind, Limits, Priority, State, Store, TransferOptions,
};
use fileclaw_sftp::local_names;
use fileclaw_sftp::throttle::Throttle;

/// How long the server may take to answer before a transfer is shown as waiting for it.
const SILENCE_SHOWN: Duration = Duration::from_secs(3);

/// How often in a row a transfer may lose the connection without getting any further before
/// it counts as failed. Otherwise a file that brings the server down would do so forever.
const RETRIES: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq)]
struct Retry {
    /// The attempts in a row that got no further than `saved`.
    failures: u32,
    /// The bytes that the last checkpoint covered.
    saved: u64,
    /// Incomplete files that the next attempt removes, as it does not go on from them.
    left: Vec<Vec<u8>>,
}

impl Retry {
    /// The attempt after one that ended with `saved` bytes, if there is to be one.
    fn next(&self, saved: u64) -> Option<Self> {
        let failures = if saved > self.saved {
            1
        } else {
            self.failures + 1
        };
        (failures <= RETRIES).then_some(Self {
            failures,
            saved,
            left: Vec::new(),
        })
    }
}

#[derive(Default)]
pub(super) struct Queue {
    store: Option<Arc<Store>>,
    writer: writer::Writer,
    pending_writes: usize,
    active: HashMap<Uuid, Active>,
    /// Cancelled transfers that still wait for the server before they can tidy up, by the
    /// session they need for it.
    unanswered: Vec<(Weak<BrowserSession>, watch::Receiver<bool>)>,
    // Explicit edit requests may run while ordinary queue processing is off.
    requested_edits: HashSet<Uuid>,
    pause_generation: u64,
    remove_after_stop: HashSet<Uuid>,
    auto_remove_successful: bool,
    /// Collect completed jobs until the next publication or the queue goes idle.
    successful_removals: HashSet<Uuid>,
    completion_pending: bool,
    completion_deferred: bool,
    /// The folders each folder transfer has put something in, so that only the first file
    /// in each reports the folders above it as changed.
    reported_folders: HashSet<(Uuid, PathBuf)>,
    /// Transfers that go on by themselves after they lost the connection.
    retries: HashMap<Uuid, Retry>,
    sessions: HashMap<i32, (Arc<BrowserSession>, SiteLimits)>,
    /// Speed limits shared by every transfer in each direction, across all tabs.
    download_throttle: Arc<Throttle>,
    upload_throttle: Arc<Throttle>,
    /// Show the speed over the last two seconds instead of the average since the start.
    momentary: bool,
    edits: Registry,
    /// Jobs changed since the rows were last published. While transfers run,
    /// `refresh_transfer_lists` publishes them, so a burst of small files does not rebuild
    /// every row for each file.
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

fn destination(paths: &TransferPaths) -> &Path {
    match paths {
        TransferPaths::Upload { remote, .. } => Path::new(OsStr::from_bytes(remote.as_bytes())),
        TransferPaths::Download { local, .. } => local,
    }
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
    interactive: bool,
    attempt: Uuid,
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
    /// The server has owed this transfer's session a reply for a while.
    waiting: bool,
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
        let active = self
            .active
            .values_mut()
            .filter(|active| Arc::ptr_eq(&active.session, session))
            .map(|active| {
                active.cancel();
                active.completion.clone()
            });
        let unanswered = self
            .unanswered
            .iter()
            .filter(|(owner, _)| std::ptr::eq(owner.as_ptr(), Arc::as_ptr(session)))
            .map(|(_, completion)| completion.clone());
        active.chain(unanswered).collect()
    }

    /// Take a transfer whose outcome is recorded off the running ones.
    fn retire(&mut self, id: Uuid) -> Option<Active> {
        let worker = self.active.remove(&id)?;
        self.unanswered
            .retain(|(_, completion)| !*completion.borrow());
        if !*worker.completion.borrow() {
            self.unanswered
                .push((Arc::downgrade(&worker.session), worker.completion.clone()));
        }
        Some(worker)
    }

    // Finish the borrowed interactive slot before waking ordinary workers.
    fn resume_workers(&self) {
        if let Some(worker) = self.active.values().find(|worker| worker.interactive) {
            worker.control.resume();
        } else {
            for worker in self.active.values() {
                worker.control.resume();
            }
        }
    }

    fn pause_edits(&mut self) {
        self.pause_generation = self.pause_generation.wrapping_add(1);
        self.requested_edits.clear();
    }

    fn request_edit(&mut self, id: Uuid, generation: u64) {
        if self.pause_generation == generation {
            self.requested_edits.insert(id);
        }
    }

    pub(super) fn cancel_active(&mut self) {
        self.completion_pending = false;
        self.completion_deferred = false;
        self.pause_edits();
        self.active.values_mut().for_each(Active::cancel);
    }

    /// The folders whose listing changed when `job` was published. A folder transfer creates
    /// its folders along with the files, so the first file in each also changes the folders
    /// above, up to the one the transfer went to.
    fn changed_folders(&mut self, job: &Job) -> Vec<PathBuf> {
        let Some(mut folder) = destination(&job.paths).parent() else {
            return Vec::new();
        };
        let mut changed = vec![folder.to_owned()];
        if let JobKind::Member {
            folder: transfer,
            root,
            ..
        } = &job.kind
        {
            while folder.starts_with(destination(root))
                && self.reported_folders.insert((*transfer, folder.to_owned()))
                && let Some(parent) = folder.parent()
            {
                folder = parent;
                changed.push(folder.to_owned());
            }
        }
        changed
    }

    fn store(&self) -> Result<&Arc<Store>> {
        self.store
            .as_ref()
            .context("The transfer queue is unavailable")
    }

    fn connected_to(&self, site: &SiteIdentity) -> bool {
        self.sessions
            .values()
            .any(|(session, _)| session.identity() == site && !session.is_closed())
    }

    /// Whether a transfer waits for `site`.
    pub(super) fn awaits(&self, site: &SiteIdentity) -> bool {
        self.store.as_ref().is_some_and(|store| {
            let waiting = store.first_waiting(std::iter::once(site), None, |_| Some(()));
            waiting.is_some()
        })
    }
}

// Multiple tabs can share a verified site. Honor the strictest configured cap,
// including when another tab connected without a profile.
#[derive(Clone, Copy)]
struct SiteLimits {
    cap: Option<i32>,
    upload_workers: i32,
    parallel: fileclaw_core::sites::SiteParallel,
}

impl SiteLimits {
    fn restrict(&mut self, other: Self) {
        self.cap = shared_limit(self.cap, other.cap);
        self.upload_workers = self.upload_workers.min(other.upload_workers);
        self.parallel.disabled |= other.parallel.disabled;
        self.parallel.threshold_mib = self
            .parallel
            .threshold_mib
            .max(other.parallel.threshold_mib);
    }
}

fn shared_limit(a: Option<i32>, b: Option<i32>) -> Option<i32> {
    a.into_iter().chain(b).min()
}

#[test]
fn shared_site_limit_is_independent_of_tab_order() {
    let caps = [None, Some(4), Some(2)];
    assert_eq!(caps.into_iter().fold(None, shared_limit), Some(2));
    assert_eq!(caps.into_iter().rev().fold(None, shared_limit), Some(2));
    assert_eq!(shared_limit(None, None), None);
    let permissive = SiteLimits {
        cap: Some(4),
        upload_workers: 4,
        parallel: fileclaw_core::sites::SiteParallel {
            threshold_mib: 512,
            ..Default::default()
        },
    };
    let restricted = SiteLimits {
        cap: Some(2),
        upload_workers: 2,
        parallel: fileclaw_core::sites::SiteParallel {
            disabled: true,
            ..Default::default()
        },
    };
    for (mut site, other) in [(permissive, restricted), (restricted, permissive)] {
        site.restrict(other);
        assert!(site.parallel.disabled);
        assert_eq!(site.cap, Some(2));
        assert_eq!(site.upload_workers, 2);
        assert_eq!(site.parallel.threshold_mib, 512);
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
        self.as_mut().rust_mut().transfers.sessions.insert(
            id,
            (
                session,
                SiteLimits {
                    cap: tab.rust().active_site_limit,
                    upload_workers: tab.rust().active_upload_workers,
                    parallel: tab.rust().active_parallel,
                },
            ),
        );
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

    // Resolve the same revision-scoped ID for the preview and the actual drop.
    // Never reconstruct a remote path from its possibly lossy display string.
    fn drop_directory(&self, target: &QString) -> Result<RemotePath> {
        let state = self.rust();
        let current = &state.current_path;
        match target.to_string().as_str() {
            "" => Ok(current.clone()),
            ".." => {
                let path = current.as_bytes();
                let end = path
                    .iter()
                    .rposition(|b| *b == b'/')
                    .context("No parent folder")?;
                ensure!(path.len() > 1, "No parent folder");
                Ok(RemotePath::from(&path[..end.max(1)]))
            }
            key if key.starts_with("tree:") => state
                .tree
                .path_for(&QString::from(&key[5..]))
                .context("The destination folder is no longer available"),
            _ => {
                let entry = state.entries.entry(target)?;
                ensure!(
                    entry.kind == EntryKind::Directory || entry.details.link_to_directory,
                    "Choose a destination folder"
                );
                ensure!(
                    is_basename(entry.name.as_bytes()),
                    "Invalid remote folder name"
                );
                Ok(current.join(&entry.name))
            }
        }
    }

    pub(super) fn drop_path(&self, target: &QString) -> QString {
        self.drop_directory(target)
            .map(|p| QString::from(p.to_string_lossy().as_ref()))
            .unwrap_or_default()
    }

    pub(super) unsafe fn queue_selection(
        mut self: Pin<&mut Self>,
        tab: *mut Self,
        local: *mut ffi::LocalBrowser,
        ids: &QStringList,
        source: &QString,
        start: bool,
        target: &QString,
    ) {
        if !self.as_mut().accepts_write() {
            return;
        }
        // Qt passes a live object on the GUI thread. Copy its selection and paths within this call.
        let Some(local) = (unsafe { local.as_ref() }) else {
            return;
        };
        let Some(tab) = (unsafe { tab.as_ref() }) else {
            return;
        };
        let jobs = self.prepare_jobs(tab, local, ids, &source.to_string(), target);
        self.submit_jobs(jobs, start);
    }

    pub(super) unsafe fn queue_found(
        mut self: Pin<&mut Self>,
        search: *mut ffi::RemoteSearch,
        tab: *mut Self,
        local: *mut ffi::LocalBrowser,
        rows: &QList<i32>,
        start: bool,
    ) {
        if !self.as_mut().accepts_write() {
            return;
        }
        // As in queue_selection, these live on the GUI thread and are only read in this call.
        let (Some(search), Some(tab), Some(local)) =
            (unsafe { (search.as_ref(), tab.as_ref(), local.as_ref()) })
        else {
            return;
        };
        let jobs = self.prepare_found(search, tab, local, rows);
        self.submit_jobs(jobs, start);
    }

    fn submit_jobs(mut self: Pin<&mut Self>, jobs: Result<Vec<Job>>, start: bool) {
        match jobs {
            Ok(jobs) => {
                self.as_mut().work_submitted();
                self.as_mut().set_transfer_error(QString::default());
                if start {
                    self.as_mut().set_processing(true);
                    self.rust().transfers.resume_workers();
                }
                self.write_jobs(move |stored| {
                    stored.extend(jobs);
                    Ok(())
                });
            }
            Err(error) => self.set_transfer_error(QString::from(format!(
                "Could not queue transfer · {error:#}"
            ))),
        }
    }

    /// Downloads of search results into the local folder. They come from many remote folders,
    /// so those with the same name get numbers: none may take another's place.
    fn prepare_found(
        &self,
        search: &ffi::RemoteSearch,
        tab: &Self,
        local: &ffi::LocalBrowser,
        rows: &QList<i32>,
    ) -> Result<Vec<Job>> {
        let session = search.session_of(tab)?;
        ensure!(!rows.is_empty(), "Select files or folders to transfer");
        let folder = local.transfer_directory()?;
        let store = self.rust().transfers.store()?;
        let (action, options) = (store.conflict_defaults().downloads, store.options());
        let windows_rules = local_names::uses_windows_rules(folder);
        let batch = Uuid::new_v4();
        let mut names = DistinctNames::new(windows_rules);
        rows.iter()
            .map(|&row| {
                let found = search.found(row).context("Select the entries again")?;
                ensure!(
                    matches!(found.kind, EntryKind::File | EntryKind::Directory),
                    "Select regular files or folders to download"
                );
                let name =
                    local_names::local_name(found.name(), windows_rules, options.replacement);
                ensure!(is_basename(&name), "Invalid remote filename");
                let paths = names.distinct(TransferPaths::Download {
                    remote: found.path.clone(),
                    local: folder.join(std::ffi::OsString::from_vec(name)),
                })?;
                Ok(waiting_job(
                    session.identity(),
                    paths,
                    found.size,
                    found.kind,
                    ConflictHandling::new(batch, action),
                ))
            })
            .collect()
    }

    fn prepare_jobs(
        &self,
        tab: &Self,
        local: &ffi::LocalBrowser,
        ids: &QStringList,
        source: &str,
        target: &QString,
    ) -> Result<Vec<Job>> {
        ensure!(
            matches!(source, "external" | "local" | "remote"),
            "Unknown transfer source"
        );
        let external = source == "external";
        let upload = source != "remote";
        ensure!(
            !*tab.busy(),
            "Wait for the remote directory to finish loading"
        );
        ensure!(!ids.is_empty(), "Select files or folders to transfer");
        let state = tab.rust();
        let session = state.session.as_ref().context("Connect to an SFTP site")?;
        ensure!(!tab.remote_path().is_empty(), "Open a remote directory");
        let local_dir = local.transfer_directory()?;
        let destination;
        let local_dir = if upload || target.is_empty() {
            local_dir
        } else {
            destination = local.drop_directory(target)?;
            destination.as_path()
        };
        let remote_dir = if upload {
            tab.drop_directory(target)?
        } else {
            state.current_path.clone()
        };
        let batch = Uuid::new_v4();
        let defaults = self.rust().transfers.store()?.conflict_defaults();
        let options = self.rust().transfers.store()?.options();
        // Folder downloads check each level as they expand; a file is named here.
        let windows_rules = !upload && !external && local_names::uses_windows_rules(local_dir);
        let mut names = local_names::DownloadNames::default();
        let conflict_action = if upload {
            defaults.uploads
        } else {
            defaults.downloads
        };
        ids.iter()
            .map(|id| {
                let (paths, size, kind) = if external {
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
                    let (source, kind, size) = local.local_source(local_dir, id)?;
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
                    if windows_rules {
                        names.reserve(&local_name)?;
                    }
                    (
                        TransferPaths::Download {
                            remote,
                            local: local_dir.join(std::ffi::OsString::from_vec(local_name)),
                        },
                        size,
                        kind,
                    )
                };
                Ok(waiting_job(
                    session.identity(),
                    paths,
                    size,
                    kind,
                    ConflictHandling::new(batch, conflict_action),
                ))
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
        if !processing {
            self.as_mut().rust_mut().transfers.pause_edits();
        }
        self.as_mut().set_processing(processing);
        if processing {
            self.rust().transfers.resume_workers();
        } else {
            for active in self.rust().transfers.active.values() {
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
        self.edit_queue(move |job| {
            if job.id == id || job.kind.parent() == Some(id) {
                job.cancel_waiting();
            }
        });
    }

    pub(super) fn retry_transfer(self: Pin<&mut Self>, id: &QString) {
        let Ok(id) = Uuid::parse_str(&id.to_string()) else {
            return;
        };
        let sites = self.rust().transfers.sessions.clone();
        self.edit_job(id, move |job| {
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
        self.edit_job(id, move |job| {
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
        if !self.as_mut().accepts_write() {
            return;
        }
        self.as_mut().set_processing(false);
        {
            let mut state = self.as_mut().rust_mut();
            let queue = &mut state.transfers;
            queue.cancel_active();
            queue.remove_after_stop.extend(queue.active.keys().copied());
        }
        self.write_jobs(|jobs| {
            let waiting = jobs
                .iter()
                .filter(|job| matches!(job.state, State::Waiting))
                .map(|job| job.id)
                .collect();
            remove_inactive(jobs, &waiting);
            Ok(())
        });
    }

    pub(super) fn requeue_transfers(mut self: Pin<&mut Self>, ids: &QStringList) {
        if !self.as_mut().accepts_write() {
            return;
        }
        self.as_mut().work_submitted();
        let ids: HashSet<_> = ids
            .iter()
            .filter_map(|id| Uuid::parse_str(&id.to_string()).ok())
            .collect();
        let mut batches = HashMap::new();
        self.edit_queue(move |job| {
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
        if !self.as_mut().accepts_write() {
            return;
        }
        let mut ids: HashSet<_> = ids
            .iter()
            .filter_map(|id| Uuid::parse_str(&id.to_string()).ok())
            .collect();
        if let Some(store) = &self.rust().transfers.store {
            store.with_index(|jobs| jobs.include_members(&mut ids));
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
        self.persist(
            move |store| {
                store.remove_inactive(|view| {
                    // A scan may have finished while the removal waited for disk.
                    view.include_members(&mut ids);
                    ids
                })
            },
            |object, result| object.after_job_edit(result),
        );
    }

    // A nonnegative return acknowledges submission. Report the durable result separately.
    pub(super) fn clear_queue(mut self: Pin<&mut Self>) -> i32 {
        if !self.as_mut().accepts_write() {
            return -1;
        }
        let active: HashSet<_> = self.rust().transfers.active.keys().copied().collect();
        self.persist(
            move |store| {
                store.edit(|jobs| {
                    let ids = jobs
                        .iter()
                        .filter(|job| !active.contains(&job.id))
                        .map(|job| job.id)
                        .collect();
                    remove_inactive(jobs, &ids);
                    Ok(())
                })
            },
            |object, result| object.after_job_edit(result),
        );
        0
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
        self.edit_queue(move |job| {
            if (ids.contains(&job.id) || job.kind.parent().is_some_and(|id| ids.contains(&id)))
                && job.conflict.batch.is_some()
                && matches!(job.state, State::Waiting)
            {
                job.conflict.set_rule(action);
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
        self.edit_queue(move |job| {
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
        let action = action.to_string();
        let name = name.to_string();
        self.persist(
            move |store| {
                store.resolve_conflict(id, ConflictAction::from_key(&action)?, &name, apply_batch)
            },
            |mut object, result| {
                let resolved = result.is_ok();
                object.as_mut().after_job_edit(result);
                if resolved {
                    object.check_queue_finished();
                }
            },
        );
    }

    /// Resolve this file, then apply the rule to either the queue or future transfers.
    pub(super) fn resolve_transfer_with_rule(
        self: Pin<&mut Self>,
        id: &QString,
        action: &QString,
        scope: &QString,
    ) {
        let Ok(uuid) = Uuid::parse_str(&id.to_string()) else {
            return;
        };
        let action = action.to_string();
        let scope = match scope.to_string().as_str() {
            "queue" => ConflictScope::Queue,
            "future" => ConflictScope::Future,
            "queue_and_future" => ConflictScope::QueueAndFuture,
            _ => return,
        };
        self.persist(
            move |store| store.resolve_with_rule(uuid, ConflictAction::from_key(&action)?, scope),
            move |mut object, result| match result {
                Ok(()) => {
                    if scope != ConflictScope::Queue
                        && let Ok(store) = object.rust().transfers.store()
                    {
                        let limits = store.limits();
                        let defaults = store.conflict_defaults();
                        object.as_mut().publish_settings(limits, defaults);
                    }
                    object.as_mut().after_job_edit(Ok(()));
                    object.check_queue_finished();
                }
                Err(error) => object.after_job_edit(Err(error)),
            },
        );
    }

    fn edit_job(
        mut self: Pin<&mut Self>,
        id: Uuid,
        edit: impl FnOnce(&mut Job) -> Result<()> + Send + 'static,
    ) {
        if !self.as_mut().accepts_write() {
            return;
        }
        self.as_mut().work_submitted();
        let generation = self.rust().transfers.pause_generation;
        self.persist(
            move |store| {
                let mut interactive = false;
                store.change_job(id, |job| {
                    interactive = job.conflict.batch.is_none();
                    edit(job)
                })?;
                Ok(interactive)
            },
            move |mut object, result| {
                if matches!(result, Ok(true)) {
                    object
                        .as_mut()
                        .rust_mut()
                        .transfers
                        .request_edit(id, generation);
                }
                object.after_job_edit(result.map(|_| ()));
            },
        );
    }

    fn after_job_edit(mut self: Pin<&mut Self>, result: Result<()>) {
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
                    self.as_mut().set_transfer_error(QString::from(format!(
                        "Could not update transfer · {error:#}"
                    )));
                    // An earlier successful write may have deferred dispatch while
                    // this now-stale action was still pending.
                    if self.rust().transfers.pending_writes == 0 {
                        self.dispatch_transfer();
                    }
                }
            }
        }
    }

    fn edit_queue(self: Pin<&mut Self>, mut edit: impl FnMut(&mut Job) + Send + 'static) {
        self.write_jobs(move |jobs| {
            jobs.iter_mut().for_each(&mut edit);
            Ok(())
        });
    }

    pub(super) fn apply_transfer_settings(
        self: Pin<&mut Self>,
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
            self.report(format!("Error · Could not set transfer limits · {error:#}"));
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
                self.report(format!(
                    "Error · Could not set file exists actions · {error:#}"
                ));
                return;
            }
        };
        self.persist(
            move |store| store.set_settings(limits, defaults),
            move |mut object, result| {
                if result.is_ok() {
                    object.as_mut().publish_settings(limits, defaults);
                }
                object.after_job_edit(result);
            },
        );
    }

    pub(super) fn apply_transfer_options(
        mut self: Pin<&mut Self>,
        speed_limits: bool,
        download_kib: i32,
        upload_kib: i32,
        burst: i32,
        replacement: &QString,
        preallocate: bool,
    ) -> bool {
        if !self.as_mut().accepts_write() {
            return false;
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
        match options.and_then(|options| {
            options.validate()?;
            Ok(options)
        }) {
            Ok(options) => {
                self.persist(
                    move |store| {
                        store.set_options(options.clone())?;
                        Ok(options)
                    },
                    |mut object, result| {
                        let updated =
                            result.map(|options| object.as_mut().publish_options(options));
                        object.after_job_edit(updated);
                    },
                );
                true
            }
            Err(error) => {
                self.report(format!(
                    "Error · Could not set transfer options · {error:#}"
                ));
                false
            }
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
        let Some(job) = store.job(id) else {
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
fn waiting_job(
    site: &SiteIdentity,
    paths: TransferPaths,
    size: Option<u64>,
    kind: EntryKind,
    conflict: ConflictHandling,
) -> Job {
    Job {
        id: Uuid::new_v4(),
        site: site.clone(),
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
        conflict,
        retained_partials: Vec::new(),
        resume: None,
    }
}

/// Numbers downloads into one folder that would otherwise share a name, as the Rename
/// conflict action does: "notes.txt", "notes (1).txt".
struct DistinctNames {
    ignore_case: bool,
    /// The names in use, and the last number given to each.
    used: HashMap<Vec<u8>, u32>,
}

impl DistinctNames {
    fn new(ignore_case: bool) -> Self {
        Self {
            ignore_case,
            used: HashMap::new(),
        }
    }

    fn key(&self, paths: &TransferPaths) -> Vec<u8> {
        let TransferPaths::Download { local, .. } = paths else {
            return Vec::new();
        };
        let name = local.file_name().unwrap_or_default();
        if self.ignore_case {
            name.to_string_lossy().to_uppercase().into_bytes()
        } else {
            name.as_bytes().to_vec()
        }
    }

    fn distinct(&mut self, paths: TransferPaths) -> Result<TransferPaths> {
        let wanted = self.key(&paths);
        let mut number = self.used.get(&wanted).copied().unwrap_or(0);
        let mut chosen = paths.clone();
        while self.used.contains_key(&self.key(&chosen)) {
            number += 1;
            chosen = paths.numbered_destination(number)?;
        }
        self.used.insert(wanted, number);
        self.used.entry(self.key(&chosen)).or_insert(0);
        Ok(chosen)
    }
}

#[test]
fn downloads_with_the_same_name_get_numbers() {
    let local = |names: &mut DistinctNames, name: &str| {
        let paths = TransferPaths::Download {
            remote: RemotePath::from("/srv/file"),
            local: PathBuf::from("/tmp").join(name),
        };
        match names.distinct(paths).unwrap() {
            TransferPaths::Download { local, .. } => local.display().to_string(),
            TransferPaths::Upload { .. } => unreachable!(),
        }
    };
    let mut names = DistinctNames::new(false);
    let given = ["a.txt", "a.txt", "a (1).txt", "a.txt", "A.txt", "b"];
    assert_eq!(
        given.map(|name| local(&mut names, name)),
        [
            "/tmp/a.txt",
            "/tmp/a (1).txt",
            "/tmp/a (1) (1).txt",
            "/tmp/a (2).txt",
            "/tmp/A.txt",
            "/tmp/b"
        ]
    );
    let mut names = DistinctNames::new(true);
    assert_eq!(local(&mut names, "a.txt"), "/tmp/a.txt");
    assert_eq!(local(&mut names, "A.txt"), "/tmp/A (1).txt");
}

fn queued_at(priority: Priority) -> &'static str {
    match priority {
        Priority::Lowest => "Queued · Lowest priority",
        Priority::Low => "Queued · Low priority",
        Priority::Normal => "Queued",
        Priority::High => "Queued · High priority",
        Priority::Highest => "Queued · Highest priority",
    }
}

#[test]
fn pause_invalidates_editor_writes_still_in_flight() {
    let mut queue = Queue::default();
    let id = Uuid::new_v4();
    let original = queue.pause_generation;
    queue.pause_edits();
    queue.request_edit(id, original);
    assert!(!queue.requested_edits.contains(&id));
    queue.request_edit(id, queue.pause_generation);
    assert!(queue.requested_edits.contains(&id));
}

#[test]
fn folder_transfers_report_the_folders_above_each_new_folder_once() {
    let site = serde_json::from_value(serde_json::json!({
        "endpoint": { "host": "127.0.0.1", "port": 22, "user": "fixture" },
        "fingerprint": "SHA256:fixture"
    }))
    .unwrap();
    let paths = |path: &str| TransferPaths::Upload {
        local: PathBuf::from("/local").join(path),
        remote: RemotePath::from("/srv").join(path),
    };
    let transfer = Uuid::new_v4();
    let mut queue = Queue::default();
    let mut changed = |path: &str, member: bool| {
        let conflict = ConflictHandling::default();
        let mut job = waiting_job(&site, paths(path), None, EntryKind::File, conflict);
        if member {
            job.kind = JobKind::Member {
                folder: transfer,
                root: paths("album"),
                directory: false,
            };
        }
        let folders = queue.changed_folders(&job);
        folders
            .iter()
            .map(|folder| folder.display().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        changed("album/disc/scans/a", true),
        [
            "/srv/album/disc/scans",
            "/srv/album/disc",
            "/srv/album",
            "/srv"
        ]
    );
    assert_eq!(
        changed("album/disc/scans/b", true),
        ["/srv/album/disc/scans"]
    );
    assert_eq!(changed("album/cover", true), ["/srv/album"]);
    assert_eq!(
        changed("album/live/c", true),
        ["/srv/album/live", "/srv/album"]
    );
    // An empty folder is itself the member. A single file reports only its own folder.
    assert_eq!(changed("album", true), ["/srv"]);
    assert_eq!(changed("album/d", false), ["/srv/album"]);
}

#[test]
fn transfers_go_on_after_a_lost_connection_while_they_get_further() {
    let mut retry = Retry::default();
    for saved in [10, 20, 30, 40, 50] {
        retry = retry.next(saved).unwrap();
        assert_eq!((retry.failures, retry.saved), (1, saved));
    }
    let retry = retry.next(50).unwrap();
    assert_eq!(retry.next(50), None, "no further three times");
    // Without any checkpoint, the first loss counts already.
    let retry = Retry::default().next(0).and_then(|retry| retry.next(0));
    assert_eq!(retry.unwrap().next(0), None);
}
