//! Finding remote entries by name, in a folder and everything below it.
//!
//! SFTP has no request for this. Where the server also runs commands, its own `find` does the
//! work; everywhere else this reads the folders, many at once. Both find the same entries.
//! Links are found by their own name and never followed, since they can lead in circles.
mod find;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use futures_util::stream::{FuturesUnordered, StreamExt};
use russh_sftp::client::{RawSftpSession, error::Error as SftpError};
use russh_sftp::protocol::{File, FileAttributes, StatusCode};
use tokio::sync::watch;

use super::permissions::is_refusal;
use super::{BrowserSession, ListingBudget, RemotePath, logical_path};
use crate::files::{EntryKind, is_basename};
use crate::open_raw_session;
use crate::trace::Level;

/// Matches after which a search ends. A list this long is no help in finding anything.
pub const MAX_FOUND: usize = 10_000;
/// Folders read at the same time over a channel of the search's own.
const FOLDERS: usize = 64;
/// Folders read at the same time over the channel that browsing needs too.
const FOLDERS_SHARED: usize = 8;
/// Folders waiting to be read. Only a tree without end gets this far.
const MAX_WAITING: usize = 1_000_000;
/// The kernel's own folders. They hold no files of anyone's and can take very long to read.
const SYSTEM: [&[u8]; 3] = [b"proc", b"sys", b"dev"];

pub struct SearchRequest {
    /// An absolute path. A link to a folder stands for the folder.
    pub folder: RemotePath,
    /// Whether an entry with this name is wanted.
    pub wanted: Box<dyn Fn(&str) -> bool + Send + Sync>,
    /// A pattern for `find -iname` that lets through at least every name `wanted` does.
    pub pattern: String,
    /// Find entries that are not folders, folders, or both.
    pub files: bool,
    pub folders: bool,
    /// Also find hidden entries, and look inside hidden folders.
    pub hidden: bool,
    /// Let the server's `find` do the work where it can.
    pub use_find: bool,
}

pub struct Found {
    pub path: RemotePath,
    pub kind: EntryKind,
    /// Only for files.
    pub size: Option<u64>,
    pub modified: Option<i64>,
}

pub enum SearchEvent {
    /// The command the server runs for this search. Every match comes from it then.
    Command(String),
    /// The search reads each folder over SFTP instead.
    OverSftp,
    Found(Found),
    /// How many folders have been read so far. A server's `find` does not say.
    Folders(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchEnd {
    Complete,
    Stopped,
    /// There are more than [`MAX_FOUND`] matches.
    Limit,
    /// The server ended its `find` early.
    Interrupted,
}

#[derive(Debug)]
pub struct SearchOutcome {
    pub end: SearchEnd,
    /// Folders the server would not list. They may hold more matches.
    pub unreadable: usize,
    /// `/proc`, `/sys` and `/dev` were left out.
    pub skipped_system: bool,
}

type Report<'a> = &'a (dyn Fn(SearchEvent) + Send + Sync);
/// Becomes true, or loses its sender, when the search is to stop.
type Stop = watch::Receiver<bool>;

async fn stopped(stop: &mut Stop) {
    let _ = stop.wait_for(|stop| *stop).await;
}

fn is_stopped(stop: &Stop) -> bool {
    *stop.borrow() || stop.has_changed().is_err()
}

impl SearchRequest {
    /// Whether the entry is one to report. `name` is the last part of its path.
    fn wants(&self, name: &[u8], folder: bool) -> bool {
        (if folder { self.folders } else { self.files })
            && (self.hidden || !name.starts_with(b"."))
            && (self.wanted)(&String::from_utf8_lossy(name))
    }
}

impl Found {
    fn new(path: RemotePath, attrs: &FileAttributes) -> Self {
        let kind = attrs.file_type();
        let kind = if kind.is_dir() {
            EntryKind::Directory
        } else if kind.is_symlink() {
            EntryKind::Link
        } else if kind.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        Self {
            path,
            kind,
            size: attrs.size.filter(|_| kind == EntryKind::File),
            modified: attrs.mtime.map(i64::from),
        }
    }
}

impl BrowserSession {
    /// Looks for entries and gives each to `report` as it is found. Ends early once `stop`
    /// turns true.
    pub async fn search(
        &self,
        request: &SearchRequest,
        mut stop: Stop,
        report: Report<'_>,
    ) -> Result<SearchOutcome> {
        let trace = self.trace.trace();
        trace
            .scope(async {
                let started = std::time::Instant::now();
                trace.log(Level::Info, "Command:", || {
                    format!("search \"{}\"", request.folder.to_string_lossy())
                });
                let outcome = self.run_search(request, &mut stop, report).await;
                match &outcome {
                    Ok(_) => trace.log(Level::Info, "Response:", || {
                        format!("Search ended after {} ms", started.elapsed().as_millis())
                    }),
                    Err(error) => trace.log(Level::Warning, "Warning:", || {
                        format!("Search failed · {}", crate::error_message(error))
                    }),
                }
                outcome
            })
            .await
    }

    async fn run_search(
        &self,
        request: &SearchRequest,
        stop: &mut Stop,
        report: Report<'_>,
    ) -> Result<SearchOutcome> {
        let trace = self.trace.trace();
        let folder = logical_path(&request.folder).context("Enter an absolute remote path")?;
        let first = tokio::select! {
            first = read_ahead(self.sftp.clone(), folder.clone(), stop.clone()) => first,
            () = stopped(stop) => return Ok(SearchOutcome::stopped()),
        }
        .with_context(|| format!("Could not read remote folder {folder:?}"))?;
        let skip_system = folder.as_bytes() == b"/"
            && SYSTEM.iter().all(|name| {
                first.iter().any(|entry| {
                    entry.filename.as_bytes() == *name && entry.attrs.file_type().is_dir()
                })
            });

        if request.use_find && !self.no_shell.load(Ordering::Relaxed) {
            let search = find::Search {
                ssh: &self.ssh,
                sftp: &self.sftp,
                request,
                folder: &folder,
                skip_system,
                report,
            };
            let reason = match search.run(&first, stop).await {
                Ok(find::Attempt::Done(outcome)) => return Ok(outcome),
                Ok(find::Attempt::NoShell) => {
                    self.no_shell.store(true, Ordering::Relaxed);
                    "The server does not run commands".to_owned()
                }
                Ok(find::Attempt::Unusable) => "The server's find cannot search here".to_owned(),
                Err(error) => crate::error_message(&error),
            };
            if is_stopped(stop) {
                return Ok(SearchOutcome::stopped());
            }
            trace.log(Level::Verbose, "Trace:", || {
                format!("{reason}; reading each folder instead")
            });
        }

        report(SearchEvent::OverSftp);
        // A channel of its own keeps browsing quick while many folders are on their way.
        let own = tokio::time::timeout(Duration::from_secs(15), open_raw_session(&self.ssh)).await;
        let (sftp, at_once) = match own {
            Ok(Ok(sftp)) => (Arc::new(sftp), FOLDERS),
            _ => (self.sftp.clone(), FOLDERS_SHARED),
        };
        let own = !Arc::ptr_eq(&sftp, &self.sftp);
        if own {
            // The last of many requests waits for all those before it.
            sftp.set_timeout(60);
        }
        let mut walk = Walk {
            sftp: sftp.clone(),
            at_once,
            request,
            report,
            skip_system,
            waiting: Vec::new(),
            reading: FuturesUnordered::new(),
            read: 0,
            found: 0,
            unreadable: 0,
        };
        let end = walk.run(folder, first, stop).await;
        // Reads still on their way end by closing their folders, which nobody has to wait for.
        let mut reading = walk.reading;
        let (unreadable, skipped_system) = (walk.unreadable, walk.skip_system);
        tokio::spawn(async move {
            while reading.next().await.is_some() {}
            if own {
                let _ = sftp.close_session();
            }
        });
        Ok(SearchOutcome {
            end: end?,
            unreadable,
            skipped_system,
        })
    }
}

impl SearchOutcome {
    fn stopped() -> Self {
        Self {
            end: SearchEnd::Stopped,
            unreadable: 0,
            skipped_system: false,
        }
    }
}

type Read = std::pin::Pin<Box<dyn Future<Output = (RemotePath, Result<Vec<File>>)> + Send>>;

/// Reads a tree over SFTP, folder by folder.
struct Walk<'a> {
    sftp: Arc<RawSftpSession>,
    at_once: usize,
    request: &'a SearchRequest,
    report: Report<'a>,
    skip_system: bool,
    waiting: Vec<RemotePath>,
    reading: FuturesUnordered<Read>,
    read: usize,
    found: usize,
    unreadable: usize,
}

impl Walk<'_> {
    async fn run(
        &mut self,
        folder: RemotePath,
        first: Vec<File>,
        stop: &mut Stop,
    ) -> Result<SearchEnd> {
        let mut next = Some((folder, Ok(first)));
        while let Some((folder, entries)) = next {
            match entries {
                Ok(entries) => {
                    if !self.take(&folder, entries) {
                        return Ok(SearchEnd::Limit);
                    }
                }
                Err(error) if is_refusal(&error) => self.unreadable += 1,
                Err(error) => {
                    return Err(error.context(format!("Could not read remote folder {folder:?}")));
                }
            }
            self.read += 1;
            (self.report)(SearchEvent::Folders(self.read));
            ensure!(
                self.waiting.len() <= MAX_WAITING,
                "There are too many folders to search. Search a smaller folder."
            );
            if is_stopped(stop) {
                return Ok(SearchEnd::Stopped);
            }
            // The newest first: that finishes one branch before the next, so few wait.
            while self.reading.len() < self.at_once
                && let Some(path) = self.waiting.pop()
            {
                let (sftp, stop) = (self.sftp.clone(), stop.clone());
                self.reading.push(Box::pin(async move {
                    let entries = read_ahead(sftp, path.clone(), stop).await;
                    (path, entries)
                }));
            }
            next = tokio::select! {
                next = self.reading.next() => next,
                () = stopped(stop) => return Ok(SearchEnd::Stopped),
            };
        }
        Ok(SearchEnd::Complete)
    }

    /// Reports the matches in one folder. False once there are too many.
    fn take(&mut self, folder: &RemotePath, entries: Vec<File>) -> bool {
        // Only the folder the search began in can be the root.
        let skip_system = self.skip_system && folder.as_bytes() == b"/";
        for entry in entries {
            let name = entry.filename.as_bytes();
            let is_folder = entry.attrs.file_type().is_dir();
            if !is_basename(name)
                || (!self.request.hidden && name.starts_with(b"."))
                || (skip_system && SYSTEM.contains(&name))
            {
                continue;
            }
            let path = folder.join(name);
            if self.request.wants(name, is_folder) {
                if self.found == MAX_FOUND {
                    return false;
                }
                self.found += 1;
                (self.report)(SearchEvent::Found(Found::new(path.clone(), &entry.attrs)));
            }
            if is_folder {
                self.waiting.push(path);
            }
        }
        true
    }
}

/// The entries of a folder in as few round trips as SFTP allows: most fit in one reply, so the
/// request that learns there are no more goes out with the first, and nothing waits for the
/// folder to close. Ends with what it has once `stop` turns true.
async fn read_ahead(sftp: Arc<RawSftpSession>, path: RemotePath, stop: Stop) -> Result<Vec<File>> {
    let handle = sftp.opendir(path).await?.handle;
    let entries = async {
        let mut budget = ListingBudget::new();
        let mut entries = Vec::new();
        loop {
            let (first, second) =
                tokio::join!(sftp.readdir(handle.clone()), sftp.readdir(handle.clone()));
            let mut ended = false;
            for page in [first, second] {
                match page {
                    Ok(page) => {
                        for file in page.files {
                            if !matches!(file.filename.as_bytes(), b"." | b"..") {
                                entries.push(budget.retain(file)?);
                            }
                        }
                    }
                    Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => {
                        ended = true;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            if ended || is_stopped(&stop) {
                return Ok(entries);
            }
        }
    }
    .await;
    tokio::spawn(async move {
        let _ = sftp.close(handle).await;
    });
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::{Handle, Name, SftpHandle, Status};
    use std::collections::HashMap;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    /// Serves the local filesystem in pages of two entries. Folders named "locked" are refused.
    #[derive(Default)]
    struct Server {
        pages: HashMap<Vec<u8>, Vec<Vec<File>>>,
        opened: usize,
        still_open: Arc<AtomicUsize>,
        most_open: Arc<AtomicUsize>,
    }

    impl russh_sftp::server::Handler for Server {
        type Error = StatusCode;
        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }
        async fn opendir(&mut self, id: u32, path: RemotePath) -> Result<Handle, StatusCode> {
            let path = path.to_string();
            if path.ends_with("/locked") {
                return Err(StatusCode::PermissionDenied);
            }
            let mut files: Vec<_> = fs::read_dir(path)
                .map_err(|_| StatusCode::NoSuchFile)?
                .map(|entry| {
                    let entry = entry.unwrap();
                    let metadata = entry.metadata().unwrap();
                    let mut file = File::dummy(entry.file_name().to_string_lossy().as_ref());
                    file.attrs.permissions = Some(metadata.permissions().mode());
                    file.attrs.size = Some(metadata.len());
                    file
                })
                .collect();
            files.push(File::dummy("."));
            files.push(File::dummy(".."));
            self.opened += 1;
            let handle = format!("folder {}", self.opened).into_bytes();
            let pages = files.chunks(2).map(<[File]>::to_vec).rev().collect();
            self.pages.insert(handle.clone(), pages);
            let open = self.still_open.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_open.fetch_max(open, Ordering::SeqCst);
            Ok(Handle {
                id,
                handle: handle.into(),
            })
        }
        async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
            let pages = self
                .pages
                .get_mut(handle.as_bytes())
                .ok_or(StatusCode::Failure)?;
            let files = pages.pop().ok_or(StatusCode::Eof)?;
            Ok(Name { id, files })
        }
        async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
            self.pages
                .remove(handle.as_bytes())
                .ok_or(StatusCode::Failure)?;
            self.still_open.fetch_sub(1, Ordering::SeqCst);
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: String::new(),
                language_tag: String::new(),
            })
        }
    }

    fn request(root: &tempfile::TempDir, wanted: &'static str) -> SearchRequest {
        SearchRequest {
            folder: RemotePath::from(root.path().to_str().unwrap()),
            wanted: Box::new(move |name| name.contains(wanted)),
            pattern: String::new(),
            files: true,
            folders: true,
            hidden: false,
            use_find: false,
        }
    }

    struct Done {
        end: Result<SearchEnd>,
        found: Vec<String>,
        unreadable: usize,
        read: usize,
        most_open: usize,
    }

    /// Walks the folder. `stop_after` matches, the search is told to stop.
    async fn walk(request: &SearchRequest, at_once: usize, stop_after: usize) -> Done {
        let server = Server::default();
        let (still_open, most_open) = (server.still_open.clone(), server.most_open.clone());
        let (client, stream) = tokio::io::duplex(8192);
        tokio::spawn(russh_sftp::server::run(stream, server));
        let sftp = Arc::new(RawSftpSession::new(client));
        sftp.init().await.unwrap();

        let (stopper, mut stop) = watch::channel(false);
        let found = Mutex::new(Vec::new());
        let prefix = format!("{}/", request.folder.to_string_lossy());
        let report = |event| {
            if let SearchEvent::Found(entry) = event {
                let mut found = found.lock().unwrap();
                let path = entry.path.to_string();
                found.push(path.strip_prefix(&prefix).unwrap().to_owned());
                if found.len() == stop_after {
                    stopper.send_replace(true);
                }
            }
        };
        let first = read_ahead(sftp.clone(), request.folder.clone(), stop.clone()).await;
        let mut walk = Walk {
            sftp,
            at_once,
            request,
            report: &report,
            skip_system: false,
            waiting: Vec::new(),
            reading: FuturesUnordered::new(),
            read: 0,
            found: 0,
            unreadable: 0,
        };
        let end = walk
            .run(request.folder.clone(), first.unwrap(), &mut stop)
            .await;
        while walk.reading.next().await.is_some() {}
        let (read, unreadable) = (walk.read, walk.unreadable);
        // Every folder is closed again, however the search ended.
        for _ in 0..200 {
            if still_open.load(Ordering::SeqCst) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(still_open.load(Ordering::SeqCst), 0);
        let mut found = found.into_inner().unwrap();
        found.sort();
        Done {
            end,
            found,
            unreadable,
            read,
            most_open: most_open.load(Ordering::SeqCst),
        }
    }

    fn tree() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name);
        for folder in ["a/b/c", "a/locked", ".git", "note folder"] {
            fs::create_dir_all(at(folder)).unwrap();
        }
        for file in ["note 1", "a/b/c/note 2", "a/other", ".note", ".git/note 3"] {
            fs::write(at(file), "1234").unwrap();
        }
        symlink(".", at("a/note link")).unwrap();
        root
    }

    #[tokio::test]
    async fn finds_names_at_every_depth_without_following_links() {
        let root = tree();
        let mut request = request(&root, "note");
        let done = walk(&request, FOLDERS, usize::MAX).await;
        assert_eq!(done.end.unwrap(), SearchEnd::Complete);
        assert_eq!(
            done.found,
            ["a/b/c/note 2", "a/note link", "note 1", "note folder"]
        );
        assert_eq!((done.unreadable, done.read), (1, 6));

        request.folders = false;
        assert_eq!(walk(&request, 1, usize::MAX).await.found.len(), 3);
        (request.files, request.folders) = (false, true);
        assert_eq!(walk(&request, 1, usize::MAX).await.found, ["note folder"]);
        (request.files, request.hidden) = (true, true);
        let done = walk(&request, FOLDERS, usize::MAX).await;
        assert_eq!(done.found.len(), 6);
        assert_eq!(done.found[..2], [".git/note 3", ".note"]);
    }

    #[tokio::test]
    async fn reads_many_folders_at_once_but_no_more_than_asked() {
        let root = tempfile::tempdir().unwrap();
        for folder in 0..100 {
            let folder = root.path().join(folder.to_string());
            fs::create_dir(&folder).unwrap();
            for file in 0..5 {
                fs::write(folder.join(format!("note {file}")), "").unwrap();
            }
        }
        for at_once in [1, 8] {
            let done = walk(&request(&root, "note"), at_once, usize::MAX).await;
            assert_eq!((done.found.len(), done.read), (500, 101));
            // A folder closes while the next one opens.
            assert!(done.most_open <= 2 * at_once, "{}", done.most_open);
        }
        let done = walk(&request(&root, "note"), 8, 3).await;
        assert_eq!(done.end.unwrap(), SearchEnd::Stopped);
        assert!(done.found.len() < 100, "{}", done.found.len());
    }

    #[tokio::test]
    async fn ends_at_the_limit() {
        let root = tempfile::tempdir().unwrap();
        for file in 0..=MAX_FOUND {
            fs::write(root.path().join(format!("note {file}")), "").unwrap();
        }
        let done = walk(&request(&root, "note"), 1, usize::MAX).await;
        assert_eq!(done.end.unwrap(), SearchEnd::Limit);
        assert_eq!(done.found.len(), MAX_FOUND);
        fs::remove_file(root.path().join("note 0")).unwrap();
        let done = walk(&request(&root, "note"), 1, usize::MAX).await;
        assert_eq!(done.end.unwrap(), SearchEnd::Complete);
    }
}
