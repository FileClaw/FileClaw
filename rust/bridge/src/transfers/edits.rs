use super::*;
use fileclaw_core::edits::Event;

impl ffi::ConnectionBrowser {
    // QML supplies a distinct live browser tab. Only copy its data on the GUI thread.
    pub(crate) unsafe fn edit_remote_file(
        mut self: Pin<&mut Self>,
        tab: *mut Self,
        id: &QString,
        directory: &QString,
    ) -> QVariant {
        let Some(tab) = (unsafe { tab.as_ref() }) else {
            return QVariant::default();
        };
        if !self.as_mut().accepts_write() {
            return QVariant::default();
        }
        let result = (|| -> Result<_> {
            ensure!(*self.queue_ready(), "The transfer queue is not ready");
            ensure!(
                !*tab.busy(),
                "Wait for the remote directory to finish loading"
            );
            let state = tab.rust();
            let session = state.session.as_ref().context("Connect to an SFTP site")?;
            let entry = state.entries.entry(id)?;
            ensure!(
                entry.kind == EntryKind::File,
                "Only regular files can be viewed or edited"
            );
            self.as_mut().rust_mut().transfers.edits.prepare_download(
                session.identity().clone(),
                state.current_path.join(&entry.name),
                &PathBuf::from(directory.to_string()),
                entry.name.as_bytes(),
            )
        })();
        match result {
            Ok((edit, job, local)) => {
                let mut row = QMap::<QMapPair_QString_QVariant>::default();
                for (key, value) in [
                    ("edit", edit.to_string()),
                    ("job", job.id.to_string()),
                    ("local", local.to_string_lossy().into_owned()),
                ] {
                    row.insert(QString::from(key), QVariant::from(&QString::from(value)));
                }
                self.start_edit_job(job);
                QVariant::from(&row)
            }
            Err(error) => {
                self.edit_error(error.context("Could not open the file"));
                QVariant::default()
            }
        }
    }

    fn edit_error(self: Pin<&mut Self>, error: anyhow::Error) {
        if self
            .rust()
            .transfers
            .store()
            .is_ok_and(|store| store.write_failed())
        {
            self.storage_error(error);
        } else {
            self.set_transfer_error(QString::from(format!("{error:#}")));
        }
    }

    pub(crate) fn edited_file_changed(mut self: Pin<&mut Self>, path: &QString) {
        self.as_mut()
            .rust_mut()
            .transfers
            .edits
            .modified(&PathBuf::from(path.to_string()));
        self.edit_prompt_ready();
    }

    pub(crate) fn edit_prompt(&self) -> QVariant {
        let Some(edit) = self.rust().transfers.edits.prompt() else {
            return QVariant::default();
        };
        let mut row = QMap::<QMapPair_QString_QVariant>::default();
        for (key, value) in [
            ("edit", edit.id.to_string()),
            ("name", edit.name.clone()),
            ("site", edit.site.label()),
            ("remote", edit.remote.to_string_lossy().into_owned()),
        ] {
            row.insert(QString::from(key), QVariant::from(&QString::from(value)));
        }
        QVariant::from(&row)
    }

    pub(crate) fn upload_edited_file(
        mut self: Pin<&mut Self>,
        edit: &QString,
        finish: bool,
    ) -> QString {
        if !self.as_mut().accepts_write() {
            return QString::default();
        }
        let result = (|| -> Result<_> {
            ensure!(*self.queue_ready(), "The transfer queue is not ready");
            let id = Uuid::parse_str(&edit.to_string())?;
            self.as_mut()
                .rust_mut()
                .transfers
                .edits
                .prepare_upload(id, finish)
        })();
        match result {
            Ok(job) => {
                let id = job.id;
                self.start_edit_job(job);
                QString::from(id.to_string())
            }
            Err(error) => {
                self.edit_error(error.context("Could not upload the file"));
                QString::default()
            }
        }
    }

    pub(crate) fn decline_edit(mut self: Pin<&mut Self>, edit: &QString, finish: bool) {
        let Ok(id) = Uuid::parse_str(&edit.to_string()) else {
            return;
        };
        let discard = self.as_mut().rust_mut().transfers.edits.decline(id, finish);
        if let Some(path) = discard {
            self.as_mut().publish_edit_names();
            self.discard_edit(&QString::from(path.to_string_lossy().as_ref()));
        }
    }

    pub(crate) fn unuploaded_edit_names(&self) -> QStringList {
        let mut names = QStringList::default();
        for name in self.rust().transfers.edits.unuploaded_names() {
            names.append(QString::from(name));
        }
        names
    }

    fn publish_edit_names(self: Pin<&mut Self>) {
        let mut names = QStringList::default();
        for name in self.rust().transfers.edits.names() {
            names.append(QString::from(name));
        }
        self.set_edited_names(names);
    }

    pub(super) fn sync_edits(mut self: Pin<&mut Self>, jobs: IndexedJobs<'_>) {
        self.as_mut()
            .rust_mut()
            .transfers
            .requested_edits
            .retain(|id| {
                jobs.job(*id).is_some_and(|j| {
                    matches!(
                        j.state,
                        State::Waiting | State::Active(_) | State::Conflict { .. }
                    )
                })
            });
        if self.rust().transfers.edits.is_empty() {
            return;
        }
        let events = self.as_mut().rust_mut().transfers.edits.reconcile(jobs);
        self.as_mut().publish_edit_names();
        for event in events {
            match event {
                Event::Open(path) => self
                    .as_mut()
                    .edit_ready(&QString::from(path.to_string_lossy().as_ref())),
                Event::Uploaded(name) => self.as_mut().edit_uploaded(&QString::from(name)),
                Event::Discard(path) => self
                    .as_mut()
                    .discard_edit(&QString::from(path.to_string_lossy().as_ref())),
            }
        }
        if self.rust().transfers.edits.prompt().is_some() {
            self.edit_prompt_ready();
        }
    }

    fn start_edit_job(mut self: Pin<&mut Self>, job: Job) {
        let id = job.id;
        self.as_mut().set_transfer_error(QString::default());
        self.as_mut().work_submitted();
        let generation = self.rust().transfers.pause_generation;
        self.persist_reserved(
            move |store| fileclaw_core::edits::enqueue_edit(store, job),
            move |mut object, result| {
                let mut state = object.as_mut().rust_mut();
                state.transfers.edits.acknowledged(id, result.is_ok());
                if result.is_ok() {
                    state.transfers.request_edit(id, generation);
                }
                object.after_job_edit(result);
            },
        );
    }
}
