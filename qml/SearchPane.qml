pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtQml.Models
import org.kde.kirigami as Kirigami
import FileClaw.Bridge
import "SizeFormat.js" as SizeFormat
import "DateFormat.js" as DateFormat

// Quick Search expanded to the folders below: finds files and folders on the server by name.
// It takes the place of the remote tree and list, or has a window of its own when undocked. Each
// tab has its own, which keeps its results while the tab shows a folder: when docked, a line
// below the list then leads back to them.
FocusScope {
    id: pane

    required property ConnectionBrowser browser
    // Where downloads go, and whether they can start now.
    property string localPath: ""
    property bool canDownload: false
    property bool canShow: true
    property bool useFind: true
    property bool showHidden: false
    property bool compactRows: false
    property var sizeFormat: ({ mode: 0, thousandsSeparator: true, decimals: 1 })
    property var dateFormat: ({ dateMode: 0, dateCustom: "", timeMode: 0, timeCustom: "" })
    property var iconForFile: null
    property alias columnLayout: header.savedLayout
    property alias hiddenColumns: header.hiddenColumns

    readonly property alias search: search
    readonly property alias listZoom: zoom
    // What the last search was for, and the outcome of the last download from here.
    property string searchedFolder: ""
    property string notice: ""

    signal showEntry(int row, string name)
    signal download(var rows, bool start)
    signal copyText(string text)
    // The pane gave way to the file list while it had the focus.
    signal gaveWay()
    // Back to Quick Search, with the name typed here.
    signal shrunk(string text)
    signal dockToggled()

    // In use: in its window when undocked, as the whole pane when expanded, otherwise as the
    // line below the list.
    property bool active: false
    property bool expanded: false
    property bool undocked: false
    readonly property bool full: undocked || expanded
    clip: true
    implicitHeight: full ? form.implicitHeight : line.implicitHeight

    // Starts over with the name typed into Quick Search, or returns to the last search.
    function expand(text) {
        if (!active || text) {
            search.clear();
            notice = "";
            nameField.text = text;
            folderField.text = browser.remotePath;
            hidden.checked = showHidden;
        }
        active = expanded = true;
        openSearch();
    }
    // Shows the file list, and a line that leads back here.
    function leave() { if (!undocked) giveWay(); }
    function giveWay() {
        const focused = activeFocus;
        expanded = false;
        if (focused) gaveWay();
    }
    function shrink() {
        if (search.running || search.ending) {
            leave();
        } else {
            const text = nameField.text;
            closeSearch();
            shrunk(text);
        }
    }
    // The tab shows another folder.
    function folderOpened(path) {
        if (!full || !path) return;
        if (search.running || search.ending) leave();
        else folderField.text = path;
    }

    // As in FileList, for Ctrl+F and F6.
    readonly property bool searchFocused: nameField.activeFocus
    function openSearch() {
        nameField.forceActiveFocus();
        nameField.selectAll();
    }
    function closeSearch() {
        search.clear();
        giveWay();
        active = false;
    }
    function focusList() {
        table.forceActiveFocus();
        if (selection.currentIndex.row < 0 && search.count) selectRow(0, Qt.NoModifier);
    }
    Keys.onEscapePressed: {
        if (search.running) search.stop();
        else closeSearch();
    }

    readonly property bool canSearch: browser.connected && browser.remotePath.length > 0 && nameField.text.length > 0
    function start() {
        if (!canSearch) return;
        if (!folderField.text) folderField.text = browser.remotePath;
        notice = "";
        searchedFolder = folderField.text;
        search.start(browser, folderField.text, nameField.text, kinds.currentIndex, hidden.checked, useFind);
        table.forceActiveFocus();
    }

    RemoteSearch {
        id: search
        localeName: Qt.locale().name
        // Nothing to look at, so on to another name.
        onRunningChanged: if (!running && !count && table.activeFocus) pane.openSearch()
    }
    Connections {
        target: pane.browser
        function onConnectedChanged() {
            if (pane.browser.connected) return;
            // A running search would keep the connection open.
            if (search.running) search.stop();
            else if (pane.full && !search.count) pane.closeSearch();
        }
    }

    // The results belong to a site: after connecting elsewhere they can only be read.
    readonly property bool sameSite: browser.connected && search.count > 0 && search.belongsTo(browser)
    onSelectedChanged: notice = ""
    readonly property var selectedRows: (search.count, !selection.hasSelection ? []
        : Array.from(selection.selectedRows(0), index => index.row).sort((a, b) => a - b))
    readonly property var selected: selectedRows.map(row => search.entry(row)).filter(entry => entry)

    Controls.Action {
        id: showAction
        text: qsTr("Show in Folder")
        icon.name: "document-open-folder"
        enabled: pane.sameSite && pane.canShow && pane.selected.length === 1
        onTriggered: pane.showEntry(pane.selectedRows[0], pane.selected[0].name)
    }
    Controls.Action {
        id: downloadAction
        text: qsTr("Download")
        icon.name: "download"
        enabled: pane.sameSite && pane.canDownload && pane.selected.length > 0
            && pane.selected.every(entry => entry.kind === "File" || entry.kind === "Folder")
        onTriggered: pane.download(pane.selectedRows, true)
    }
    Controls.Action {
        id: enqueueAction
        text: qsTr("Add to Queue")
        icon.name: "list-add"
        enabled: downloadAction.enabled
        onTriggered: pane.download(pane.selectedRows, false)
    }
    Controls.Action {
        id: copyAction
        text: qsTr("Copy Path")
        icon.name: "edit-copy"
        enabled: pane.selected.length > 0
        onTriggered: pane.copyText(pane.selected.map(entry => entry.path).join("\n"))
    }

    readonly property string statusText: {
        const count = search.count.toLocaleString(Qt.locale(), "f", 0);
        const found = search.count === 1 ? qsTr("1 entry found") : qsTr("%1 entries found").arg(count);
        if (search.running) {
            if (!search.folders) return qsTr("Searching… %1").arg(found);
            return qsTr("Searching… %1 · %2 folders read").arg(found).arg(search.folders.toLocaleString(Qt.locale(), "f", 0));
        }
        if (!search.ending) return "";
        const parts = [search.ending === "failed" ? qsTr("The search failed: %1").arg(search.error)
                                                  : qsTr("%1 in %2").arg(found).arg(searchedFolder)];
        if (search.ending === "stopped") parts.push(qsTr("The search was stopped"));
        if (search.ending === "limit") parts.push(qsTr("The search ends at %1 entries. Try a more specific name or folder").arg(search.limit.toLocaleString(Qt.locale(), "f", 0)));
        if (search.ending === "interrupted") parts.push(qsTr("The server ended the search early, so entries may be missing"));
        if (search.unreadable) parts.push(search.unreadable === 1 ? qsTr("1 folder could not be read")
                                                                  : qsTr("%1 folders could not be read").arg(search.unreadable));
        if (search.skippedSystem) parts.push(qsTr("/proc, /sys and /dev were skipped"));
        return parts.join(" · ");
    }

    function displayText(entry, column) {
        if (!entry) return "";
        if (column === 1) return entry.folder;
        if (column === 2) return entry.bytes ? SizeFormat.format(entry.bytes, sizeFormat, Qt.locale(), false) : "";
        if (column === 3) return entry.modified ? DateFormat.format(entry.modified, dateFormat, Qt.locale()) : "";
        return entry.name;
    }

    // The end of a range selected with Shift, which stays with its row as others arrive.
    ItemSelectionModel { id: anchor; model: search }
    function selectRow(row, modifiers) {
        if (row < 0 || row >= search.count) return;
        const index = search.index(row, 0);
        const from = anchor.currentIndex.row;
        selection.setCurrentIndex(index, ItemSelectionModel.NoUpdate);
        if ((modifiers & Qt.ShiftModifier) && from >= 0) {
            const first = Math.min(row, from);
            search.selectRows(selection, Array.from({ length: Math.max(row, from) - first + 1 }, (_, offset) => first + offset),
                              !(modifiers & Qt.ControlModifier));
        } else {
            const action = modifiers & Qt.ControlModifier ? ItemSelectionModel.Toggle : ItemSelectionModel.ClearAndSelect;
            selection.select(index, action | ItemSelectionModel.Rows);
            anchor.setCurrentIndex(index, ItemSelectionModel.NoUpdate);
        }
        table.forceActiveFocus();
    }
    function moveTo(row, modifiers) {
        const target = Math.max(0, Math.min(search.count - 1, row));
        selectRow(target, modifiers & Qt.ShiftModifier);
        table.positionViewAtRow(target, TableView.Contain);
    }

    readonly property int buttonDisplay: width < 600 ? Controls.AbstractButton.IconOnly : Controls.AbstractButton.TextBesideIcon
    component BarButton: Controls.ToolButton {
        display: Controls.AbstractButton.IconOnly
        Accessible.name: text
        Controls.ToolTip.text: text
        Controls.ToolTip.visible: hovered
        Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
    }
    component Progress: Controls.BusyIndicator {
        visible: search.running
        running: visible
        Layout.preferredWidth: Kirigami.Units.iconSizes.smallMedium
        Layout.preferredHeight: width
    }

    // The way back to the results while the list is shown.
    RowLayout {
        id: line
        objectName: "searchLine"
        anchors.left: parent.left
        anchors.right: parent.right
        visible: !pane.full
        spacing: Kirigami.Units.smallSpacing
        Progress { Layout.leftMargin: Kirigami.Units.smallSpacing }
        Controls.Label {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.smallSpacing
            text: pane.statusText
            textFormat: Text.PlainText
            elide: Text.ElideMiddle
        }
        Controls.Button {
            objectName: "searchBack"
            text: qsTr("Back to Results")
            onClicked: pane.expand("")
        }
        BarButton {
            objectName: "searchLineClose"
            icon.name: "dialog-close"
            text: qsTr("Close search")
            onClicked: pane.closeSearch()
        }
    }

    ColumnLayout {
        id: form
        anchors.fill: parent
        visible: pane.full
        spacing: 0

        ColumnHeader {
            id: header
            objectName: "searchHeader"
            rowCount: search.count
            rowAt: (search.count, row => search.entry(row))
            cellText: pane.displayText
            rowFont: zoom.rowFont
            firstColumnIconWidth: zoom.fileIconSize + Kirigami.Units.smallSpacing
            headings: [qsTr("Name"), qsTr("Folder"), qsTr("Size"), qsTr("Last modified")]
            defaults: [0, 0, 82, 158]
            minimumFlexible: 110
            view: table
            numericColumn: 2
            sortColumn: search.sortColumn
            ascending: !search.descending
            sortLabel: qsTr("Sort results by %1")
            onSortRequested: column => {
                if (search.sortColumn === column) {
                    search.descending = !search.descending;
                } else {
                    search.descending = false;
                    search.sortColumn = column;
                }
            }
            onWidthsChanged: table.forceLayout()
            onOrderChanged: table.forceLayout()
        }
        Rectangle {
            Layout.fillWidth: true
            Layout.fillHeight: true
            Kirigami.Theme.colorSet: Kirigami.Theme.View
            Kirigami.Theme.inherit: false
            color: Kirigami.Theme.backgroundColor

            TableView {
                id: table
                objectName: "searchResults"
                anchors.fill: parent
                anchors.leftMargin: header.sideInset
                anchors.rightMargin: header.sideInset
                anchors.bottomMargin: horizontalBar.visible ? horizontalBar.implicitHeight : 0
                acceptedButtons: Qt.NoButton
                ListZoom { id: zoom; view: table; onLevelChanged: Qt.callLater(table.forceLayout) }
                boundsBehavior: Flickable.StopAtBounds
                clip: true
                activeFocusOnTab: true
                Accessible.role: Accessible.Table
                Accessible.name: qsTr("Search results")
                model: search
                selectionMode: TableView.ExtendedSelection
                selectionBehavior: TableView.SelectRows
                pointerNavigationEnabled: false
                selectionModel: ItemSelectionModel { id: selection; model: search }
                contentWidth: header.totalWidth
                columnWidthProvider: column => header.widths[header.order[column]] || 0
                onWidthChanged: forceLayout()
                Controls.ScrollBar.vertical: Controls.ScrollBar {}
                Controls.ScrollBar.horizontal: Controls.ScrollBar {
                    id: horizontalBar
                    parent: table.parent
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.bottom: parent.bottom
                }
                Controls.Label {
                    parent: table
                    anchors.centerIn: parent
                    width: Math.max(0, parent.width - 2 * Kirigami.Units.smallSpacing)
                    wrapMode: Text.Wrap
                    horizontalAlignment: Text.AlignHCenter
                    visible: search.count === 0 && !search.running && search.ending !== "failed"
                    text: search.ending ? qsTr("Nothing found.") : qsTr("Finds files and folders by name, also inside subfolders.")
                    opacity: 0.6
                }
                Keys.onReturnPressed: showAction.trigger()
                Keys.onEnterPressed: showAction.trigger()
                Keys.onPressed: event => {
                    const current = selection.currentIndex.row;
                    const page = Math.max(1, bottomRow - topRow - 1);
                    const target = {
                        [Qt.Key_Up]: current - 1, [Qt.Key_Down]: current + 1,
                        [Qt.Key_PageUp]: current - page, [Qt.Key_PageDown]: current + page,
                        [Qt.Key_Home]: 0, [Qt.Key_End]: search.count - 1
                    }[event.key];
                    if (target !== undefined) {
                        pane.moveTo(target, event.modifiers);
                    } else if (event.matches(StandardKey.SelectAll)) {
                        search.selectRows(selection, Array.from({ length: search.count }, (_, row) => row), true);
                    } else if (event.matches(StandardKey.Copy)) {
                        copyAction.trigger();
                    } else if (event.key === Qt.Key_Menu || (event.key === Qt.Key_F10 && (event.modifiers & Qt.ShiftModifier))) {
                        menu.popup(table, 0, 0);
                    } else {
                        return;
                    }
                    event.accepted = true;
                }
                delegate: Controls.TableViewDelegate {
                    id: cell
                    required property var entry
                    readonly property int field: header.order[column] ?? 0
                    readonly property string value: pane.displayText(entry, field)
                    leftPadding: Kirigami.Units.smallSpacing
                    rightPadding: Kirigami.Units.smallSpacing
                    implicitHeight: zoom.rowHeight(pane.compactRows, Screen.devicePixelRatio)
                    Accessible.role: Accessible.Cell
                    Accessible.name: cell.value
                    Accessible.onPressAction: pane.selectRow(cell.row, Qt.NoModifier)
                    Controls.ToolTip.text: cell.entry?.path ?? ""
                    Controls.ToolTip.visible: hovered && nameLabel.truncated
                    Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
                    MouseArea {
                        anchors.fill: parent
                        acceptedButtons: Qt.LeftButton | Qt.RightButton
                        onClicked: mouse => {
                            if (mouse.button === Qt.LeftButton) {
                                pane.selectRow(cell.row, mouse.modifiers);
                                return;
                            }
                            if (!cell.selected) pane.selectRow(cell.row, Qt.NoModifier);
                            const position = mapToItem(table, mouse.x, mouse.y);
                            menu.popup(table, position.x, position.y);
                        }
                        onDoubleClicked: mouse => { if (mouse.button === Qt.LeftButton) showAction.trigger(); }
                    }
                    background: Rectangle {
                        color: cell.selected ? Kirigami.Theme.highlightColor
                                             : cell.row % 2 ? Kirigami.Theme.alternateBackgroundColor : Kirigami.Theme.backgroundColor
                    }
                    contentItem: RowLayout {
                        spacing: Kirigami.Units.smallSpacing
                        EntryIcon {
                            visible: cell.field === 0
                            zoom: pane.listZoom
                            folder: cell.entry?.kind === "Folder"
                            link: cell.entry?.kind === "Link"
                            name: cell.entry?.name ?? ""
                            iconForFile: pane.iconForFile
                        }
                        Controls.Label {
                            id: nameLabel
                            font: zoom.rowFont
                            Layout.fillWidth: true
                            text: cell.value
                            textFormat: Text.PlainText
                            horizontalAlignment: cell.field === 2 ? Text.AlignRight : Text.AlignLeft
                            // The end of a folder's path says the most.
                            elide: cell.field === 1 ? Text.ElideMiddle : Text.ElideRight
                            color: cell.selected ? Kirigami.Theme.highlightedTextColor : Kirigami.Theme.textColor
                        }
                    }
                }
                Controls.Menu {
                    id: menu
                    objectName: "searchMenu"
                    Controls.MenuItem { action: showAction }
                    Controls.MenuItem { action: downloadAction }
                    Controls.MenuItem { action: enqueueAction }
                    Controls.MenuSeparator {}
                    Controls.MenuItem { action: copyAction }
                }
            }
        }

        GridLayout {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            columns: labels ? 2 : 1
            columnSpacing: Kirigami.Units.smallSpacing
            rowSpacing: Kirigami.Units.smallSpacing
            readonly property bool labels: pane.width >= 340

            Controls.Label { visible: parent.labels; text: qsTr("Search:") }
            RowLayout {
                spacing: Kirigami.Units.smallSpacing
                Controls.TextField {
                    id: nameField
                    objectName: "searchName"
                    enabled: !search.running
                    Layout.fillWidth: true
                    Layout.minimumWidth: 40
                    Accessible.name: qsTr("Name")
                    placeholderText: qsTr("Name, such as report or *.txt")
                    Controls.ToolTip.text: qsTr("Finds names that contain this text. With * (any characters) or ? (one character), the whole name must match.")
                    Controls.ToolTip.visible: hovered && !text
                    Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
                    Keys.onDownPressed: pane.focusList()
                    onAccepted: pane.start()
                }
                Controls.Button {
                    objectName: "searchStart"
                    text: search.running ? qsTr("Stop") : qsTr("Search")
                    icon.name: search.running ? "process-stop" : "search"
                    enabled: search.running || pane.canSearch
                    onClicked: {
                        if (search.running) search.stop();
                        else pane.start();
                    }
                }
                BarButton {
                    objectName: "searchDock"
                    icon.name: pane.undocked ? "window-restore-pip" : "tab-detach"
                    text: pane.undocked ? qsTr("Move into the main window") : qsTr("Move into its own window")
                    onClicked: pane.dockToggled()
                }
                BarButton {
                    objectName: "searchShrink"
                    visible: !pane.undocked
                    icon.name: "arrow-up"
                    text: qsTr("Back to the file list")
                    onClicked: pane.shrink()
                }
                BarButton {
                    objectName: "searchClose"
                    visible: !pane.undocked
                    icon.name: "dialog-close"
                    text: qsTr("Close search")
                    onClicked: pane.closeSearch()
                }
            }

            Controls.Label { visible: parent.labels; text: qsTr("In folder:") }
            RowLayout {
                spacing: Kirigami.Units.smallSpacing
                enabled: !search.running
                Controls.TextField {
                    id: folderField
                    objectName: "searchFolder"
                    Layout.fillWidth: true
                    Layout.minimumWidth: 40
                    Accessible.name: qsTr("In folder")
                    placeholderText: pane.browser.remotePath
                    onAccepted: pane.start()
                }
                BarButton {
                    visible: folderField.text !== pane.browser.remotePath && pane.browser.remotePath.length > 0
                    icon.name: "go-jump"
                    text: qsTr("Use the current folder")
                    onClicked: folderField.text = pane.browser.remotePath
                }
                Controls.ComboBox {
                    id: kinds
                    objectName: "searchKinds"
                    Accessible.name: qsTr("Find")
                    model: [qsTr("Files and folders"), qsTr("Files only"), qsTr("Folders only")]
                }
                Controls.CheckBox { id: hidden; objectName: "searchHidden"; text: qsTr("Hidden files") }
            }
        }

        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            spacing: Kirigami.Units.smallSpacing
            Progress {}
            Controls.Label {
                objectName: "searchStatus"
                Layout.fillWidth: true
                text: pane.notice || pane.statusText
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                Accessible.name: text
            }
            Controls.Button {
                action: showAction
                display: pane.buttonDisplay
                Controls.ToolTip.text: text
                Controls.ToolTip.visible: hovered && display === Controls.AbstractButton.IconOnly
                Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
            }
            Controls.Button {
                objectName: "searchDownload"
                action: downloadAction
                display: pane.buttonDisplay
                Controls.ToolTip.text: qsTr("Download to %1").arg(pane.localPath)
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
            }
        }
    }
}
