//! Remote edit sessions outlive the browser tab that initiated the download.
use crate::store::{ConflictHandling, Job, JobKind, Priority, State, Store};
use anyhow::{Context, Result, ensure};
use fileclaw_sftp::browser::{RemotePath, SiteIdentity};
use fileclaw_sftp::files::is_basename;
use fileclaw_sftp::transfer::{DestinationPolicy, TransferPaths};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct Edit {
    pub id: Uuid,
    pub site: SiteIdentity,
    pub remote: RemotePath,
    pub local: PathBuf,
    pub name: String,
    job: Option<Uuid>,
    downloaded: bool,
    finish: bool,
    busy: bool,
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

fn enqueue(store: &Store, site: SiteIdentity, paths: TransferPaths) -> Result<Uuid> {
    let id = Uuid::new_v4();
    store.edit(|jobs| {
        jobs.push(Job {
            id,
            site,
            paths,
            size: None,
            priority: Priority::High,
            policy: DestinationPolicy::Replace,
            state: State::Waiting,
            kind: JobKind::File,
            conflict: ConflictHandling::default(),
            retained_partials: Vec::new(),
            resume: None,
        });
        Ok(())
    })?;
    Ok(id)
}

impl Registry {
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.edits.iter().map(|edit| edit.name.as_str())
    }

    pub fn download(
        &mut self,
        store: &Store,
        site: SiteIdentity,
        remote: RemotePath,
        directory: &Path,
        name: &[u8],
    ) -> Result<(Uuid, Uuid, PathBuf)> {
        ensure!(is_basename(name), "Invalid remote filename");
        let name = std::str::from_utf8(name).context("The editor requires a UTF-8 filename")?;
        ensure!(
            directory.is_absolute() && directory.is_dir(),
            "No folder for the edited file"
        );
        let local = directory.join(name);
        let id = Uuid::new_v4();
        let job = enqueue(
            store,
            site.clone(),
            TransferPaths::Download {
                remote: remote.clone(),
                local: local.clone(),
            },
        )?;
        self.edits.push(Edit {
            id,
            site,
            remote,
            local: local.clone(),
            name: name.into(),
            job: Some(job),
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

    pub fn upload(&mut self, store: &Store, id: Uuid, finish: bool) -> Result<Uuid> {
        let edit = self
            .edits
            .iter_mut()
            .find(|e| e.id == id)
            .context("It is no longer being edited")?;
        ensure!(
            edit.downloaded && !edit.busy,
            "An edit transfer is already pending"
        );
        let job = enqueue(
            store,
            edit.site.clone(),
            TransferPaths::Upload {
                local: edit.local.clone(),
                remote: edit.remote.clone(),
            },
        )?;
        edit.job = Some(job);
        edit.finish = finish;
        edit.busy = true;
        self.changed.retain(|entry| *entry != id);
        Ok(job)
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
    pub fn reconcile(&mut self, jobs: &[Job]) -> Vec<Event> {
        let mut events = Vec::new();
        self.edits.retain_mut(|edit| {
            let Some(id) = edit.job else { return true };
            let job = jobs.iter().find(|job| job.id == id);
            edit.busy = false;
            match job.map(|job| &job.state) {
                Some(State::Waiting | State::Active(_) | State::Conflict { .. }) => {
                    edit.busy = true
                }
                Some(State::Succeeded { .. }) => {
                    edit.job = None;
                    if edit.downloaded {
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
    fn failed_upload_retains_copy_until_successful_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("queue"))?;
        let mut edits = Registry::default();
        let (id, download, path) =
            edits.download(&store, site("a"), RemotePath::from("/a"), dir.path(), b"a")?;
        assert!(edits.upload(&store, id, true).is_err());
        set_state(&store, download, State::Succeeded { bytes: 1 });
        assert!(
            matches!(edits.reconcile(&store.jobs()).as_slice(), [Event::Open(p)] if p == &path)
        );
        edits.modified(&path);
        let upload = edits.upload(&store, id, true)?;
        assert!(edits.upload(&store, id, true).is_err());
        set_state(&store, upload, State::Failed("offline".into()));
        assert!(edits.reconcile(&store.jobs()).is_empty());
        assert_eq!(edits.names().collect::<Vec<_>>(), ["a"]);
        store.change_job(upload, Job::retry)?;
        edits.reconcile(&store.jobs());
        assert!(edits.decline(id, true).is_none());
        set_state(&store, upload, State::Succeeded { bytes: 2 });
        assert!(matches!(edits.reconcile(&store.jobs()).as_slice(),
            [Event::Uploaded(name), Event::Discard(p)] if name=="a" && p==&path));
        assert!(edits.reconcile(&store.jobs()).is_empty());
        assert_eq!(edits.names().count(), 0);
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
        assert_eq!(edits.reconcile(&store.jobs()).len(), 2);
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
            edits.reconcile(&store.jobs()).as_slice(),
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
        assert!(matches!(edits.reconcile(&[]).as_slice(), [Event::Discard(p)] if p == &path));
        assert_eq!(edits.names().count(), 0);
        Ok(())
    }
}
