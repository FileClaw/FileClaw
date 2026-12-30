pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtQml.Models
import org.kde.kirigami as Kirigami
import FileClaw.Bridge
import "SizeFormat.js" as SizeFormat
import "DateFormat.js" as DateFormat

ColumnLayout {
    id: fileList
    readonly property alias listZoom: zoom
    property alias zoomLevel: zoom.level

    // The key a browser published its listing under. Rows sort in Rust, off the GUI thread
    // for large folders.
    property string listing: ""
    // Rows as JavaScript objects, used when there is no listing (tests and previews).
    property var rows: []
    // Changes when a running delete took entries off the listing. Their rows leave at once,
    // and the rows still to go stay selected.
    property int deletions: 0
    onDeletionsChanged: listModel.trimDeleted()
    required property string revision
    required property bool available
    required property bool working
    required property bool remote
    required property bool canTransfer
    // Settings → Interface can turn off dragging files out of and dropping files onto the list.
    property bool dragEnabled: true
    // Settings → Interface can let a tall icon fill its row instead of padding it.
    property bool compactRows: false
    onCompactRowsChanged: Qt.callLater(table.forceLayout)
    // name => the desktop theme's icon name for that file type; null for a generic file icon.
    property var iconForFile: null
    // name => the desktop's description of that file type, or "" when unknown; null for none.
    property var typeForFile: null
    // True when typeForFile gives the desktop's descriptions, as DesktopServices.fileType
    // does: large folders then work out the Filetype column on the sort thread.
    property bool desktopTypes: false
    readonly property bool dragging: dragItem.Drag.active
    // Quick Search, in a bar above the status line: only entries whose names contain the
    // text, or match it when it has * or ? wildcards, are shown.
    readonly property string filterText: quickSearch.visible ? quickSearch.text : ""
    readonly property bool filtered: listModel.filtering
    readonly property bool searchFocused: quickSearch.fieldFocused
    readonly property alias quickSearch: quickSearch
    // Expands Quick Search to the folders below; null where there is no such search.
    property alias fullSearch: quickSearch.fullSearch
    function openSearch(text) {
        quickSearch.visible = true;
        if (text) quickSearch.text = text;
        quickSearch.activate();
    }
    function closeSearch() {
        const focused = quickSearch.fieldFocused;
        quickSearch.visible = false;
        quickSearch.clear();
        if (focused) focusList();
    }

    property var dropPath: null
    readonly property alias dragIds: dragItem.ids
    signal droppedEntries(var ids, string source, string target)
    signal dropFailed(string message)
    // Select and scroll to an entry once its listing is sorted and in the table.
    function revealEntry(entryId) {
        pendingReveal = { entryId: entryId };
        Qt.callLater(finishReveal);
    }

    // Select and scroll to a folder by name once the current listing has reached the table.
    function revealFolder(name) {
        pendingReveal = { folder: name };
        Qt.callLater(finishReveal);
    }

    property var pendingReveal: null
    function finishReveal() {
        // A background sort finishes with ordered(), which calls this again.
        if (!pendingReveal || listModel.sorting) return;
        const wanted = pendingReveal;
        pendingReveal = null;
        const row = wanted.entryId !== undefined ? listModel.rowOf(wanted.entryId) : listModel.rowNamed(wanted.folder);
        if (row < 0) return;
        table.forceLayout();
        restoreSelection([listModel.entry(row).entryId]);
        table.positionViewAtCell(Qt.point(header.order.indexOf(0), row), TableView.Contain);
    }

    // Keep the rows in view where they are when a newer listing of this folder replaces them.
    // Call it right before that.
    function holdPlace() {
        const row = table.topRow;
        const cell = row > 0 ? table.itemAtCell(Qt.point(table.leftColumn, row)) : null;
        pendingPlace = cell ? { name: listModel.entry(row).name, offset: table.contentY - cell.y } : null;
    }

    property var pendingPlace: null
    function finishPlace() {
        if (!pendingPlace || listModel.sorting) return;
        const place = pendingPlace;
        pendingPlace = null;
        const row = listModel.rowNamed(place.name);
        if (row < 0) return;
        table.forceLayout();
        // At once: sliding there would show the rows moving, and could be cut short.
        table.animate = false;
        table.positionViewAtRow(row, TableView.AlignTop, place.offset);
        table.forceLayout();
        table.animate = true;
    }

    property var pendingSelection: null
    function restoreSelection(ids) {
        if (sorting) {
            pendingSelection = { listing: listing, ids: ids };
            return;
        }
        pendingSelection = null;
        selection.clear();
        anchorRow = -1;
        const rows = ids.map(id => listModel.rowOf(id)).filter(row => row >= 0).sort((a, b) => a - b);
        if (!rows.length) return;
        anchorRow = rows[0];
        selection.setCurrentIndex(table.model.index(anchorRow, 0), ItemSelectionModel.NoUpdate);
        selectRows(rows, ItemSelectionModel.Select);
    }

    // Selects whole `rows` with one selection change. Each change re-evaluates `selectedRows`,
    // `selected` and `summary`, and Qt merges row-by-row selections in quadratic time.
    function selectRows(rows, command) {
        listModel.selectRows(selection, rows, command === ItemSelectionModel.ClearAndSelect);
    }

    // Every row except "..".
    function selectAll() {
        const first = listModel.parentRow ? 1 : 0;
        if (listModel.count <= first) return;
        selectRows(Array.from({ length: listModel.count - first }, (_, offset) => first + offset),
                   ItemSelectionModel.ClearAndSelect);
        anchorRow = first;
    }

    // The entries in display order. For tests: this builds every row.
    function orderedEntries() {
        return Array.from({ length: listModel.count }, (_, row) => listModel.entry(row));
    }

    signal openEntry(string entryId)
    signal linkEditBlocked()
    signal previewLink(string entryId)
    signal openLink(string entryId, int fileAction, int folderAction)
    signal createDirectory(string revision, string name)
    signal createFile(string revision, string name)
    signal renameEntry(string entryId, string name)
    signal deleteEntries(var entryIds)
    // ids => the chmod text for the permissions those entries share. They are the entries
    // the next changePermissions is about.
    property var choosePermissions: null
    signal changePermissions(string mode, bool recurse, bool files, bool folders)
    // Refresh, as F5 does.
    signal refreshRequested()
    signal transferEntries(var entryIds, bool start)
    // View/Edit on selected files.
    signal editEntries(var entryIds)

    required property bool atRoot
    signal parentRequested()
    readonly property var columns: [qsTr("Filename"), qsTr("Filesize"), qsTr("Filetype"),
                                    qsTr("Last modified"), qsTr("Permissions"), qsTr("Owner/Group")]
    readonly property int columnCount: remote ? 6 : 4
    // Only presentation uses the target type. File operations still see the link.
    function displaysAsFolder(entry) {
        return entry?.kind === "Folder" || entry?.linkToDirectory === true;
    }

    readonly property string summary: {
        if (!available) return remote ? qsTr("Not connected.") : "";
        const totals = (orderVersion, listModel.summary(selectedRows));
        const files = totals.files, folders = totals.folders, bytes = totals.bytes;
        const counts = [];
        if (files) counts.push(files === 1 ? qsTr("1 file") : qsTr("%1 files").arg(files));
        if (folders) counts.push(folders === 1 ? qsTr("1 directory") : qsTr("%1 directories").arg(folders));
        const count = counts.join(qsTr(" and "));
        const description = selectedRows.length ? qsTr("Selected %1").arg(count) : count;
        const text = files ? qsTr("%1. Total size: %2").arg(description).arg(SizeFormat.format(bytes, sizeFormat, Qt.locale(), true))
                           : description;
        if (listModel.filtering && !selectedRows.length)
            //: The status line while Quick Search hides some entries.
            return text ? qsTr("%1 (filtered)").arg(text) : qsTr("No entries match the Quick Search");
        return text || qsTr("Empty directory");
    }
    readonly property bool dialogOpen: deleteDialog.visible || folderDialog.visible
                                       || permissionsDialog?.visible === true
    readonly property bool canEdit: available && !working && !sorting
    // Double-click on a file: 0 transfer, 1 add to queue, 2 nothing.
    property int fileActivation: 0
    // Double-click on a folder: 0 enter, 1 transfer, 2 add to queue, 3 nothing.
    property int folderActivation: 0
    // Settings → Interface → Filesize format.
    property var sizeFormat: ({ mode: 0, thousandsSeparator: true, decimals: 1 })
    // Settings → Interface → Date/time format.
    property var dateFormat: ({ dateMode: 0, dateCustom: "", timeMode: 0, timeCustom: "" })
    // Folders: 0 first, reversed with the sort order; 1 always on top; 2 sorted among files.
    property int folderSort: 0
    // Names: 0 case insensitive, 1 case sensitive, 2 natural (numbers by value).
    property int nameSort: 0
    // Previous profiles store Type as 1 and Size as 2.
    property int sortKey: 0
    readonly property int sortColumn: translateColumn(sortKey)
    function translateColumn(column) {
        return column === 1 ? 2 : column === 2 ? 1 : column;
    }
    property bool ascending: true
    property int typeWidth: 0
    property int sizeWidth: 0
    property alias hiddenColumns: header.hiddenColumns
    property alias columnLayout: header.savedLayout
    // Remote lists only: names in the Owner/Group column, or numeric IDs when false.
    property bool ownerNames: true
    readonly property var fields: ["name", "bytes", "typeName", "modified", "permissions", ownerNames ? "ownerNames" : "owner"]

    // The Filetype column: "Matroska video", "XYZ-file" for an unknown
    // extension, "File" with none.
    function typeName(row) {
        // Links to folders read as folders; the icon's arrow marks them as links.
        if (displaysAsFolder(row)) return typeLabels[0];
        const described = typeForFile ? typeForFile(row.name) : "";
        if (described) return described;
        const dot = row.name.lastIndexOf(".");
        if (dot > 0 && dot < row.name.length - 1)
            return typeLabels[3].arg(row.name.slice(dot + 1).toUpperCase());
        return row.kind === "Link" ? typeLabels[1] : typeLabels[2];
    }
    // Folder, link, file and unknown extension, in the order FileListModel.typeLabels takes.
    readonly property var typeLabels: [qsTr("Folder"), qsTr("Link"), qsTr("File"),
        //: The Filetype column for an unknown extension, as in "XYZ-file".
        qsTr("%1-file")]
    property int anchorRow: -1

    function itemCount(count) {
        return count === 1 ? qsTr("1 item") : qsTr("%1 items").arg(count);
    }

    function displayText(row, column) {
        // Descriptions come from the desktop, so only visible rows look them up.
        if (column === 2) return row?.entryId ? typeName(row) : "";
        const value = row?.[fileList.fields[column]] ?? "";
        if (column === 3 && value) return DateFormat.format(value, dateFormat, Qt.locale());
        if (column === 1 && value) return SizeFormat.format(value, sizeFormat, Qt.locale(), false);
        // Local folders and links to them show how many entries they hold.
        if (column === 1 && row?.items) return itemCount(Number(row.items));
        return value;
    }

    onCanEditChanged: if (!canEdit) folderDialog.close()
    // A refresh leaves the permissions dialog open: it is about the entries it opened for.
    onAvailableChanged: if (!available) permissionsDialog?.close()

    // The Rust model and the table, for tests and benchmarks.
    readonly property alias model: listModel
    readonly property alias tableView: table
    // True while a large listing is being ordered in the background.
    readonly property bool sorting: listModel.sorting
    // Bumped whenever rows change meaning, so bindings that read the model re-evaluate.
    property int orderVersion: 0
    property int countVersion: 0
    Timer {
        interval: 60
        id: countVisible
        onTriggered: listModel.count_visible(table.topRow, table.bottomRow)
    }
    Connections {
        target: table
        function onTopRowChanged() { countVisible.restart(); }
        function onBottomRowChanged() { countVisible.restart(); }
    }

    FileListModel {
        id: listModel
        listing: fileList.listing
        localeName: Qt.locale().name
        sortColumn: fileList.sortColumn
        ascending: fileList.ascending
        nameSort: fileList.nameSort
        folderSort: fileList.folderSort
        ownerNames: fileList.ownerNames
        onCountsReady: ++fileList.countVersion
        onTrimmed: {
            fileList.anchorRow = -1;
            ++fileList.orderVersion;
            countVisible.restart();
        }
        filterText: fileList.filterText
        parentRow: fileList.available && !fileList.atRoot
        typeLabels: fileList.desktopTypes ? fileList.typeLabels : []
        onTypesNeeded: setTypes(typeInputs().map(row => fileList.typeName(row)))
        onOrdered: {
            linkPreview.stop();
            renameDelay.stop();
            fileList.typedPrefix = "";
            fileList.anchorRow = -1;
            selection.clear();
            ++fileList.orderVersion;
            countVisible.restart();
            const pending = fileList.pendingSelection;
            fileList.pendingSelection = null;
            if (fileList.pendingPlace) Qt.callLater(fileList.finishPlace);
            if (fileList.pendingReveal) Qt.callLater(fileList.finishReveal);
            else if (pending && pending.listing === fileList.listing)
                fileList.restoreSelection(pending.ids);
        }
    }
    onRowsChanged: if (!listing) listModel.setRows(rows)
    Component.onCompleted: if (!listing) listModel.setRows(rows)

    // Selected rows, leaving out "..". Reading `selectedIndexes` from JavaScript rebuilds the
    // whole list for every element, which takes seconds for a few hundred rows, so this calls
    // `selectedRows()` and reads `hasSelection` to update when the selection changes.
    readonly property var selectedRows: (orderVersion, !selection.hasSelection ? []
        : Array.from(selection.selectedRows(0), index => index.row)
            .filter(row => !(listModel.parentRow && row === 0)).sort((a, b) => a - b))
    readonly property var selected: selectedRows.map(row => listModel.entry(row)).filter(row => row && row.entryId)
    readonly property bool canTransferSelection: !sorting && canTransfer && selected.length > 0
        && selected.every(row => row.kind === "File" || row.kind === "Folder")
    Timer {
        id: renameDelay
        interval: Qt.styleHints.mouseDoubleClickInterval
        property int row
        onTriggered: {
            if (table.activeFocus && table.currentRow === row) renameAction.trigger();
        }
    }

    Timer {
        id: linkPreview
        interval: Qt.styleHints.mouseDoubleClickInterval
        property string entryId
        onTriggered: {
            if (table.activeFocus && fileList.selected.length === 1
                    && fileList.selected[0].entryId === entryId) fileList.previewLink(entryId);
        }
    }

    readonly property bool canCreate: canEdit && !activeEditor && !dialogOpen
    function startNewFolder() {
        startNewEntry(false);
    }

    function startNewFile() {
        startNewEntry(true);
    }

    // Asks for the name of a new folder or empty file in the listed directory.
    function startNewEntry(file) {
        const base = file ? qsTr("New file") : qsTr("New folder");
        let name = base;
        for (let i = 2; listModel.hasName(name); ++i) name = base + " (" + i + ")";
        renameDelay.stop();
        folderDialog.file = file;
        folderDialog.revision = revision;
        folderDialog.initialName = name;
        folderDialog.open();
    }

    // The rename editor that is open, if any.
    property Item activeEditor: null
    function commitEdit() {
        if (activeEditor) activeEditor.finish();
    }

    function editName(entry) {
        renameDelay.stop();
        // Wait for menu dismissal and any new row to reach the table.
        Qt.callLater(() => {
            const row = listModel.rowOf(entry.entryId);
            if (!canEdit || row < 0 || selected[0]?.entryId !== entry.entryId) return;
            const column = header.order.indexOf(0);
            table.forceLayout();
            table.positionViewAtCell(Qt.point(column, row), TableView.Contain);
            table.edit(table.model.index(row, column));
        });
    }

    readonly property bool listFocused: table.activeFocus
    function focusList() {
        table.forceActiveFocus();
        if (table.currentRow < 0 && listModel.count) selectRow(0, Qt.NoModifier);
    }

    // Return always enters folders and transfers files; double-click follows the settings.
    function openRow(index, activation, folderAction) {
        const folder = folderAction ?? folderActivation;
        const row = listModel.entry(index);
        if (!row || !canEdit) return;
        linkPreview.stop();
        if (row.kind === "Link") openLink(row.entryId, activation, folder);
        else activateEntry(row, activation, folder);
    }

    function activateLink(id, isFolder, fileAction, folderAction) {
        // Navigation and copying can follow links. Never pass a resolved link to an editor.
        if (!isFolder && fileAction === 3) {
            linkEditBlocked();
            return;
        }
        activateEntry({entryId: id, kind: isFolder ? "Folder" : "File"}, fileAction, folderAction);
    }

    function activateEntry(row, activation, folder) {
        if (!row.entryId) parentRequested();
        else if (row.kind === "Folder" && folder === 0) openEntry(row.entryId);
        else if (row.kind === "Folder" && canTransfer && (folder === 1 || folder === 2))
            transferEntries([row.entryId], folder === 1);
        else if (row.kind === "File" && activation === 3) editEntries([row.entryId]);
        else if (row.kind === "File" && canTransfer && activation !== 2)
            transferEntries([row.entryId], activation === 0);
    }

    function clearRowSelection() {
        renameDelay.stop();
        anchorRow = -1;
        selection.clear();
        table.forceActiveFocus();
    }

    function selectRow(row, modifiers) {
        if (row < 0 || !canEdit) return;
        const index = table.model.index(row, 0);
        selection.setCurrentIndex(index, ItemSelectionModel.NoUpdate);
        if ((modifiers & Qt.ShiftModifier) && anchorRow >= 0) {
            const first = Math.min(row, anchorRow);
            const range = Array.from({ length: Math.max(row, anchorRow) - first + 1 }, (_, offset) => first + offset);
            selectRows(range, modifiers & Qt.ControlModifier ? ItemSelectionModel.Select : ItemSelectionModel.ClearAndSelect);
        } else {
            const action = modifiers & Qt.ControlModifier ? ItemSelectionModel.Toggle : ItemSelectionModel.ClearAndSelect;
            selection.select(index, action | ItemSelectionModel.Rows);
            anchorRow = row;
        }
        table.forceActiveFocus();
    }

    // Type to jump, as in FileZilla: a character selects the next entry whose name starts with
    // it, wrapping around, so pressing "h" again and again visits every "h" entry. Characters
    // typed within a second of each other build a prefix such as "hel"; one repeated character
    // keeps cycling.
    property string typedPrefix: ""
    Timer {
        id: typeAheadReset
        interval: 1000
        onTriggered: fileList.typedPrefix = ""
    }
    function typeAhead(text) {
        if (!canEdit || !listModel.count) return;
        const prefix = typeAheadReset.running ? typedPrefix + text : text;
        typedPrefix = prefix;
        typeAheadReset.restart();
        const current = table.currentRow;
        const lower = text.toLowerCase();
        const repeated = prefix.toLowerCase().split("").every(c => c === lower);
        // A new or repeated character moves past the current entry; a longer prefix may still match it.
        const row = repeated ? listModel.rowWithPrefix(text, current + 1)
                             : listModel.rowWithPrefix(prefix, Math.max(current, 0));
        if (row < 0) return;
        selectRow(row, Qt.NoModifier);
        table.forceLayout();
        table.positionViewAtCell(Qt.point(header.order.indexOf(0), row), TableView.Contain);
    }

    function showDeleteDialog() {
        const entries = selected;
        deleteDialog.linkCount = entries.filter(row => row.kind === "Link").length;
        deleteDialog.folderCount = entries.filter(row => row.kind === "Folder").length;
        deleteDialog.entryIds = entries.map(row => row.entryId);
        // A name can hold line breaks, but gets one line.
        deleteDialog.entryNames = entries.slice(0, 5).map(row => row.name.replace(/[\n\r\u2028\u2029]/g, " "));
        deleteDialog.open();
    }

    // Built when first opened, as the context menu is.
    property PermissionsDialog permissionsDialog: null
    Component {
        id: permissionsComponent
        PermissionsDialog {
            ready: fileList.canEdit
            onChosen: (mode, recurse, files, folders) => fileList.changePermissions(mode, recurse, files, folders)
            onClosed: fileList.focusList()
        }
    }
    function showPermissionsDialog() {
        const entries = selected;
        const folders = entries.filter(displaysAsFolder).length;
        const mode = choosePermissions(entries.map(row => row.entryId));
        if (!permissionsDialog) permissionsDialog = permissionsComponent.createObject(fileList);
        permissionsDialog.choose(entries.length - folders, folders, entries[0].name, mode);
    }

    spacing: 0

    Controls.Action {
        id: newFolderAction
        text: qsTr("New folder")
        enabled: fileList.canEdit
        onTriggered: fileList.startNewFolder()
    }
    Controls.Action {
        id: newFileAction
        text: qsTr("New file")
        enabled: fileList.canEdit
        onTriggered: fileList.startNewFile()
    }
    Controls.Action {
        id: renameAction
        text: qsTr("Rename")
        enabled: fileList.canEdit && fileList.selected.length === 1
        onTriggered: fileList.editName(fileList.selected[0])
    }
    Controls.Action {
        id: deleteAction
        text: qsTr("Delete")
        enabled: fileList.canEdit && fileList.selected.length > 0
        onTriggered: fileList.showDeleteDialog()
    }
    Controls.Action {
        id: permissionsAction
        text: qsTr("File permissions…")
        enabled: fileList.remote && fileList.canEdit && fileList.selected.length > 0
        onTriggered: fileList.showPermissionsDialog()
    }
    Controls.Action {
        id: transferAction
        text: fileList.remote ? qsTr("Download") : qsTr("Upload")
        enabled: fileList.canTransferSelection
        onTriggered: fileList.transferEntries(fileList.selected.map(row => row.entryId), true)
    }
    Controls.Action {
        id: editAction
        text: qsTr("View/Edit")
        enabled: fileList.canEdit && fileList.selected.length > 0
                 && fileList.selected.every(row => row.kind === "File")
        onTriggered: fileList.editEntries(fileList.selected.map(row => row.entryId))
    }
    Controls.Action {
        id: refreshListAction
        text: qsTr("Refresh")
        icon.name: "view-refresh"
        enabled: fileList.available
        onTriggered: fileList.refreshRequested()
    }
    Controls.Action {
        id: enqueueAction
        text: qsTr("Add to Queue")
        enabled: fileList.canTransferSelection
        onTriggered: fileList.transferEntries(fileList.selected.map(row => row.entryId), false)
    }

    component FileMenuItem: Controls.MenuItem {
        Accessible.onPressAction: {
            if (action.enabled) {
                menu.dismiss();
                action.trigger();
            }
        }
    }

    // The context menu is built when first opened, which keeps it out of startup.
    property Controls.Menu fileMenu: null
    function contextMenu() {
        if (!fileMenu) fileMenu = fileMenuComponent.createObject(table);
        return fileMenu;
    }
    Component {
        id: fileMenuComponent
        Controls.Menu {
            objectName: "fileMenu"
            parent: table
            FileMenuItem { action: transferAction }
            FileMenuItem { action: enqueueAction }
            FileMenuItem { action: editAction }
            Controls.MenuSeparator {}
            FileMenuItem { action: refreshListAction }
            Controls.MenuSeparator {}
            FileMenuItem { action: newFolderAction }
            FileMenuItem { action: newFileAction }
            FileMenuItem { action: renameAction }
            FileMenuItem { action: deleteAction }
            FileMenuItem {
                action: permissionsAction
                // As in FileZilla, only for files on the server.
                visible: fileList.remote
                height: visible ? implicitHeight : 0
            }
        }
    }

    ColumnHeader {
        id: header
        objectName: "columnHeader"
        // Automatic widths measure the listing, so reordering never resizes the columns.
        rowCount: (listModel.rowsVersion, listModel.listingCount())
        rowAt: (listModel.rowsVersion, row => listModel.listingEntry(row))
        cellText: fileList.displayText
        rowFont: zoom.rowFont
        firstColumnIconWidth: zoom.fileIconSize + Kirigami.Units.smallSpacing
        headings: fileList.columns.slice(0, fileList.columnCount)
        defaults: [0, fileList.sizeWidth || 82, fileList.typeWidth || 88, 158, 112, 124]
        minimumFlexible: 140
        onLayoutReset: {
            // Clear widths stored by profiles predating the full column layout.
            fileList.sizeWidth = 0;
            fileList.typeWidth = 0;
        }
        view: table
        numericColumn: 1
        sortColumn: fileList.sortColumn
        ascending: fileList.ascending
        sortLabel: fileList.remote ? qsTr("Sort remote list by %1") : qsTr("Sort local list by %1")
        onSortRequested: column => {
            selection.clear();
            fileList.ascending = fileList.sortColumn === column ? !fileList.ascending : true;
            fileList.sortKey = fileList.translateColumn(column);
        }
        onWidthsChanged: table.forceLayout()
        onOrderChanged: table.forceLayout()
    }

    Item {
        id: dragItem
        // A layout pass must never move the drag hotspot back to the origin.
        parent: table.parent
        width: 1
        height: 1
        property var ids: []
        Drag.source: fileList
        Drag.supportedActions: Qt.CopyAction
        Drag.proposedAction: Qt.CopyAction
    }

    Rectangle {
        Layout.fillWidth: true
        Layout.fillHeight: true
        Kirigami.Theme.colorSet: Kirigami.Theme.View
        Kirigami.Theme.inherit: false
        color: Kirigami.Theme.backgroundColor

        // The optional side margins are outside the table's clipped viewport.
        MouseArea {
            anchors.fill: parent
            enabled: header.sideInset > 0
            onPressed: fileList.commitEdit()
            onClicked: fileList.clearRowSelection()
        }

        TableView {
            id: table
            // A mouse drag must not scroll the view like a touch swipe; the wheel and scrollbars do.
            acceptedButtons: Qt.NoButton
            WheelScroll { target: table }
            ListZoom { id: zoom; view: table; onLevelChanged: Qt.callLater(table.forceLayout) }
            anchors.leftMargin: header.sideInset
            anchors.rightMargin: header.sideInset
            boundsBehavior: Flickable.StopAtBounds
            anchors.fill: parent
            clip: true
            activeFocusOnTab: true
            Accessible.role: Accessible.Table
            Accessible.name: fileList.remote ? qsTr("Remote files") : qsTr("Local files")
            Controls.Label {
                parent: table
                anchors.centerIn: parent
                width: Math.min(implicitWidth, parent.width - 2 * Kirigami.Units.largeSpacing)
                visible: fileList.available && listModel.filtering && listModel.count === (listModel.parentRow ? 1 : 0)
                text: qsTr("No entries match the Quick Search.")
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.Wrap
                opacity: 0.6
            }
            TransferDropArea {
                parent: table
                receiver: fileList
                targetAt: (x, y) => {
                    // A row extends across the pane, even beyond its last column.
                    const pos = table.cellAtPosition(table.contentX + 1, y + table.contentY, true);
                    if (pos.y < 0) return { key: "" };
                    const entry = listModel.entry(pos.y);
                    const parentRow = pos.y === 0 && listModel.parentRow;
                    if (!parentRow && !fileList.displaysAsFolder(entry)) return { key: "" };
                    const item = table.itemAtCell(pos);
                    if (!item || (!parentRow && !entry?.entryId)) return null;
                    return { key: parentRow ? ".." : entry.entryId, item };
                }
            }
            selectionMode: TableView.ExtendedSelection
            selectionBehavior: TableView.SelectRows
            pointerNavigationEnabled: false
            editTriggers: TableView.NoEditTriggers
            selectionModel: ItemSelectionModel { id: selection; model: table.model }
            contentWidth: header.totalWidth
            columnWidthProvider: column => header.widths[header.order[column]] || 0
            onWidthChanged: forceLayout()
            Controls.ScrollBar.horizontal: Controls.ScrollBar {
                id: horizontalBar
                parent: table.parent
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
            }
            anchors.bottomMargin: horizontalBar.visible ? horizontalBar.implicitHeight : 0
            // Handlers inside the view report positions in its scrolled content, so map the
            // scene position to the view instead.
            function onEmptySpace(point) {
                const pos = table.mapFromItem(null, point.scenePosition);
                return table.cellAtPosition(pos.x + table.contentX, pos.y + table.contentY, true).y < 0 ? pos : null;
            }
            TapHandler {
                acceptedButtons: Qt.LeftButton
                onPressedChanged: if (pressed) fileList.commitEdit()
                onTapped: point => {
                    if (table.onEmptySpace(point)) fileList.clearRowSelection();
                }
            }
            TapHandler {
                acceptedButtons: Qt.RightButton
                onPressedChanged: if (pressed) fileList.commitEdit()
                onTapped: point => {
                    const pos = fileList.canEdit ? table.onEmptySpace(point) : null;
                    if (!pos) return;
                    selection.clear();
                    fileList.contextMenu().popup(table, pos.x, pos.y);
                }
            }
            Keys.onReturnPressed: fileList.openRow(currentRow, 0, 0)
            Keys.onSpacePressed: event => fileList.selectRow(currentRow, event.modifiers)
            Keys.onPressed: event => {
                if (event.matches(StandardKey.SelectAll)) {
                    fileList.selectAll();
                    event.accepted = true;
                } else if (event.key === Qt.Key_Backspace && fileList.canEdit && !fileList.atRoot) {
                    fileList.parentRequested();
                    event.accepted = true;
                } else if (event.key === Qt.Key_Delete && deleteAction.enabled) {
                    deleteAction.trigger();
                    event.accepted = true;
                } else if (event.key === Qt.Key_Insert && enqueueAction.enabled) {
                    enqueueAction.trigger();
                    event.accepted = true;
                } else if (event.key === Qt.Key_F2 && renameAction.enabled) {
                    renameAction.trigger();
                    event.accepted = true;
                } else if (fileList.canEdit && (event.key === Qt.Key_Menu ||
                           (event.key === Qt.Key_F10 && (event.modifiers & Qt.ShiftModifier)))) {
                    fileList.contextMenu().popup(table, 0, 0);
                    event.accepted = true;
                } else if (event.text.length === 1 && event.text > " " && event.text !== "\x7f"
                           && !(event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier))) {
                    fileList.typeAhead(event.text);
                    event.accepted = true;
                }
            }
            model: listModel
            delegate: Controls.TableViewDelegate {
                id: cell
                readonly property int field: header.order[column] ?? 0
                readonly property var entry: (fileList.orderVersion, fileList.countVersion, listModel.entry(row))
                // TableView can retain the old delegates until its next layout pass.
                opacity: entry ? 1 : 0
                readonly property string value: fileList.displayText(entry, field)
                TableView.editDelegate: Controls.TextField {
                    id: editor
                    font: zoom.rowFont
                    objectName: "renameEditor"
                    anchors.fill: parent
                    // Leave the file or folder icon visible beside the name being edited.
                    anchors.leftMargin: cell.leftPadding + zoom.fileIconSize + Kirigami.Units.smallSpacing
                    // The row is shorter than the field's natural height. Without vertical padding the
                    // text and its selection sit centred in the row instead of being pushed up.
                    topPadding: 0
                    bottomPadding: 0
                    verticalAlignment: TextInput.AlignVCenter
                    property var original
                    // Set once the edit is committed or cancelled, so it is never applied twice.
                    property bool finished: false
                    Accessible.name: qsTr("Entry name")
                    Component.onCompleted: {
                        fileList.activeEditor = editor;
                        original = cell.entry;
                        text = original.name;
                        const dot = text.lastIndexOf(".");
                        select(0, cell.entry.kind === "File" && dot > 0 ? dot : text.length);
                    }
                    function apply() {
                        if (finished) return;
                        finished = true;
                        if (!fileList.canEdit || !text || original.entryId !== cell.entry?.entryId) return;
                        if (original.entryId && text !== original.name)
                            fileList.renameEntry(original.entryId, text);
                    }
                    Component.onDestruction: if (fileList.activeEditor === editor) fileList.activeEditor = null
                    function finish() {
                        apply();
                        table.closeEditor();
                    }
                    Keys.onEscapePressed: event => {
                        finished = true;
                        event.accepted = false;
                    }
                    TableView.onCommit: apply()
                    // Clicking elsewhere accepts the new name, like Enter.
                    onActiveFocusChanged: if (!activeFocus && !finished) finish()
                }
                leftPadding: Kirigami.Units.smallSpacing
                rightPadding: Kirigami.Units.smallSpacing
                implicitHeight: zoom.rowHeight(fileList.compactRows, Screen.devicePixelRatio)
                Accessible.role: Accessible.Cell
                Accessible.name: cell.value
                Accessible.onPressAction: fileList.selectRow(cell.row, Qt.NoModifier)
                MouseArea {
                    anchors.fill: parent
                    acceptedButtons: Qt.LeftButton | Qt.RightButton
                    // Keep the drop hotspot at the pointer even after crossing the drag threshold.
                    drag.smoothed: false
                    drag.target: fileList.canTransfer && fileList.dragEnabled ? dragItem : null
                    onPressed: mouse => {
                        renameDelay.stop();
                        fileList.commitEdit();
                        const start = mapToItem(dragItem.parent, mouse.x, mouse.y);
                        dragItem.x = start.x;
                        dragItem.y = start.y;
                    }
                    drag.onActiveChanged: {
                        if (!drag.active || !(pressedButtons & Qt.LeftButton)) return;
                        if (!cell.selected) fileList.selectRow(cell.row, Qt.NoModifier);
                        if (!fileList.canTransferSelection) return;
                        dragItem.ids = fileList.selected.map(row => row.entryId);
                        dragItem.Drag.active = true;
                    }
                    onReleased: if (dragItem.Drag.active) dragItem.Drag.drop()
                    onCanceled: dragItem.Drag.cancel()
                    onClicked: mouse => {
                        if (mouse.button === Qt.LeftButton) {
                            const point = mapToItem(nameLabel, mouse.x, mouse.y);
                            if (mouse.modifiers === Qt.NoModifier && cell.field === 0 && cell.selected
                                    && renameAction.enabled && table.activeFocus && point.x >= 0
                                    && point.x < Math.min(nameLabel.width, nameLabel.paintedWidth)) {
                                renameDelay.row = cell.row;
                                renameDelay.restart();
                            }
                            fileList.selectRow(cell.row, mouse.modifiers);
                            if (cell.entry?.kind === "Link" && !renameDelay.running) {
                                linkPreview.entryId = cell.entry.entryId;
                                linkPreview.restart();
                            }
                        } else if (fileList.canEdit) {
                            if (!cell.selected) fileList.selectRow(cell.row, Qt.NoModifier);
                            const position = mapToItem(table, mouse.x, mouse.y);
                            fileList.contextMenu().popup(table, position.x, position.y);
                        }
                    }
                    onDoubleClicked: mouse => {
                        renameDelay.stop();
                        if (mouse.button === Qt.LeftButton) fileList.openRow(cell.row, fileList.fileActivation);
                    }
                }
                background: Rectangle {
                    color: cell.selected ? Kirigami.Theme.highlightColor
                                         : cell.row % 2 ? Kirigami.Theme.alternateBackgroundColor : Kirigami.Theme.backgroundColor
                    border.width: cell.current && !cell.selected && table.activeFocus ? 1 : 0
                    border.color: Kirigami.Theme.focusColor
                }
                contentItem: RowLayout {
                    spacing: Kirigami.Units.smallSpacing
                    EntryIcon {
                        readonly property string kind: cell.entry?.kind || ""
                        visible: cell.field === 0
                        zoom: fileList.listZoom
                        folder: !kind || fileList.displaysAsFolder(cell.entry)
                        link: kind === "Link"
                        name: cell.entry?.name ?? ""
                        iconForFile: fileList.iconForFile
                    }
                    Controls.Label {
                        id: nameLabel
                        font: zoom.rowFont
                        Layout.fillWidth: true
                        text: cell.value
                        textFormat: Text.PlainText
                        horizontalAlignment: cell.field === 1 ? Text.AlignRight : Text.AlignLeft
                        elide: Text.ElideRight
                        color: cell.selected ? Kirigami.Theme.highlightedTextColor : Kirigami.Theme.textColor
                    }
                }
            }
            Controls.ScrollBar.vertical: Controls.ScrollBar {}
            Controls.Label {
                parent: table
                anchors.centerIn: parent
                width: Math.max(0, parent.width - 2 * Kirigami.Units.smallSpacing)
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                visible: !fileList.available && fileList.remote && !fileList.working
                text: qsTr("Not connected to any server")
            }
        }
    }

    QuickSearch {
        id: quickSearch
        objectName: "quickSearch"
        visible: false
        onLeave: fileList.focusList()
        onClosed: fileList.closeSearch()
    }

    Controls.Label {
        Layout.fillWidth: true
        padding: Kirigami.Units.smallSpacing
        text: fileList.summary
        elide: Text.ElideRight
        background: Rectangle { color: Kirigami.Theme.alternateBackgroundColor }
    }

    Controls.Dialog {
        id: folderDialog
        objectName: "folderDialog"
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(420, parent.width - 32)
        modal: true
        focus: true
        title: file ? qsTr("Create new file") : qsTr("Create directory")
        // An empty file instead of a directory.
        property bool file: false
        property string revision
        property string initialName
        readonly property string name: folderName.text
        readonly property bool exists: (fileList.orderVersion, listModel.hasName(name))
        readonly property bool valid: name.length > 0 && name !== "." && name !== ".."
                                      && !name.includes("/") && !exists
        onOpened: {
            folderName.text = initialName;
            folderName.selectAll();
            folderName.forceActiveFocus();
        }
        onClosed: fileList.focusList()
        function accept() {
            if (!valid || !fileList.canEdit) return;
            if (file) fileList.createFile(revision, name);
            else fileList.createDirectory(revision, name);
            close();
        }

        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                text: folderDialog.file ? qsTr("Name of the new file:") : qsTr("Name of the new directory:")
            }
            Controls.TextField {
                id: folderName
                objectName: "folderName"
                Layout.fillWidth: true
                Accessible.name: folderDialog.file ? qsTr("New file name") : qsTr("New folder name")
                onAccepted: folderDialog.accept()
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: folderDialog.exists || folderDialog.name.includes("/")
                text: folderDialog.exists ? qsTr("An entry with this name already exists.")
                                          : qsTr("The name cannot contain \"/\".")
                color: Kirigami.Theme.negativeTextColor
                wrapMode: Text.Wrap
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                Controls.Button { text: qsTr("Cancel"); onClicked: folderDialog.close() }
                Controls.Button {
                    objectName: "createFolderButton"
                    text: qsTr("Create")
                    enabled: folderDialog.valid
                    onClicked: folderDialog.accept()
                }
            }
        }
    }

    Controls.Dialog {
        id: deleteDialog
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        // Grows for long names, which are often told apart by their middle.
        width: Math.min(Math.max(420, implicitWidth), 640, parent.width - 32)
        modal: true
        objectName: "deleteDialog"
        property int linkCount: 0
        property int folderCount: 0
        readonly property bool singleLink: linkCount === 1 && entryIds.length === 1
        // How much goes, first of all, such as "3 files and 2 folders".
        readonly property string total: {
            const number = count => count.toLocaleString(Qt.locale(), "f", 0);
            const files = entryIds.length - folderCount - linkCount;
            const counts = [];
            if (files) counts.push(files === 1 ? qsTr("1 file") : qsTr("%1 files").arg(number(files)));
            if (folderCount) counts.push(folderCount === 1 ? qsTr("1 folder") : qsTr("%1 folders").arg(number(folderCount)));
            if (linkCount) counts.push(linkCount === 1 ? qsTr("1 symbolic link") : qsTr("%1 symbolic links").arg(number(linkCount)));
            const last = counts.pop() ?? "";
            return counts.length ? qsTr("%1 and %2").arg(counts.join(qsTr(", "))).arg(last) : last;
        }
        title: (fileList.remote ? qsTr("Delete %1 from the server?") : qsTr("Delete %1 from this computer?")).arg(total)
        property var entryIds: []
        // The first few.
        property var entryNames: []
        function confirm() {
            fileList.deleteEntries(entryIds);
            close();
        }
        // Enter deletes, as the highlighted default button; Escape cancels.
        onOpened: deleteButton.forceActiveFocus()

        contentItem: ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            Controls.Label {
                objectName: "deleteFolderNotice"
                Layout.fillWidth: true
                visible: deleteDialog.folderCount > 0
                wrapMode: Text.Wrap
                text: deleteDialog.folderCount === deleteDialog.entryIds.length
                    ? (deleteDialog.folderCount === 1 ? qsTr("Everything in it will be deleted too.")
                                                      : qsTr("Everything in them will be deleted too."))
                    : (deleteDialog.folderCount === 1 ? qsTr("Everything in the folder will be deleted too.")
                                                      : qsTr("Everything in the folders will be deleted too."))
            }
            ColumnLayout {
                spacing: 0
                Repeater {
                    model: deleteDialog.entryNames
                    Controls.Label {
                        required property int index
                        required property string modelData
                        objectName: "deleteName" + index
                        Layout.fillWidth: true
                        text: modelData
                        textFormat: Text.PlainText
                        elide: Text.ElideMiddle
                    }
                }
                Controls.Label {
                    readonly property int count: deleteDialog.entryIds.length - deleteDialog.entryNames.length
                    objectName: "deleteMore"
                    Layout.fillWidth: true
                    visible: count > 0
                    text: qsTr("… and %1 more").arg(count.toLocaleString(Qt.locale(), "f", 0))
                }
            }
            Controls.Label {
                objectName: "deleteLinkNotice"
                Layout.fillWidth: true
                // Wraps instead of widening the dialog.
                Layout.preferredWidth: 1
                visible: deleteDialog.linkCount > 0
                wrapMode: Text.Wrap
                text: deleteDialog.singleLink
                    ? qsTr("Only the symbolic link will be deleted. Its target will remain untouched.")
                    : qsTr("Deleting a symbolic link leaves its target untouched unless you also selected the target.")
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                Controls.Button {
                    text: qsTr("Cancel")
                    onClicked: deleteDialog.close()
                    Keys.onReturnPressed: deleteDialog.close()
                    Keys.onEnterPressed: deleteDialog.close()
                }
                Controls.Button {
                    id: deleteButton
                    objectName: "deleteButton"
                    text: qsTr("Delete permanently")
                    highlighted: true
                    onClicked: deleteDialog.confirm()
                    Keys.onReturnPressed: deleteDialog.confirm()
                    Keys.onEnterPressed: deleteDialog.confirm()
                }
            }
        }
    }
}
