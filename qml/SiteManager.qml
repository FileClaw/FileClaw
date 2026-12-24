pragma ComponentBehavior: Bound

import QtQuick
import QtCore
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

EditorDialog {
    id: manager

    required property var bridge
    required property var transfers
    required property var privateKeyFiles
    required property string currentLocalPath
    required property string trustDirectory
    // Starts a connection to a saved site; the window may ask where to open it.
    property var connectSite: id => bridge.connect_site(id, trustDirectory)
    // Settings → Interface → Passwords: without saving, "Saved password" is not offered.
    property bool savePasswords: true
    property string entryId: ""
    property bool editingFolder: false
    property url keyFile: ""
    readonly property alias entryNameField: entryName
    readonly property alias treeView: entriesView
    readonly property alias entryMenu: entryMenu
    readonly property alias deleteDialog: deleteDialog
    readonly property var entries: Array.from(bridge.siteRows || [])
    readonly property var treeRows: [{id: "", name: qsTr("My Sites"), depth: 0, icon: "folder", container: true}].concat(
        entries.map(row => ({id: row.id, name: row.name, depth: row.depth + 1, container: row.isFolder,
                             icon: row.isFolder ? "folder" : "network-server"})))
    readonly property var folders: moveTargets(entryId)
    readonly property var selected: entries.find(row => row.id === entryId)
    // The selected entry's place among the entries of its folder.
    readonly property var siblings: selected ? entries.filter(row => row.parent === selected.parent) : []
    readonly property int siblingIndex: siblings.findIndex(row => row.id === entryId)
    // Entries move among neighbours a search may hide, so not while it does.
    readonly property bool canMoveUp: bridge.sitesReady && !entriesView.filtering && siblingIndex > 0
    readonly property bool canMoveDown: bridge.sitesReady && !entriesView.filtering && siblingIndex >= 0 && siblingIndex < siblings.length - 1
    readonly property alias searchField: search
    // The entries whose name, host, user or folders contain every word, or null without a search.
    readonly property var matchingEntries: {
        const words = searchable(search.text).split(/\s+/).filter(word => word.length > 0);
        if (!words.length) return null;
        const texts = {};
        const result = [];
        // A folder comes before what it holds, so its text is ready for them.
        for (const row of entries) {
            const folder = (texts[row.parent] ?? "") + "\n" + searchable(row.name);
            if (row.isFolder) texts[row.id] = folder;
            const text = row.isFolder ? folder : [folder, searchable(row.host), searchable(row.user)].join("\n");
            if (words.every(word => text.includes(word))) result.push(row.id);
        }
        return result;
    }
    // Case and accents do not matter, as in the settings search.
    function searchable(text) {
        return String(text ?? "").normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLocaleLowerCase();
    }
    // Enter opens the first match, unless the open entry is one.
    function openMatch() {
        if (matchingEntries?.length && !matchingEntries.includes(entryId)) choose(matchingEntries[0]);
        entriesView.contentItem.forceActiveFocus();
    }
    // A new entry must not start out hidden by a search it does not match.
    function showNew() {
        if (matchingEntries && !matchingEntries.includes(entryId)) search.clear();
    }
    // Compare the values we would save, including drafts without an entry ID.
    readonly property var siteFields: [
        entryName.text.trim(), hostField.text, userField.text, portField.text,
        localField.text, remoteField.text, comments.text,
        String(parallelUploads.checked ? uploadWorkers.value : 1),
        String(uploadThreshold.value), String(parallelDisabled.checked)
    ]
    readonly property string form: JSON.stringify([
        parentField.currentValue || "", editingFolder ? entryName.text.trim() : siteFields,
        authField.currentIndex, authField.currentIndex === 1 ? keyFile.toString() : "", siteLimit.value
    ])
    property string originalForm: ""
    readonly property bool dirty: originalForm !== form
    readonly property bool savedForm: Boolean(selected) && !dirty
    readonly property bool validName: entryName.text.trim().length > 0
    readonly property bool canSave: bridge.sitesReady && validName && dirty
    readonly property alias changesDialog: changes
    closePolicy: dirty ? Controls.Popup.NoAutoClose : Controls.Popup.CloseOnEscape

    // Defer the requested action until the user decides. A rejected save must
    // leave the form and its validation error on screen.
    function beforeLeaving(action) {
        if (changes.visible) return;
        if (!dirty) return action();
        entriesView.reveal(entryId);
        changes.pending = action;
        changes.open();
    }

    function requestClose() {
        beforeLeaving(() => manager.close());
    }

    function choose(key) {
        if (key === entryId && selected) return;
        beforeLeaving(() => populate(entries.find(row => row.id === key)));
    }

    Shortcut {
        sequence: "Ctrl+S"
        enabled: manager.opened && manager.canSave && !changes.visible && !deleteDialog.visible && !preview.visible
        onActivated: manager.save()
    }

    Controls.Dialog {
        id: changes
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(440, parent.width - 32)
        modal: true
        focus: true
        closePolicy: Controls.Popup.CloseOnEscape
        title: qsTr("Unsaved changes")
        property var pending: null
        function proceed(saveFirst) {
            const action = pending;
            pending = null;
            close();
            if (saveFirst) {
                if (!manager.save()) return;
            } else {
                manager.populate(manager.selected);
            }
            action();
        }
        onRejected: pending = null
        contentItem: Controls.Label {
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: manager.validName
                ? qsTr("Save changes to “%1” before continuing?").arg(entryName.text.trim())
                : qsTr("This entry has unsaved changes. Cancel to enter a name or discard the changes.")
        }
        footer: DialogButtons {
            Controls.Button {
                text: qsTr("Cancel")
                Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
                onClicked: changes.reject()
            }
            Controls.Button {
                text: qsTr("Discard")
                Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
                onClicked: changes.proceed(false)
            }
            Controls.Button {
                text: qsTr("Save")
                icon.name: "document-save"
                enabled: manager.canSave
                Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
                onClicked: changes.proceed(true)
            }
        }
    }

    width: Math.min(936, parent.width - 28)
    height: Math.min(680, parent.height - 28)
    title: dirty ? qsTr("Site Manager *") : qsTr("Site Manager")

    function importSites() {
        open();
        beforeLeaving(() => importPicker.open());
    }

    function exportSites() {
        if (!visible) open();
        exportPicker.selectedFile = exportPicker.currentFolder + "/FileClaw-sites.json";
        exportPicker.open();
    }

    function copyConnection() {
        open();
        const row = manager.bridge.current_site();
        manager.populate({
            name: row.host,
            parent: manager.selected
                ? (manager.selected.isFolder ? manager.selected.id : manager.selected.parent)
                : "",
            host: row.host, user: row.user, port: row.port, useKey: row.useKey, key: row.key,
            localPath: row.localPath, remotePath: row.remotePath, limit: row.limit, uploadWorkers: row.uploadWorkers,
            uploadThreshold: row.uploadThreshold, parallelDisabled: row.parallelDisabled
        });
        entryName.forceActiveFocus();
    }

    function populate(row) {
        const data = row || {};
        entryId = data.id || "";
        editingFolder = data.isFolder || false;
        sections.currentIndex = 0;
        entryName.text = data.name || "";
        parentField.currentIndex = Math.max(0, parentField.indexOfValue(data.parent || ""));
        hostField.text = data.host || "";
        userField.text = data.user || "";
        portField.text = data.port || "";
        authField.currentIndex = data.useKey ? 1 : data.useWallet ? 2 : 0;
        keyFile = data.key || "";
        localField.text = data.localPath || "";
        remoteField.text = data.remotePath === "." ? "" : (data.remotePath || "");
        siteLimit.value = data.limit || 0;
        parallelUploads.checked = data.uploadWorkers > 1;
        uploadWorkers.value = data.uploadWorkers > 1 ? data.uploadWorkers : 4;
        uploadThreshold.value = data.uploadThreshold || 256;
        parallelDisabled.checked = Boolean(data.parallelDisabled);
        comments.text = data.comments || "";
        // A copy of the active connection starts as an unsaved draft.
        originalForm = !data.id && data.host ? "" : form;
        entriesView.reveal(entryId);
        editor.contentItem.contentY = 0;
    }

    // Folders an entry can move into: every folder but the entry and its subfolders.
    function moveTargets(id) {
        const choices = [{id: "", name: qsTr("My Sites"), title: qsTr("My Sites"), depth: 0}];
        let skip = -1;
        for (const row of entries) {
            if (!row.isFolder) continue;
            if (skip >= 0 && row.depth > skip) continue;
            skip = row.id === id ? row.depth : -1;
            if (skip < 0) choices.push({id: row.id, name: "  ".repeat(row.depth + 1) + row.name, title: row.name, depth: row.depth + 1});
        }
        return choices;
    }

    // The folder new entries go into: the selected folder, or the one holding the selected site.
    function targetFolder() {
        return selected ? (selected.isFolder ? selected.id : selected.parent) : "";
    }

    function newEntry(folder) {
        beforeLeaving(() => {
            if (folder) return newFolder();
            populate({ parent: targetFolder(), isFolder: false });
            entryName.forceActiveFocus();
        });
    }

    // Like FileZilla, the folder appears in the tree at once, ready to be renamed.
    function newFolder() {
        const parent = targetFolder();
        const taken = new Set(entries.filter(row => row.parent === parent).map(row => row.name));
        let name = qsTr("New folder");
        for (let number = 2; taken.has(name); ++number) name = qsTr("New folder (%1)").arg(number);
        const id = bridge.save_site_folder("", parent, name);
        if (!id.length) return;
        populate(entries.find(row => row.id === id));
        showNew();
        rename();
    }

    function rename() {
        sections.currentIndex = 0;
        entryName.forceActiveFocus();
        entryName.selectAll();
    }

    function duplicate() {
        beforeLeaving(() => {
            const id = bridge.duplicate_site(entryId);
            if (!id.length) return;
            populate(entries.find(row => row.id === id));
            showNew();
        });
    }

    // Moves a saved entry into `parent` at `index` among its other entries (-1: last).
    function moveEntry(id, parent, index) {
        if (dirty) return beforeLeaving(() => moveEntry(id, parent, index));
        if (!bridge.move_site(id, parent, index).length) return false;
        populate(entries.find(row => row.id === id));
        entriesView.reveal(id);
        return true;
    }

    function moveBy(delta) {
        const index = siblingIndex + delta;
        if (siblingIndex < 0 || index < 0 || index >= siblings.length) return false;
        return moveEntry(entryId, selected.parent, index);
    }

    function moveTo(parent) {
        return Boolean(selected) && moveEntry(entryId, parent, -1);
    }

    // Sorts the folder holding the selection, folders first, then by name.
    function sortFolder() {
        return beforeLeaving(() => bridge.sort_site_folder(selected ? selected.parent : ""));
    }

    function save() {
        const added = !entryId;
        const parent = parentField.currentValue || "";
        const id = editingFolder
                   ? bridge.save_site_folder(entryId, parent, entryName.text)
                   : bridge.save_site(entryId, parent, siteFields, keyFile, authField.currentIndex, siteLimit.value);
        if (!id.length) return false;
        populate(entries.find(row => row.id === id));
        if (added) showNew();
        return true;
    }

    onAboutToShow: {
        search.clear();
        populate(selected || entries[0] || null);
    }

    FileDialog {
        id: keyPicker
        title: qsTr("Choose an SSH private key")
        onAccepted: manager.keyFile = selectedFile
    }

    FileDialog {
        id: exportPicker
        title: qsTr("Export saved sites and bookmarks")
        currentFolder: StandardPaths.writableLocation(StandardPaths.HomeLocation)
        fileMode: FileDialog.SaveFile
        defaultSuffix: "json"
        nameFilters: [qsTr("FileClaw sites (*.json)")]
        onAccepted: manager.bridge.export_sites(selectedFile)
    }

    FileDialog {
        id: importPicker
        title: qsTr("Choose a site export")
        nameFilters: [qsTr("Site exports (*.json *.JSON *.xml *.XML *.ini *.INI)"),
                      qsTr("FileClaw sites (*.json *.JSON)"), qsTr("FileZilla XML (*.xml *.XML)"), qsTr("WinSCP INI (*.ini *.INI)")]
        onAccepted: {
            preview.lines = Array.from(manager.bridge.preview_import(selectedFile));
            if (preview.lines.length) preview.open();
        }
    }

    Controls.Dialog {
        id: preview
        property var lines: []
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(720, parent.width - 40)
        height: Math.min(520, parent.height - 40)
        modal: true
        title: qsTr("Import sites")
        footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
        onOpened: {
            standardButton(Controls.Dialog.Ok).text = qsTr("Import");
            duplicates.currentIndex = 0;
            sites.positionViewAtBeginning();
        }
        onAccepted: {
            const id = manager.bridge.commit_import(duplicates.currentIndex === 1);
            if (!id) return;
            manager.populate(manager.entries.find(row => row.id === id) || manager.selected || null);
            manager.showNew();
        }

        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                text: qsTr("Review the hosts, paths and key references. Passwords are discarded. No connections are made during import.")
                wrapMode: Text.Wrap
            }
            ListView {
                id: sites
                acceptedButtons: Qt.NoButton
                WheelScroll { target: sites }
                boundsBehavior: Flickable.StopAtBounds
                Layout.fillWidth: true
                Layout.fillHeight: true
                Accessible.name: qsTr("Sites in export")
                clip: true
                model: preview.lines
                Controls.ScrollBar.vertical: Controls.ScrollBar {}
                delegate: Controls.ItemDelegate {
                    required property string modelData
                    width: sites.width - Kirigami.Units.largeSpacing
                    Accessible.name: modelData
                    contentItem: Controls.Label {
                        text: parent.modelData
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                    }
                }
            }
            RowLayout {
                Controls.Label { text: qsTr("Duplicate sites and bookmarks") }
                Controls.ComboBox {
                    id: duplicates
                    Accessible.name: qsTr("Duplicate sites and bookmarks")
                    model: [qsTr("Skip duplicates"), qsTr("Keep numbered copies")]
                }
            }
        }
    }

    FolderDialog {
        id: localPicker
        title: qsTr("Choose the default local folder")
        onAccepted: {
            const url = selectedFolder.toString();
            localField.text = decodeURIComponent(url.replace(/^file:\/\//, ""));
        }
    }

    component FieldLabel: Controls.Label {
        Layout.preferredWidth: 104
        wrapMode: Text.Wrap
    }

    component Note: Controls.Label {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        color: Qt.alpha(palette.windowText, 0.76)
    }

    component TreeButton: Controls.Button {
        Layout.fillWidth: true
    }

    contentItem: RowLayout {
        Keys.onEscapePressed: manager.requestClose()
        spacing: 14
        ColumnLayout {
            Layout.preferredWidth: Math.min(255, manager.availableWidth * 0.3)
            Layout.fillHeight: true
            spacing: 8

            // Level with the tabs beside it. Ctrl+F comes with the control.
            Kirigami.SearchField {
                id: search
                objectName: "siteSearch"
                Layout.fillWidth: true
                Layout.preferredHeight: sections.implicitHeight
                placeholderText: qsTr("Search sites…")
                Accessible.name: qsTr("Search sites")
                Keys.onDownPressed: entriesView.contentItem.forceActiveFocus()
                Keys.onReturnPressed: manager.openMatch()
                Keys.onEnterPressed: manager.openMatch()
                Keys.onEscapePressed: event => {
                    // The first Escape clears the search; the next one closes the dialog.
                    if (text) clear();
                    else event.accepted = false;
                }
            }
            DialogTree {
                id: entriesView
                description: qsTr("Saved sites and folders")
                rows: manager.treeRows
                filterIds: manager.matchingEntries
                emptyText: qsTr("No sites match the search.")
                selectedId: manager.entryId
                movable: manager.bridge.sitesReady && !filtering
                markSelected: manager.dirty && Boolean(manager.selected)
                onChosen: key => manager.choose(key)
                onMoveRequested: (key, parent, index) => manager.moveEntry(key, parent, index)
                onShiftRequested: (key, delta) => { if (key === manager.entryId) manager.moveBy(delta); }
                onMenuRequested: (key, item, x, y) => { if (key === manager.entryId && !changes.visible) entryMenu.popup(item, x, y); }
                onDeleteRequested: key => { if (manager.entryId === key) manager.beforeLeaving(() => deleteDialog.open()); }
            }
            GridLayout {
                Layout.fillWidth: true
                columns: 2
                uniformCellWidths: true
                enabled: manager.bridge.sitesReady
                TreeButton {
                    text: qsTr("New site")
                    icon.name: "network-server"
                    onClicked: manager.newEntry(false)
                }
                TreeButton {
                    text: qsTr("New folder")
                    icon.name: "folder-new"
                    onClicked: manager.newEntry(true)
                }
                TreeButton {
                    text: qsTr("Rename")
                    icon.name: "edit-rename"
                    enabled: entriesView.selectionVisible && Boolean(manager.selected)
                    onClicked: manager.rename()
                }
                TreeButton {
                    text: qsTr("Duplicate")
                    icon.name: "edit-copy"
                    enabled: entriesView.selectionVisible && Boolean(manager.selected)
                    onClicked: manager.duplicate()
                }
                TreeButton {
                    Layout.columnSpan: 2
                    text: qsTr("Delete")
                    icon.name: "edit-delete"
                    enabled: entriesView.selectionVisible && Boolean(manager.selected)
                    onClicked: manager.beforeLeaving(() => deleteDialog.open())
                }
                TreeButton {
                    text: qsTr("Import…")
                    icon.name: "document-import"
                    Accessible.name: qsTr("Import sites from FileClaw, FileZilla or WinSCP…")
                    onClicked: manager.beforeLeaving(() => importPicker.open())
                }
                TreeButton {
                    text: qsTr("Export…")
                    icon.name: "document-export"
                    enabled: manager.entries.length > 0 || manager.bridge.bookmarkRows?.length > 0
                    onClicked: manager.exportSites()
                    Controls.ToolTip.visible: hovered
                    Controls.ToolTip.text: qsTr("Export all saved sites, notes, folders and bookmarks. Passwords and private key contents are excluded.")
                }
                TreeButton {
                    text: qsTr("Move up")
                    icon.name: "go-up"
                    enabled: manager.canMoveUp
                    onClicked: manager.moveBy(-1)
                    Controls.ToolTip.visible: hovered
                    Controls.ToolTip.text: qsTr("Move up within the folder (Alt+Up). Drag entries in the tree to move them anywhere.")
                }
                TreeButton {
                    text: qsTr("Move down")
                    icon.name: "go-down"
                    enabled: manager.canMoveDown
                    onClicked: manager.moveBy(1)
                    Controls.ToolTip.visible: hovered
                    Controls.ToolTip.text: qsTr("Move down within the folder (Alt+Down)")
                }
            }
        }

        ColumnLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            spacing: 0

            Controls.TabBar {
                id: sections
                Layout.fillWidth: true
                visible: !manager.editingFolder
                onCurrentIndexChanged: if (editor.contentItem) editor.contentItem.contentY = 0
                Controls.TabButton { text: qsTr("General") }
                Controls.TabButton { text: qsTr("Advanced") }
                Controls.TabButton { text: qsTr("Transfer Settings") }
            }
            Controls.Frame {
                Layout.fillWidth: true
                Layout.fillHeight: true
                padding: 12
                background: Rectangle {
                    color: "transparent"
                    border.color: Qt.alpha(manager.palette.windowText, 0.25)
                    radius: 3
                }
                Controls.ScrollView {
                    id: editor
                    anchors.fill: parent
                    contentWidth: availableWidth
                    Controls.ScrollBar.horizontal.policy: Controls.ScrollBar.AlwaysOff
                    enabled: manager.bridge.sitesReady
                    ColumnLayout {
                        width: editor.availableWidth
                        spacing: 12
                        DialogGroup {
                            visible: sections.currentIndex === 0
                            title: manager.editingFolder ? qsTr("Folder details") : qsTr("Site details")
                            GridLayout {
                                width: parent.width
                                columns: 2
                                columnSpacing: 10
                                FieldLabel { text: qsTr("Name:") }
                                Controls.TextField {
                                    id: entryName
                                    Layout.fillWidth: true
                                    placeholderText: manager.editingFolder ? qsTr("Folder name") : qsTr("Site name")
                                    Accessible.name: qsTr("Site or folder name")
                                }
                                FieldLabel { text: qsTr("Folder:") }
                                Controls.ComboBox {
                                    id: parentField
                                    Layout.fillWidth: true
                                    model: manager.folders
                                    textRole: "name"
                                    valueRole: "id"
                                    Accessible.name: qsTr("Parent folder")
                                }
                            }
                        }
                        DialogGroup {
                            visible: sections.currentIndex === 0 && !manager.editingFolder
                            title: qsTr("Server")
                            GridLayout {
                                width: parent.width
                                columns: 2
                                columnSpacing: 10
                                FieldLabel { text: qsTr("Protocol:") }
                                RowLayout {
                                    Kirigami.Icon { source: "security-high"; implicitWidth: 16; implicitHeight: 16 }
                                    Controls.Label { text: qsTr("SFTP — SSH File Transfer Protocol") }
                                }
                                FieldLabel { text: qsTr("Host:") }
                                RowLayout {
                                    Layout.fillWidth: true
                                    Controls.TextField {
                                        id: hostField
                                        Layout.fillWidth: true
                                        placeholderText: qsTr("Hostname or IP address")
                                        Accessible.name: qsTr("Site SFTP host")
                                    }
                                    Controls.Label { text: qsTr("Port:") }
                                    Controls.TextField {
                                        id: portField
                                        Layout.preferredWidth: 78
                                        placeholderText: "22"
                                        inputMethodHints: Qt.ImhDigitsOnly
                                        Accessible.name: qsTr("Site port")
                                    }
                                }
                            }
                        }
                        DialogGroup {
                            visible: sections.currentIndex === 0 && !manager.editingFolder
                            title: qsTr("Authentication")
                            GridLayout {
                                width: parent.width
                                columns: 2
                                columnSpacing: 10
                                FieldLabel { text: qsTr("Logon type:") }
                                Controls.ComboBox {
                                    id: authField
                                    Layout.fillWidth: true
                                    model: manager.savePasswords ? [qsTr("Ask for password"), qsTr("SSH key file"), qsTr("Saved password")]
                                                                   : [qsTr("Ask for password"), qsTr("SSH key file")]
                                    Accessible.name: qsTr("Site authentication")
                                    Accessible.onPressAction: popup.open()
                                }
                                FieldLabel { text: qsTr("User:") }
                                Controls.TextField {
                                    id: userField
                                    Layout.fillWidth: true
                                    Accessible.name: qsTr("Site username")
                                }
                                FieldLabel { text: qsTr("Private key:"); visible: authField.currentIndex === 1 }
                                RowLayout {
                                    visible: authField.currentIndex === 1
                                    Layout.fillWidth: true
                                    PrivateKeySelector {
                                        Layout.fillWidth: true
                                        Layout.minimumWidth: 80
                                        Layout.preferredWidth: 220
                                        Accessible.name: qsTr("Site private key")
                                        files: manager.privateKeyFiles
                                        selectedFile: manager.keyFile
                                        enabled: count > 0
                                        onSelected: file => manager.keyFile = file
                                    }
                                    Controls.Button { text: qsTr("Browse…"); onClicked: keyPicker.open() }
                                }
                                Note {
                                    Layout.columnSpan: 2
                                    text: authField.currentIndex === 0
                                        ? qsTr("You’ll be asked for the password after the server’s host key is verified.")
                                        : authField.currentIndex === 1
                                        ? qsTr("Only the path to the key file is saved. Encrypted keys require a passphrase when connecting.")
                                        : qsTr("The password can be saved in the desktop’s password storage, such as KDE Wallet or GNOME Keyring, after a successful login. If the storage is locked or unavailable, you can enter the password manually.")
                                }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            visible: sections.currentIndex === 0 && !manager.editingFolder
                            Controls.Label { text: qsTr("Comments:") }
                            Controls.ScrollView {
                                Layout.fillWidth: true
                                Layout.preferredHeight: 82
                                Controls.TextArea {
                                    id: comments
                                    Accessible.name: qsTr("Site comments")
                                    placeholderText: qsTr("Saved as plain text. Keep passwords out of these notes.")
                                    wrapMode: TextEdit.Wrap
                                    textFormat: TextEdit.PlainText
                                    selectByMouse: true
                                }
                            }
                        }
                        DialogGroup {
                            visible: sections.currentIndex === 1
                            title: qsTr("Default directories")
                            ColumnLayout {
                                width: parent.width
                                Controls.Label { text: qsTr("Local directory:") }
                                RowLayout {
                                    Layout.fillWidth: true
                                    Controls.TextField {
                                        id: localField
                                        Layout.fillWidth: true
                                        placeholderText: qsTr("Keep the current local directory")
                                        Accessible.name: qsTr("Default local folder")
                                    }
                                    Controls.Button { text: qsTr("Browse…"); icon.name: "folder-open"; onClicked: localPicker.open() }
                                }
                                Controls.Label { text: qsTr("Remote directory:"); Layout.topMargin: 8 }
                                Controls.TextField {
                                    id: remoteField
                                    Layout.fillWidth: true
                                    placeholderText: qsTr("Use the server’s starting directory")
                                    Accessible.name: qsTr("Default remote folder")
                                }
                                Note { text: qsTr("These directories open when you connect using this site. Use an absolute path for the local directory.") }
                            }
                        }
                        DialogGroup {
                            visible: sections.currentIndex === 1
                            title: qsTr("Use open directories")
                            ColumnLayout {
                                width: parent.width
                                Note { text: qsTr("Fill in the paths from the active tab. Save the site to use them on the next connection.") }
                                RowLayout {
                                    Controls.Button {
                                        text: qsTr("Use local directory")
                                        enabled: manager.currentLocalPath.length > 0
                                        onClicked: localField.text = manager.currentLocalPath
                                    }
                                    Controls.Button {
                                        text: qsTr("Use remote directory")
                                        enabled: manager.bridge.connected && manager.bridge.remotePath.length > 0
                                        onClicked: remoteField.text = manager.bridge.remotePath
                                    }
                                }
                            }
                        }
                        DialogGroup {
                            visible: sections.currentIndex === 2
                            title: qsTr("Simultaneous transfers")
                            ColumnLayout {
                                width: parent.width
                                RowLayout {
                                    Controls.Label { text: qsTr("Limit for this site:") }
                                    Controls.SpinBox {
                                        id: siteLimit
                                        Layout.preferredWidth: 150
                                        from: 0
                                        to: manager.transfers.max_transfers()
                                        Accessible.name: qsTr("Simultaneous transfers for this site")
                                        textFromValue: (value, locale) => value === 0 ? qsTr("Global limit") : Number(value).toLocaleString(locale, "f", 0)
                                    }
                                }
                                Controls.CheckBox {
                                    id: parallelDisabled
                                    text: qsTr("Disable parallel downloads and uploads for this site")
                                }
                                Controls.CheckBox {
                                    id: parallelUploads
                                    enabled: !parallelDisabled.checked
                                    text: qsTr("Upload large files over several connections")
                                }
                                GridLayout {
                                    columns: 2
                                    enabled: parallelUploads.checked && !parallelDisabled.checked
                                    Layout.leftMargin: Kirigami.Units.gridUnit * 1.5
                                    Controls.Label { text: qsTr("Connections:") }
                                    Controls.SpinBox {
                                        id: uploadWorkers
                                        from: 2; to: 6
                                        Accessible.name: qsTr("Connections per large upload")
                                    }
                                    Controls.Label { text: qsTr("Minimum file size (MiB):") }
                                    Controls.SpinBox {
                                        id: uploadThreshold
                                        from: 8; to: 65536; editable: true; live: true
                                        Accessible.name: qsTr("Minimum parallel upload size in MiB")
                                    }
                                }
                                Note { text: qsTr("Parallel uploads require unattended key authentication and read back the entire file. Reconnect to apply changes.") }
                                Note { text: qsTr("The site limit also caps SSH connections used for parallel transfers. Global transfer limits still apply.") }
                            }
                        }
                        DialogGroup {
                            visible: sections.currentIndex === 2 && manager.transfers.queueReady
                            title: qsTr("Global limits")
                            GridLayout {
                                width: parent.width
                                columns: 2
                                columnSpacing: 16
                                Controls.Label { text: qsTr("Total transfers:") }
                                Controls.Label { text: manager.transfers.transferLimit }
                                Controls.Label { text: qsTr("Downloads:") }
                                Controls.Label { text: manager.transfers.downloadLimit }
                                Controls.Label { text: qsTr("Uploads:") }
                                Controls.Label { text: manager.transfers.uploadLimit }
                                Note { Layout.columnSpan: 2; text: qsTr("Change these limits for all sites in Edit → Settings → Transfers.") }
                            }
                        }
                    }
                }
            }
        }
    }

    footer: ColumnLayout {
        Keys.onEscapePressed: manager.requestClose()
        spacing: 0
        Kirigami.Separator { Layout.fillWidth: true }
        Controls.Label {
            Layout.fillWidth: true
            Layout.margins: 10
            visible: text.length > 0
            text: manager.bridge.siteError
            color: Kirigami.Theme.negativeTextColor
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
        }
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: 12
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: manager.savedForm || !manager.canSave || manager.editingFolder ? qsTr("Connect") : qsTr("Save and connect")
                icon.name: "network-connect"
                enabled: !manager.editingFolder && manager.bridge.sitesReady && manager.validName && !manager.bridge.mutating
                onClicked: {
                    if (!manager.savedForm && !manager.save()) return;
                    if (manager.connectSite(manager.entryId)) manager.close();
                }
            }
            Controls.Button {
                text: qsTr("Save")
                icon.name: "document-save"
                enabled: manager.canSave
                onClicked: manager.save()
            }
            Controls.Button { text: qsTr("Close"); icon.name: "window-close"; onClicked: manager.requestClose() }
        }
    }

    // Right click on the tree, or the Menu key or Shift+F10 there.
    Controls.Menu {
        id: entryMenu
        Controls.MenuItem { text: qsTr("New site"); icon.name: "network-server"; onTriggered: manager.newEntry(false) }
        Controls.MenuItem { text: qsTr("New folder"); icon.name: "folder-new"; onTriggered: manager.newEntry(true) }
        Controls.MenuSeparator {}
        Controls.MenuItem {
            text: qsTr("Rename")
            icon.name: "edit-rename"
            enabled: Boolean(manager.selected)
            onTriggered: manager.rename()
        }
        Controls.MenuItem {
            text: qsTr("Duplicate")
            icon.name: "edit-copy"
            enabled: Boolean(manager.selected)
            onTriggered: manager.duplicate()
        }
        Controls.MenuItem { text: qsTr("Delete"); icon.name: "edit-delete"; enabled: Boolean(manager.selected); onTriggered: manager.beforeLeaving(() => deleteDialog.open()) }
        Controls.MenuSeparator {}
        Controls.MenuItem { text: qsTr("Move up"); icon.name: "go-up"; enabled: manager.canMoveUp; onTriggered: manager.moveBy(-1) }
        Controls.MenuItem { text: qsTr("Move down"); icon.name: "go-down"; enabled: manager.canMoveDown; onTriggered: manager.moveBy(1) }
        Controls.Menu {
            id: moveMenu
            title: qsTr("Move to")
            icon.name: "folder-move"
            enabled: Boolean(manager.selected) && manager.bridge.sitesReady
            Instantiator {
                model: moveMenu.enabled ? manager.moveTargets(manager.entryId) : []
                delegate: Controls.MenuItem {
                    required property var modelData
                    text: modelData.title
                    leftPadding: Kirigami.Units.largeSpacing * (1 + modelData.depth)
                    icon.name: "folder"
                    enabled: modelData.id !== manager.selected?.parent
                    onTriggered: manager.moveTo(modelData.id)
                }
                onObjectAdded: (index, object) => moveMenu.insertItem(index, object)
                onObjectRemoved: (index, object) => moveMenu.removeItem(object)
            }
        }
        Controls.MenuItem {
            text: qsTr("Sort alphabetically")
            icon.name: "view-sort-ascending"
            enabled: manager.bridge.sitesReady && manager.entries.length > 1
            onTriggered: manager.sortFolder()
        }
    }

    Controls.Dialog {
        id: deleteDialog
        width: Math.min(440, parent.width - 32)
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        modal: true
        title: manager.selected?.isFolder
            ? qsTr("Delete folder, saved entries and their bookmarks?")
            : qsTr("Delete saved site and its bookmarks?")
        footer: DialogButtons {
            standardButtons: Controls.Dialog.Cancel
            Controls.Button {
                id: deleteDialogButton
                text: qsTr("Delete")
                icon.name: "edit-delete"
                Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.AcceptRole
            }
        }
        // Enter deletes, as in the file list; Escape or Tab to Cancel and Enter keeps it.
        onOpened: deleteDialogButton.forceActiveFocus()
        onClosed: entriesView.contentItem.forceActiveFocus()
        contentItem: Controls.Label { text: manager.selected?.name || ""; textFormat: Text.PlainText; wrapMode: Text.Wrap }
        onAccepted: if (manager.bridge.delete_site(manager.entryId)) manager.populate(null)
    }
}
