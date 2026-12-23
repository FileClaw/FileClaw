//! Remote navigation, listing publication and file operations.
use super::*;
use fileclaw_sftp::{browser::folder_warning, error_message};

impl ffi::ConnectionBrowser {
    pub(super) fn navigate(self: Pin<&mut Self>, path: &QString) {
        let path = path.to_string();
        let current = &self.rust().current_path;
        let target = if path == current.to_string_lossy() {
            current.clone()
        } else if path.starts_with('/') {
            RemotePath::from(path)
        } else {
            current.join(path)
        };
        self.load(target);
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

    pub(super) fn delete_entries(self: Pin<&mut Self>, entry_ids: &QStringList) {
        let change = self.rust().entries.delete(entry_ids);
        self.change(change);
    }

    pub(super) fn change(mut self: Pin<&mut Self>, change: anyhow::Result<FileChange<RemotePath>>) {
        if *self.busy() {
            return;
        }
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        let Ok(runtime) = runtime() else { return };
        let change = match change {
            Ok(change) => change,
            Err(error) => {
                self.report(format!("Error · {}", error_message(&error)));
                return;
            }
        };
        let path = self.rust().current_path.clone();
        let keep_links = self.rust().keep_link_paths;
        let qt_thread = self.qt_thread();
        self.as_mut().rust_mut().listing_requested = std::time::Instant::now();
        self.as_mut().set_mutating(true);
        self.as_mut().set_busy(true);
        self.as_mut()
            .set_status(QString::from("Updating remote directory…"));
        let task = runtime.spawn(async move {
            let result = session.change(&path, &change).await;
            let listing = session.directory(path, keep_links).await;
            let message = match &result {
                Ok(()) => change.success_message(),
                Err(error) => format!("Error · {}", error_message(error)),
            };
            let warning = match (&result, &listing) {
                (Ok(()), Ok((directory, entries))) => folder_warning(&change, directory, entries),
                _ => None,
            };
            let _ = qt_thread.queue(move |mut object| {
                object.as_mut().set_mutating(false);
                let changed = result.is_ok() && listing.is_ok();
                object
                    .as_mut()
                    .apply_listing(listing, Some((message, result.is_ok())));
                if let Some(warning) = warning {
                    object.as_mut().report(format!("Warning · {warning}"));
                }
                if changed && let Some(id) = object.rust().entries.changed_id(&change) {
                    object.connection_entry_changed(&id);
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
        self.as_mut().abort_request();
        self.as_mut().set_busy(true);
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

    pub(super) fn apply_listing(
        mut self: Pin<&mut Self>,
        listing: anyhow::Result<(RemotePath, Vec<RemoteEntry>)>,
        operation: Option<(String, bool)>,
    ) {
        let (path, entries) = match listing {
            Ok(listing) => listing,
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
                self.as_mut().finish_request();
                self.report(reason);
                return;
            }
        };
        let show_hidden = self.rust().show_hidden;
        let keep_links = self.rust().keep_link_paths;
        let entries: Vec<_> = entries
            .into_iter()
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
                    name: entry.name,
                    details: entry.details,
                    kind,
                    size,
                }
            })
            .collect();
        let count = entries.len();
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
            .show_directory(&path, directories);
        self.as_mut().rust_mut().entries.replace(entries);
        self.as_mut().rust_mut().current_path = path.clone();
        self.as_mut()
            .set_remote_path(QString::from(path.to_string_lossy().as_ref()));
        self.as_mut().publish_rows();
        self.as_mut().publish_tree();
        self.as_mut().finish_request();
        self.as_mut().report(
            operation.map_or_else(|| messages::listed(&path, count), |(message, _)| message),
        );
        self.remote_listed();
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
