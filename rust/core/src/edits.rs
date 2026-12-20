//! Remote edit sessions outlive the browser tab that initiated the download.
use crate::editor::{LocalVersion, local_version};
use crate::store::IndexedJobs;
use crate::store::{ConflictHandling, Job, JobKind, Priority, State, Store};
use anyhow::{Context, Result, ensure};
use fileclaw_sftp::browser::{RemotePath, SiteIdentity};
use fileclaw_sftp::files::is_basename;
use fileclaw_sftp::transfer::{DestinationPolicy, TransferPaths};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct Edit {
    remote_digest: Option<[u8; 32]>,
    synced: Option<LocalVersion>,
    uploading: Option<LocalVersion>,
    pub id: Uuid,
    pub site: SiteIdentity,
    pub remote: RemotePath,
    pub local: PathBuf,
    pub name: String,
    job: Option<Uuid>,
    downloaded: bool,
    finish: bool,
    busy: bool,
    saving: bool,
}

#[derive(Default)]
pub struct Registry {
    edits: Vec<Edit>,
    changed: VecDeque<Uuid>,
}

pub enum Event {
    Open(PathBuf),
    Uploaded(String),
    Discard(PathBuf),
}

fn edit_job(
    session: Uuid,
    site: SiteIdentity,
    paths: TransferPaths,
    policy: DestinationPolicy,
) -> Job {
    let id = Uuid::new_v4();
    let mut conflict = ConflictHandling::default();
    conflict.edit_session = Some(session);
    Job {
        id,
        site,
        paths,
        size: None,
        priority: Priority::High,
        policy,
        state: State::Waiting,
        kind: JobKind::File,
        conflict,
        retained_partials: Vec::new(),
        resume: None,
    }
}

/// Replace a failed save in the same transaction that queues its successor.
/// A retry already in flight must finish before another save can take its place.
pub fn enqueue_edit(store: &Store, mut job: Job) -> Result<()> {
    let session = job.conflict.edit_session.context("Missing edit session")?;
    store.edit(|jobs| {
        if matches!(job.paths, TransferPaths::Upload { .. }) {
            for previous in jobs.iter_mut().filter(|previous| {
                previous.conflict.edit_session == Some(session)
                    && matches!(previous.paths, TransferPaths::Upload { .. })
            }) {
                ensure!(
                    !matches!(
                        previous.state,
                        State::Waiting | State::Active(_) | State::Conflict { .. }
                    ),
                    "An edit upload is already pending"
                );
                if previous.state.restartable() {
                    job.retained_partials
                        .append(&mut previous.retained_partials);
                    if let Some(partial) = previous.state.partial() {
                        job.retained_partials.push(partial.to_vec());
                    }
                }
            }
            jobs.retain(|previous| {
                !(previous.conflict.edit_session == Some(session)
                    && matches!(previous.paths, TransferPaths::Upload { .. })
                    && previous.state.restartable())
            });
        }
        jobs.push(job);
        Ok(())
    })
}

impl Registry {
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.edits.iter().map(|edit| edit.name.as_str())
    }

    /// Recheck on close, even if the watcher has not polled since the last save.
    pub fn unuploaded_names(&self) -> impl Iterator<Item = &str> {
        self.edits
            .iter()
            .filter(|edit| {
                edit.downloaded
                    && (edit.synced.is_none() || edit.synced != local_version(&edit.local))
            })
            .map(|edit| edit.name.as_str())
    }

    pub fn prepare_download(
        &mut self,
        site: SiteIdentity,
        remote: RemotePath,
        directory: &Path,
        name: &[u8],
    ) -> Result<(Uuid, Job, PathBuf)> {
        ensure!(is_basename(name), "Invalid remote filename");
        let name = std::str::from_utf8(name).context("The editor requires a UTF-8 filename")?;
        ensure!(
            directory.is_absolute() && directory.is_dir(),
            "No folder for the edited file"
        );
        let local = directory.join(name);
        let id = Uuid::new_v4();
        let job = edit_job(
            id,
            site.clone(),
            TransferPaths::Download {
                remote: remote.clone(),
                local: local.clone(),
            },
            DestinationPolicy::KeepExisting,
        );
        self.edits.push(Edit {
            remote_digest: None,
            synced: None,
            uploading: None,
            id,
            site,
            remote,
            local: local.clone(),
            name: name.into(),
            job: Some(job.id),
            saving: true,
            downloaded: false,
            finish: false,
            busy: true,
        });
        Ok((id, job, local))
    }

    pub fn modified(&mut self, path: &Path) {
        if let Some(edit) = self.edits.iter().find(|e| e.downloaded && e.local == path)
            && !self.changed.contains(&edit.id)
        {
            self.changed.push_back(edit.id);
        }
    }

    pub fn prompt(&self) -> Option<&Edit> {
        self.changed
            .iter()
            .find_map(|id| self.edits.iter().find(|e| e.id == *id && !e.busy))
    }

    pub fn prepare_upload(&mut self, id: Uuid, finish: bool) -> Result<Job> {
        let edit = self
            .edits
            .iter_mut()
            .find(|e| e.id == id)
            .context("It is no longer being edited")?;
        ensure!(
            edit.downloaded && !edit.busy,
            "An edit transfer is already pending"
        );
        let job = edit_job(
            id,
            edit.site.clone(),
            TransferPaths::Upload {
                local: edit.local.clone(),
                remote: edit.remote.clone(),
            },
            edit.remote_digest
                .map_or(DestinationPolicy::KeepExisting, DestinationPolicy::Edited),
        );
        edit.uploading = local_version(&edit.local);
        edit.job = Some(job.id);
        edit.saving = true;
        edit.finish = finish;
        edit.busy = true;
        self.changed.retain(|entry| *entry != id);
        Ok(job)
    }

    pub fn acknowledged(&mut self, id: Uuid, success: bool) {
        if let Some(edit) = self.edits.iter_mut().find(|e| e.job == Some(id)) {
            edit.saving = false;
            if !success && edit.downloaded && !self.changed.contains(&edit.id) {
                self.changed.push_back(edit.id);
            }
        }
    }

    fn commit(&mut self, store: &Store, job: Job) -> Result<Uuid> {
        let id = job.id;
        let result = enqueue_edit(store, job);
        self.acknowledged(id, result.is_ok());
        result.map(|()| id)
    }

    pub fn download(
        &mut self,
        store: &Store,
        site: SiteIdentity,
        remote: RemotePath,
        directory: &Path,
        name: &[u8],
    ) -> Result<(Uuid, Uuid, PathBuf)> {
        let (id, job, path) = self.prepare_download(site, remote, directory, name)?;
        Ok((id, self.commit(store, job)?, path))
    }

    pub fn upload(&mut self, store: &Store, id: Uuid, finish: bool) -> Result<Uuid> {
        let job = self.prepare_upload(id, finish)?;
        self.commit(store, job)
    }

    pub fn decline(&mut self, id: Uuid, finish: bool) -> Option<PathBuf> {
        let position = self
            .edits
            .iter()
            .position(|e| e.id == id && e.downloaded && !e.busy)?;
        self.changed.retain(|entry| *entry != id);
        finish.then(|| self.edits.remove(position).local)
    }

    // Follow retries by job ID, even after a failure. Never discard newer changes
    // observed while uploading. A removed download has no usable local copy.
    pub fn reconcile(&mut self, jobs: IndexedJobs<'_>) -> Vec<Event> {
        let mut events = Vec::new();
        self.edits.retain_mut(|edit| {
            if edit.saving {
                return true;
            }
            let Some(id) = edit.job else { return true };
            // A concurrent retry may have won the race with a new save.
            let job = jobs.job(id).or_else(|| jobs.pending_edit(edit.id));
            if let Some(job) = job {
                edit.job = Some(job.id);
            }
            edit.busy = false;
            match job.map(|job| &job.state) {
                Some(State::Waiting | State::Active(_) | State::Conflict { .. }) => {
                    edit.busy = true
                }
                Some(State::Succeeded { .. }) => {
                    edit.job = None;
                    edit.remote_digest = job.and_then(|j| j.conflict.edit_digest);
                    if edit.downloaded {
                        if let Some(Job {
                            paths: TransferPaths::Upload { remote, .. },
                            ..
                        }) = job
                        {
                            edit.remote.clone_from(remote);
                            if let Some(name) = remote.as_bytes().rsplit(|b| *b == b'/').next() {
                                edit.name = String::from_utf8_lossy(name).into_owned();
                            }
                        }
                        edit.synced = edit.uploading.take();
                        let unchanged = edit
                            .synced
                            .is_some_and(|v| Some(v) == local_version(&edit.local));
                        if !unchanged && !self.changed.contains(&edit.id) {
                            self.changed.push_back(edit.id);
                        }
                        events.push(Event::Uploaded(edit.name.clone()));
                        if edit.finish && !self.changed.contains(&edit.id) {
                            events.push(Event::Discard(edit.local.clone()));
                            return false;
                        }
                    } else {
                        if let Some(Job {
                            paths: TransferPaths::Download { local, .. },
                            ..
                        }) = job
                        {
                            edit.local.clone_from(local);
                        }
                        edit.synced = local_version(&edit.local);
                        edit.downloaded = true;
                        events.push(Event::Open(edit.local.clone()));
                    }
                }
                None | Some(State::Skipped) => {
                    edit.job = None;
                    if !edit.downloaded {
                        events.push(Event::Discard(edit.local.clone()));
                        return false;
                    }
                }
                _ => {} // Failed uploads keep the copy available for another edit or retry.
            }
            true
        });
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(host: &str) -> SiteIdentity {
        serde_json::from_value(serde_json::json!({
            "endpoint": {"host": host, "port": 22, "user": "test"},
            "fingerprint": host,
        }))
        .unwrap()
    }

    fn set_state(store: &Store, id: Uuid, state: State) {
        store
            .change_job(id, |job| {
                job.state = state;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn pending_editor_job_survives_refresh_until_storage_replies() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut edits = Registry::default();
        let (_, job, path) =
            edits.prepare_download(site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        assert!(edits.reconcile(IndexedJobs::empty()).is_empty());
        edits.acknowledged(job.id, false);
        assert!(
            matches!(edits.reconcile(IndexedJobs::empty()).as_slice(),[Event::Discard(p)] if *p==path)
        );
        Ok(())
    }

    #[test]
    fn quit_warns_only_for_unsynced_copies_even_between_polls() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (id, download, path) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        assert_eq!(edits.unuploaded_names().count(), 0);
        std::fs::write(&path, "a")?;
        set_state(&store, download, State::Succeeded { bytes: 1 });
        store.with_index(|jobs| edits.reconcile(jobs));
        assert_eq!(std::fs::read(&path)?, b"a");
        assert_eq!(edits.unuploaded_names().count(), 0);
        std::fs::write(&path, "ab")?;
        assert_eq!(edits.unuploaded_names().next(), Some("a"));
        edits.modified(&path);
        edits.decline(id, false);
        assert_eq!(edits.unuploaded_names().next(), Some("a"));
        let upload = edits.upload(&store, id, false)?;
        assert_eq!(edits.unuploaded_names().next(), Some("a"));
        set_state(&store, upload, State::Succeeded { bytes: 2 });
        store.with_index(|jobs| edits.reconcile(jobs));
        assert_eq!(edits.unuploaded_names().count(), 0);
        std::fs::write(&path, "abc")?;
        let upload = edits.upload(&store, id, false)?;
        std::fs::write(&path, "abcd")?;
        set_state(&store, upload, State::Succeeded { bytes: 3 });
        store.with_index(|jobs| edits.reconcile(jobs));
        assert_eq!(edits.unuploaded_names().next(), Some("a"));
        Ok(())
    }

    #[test]
    fn renamed_upload_changes_the_next_save_destination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (id, download, _) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        set_state(&store, download, State::Succeeded { bytes: 1 });
        store.with_index(|jobs| edits.reconcile(jobs));
        let upload = edits.upload(&store, id, false)?;
        store.change_job(upload, |job| {
            job.paths.rename_destination("mine")?;
            job.conflict.edit_digest = Some([7; 32]);
            job.state = State::Succeeded { bytes: 2 };
            Ok(())
        })?;
        store.with_index(|jobs| edits.reconcile(jobs));
        assert_eq!(edits.names().next(), Some("mine"));
        let next = store.job(edits.upload(&store, id, false)?).unwrap();
        assert!(
            matches!(next.paths,TransferPaths::Upload{remote,..} if remote.as_bytes()==b"/mine")
        );
        assert!(next.policy == DestinationPolicy::Edited([7; 32]));
        Ok(())
    }

    #[test]
    fn reopening_expires_temporary_transfers_without_replaying_them() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let queue = dir.path().join("queue");
        let store = Store::open(queue.clone())?;
        let mut edits = Registry::default();
        for state in [
            State::Waiting,
            State::Active(Default::default()),
            State::Failed("offline".into()),
        ] {
            let (id, download, _) =
                edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
            set_state(&store, download, State::Succeeded { bytes: 1 });
            store.with_index(|jobs| edits.reconcile(jobs));
            let save = edits.upload(&store, id, true)?;
            set_state(&store, save, state);
        }
        let (_, pending, _) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        drop(store);
        let reopened = Store::open(queue)?;
        for mut job in reopened.jobs() {
            if matches!(job.state, State::Succeeded { .. }) {
                continue;
            }
            assert!(
                matches!(&job.state, State::Uncertain { reason, .. } if reason.contains("Editing session ended"))
            );
            assert!(job.retry().is_err());
            assert!(job.resume_from_checkpoint().is_err());
        }
        assert!(reopened.job(pending).is_some());
        Ok(())
    }

    #[test]
    fn edit_lookup_tracks_reindex_and_completion_in_a_long_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (session, download, path) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        store.edit(|jobs| {
            let active = jobs.pop().unwrap();
            jobs.extend((0..2048).map(|_| Job {
                id: Uuid::new_v4(),
                state: State::Succeeded { bytes: 1 },
                conflict: ConflictHandling::default(),
                ..active.clone()
            }));
            jobs.push(active);
            Ok(())
        })?;
        let first = store.with_index(|view| {
            assert_eq!(view.pending_edit(session).unwrap().id, download);
            assert!(edits.reconcile(view).is_empty());
            view.rows()[0].id
        });
        store.remove_successful([first].into_iter().collect())?;
        set_state(&store, download, State::Succeeded { bytes: 1 });
        store.with_index(|view| {
            assert!(view.pending_edit(session).is_none());
            assert!(matches!(edits.reconcile(view).as_slice(), [Event::Open(p)] if *p == path));
            assert!(edits.reconcile(view).is_empty());
        });
        Ok(())
    }

    #[test]
    fn retry_queued_before_another_save_keeps_exclusive_ownership() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (id, download, path) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        set_state(&store, download, State::Succeeded { bytes: 1 });
        store.with_index(|jobs| edits.reconcile(jobs));
        let first = edits.upload(&store, id, false)?;
        set_state(&store, first, State::Failed("offline".into()));
        store.with_index(|jobs| edits.reconcile(jobs));
        edits.modified(&path);
        store.change_job(first, Job::retry)?;
        assert!(edits.upload(&store, id, true).is_err());
        store.with_index(|jobs| edits.reconcile(jobs));
        assert!(edits.prompt().is_none());
        assert_eq!(store.jobs().len(), 2);
        set_state(&store, first, State::Failed("offline".into()));
        store.with_index(|jobs| edits.reconcile(jobs));
        assert_eq!(edits.prompt().unwrap().id, id);
        Ok(())
    }

    #[test]
    fn later_save_supersedes_failed_upload_and_prevents_stale_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (id, download, path) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        set_state(&store, download, State::Succeeded { bytes: 1 });
        store.with_index(|jobs| edits.reconcile(jobs));
        let first = edits.upload(&store, id, false)?;
        set_state(&store, first, State::Failed("offline".into()));
        store.with_index(|jobs| edits.reconcile(jobs));
        std::fs::write(&path, "new save")?;
        edits.modified(&path);
        let second = edits.upload(&store, id, true)?;
        set_state(&store, second, State::Succeeded { bytes: 8 });
        assert!(matches!(
            store.with_index(|jobs| edits.reconcile(jobs)).as_slice(),
            [Event::Uploaded(_), Event::Discard(_)]
        ));
        assert!(store.change_job(first, Job::retry).is_err());
        Ok(())
    }

    #[test]
    fn failed_upload_retains_copy_until_successful_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (id, download, path) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        assert!(edits.upload(&store, id, true).is_err());
        set_state(&store, download, State::Succeeded { bytes: 1 });
        assert!(
            matches!(store.with_index(|jobs| edits.reconcile(jobs)).as_slice(), [Event::Open(p)] if p == &path)
        );
        std::fs::write(&path, "edited")?;
        edits.modified(&path);
        let upload = edits.upload(&store, id, true)?;
        assert!(edits.upload(&store, id, true).is_err());
        set_state(&store, upload, State::Failed("offline".into()));
        assert!(store.with_index(|jobs| edits.reconcile(jobs)).is_empty());
        assert_eq!(edits.names().collect::<Vec<_>>(), ["a"]);
        store.change_job(upload, Job::retry)?;
        store.with_index(|jobs| edits.reconcile(jobs));
        assert!(edits.decline(id, true).is_none());
        set_state(&store, upload, State::Succeeded { bytes: 2 });
        assert!(
            matches!(store.with_index(|jobs| edits.reconcile(jobs)).as_slice(),
            [Event::Uploaded(name), Event::Discard(p)] if name=="a" && p==&path)
        );
        assert!(store.with_index(|jobs| edits.reconcile(jobs)).is_empty());
        assert_eq!(edits.names().count(), 0);
        Ok(())
    }

    #[test]
    fn atomic_save_between_polls_survives_finish() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (id, download, path) = edits.download(
            &store,
            site("one"),
            RemotePath::from("/a"),
            dir.path(),
            b"a",
        )?;
        std::fs::write(&path, "old")?;
        set_state(&store, download, State::Succeeded { bytes: 3 });
        store.with_index(|jobs| edits.reconcile(jobs));
        let upload = edits.upload(&store, id, true)?;
        let replacement = dir.path().join("replacement");
        std::fs::write(&replacement, "new")?;
        std::fs::rename(replacement, &path)?;
        set_state(&store, upload, State::Succeeded { bytes: 3 });
        assert!(matches!(
            store.with_index(|jobs| edits.reconcile(jobs)).as_slice(),
            [Event::Uploaded(_)]
        ));
        assert_eq!(edits.prompt().unwrap().id, id);
        Ok(())
    }

    #[test]
    fn concurrent_edits_keep_original_site_and_new_changes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (a, first, left) = edits.download(
            &store,
            site("one"),
            RemotePath::from("/one/a"),
            dir.path(),
            b"a",
        )?;
        let (b, second, right) = edits.download(
            &store,
            site("two"),
            RemotePath::from("/two/a"),
            other.path(),
            b"a",
        )?;
        for id in [second, first] {
            set_state(&store, id, State::Succeeded { bytes: 0 });
        }
        assert_eq!(store.with_index(|jobs| edits.reconcile(jobs)).len(), 2);
        edits.modified(&right);
        edits.modified(&right);
        edits.modified(&left);
        assert_eq!(edits.prompt().unwrap().id, b);
        let upload = edits.upload(&store, b, true)?;
        let jobs = store.jobs();
        let job = jobs.iter().find(|job| job.id == upload).unwrap();
        assert!(job.site == site("two"));
        assert!(
            matches!(&job.paths,TransferPaths::Upload{remote,local} if remote.as_bytes()==b"/two/a" && local==&right)
        );
        edits.modified(&right);
        assert_eq!(edits.prompt().unwrap().id, a);
        assert_eq!(edits.decline(a, true), Some(left));
        assert!(edits.prompt().is_none());
        set_state(&store, upload, State::Succeeded { bytes: 1 });
        assert!(matches!(
            store.with_index(|jobs| edits.reconcile(jobs)).as_slice(),
            [Event::Uploaded(_)]
        ));
        assert_eq!(edits.prompt().unwrap().id, b);
        assert_eq!(edits.decline(b, true), Some(right));
        assert!(edits.prompt().is_none());
        Ok(())
    }

    #[test]
    fn invalid_names_never_queue_and_removed_download_is_cleaned_up() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        for bad in [b"../x".as_slice(), b"\xff"] {
            assert!(
                edits
                    .download(&store, site("one"), RemotePath::from("/x"), dir.path(), bad)
                    .is_err()
            );
        }
        assert!(store.jobs().is_empty());
        let (_, _, path) = edits.download(
            &store,
            site("one"),
            RemotePath::from("/x"),
            dir.path(),
            b"x",
        )?;
        assert!(
            matches!(edits.reconcile(IndexedJobs::empty()).as_slice(), [Event::Discard(p)] if p == &path)
        );
        assert_eq!(edits.names().count(), 0);
        Ok(())
    }
}
