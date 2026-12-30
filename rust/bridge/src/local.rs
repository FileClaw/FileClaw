use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, ensure};
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QString, QStringList};
use fileclaw_sftp::deletion::{DeleteProgress, DeleteStep};
use fileclaw_sftp::error_message;
use fileclaw_sftp::files::{Entry, EntryKind, FileChange};
use fileclaw_sftp::local::{LocalDirectory, LocalLinkTarget};

use crate::deletion::{self, Deletion};
use crate::{ffi, file_list::Snapshot, messages, runtime};

/// A change to the folder that ends by listing it again.
enum Work {
    /// To be made before the listing.
    Change(FileChange<OsString>),
    /// Done already, with this message.
    Deleted(Arc<Deletion<OsString>>, Result<String>),
}

pub struct LocalBrowserRust {
    pub(super) path: QString,
    pub(super) tree_path: QString,
    pub(super) status: QString,
    pub(super) busy: bool,
    pub(super) stoppable: bool,
    pub(super) deletions: i32,
    /// Ends the running delete early.
    stop: Arc<AtomicBool>,
    pub(super) listing: QString,
    pub(super) revision: QString,
    directory: Option<Arc<LocalDirectory>>,
    entries: Snapshot<OsString>,
    active_link: Option<(QString, LocalLinkTarget)>,
    show_hidden: bool,
    /// Enter links to folders under their own name, not at their target.
    pub(super) keep_link_paths: bool,
}

impl Default for LocalBrowserRust {
    fn default() -> Self {
        let entries = Snapshot::default();
        Self {
            path: QString::default(),
            tree_path: QString::default(),
            status: QString::default(),
            busy: false,
            stoppable: false,
            deletions: 0,
            stop: Arc::default(),
            listing: QString::default(),
            revision: entries.revision(),
            directory: None,
            entries,
            active_link: None,
            show_hidden: false,
            keep_link_paths: false,
        }
    }
}

impl LocalBrowserRust {
    pub(super) fn directory(&self) -> Option<&LocalDirectory> {
        self.directory.as_deref()
    }

    pub(super) fn shows_hidden(&self) -> bool {
        self.show_hidden
    }
}

impl ffi::LocalBrowser {
    // Transfer destinations use the resolved directory even when the panel keeps link paths.
    pub(super) fn shows_directory(&self, folder: &QString) -> bool {
        self.rust()
            .directory
            .as_ref()
            .is_some_and(|directory| directory.real_path().to_string_lossy() == folder.to_string())
    }

    pub(crate) fn transfer_directory(&self) -> Result<&Path> {
        ensure!(
            !*self.busy(),
            "Wait for the local directory to finish loading"
        );
        self.rust()
            .directory
            .as_deref()
            .context("Open a local directory")?
            .checked_real_path()
    }

    // Use the snapshot for previews. Only check the directory on disk when queuing.
    pub(crate) fn drop_directory(&self, target: &QString) -> Result<PathBuf> {
        let directory = self
            .rust()
            .directory
            .as_ref()
            .context("Open a local directory")?;
        match target.to_string().as_str() {
            "" => Ok(directory.real_path().to_owned()),
            ".." => Ok(directory
                .path()
                .parent()
                .context("No parent folder")?
                .to_owned()),
            path if path.starts_with('/') => Ok(PathBuf::from(path)), // Local directory tree
            _ => {
                let entry = self.transfer_entry(target)?;
                ensure!(
                    entry.kind == EntryKind::Directory || entry.details.link_to_directory,
                    "Choose a destination folder"
                );
                Ok(directory.real_path().join(&entry.name))
            }
        }
    }

    pub(super) fn drop_path(&self, target: &QString) -> QString {
        self.drop_directory(target)
            .map(|p| QString::from(p.to_string_lossy().as_ref()))
            .unwrap_or_default()
    }

    pub(crate) fn transfer_entry(&self, id: &QString) -> Result<&Entry<OsString>> {
        self.rust().entries.entry(id)
    }

    pub(crate) fn local_source(
        &self,
        directory: &Path,
        id: &QString,
    ) -> Result<(PathBuf, EntryKind, Option<u64>)> {
        let entry = self.transfer_entry(id)?;
        if entry.kind == EntryKind::Link {
            let Some((_, target)) = self
                .rust()
                .active_link
                .as_ref()
                .filter(|(link, _)| link == id)
            else {
                anyhow::bail!("Open the symbolic link to resolve its target");
            };
            return Ok((target.path.clone(), target.kind, target.size));
        }
        Ok((directory.join(&entry.name), entry.kind, entry.size))
    }

    pub(super) fn resolve_link(mut self: Pin<&mut Self>, id: &QString, preview: bool) {
        if *self.busy() {
            return;
        }
        let Some(directory) = self.rust().directory.clone() else {
            return;
        };
        let Ok(entry) = self.transfer_entry(id) else {
            return;
        };
        if entry.kind != EntryKind::Link {
            return;
        }
        let name = entry.name.clone();
        let id = id.to_string();
        let Ok(runtime) = runtime() else {
            if !preview {
                self.report_local("Error · Cannot start symbolic link lookup".into());
            }
            return;
        };
        if !preview {
            self.as_mut().set_busy(true);
            self.as_mut()
                .set_status(QString::from("Resolving symbolic link…"));
        }
        let qt_thread = self.qt_thread();
        runtime.spawn_blocking(move || {
            let result = directory.resolve_link(&name);
            let path = directory.path().join(name);
            let message = match &result {
                Ok(target) => messages::link_message(&path, &target.path, preview),
                Err(error) => format!(
                    "Error · Cannot follow symbolic link {path:?}: {}",
                    error_message(error)
                ),
            };
            let _ = qt_thread.queue(move |mut object| {
                let id = QString::from(id);
                let message = QString::from(message);
                if !preview {
                    object.as_mut().set_status(message.clone());
                    object.as_mut().set_busy(false);
                }
                if object.transfer_entry(&id).is_err() {
                    return;
                }
                object.as_mut().local_log_message(&message, preview);
                if !preview && let Ok(target) = result {
                    let folder = target.kind == EntryKind::Directory;
                    object.as_mut().rust_mut().active_link = Some((id.clone(), target));
                    object.as_mut().local_link_resolved(&id, folder);
                    object.rust_mut().active_link = None;
                }
            });
        });
    }

    pub(super) fn navigate(self: Pin<&mut Self>, path: &QString) {
        let text = path.to_string();
        let target = match self.rust().directory.as_ref() {
            Some(directory) if directory.path().to_string_lossy() == text => {
                directory.path().to_owned()
            }
            Some(directory) => directory.path().join(text),
            None => PathBuf::from(text),
        };
        let open = if self.rust().keep_link_paths {
            LocalDirectory::open_logical
        } else {
            LocalDirectory::open
        };
        self.read(move || open(&target).map(Arc::new), None);
    }

    pub(super) fn enter_directory(self: Pin<&mut Self>, entry_id: &QString) {
        if let Some((id, target)) = &self.rust().active_link
            && id == entry_id
            && target.kind == EntryKind::Directory
        {
            if self.rust().keep_link_paths
                && let Some(directory) = self.rust().directory.clone()
                && let Ok(entry) = self.rust().entries.entry(entry_id)
            {
                // Keep the link's name in the path, so ".." comes back here.
                let name = entry.name.clone();
                self.read(move || directory.open_link(&name).map(Arc::new), None);
            } else {
                let path = target.path.clone();
                self.read(move || LocalDirectory::open(&path).map(Arc::new), None);
            }
        } else if let Some(directory) = self.rust().directory.clone()
            && let Ok(entry) = self.rust().entries.entry(entry_id)
            && entry.kind == EntryKind::Directory
        {
            let name = entry.name.clone();
            self.read(move || directory.open_child(&name).map(Arc::new), None);
        }
    }

    pub(super) fn refresh(self: Pin<&mut Self>) {
        if let Some(directory) = self.rust().directory.clone() {
            self.read(move || Ok(directory), None);
        }
    }

    pub(super) fn set_show_hidden(mut self: Pin<&mut Self>, show: bool) {
        if !*self.busy() {
            self.as_mut().rust_mut().show_hidden = show;
            self.refresh();
        }
    }

    pub(super) fn create_directory(self: Pin<&mut Self>, revision: &QString, name: &QString) {
        let change = self.rust().entries.create_directory(revision, name);
        self.change(change);
    }

    pub(super) fn file_path(&self, entry_id: &QString) -> QString {
        // An editor can write back. Only expose the original regular file, never a link target.
        if let Ok(directory) = self.transfer_directory()
            && let Ok(entry) = self.transfer_entry(entry_id)
            && entry.kind == EntryKind::File
        {
            let path = directory.join(&entry.name);
            if let Some(text) = path.to_str() {
                return QString::from(text);
            }
        }
        QString::default()
    }

    pub(super) fn create_file(self: Pin<&mut Self>, revision: &QString, name: &QString) {
        let change = self.rust().entries.create_file(revision, name);
        self.change(change);
    }

    pub(super) fn rename_entry(self: Pin<&mut Self>, entry_id: &QString, name: &QString) {
        let change = self.rust().entries.rename(entry_id, name);
        self.change(change);
    }

    pub(super) fn delete_entries(mut self: Pin<&mut Self>, entry_ids: &QStringList) {
        if *self.busy() {
            return;
        }
        let Some(directory) = self.rust().directory.clone() else {
            return;
        };
        let deletion = match self.rust().entries.delete(entry_ids) {
            Ok(deletion) => Arc::new(deletion),
            Err(error) => {
                self.report_local(format!("Error · {}", error_message(&error)));
                return;
            }
        };
        let Some(runtime) = self.as_mut().background() else {
            return;
        };
        if let Some(message) = deletion.announcement(directory.path()) {
            self.as_mut().report_local(message);
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.as_mut().rust_mut().stop = stop.clone();
        self.as_mut().set_stoppable(true);
        self.as_mut().set_busy(true);
        self.as_mut().set_status(QString::from("Deleting…"));
        let qt_thread = self.qt_thread();
        runtime.spawn(async move {
            let progress = Arc::new(DeleteProgress::default());
            let show = |news| {
                let deletion = deletion.clone();
                let _ = qt_thread.queue(move |object| object.show_deleted(&deletion, news));
            };
            let delete = tokio::task::spawn_blocking({
                let (directory, deletion) = (directory.clone(), deletion.clone());
                let progress = progress.clone();
                move || directory.delete(&deletion.entries, &stop, &progress)
            });
            let outcome = deletion::watched(delete, &progress, show).await;
            let mut news = progress.take();
            let message = outcome
                .unwrap_or_else(|error| Err(error.into()))
                .and_then(|end| end.message(&deletion.entries, &mut news.failures));
            show(news);
            let work = Work::Deleted(deletion, message);
            let _ = qt_thread.queue(move |mut object| {
                object.as_mut().set_stoppable(false);
                object.list(move || Ok(directory), Some(work));
            });
        });
    }

    /// Shows what a running delete has done since the last time.
    fn show_deleted(mut self: Pin<&mut Self>, deletion: &Deletion<OsString>, news: DeleteStep) {
        // The log shows no more than this.
        let hidden = news.failures.len().saturating_sub(80);
        for failure in news.failures.iter().skip(hidden) {
            self.as_mut()
                .local_log_message(&QString::from(format!("Error · {failure}")), false);
        }
        if deletion.take_off(&news.gone) {
            let deletions = self.deletions().wrapping_add(1);
            self.as_mut().set_deletions(deletions);
        }
        // Not once it is stopping.
        if *self.stoppable() {
            self.set_status(QString::from(deletion::status(news.deleted)));
        }
    }

    pub(super) fn cancel(mut self: Pin<&mut Self>) {
        if *self.stoppable() {
            self.stop.store(true, Ordering::Relaxed);
            self.as_mut().set_stoppable(false);
            self.set_status(QString::from("Stopping…"));
        }
    }

    fn report_local(mut self: Pin<&mut Self>, message: String) {
        let message = QString::from(message);
        self.as_mut().set_status(message.clone());
        self.local_log_message(&message, false);
    }

    fn change(self: Pin<&mut Self>, change: Result<FileChange<OsString>>) {
        if let Some(directory) = self.rust().directory.clone() {
            match change {
                Ok(change) => self.read(move || Ok(directory), Some(Work::Change(change))),
                Err(error) => self.report_local(format!("Error · {}", error_message(&error))),
            }
        }
    }

    fn read(
        self: Pin<&mut Self>,
        open: impl FnOnce() -> Result<Arc<LocalDirectory>> + Send + 'static,
        work: Option<Work>,
    ) {
        if !*self.busy() {
            self.list(open, work);
        }
    }

    fn background(self: Pin<&mut Self>) -> Option<&'static tokio::runtime::Runtime> {
        match runtime() {
            Ok(runtime) => Some(runtime),
            Err(error) => {
                self.report_local(format!("Error · Could not start background work: {error}"));
                None
            }
        }
    }

    fn list(
        mut self: Pin<&mut Self>,
        open: impl FnOnce() -> Result<Arc<LocalDirectory>> + Send + 'static,
        work: Option<Work>,
    ) {
        let Some(runtime) = self.as_mut().background() else {
            self.set_busy(false);
            return;
        };
        let show_hidden = self.rust().show_hidden;
        let qt_thread = self.qt_thread();
        self.as_mut().set_busy(true);
        self.as_mut()
            .set_status(QString::from("Reading local directory…"));
        runtime.spawn_blocking(move || {
            let mut operation = None;
            let mut changed = false;
            let listing = open().and_then(|directory| {
                let result = match &work {
                    None => None,
                    Some(Work::Change(change)) => Some(
                        directory
                            .change(change)
                            .map(|()| change.success_message())
                            .map_err(|error| error_message(&error)),
                    ),
                    Some(Work::Deleted(_, message)) => {
                        Some(message.as_ref().cloned().map_err(error_message))
                    }
                };
                changed = matches!(result, Some(Ok(_)));
                operation = result
                    .map(|result| result.unwrap_or_else(|reason| format!("Error · {reason}")));
                let entries = directory.panel_entries(show_hidden).with_context(|| {
                    format!("Could not read local folder {:?}", directory.path())
                })?;
                Ok((directory, entries))
            });
            let _ = qt_thread.queue(move |mut object| {
                let mut changed_id = None;
                let mut kept = None;
                let message = match listing {
                    Ok((directory, entries)) => {
                        let message = operation
                            .unwrap_or_else(|| messages::listed(directory.path(), entries.len()));
                        let path = QString::from(directory.path().to_string_lossy().as_ref());
                        let tree_path =
                            QString::from(directory.path().to_str().unwrap_or_default());
                        let mut state = object.as_mut().rust_mut();
                        state.entries.replace(entries);
                        match &work {
                            Some(Work::Change(change)) if changed => {
                                changed_id = state.entries.changed_id(change);
                            }
                            Some(Work::Deleted(deletion, _)) => {
                                kept = Some(state.entries.ids(&deletion.names()));
                            }
                            _ => {}
                        }
                        state.directory = Some(directory);
                        object.as_mut().set_path(path);
                        object.as_mut().set_tree_path(tree_path);
                        object.as_mut().publish_rows();
                        message
                    }
                    Err(error) => {
                        if let Some(operation) = operation {
                            object.as_mut().rust_mut().entries.replace(Vec::new());
                            object.as_mut().publish_rows();
                            object
                                .as_mut()
                                .local_log_message(&QString::from(operation), false);
                            messages::refresh_failed(changed, &error_message(&error))
                        } else {
                            format!("Error · {}", error_message(&error))
                        }
                    }
                };
                object.as_mut().report_local(message);
                object.as_mut().set_busy(false);
                if let Some(id) = changed_id {
                    object.as_mut().local_entry_changed(&id);
                }
                if let Some(ids) = kept {
                    object.local_selection_kept(&ids);
                }
            });
        });
    }

    fn publish_rows(mut self: Pin<&mut Self>) {
        let directory = self.rust().directory.clone();
        let hidden = self.rust().show_hidden;
        let listing = self
            .as_mut()
            .rust_mut()
            .entries
            .publish_local(directory, hidden);
        let revision = self.rust().entries.revision();
        self.as_mut().set_revision(revision);
        self.set_listing(listing);
    }
}
