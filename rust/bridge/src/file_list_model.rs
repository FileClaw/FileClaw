//! The file list's table model. Rows stay in the shared `Listing`; the model only keeps the
//! display order, so sorting replaces an index vector instead of rebuilding QML objects.
//! Large listings sort on a worker thread and the newest request wins.
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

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
        #[qproperty(bool, filter_case_sensitive, cxx_name = "filterCaseSensitive")]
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

        /// The order changed or new rows arrived; rows now mean different entries.
        #[qsignal]
        fn ordered(self: Pin<&mut FileListModel>);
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
    filter_case_sensitive: bool,
    filtering: bool,
    count: i32,
    sorting: bool,
    rows_version: i32,
    type_labels: QStringList,
    /// The rows from `set_rows`.
    supplied: Arc<Listing>,
    /// The rows on screen, all of them in sorted order, and those the filter shows.
    shown: Arc<Listing>,
    sorted: Vec<u32>,
    order: Vec<u32>,
    /// Incremented per sort request; older results are dropped.
    generation: u64,
    worker: Option<Sender<Job>>,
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
            filter_case_sensitive: false,
            filtering: false,
            count: 0,
            sorting: false,
            rows_version: 0,
            type_labels: QStringList::default(),
            supplied: empty.clone(),
            shown: empty,
            sorted: Vec::new(),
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
        self.as_mut()
            .on_filter_case_sensitive_changed(|model| model.reshow())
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
        state
            .order
            .iter()
            .position(|&candidate| candidate as usize == index)
            .map_or(-1, |position| (position + state.offset()) as i32)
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

    fn has_name(&self, name: &QString) -> bool {
        let name = name.to_string();
        self.rust()
            .source()
            .sort_rows
            .iter()
            .any(|row| row.name == name)
    }

    unsafe fn select_rows(
        &self,
        selection: *mut qobject::QItemSelectionModel,
        rows: &QList<i32>,
        clear: bool,
    ) {
        // SAFETY: QML passes a live selection model or null.
        if let Some(selection) = unsafe { selection.as_mut() } {
            qobject::select_rows_in(unsafe { Pin::new_unchecked(selection) }, rows, clear);
        }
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

    /// Sort the newest rows by the current settings, now or in the background.
    fn refresh(mut self: Pin<&mut Self>) {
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
        if listing.len() <= SYNCHRONOUS_ROWS {
            let order = sorting::sort(&listing.sort_rows, &keys, &*collation, &spec);
            self.as_mut().set_sorting(false);
            self.show(listing, order);
            return;
        }
        let job = Job {
            generation: self.rust().generation,
            listing,
            keys,
            collation,
            spec,
            type_labels,
            thread: self.qt_thread(),
        };
        self.as_mut().set_sorting(true);
        let worker = self
            .as_mut()
            .rust_mut()
            .worker
            .get_or_insert_with(spawn_worker)
            .clone();
        if let Err(error) = worker.send(job) {
            // The worker is gone; sort here rather than show nothing.
            let job = error.0;
            job.prepare_types();
            let order = sorting::sort(
                &job.listing.sort_rows,
                &job.keys,
                &*job.collation,
                &job.spec,
            );
            self.as_mut().rust_mut().worker = None;
            self.as_mut().set_sorting(false);
            self.show(job.listing, order);
        }
    }

    /// Show the current rows again, after a change to ".." or the filter.
    fn reshow(mut self: Pin<&mut Self>) {
        let (listing, sorted) = (self.rust().shown.clone(), self.rust().sorted.clone());
        self.as_mut().show(listing, sorted);
    }

    fn show(mut self: Pin<&mut Self>, listing: Arc<Listing>, sorted: Vec<u32>) {
        let filter = NameFilter::new(
            &self.rust().filter_text.to_string(),
            self.rust().filter_case_sensitive,
        );
        let order = match &filter {
            Some(filter) => sorted
                .iter()
                .copied()
                .filter(|&index| filter.matches(&listing.sort_rows[index as usize].name))
                .collect(),
            None => sorted.clone(),
        };
        self.as_mut().set_filtering(filter.is_some());
        self.as_mut().begin_reset_model();
        let new_rows = !Arc::ptr_eq(&self.rust().shown, &listing);
        let mut state = self.as_mut().rust_mut();
        let previous = std::mem::replace(&mut state.shown, listing);
        // Freeing a large listing and its keys takes tens of milliseconds; keep it off the GUI thread.
        if previous.len() > SYNCHRONOUS_ROWS {
            let _ = std::thread::Builder::new()
                .name("file list free".into())
                .spawn(move || drop(previous));
        }
        state.sorted = sorted;
        state.order = order;
        let count = (state.order.len() + state.offset()) as i32;
        self.as_mut().set_count(count);
        if new_rows {
            let version = self.rust().rows_version.wrapping_add(1);
            self.as_mut().set_rows_version(version);
        }
        self.as_mut().end_reset_model();
        self.ordered();
    }
}

impl Job {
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

fn spawn_worker() -> Sender<Job> {
    let (sender, receiver) = channel::<Job>();
    std::thread::Builder::new()
        .name("file list sort".into())
        .spawn(move || {
            while let Ok(mut job) = receiver.recv() {
                // Skip requests that a newer one has already replaced.
                while let Ok(newer) = receiver.try_recv() {
                    job = newer;
                }
                job.prepare_types();
                let order = sorting::sort(
                    &job.listing.sort_rows,
                    &job.keys,
                    &*job.collation,
                    &job.spec,
                );
                let (generation, listing) = (job.generation, job.listing);
                let _ = job.thread.queue(move |mut model| {
                    if model.rust().generation != generation {
                        return;
                    }
                    model.as_mut().set_sorting(false);
                    model.show(listing, order);
                });
            }
        })
        .expect("start the file list sort thread");
    sender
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
