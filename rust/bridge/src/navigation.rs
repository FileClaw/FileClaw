//! Remote navigation, listing publication and file operations.
use super::*;
use crate::deletion::{self, Deletion};
use crate::visited::{Entries, Unconfirmed};
use fileclaw_sftp::browser::{PermissionChange, folder_warning, logical_path};
use fileclaw_sftp::deletion::{DeleteProgress, DeleteStep};
use fileclaw_sftp::error_message;
use fileclaw_sftp::permissions::ModeChange;

/// A change to the server that ends by listing the folder again.
enum Work {
    Files(FileChange<RemotePath>),
    Permissions(PermissionChange),
    Delete(Arc<Deletion<RemotePath>>),
}

impl ffi::ConnectionBrowser {
    pub(super) fn navigate(self: Pin<&mut Self>, path: &QString) {
        let target = self.typed_path(&path.to_string());
        self.load(target);
    }

    /// The remote path that text stands for, from the folder shown.
    pub(super) fn typed_path(&self, path: &str) -> RemotePath {
        let current = &self.rust().current_path;
        if path == current.to_string_lossy() {
            current.clone()
        } else if path.starts_with('/') {
            RemotePath::from(path)
        } else if path == ".."
            // The folder shown has no links or dots left to resolve, so this names its parent.
            && let Some(parent) = logical_path(&current.join(path))
        {
            parent
        } else {
            current.join(path)
        }
    }

    pub(super) fn resolve_link(mut self: Pin<&mut Self>, id: &QString, preview: bool) {
        if *self.busy() {
            return;
        }
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        let Ok(entry) = self.rust().entries.entry(id) else {
            return;
        };
        if entry.kind != EntryKind::Link {
            return;
        }
        let path = self.rust().current_path.join(&entry.name);
        let id = id.to_string();
        let Ok(runtime) = runtime() else {
            if !preview {
                self.report("Error · Cannot start symbolic link lookup");
            }
            return;
        };
        if !preview {
            self.as_mut().abort_request();
            self.as_mut().set_busy(true);
            self.as_mut()
                .set_status(QString::from("Resolving symbolic link…"));
        }
        let request = self.rust().request;
        let qt_thread = self.qt_thread();
        let task = runtime.spawn(async move {
            let result = session.resolve_link(path.clone()).await;
            let _ = qt_thread.queue(move |mut object| {
                if object.rust().request != request {
                    return;
                }
                if !preview {
                    object.as_mut().finish_request();
                }
                let id = QString::from(id);
                if object.rust().request != request || object.rust().entries.entry(&id).is_err() {
                    return;
                }
                let message = match &result {
                    Ok(target) => messages::link_message(&path, &target.path, preview),
                    Err(error) => format!(
                        "Error · Cannot follow symbolic link {path:?}: {}",
                        error_message(error)
                    ),
                };
                if preview {
                    object
                        .as_mut()
                        .trace()
                        .log(Level::Debug, "Debug:", || message);
                    return;
                }
                object.as_mut().report(message);
                if let Ok(target) = result {
                    let folder = target.kind == EntryKind::Directory;
                    object.as_mut().rust_mut().active_link = Some((id.clone(), target));
                    object.as_mut().link_resolved(&id, folder);
                    object.rust_mut().active_link = None;
                }
            });
        });
        if !preview {
            self.rust_mut().task = Some(task);
        }
    }

    pub(super) fn enter_directory(self: Pin<&mut Self>, entry_id: &QString) {
        let Ok((path, EntryKind::Directory, _)) = self.rust().remote_source(entry_id) else {
            return;
        };
        // Enter a link to a folder under its own name, so the
        // path and history stay where the user went and ".." comes back here.
        let path = match self.rust().entries.entry(entry_id) {
            Ok(entry) if entry.kind == EntryKind::Link && self.rust().keep_link_paths => {
                self.rust().current_path.join(&entry.name)
            }
            _ => path,
        };
        self.load(path);
    }

    pub(super) fn toggle_tree_folder(mut self: Pin<&mut Self>, node_id: &QString) {
        if *self.mutating() {
            return;
        }
        let Some(path) = self.rust().tree.path_for(node_id) else {
            return;
        };
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        let Ok(runtime) = runtime() else { return };
        let fetch = self.as_mut().rust_mut().tree.toggle(&path);
        self.as_mut().publish_tree();
        let Some(fetch) = fetch else { return };
        let show_hidden = self.rust().show_hidden;
        let keep_links = self.rust().keep_link_paths;
        let tree_reads = self.rust().tree_reads.clone();
        let qt_thread = self.qt_thread();
        runtime.spawn(async move {
            let Ok(_permit) = tree_reads.acquire_owned().await else { return };
            let result = session.directory(path.clone(), keep_links).await.and_then(|(actual, entries)| {
                anyhow::ensure!(actual == path, "The remote folder resolved to a different path. Refresh the parent directory.");
                Ok(entries.into_iter().filter(|entry| {
                    (entry.kind.is_dir() || (keep_links && entry.details.link_to_directory))
                        && visible_name(&entry.name, show_hidden)
                }).map(|entry| path.join(entry.name)).collect())
            });
            let _ = qt_thread.queue(move |mut object| {
                let (children, error) = match result {
                    Ok(children) => (Some(children), None),
                    Err(error) => (None, Some(error)),
                };
                if object.as_mut().rust_mut().tree.complete_fetch(&path, fetch, children) {
                    object.as_mut().publish_tree();
                    if let Some(error) = error {
                        object.report(format!("Error · {}", error_message(&error)));
                    }
                }
            });
        });
    }

    pub(super) fn open_tree_folder(self: Pin<&mut Self>, node_id: &QString) {
        if let Some(path) = self.rust().tree.path_for(node_id) {
            self.load(path);
        }
    }

    pub(super) fn create_directory(self: Pin<&mut Self>, revision: &QString, name: &QString) {
        let change = self.rust().entries.create_directory(revision, name);
        self.change(change);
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
        if *self.busy() || self.rust().session.is_none() {
            return;
        }
        match self.rust().entries.delete(entry_ids) {
            Ok(deletion) => {
                if let Some(message) = deletion.announcement(&self.rust().current_path) {
                    self.as_mut().report(message);
                }
                self.run(Work::Delete(Arc::new(deletion)));
            }
            Err(error) => self.report(format!("Error · {}", error_message(&error))),
        }
    }

    /// Shows what a running delete has done since the last time.
    fn show_deleted(mut self: Pin<&mut Self>, deletion: &Deletion<RemotePath>, news: DeleteStep) {
        if !news.failures.is_empty() {
            for failure in news.failures {
                self.as_mut()
                    .push_message(None, messages::plain(&format!("Error · {failure}")));
            }
            self.as_mut().publish_log();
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

    pub(super) fn choose_permissions(mut self: Pin<&mut Self>, entry_ids: &QStringList) -> QString {
        match self.rust().entries.permissions(entry_ids) {
            Ok((names, modes)) => {
                let directory = self.rust().current_path.clone();
                self.as_mut().rust_mut().permission_targets = Some((directory, names));
                QString::from(ModeChange::common(modes).to_string())
            }
            Err(error) => {
                self.as_mut().rust_mut().permission_targets = None;
                self.report(format!("Error · {}", error_message(&error)));
                QString::default()
            }
        }
    }

    pub(super) fn change_permissions(
        mut self: Pin<&mut Self>,
        mode: &QString,
        recurse: bool,
        files: bool,
        folders: bool,
    ) {
        if *self.busy() {
            return;
        }
        let Some((directory, names)) = self.as_mut().rust_mut().permission_targets.take() else {
            return;
        };
        let Some(mode) = ModeChange::parse(&mode.to_string()) else {
            self.report("Error · The entered chmod is invalid");
            return;
        };
        self.run(Work::Permissions(PermissionChange {
            directory,
            names,
            mode,
            recurse,
            files,
            folders,
        }));
    }

    pub(super) fn change(self: Pin<&mut Self>, change: anyhow::Result<FileChange<RemotePath>>) {
        if *self.busy() || self.rust().session.is_none() {
            return;
        }
        match change {
            Ok(change) => self.run(Work::Files(change)),
            Err(error) => self.report(format!("Error · {}", error_message(&error))),
        }
    }

    fn run(mut self: Pin<&mut Self>, work: Work) {
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        let Ok(runtime) = runtime() else { return };
        let path = self.rust().current_path.clone();
        let keep_links = self.rust().keep_link_paths;
        let qt_thread = self.qt_thread();
        self.as_mut().rust_mut().listing_requested = std::time::Instant::now();
        let stop = Arc::new(AtomicBool::new(false));
        self.as_mut().rust_mut().stop = stop.clone();
        self.as_mut().set_mutating(true);
        // Only these can take long enough to be worth ending.
        self.as_mut().set_stoppable(match &work {
            Work::Files(_) => false,
            Work::Permissions(change) => change.recurse,
            Work::Delete(_) => true,
        });
        self.as_mut().set_busy(true);
        self.as_mut().set_status(QString::from(match &work {
            Work::Files(_) => "Updating remote directory…",
            Work::Permissions(_) => "Changing permissions…",
            Work::Delete(_) => "Deleting…",
        }));
        let task = runtime.spawn(async move {
            let result = match &work {
                Work::Files(change) => session
                    .change(&path, change)
                    .await
                    .map(|()| change.success_message()),
                Work::Permissions(change) => session.change_permissions(change, &stop).await,
                Work::Delete(deletion) => {
                    let progress = DeleteProgress::default();
                    let show = |news| {
                        let deletion = deletion.clone();
                        let _ = qt_thread.queue(move |object| object.show_deleted(&deletion, news));
                    };
                    let entries = &deletion.entries;
                    let delete = session.delete(&path, entries, &stop, &progress);
                    let outcome = deletion::watched(delete, &progress, show).await;
                    let mut news = progress.take();
                    let message = outcome.and_then(|end| end.message(entries, &mut news.failures));
                    show(news);
                    message
                }
            };
            let listing = session.directory(path, keep_links).await;
            let warning = match (&work, &result, &listing) {
                (Work::Files(change), Ok(_), Ok((directory, entries))) => {
                    folder_warning(change, directory, entries)
                }
                _ => None,
            };
            let succeeded = result.is_ok();
            let message =
                result.unwrap_or_else(|error| format!("Error · {}", error_message(&error)));
            let _ = qt_thread.queue(move |mut object| {
                object.as_mut().set_mutating(false);
                object.as_mut().set_stoppable(false);
                let listed = listing.is_ok();
                object
                    .as_mut()
                    .apply_listing(listing, Some((message, succeeded)));
                if let Some(warning) = warning {
                    object.as_mut().report(format!("Warning · {warning}"));
                }
                if !listed {
                    return;
                }
                match work {
                    Work::Files(change) => {
                        if succeeded && let Some(id) = object.rust().entries.changed_id(&change) {
                            object.connection_entry_changed(&id);
                        }
                    }
                    Work::Permissions(change) => {
                        let ids = object.rust().entries.ids(&change.names);
                        object.selection_kept(&ids);
                    }
                    Work::Delete(deletion) => {
                        let ids = object.rust().entries.ids(&deletion.names());
                        object.selection_kept(&ids);
                    }
                }
            });
        });
        self.rust_mut().task = Some(task);
    }

    pub(super) fn refresh(self: Pin<&mut Self>) {
        let path = self.rust().current_path.clone();
        self.load(path);
    }

    pub(super) fn set_show_hidden(mut self: Pin<&mut Self>, show: bool) {
        if *self.mutating() {
            return;
        }
        self.as_mut().rust_mut().show_hidden = show;
        self.as_mut().rust_mut().tree.clear();
        self.as_mut().publish_tree();
        if *self.connected() {
            self.refresh();
        }
    }

    pub(super) fn load(mut self: Pin<&mut Self>, target: RemotePath) {
        if *self.mutating() {
            return;
        }
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        let Ok(runtime) = runtime() else { return };
        self.as_mut().stop_request();
        // Busy before anything changes on screen, so that nothing takes the list for a fresh one.
        self.as_mut().set_busy(true);
        self.as_mut().show_visited(&target);
        self.as_mut()
            .set_status(QString::from("Reading remote directory…"));
        self.as_mut().rust_mut().listing_requested = std::time::Instant::now();
        let request = self.rust().request;
        let keep_links = self.rust().keep_link_paths;
        let qt_thread = self.qt_thread();
        let task = runtime.spawn(async move {
            let start = target.as_bytes() == b".";
            let result = session.directory(target, keep_links).await;
            let _ = qt_thread.queue(move |mut object| {
                if object.rust().request != request {
                    return;
                }
                // The first folder, from an address or a site, may be missing. The error is
                // logged and the server's start folder opens instead.
                let retry = !start && result.is_err() && object.remote_path().is_empty();
                object.as_mut().apply_listing(result, None);
                if retry {
                    object.load(RemotePath::from("."));
                }
            });
        });
        self.rust_mut().task = Some(task);
    }

    /// Shows a folder as it was when last listed, until the server answers.
    fn show_visited(mut self: Pin<&mut Self>, path: &RemotePath) {
        let state = self.rust();
        let shown = state.current_path.clone();
        let entries = state.visited.recall(path).filter(|_| shown != *path);
        let checking = entries.is_some() || (state.unconfirmed.is_some() && shown == *path);
        if let Some(entries) = entries {
            let show_hidden = state.show_hidden;
            let mut state = self.as_mut().rust_mut();
            let previous = state.unconfirmed.take().map_or(shown, |list| list.previous);
            state.unconfirmed = Some(Unconfirmed {
                entries: entries.clone(),
                show_hidden,
                previous,
            });
            self.as_mut().show_folder(path, &entries);
        }
        self.set_checking(checking);
    }

    /// After a request failed or was cancelled, never leaves a list on screen that the server
    /// did not confirm. `checking` tells whether the request was for that list.
    pub(super) fn settle_unconfirmed(mut self: Pin<&mut Self>, checking: bool) {
        if self.rust().unconfirmed.is_none() {
            return;
        }
        let path = self.rust().current_path.clone();
        if !checking {
            // Another folder could not be opened from here, so the user stays.
            return self.load(path);
        }
        let mut state = self.as_mut().rust_mut();
        state.visited.forget(&path);
        let previous = state.unconfirmed.take().map(|list| list.previous);
        let previous = previous.unwrap_or(path);
        let entries = state.visited.recall(&previous).unwrap_or_default();
        self.show_folder(&previous, &entries);
    }

    pub(super) fn keep_selection(mut self: Pin<&mut Self>, ids: &QStringList) {
        let names = self.rust().entries.names(ids);
        self.as_mut().rust_mut().kept_selection = names;
    }

    pub(super) fn apply_listing(
        mut self: Pin<&mut Self>,
        listing: anyhow::Result<(RemotePath, Vec<RemoteEntry>)>,
        operation: Option<(String, bool)>,
    ) {
        let (path, entries) = match listing {
            Ok((path, entries)) => (path, Arc::new(entries)),
            Err(error) => {
                let mut reason = error_message(&error);
                if let Some((message, changed)) = operation {
                    self.as_mut().rust_mut().entries.replace(Vec::new());
                    self.as_mut().publish_rows();
                    self.as_mut().report(message);
                    reason = messages::refresh_failed(changed, &reason);
                } else {
                    reason = format!("Error · {reason}");
                }
                let checking = *self.checking();
                self.as_mut().finish_request();
                self.as_mut().report(reason);
                self.settle_unconfirmed(checking);
                return;
            }
        };
        let mut state = self.as_mut().rust_mut();
        state.visited.remember(&path, &entries);
        let unconfirmed = state.unconfirmed.take();
        let unconfirmed = unconfirmed.filter(|_| state.current_path == path);
        let unchanged = unconfirmed.as_ref().is_some_and(|shown| {
            shown.show_hidden == state.show_hidden && shown.entries == entries
        });
        if !unchanged {
            if unconfirmed.is_some() {
                self.as_mut().listing_outdated();
            }
            self.as_mut().show_folder(&path, &entries);
            let kept = std::mem::take(&mut self.as_mut().rust_mut().kept_selection);
            if !kept.is_empty() {
                let ids = self.rust().entries.ids(&kept);
                self.as_mut().selection_kept(&ids);
            }
        }
        let count = self.rust().entries.len();
        self.as_mut().finish_request();
        self.as_mut().report(
            operation.map_or_else(|| messages::listed(&path, count), |(message, _)| message),
        );
        self.remote_listed();
    }

    fn show_folder(mut self: Pin<&mut Self>, path: &RemotePath, entries: &Entries) {
        let show_hidden = self.rust().show_hidden;
        let keep_links = self.rust().keep_link_paths;
        let entries: Vec<_> = entries
            .iter()
            .filter(|entry| visible_name(&entry.name, show_hidden))
            .map(|entry| {
                let kind = if entry.kind.is_dir() {
                    EntryKind::Directory
                } else if entry.kind.is_symlink() {
                    EntryKind::Link
                } else if entry.kind.is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Other
                };
                let size = entry.size.filter(|_| kind == EntryKind::File);
                Entry {
                    name: entry.name.clone(),
                    details: entry.details.clone(),
                    kind,
                    size,
                }
            })
            .collect();
        let directories = entries
            .iter()
            // With link paths kept, links to folders too, so a folder entered through one has
            // its place in the tree.
            .filter(|entry| {
                entry.kind == EntryKind::Directory
                    || (keep_links
                        && entry.kind == EntryKind::Link
                        && entry.details.link_to_directory)
            })
            .map(|entry| path.join(&entry.name))
            .collect();
        self.as_mut()
            .rust_mut()
            .tree
            .show_directory(path, directories);
        self.as_mut().rust_mut().entries.replace(entries);
        self.as_mut().rust_mut().current_path = path.clone();
        self.as_mut()
            .set_remote_path(QString::from(path.to_string_lossy().as_ref()));
        self.as_mut().publish_rows();
        self.publish_tree();
    }

    pub(super) fn publish_rows(mut self: Pin<&mut Self>) {
        let listing = self
            .as_mut()
            .rust_mut()
            .entries
            .publish(|name| name.to_string_lossy().into_owned());
        let revision = self.rust().entries.revision();
        self.as_mut().set_revision(revision);
        self.set_listing(listing);
    }

    pub(super) fn publish_tree(mut self: Pin<&mut Self>) {
        let mut state = self.as_mut().rust_mut();
        let current = state.current_path.clone();
        let rows = state.tree.rows(&current);
        self.set_tree_rows(rows);
    }
}

pub(crate) fn visible_name(name: &RemotePath, show_hidden: bool) -> bool {
    let bytes = name.as_bytes();
    is_basename(bytes) && (show_hidden || !bytes.starts_with(b"."))
}
