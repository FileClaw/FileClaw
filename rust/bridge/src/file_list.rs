use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, Weak};

use anyhow::{Context, Result, ensure};
use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QString, QStringList, QVariant};
use fileclaw_core::sorting::{SortKeys, SortRow};
use fileclaw_sftp::files::{Entry, EntryKind, FileChange};

use crate::deletion::Deletion;

pub struct Snapshot<Name> {
    revision: u64,
    entries: Vec<Entry<Name>>,
    published: Option<Arc<Listing>>,
}

impl<Name> Default for Snapshot<Name> {
    fn default() -> Self {
        Self {
            revision: 0,
            entries: Vec::new(),
            published: None,
        }
    }
}

impl<Name: Clone> Snapshot<Name> {
    pub fn replace(&mut self, entries: Vec<Entry<Name>>) {
        // Rows can outlive a tab switch while the next listing sorts.
        static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);
        self.revision = NEXT_REVISION.fetch_add(1, AtomicOrdering::Relaxed);
        self.entries = entries;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn revision(&self) -> QString {
        QString::from(self.revision.to_string())
    }

    fn entry_id(&self, index: usize) -> QString {
        QString::from(format!("{}:{index}", self.revision))
    }

    pub fn changed_id(&self, change: &FileChange<Name>) -> Option<QString>
    where
        Name: PartialEq + for<'a> From<&'a str>,
    {
        let destination = match change {
            FileChange::CreateDirectory(name)
            | FileChange::CreateFile(name)
            | FileChange::Rename {
                destination: name, ..
            } => name,
        };
        let target = Name::from(destination.as_str());
        self.entries
            .iter()
            .position(|entry| entry.name == target)
            .map(|index| self.entry_id(index))
    }

    pub fn contains(&self, name: &Name) -> bool
    where
        Name: PartialEq,
    {
        self.entries.iter().any(|entry| entry.name == *name)
    }

    pub fn entry(&self, id: &QString) -> Result<&Entry<Name>> {
        self.position(id).map(|index| &self.entries[index])
    }

    fn position(&self, id: &QString) -> Result<usize> {
        let id = id.to_string();
        let (revision, index) = id.split_once(':').context("Invalid entry selection")?;
        self.require_revision(revision)?;
        let index = index.parse::<usize>().context("Invalid entry selection")?;
        ensure!(
            index < self.entries.len(),
            "The selected entry is unavailable"
        );
        Ok(index)
    }

    pub fn create_directory(&self, revision: &QString, name: &QString) -> Result<FileChange<Name>> {
        self.require_revision(&revision.to_string())?;
        Ok(FileChange::CreateDirectory(name.to_string()))
    }

    pub fn create_file(&self, revision: &QString, name: &QString) -> Result<FileChange<Name>> {
        self.require_revision(&revision.to_string())?;
        Ok(FileChange::CreateFile(name.to_string()))
    }

    pub fn rename(&self, id: &QString, name: &QString) -> Result<FileChange<Name>> {
        Ok(FileChange::Rename {
            source: self.entry(id)?.name.clone(),
            destination: name.to_string(),
        })
    }

    pub fn delete(&self, ids: &QStringList) -> Result<Deletion<Name>> {
        ensure!(!ids.is_empty(), "Select entries to delete");
        let rows = ids
            .iter()
            .map(|id| self.position(id))
            .collect::<Result<Vec<_>>>()?;
        let chosen = rows.iter().map(|&row| &self.entries[row]);
        Ok(Deletion {
            entries: chosen
                .map(|entry| (entry.name.clone(), entry.kind))
                .collect(),
            rows,
            listing: self.published.clone(),
        })
    }

    /// The names of the entries, and the permissions of each: for a link, those of what it
    /// points to.
    pub fn permissions(&self, ids: &QStringList) -> Result<(Vec<Name>, Vec<u32>)> {
        ensure!(!ids.is_empty(), "Select entries to change");
        let mut names = Vec::new();
        let mut modes = Vec::new();
        for id in ids.iter() {
            let entry = self.entry(id)?;
            names.push(entry.name.clone());
            modes.extend(match entry.kind {
                EntryKind::Link => entry.details.target_permissions,
                _ => entry.details.permissions,
            });
        }
        Ok((names, modes))
    }

    /// The names of the entries that these IDs still stand for.
    pub fn names(&self, ids: &QStringList) -> Vec<Name> {
        ids.iter()
            .filter_map(|id| self.entry(id).ok())
            .map(|entry| entry.name.clone())
            .collect()
    }

    /// The current IDs of the entries with these names.
    pub fn ids(&self, names: &[Name]) -> QStringList
    where
        Name: Ord,
    {
        let names: std::collections::BTreeSet<_> = names.iter().collect();
        let mut ids = QList::<QString>::default();
        for (index, entry) in self.entries.iter().enumerate() {
            if names.contains(&entry.name) {
                ids.append(self.entry_id(index));
            }
        }
        QStringList::from(&ids)
    }

    fn require_revision(&self, revision: &str) -> Result<()> {
        ensure!(
            revision.parse::<u64>().ok() == Some(self.revision),
            "The directory view changed. Select the entries again."
        );
        Ok(())
    }

    /// Publish the entries for `FileListModel` and return the key that finds them.
    pub fn publish(&mut self, display_name: impl Fn(&Name) -> String) -> QString {
        self.register_listing(Listing::from_entries(
            self.revision,
            &self.entries,
            display_name,
        ))
    }
    fn register_listing(&mut self, listing: Listing) -> QString {
        let listing = Arc::new(listing);
        let key = register(&listing);
        // Keep the listing alive while it is the browser's current one.
        self.published = Some(listing);
        key
    }
}

/// How a row is drawn and which actions apply to it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
    Link,
    Other,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Folder => "Folder",
            Kind::File => "File",
            Kind::Link => "Link",
            Kind::Other => "Other",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "Folder" => Kind::Folder,
            "File" => Kind::File,
            "Link" => Kind::Link,
            _ => Kind::Other,
        }
    }
}

struct Counts {
    directory: Arc<fileclaw_sftp::local::LocalDirectory>,
    hidden: bool,
    folders:
        std::collections::HashMap<usize, (std::ffi::OsString, std::sync::OnceLock<Option<u64>>)>,
}
impl Snapshot<std::ffi::OsString> {
    pub fn publish_local(
        &mut self,
        directory: Option<Arc<fileclaw_sftp::local::LocalDirectory>>,
        hidden: bool,
    ) -> QString {
        let mut listing = Listing::from_entries(self.revision, &self.entries, |name| {
            name.to_string_lossy().into_owned()
        });
        listing.counts = directory.map(|directory| Counts {
            directory,
            hidden,
            folders: self
                .entries
                .iter()
                .enumerate()
                .filter(|(i, _)| listing.sort_rows[*i].folder)
                .map(|(i, e)| (i, (e.name.clone(), Default::default())))
                .collect(),
        });
        self.register_listing(listing)
    }
}
/// One directory listing as the file list shows it. Once published only entries that were
/// deleted change; shared between the browser that read it, the model that shows it and sort
/// workers.
pub struct Listing {
    revision: u64,
    pub sort_rows: Vec<SortRow>,
    pub kinds: Vec<Kind>,
    pub links_to_directories: Vec<bool>,
    /// Entries deleted since the folder was read. The others keep their IDs.
    deleted: Vec<AtomicBool>,
    /// Entry IDs supplied with the rows. None means "<revision>:<index>".
    ids: Option<Vec<String>>,
    counts: Option<Counts>,
    supplied_indices: std::collections::HashMap<String, usize>,
    /// Collation keys per locale name, built on first use.
    keys: Mutex<Vec<(String, Arc<SortKeys>)>>,
}

impl Listing {
    fn from_entries<Name>(
        revision: u64,
        entries: &[Entry<Name>],
        display_name: impl Fn(&Name) -> String,
    ) -> Self {
        let mut listing = Self::empty(revision);
        for entry in entries {
            let owner = entry
                .details
                .owner
                .map(|(uid, gid)| format!("{uid} {gid}"))
                .unwrap_or_default();
            let link_to_directory = entry.details.link_to_directory;
            let kind = match entry.kind {
                EntryKind::Directory => Kind::Folder,
                EntryKind::File => Kind::File,
                EntryKind::Link => Kind::Link,
                EntryKind::Other => Kind::Other,
            };
            listing.sort_rows.push(SortRow {
                name: display_name(&entry.name),
                folder: kind == Kind::Folder || link_to_directory,
                size: entry.size,
                items: entry.details.items,
                modified: entry.details.modified,
                permissions: entry
                    .details
                    .permissions
                    .map(|mode| format!("{:04o}", mode & 0o7777))
                    .unwrap_or_default(),
                // Names when the server's listing has them, otherwise the numeric IDs.
                owner_names: entry.details.owner_names.as_ref().map_or_else(
                    || owner.clone(),
                    |(owner, group)| format!("{owner} {group}"),
                ),
                owner,
            });
            listing.kinds.push(kind);
            listing.links_to_directories.push(link_to_directory);
            listing.deleted.push(AtomicBool::new(false));
        }
        listing
    }

    pub fn mark_deleted(&self, index: usize) {
        if let Some(deleted) = self.deleted.get(index) {
            deleted.store(true, AtomicOrdering::Relaxed);
        }
    }

    pub fn is_deleted(&self, index: usize) -> bool {
        self.deleted
            .get(index)
            .is_some_and(|deleted| deleted.load(AtomicOrdering::Relaxed))
    }

    pub fn empty(revision: u64) -> Self {
        Self {
            revision,
            sort_rows: Vec::new(),
            kinds: Vec::new(),
            links_to_directories: Vec::new(),
            deleted: Vec::new(),
            ids: None,
            counts: None,
            supplied_indices: Default::default(),
            keys: Mutex::new(Vec::new()),
        }
    }

    /// Rows given as JavaScript objects with the fields `entry()` returns, as tests and
    /// previews supply them.
    pub fn from_maps(rows: &QList<QVariant>) -> Self {
        let mut listing = Self::empty(0);
        let mut ids = Vec::with_capacity(rows.len() as usize);
        for value in rows.iter() {
            let row = value.value::<Map>().unwrap_or_default();
            let text = |key: &str| {
                row.get(&QString::from(key))
                    .map(|value| {
                        value
                            .value::<QString>()
                            .map(|s| s.to_string())
                            .unwrap_or_default()
                    })
                    .unwrap_or_default()
            };
            let kind = Kind::parse(&text("kind"));
            let link_to_directory = row
                .get(&QString::from("linkToDirectory"))
                .and_then(|value| value.value::<bool>())
                .unwrap_or(false);
            let owner = text("owner");
            let owner_names = row
                .get(&QString::from("ownerNames"))
                .and_then(|value| value.value::<QString>())
                .map_or_else(|| owner.clone(), |s| s.to_string());
            listing.sort_rows.push(SortRow {
                name: text("name"),
                folder: kind == Kind::Folder || link_to_directory,
                size: text("bytes").parse().ok(),
                items: text("items").parse().ok(),
                modified: text("modified").parse().ok(),
                permissions: text("permissions"),
                owner,
                owner_names,
            });
            listing.kinds.push(kind);
            listing.links_to_directories.push(link_to_directory);
            let id = text("entryId");
            listing
                .supplied_indices
                .entry(id.clone())
                .or_insert(ids.len());
            ids.push(id);
        }
        listing.ids = Some(ids);
        listing
    }

    pub fn len(&self) -> usize {
        self.sort_rows.len()
    }

    pub fn entry_id(&self, index: usize) -> String {
        match &self.ids {
            Some(ids) => ids[index].clone(),
            None => format!("{}:{index}", self.revision),
        }
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        match &self.ids {
            Some(_) => self.supplied_indices.get(id).copied(),
            None => {
                let (revision, index) = id.split_once(':')?;
                let index = index.parse::<usize>().ok()?;
                (revision.parse::<u64>().ok()? == self.revision && index < self.len())
                    .then_some(index)
            }
        }
    }

    /// The collation keys of these rows for one locale.
    pub fn keys(&self, locale: &str) -> Arc<SortKeys> {
        let mut keys = self
            .keys
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((_, found)) = keys.iter().find(|(name, _)| name == locale) {
            return found.clone();
        }
        let created = Arc::new(SortKeys::new());
        // A pane rarely switches locales; keep the latest few.
        if keys.len() >= 2 {
            keys.remove(0);
        }
        keys.push((locale.to_owned(), created.clone()));
        created
    }

    pub fn needs_count(&self, index: usize) -> bool {
        self.counts
            .as_ref()
            .and_then(|c| c.folders.get(&index))
            .is_some_and(|(_, v)| v.get().is_none())
    }
    pub fn count_folder(&self, index: usize, cancelled: impl Fn() -> bool) -> Option<u64> {
        let counts = self.counts.as_ref()?;
        let (name, value) = counts.folders.get(&index)?;
        if let Some(result) = value.get() {
            return *result;
        }
        let result = counts
            .directory
            .count_items(name, counts.hidden, &cancelled);
        if !cancelled() {
            let _ = value.set(result);
        }
        result
    }
    pub fn has_counts(&self) -> bool {
        self.counts.as_ref().is_some_and(|c| !c.folders.is_empty())
    }
    /// The row as a JavaScript object for QML.
    pub fn entry(&self, index: usize) -> QVariant {
        let row = &self.sort_rows[index];
        let mut map = Map::default();
        let mut insert = |key: &str, value: QVariant| map.insert(QString::from(key), value);
        insert(
            "entryId",
            QVariant::from(&QString::from(&self.entry_id(index))),
        );
        insert("name", QVariant::from(&QString::from(&row.name)));
        insert(
            "kind",
            QVariant::from(&QString::from(self.kinds[index].as_str())),
        );
        let bytes = row.size.map(|size| size.to_string()).unwrap_or_default();
        insert("bytes", QVariant::from(&QString::from(&bytes)));
        let items = row
            .items
            .or_else(|| {
                self.counts
                    .as_ref()?
                    .folders
                    .get(&index)?
                    .1
                    .get()
                    .copied()
                    .flatten()
            })
            .map(|items| items.to_string())
            .unwrap_or_default();
        insert("items", QVariant::from(&QString::from(&items)));
        let modified = row
            .modified
            .map(|time| time.to_string())
            .unwrap_or_default();
        insert("modified", QVariant::from(&QString::from(&modified)));
        insert(
            "permissions",
            QVariant::from(&QString::from(&row.permissions)),
        );
        insert("owner", QVariant::from(&QString::from(&row.owner)));
        insert(
            "ownerNames",
            QVariant::from(&QString::from(&row.owner_names)),
        );
        if self.links_to_directories[index] {
            insert("linkToDirectory", QVariant::from(&true));
        }
        QVariant::from(&map)
    }
}

type Map = QMap<QMapPair_QString_QVariant>;

static NEXT_LISTING: AtomicU64 = AtomicU64::new(1);
static LISTINGS: Mutex<Vec<(u64, Weak<Listing>)>> = Mutex::new(Vec::new());

/// Make `listing` findable by the returned key for as long as something holds it.
fn register(listing: &Arc<Listing>) -> QString {
    let id = NEXT_LISTING.fetch_add(1, AtomicOrdering::Relaxed);
    let mut listings = LISTINGS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    listings.retain(|(_, weak)| weak.strong_count() > 0);
    listings.push((id, Arc::downgrade(listing)));
    QString::from(format!("listing:{id}"))
}

/// The listing published under `key`, if its browser still holds it.
pub fn lookup(key: &str) -> Option<Arc<Listing>> {
    let id = key.strip_prefix("listing:")?.parse::<u64>().ok()?;
    let listings = LISTINGS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    listings
        .iter()
        .find(|(candidate, _)| *candidate == id)
        .and_then(|(_, weak)| weak.upgrade())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_selection_cannot_resolve_to_an_entry_at_the_same_index() {
        let mut snapshot = Snapshot::default();
        snapshot.replace(vec![Entry {
            details: Default::default(),
            name: "old",
            kind: EntryKind::File,
            size: None,
        }]);
        let id = QString::from("1:0");
        assert_eq!(snapshot.entry(&id).unwrap().name, "old");
        snapshot.replace(vec![Entry {
            details: Default::default(),
            name: "new",
            kind: EntryKind::File,
            size: None,
        }]);
        assert!(snapshot.entry(&id).is_err());
        assert!(
            snapshot
                .create_directory(&QString::from("1"), &QString::from("folder"))
                .is_err()
        );
    }
}
