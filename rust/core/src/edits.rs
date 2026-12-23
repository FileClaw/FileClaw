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
use std::time::Instant;
use uuid::Uuid;

pub struct Edit {
    remote_digest: Option<[u8; 32]>,
    uploading: Option<LocalVersion>,
    pub id: Uuid,
    pub site: SiteIdentity,
    pub remote: RemotePath,
    pub local: PathBuf,
    pub name: String,
    job: Option<Uuid>,
    downloaded: bool,
    /// Delete the local copy once its upload succeeds.
    finish: bool,
    busy: bool,
    saving: bool,
    /// When the server was last known to have the file at `remote`.
    confirmed: Instant,
}

impl Edit {
    pub fn downloaded(&self) -> bool {
        self.downloaded
    }

    /// Whether the local copy can go: no transfer is reading or writing it.
    pub fn can_discard(&self) -> bool {
        self.downloaded && !self.busy
    }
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
            confirmed: Instant::now(),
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

    /// Leaves this change on the local copy, and the next save asks again. With `finish` the
    /// edit ends instead, and its local copy is returned to be deleted.
    pub fn decline(&mut self, id: Uuid, finish: bool) -> Option<PathBuf> {
        self.changed.retain(|entry| *entry != id);
        let position = self
            .edits
            .iter()
            .position(|e| finish && e.id == id && e.downloaded && !e.busy)?;
        Some(self.edits.remove(position).local)
    }

    /// The edit a remote file already has. A download that failed left nothing to reopen,
    /// so it does not count.
    pub fn existing(&self, site: &SiteIdentity, remote: &RemotePath) -> Option<&Edit> {
        self.edits.iter().find(|edit| {
            edit.site == *site && edit.remote == *remote && (edit.downloaded || edit.busy)
        })
    }

    /// Ends an edit and downloads its file again. Returns the old local copy, to be deleted.
    pub fn prepare_again(&mut self, id: Uuid, directory: &Path) -> Result<(Job, PathBuf)> {
        let position = self
            .edits
            .iter()
            .position(|edit| edit.id == id)
            .context("It is no longer being edited")?;
        let edit = &self.edits[position];
        ensure!(edit.can_discard(), "An edit transfer is already pending");
        let (site, remote) = (edit.site.clone(), edit.remote.clone());
        let name = remote.as_bytes().rsplit(|b| *b == b'/').next();
        let name = name.unwrap_or_default().to_owned();
        let (_, job, _) = self.prepare_download(site, remote, directory, &name)?;
        self.changed.retain(|entry| *entry != id);
        Ok((job, self.edits.remove(position).local))
    }

    /// Ends the edits whose file a folder listing no longer shows. `listed` answers for a
    /// name in `folder`, or `None` when the listing cannot tell. A listing requested before
    /// the file was last confirmed is too old to judge it.
    pub fn end_unlisted(
        &mut self,
        site: &SiteIdentity,
        folder: &RemotePath,
        requested: Instant,
        listed: impl Fn(&RemotePath) -> Option<bool>,
    ) -> Vec<Edit> {
        self.end(|edit| {
            edit.downloaded
                && !edit.busy
                && edit.site == *site
                && edit.confirmed < requested
                && edit
                    .remote
                    .as_bytes()
                    .rsplit(|byte| *byte == b'/')
                    .next()
                    .and_then(|name| std::str::from_utf8(name).ok())
                    .map(RemotePath::from)
                    .is_some_and(|name| {
                        folder.join(&name) == edit.remote && listed(&name) == Some(false)
                    })
        })
    }

    /// Ends the edit whose upload found its file gone from the server.
    pub fn end_deleted(&mut self, id: Uuid) -> Vec<Edit> {
        self.end(|edit| edit.id == id)
    }

    fn end(&mut self, gone: impl Fn(&Edit) -> bool) -> Vec<Edit> {
        let ended: Vec<_> = self.edits.extract_if(.., |edit| gone(edit)).collect();
        self.changed
            .retain(|id| !ended.iter().any(|edit| edit.id == *id));
        ended
    }

    // Follow retries by job ID, even after a failure. Changes saved while uploading
    // ask again. A removed download has no usable local copy.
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
                    edit.confirmed = Instant::now();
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
                        let unchanged = edit
                            .uploading
                            .take()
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
    fn declining_waits_for_the_next_save() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (id, download, path) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        std::fs::write(&path, "a")?;
        set_state(&store, download, State::Succeeded { bytes: 1 });
        store.with_index(|jobs| edits.reconcile(jobs));
        std::fs::write(&path, "ab")?;
        edits.modified(&path);
        assert_eq!(edits.prompt().unwrap().id, id);
        assert!(edits.decline(id, false).is_none());
        store.with_index(|jobs| edits.reconcile(jobs));
        assert!(edits.prompt().is_none());
        assert_eq!(std::fs::read(&path)?, b"ab");
        edits.modified(&path);
        assert_eq!(edits.prompt().unwrap().id, id);
        let upload = edits.upload(&store, id, false)?;
        set_state(&store, upload, State::Succeeded { bytes: 2 });
        store.with_index(|jobs| edits.reconcile(jobs));
        assert!(edits.prompt().is_none());
        assert_eq!(edits.names().count(), 1);
        Ok(())
    }

    #[test]
    fn finishing_deletes_the_copy_unless_it_changed_again() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (id, download, path) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        std::fs::write(&path, "a")?;
        assert!(edits.decline(id, true).is_none(), "still downloading");
        set_state(&store, download, State::Succeeded { bytes: 1 });
        store.with_index(|jobs| edits.reconcile(jobs));

        let upload = edits.upload(&store, id, true)?;
        assert!(edits.decline(id, true).is_none(), "still uploading");
        std::fs::write(&path, "changed again")?;
        set_state(&store, upload, State::Succeeded { bytes: 1 });
        assert!(matches!(
            store.with_index(|jobs| edits.reconcile(jobs)).as_slice(),
            [Event::Uploaded(_)]
        ));
        assert_eq!(edits.prompt().unwrap().id, id);

        let upload = edits.upload(&store, id, true)?;
        set_state(&store, upload, State::Succeeded { bytes: 1 });
        assert!(matches!(
            store.with_index(|jobs| edits.reconcile(jobs)).as_slice(),
            [Event::Uploaded(_), Event::Discard(p)] if *p == path
        ));
        assert!(edits.is_empty());

        let other = tempfile::tempdir()?;
        let (id, download, path) = edits.download(
            &store,
            site("a"),
            RemotePath::from("/a"),
            other.path(),
            b"a",
        )?;
        set_state(&store, download, State::Succeeded { bytes: 1 });
        store.with_index(|jobs| edits.reconcile(jobs));
        assert_eq!(edits.decline(id, true), Some(path));
        assert!(edits.is_empty());
        Ok(())
    }

    #[test]
    fn editing_anew_replaces_the_copy_of_the_same_file_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let again = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let remote = RemotePath::from("/www/a");
        let (id, download, path) =
            edits.download(&store, site("one"), remote.clone(), dir.path(), b"a")?;
        let found = edits.existing(&site("one"), &remote).unwrap();
        assert!(!found.downloaded() && !found.can_discard());
        assert!(edits.existing(&site("two"), &remote).is_none());
        assert!(
            edits
                .existing(&site("one"), &RemotePath::from("/a"))
                .is_none()
        );
        // Nothing to reopen after a failed download, so opening the file starts over.
        set_state(&store, download, State::Failed("offline".into()));
        store.with_index(|jobs| edits.reconcile(jobs));
        assert!(edits.existing(&site("one"), &remote).is_none());
        store.change_job(download, Job::retry)?;
        set_state(&store, download, State::Succeeded { bytes: 1 });
        store.with_index(|jobs| edits.reconcile(jobs));

        let upload = edits.upload(&store, id, false)?;
        assert!(!edits.existing(&site("one"), &remote).unwrap().can_discard());
        assert!(edits.prepare_again(id, again.path()).is_err());
        set_state(&store, upload, State::Failed("offline".into()));
        store.with_index(|jobs| edits.reconcile(jobs));

        edits.modified(&path);
        assert!(edits.prepare_again(id, Path::new("relative")).is_err());
        assert_eq!(edits.prompt().unwrap().id, id, "a refusal changes nothing");
        let (job, old) = edits.prepare_again(id, again.path())?;
        assert_eq!(old, path);
        assert!(
            matches!(&job.paths, TransferPaths::Download { remote: from, local }
                if *from == remote && *local == again.path().join("a"))
        );
        assert!(edits.prompt().is_none());
        assert_eq!(edits.names().count(), 1);
        Ok(())
    }

    #[test]
    fn a_file_gone_from_its_folder_ends_only_its_own_edit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let before = Instant::now();
        let mut open = |host, remote: &str| -> Result<(Uuid, PathBuf)> {
            let folder = dir.path().join(Uuid::new_v4().to_string());
            std::fs::create_dir(&folder)?;
            let (id, download, path) =
                edits.download(&store, site(host), RemotePath::from(remote), &folder, b"a")?;
            std::fs::write(&path, "a")?;
            set_state(&store, download, State::Succeeded { bytes: 1 });
            store.with_index(|jobs| edits.reconcile(jobs));
            Ok((id, path))
        };
        let (id, path) = open("one", "/www/a")?;
        let (elsewhere, _) = open("one", "/other/a")?;
        let (other_site, _) = open("two", "/www/a")?;
        std::fs::write(&path, "changed")?;
        edits.modified(&path);

        let here = site("one");
        let folder = RemotePath::from("/www");
        let after = Instant::now();
        // An old listing, a hidden name and a file still there end nothing.
        assert!(
            edits
                .end_unlisted(&here, &folder, before, |_| Some(false))
                .is_empty()
        );
        for answer in [None, Some(true)] {
            assert!(
                edits
                    .end_unlisted(&here, &folder, after, |_| answer)
                    .is_empty()
            );
        }
        let ended = edits.end_unlisted(&here, &folder, after, |_| Some(false));
        assert_eq!(ended.iter().map(|e| e.id).collect::<Vec<_>>(), [id]);
        assert!(edits.prompt().is_none());
        assert!(path.exists(), "the local copy is left alone");
        edits.modified(&path);
        assert!(edits.prompt().is_none() && edits.upload(&store, id, false).is_err());

        // An upload in progress decides for itself.
        edits.upload(&store, elsewhere, false)?;
        assert!(
            edits
                .end_unlisted(&here, &RemotePath::from("/other"), after, |_| Some(false))
                .is_empty()
        );
        assert_eq!(edits.end_deleted(elsewhere).len(), 1);
        assert_eq!(edits.edits[0].id, other_site);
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
            let save = edits.upload(&store, id, false)?;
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
        assert!(edits.upload(&store, id, false).is_err());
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
        let second = edits.upload(&store, id, false)?;
        set_state(&store, second, State::Succeeded { bytes: 8 });
        assert!(matches!(
            store.with_index(|jobs| edits.reconcile(jobs)).as_slice(),
            [Event::Uploaded(_)]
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
        assert!(edits.upload(&store, id, false).is_err());
        set_state(&store, download, State::Succeeded { bytes: 1 });
        assert!(
            matches!(store.with_index(|jobs| edits.reconcile(jobs)).as_slice(), [Event::Open(p)] if p == &path)
        );
        std::fs::write(&path, "edited")?;
        edits.modified(&path);
        let upload = edits.upload(&store, id, false)?;
        assert!(edits.upload(&store, id, false).is_err());
        set_state(&store, upload, State::Failed("offline".into()));
        assert!(store.with_index(|jobs| edits.reconcile(jobs)).is_empty());
        assert_eq!(edits.names().collect::<Vec<_>>(), ["a"]);
        store.change_job(upload, Job::retry)?;
        store.with_index(|jobs| edits.reconcile(jobs));
        set_state(&store, upload, State::Succeeded { bytes: 2 });
        assert!(
            matches!(store.with_index(|jobs| edits.reconcile(jobs)).as_slice(),
            [Event::Uploaded(name)] if name=="a")
        );
        assert!(store.with_index(|jobs| edits.reconcile(jobs)).is_empty());
        assert_eq!(edits.names().collect::<Vec<_>>(), ["a"]);
        Ok(())
    }

    #[test]
    fn atomic_save_between_polls_asks_again() -> Result<()> {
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
        let upload = edits.upload(&store, id, false)?;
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
        let upload = edits.upload(&store, b, false)?;
        let jobs = store.jobs();
        let job = jobs.iter().find(|job| job.id == upload).unwrap();
        assert!(job.site == site("two"));
        assert!(
            matches!(&job.paths,TransferPaths::Upload{remote,local} if remote.as_bytes()==b"/two/a" && local==&right)
        );
        edits.modified(&right);
        assert_eq!(edits.prompt().unwrap().id, a);
        edits.decline(a, false);
        assert!(edits.prompt().is_none());
        set_state(&store, upload, State::Succeeded { bytes: 1 });
        assert!(matches!(
            store.with_index(|jobs| edits.reconcile(jobs)).as_slice(),
            [Event::Uploaded(_)]
        ));
        assert_eq!(edits.prompt().unwrap().id, b);
        edits.decline(b, false);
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
