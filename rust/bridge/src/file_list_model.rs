//! The file list's table model. Rows stay in the shared `Listing`; the model only keeps the
//! display order, so sorting replaces an index vector instead of rebuilding QML objects.
//! Large listings sort on a worker thread and the newest request wins.
use std::pin::Pin;
use std::sync::Arc;
mod worker;
use worker::{Latest, spawn_worker, submit_sort};

use cxx_qt::{CxxQtThread, CxxQtType, Threading};
use cxx_qt_lib::{
    ItemFlag, ItemFlags, QByteArray, QHash, QHashPair_i32_QByteArray, QList, QMap,
    QMapPair_QString_QVariant, QModelIndex, QString, QStringList, QVariant,
};
use fileclaw_core::name_filter::NameFilter;
use fileclaw_core::sorting::{self, Collation, Column, Folders, NameOrder, SortKeys, SortSpec};

use crate::collation::LocaleCollation;
use crate::file_list::{Kind, Listing, lookup};
use crate::qt::ffi as qt;

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!(<QtCore/QAbstractTableModel>);
        type QAbstractTableModel;
        include!("cxx-qt-lib/qmodelindex.h");
        type QModelIndex = cxx_qt_lib::QModelIndex;
        include!("cxx-qt-lib/qvariant.h");
        type QVariant = cxx_qt_lib::QVariant;
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        type QStringList = cxx_qt_lib::QStringList;
        include!("cxx-qt-lib/qhash.h");
        type QHash_i32_QByteArray = cxx_qt_lib::QHash<cxx_qt_lib::QHashPair_i32_QByteArray>;
        include!("cxx-qt-lib/qt.h");
        #[namespace = "Qt"]
        type ItemFlags = cxx_qt_lib::ItemFlags;
        include!("cxx-qt-lib/qlist.h");
        type QList_i32 = cxx_qt_lib::QList<i32>;
        type QList_QVariant = cxx_qt_lib::QList<QVariant>;
        include!(<QtCore/QItemSelectionModel>);
        type QItemSelectionModel;
        include!("fileclaw_bridge/src/qt.h");
        #[namespace = "fileclaw"]
        #[cxx_name = "select_rows"]
        fn select_rows_in(selection: Pin<&mut QItemSelectionModel>, rows: &QList_i32, clear: bool);
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[base = QAbstractTableModel]
        /// The key a browser published its listing under. Empty to show `set_rows` instead.
        #[qproperty(QString, listing)]
        /// Qt's locale name for collation, such as "da_DK" or "C".
        #[qproperty(QString, locale_name, cxx_name = "localeName")]
        /// 0 name, 1 size, 2 type, 3 modified, 4 permissions, 5 owner/group.
        #[qproperty(i32, sort_column, cxx_name = "sortColumn")]
        #[qproperty(bool, ascending)]
        /// 0 case insensitive, 1 case sensitive, 2 natural.
        #[qproperty(i32, name_sort, cxx_name = "nameSort")]
        /// 0 first and reversed with the order, 1 always first, 2 among files.
        #[qproperty(i32, folder_sort, cxx_name = "folderSort")]
        #[qproperty(bool, owner_names, cxx_name = "ownerNames")]
        /// Show ".." as the first row.
        #[qproperty(bool, parent_row, cxx_name = "parentRow")]
        /// Quick Search: show only entries whose names match. Empty shows every entry.
        #[qproperty(QString, filter_text, cxx_name = "filterText")]
        /// True while a Quick Search filter is set.
        #[qproperty(bool, filtering)]
        /// Rows shown, including "..".
        #[qproperty(i32, count)]
        /// True while a newer order is being computed in the background.
        #[qproperty(bool, sorting)]
        /// Changes when different rows are shown, but not when the same rows are reordered.
        #[qproperty(i32, rows_version, cxx_name = "rowsVersion")]
        /// The Filetype column's words for a folder, a link, a file and an unknown
        /// extension ("%1-file"), when it shows the desktop's type descriptions. Set, large
        /// listings work out the column on the sort thread instead of asking with
        /// `typesNeeded`.
        #[qproperty(QStringList, type_labels, cxx_name = "typeLabels")]
        type FileListModel = super::FileListModelRust;
    }

    unsafe extern "RustQt" {
        #[cxx_override]
        fn data(self: &FileListModel, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &FileListModel, parent: &QModelIndex) -> i32;
        #[cxx_override]
        #[cxx_name = "columnCount"]
        fn column_count(self: &FileListModel, parent: &QModelIndex) -> i32;
        /// Names are edited in place, through the table's edit delegate.
        #[cxx_override]
        fn flags(self: &FileListModel, index: &QModelIndex) -> ItemFlags;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &FileListModel) -> QHash_i32_QByteArray;

        #[inherit]
        #[cxx_name = "beginResetModel"]
        fn begin_reset_model(self: Pin<&mut FileListModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        fn end_reset_model(self: Pin<&mut FileListModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        fn begin_remove_rows(
            self: Pin<&mut FileListModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        fn end_remove_rows(self: Pin<&mut FileListModel>);

        /// The order changed or new rows arrived; rows now mean different entries.
        #[qsignal]
        fn ordered(self: Pin<&mut FileListModel>);
        /// Rows of deleted entries left. The others keep their order and stay selected.
        #[qsignal]
        fn trimmed(self: Pin<&mut FileListModel>);
        /// Remove the rows of entries that the browser took off the listing.
        #[qinvokable]
        #[cxx_name = "trimDeleted"]
        fn trim_deleted(self: Pin<&mut FileListModel>);
        #[qsignal]
        #[cxx_name = "countsReady"]
        fn counts_ready(self: Pin<&mut FileListModel>);
        #[qinvokable]
        fn count_visible(self: Pin<&mut FileListModel>, first: i32, last: i32);
        /// Sorting by type needs the Filetype text: answer with `set_types`.
        #[qsignal]
        #[cxx_name = "typesNeeded"]
        fn types_needed(self: Pin<&mut FileListModel>);

        /// The entry shown at `row` as a JavaScript object, or undefined.
        #[qinvokable]
        fn entry(self: &FileListModel, row: i32) -> QVariant;
        /// The entry at `index` in listing order, ignoring the sort and "..".
        #[qinvokable]
        #[cxx_name = "listingEntry"]
        fn listing_entry(self: &FileListModel, index: i32) -> QVariant;
        /// Entries in the listing, without "..", whether or not the filter shows them.
        #[qinvokable]
        #[cxx_name = "listingCount"]
        fn listing_count(self: &FileListModel) -> i32;
        /// The row showing `id`, or -1.
        #[qinvokable]
        #[cxx_name = "rowOf"]
        fn row_of(self: &FileListModel, id: &QString) -> i32;
        /// The first row named `name`, or -1. ".." is never found.
        #[qinvokable]
        #[cxx_name = "rowNamed"]
        fn row_named(self: &FileListModel, name: &QString) -> i32;
        /// The first row at or after `from`, wrapping around, whose name starts with `prefix`
        /// in any case, or -1. ".." is never found.
        #[qinvokable]
        #[cxx_name = "rowWithPrefix"]
        fn row_with_prefix(self: &FileListModel, prefix: &QString, from: i32) -> i32;
        /// Whether the newest rows have an entry named `name`.
        #[qinvokable]
        #[cxx_name = "hasName"]
        fn has_name(self: &FileListModel, name: &QString) -> bool;
        /// Files, folders and the files' total bytes (a decimal string) for `rows`, or for
        /// every entry the filter shows when `rows` is empty.
        #[qinvokable]
        fn summary(self: &FileListModel, rows: &QList_i32) -> QVariant;
        /// Select whole `rows` in `selection` with one change, after clearing it when
        /// `clear` is true.
        ///
        /// # Safety
        ///
        /// `selection` is null or a live selection model, as QML passes it.
        #[qinvokable]
        #[cxx_name = "selectRows"]
        unsafe fn select_rows(
            self: &FileListModel,
            selection: *mut QItemSelectionModel,
            rows: &QList_i32,
            clear: bool,
        );
        /// The name, kind and link flag of every entry in listing order, for `set_types`.
        #[qinvokable]
        #[cxx_name = "typeInputs"]
        fn type_inputs(self: &FileListModel) -> QList_QVariant;
        /// The Filetype text of every entry, in the order `type_inputs` gave them.
        #[qinvokable]
        #[cxx_name = "setTypes"]
        fn set_types(self: Pin<&mut FileListModel>, types: &QStringList);
        /// Show rows given as JavaScript objects. Used when `listing` is empty.
        #[qinvokable]
        #[cxx_name = "setRows"]
        fn set_rows(self: Pin<&mut FileListModel>, rows: &QList_QVariant);
    }

    impl cxx_qt::Threading for FileListModel {}
    impl cxx_qt::Initialize for FileListModel {}
}

/// Lists up to this size sort on the GUI thread, so the order is ready when a property changes.
const SYNCHRONOUS_ROWS: usize = 5_000;
const ENTRY_ROLE: i32 = 0x0100 + 1; // Qt::UserRole + 1

struct Job {
    filter: Option<NameFilter>,
    sorted: Option<Arc<Vec<u32>>>,
    latest: Arc<std::sync::atomic::AtomicU64>,
    generation: u64,
    listing: Arc<Listing>,
    keys: Arc<SortKeys>,
    collation: Arc<LocaleCollation>,
    spec: SortSpec,
    /// The labels for working out the Filetype column here, when the sort needs it.
    type_labels: Option<TypeLabels>,
    thread: CxxQtThread<qobject::FileListModel>,
}

/// The Filetype column's own words, as FileList.qml's `typeName` uses them.
struct TypeLabels {
    folder: String,
    link: String,
    file: String,
    /// "%1-file", for an extension the desktop doesn't describe.
    unknown: String,
}

impl TypeLabels {
    fn from_list(labels: &QStringList) -> Option<Self> {
        let labels: Vec<String> = labels.iter().map(|text| text.to_string()).collect();
        let [folder, link, file, unknown] = <[String; 4]>::try_from(labels).ok()?;
        Some(Self {
            folder,
            link,
            file,
            unknown,
        })
    }

    /// The Filetype text of every entry of `listing`, the same as `typeName` in FileList.qml
    /// with the desktop's descriptions.
    fn texts(&self, listing: &Listing) -> Vec<String> {
        (0..listing.len())
            .map(|index| {
                let name = &listing.sort_rows[index].name;
                let kind = listing.kinds[index];
                if kind == Kind::Folder || listing.links_to_directories[index] {
                    return self.folder.clone();
                }
                let described =
                    QList::<QString>::from(&qt::file_type_details(&QString::from(name)))
                        .get(3)
                        .map(|text| text.to_string())
                        .unwrap_or_default();
                if !described.is_empty() {
                    return described;
                }
                match name.rfind('.') {
                    Some(dot) if dot > 0 && dot + 1 < name.len() => {
                        self.unknown.replace("%1", &name[dot + 1..].to_uppercase())
                    }
                    _ if kind == Kind::Link => self.link.clone(),
                    _ => self.file.clone(),
                }
            })
            .collect()
    }
}

pub struct FileListModelRust {
    listing: QString,
    locale_name: QString,
    sort_column: i32,
    ascending: bool,
    name_sort: i32,
    folder_sort: i32,
    owner_names: bool,
    parent_row: bool,
    filter_text: QString,
    filtering: bool,
    count: i32,
    sorting: bool,
    rows_version: i32,
    type_labels: QStringList,
    /// The rows from `set_rows`.
    supplied: Arc<Listing>,
    /// The rows on screen, all of them in sorted order, and those the filter shows.
    shown: Arc<Listing>,
    sorted_valid: bool,
    sorted: Arc<Vec<u32>>,
    latest: Arc<std::sync::atomic::AtomicU64>,
    viewport: Arc<std::sync::atomic::AtomicU64>,
    inverse: Vec<i32>,
    order: Vec<u32>,
    /// Incremented per sort request; older results are dropped.
    generation: u64,
    worker: Option<Latest<Job>>,
}

impl Default for FileListModelRust {
    fn default() -> Self {
        let empty = Arc::new(Listing::empty(0));
        Self {
            listing: QString::default(),
            locale_name: QString::default(),
            sort_column: 0,
            ascending: true,
            name_sort: 0,
            folder_sort: 0,
            owner_names: true,
            parent_row: false,
            filter_text: QString::default(),
            filtering: false,
            count: 0,
            sorting: false,
            rows_version: 0,
            type_labels: QStringList::default(),
            supplied: empty.clone(),
            shown: empty,
            sorted_valid: false,
            sorted: Default::default(),
            latest: Default::default(),
            viewport: Default::default(),
            inverse: vec![],
            order: Vec::new(),
            generation: 0,
            worker: None,
        }
    }
}

impl cxx_qt::Initialize for qobject::FileListModel {
    fn initialize(mut self: Pin<&mut Self>) {
        // Any change to the rows or the ordering re-sorts. Each connection lives as long as the model.
        self.as_mut()
            .on_listing_changed(|model| model.refresh())
            .release();
        self.as_mut()
            .on_locale_name_changed(|model| model.refresh())
            .release();
        self.as_mut()
            .on_sort_column_changed(|model| model.refresh())
            .release();
        self.as_mut()
            .on_ascending_changed(|model| model.refresh())
            .release();
        self.as_mut()
            .on_name_sort_changed(|model| model.refresh())
            .release();
        self.as_mut()
            .on_folder_sort_changed(|model| model.refresh())
            .release();
        self.as_mut()
            .on_owner_names_changed(|model| model.refresh())
            .release();
        // These change which rows show, not their order.
        self.as_mut()
            .on_parent_row_changed(|model| model.reshow())
            .release();
        self.as_mut()
            .on_filter_text_changed(|model| model.reshow())
            .release();
    }
}

impl FileListModelRust {
    fn spec(&self) -> SortSpec {
        SortSpec {
            column: match self.sort_column {
                1 => Column::Size,
                2 => Column::Type,
                3 => Column::Modified,
                4 => Column::Permissions,
                5 if self.owner_names => Column::OwnerNames,
                5 => Column::Owner,
                _ => Column::Name,
            },
            ascending: self.ascending,
            names: match self.name_sort {
                1 => NameOrder::CaseSensitive,
                2 => NameOrder::Natural,
                _ => NameOrder::CaseInsensitive,
            },
            folders: match self.folder_sort {
                1 => Folders::AlwaysFirst,
                2 => Folders::Mixed,
                _ => Folders::First,
            },
        }
    }

    /// The newest rows: the browser's listing, or those from `set_rows`.
    fn source(&self) -> Arc<Listing> {
        if self.listing.is_empty() {
            return self.supplied.clone();
        }
        // A key whose browser has moved on shows nothing until the next key arrives.
        lookup(&self.listing.to_string()).unwrap_or_else(|| Arc::new(Listing::empty(0)))
    }

    fn offset(&self) -> usize {
        usize::from(self.parent_row)
    }

    /// The listing index shown at `row`, or None for ".." and rows out of range.
    fn source_index(&self, row: i32) -> Option<usize> {
        let row = usize::try_from(row).ok()?.checked_sub(self.offset())?;
        self.order.get(row).map(|&index| index as usize)
    }
}

/// Selects whole `rows` in `selection` with one change.
///
/// # Safety
///
/// `selection` is null or a live selection model, as QML passes it.
pub unsafe fn select_rows(
    selection: *mut qobject::QItemSelectionModel,
    rows: &QList<i32>,
    clear: bool,
) {
    if let Some(selection) = unsafe { selection.as_mut() } {
        qobject::select_rows_in(unsafe { Pin::new_unchecked(selection) }, rows, clear);
    }
}

impl qobject::FileListModel {
    fn data(&self, index: &QModelIndex, role: i32) -> QVariant {
        let row = index.row();
        if role != ENTRY_ROLE {
            return QVariant::default();
        }
        self.entry(row)
    }

    fn row_count(&self, parent: &QModelIndex) -> i32 {
        if parent.is_valid() { 0 } else { *self.count() }
    }

    fn column_count(&self, parent: &QModelIndex) -> i32 {
        if parent.is_valid() { 0 } else { 6 }
    }

    fn flags(&self, index: &QModelIndex) -> ItemFlags {
        if !index.is_valid() {
            return ItemFlags::from(ItemFlag::NoItemFlags);
        }
        ItemFlag::ItemIsSelectable | ItemFlag::ItemIsEnabled | ItemFlag::ItemIsEditable
    }

    fn role_names(&self) -> QHash<QHashPair_i32_QByteArray> {
        let mut roles = QHash::<QHashPair_i32_QByteArray>::default();
        roles.insert(ENTRY_ROLE, QByteArray::from("entry"));
        roles
    }

    fn entry(&self, row: i32) -> QVariant {
        let state = self.rust();
        if state.parent_row && row == 0 {
            return parent_entry();
        }
        match state.source_index(row) {
            Some(index) => state.shown.entry(index),
            None => QVariant::default(),
        }
    }

    fn listing_entry(&self, index: i32) -> QVariant {
        let listing = &self.rust().shown;
        match usize::try_from(index) {
            Ok(index) if index < listing.len() => listing.entry(index),
            _ => QVariant::default(),
        }
    }

    fn listing_count(&self) -> i32 {
        self.rust().shown.len() as i32
    }

    fn row_of(&self, id: &QString) -> i32 {
        let state = self.rust();
        let Some(index) = state.shown.index_of(&id.to_string()) else {
            return -1;
        };
        match state.inverse.get(index) {
            Some(&row) if row >= 0 => row + state.offset() as i32,
            _ => -1,
        }
    }

    fn row_named(&self, name: &QString) -> i32 {
        let state = self.rust();
        let name = name.to_string();
        state
            .order
            .iter()
            .position(|&index| state.shown.sort_rows[index as usize].name == name)
            .map_or(-1, |position| (position + state.offset()) as i32)
    }

    fn row_with_prefix(&self, prefix: &QString, from: i32) -> i32 {
        let state = self.rust();
        let prefix = folded(&prefix.to_string());
        let len = state.order.len();
        if prefix.is_empty() || len == 0 {
            return -1;
        }
        let offset = state.offset();
        let start = usize::try_from(from).map_or(0, |from| from.saturating_sub(offset));
        let start = if start >= len { 0 } else { start };
        (0..len)
            .map(|step| (start + step) % len)
            .find(|&position| {
                let index = state.order[position] as usize;
                starts_with_folded(&state.shown.sort_rows[index].name, &prefix)
            })
            .map_or(-1, |position| (position + offset) as i32)
    }

    fn has_name(&self, name: &QString) -> bool {
        let name = name.to_string();
        let listing = self.rust().source();
        let mut rows = listing.sort_rows.iter().enumerate();
        rows.any(|(index, row)| row.name == name && !listing.is_deleted(index))
    }

    unsafe fn select_rows(
        &self,
        selection: *mut qobject::QItemSelectionModel,
        rows: &QList<i32>,
        clear: bool,
    ) {
        // SAFETY: the caller's.
        unsafe { select_rows(selection, rows, clear) }
    }

    fn summary(&self, rows: &QList<i32>) -> QVariant {
        let state = self.rust();
        let listing = &state.shown;
        let (mut files, mut folders, mut bytes) = (0i32, 0i32, 0u128);
        let mut count = |index: usize| {
            let row = &listing.sort_rows[index];
            if row.folder {
                folders += 1;
            } else {
                files += 1;
                bytes += u128::from(row.size.unwrap_or(0));
            }
        };
        if rows.is_empty() {
            state.order.iter().for_each(|&index| count(index as usize));
        } else {
            rows.iter()
                .filter_map(|&row| state.source_index(row))
                .for_each(&mut count);
        }
        let mut map = QMap::<QMapPair_QString_QVariant>::default();
        map.insert(QString::from("files"), QVariant::from(&files));
        map.insert(QString::from("folders"), QVariant::from(&folders));
        map.insert(
            QString::from("bytes"),
            QVariant::from(&QString::from(bytes.to_string())),
        );
        QVariant::from(&map)
    }

    fn type_inputs(&self) -> QList<QVariant> {
        let listing = self.rust().source();
        let mut list = QList::<QVariant>::default();
        list.reserve(listing.len() as isize);
        for index in 0..listing.len() {
            let mut map = QMap::<QMapPair_QString_QVariant>::default();
            map.insert(
                QString::from("name"),
                QVariant::from(&QString::from(&listing.sort_rows[index].name)),
            );
            map.insert(
                QString::from("kind"),
                QVariant::from(&QString::from(listing.kinds[index].as_str())),
            );
            map.insert(
                QString::from("linkToDirectory"),
                QVariant::from(&listing.links_to_directories[index]),
            );
            list.append(QVariant::from(&map));
        }
        list
    }

    fn set_types(self: Pin<&mut Self>, types: &QStringList) {
        let state = self.rust();
        let listing = state.source();
        let types: Vec<String> = types.iter().map(|text| text.to_string()).collect();
        if types.len() != listing.len() {
            return;
        }
        let locale = state.locale_name.to_string();
        let collation = LocaleCollation::for_locale(&locale);
        listing
            .keys(&locale)
            .set_types(&*collation as &dyn Collation, &types);
        self.refresh();
    }

    fn set_rows(mut self: Pin<&mut Self>, rows: &QList<QVariant>) {
        self.as_mut().rust_mut().supplied = Arc::new(Listing::from_maps(rows));
        if self.listing().is_empty() {
            self.refresh();
        }
    }

    /// Count only visible folders. Scrolling invalidates pending requests.
    fn count_visible(self: Pin<&mut Self>, first: i32, last: i32) {
        use std::sync::atomic::Ordering;
        let state = self.rust();
        let token = state.viewport.clone();
        let generation = token.fetch_add(1, Ordering::Relaxed) + 1;
        let listing = state.shown.clone();
        if !listing.has_counts() {
            return;
        }
        let indices = (first.max(0)..=last.min(state.count - 1))
            .filter_map(|row| state.source_index(row))
            .filter(|&i| listing.needs_count(i))
            .collect::<Vec<_>>();
        if indices.is_empty() {
            return;
        }
        let Ok(runtime) = crate::runtime() else {
            return;
        };
        let thread = self.qt_thread();
        static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        runtime.spawn(async move {
            let Ok(permit) = LIMIT.acquire().await else {
                return;
            };
            let stale = move || token.load(Ordering::Relaxed) != generation;
            if stale() {
                return;
            }
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                for index in indices {
                    if stale() {
                        return;
                    }
                    listing.count_folder(index, &stale);
                }
                if !stale() {
                    let _ = thread.queue(|model| model.counts_ready());
                }
            });
        });
    }
    fn refresh(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().sorted_valid = false;
        self.reorder(false)
    }
    fn reorder(mut self: Pin<&mut Self>, reuse: bool) {
        let state = self.rust();
        let listing = state.source();
        let spec = state.spec();
        let locale = state.locale_name.to_string();
        let keys = listing.keys(&locale);
        // A large listing works out its Filetype column on the sort thread when it can.
        let type_labels = (listing.len() > SYNCHRONOUS_ROWS && keys.needs_types(&spec))
            .then(|| TypeLabels::from_list(&state.type_labels))
            .flatten();
        if type_labels.is_none() && keys.needs_types(&spec) {
            // The handler answers with set_types, which sorts again.
            self.as_mut().types_needed();
            if !keys.needs_types(&spec) {
                return;
            }
        }
        let collation = LocaleCollation::for_locale(&locale);
        self.as_mut().rust_mut().generation += 1;
        let state = self.rust();
        state
            .latest
            .store(state.generation, std::sync::atomic::Ordering::Relaxed);
        let filter = NameFilter::new(&state.filter_text.to_string());
        let sorted = state.reusable_order(&listing, reuse);
        if listing.len() <= SYNCHRONOUS_ROWS
            && !(matches!(spec.column, Column::Size) && listing.has_counts())
        {
            let sorted = sorted.unwrap_or_else(|| {
                Arc::new(sorting::sort(&listing.sort_rows, &keys, &*collation, &spec))
            });
            let visible = visible_rows(&listing, &sorted, filter.as_ref(), || false).unwrap();
            self.as_mut().set_sorting(false);
            self.show(listing, sorted, visible, filter.is_some());
            return;
        }
        let job = Job {
            filter,
            sorted,
            latest: self.rust().latest.clone(),
            generation: self.rust().generation,
            listing,
            keys,
            collation,
            spec,
            type_labels,
            thread: self.qt_thread(),
        };
        self.as_mut().set_sorting(true);
        if let Some(job) = submit_sort(&mut self.as_mut().rust_mut().worker, job, spawn_worker) {
            // Thread creation and disconnected workers both fall back to local sorting.
            job.prepare_types();
            let Some((sorted, visible)) = job.compute() else {
                return;
            };
            self.as_mut().set_sorting(false);
            self.show(job.listing, sorted, visible, job.filter.is_some());
        }
    }
    fn reshow(self: Pin<&mut Self>) {
        self.reorder(true)
    }
    fn show(
        mut self: Pin<&mut Self>,
        listing: Arc<Listing>,
        sorted: Arc<Vec<u32>>,
        mut visible: VisibleRows,
        filtered: bool,
    ) {
        let deleted = |index: &u32| listing.is_deleted(*index as usize);
        if visible.order.iter().any(deleted) {
            // Deleted while the worker sorted.
            visible = visible_rows(&listing, &visible.order, None, || false).unwrap();
        }
        self.as_mut().set_filtering(filtered);
        self.as_mut().begin_reset_model();
        let new_rows = !Arc::ptr_eq(&self.rust().shown, &listing);
        let mut state = self.as_mut().rust_mut();
        let previous = std::mem::replace(&mut state.shown, listing);
        // Freeing a large listing and its keys takes tens of milliseconds; keep it off the GUI thread.
        if should_release_off_thread(new_rows, previous.len())
            && let Ok(runtime) = crate::runtime()
        {
            runtime.spawn_blocking(move || drop(previous));
        }
        state.sorted_valid = true;
        state.sorted = sorted;
        state.order = visible.order;
        state.inverse = visible.inverse;
        let count = (state.order.len() + state.offset()) as i32;
        self.as_mut().set_count(count);
        if new_rows {
            let version = self.rust().rows_version.wrapping_add(1);
            self.as_mut().set_rows_version(version);
        }
        self.as_mut().end_reset_model();
        self.ordered();
    }

    fn trim_deleted(mut self: Pin<&mut Self>) {
        let state = self.rust();
        let listing = state.shown.clone();
        let offset = state.offset();
        let mut end = state.order.len();
        let before = end;
        // From the bottom, so the rows above keep their numbers, and neighbours together.
        while end > 0 {
            let order = &self.rust().order;
            let kept = order[..end]
                .iter()
                .rposition(|&index| !listing.is_deleted(index as usize))
                .map_or(0, |row| row + 1);
            if kept == end {
                end -= 1;
                continue;
            }
            let (first, last) = ((kept + offset) as i32, (end - 1 + offset) as i32);
            self.as_mut()
                .begin_remove_rows(&QModelIndex::default(), first, last);
            let mut state = self.as_mut().rust_mut();
            state.order.drain(kept..end);
            state.count -= (end - kept) as i32;
            self.as_mut().end_remove_rows();
            end = kept;
        }
        let state = self.rust();
        if state.order.len() == before {
            return;
        }
        let mut inverse = vec![-1; listing.len()];
        for (row, &index) in state.order.iter().enumerate() {
            inverse[index as usize] = row as i32;
        }
        self.as_mut().rust_mut().inverse = inverse;
        self.as_mut().count_changed();
        self.trimmed();
    }
}

struct VisibleRows {
    order: Vec<u32>,
    inverse: Vec<i32>,
}
fn visible_rows(
    listing: &Listing,
    sorted: &[u32],
    filter: Option<&NameFilter>,
    stale: impl Fn() -> bool,
) -> Option<VisibleRows> {
    let mut order = Vec::with_capacity(sorted.len());
    let mut inverse = vec![-1; listing.len()];
    let mut buffer = Vec::new();
    for (position, &index) in sorted.iter().enumerate() {
        if position % 256 == 0 && stale() {
            return None;
        }
        if !listing.is_deleted(index as usize)
            && filter.is_none_or(|filter| {
                filter.matches_buffered(&listing.sort_rows[index as usize].name, &mut buffer)
            })
        {
            inverse[index as usize] = order.len() as i32;
            order.push(index);
        }
    }
    Some(VisibleRows { order, inverse })
}
impl Job {
    fn stale(&self) -> bool {
        self.latest.load(std::sync::atomic::Ordering::Relaxed) != self.generation
    }
    fn compute(&self) -> Option<(Arc<Vec<u32>>, VisibleRows)> {
        let stale = || self.stale();
        if stale() {
            return None;
        }
        let mut counted;
        let rows = if self.sorted.is_none()
            && matches!(self.spec.column, Column::Size)
            && self.listing.has_counts()
        {
            counted = self.listing.sort_rows.clone();
            for (index, row) in counted.iter_mut().enumerate().filter(|(_, r)| r.folder) {
                if stale() {
                    return None;
                }
                row.items = self.listing.count_folder(index, stale);
            }
            &counted
        } else {
            &self.listing.sort_rows
        };
        let sorted = self.sorted.clone().unwrap_or_else(|| {
            Arc::new(sorting::sort(
                rows,
                &self.keys,
                &*self.collation,
                &self.spec,
            ))
        });
        let visible = visible_rows(&self.listing, &sorted, self.filter.as_ref(), stale)?;
        Some((sorted, visible))
    }
    /// Supplies the Filetype column to the sort keys, if this sort needs it.
    fn prepare_types(&self) {
        if let Some(labels) = &self.type_labels
            && self.keys.needs_types(&self.spec)
        {
            let types = labels.texts(&self.listing);
            self.keys
                .set_types(&*self.collation as &dyn Collation, &types);
        }
    }
}

fn parent_entry() -> QVariant {
    let mut map = QMap::<QMapPair_QString_QVariant>::default();
    for (key, value) in [
        ("entryId", ""),
        ("name", ".."),
        ("kind", ""),
        ("bytes", ""),
        ("modified", ""),
        ("permissions", ""),
        ("owner", ""),
        ("ownerNames", ""),
    ] {
        map.insert(QString::from(key), QVariant::from(&QString::from(value)));
    }
    QVariant::from(&map)
}

/// `text` in lower case, a character at a time, for case-insensitive prefix matching.
fn folded(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

fn starts_with_folded(name: &str, prefix: &[char]) -> bool {
    let mut name = name.chars().flat_map(char::to_lowercase);
    prefix.iter().all(|&c| name.next() == Some(c))
}

#[test]
fn prefix_matching_ignores_case() {
    assert!(starts_with_folded("Hello.txt", &folded("hEL")));
    assert!(starts_with_folded("Ärger", &folded("ä")));
    assert!(!starts_with_folded("he", &folded("hel")));
    assert!(!starts_with_folded("archive", &folded("h")));
}

fn should_release_off_thread(replaced: bool, len: usize) -> bool {
    replaced && len > SYNCHRONOUS_ROWS
}
impl FileListModelRust {
    fn reusable_order(&self, listing: &Arc<Listing>, reuse: bool) -> Option<Arc<Vec<u32>>> {
        (reuse && self.sorted_valid && Arc::ptr_eq(listing, &self.shown))
            .then(|| self.sorted.clone())
    }
}
#[test]
fn filters_do_not_schedule_listing_destruction() {
    assert!(!should_release_off_thread(false, SYNCHRONOUS_ROWS + 1));
    assert!(should_release_off_thread(true, SYNCHRONOUS_ROWS + 1));
}
#[test]
fn in_flight_filter_reuses_order_but_sort_change_invalidates_it() {
    let mut model = FileListModelRust {
        sorting: true,
        sorted_valid: true,
        ..Default::default()
    };
    assert!(Arc::ptr_eq(
        &model.reusable_order(&model.shown, true).unwrap(),
        &model.sorted
    ));
    assert!(
        model
            .reusable_order(&Arc::new(Listing::empty(42)), true)
            .is_none()
    );
    model.sorted_valid = false;
    assert!(model.reusable_order(&model.shown, true).is_none());
}
