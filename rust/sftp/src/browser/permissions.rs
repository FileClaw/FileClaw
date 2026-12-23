//! Changing the permissions of remote entries and, on request, of what folders hold.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, ensure};
use futures_util::{StreamExt, future::ready, stream};
use russh_sftp::client::{RawSftpSession, error::Error as SftpError};
use russh_sftp::protocol::{FileAttributes, StatusCode};

use super::{BrowserSession, ListingBudget, RemotePath};
use crate::files::require_basename;
use crate::permissions::ModeChange;
use crate::trace::{Level, Trace};

/// Owner permissions needed to list a folder and reach its entries.
const REACHABLE: u32 = 0o500;
/// Requests waiting for the server at once within a folder.
const REQUESTS: usize = 16;

pub struct PermissionChange {
    pub directory: RemotePath,
    /// Names in `directory`. A link stands for what it points to.
    pub names: Vec<RemotePath>,
    pub mode: ModeChange,
    /// Also change what the named folders hold. Links in there are left out, since they can
    /// lead anywhere.
    pub recurse: bool,
    /// With `recurse`, which kinds of entry change.
    pub files: bool,
    pub folders: bool,
}

impl BrowserSession {
    /// Makes `change` and returns a message saying what was done. An entry the server refuses
    /// does not keep the others from changing; the error then counts the refusals and gives
    /// the first. Setting `stop` ends the work after the requests already sent.
    pub async fn change_permissions(
        &self,
        change: &PermissionChange,
        stop: &AtomicBool,
    ) -> Result<String> {
        let trace = self.trace.trace();
        trace
            .scope(Walk::new(&self.sftp, trace, change, stop).run())
            .await
    }
}

enum Step {
    Enter { path: RemotePath, mode: u32 },
    Change { path: RemotePath, mode: u32 },
}

struct Walk<'a> {
    sftp: &'a Arc<RawSftpSession>,
    trace: &'a Trace,
    request: &'a PermissionChange,
    stop: &'a AtomicBool,
    changed: usize,
    /// The permissions the last changed entry got.
    last_mode: u32,
    failed: usize,
    skipped_links: usize,
    first_failure: Option<(RemotePath, anyhow::Error)>,
}

impl<'a> Walk<'a> {
    fn new(
        sftp: &'a Arc<RawSftpSession>,
        trace: &'a Trace,
        request: &'a PermissionChange,
        stop: &'a AtomicBool,
    ) -> Self {
        Self {
            sftp,
            trace,
            request,
            stop,
            changed: 0,
            last_mode: 0,
            failed: 0,
            skipped_links: 0,
            first_failure: None,
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    async fn run(mut self) -> Result<String> {
        ensure!(!self.request.names.is_empty(), "Select entries to change");
        for name in &self.request.names {
            require_basename(name.as_bytes())?;
        }
        let names = self.request.names.iter();
        let paths: Vec<_> = names
            .map(|name| self.request.directory.join(name))
            .collect();
        let sftp = self.sftp;
        // Follows links, and has the permissions as they are now rather than as listed.
        let found: Vec<_> = stream::iter(paths)
            .map(|path| async move {
                let found = sftp.stat(path.clone()).await;
                (path, found)
            })
            .buffered(REQUESTS)
            .collect()
            .await;
        let (mut entries, mut trees) = (Vec::new(), Vec::new());
        for (path, found) in found {
            let attrs = match found {
                Ok(found) => found.attrs,
                Err(error) => {
                    self.refused(path, error)?;
                    continue;
                }
            };
            let folder = attrs.file_type().is_dir();
            match attrs.permissions {
                None => self.fail(path, unknown_permissions()),
                Some(mode) if folder && self.request.recurse => trees.push((path, mode)),
                Some(mode) if !self.request.recurse || self.request.files => {
                    entries.push((path, mode));
                }
                Some(_) => {}
            }
        }
        self.change(entries).await?;
        for (path, mode) in trees {
            self.tree(path, mode).await?;
        }
        self.outcome()
    }

    /// Changes a folder and everything below it.
    async fn tree(&mut self, path: RemotePath, mode: u32) -> Result<()> {
        let mut steps = vec![Step::Enter { path, mode }];
        while let Some(step) = steps.pop() {
            let (path, mode) = match step {
                Step::Enter { path, mode } => (path, mode),
                Step::Change { path, mode } => {
                    self.change(vec![(path, mode)]).await?;
                    continue;
                }
            };
            if self.request.folders {
                // A folder that is about to become unreadable changes after what it holds.
                if self.request.mode.apply(mode) & REACHABLE == REACHABLE {
                    self.change(vec![(path.clone(), mode)]).await?;
                } else {
                    let path = path.clone();
                    steps.push(Step::Change { path, mode });
                }
            }
            if self.stopped() {
                break;
            }
            let held = match ListingBudget::new().read(self.sftp, &path).await {
                Ok(held) => held,
                Err(error) => {
                    let error = error.context("Could not read the folder");
                    if !is_refusal(&error) {
                        return Err(error);
                    }
                    self.fail(path, error);
                    continue;
                }
            };
            let mut files = Vec::new();
            for entry in held {
                let kind = entry.attrs.file_type();
                let path = path.join(&entry.filename);
                if let Err(error) = require_basename(entry.filename.as_bytes()) {
                    self.fail(path, error);
                    continue;
                }
                match entry.attrs.permissions {
                    _ if kind.is_symlink() => self.skipped_links += 1,
                    None => self.fail(path, unknown_permissions()),
                    Some(mode) if kind.is_dir() => steps.push(Step::Enter { path, mode }),
                    Some(mode) if self.request.files => files.push((path, mode)),
                    Some(_) => {}
                }
            }
            self.change(files).await?;
        }
        Ok(())
    }

    /// Changes entries from the permissions given with them, several at a time.
    async fn change(&mut self, entries: Vec<(RemotePath, u32)>) -> Result<()> {
        let (sftp, trace, change, stop) = (self.sftp, self.trace, self.request.mode, self.stop);
        let mut results = stream::iter(entries)
            .take_while(|_| ready(!stop.load(Ordering::Relaxed)))
            .map(|(path, old)| async move {
                let mode = change.apply(old);
                trace.log(Level::Info, "Command:", || {
                    let bits = mode & 0o7777;
                    format!("chmod {bits:04o} \"{}\"", path.to_string_lossy())
                });
                let attrs = FileAttributes {
                    permissions: Some(mode),
                    ..FileAttributes::empty()
                };
                let result = sftp.setstat(path.clone(), attrs).await;
                (path, result.map(|_| mode))
            })
            .buffered(REQUESTS);
        while let Some((path, result)) = results.next().await {
            match result {
                Ok(mode) => {
                    self.changed += 1;
                    self.last_mode = mode & 0o7777;
                }
                Err(error) => self.refused(path, error)?,
            }
        }
        Ok(())
    }

    /// Notes an entry the server refused. Any other error, such as a lost connection, would
    /// repeat for every entry left, so it is returned to end the work.
    fn refused(&mut self, path: RemotePath, error: SftpError) -> Result<()> {
        let error = anyhow::Error::from(error);
        if !is_refusal(&error) {
            return Err(error.context(format!("Could not change permissions of {path:?}")));
        }
        self.fail(path, error);
        Ok(())
    }

    fn fail(&mut self, path: RemotePath, error: anyhow::Error) {
        self.trace.log(Level::Warning, "Warning:", || {
            format!(
                "Permissions of \"{}\" not changed · {}",
                path.to_string_lossy(),
                crate::error_message(&error)
            )
        });
        self.failed += 1;
        self.first_failure.get_or_insert((path, error));
    }

    fn outcome(self) -> Result<String> {
        let total = self.changed + self.failed;
        if let Some((path, error)) = self.first_failure {
            return Err(if total == 1 {
                error.context(format!("Could not change permissions of {path:?}"))
            } else {
                error.context(format!("{path:?}")).context(format!(
                    "Could not change permissions of {} of {total} entries",
                    self.failed
                ))
            });
        }
        let mut message = match (self.request.names.as_slice(), self.changed) {
            ([name], 1) if !self.request.recurse => {
                format!("Changed permissions of {name:?} to {:04o}", self.last_mode)
            }
            (_, 1) => "Changed permissions of 1 entry".to_owned(),
            (_, count) => format!("Changed permissions of {count} entries"),
        };
        if self.stopped() {
            message.insert_str(0, "Stopped · ");
        }
        match self.skipped_links {
            0 => {}
            1 => message.push_str(" · Skipped 1 symbolic link"),
            count => message.push_str(&format!(" · Skipped {count} symbolic links")),
        }
        Ok(message)
    }
}

fn unknown_permissions() -> anyhow::Error {
    anyhow::anyhow!("The server did not say what the current permissions are")
}

/// Whether the server answered with an error for this one request.
pub(super) fn is_refusal(error: &anyhow::Error) -> bool {
    match error.downcast_ref::<SftpError>() {
        Some(SftpError::Status(status)) => !matches!(
            status.status_code,
            StatusCode::NoConnection | StatusCode::ConnectionLost
        ),
        Some(_) => false,
        // Not from the connection, such as a folder over the listing limit.
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::{Attrs, File, Handle, Name, SftpHandle, Status};
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;

    /// Serves the local filesystem. Changing an entry named "locked" is refused.
    #[derive(Default)]
    struct Server {
        listed: bool,
        /// Set by the first change it makes.
        stop_after_change: Option<Arc<AtomicBool>>,
    }

    fn attributes(metadata: &fs::Metadata) -> FileAttributes {
        FileAttributes {
            permissions: Some(metadata.permissions().mode()),
            ..FileAttributes::empty()
        }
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
        async fn stat(&mut self, id: u32, path: RemotePath) -> Result<Attrs, StatusCode> {
            let metadata = fs::metadata(path.to_string()).map_err(refusal)?;
            let attrs = attributes(&metadata);
            Ok(Attrs { id, attrs })
        }
        async fn setstat(
            &mut self,
            id: u32,
            path: RemotePath,
            attrs: FileAttributes,
        ) -> Result<Status, StatusCode> {
            let path = path.to_string();
            if path.ends_with("/locked") {
                return Err(StatusCode::PermissionDenied);
            }
            let mode = attrs.permissions.ok_or(StatusCode::BadMessage)? & 0o7777;
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(refusal)?;
            if let Some(stop) = &self.stop_after_change {
                stop.store(true, Ordering::Relaxed);
            }
            Ok(ok(id))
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
            let mut files = Vec::new();
            for entry in fs::read_dir(folder).map_err(refusal)? {
                let entry = entry.map_err(refusal)?;
                let mut file = File::dummy(entry.file_name().to_string_lossy().as_ref());
                file.attrs = attributes(&entry.metadata().map_err(refusal)?);
                files.push(file);
            }
            Ok(Name { id, files })
        }
        async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
            Ok(ok(id))
        }
    }

    struct Tree(tempfile::TempDir);

    impl Tree {
        /// `folder/{file,locked?,inner/{deep}}`, `outside`, and links to them.
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let at = |name: &str| root.path().join(name);
            fs::create_dir_all(at("folder/inner")).unwrap();
            for file in ["folder/file", "folder/inner/deep", "outside"] {
                fs::write(at(file), "").unwrap();
                fs::set_permissions(at(file), fs::Permissions::from_mode(0o644)).unwrap();
            }
            for folder in ["folder", "folder/inner"] {
                fs::set_permissions(at(folder), fs::Permissions::from_mode(0o755)).unwrap();
            }
            symlink("../outside", at("folder/escape")).unwrap();
            symlink("outside", at("link")).unwrap();
            symlink("folder", at("folder-link")).unwrap();
            symlink("missing", at("broken")).unwrap();
            Self(root)
        }

        fn mode(&self, name: &str) -> u32 {
            let path = self.0.path().join(name);
            fs::metadata(path).unwrap().permissions().mode() & 0o7777
        }

        fn request(&self, names: &[&str], mode: &str) -> PermissionChange {
            PermissionChange {
                directory: directory(self.0.path()),
                names: names.iter().map(|name| RemotePath::from(*name)).collect(),
                mode: ModeChange::parse(mode).unwrap(),
                recurse: false,
                files: true,
                folders: true,
            }
        }
    }

    fn directory(path: &Path) -> RemotePath {
        RemotePath::from(path.to_str().unwrap())
    }

    async fn run_on(
        server: Server,
        request: &PermissionChange,
        stop: &AtomicBool,
    ) -> Result<String, String> {
        let (client, stream) = tokio::io::duplex(8192);
        tokio::spawn(russh_sftp::server::run(stream, server));
        let session = Arc::new(RawSftpSession::new(client));
        session.init().await.unwrap();
        Walk::new(&session, &Trace::default(), request, stop)
            .run()
            .await
            .map_err(|error| crate::error_message(&error))
    }

    async fn run(request: &PermissionChange) -> Result<String, String> {
        run_on(Server::default(), request, &AtomicBool::new(false)).await
    }

    #[tokio::test]
    async fn changes_the_named_entries_and_what_links_point_to() {
        let tree = Tree::new();
        let message = run(&tree.request(&["outside"], "u+x")).await.unwrap();
        assert_eq!(message, r#"Changed permissions of "outside" to 0744"#);
        run(&tree.request(&["link"], "600")).await.unwrap();
        assert_eq!(tree.mode("outside"), 0o600);
        let message = run(&tree.request(&["folder", "outside"], "go-r")).await;
        assert_eq!(message.unwrap(), "Changed permissions of 2 entries");
        assert_eq!(tree.mode("folder"), 0o711);
        assert_eq!(tree.mode("folder/file"), 0o644);
    }

    #[tokio::test]
    async fn recursion_covers_the_chosen_kinds_and_leaves_links_alone() {
        for (files, folders, count) in [(true, true, 4), (true, false, 2), (false, true, 2)] {
            let tree = Tree::new();
            let mut request = tree.request(&["folder"], "g+w");
            request.recurse = true;
            (request.files, request.folders) = (files, folders);
            assert_eq!(
                run(&request).await.unwrap(),
                format!("Changed permissions of {count} entries · Skipped 1 symbolic link")
            );
            let (file, folder) = (
                if files { 0o664 } else { 0o644 },
                if folders { 0o775 } else { 0o755 },
            );
            assert_eq!(tree.mode("folder"), folder);
            assert_eq!(tree.mode("folder/inner"), folder);
            assert_eq!(tree.mode("folder/file"), file);
            assert_eq!(tree.mode("folder/inner/deep"), file);
            assert_eq!(tree.mode("outside"), 0o644);
        }
    }

    #[tokio::test]
    async fn a_selected_link_to_a_folder_covers_the_folder() {
        let tree = Tree::new();
        let mut request = tree.request(&["folder-link"], "g+w");
        request.recurse = true;
        run(&request).await.unwrap();
        assert_eq!(tree.mode("folder/inner/deep"), 0o664);
    }

    #[tokio::test]
    async fn folders_that_become_unreadable_change_last_and_readable_ones_first() {
        let tree = Tree::new();
        let mut request = tree.request(&["folder"], "00600");
        request.recurse = true;
        assert!(run(&request).await.is_ok());
        assert_eq!(tree.mode("folder"), 0o600);
        // Only readable again with the folders changed before what they hold.
        request.mode = ModeChange::parse("u+rwx").unwrap();
        assert!(run(&request).await.is_ok());
        assert_eq!(tree.mode("folder/inner"), 0o700);
        assert_eq!(tree.mode("folder/inner/deep"), 0o700);
    }

    #[tokio::test]
    async fn refusals_are_counted_and_do_not_stop_the_rest() {
        let tree = Tree::new();
        fs::write(tree.0.path().join("folder/locked"), "").unwrap();
        let mut request = tree.request(&["folder"], "g+w");
        request.recurse = true;
        let error = run(&request).await.unwrap_err();
        assert!(
            error.starts_with("Could not change permissions of 1 of 5 entries: \"/")
                && error.ends_with("/folder/locked\": Permission denied"),
            "{error}"
        );
        assert_eq!(tree.mode("folder/inner/deep"), 0o664);

        let error = run(&tree.request(&["broken"], "644")).await.unwrap_err();
        assert!(
            error.starts_with("Could not change permissions of \"/")
                && error.ends_with("/broken\": No such file"),
            "{error}"
        );
        assert!(run(&tree.request(&["../outside"], "600")).await.is_err());
        assert_eq!(tree.mode("outside"), 0o644);
    }

    #[tokio::test]
    async fn stopping_ends_the_work_early() {
        let tree = Tree::new();
        let mut request = tree.request(&["folder"], "g+w");
        request.recurse = true;
        let stop = Arc::new(AtomicBool::new(false));
        let server = Server {
            stop_after_change: Some(stop.clone()),
            ..Server::default()
        };
        let message = run_on(server, &request, &stop).await.unwrap();
        assert_eq!(message, "Stopped · Changed permissions of 1 entry");
        assert_eq!(tree.mode("folder"), 0o775);
        assert_eq!(tree.mode("folder/inner/deep"), 0o644);
    }
}
