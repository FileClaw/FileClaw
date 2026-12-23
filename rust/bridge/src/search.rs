//! Remote file search: finds entries by name below a folder and keeps them for a table.
//!
//! A search runs beside everything else on the connection. Its matches arrive in batches and
//! each takes its place in the sorted rows, so a selection survives while more come in.
use std::cmp::Ordering;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use cxx_qt::{CxxQtThread, CxxQtType, Threading};
use cxx_qt_lib::{
    QByteArray, QHash, QHashPair_i32_QByteArray, QList, QMap, QMapPair_QString_QVariant,
    QModelIndex, QString, QVariant,
};
use fileclaw_core::name_filter::NameFilter;
use fileclaw_core::sorting::Collation;
use fileclaw_sftp::browser::{
    BrowserSession, Found, MAX_FOUND, RemotePath, SearchEnd, SearchEvent, SearchOutcome,
    SearchRequest, SiteIdentity,
};
use fileclaw_sftp::error_message;
use fileclaw_sftp::files::EntryKind;
use tokio::sync::watch;

use crate::collation::LocaleCollation;
use crate::file_list_model::{self, qobject::QItemSelectionModel};
use crate::{ffi, runtime};

const ENTRY_ROLE: i32 = 0x0100 + 1; // Qt::UserRole + 1
/// How long matches collect before the table shows them.
const BATCH: Duration = Duration::from_millis(50);

pub struct FoundRow {
    pub path: RemotePath,
    pub kind: EntryKind,
    pub size: Option<u64>,
    modified: Option<i64>,
    /// The parts of the path as shown, and their keys for sorting.
    shown_name: String,
    shown_folder: String,
    name_key: Vec<u8>,
    folder_key: Vec<u8>,
}

impl FoundRow {
    fn new(found: Found, collation: &LocaleCollation) -> Self {
        let (folder, name) = split(&found.path);
        let shown_name = String::from_utf8_lossy(name).into_owned();
        let shown_folder = folder.to_string_lossy().into_owned();
        Self {
            name_key: collation.key(&shown_name),
            folder_key: collation.key(&shown_folder),
            shown_name,
            shown_folder,
            kind: found.kind,
            size: found.size,
            modified: found.modified,
            path: found.path,
        }
    }

    pub fn name(&self) -> &[u8] {
        split(&self.path).1
    }

    /// The order for `column`: 0 name, 1 folder, 2 size, 3 modified.
    fn compare(&self, other: &Self, column: i32) -> Ordering {
        let by_column = match column {
            1 => self.folder_key.cmp(&other.folder_key),
            2 => self.size.cmp(&other.size),
            3 => self.modified.cmp(&other.modified),
            _ => Ordering::Equal,
        };
        by_column
            .then_with(|| self.name_key.cmp(&other.name_key))
            .then_with(|| self.folder_key.cmp(&other.folder_key))
            .then_with(|| self.path.as_bytes().cmp(other.path.as_bytes()))
    }
}

/// An absolute path as its folder and its name.
fn split(path: &RemotePath) -> (RemotePath, &[u8]) {
    let bytes = path.as_bytes();
    let slash = bytes.iter().rposition(|byte| *byte == b'/').unwrap_or(0);
    let folder = if slash == 0 { b"/" } else { &bytes[..slash] };
    (
        RemotePath::from(folder.to_vec()),
        bytes.get(slash + 1..).unwrap_or_default(),
    )
}

/// What a running search has found since the table was last updated.
#[derive(Default)]
struct Pending {
    found: Vec<Found>,
    folders: usize,
    /// An update is on its way.
    scheduled: bool,
}

#[derive(Default)]
pub struct RemoteSearchRust {
    pub(super) running: bool,
    pub(super) count: i32,
    pub(super) folders: i32,
    pub(super) ending: QString,
    pub(super) error: QString,
    pub(super) unreadable: i32,
    pub(super) skipped_system: bool,
    pub(super) limit: i32,
    pub(super) locale_name: QString,
    pub(super) sort_column: i32,
    pub(super) descending: bool,
    rows: Vec<FoundRow>,
    /// The site the rows are from.
    site: Option<SiteIdentity>,
    /// Counts the searches, so the last words of an old one are ignored.
    generation: u64,
    /// Dropping this stops the search.
    stop: Option<watch::Sender<bool>>,
}

impl RemoteSearchRust {
    fn compare(&self, a: &FoundRow, b: &FoundRow) -> Ordering {
        let order = a.compare(b, self.sort_column);
        if self.descending {
            order.reverse()
        } else {
            order
        }
    }
}

impl cxx_qt::Initialize for ffi::RemoteSearch {
    fn initialize(mut self: Pin<&mut Self>) {
        self.as_mut().set_limit(MAX_FOUND as i32);
        self.as_mut()
            .on_sort_column_changed(|search| search.sort())
            .release();
        self.on_descending_changed(|search| search.sort()).release();
    }
}

impl ffi::RemoteSearch {
    pub(super) fn search_data(&self, index: &QModelIndex, role: i32) -> QVariant {
        if role == ENTRY_ROLE {
            self.search_entry(index.row())
        } else {
            QVariant::default()
        }
    }

    pub(super) fn search_row_count(&self, parent: &QModelIndex) -> i32 {
        if parent.is_valid() {
            0
        } else {
            self.rust().rows.len() as i32
        }
    }

    pub(super) fn search_column_count(&self, parent: &QModelIndex) -> i32 {
        if parent.is_valid() { 0 } else { 4 }
    }

    pub(super) fn search_role_names(&self) -> QHash<QHashPair_i32_QByteArray> {
        let mut roles = QHash::<QHashPair_i32_QByteArray>::default();
        roles.insert(ENTRY_ROLE, QByteArray::from("entry"));
        roles
    }

    /// The match shown at `row`.
    pub fn found(&self, row: i32) -> Option<&FoundRow> {
        self.rust().rows.get(usize::try_from(row).ok()?)
    }

    pub(super) fn search_entry(&self, row: i32) -> QVariant {
        let Some(row) = self.found(row) else {
            return QVariant::default();
        };
        let number = |value: Option<String>| value.unwrap_or_default();
        let mut map = QMap::<QMapPair_QString_QVariant>::default();
        for (key, value) in [
            ("name", row.shown_name.clone()),
            ("folder", row.shown_folder.clone()),
            ("path", row.path.to_string_lossy().into_owned()),
            (
                "kind",
                match row.kind {
                    EntryKind::Directory => "Folder",
                    EntryKind::File => "File",
                    EntryKind::Link => "Link",
                    EntryKind::Other => "Other",
                }
                .to_owned(),
            ),
            ("bytes", number(row.size.map(|size| size.to_string()))),
            (
                "modified",
                number(row.modified.map(|time| time.to_string())),
            ),
        ] {
            map.insert(QString::from(key), QVariant::from(&QString::from(value)));
        }
        QVariant::from(&map)
    }

    /// The connection of `tab`, if it is to the site these rows are from.
    pub fn session_of<'a>(&self, tab: &'a ffi::ConnectionBrowser) -> Result<&'a BrowserSession> {
        let session = tab
            .rust()
            .session
            .as_deref()
            .context("Connect to the site again")?;
        ensure!(
            self.rust().site.as_ref() == Some(session.identity()),
            "This tab is connected to another site than the one searched"
        );
        Ok(session)
    }

    pub(super) unsafe fn belongs_to(&self, tab: *mut ffi::ConnectionBrowser) -> bool {
        // QML passes a live tab on the GUI thread. Only this call uses it.
        unsafe { tab.as_ref() }.is_some_and(|tab| self.session_of(tab).is_ok())
    }

    pub(super) unsafe fn select_found_rows(
        &self,
        selection: *mut QItemSelectionModel,
        rows: &QList<i32>,
        clear: bool,
    ) {
        // QML passes a live selection model or null.
        unsafe { file_list_model::select_rows(selection, rows, clear) }
    }

    pub(super) unsafe fn start_search(
        mut self: Pin<&mut Self>,
        tab: *mut ffi::ConnectionBrowser,
        folder: &QString,
        name: &QString,
        kinds: i32,
        hidden: bool,
        use_find: bool,
    ) {
        self.as_mut().clear_search();
        // QML passes a live tab on the GUI thread. Only this call uses it.
        let Some(mut tab) = (unsafe { tab.as_mut().map(|tab| Pin::new_unchecked(tab)) }) else {
            return;
        };
        let (Some(session), Some(filter)) = (
            tab.rust().session.clone(),
            NameFilter::new(&name.to_string()),
        ) else {
            return;
        };
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(error) => {
                let error = format!("Could not start background work: {error}");
                self.finish(Err(anyhow::anyhow!(error)));
                return;
            }
        };
        let request = SearchRequest {
            folder: tab.typed_path(&folder.to_string()),
            pattern: filter.find_pattern(),
            wanted: Box::new(move |name| filter.matches(name)),
            files: kinds != 2,
            folders: kinds != 1,
            hidden,
            use_find,
        };
        tab.as_mut().append_message(format!(
            "Searching {:?} for {:?}",
            request.folder,
            name.to_string()
        ));

        let (stop, stopped) = watch::channel(false);
        self.as_mut().rust_mut().stop = Some(stop);
        self.as_mut().rust_mut().site = Some(session.identity().clone());
        self.as_mut().set_running(true);
        let generation = self.rust().generation;
        let (search, log) = (self.qt_thread(), tab.qt_thread());
        runtime.spawn(async move {
            let pending = Arc::new(Mutex::new(Pending::default()));
            let report = |event| match event {
                SearchEvent::Command(command) => {
                    let _ = log.queue(move |tab| {
                        tab.append_message(format!("Searching on the server: {command}"));
                    });
                }
                SearchEvent::OverSftp => {
                    let _ = log.queue(|tab| {
                        tab.append_message("Searching folder by folder over SFTP");
                    });
                }
                SearchEvent::Found(found) => {
                    collect(&search, generation, &pending, |pending| {
                        pending.found.push(found);
                    });
                }
                SearchEvent::Folders(folders) => {
                    collect(&search, generation, &pending, |pending| {
                        pending.folders = folders;
                    });
                }
            };
            let outcome = session.search(&request, stopped, &report).await;
            let _ = search.queue(move |mut object| {
                if object.rust().generation != generation {
                    return;
                }
                object.as_mut().show(&pending);
                let count = object.rust().rows.len();
                let noun = if count == 1 { "entry" } else { "entries" };
                let message = match &outcome {
                    Ok(_) => format!("Search found {count} {noun}"),
                    Err(error) => format!("Error · Search failed. {}", error_message(error)),
                };
                let _ = log.queue(move |tab| {
                    tab.append_message(message);
                });
                object.finish(outcome);
            });
        });
    }

    /// Adds what was found since the last time.
    fn show(mut self: Pin<&mut Self>, pending: &Mutex<Pending>) {
        let (found, folders) = {
            let mut pending = pending.lock().unwrap_or_else(|error| error.into_inner());
            pending.scheduled = false;
            (std::mem::take(&mut pending.found), pending.folders)
        };
        let collation = LocaleCollation::for_locale(&self.locale_name().to_string());
        for found in found {
            let row = FoundRow::new(found, &collation);
            let state = self.rust();
            let at = state
                .rows
                .partition_point(|other| state.compare(other, &row).is_lt());
            let index = at as i32;
            self.as_mut()
                .begin_insert_search_rows(&QModelIndex::default(), index, index);
            self.as_mut().rust_mut().rows.insert(at, row);
            self.as_mut().end_insert_search_rows();
        }
        let count = self.rust().rows.len() as i32;
        self.as_mut().set_count(count);
        self.set_folders(folders as i32);
    }

    fn finish(mut self: Pin<&mut Self>, outcome: Result<SearchOutcome>) {
        self.as_mut().rust_mut().stop = None;
        let ending = match outcome {
            Ok(outcome) => {
                self.as_mut().set_unreadable(outcome.unreadable as i32);
                self.as_mut().set_skipped_system(outcome.skipped_system);
                match outcome.end {
                    SearchEnd::Complete => "complete",
                    SearchEnd::Stopped => "stopped",
                    SearchEnd::Limit => "limit",
                    SearchEnd::Interrupted => "interrupted",
                }
            }
            Err(error) => {
                self.as_mut()
                    .set_error(QString::from(error_message(&error)));
                "failed"
            }
        };
        self.as_mut().set_ending(QString::from(ending));
        self.set_running(false);
    }

    pub(super) fn stop_search(self: Pin<&mut Self>) {
        // The search answers with what it had found by then.
        self.rust_mut().stop = None;
    }

    pub(super) fn clear_search(mut self: Pin<&mut Self>) {
        self.as_mut().begin_reset_search();
        let mut state = self.as_mut().rust_mut();
        state.generation += 1;
        state.stop = None;
        state.site = None;
        state.rows = Vec::new();
        self.as_mut().end_reset_search();
        self.as_mut().set_count(0);
        self.as_mut().set_folders(0);
        self.as_mut().set_unreadable(0);
        self.as_mut().set_skipped_system(false);
        self.as_mut().set_error(QString::default());
        self.as_mut().set_ending(QString::default());
        self.set_running(false);
    }

    fn sort(mut self: Pin<&mut Self>) {
        self.as_mut().begin_reset_search();
        let mut rows = std::mem::take(&mut self.as_mut().rust_mut().rows);
        rows.sort_by(|a, b| self.rust().compare(a, b));
        self.as_mut().rust_mut().rows = rows;
        self.end_reset_search();
    }
}

/// Notes something found, and has the table updated soon if it is not about to be already.
fn collect(
    search: &CxxQtThread<ffi::RemoteSearch>,
    generation: u64,
    pending: &Arc<Mutex<Pending>>,
    note: impl FnOnce(&mut Pending),
) {
    let mut state = pending.lock().unwrap_or_else(|error| error.into_inner());
    note(&mut state);
    if std::mem::replace(&mut state.scheduled, true) {
        return;
    }
    let (search, pending) = (search.clone(), pending.clone());
    tokio::spawn(async move {
        tokio::time::sleep(BATCH).await;
        let _ = search.queue(move |object| {
            if object.rust().generation == generation {
                object.show(&pending);
            }
        });
    });
}

impl ffi::ConnectionBrowser {
    pub(super) unsafe fn show_found(
        self: Pin<&mut Self>,
        search: *mut ffi::RemoteSearch,
        row: i32,
    ) -> bool {
        // As in start_search.
        let Some(search) = (unsafe { search.as_ref() }) else {
            return false;
        };
        let (Ok(_), Some(found)) = (search.session_of(&self), search.found(row)) else {
            return false;
        };
        if *self.mutating() {
            return false;
        }
        let folder = split(&found.path).0;
        self.load(folder);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, size: Option<u64>) -> FoundRow {
        let found = Found {
            path: RemotePath::from(path),
            kind: EntryKind::File,
            size,
            modified: None,
        };
        FoundRow::new(found, &LocaleCollation::for_locale("en_US"))
    }

    #[test]
    fn paths_split_into_folder_and_name() {
        for (path, folder, name) in [
            ("/srv/www/index.html", "/srv/www", "index.html"),
            ("/vmlinuz", "/", "vmlinuz"),
        ] {
            let row = row(path, None);
            assert_eq!((&*row.shown_folder, &*row.shown_name), (folder, name));
            assert_eq!(row.name(), name.as_bytes());
        }
    }

    #[test]
    fn equal_names_and_sizes_fall_back_to_the_folder() {
        let (a, b) = (row("/a/x", Some(2)), row("/b/x", Some(1)));
        assert_eq!(a.compare(&b, 0), Ordering::Less);
        assert_eq!(a.compare(&b, 1), Ordering::Less);
        assert_eq!(a.compare(&b, 2), Ordering::Greater);
        assert_eq!(a.compare(&b, 3), Ordering::Less);
        assert_eq!(
            row("/a/Å", None).compare(&row("/a/z", None), 0),
            Ordering::Less
        );
    }
}
