use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, Weak};

use anyhow::{Context, Result, ensure};
use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QString, QStringList, QVariant};
use fileclaw_core::sorting::{SortKeys, SortRow};
use fileclaw_sftp::files::{Entry, EntryKind, FileChange};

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
        self.revision += 1;
        self.entries = entries;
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
            | FileChange::Rename {
                destination: name, ..
            } => name,
            FileChange::Delete(_) => return None,
        };
        let target = Name::from(destination.as_str());
        self.entries
            .iter()
            .position(|entry| entry.name == target)
            .map(|index| self.entry_id(index))
    }

    pub fn entry(&self, id: &QString) -> Result<&Entry<Name>> {
        let id = id.to_string();
        let (revision, index) = id.split_once(':').context("Invalid entry selection")?;
        self.require_revision(revision)?;
        let index = index.parse::<usize>().context("Invalid entry selection")?;
        self.entries
            .get(index)
            .context("The selected entry is unavailable")
    }

    pub fn create_directory(&self, revision: &QString, name: &QString) -> Result<FileChange<Name>> {
        self.require_revision(&revision.to_string())?;
        Ok(FileChange::CreateDirectory(name.to_string()))
    }

    pub fn rename(&self, id: &QString, name: &QString) -> Result<FileChange<Name>> {
        Ok(FileChange::Rename {
            source: self.entry(id)?.name.clone(),
            destination: name.to_string(),
        })
    }

    pub fn delete(&self, ids: &QStringList) -> Result<FileChange<Name>> {
        ensure!(!ids.is_empty(), "Select entries to delete");
        let mut selected = Vec::new();
        for id in ids.iter() {
            let entry = self.entry(id)?;
            selected.push((entry.name.clone(), entry.kind));
        }
        Ok(FileChange::Delete(selected))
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
        let listing = Arc::new(Listing::from_entries(
            self.revision,
            &self.entries,
            display_name,
        ));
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

/// One directory listing as the file list shows it. Immutable once published; shared between
/// the browser that read it, the model that shows it and sort workers.
pub struct Listing {
    revision: u64,
    pub sort_rows: Vec<SortRow>,
    pub kinds: Vec<Kind>,
    pub links_to_directories: Vec<bool>,
    /// Entry IDs supplied with the rows. None means "<revision>:<index>".
    ids: Option<Vec<String>>,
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
        }
        listing
    }

    pub fn empty(revision: u64) -> Self {
        Self {
            revision,
            sort_rows: Vec::new(),
            kinds: Vec::new(),
            links_to_directories: Vec::new(),
            ids: None,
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
            ids.push(text("entryId"));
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
            Some(ids) => ids.iter().position(|candidate| candidate == id),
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
        let items = row.items.map(|items| items.to_string()).unwrap_or_default();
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
