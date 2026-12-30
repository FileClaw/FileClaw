//! Deleting remote entries, folders with everything in them.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Error, Result, anyhow, ensure};
use futures_util::{StreamExt, future::ready, stream};
use russh_sftp::client::{RawSftpSession, error::Error as SftpError};
use russh_sftp::protocol::StatusCode;

use super::permissions::is_refusal;
use super::{BrowserSession, RemotePath, read_folder};
use crate::deletion::{DeleteOutcome, DeleteProgress, Tally};
use crate::files::{EntryKind, is_basename, require_basename};
use crate::trace::{Level, Trace};

/// Requests waiting for the server at once within a folder.
const REQUESTS: usize = 16;
/// A folder that seems to hold more is left alone, so that a faulty server cannot fill the
/// memory with names.
const MOST_ENTRIES: usize = 1_000_000;

impl BrowserSession {
    /// Deletes `entries` of `directory`, folders with everything in them. Of a link only the
    /// link goes. An entry the server refuses to delete stays, and so do the folders it is
    /// in, but the rest still goes. Setting `stop` ends the work after the requests already
    /// sent. An error means that the connection failed.
    pub async fn delete(
        &self,
        directory: &RemotePath,
        entries: &[(RemotePath, EntryKind)],
        stop: &Arc<AtomicBool>,
        progress: &DeleteProgress,
    ) -> Result<DeleteOutcome> {
        let trace = self.trace.trace();
        trace
            .scope(Walk::new(&self.sftp, trace, stop, progress).run(directory, entries))
            .await
    }
}

/// An entry to delete that is not a folder.
struct Leaf {
    path: RemotePath,
    kind: EntryKind,
    /// Its position among the chosen entries, if it is one of them.
    chosen: Option<usize>,
}

/// A folder whose files are deleted already.
struct Folder {
    path: RemotePath,
    folders: Vec<RemotePath>,
    /// Something in it could not be deleted.
    kept: bool,
    /// Why its entries are unknown.
    unread: Option<Error>,
}

struct Walk<'a> {
    sftp: &'a Arc<RawSftpSession>,
    trace: &'a Trace,
    stop: &'a Arc<AtomicBool>,
    tally: Tally<'a>,
}

impl<'a> Walk<'a> {
    fn new(
        sftp: &'a Arc<RawSftpSession>,
        trace: &'a Trace,
        stop: &'a Arc<AtomicBool>,
        progress: &'a DeleteProgress,
    ) -> Self {
        Self {
            sftp,
            trace,
            stop,
            tally: Tally::new(stop, progress),
        }
    }

    async fn run(
        mut self,
        directory: &RemotePath,
        entries: &[(RemotePath, EntryKind)],
    ) -> Result<DeleteOutcome> {
        ensure!(!entries.is_empty(), "Select entries to delete");
        for (name, _) in entries {
            require_basename(name.as_bytes())?;
        }
        // In the order given, so the entries leave the list from the top.
        let mut leaves = Vec::new();
        for (position, (name, kind)) in entries.iter().enumerate() {
            let path = directory.join(name);
            if *kind != EntryKind::Directory {
                leaves.push(Leaf {
                    path,
                    kind: *kind,
                    chosen: Some(position),
                });
                continue;
            }
            self.leaves(std::mem::take(&mut leaves)).await?;
            let Some(gone) = self.tree(path).await? else {
                break;
            };
            self.tally.settle(position, gone);
        }
        self.leaves(leaves).await?;
        Ok(self.tally.outcome(entries.len()))
    }

    /// Deletes a chosen folder and everything below it. Returns whether it is gone, or `None`
    /// if the work was stopped first.
    async fn tree(&mut self, path: RemotePath) -> Result<Option<bool>> {
        if self.tally.stopped() {
            return Ok(None);
        }
        // The list may be old. Reading a link that took the folder's place would show, and
        // delete, what some other folder holds.
        match self.sftp.lstat(path.clone()).await {
            Ok(found) if found.attrs.file_type().is_dir() => {}
            Ok(_) => {
                let error = anyhow!("It is no longer a folder");
                self.tally.failed(EntryKind::Directory, &path, &error);
                return Ok(Some(false));
            }
            Err(error) => {
                self.refused(EntryKind::Directory, &path, error.into())?;
                return Ok(Some(false));
            }
        }
        let mut open = Vec::new();
        let mut next = Some(path);
        loop {
            if let Some(path) = next.take() {
                open.push(self.enter(path).await?);
            }
            if self.tally.stopped() {
                return Ok(None);
            }
            let Some(folder) = open.last_mut() else {
                return Ok(Some(true));
            };
            next = folder.folders.pop();
            if next.is_some() {
                continue;
            }
            let Some(folder) = open.pop() else { continue };
            if !self.leave(folder).await? {
                match open.last_mut() {
                    Some(parent) => parent.kept = true,
                    None => return Ok(Some(false)),
                }
            }
        }
    }

    /// Reads a folder and deletes everything in it but its folders.
    async fn enter(&mut self, path: RemotePath) -> Result<Folder> {
        let mut folder = Folder {
            path,
            folders: Vec::new(),
            kept: false,
            unread: None,
        };
        let stop = self.stop.clone();
        let mut left = MOST_ENTRIES;
        let held = read_folder(self.sftp, &folder.path, None, move |file| {
            ensure!(!stop.load(Ordering::Relaxed), "Stopped");
            ensure!(left > 0, "It holds more than {MOST_ENTRIES} entries");
            left -= 1;
            ensure!(
                is_basename(file.filename.as_bytes()),
                "The server lists an invalid name in it"
            );
            Ok((file.attrs.file_type(), file.filename))
        })
        .await;
        let held = match held {
            Ok(held) => held,
            Err(_) if self.tally.stopped() => return Ok(folder),
            Err(error) if is_refusal(&error) => {
                folder.unread = Some(error);
                return Ok(folder);
            }
            Err(error) => return Err(failure(EntryKind::Directory, &folder.path, error)),
        };
        let mut leaves = Vec::new();
        for (kind, name) in held {
            let path = folder.path.join(&name);
            let kind = if kind.is_dir() {
                folder.folders.push(path);
                continue;
            } else if kind.is_symlink() {
                EntryKind::Link
            } else if kind.is_file() {
                EntryKind::File
            } else {
                EntryKind::Other
            };
            leaves.push(Leaf {
                path,
                kind,
                chosen: None,
            });
        }
        folder.kept = !self.leaves(leaves).await?;
        Ok(folder)
    }

    /// Deletes a folder that should be empty now. Returns whether it is gone.
    async fn leave(&mut self, folder: Folder) -> Result<bool> {
        if folder.kept {
            self.tally.folder_kept();
            return Ok(false);
        }
        self.trace.log(Level::Info, "Command:", || {
            format!("rmdir \"{}\"", folder.path.to_string_lossy())
        });
        match self.sftp.rmdir(folder.path.clone()).await {
            Ok(_) => {
                self.tally.deleted();
                Ok(true)
            }
            Err(error) => {
                let mut error = Error::from(error);
                // That it cannot be read says more than that it is not empty.
                if is_refusal(&error) {
                    error = folder.unread.unwrap_or(error);
                }
                self.refused(EntryKind::Directory, &folder.path, error)?;
                Ok(false)
            }
        }
    }

    /// Deletes entries that are not folders, several at a time. Returns whether they are gone.
    async fn leaves(&mut self, leaves: Vec<Leaf>) -> Result<bool> {
        let (sftp, trace, stop) = (self.sftp, self.trace, self.stop);
        let mut results = stream::iter(leaves)
            .take_while(|_| ready(!stop.load(Ordering::Relaxed)))
            .map(|leaf| async move {
                trace.log(Level::Info, "Command:", || {
                    format!("rm \"{}\"", leaf.path.to_string_lossy())
                });
                let result = sftp.remove(leaf.path.clone()).await;
                (leaf, result)
            })
            .buffered(REQUESTS);
        let mut all_gone = true;
        while let Some((leaf, result)) = results.next().await {
            let gone = match result {
                Ok(_) => {
                    self.tally.deleted();
                    true
                }
                // Something else deleted it since the folder was read.
                Err(SftpError::Status(status))
                    if leaf.chosen.is_none() && status.status_code == StatusCode::NoSuchFile =>
                {
                    true
                }
                Err(error) => {
                    self.refused(leaf.kind, &leaf.path, error.into())?;
                    false
                }
            };
            all_gone &= gone;
            if let Some(position) = leaf.chosen {
                self.tally.settle(position, gone);
            }
        }
        Ok(all_gone)
    }

    /// Notes an entry the server refused to delete. Any other error, such as a lost
    /// connection, would repeat for every entry left, so it is returned to end the work.
    fn refused(&mut self, kind: EntryKind, path: &RemotePath, error: Error) -> Result<()> {
        if !is_refusal(&error) {
            return Err(failure(kind, path, error));
        }
        self.tally.failed(kind, path, &error);
        Ok(())
    }
}

fn failure(kind: EntryKind, path: &RemotePath, error: Error) -> Error {
    error.context(format!("Could not delete {} {path:?}", kind.noun()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::{Attrs, File, FileAttributes, Handle, Name, SftpHandle, Status};
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    /// Serves the local filesystem. Deleting an entry named "locked" is refused.
    #[derive(Default)]
    struct Server {
        listed: bool,
        /// Set by the first delete it makes.
        stop_after_delete: Option<Arc<AtomicBool>>,
        /// Answers no more once it made this many deletes.
        silent_after: Option<usize>,
    }

    impl Server {
        fn done(&mut self, id: u32, result: std::io::Result<()>) -> Result<Status, StatusCode> {
            result.map_err(refusal)?;
            if let Some(stop) = &self.stop_after_delete {
                stop.store(true, Ordering::Relaxed);
            }
            Ok(ok(id))
        }

        /// Refuses, or loses the connection as if it broke.
        fn check(&mut self, path: &RemotePath) -> Result<(), StatusCode> {
            if let Some(left) = &mut self.silent_after {
                if *left == 0 {
                    return Err(StatusCode::ConnectionLost);
                }
                *left -= 1;
            }
            if path.to_string().ends_with("/locked") {
                return Err(StatusCode::PermissionDenied);
            }
            Ok(())
        }
    }

    fn attributes(path: &Path) -> Result<FileAttributes, StatusCode> {
        fs::symlink_metadata(path)
            .map(|metadata| FileAttributes::from(&metadata))
            .map_err(refusal)
    }

    fn refusal(error: std::io::Error) -> StatusCode {
        match error.kind() {
            std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
            std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
            _ => StatusCode::Failure,
        }
    }

    fn ok(id: u32) -> Status {
        Status {
            id,
            status_code: StatusCode::Ok,
            error_message: String::new(),
            language_tag: String::new(),
        }
    }

    impl russh_sftp::server::Handler for Server {
        type Error = StatusCode;
        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }
        async fn lstat(&mut self, id: u32, path: RemotePath) -> Result<Attrs, StatusCode> {
            let attrs = attributes(Path::new(&path.to_string()))?;
            Ok(Attrs { id, attrs })
        }
        async fn opendir(&mut self, id: u32, path: RemotePath) -> Result<Handle, StatusCode> {
            fs::read_dir(path.to_string()).map_err(refusal)?;
            self.listed = false;
            Ok(Handle {
                id,
                handle: path.into(),
            })
        }
        async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
            if std::mem::replace(&mut self.listed, true) {
                return Err(StatusCode::Eof);
            }
            let folder = String::from_utf8_lossy(handle.as_bytes()).into_owned();
            let mut files = vec![File::dummy("."), File::dummy("..")];
            for entry in fs::read_dir(folder).map_err(refusal)? {
                let entry = entry.map_err(refusal)?;
                let mut file = File::dummy(entry.file_name().to_string_lossy().as_ref());
                file.attrs = attributes(&entry.path())?;
                files.push(file);
            }
            Ok(Name { id, files })
        }
        async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
            Ok(ok(id))
        }
        async fn remove(&mut self, id: u32, path: RemotePath) -> Result<Status, StatusCode> {
            self.check(&path)?;
            self.done(id, fs::remove_file(path.to_string()))
        }
        async fn rmdir(&mut self, id: u32, path: RemotePath) -> Result<Status, StatusCode> {
            self.check(&path)?;
            self.done(id, fs::remove_dir(path.to_string()))
        }
    }

    /// `folder/{file,.hidden,escape → ../kept,inner/deep/leaf}`, `kept/data` and `file`.
    fn tree() -> tempfile::TempDir {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::create_dir_all(root.join("folder/inner/deep")).unwrap();
        fs::create_dir(root.join("kept")).unwrap();
        for file in [
            "folder/file",
            "folder/.hidden",
            "folder/inner/deep/leaf",
            "kept/data",
            "file",
        ] {
            fs::write(root.join(file), "contents").unwrap();
        }
        symlink("../kept", root.join("folder/escape")).unwrap();
        fixture
    }

    const BOTH: [(&str, EntryKind); 2] =
        [("folder", EntryKind::Directory), ("file", EntryKind::File)];

    async fn delete(
        server: Server,
        fixture: &tempfile::TempDir,
        entries: &[(&str, EntryKind)],
    ) -> (Result<String, String>, DeleteProgress) {
        let (client, stream) = tokio::io::duplex(8192);
        let stop = server.stop_after_delete.clone().unwrap_or_default();
        tokio::spawn(russh_sftp::server::run(stream, server));
        let session = Arc::new(RawSftpSession::new(client));
        session.init().await.unwrap();
        let entries: Vec<_> = entries
            .iter()
            .map(|(name, kind)| (RemotePath::from(*name), *kind))
            .collect();
        let progress = DeleteProgress::default();
        let directory = RemotePath::from(fixture.path().to_str().unwrap());
        let message = Walk::new(&session, &Trace::default(), &stop, &progress)
            .run(&directory, &entries)
            .await
            .and_then(|outcome| outcome.message(&entries, &mut Vec::new()))
            .map_err(|error| crate::error_message(&error));
        (message, progress)
    }

    #[tokio::test]
    async fn folders_go_with_everything_in_them_but_not_what_links_point_to() {
        let fixture = tree();
        let (message, progress) = delete(Server::default(), &fixture, &BOTH).await;
        assert_eq!(message.unwrap(), "Deleted 8 entries");
        let news = progress.take();
        assert_eq!((news.deleted, news.gone), (8, vec![0, 1]));
        assert!(!fixture.path().join("folder").exists());
        assert!(!fixture.path().join("file").exists());
        assert!(fixture.path().join("kept/data").exists());
    }

    #[tokio::test]
    async fn a_link_in_place_of_a_folder_is_not_followed() {
        let fixture = tree();
        symlink("kept", fixture.path().join("swapped")).unwrap();
        let chosen = [("swapped", EntryKind::Directory)];
        let (message, progress) = delete(Server::default(), &fixture, &chosen).await;
        assert!(message.is_err());
        assert!(progress.take().failures[0].ends_with("It is no longer a folder"));
        assert!(fixture.path().join("kept/data").exists());
    }

    #[tokio::test]
    async fn a_refusal_keeps_its_folders_and_the_rest_still_goes() {
        let fixture = tree();
        fs::write(fixture.path().join("folder/inner/locked"), "").unwrap();
        let (message, progress) = delete(Server::default(), &fixture, &BOTH).await;
        assert_eq!(message.unwrap_err(), "Could not delete 3 of 9 entries");
        let news = progress.take();
        assert_eq!((news.deleted, news.gone), (6, vec![1]));
        assert_eq!(news.failures.len(), 1);
        assert!(
            news.failures[0].starts_with("Could not delete file \"/")
                && news.failures[0].ends_with("/folder/inner/locked\": Permission denied"),
            "{:?}",
            news.failures
        );
        assert!(!fixture.path().join("folder/inner/deep").exists());
    }

    #[tokio::test]
    async fn stopping_leaves_the_rest() {
        let fixture = tree();
        let server = Server {
            stop_after_delete: Some(Arc::default()),
            ..Server::default()
        };
        let (message, progress) = delete(server, &fixture, &BOTH).await;
        let message = message.unwrap();
        assert!(message.starts_with("Stopped · Deleted "), "{message}");
        assert!(progress.take().gone.is_empty());
        assert!(fixture.path().join("folder/inner/deep/leaf").exists());
        assert!(fixture.path().join("file").exists());
    }

    #[tokio::test]
    async fn a_lost_connection_ends_the_work() {
        let fixture = tree();
        let server = Server {
            silent_after: Some(4),
            ..Server::default()
        };
        let (message, _) = delete(server, &fixture, &BOTH).await;
        assert!(
            message.unwrap_err().starts_with("Could not delete folder"),
            "the folder it was at is named"
        );
        assert!(fixture.path().join("file").exists());
    }
}
