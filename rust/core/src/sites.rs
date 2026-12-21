pub mod import;
use anyhow::{Context, Result, ensure};
use fileclaw_sftp::browser::{Authentication, Endpoint, RemotePath};
use rustix::fs::{FlockOperation, Mode, OFlags};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, ErrorKind};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct SiteParallel {
    pub disabled: bool,
    pub automatic_upload: bool,
    pub threshold_mib: i32,
}
impl Default for SiteParallel {
    fn default() -> Self {
        Self {
            disabled: false,
            automatic_upload: false,
            threshold_mib: 256,
        }
    }
}
#[derive(Clone)]
pub struct ConnectionOptions {
    pub endpoint: Endpoint,
    pub authentication: Authentication,
    pub trust_directory: PathBuf,
    pub remote_start: RemotePath,
    pub local_start: String,
    pub site_limit: Option<i32>,
    pub upload_workers: i32,
    pub parallel: SiteParallel,
    pub remember_recent: bool,
    pub profile_id: Option<uuid::Uuid>,
    pub wallet_id: Option<uuid::Uuid>,
}

const VERSION: u32 = 1;
const RECENT_LIMIT: usize = 20;

#[derive(Clone, Deserialize, Serialize)]
pub struct Connection {
    pub endpoint: Endpoint,
    pub key: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallet: Option<Uuid>,
    #[serde(default)]
    pub local: String,
    #[serde(default)]
    pub remote: String,
    #[serde(default)]
    pub limit: i32,
    #[serde(default = "one_writer")]
    pub upload_workers: i32,
    #[serde(default)]
    pub parallel: SiteParallel,
}

fn one_writer() -> i32 {
    1
}

impl Connection {
    pub fn label(&self) -> String {
        format!("{}@{}", self.endpoint.user(), self.endpoint.address())
    }

    pub fn from_options(options: &ConnectionOptions) -> Self {
        Self {
            endpoint: options.endpoint.clone(),
            key: match &options.authentication {
                Authentication::KeyFile(path) => Some(path.clone()),
                Authentication::Password => None,
            },
            wallet: None,
            local: options.local_start.clone(),
            remote: options.remote_start.to_string_lossy().into_owned(),
            limit: options.site_limit.unwrap_or_default(),
            upload_workers: options.upload_workers,
            parallel: options.parallel,
        }
    }

    pub fn options(self, trust_directory: PathBuf) -> Result<ConnectionOptions> {
        ensure!(
            trust_directory.is_absolute(),
            "The host-key configuration directory is unavailable"
        );
        self.validate()?;
        Ok(ConnectionOptions {
            endpoint: self.endpoint,
            authentication: self
                .key
                .map_or(Authentication::Password, Authentication::KeyFile),
            trust_directory,
            remote_start: if self.remote.is_empty() {
                RemotePath::from(".")
            } else {
                RemotePath::from(self.remote)
            },
            local_start: self.local,
            site_limit: (self.limit > 0).then_some(self.limit),
            upload_workers: self.upload_workers,
            parallel: self.parallel,
            remember_recent: false,
            profile_id: None,
            wallet_id: self.wallet,
        })
    }

    pub fn validate(&self) -> Result<()> {
        Endpoint::parse(
            self.endpoint.host(),
            self.endpoint.user(),
            &self.endpoint.port().to_string(),
        )?;
        ensure!(
            self.key.as_ref().is_none_or(|path| path.is_absolute()),
            "Choose an absolute private-key path"
        );
        ensure!(
            self.local.is_empty() || Path::new(&self.local).is_absolute(),
            "The default local folder must be an absolute path"
        );
        ensure!(
            !self.local.contains('\0') && !self.remote.contains('\0'),
            "Folder paths cannot contain NUL bytes"
        );
        ensure!(
            (8..=65536).contains(&self.parallel.threshold_mib),
            "Set the upload threshold to 8–65536 MiB"
        );
        ensure!(
            (1..=6).contains(&self.upload_workers),
            "Set upload connections to 1–6"
        );
        ensure!(
            (0..=crate::store::Limits::MAX).contains(&self.limit),
            "Set the site limit to 0–10"
        );
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Entry {
    pub id: Uuid,
    pub parent: Option<Uuid>,
    pub name: String,
    // Notes belong to the saved entry, never to a connection or recent history.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comments: String,
    pub connection: Option<Connection>,
}

#[derive(Deserialize, Serialize)]
pub struct Bookmark {
    pub id: Uuid,
    pub site: Option<Uuid>,
    pub name: String,
    pub local: String,
    pub remote: String,
}

#[derive(Deserialize, Serialize)]
pub struct Book {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bookmarks: Vec<Bookmark>,
    version: u32,
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub recent: Vec<Connection>,
    #[serde(default)]
    pub recent_generation: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wallet_cleanup: Vec<Uuid>,
    // Set once the user arranges entries by hand: each folder then lists its entries in
    // the order they appear in `entries`. Older files sort folders first, then by name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    ordered: bool,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            bookmarks: Vec::new(),
            version: VERSION,
            entries: Vec::new(),
            recent: Vec::new(),
            recent_generation: 0,
            wallet_cleanup: Vec::new(),
            ordered: false,
        }
    }
}

fn alphabetical(entry: &Entry) -> (bool, String) {
    (entry.connection.is_some(), entry.name.to_lowercase())
}

impl Book {
    pub fn remember(&mut self, options: &ConnectionOptions) {
        let mut connection = Connection::from_options(options);
        connection.remote.clear();
        self.recent
            .retain(|old| old.endpoint != connection.endpoint);
        self.recent.insert(0, connection);
        self.recent.truncate(RECENT_LIMIT);
    }

    pub fn wallet_reference_active(&self, reference: Uuid) -> bool {
        self.entries.iter().any(|entry| {
            entry.connection.as_ref().is_some_and(|connection| {
                connection.key.is_none() && connection.wallet == Some(reference)
            })
        })
    }

    pub fn delete_bookmark(&mut self, id: Uuid) -> Result<Uuid> {
        let index = self
            .bookmarks
            .iter()
            .position(|b| b.id == id)
            .context("The bookmark no longer exists")?;
        self.bookmarks.remove(index);
        Ok(id)
    }

    /// Retain the password reference only when editing the same endpoint.
    pub fn save_profile(
        &mut self,
        id: Option<Uuid>,
        parent: Option<Uuid>,
        name: &str,
        comments: String,
        mut connection: Connection,
        use_wallet: bool,
    ) -> Result<Uuid> {
        connection.validate()?;
        let previous = id.map(|id| self.entry(id)).transpose()?;
        connection.wallet = use_wallet.then(|| {
            previous
                .and_then(|entry| entry.connection.as_ref())
                .filter(|old| old.endpoint == connection.endpoint)
                .and_then(|old| old.wallet)
                .unwrap_or_else(Uuid::new_v4)
        });
        self.save(Entry {
            comments,
            id: id.unwrap_or_else(Uuid::new_v4),
            parent,
            name: name.trim().into(),
            connection: Some(connection),
        })
    }

    pub fn read(path: &Path) -> Result<Self> {
        let book: Self = match File::open(path) {
            Ok(file) => {
                serde_json::from_reader(BufReader::new(file)).context("Reading Site Manager")?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error).context("Opening Site Manager"),
        };
        ensure!(
            book.version == VERSION,
            "Unsupported Site Manager version {}",
            book.version
        );
        let entries = book
            .entries
            .iter()
            .map(|entry| (entry.id, entry))
            .collect::<HashMap<_, _>>();
        ensure!(
            entries.len() == book.entries.len(),
            "Duplicate Site Manager IDs"
        );
        for entry in &book.entries {
            let mut seen = HashSet::from([entry.id]);
            let mut parent = entry.parent;
            while let Some(id) = parent {
                ensure!(seen.insert(id), "Site Manager contains a folder cycle");
                let folder = entries
                    .get(&id)
                    .context("A Site Manager folder is missing")?;
                ensure!(
                    folder.connection.is_none(),
                    "A site cannot contain other entries"
                );
                parent = folder.parent;
            }
        }
        Ok(book)
    }

    pub fn save_bookmark(
        &mut self,
        id: Option<Uuid>,
        site: Option<Uuid>,
        name: &str,
        local: String,
        remote: String,
    ) -> Result<Uuid> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && !name.chars().any(char::is_control),
            "Enter a bookmark name"
        );
        ensure!(
            !local.is_empty() || !remote.is_empty(),
            "Choose a local or remote folder"
        );
        for path in [&local, &remote] {
            ensure!(
                path.is_empty() || (path.starts_with('/') && !path.contains('\0')),
                "Folder paths must be absolute"
            );
        }
        if let Some(site) = site {
            ensure!(
                self.entry(site)?.connection.is_some(),
                "Choose a saved site"
            );
        }
        ensure!(
            !self.bookmarks.iter().any(|b| Some(b.id) != id
                && b.site == site
                && b.name.to_lowercase() == name.to_lowercase()),
            "A bookmark with this name already exists in this group"
        );
        let bookmark = Bookmark {
            id: id.unwrap_or_else(Uuid::new_v4),
            site,
            name: name.into(),
            local,
            remote,
        };
        let saved_id = bookmark.id;
        if let Some(id) = id {
            *self
                .bookmarks
                .iter_mut()
                .find(|b| b.id == id)
                .context("The bookmark no longer exists")? = bookmark;
        } else {
            self.bookmarks.push(bookmark);
        }
        self.bookmarks.sort_by_key(|b| b.name.to_lowercase());
        Ok(saved_id)
    }

    /// Checks that `id` may live in `parent`: an existing folder that is neither the entry
    /// itself nor one of its subfolders, holding no other entry of the same name.
    fn check_placement(&self, id: Uuid, parent: Option<Uuid>, name: &str) -> Result<()> {
        let mut folder = parent;
        while let Some(current) = folder {
            ensure!(
                current != id,
                "A folder cannot be moved into itself or one of its subfolders"
            );
            let entry = self.entry(current)?;
            ensure!(entry.connection.is_none(), "Choose an existing folder");
            folder = entry.parent;
        }
        ensure!(
            !self
                .entries
                .iter()
                .any(|old| old.id != id && old.parent == parent && old.name == name),
            "An entry with this name already exists in the folder"
        );
        Ok(())
    }

    /// The entries directly inside `parent`, in the order the Site Manager shows them.
    pub fn children(&self, parent: Option<Uuid>) -> Vec<&Entry> {
        let mut children = self
            .entries
            .iter()
            .filter(|entry| entry.parent == parent)
            .collect::<Vec<_>>();
        if !self.ordered {
            children.sort_by_cached_key(|entry| alphabetical(entry));
        }
        children
    }

    /// Fixes the shown order in `entries`, so that later moves keep it.
    fn keep_order(&mut self) {
        if !self.ordered {
            self.entries.sort_by_cached_key(alphabetical);
            self.ordered = true;
        }
    }

    /// Moves an entry into `parent` at `index` among that folder's other entries, or to
    /// the end when `index` is past them.
    pub fn move_entry(&mut self, id: Uuid, parent: Option<Uuid>, index: usize) -> Result<()> {
        let name = self.entry(id)?.name.clone();
        self.check_placement(id, parent, &name)?;
        self.keep_order();
        let from = self
            .entries
            .iter()
            .position(|entry| entry.id == id)
            .context("The saved entry no longer exists")?;
        let mut entry = self.entries.remove(from);
        entry.parent = parent;
        let siblings = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, other)| other.parent == parent)
            .map(|(position, _)| position)
            .collect::<Vec<_>>();
        let to = match siblings.get(index) {
            Some(position) => *position,
            None => siblings.last().map_or(self.entries.len(), |last| last + 1),
        };
        self.entries.insert(to, entry);
        Ok(())
    }

    /// Sorts the entries directly inside `parent`: folders first, then by name.
    pub fn sort_folder(&mut self, parent: Option<Uuid>) -> Result<()> {
        if let Some(folder) = parent {
            ensure!(
                self.entry(folder)?.connection.is_none(),
                "Choose an existing folder"
            );
        }
        self.keep_order();
        let positions = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.parent == parent)
            .map(|(position, _)| position)
            .collect::<Vec<_>>();
        let mut sorted = positions
            .iter()
            .map(|position| self.entries[*position].clone())
            .collect::<Vec<_>>();
        sorted.sort_by_cached_key(alphabetical);
        for (position, entry) in positions.into_iter().zip(sorted) {
            self.entries[position] = entry;
        }
        Ok(())
    }

    pub fn save(&mut self, entry: Entry) -> Result<Uuid> {
        ensure!(
            !entry.name.is_empty() && !entry.name.chars().any(char::is_control),
            "Enter a site or folder name"
        );
        self.check_placement(entry.id, entry.parent, &entry.name)?;
        let id = entry.id;
        let ordered = self.ordered;
        if let Some(position) = self.entries.iter().position(|old| old.id == id) {
            let old = &mut self.entries[position];
            ensure!(
                old.connection.is_some() == entry.connection.is_some(),
                "The entry type changed"
            );
            let previous = old.connection.as_ref().and_then(|site| site.wallet);
            let current = entry.connection.as_ref().and_then(|site| site.wallet);
            let moved = old.parent != entry.parent;
            if let Some(previous) = previous.filter(|id| Some(*id) != current) {
                self.wallet_cleanup.push(previous);
            }
            if ordered && moved {
                // Another folder chosen in the form: the entry goes to the end of it.
                self.entries.remove(position);
                self.entries.push(entry);
            } else {
                *old = entry;
            }
        } else {
            self.entries.push(entry);
        }
        Ok(id)
    }

    pub fn entry(&self, id: Uuid) -> Result<&Entry> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .context("The saved entry no longer exists")
    }

    pub fn descendants(&self, id: Uuid) -> Vec<&Entry> {
        let mut children = HashMap::<Uuid, Vec<&Entry>>::new();
        for entry in &self.entries {
            if let Some(parent) = entry.parent {
                children.entry(parent).or_default().push(entry);
            }
        }
        let mut result = Vec::new();
        let mut pending = children.remove(&id).unwrap_or_default();
        while let Some(entry) = pending.pop() {
            result.push(entry);
            pending.extend(children.remove(&entry.id).unwrap_or_default());
        }
        result
    }

    pub fn duplicate(&mut self, id: Uuid) -> Result<Uuid> {
        let mut copy = self.entry(id)?.clone();
        copy.id = Uuid::new_v4();
        if let Some(connection) = &mut copy.connection {
            connection.wallet = None;
        }
        let name = copy.name.clone();
        let mut number = 1;
        loop {
            copy.name = format!("{name} ({number})");
            if !self
                .entries
                .iter()
                .any(|entry| entry.parent == copy.parent && entry.name == copy.name)
            {
                break;
            }
            number += 1;
        }

        let mut remapped = HashMap::from([(id, copy.id)]);
        let mut copies = Vec::new();
        for child in self.descendants(id) {
            let parent = child
                .parent
                .and_then(|parent| remapped.get(&parent).copied())
                .context("The copied folder has a missing parent")?;
            let mut item = child.clone();
            item.id = Uuid::new_v4();
            if let Some(connection) = &mut item.connection {
                connection.wallet = None;
            }
            item.parent = Some(parent);
            remapped.insert(child.id, item.id);
            copies.push((child.id, item));
        }
        // Copies keep the arranged order of the originals.
        let positions = self
            .entries
            .iter()
            .enumerate()
            .map(|(position, entry)| (entry.id, position))
            .collect::<HashMap<_, _>>();
        copies.sort_by_key(|(original, _)| positions.get(original).copied());
        let copies = copies.into_iter().map(|(_, item)| item).collect::<Vec<_>>();
        let parent = copy.parent;
        let copied_id = self.save(copy)?;
        self.entries.extend(copies);
        if self.ordered {
            // The copy follows its original.
            let index = self
                .children(parent)
                .iter()
                .position(|entry| entry.id == id)
                .map_or(usize::MAX, |index| index + 1);
            self.move_entry(copied_id, parent, index)?;
        }
        Ok(copied_id)
    }

    /// Removes every site, folder and bookmark, queueing saved passwords for removal.
    pub fn clear(&mut self) -> usize {
        let count = self
            .entries
            .iter()
            .filter(|entry| entry.connection.is_some())
            .count();
        for entry in self.entries.drain(..) {
            if let Some(wallet) = entry.connection.and_then(|site| site.wallet) {
                self.wallet_cleanup.push(wallet);
            }
        }
        self.bookmarks.clear();
        self.ordered = false;
        count
    }

    /// Switches every saved-password site to asking for the password, and queues the
    /// stored passwords for removal from the desktop's password storage.
    pub fn forget_passwords(&mut self) -> usize {
        let mut forgotten = 0;
        for entry in &mut self.entries {
            if let Some(wallet) = entry
                .connection
                .as_mut()
                .and_then(|site| site.wallet.take())
            {
                self.wallet_cleanup.push(wallet);
                forgotten += 1;
            }
        }
        forgotten
    }

    pub fn remove(&mut self, id: Uuid) -> Result<()> {
        self.entry(id)?;
        let removed = std::iter::once(id)
            .chain(self.descendants(id).into_iter().map(|entry| entry.id))
            .collect::<HashSet<_>>();
        self.bookmarks
            .retain(|b| b.site.is_none_or(|site| !removed.contains(&site)));
        self.entries.retain(|entry| {
            if !removed.contains(&entry.id) {
                return true;
            }
            if let Some(wallet) = entry.connection.as_ref().and_then(|site| site.wallet) {
                self.wallet_cleanup.push(wallet);
            }
            false
        });
        Ok(())
    }
}
pub fn update<T>(path: &Path, change: impl FnOnce(&mut Book) -> Result<T>) -> Result<(Book, T)> {
    let directory = path
        .parent()
        .context("Site Manager directory is unavailable")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let lock = rustix::fs::open(
        path.with_extension("lock"),
        OFlags::CREATE | OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::RUSR | Mode::WUSR,
    )?;
    rustix::fs::flock(&lock, FlockOperation::NonBlockingLockExclusive)
        .context("Site Manager is being saved by another instance")?;
    let mut book = Book::read(path)?;
    let result = change(&mut book)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut file, &book)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    File::open(directory)?.sync_all()?;
    Ok((book, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_profiles_require_explicit_parallel_upload_opt_in() -> Result<()> {
        let mut connection: Connection = serde_json::from_value(serde_json::json!({
            "endpoint":{"host":"example.test","port":22,"user":"fixture"},
            "key":null,
            "limit":4
        }))?;
        connection.validate()?;
        assert_eq!(connection.upload_workers, 1);
        assert!(!connection.parallel.automatic_upload);
        assert!(!connection.parallel.disabled);
        assert_eq!(connection.parallel.threshold_mib, 256);
        connection.upload_workers = 4;
        connection.parallel.automatic_upload = true;
        connection.parallel.disabled = true;
        connection.parallel.threshold_mib = 512;
        let saved: Connection = serde_json::from_slice(&serde_json::to_vec(&connection)?)?;
        saved.validate()?;
        assert!(saved.parallel.automatic_upload && saved.parallel.disabled);
        assert_eq!(saved.parallel.threshold_mib, 512);
        assert_eq!(saved.upload_workers, 4);
        for invalid in [0, 7] {
            connection.upload_workers = invalid;
            assert!(connection.validate().is_err());
        }
        Ok(())
    }

    #[test]
    fn bookmarks_persist_by_site_id_and_validate_within_each_scope() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sites.json");
        std::fs::write(&path, r#"{"version":1,"entries":[]}"#)?;
        let folder = Uuid::new_v4();
        let site = Uuid::new_v4();
        let (_, (global, scoped, second)) = update(&path, |book| {
            book.save(Entry {
                id: folder,
                name: "Group".into(),
                comments: String::new(),
                parent: None,
                connection: None,
            })?;
            book.save(Entry {
                id: site,
                parent: Some(folder),
                name: "Original".into(),
                comments: String::new(),
                connection: Some(Connection {
                    endpoint: Endpoint::parse("test.invalid", "user", "")?,
                    key: None,
                    wallet: None,
                    local: String::new(),
                    remote: String::new(),
                    limit: 0,
                    upload_workers: 1,
                    parallel: Default::default(),
                }),
            })?;
            let other = book.duplicate(site)?;
            let global = book.save_bookmark(None, None, "Work", "/work".into(), "".into())?;
            let scoped =
                book.save_bookmark(None, Some(site), "Work", "/work".into(), "/srv".into())?;
            let second =
                book.save_bookmark(None, Some(other), "Work", "".into(), "/test".into())?;
            assert!(
                book.save_bookmark(None, Some(site), " work ", "/".into(), "".into())
                    .is_err()
            );
            assert!(
                book.save_bookmark(None, Some(folder), "Bad", "/".into(), "".into())
                    .is_err()
            );
            assert!(
                book.save_bookmark(None, None, "Empty", "".into(), "".into())
                    .is_err()
            );
            assert!(
                book.save_bookmark(None, None, "Relative", "".into(), "tmp".into())
                    .is_err()
            );
            Ok((global, scoped, second))
        })?;
        update(&path, |book| {
            let mut entry = book.entry(site)?.clone();
            entry.name = "Renamed".into();
            entry.parent = None;
            book.save(entry)?;
            book.save_bookmark(
                Some(scoped),
                Some(site),
                "Updated",
                "".into(),
                "/new".into(),
            )?;
            book.remove(folder)
        })?;
        let saved = Book::read(&path)?;
        assert_eq!(saved.bookmarks.len(), 2);
        let edited = saved.bookmarks.iter().find(|b| b.id == scoped).unwrap();
        assert_eq!(edited.site, Some(site));
        assert_eq!(edited.remote, "/new");
        assert!(!saved.bookmarks.iter().any(|b| b.id == second));
        update(&path, |book| book.remove(site))?;
        let saved = Book::read(&path)?;
        assert_eq!(saved.bookmarks.len(), 1);
        assert_eq!(saved.bookmarks[0].id, global);
        Ok(())
    }

    #[test]
    fn copied_sites_drop_wallet_references_and_removal_persists_cleanup() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sites.json");
        let folder = Uuid::new_v4();
        let profile = Uuid::new_v4();
        let reference = Uuid::new_v4();
        update(&path, |book| {
            book.save(Entry {
                comments: String::new(),
                id: folder,
                parent: None,
                name: "Folder".into(),
                connection: None,
            })?;
            book.save(Entry {
                comments: String::new(),
                id: profile,
                parent: Some(folder),
                name: "Password site".into(),
                connection: Some(Connection {
                    endpoint: Endpoint::parse("test.invalid", "user", "")?,
                    key: None,
                    wallet: Some(reference),
                    local: String::new(),
                    remote: String::new(),
                    limit: 0,
                    upload_workers: 1,
                    parallel: Default::default(),
                }),
            })?;
            let copy = book.duplicate(folder)?;
            let child = book.descendants(copy)[0];
            assert_eq!(child.connection.as_ref().unwrap().wallet, None);
            book.remove(copy)?;
            assert!(book.wallet_cleanup.is_empty());
            book.remove(folder)?;
            Ok(())
        })?;
        let saved = Book::read(&path)?;
        assert!(saved.entries.is_empty());
        assert_eq!(saved.wallet_cleanup, [reference]);
        Ok(())
    }

    #[test]
    fn forgetting_passwords_switches_sites_to_ask_and_queues_cleanup() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sites.json");
        let site = |name: &str, key: Option<PathBuf>, wallet: Option<Uuid>| -> Result<Entry> {
            Ok(Entry {
                comments: String::new(),
                id: Uuid::new_v4(),
                parent: None,
                name: name.into(),
                connection: Some(Connection {
                    endpoint: Endpoint::parse("test.invalid", "user", "")?,
                    key,
                    wallet,
                    local: String::new(),
                    remote: String::new(),
                    limit: 0,
                    upload_workers: 1,
                    parallel: Default::default(),
                }),
            })
        };
        let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
        let (_, forgotten) = update(&path, |book| {
            book.save(site("Saved one", None, Some(first))?)?;
            book.save(site("Saved two", None, Some(second))?)?;
            book.save(site("Asks", None, None)?)?;
            book.save(site("Key", Some(PathBuf::from("/keys/id")), None)?)?;
            Ok(book.forget_passwords())
        })?;
        assert_eq!(forgotten, 2);
        let saved = Book::read(&path)?;
        assert!(
            saved
                .entries
                .iter()
                .all(|entry| entry.connection.as_ref().unwrap().wallet.is_none())
        );
        let key = saved
            .entries
            .iter()
            .find(|entry| entry.name == "Key")
            .unwrap();
        assert_eq!(
            key.connection.as_ref().unwrap().key.as_deref(),
            Some(Path::new("/keys/id"))
        );
        assert_eq!(saved.wallet_cleanup, [first, second]);
        Ok(())
    }

    #[test]
    fn clearing_removes_sites_folders_bookmarks_and_queues_passwords() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sites.json");
        let (folder, site, wallet) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let (_, removed) = update(&path, |book| {
            book.save(Entry {
                comments: String::new(),
                id: folder,
                parent: None,
                name: "Folder".into(),
                connection: None,
            })?;
            book.save(Entry {
                comments: String::new(),
                id: site,
                parent: Some(folder),
                name: "Site".into(),
                connection: Some(Connection {
                    endpoint: Endpoint::parse("test.invalid", "user", "")?,
                    key: None,
                    wallet: Some(wallet),
                    local: String::new(),
                    remote: String::new(),
                    limit: 0,
                    upload_workers: 1,
                    parallel: Default::default(),
                }),
            })?;
            book.bookmarks.push(Bookmark {
                id: Uuid::new_v4(),
                site: None,
                name: "Global".into(),
                local: "/".into(),
                remote: "/".into(),
            });
            book.bookmarks.push(Bookmark {
                id: Uuid::new_v4(),
                site: Some(site),
                name: "Site".into(),
                local: "/".into(),
                remote: "/".into(),
            });
            book.recent.push(Connection {
                endpoint: Endpoint::parse("recent.invalid", "user", "")?,
                key: None,
                wallet: None,
                local: String::new(),
                remote: String::new(),
                limit: 0,
                upload_workers: 1,
                parallel: Default::default(),
            });
            Ok(book.clear())
        })?;
        assert_eq!(removed, 1);
        let saved = Book::read(&path)?;
        assert!(saved.entries.is_empty() && saved.bookmarks.is_empty());
        assert_eq!(saved.wallet_cleanup, [wallet]);
        // Quickconnect history is a separate category.
        assert_eq!(saved.recent.len(), 1);
        Ok(())
    }

    fn folder(name: &str, parent: Option<Uuid>) -> Entry {
        Entry {
            id: Uuid::new_v4(),
            parent,
            name: name.into(),
            comments: String::new(),
            connection: None,
        }
    }

    fn site(name: &str, parent: Option<Uuid>) -> Entry {
        Entry {
            connection: Some(Connection {
                endpoint: Endpoint::parse("test.invalid", "user", "").unwrap(),
                key: None,
                wallet: None,
                local: String::new(),
                remote: String::new(),
                limit: 0,
                upload_workers: 1,
                parallel: Default::default(),
            }),
            ..folder(name, parent)
        }
    }

    fn names(book: &Book, parent: Option<Uuid>) -> Vec<String> {
        book.children(parent)
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    #[test]
    fn older_files_sort_folders_first_until_arranged() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sites.json");
        let (work, zed) = (Uuid::new_v4(), Uuid::new_v4());
        // A file written before manual order: no "ordered" field, entries in creation order.
        std::fs::write(
            &path,
            serde_json::json!({"version": 1, "entries": [
                {"id": zed, "parent": null, "name": "zed", "connection": site("x", None).connection},
                {"id": Uuid::new_v4(), "parent": null, "name": "Alpha", "connection": site("x", None).connection},
                {"id": work, "parent": null, "name": "Work", "connection": null},
                {"id": Uuid::new_v4(), "parent": work, "name": "Inner", "connection": site("x", None).connection},
            ]})
            .to_string(),
        )?;
        let book = Book::read(&path)?;
        assert_eq!(names(&book, None), ["Work", "Alpha", "zed"]);
        // Unrelated edits keep the file in the old format.
        update(&path, |book| book.save(site("Beta", None)))?;
        assert!(!std::fs::read_to_string(&path)?.contains("ordered"));
        assert_eq!(
            names(&Book::read(&path)?, None),
            ["Work", "Alpha", "Beta", "zed"]
        );
        // The first move keeps what was shown and changes only the moved entry.
        update(&path, |book| book.move_entry(zed, None, 0))?;
        let book = Book::read(&path)?;
        assert_eq!(names(&book, None), ["zed", "Work", "Alpha", "Beta"]);
        assert_eq!(names(&book, Some(work)), ["Inner"]);
        Ok(())
    }

    #[test]
    fn moves_reorder_and_nest_entries_and_persist() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sites.json");
        let (_, (a, b, c, top, middle, bottom)) = update(&path, |book| {
            let a = book.save(site("A", None))?;
            let b = book.save(site("B", None))?;
            let c = book.save(site("C", None))?;
            let top = book.save(folder("Top", None))?;
            let middle = book.save(folder("Middle", Some(top)))?;
            let bottom = book.save(folder("Bottom", Some(middle)))?;
            Ok((a, b, c, top, middle, bottom))
        })?;
        update(&path, |book| {
            // Down by one: past the next entry.
            book.move_entry(a, None, 2)?;
            assert_eq!(names(book, None), ["Top", "B", "A", "C"]);
            // Past the end means last.
            book.move_entry(top, None, usize::MAX)?;
            assert_eq!(names(book, None), ["B", "A", "C", "Top"]);
            // Into a folder three levels deep, then before the folder there.
            book.move_entry(c, Some(bottom), 5)?;
            book.move_entry(b, Some(middle), 0)?;
            assert_eq!(names(book, Some(middle)), ["B", "Bottom"]);
            assert_eq!(book.entry(c)?.parent, Some(bottom));
            // Never into itself, a subfolder or a site.
            assert!(book.move_entry(top, Some(top), 0).is_err());
            assert!(book.move_entry(top, Some(bottom), 0).is_err());
            assert!(book.move_entry(middle, Some(bottom), 0).is_err());
            assert!(book.move_entry(c, Some(a), 0).is_err());
            assert!(book.move_entry(c, Some(Uuid::new_v4()), 0).is_err());
            // A name taken in the target folder changes nothing.
            book.save(site("C", None))?;
            let before = book
                .entries
                .iter()
                .map(|e| (e.id, e.parent))
                .collect::<Vec<_>>();
            assert!(book.move_entry(c, None, 0).is_err());
            assert_eq!(
                book.entries
                    .iter()
                    .map(|e| (e.id, e.parent))
                    .collect::<Vec<_>>(),
                before
            );
            // A folder carries its contents.
            book.move_entry(middle, None, 0)?;
            assert_eq!(book.entry(bottom)?.parent, Some(middle));
            assert_eq!(book.entry(c)?.parent, Some(bottom));
            Ok(())
        })?;
        let saved = Book::read(&path)?;
        assert_eq!(names(&saved, None), ["Middle", "A", "Top", "C"]);
        assert_eq!(names(&saved, Some(middle)), ["B", "Bottom"]);
        assert!(saved.children(Some(top)).is_empty());
        Ok(())
    }

    #[test]
    fn arranged_order_survives_edits_copies_and_sorting() -> Result<()> {
        let mut book = Book::default();
        let box_ = book.save(folder("Box", None))?;
        let (x, y) = (
            book.save(site("x", Some(box_)))?,
            book.save(site("y", Some(box_)))?,
        );
        let z = book.save(site("z", None))?;
        book.move_entry(y, Some(box_), 0)?;
        assert_eq!(names(&book, Some(box_)), ["y", "x"]);
        // New entries go last; renaming keeps the place.
        book.save(site("a", Some(box_)))?;
        let mut renamed = book.entry(y)?.clone();
        renamed.name = "renamed".into();
        book.save(renamed)?;
        assert_eq!(names(&book, Some(box_)), ["renamed", "x", "a"]);
        // Another folder chosen in the form: last there.
        let mut entry = book.entry(z)?.clone();
        entry.parent = Some(box_);
        book.save(entry)?;
        assert_eq!(names(&book, Some(box_)), ["renamed", "x", "a", "z"]);
        // A copy follows its original; a copied folder keeps its order.
        book.duplicate(x)?;
        assert_eq!(
            names(&book, Some(box_)),
            ["renamed", "x", "x (1)", "a", "z"]
        );
        let copy = book.duplicate(box_)?;
        assert_eq!(names(&book, None), ["Box", "Box (1)"]);
        assert_eq!(names(&book, Some(copy)), names(&book, Some(box_)));
        book.sort_folder(Some(box_))?;
        assert_eq!(
            names(&book, Some(box_)),
            ["a", "renamed", "x", "x (1)", "z"]
        );
        assert!(book.sort_folder(Some(x)).is_err());
        // Clearing everything starts over with alphabetical order.
        book.clear();
        assert!(!book.ordered);
        Ok(())
    }

    #[test]
    fn site_identity_and_key_path_survive_folder_edits_and_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sites.json");
        let folder = Uuid::new_v4();
        let id = Uuid::new_v4();
        let (_, duplicate) = update(&path, |book| {
            book.save(Entry {
                comments: String::new(),
                id: folder,
                parent: None,
                name: "Folder".into(),
                connection: None,
            })?;
            book.save(Entry {
                comments: "Nightly backup".into(),
                id,
                parent: Some(folder),
                name: "Example".into(),
                connection: Some(Connection {
                    endpoint: Endpoint::parse("[::1]:40222", "user", "")?,
                    key: Some(PathBuf::from("/keys/fixture")),
                    wallet: None,
                    local: "/imports".into(),
                    remote: "ready".into(),
                    limit: 2,
                    upload_workers: 2,
                    parallel: Default::default(),
                }),
            })?;
            book.duplicate(id)
        })
        .unwrap();
        assert_ne!(id, duplicate);
        update(&path, |book| {
            let copy = book.duplicate(folder)?;
            assert_eq!(book.descendants(copy).len(), 2);
            assert!(
                book.descendants(copy)
                    .iter()
                    .all(|entry| entry.id != id && entry.id != duplicate)
            );
            let mut invalid = book.entry(folder)?.clone();
            invalid.parent = Some(folder);
            assert!(book.save(invalid).is_err());
            book.remove(copy)?;
            assert_eq!(book.descendants(folder).len(), 2);
            Ok(())
        })
        .unwrap();

        update(&path, |book| {
            let mut site = book.entry(id)?.clone();
            site.name = "Renamed".into();
            book.save(site)
        })
        .unwrap();
        let reopened = Book::read(&path).unwrap();
        let site = reopened.entry(id).unwrap();
        assert_eq!(site.name, "Renamed");
        assert_eq!(site.comments, "Nightly backup");
        assert_eq!(reopened.entry(duplicate).unwrap().comments, site.comments);
        assert_eq!(site.parent, Some(folder));
        let options = site
            .connection
            .clone()
            .unwrap()
            .options(PathBuf::from("/pins"))
            .unwrap();
        assert_eq!(options.endpoint.address(), "[::1]:40222");
        assert_eq!(options.local_start, "/imports");
        assert_eq!(options.remote_start.as_bytes(), b"ready");
        assert_eq!(options.site_limit, Some(2));
        assert_eq!(options.upload_workers, 2);
        assert!(
            matches!(options.authentication, Authentication::KeyFile(file) if file == Path::new("/keys/fixture"))
        );
    }
}
