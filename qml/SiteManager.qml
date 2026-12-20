pragma ComponentBehavior: Bound

import QtQuick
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
    readonly property var entries: Array.from(bridge.siteRows || [])
    readonly property var treeRows: [{id: "", name: qsTr("My Sites"), depth: 0, icon: "folder"}].concat(
        entries.map(row => ({id: row.id, name: row.name, depth: row.depth + 1,
                             icon: row.isFolder ? "folder" : "network-server"})))
    readonly property var folders: {
        const choices = [{id: "", name: qsTr("My Sites")}];
        let skip = -1;
        for (const row of entries) {
            if (!row.isFolder) continue;
            if (skip >= 0 && row.depth > skip) continue;
            skip = row.id === entryId ? row.depth : -1;
            if (skip < 0) choices.push({id: row.id, name: "  ".repeat(row.depth + 1) + row.name});
        }
        return choices;
    }
    readonly property var selected: entries.find(row => row.id === entryId)
    readonly property bool savedForm: Boolean(selected) && !selected.isFolder &&
        entryName.text.trim() === selected.name && (parentField.currentValue || "") === selected.parent &&
        hostField.text === selected.host && userField.text === selected.user && portField.text === selected.port &&
        (authField.currentIndex === 1) === selected.useKey &&
        (authField.currentIndex === 2) === selected.useWallet && keyFile.toString() === selected.key.toString() &&
        localField.text === selected.localPath && remoteField.text === (selected.remotePath === "." ? "" : selected.remotePath) &&
        siteLimit.value === selected.limit && uploadMode.currentIndex === (selected.uploadWorkers > 1 ? (selected.automaticUpload ? 2 : 1) : 0) &&
        (uploadMode.currentIndex === 0 || uploadWorkers.value === selected.uploadWorkers) &&
        uploadThreshold.value === (selected.uploadThreshold || 256) && parallelDisabled.checked === Boolean(selected.parallelDisabled) &&
        comments.text === selected.comments

    readonly property bool canSave: bridge.sitesReady && entryName.text.trim().length > 0
    width: Math.min(936, parent.width - 28)
    height: Math.min(680, parent.height - 28)
    title: qsTr("Site Manager")

    function importSites() {
        open();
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
            automaticUpload: row.automaticUpload, uploadThreshold: row.uploadThreshold, parallelDisabled: row.parallelDisabled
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
        uploadMode.currentIndex = data.uploadWorkers > 1 ? (data.automaticUpload ? 2 : 1) : 0;
        uploadWorkers.value = data.uploadWorkers > 1 ? data.uploadWorkers : 4;
        uploadThreshold.value = data.uploadThreshold || 256;
        parallelDisabled.checked = Boolean(data.parallelDisabled);
        comments.text = data.comments || "";
        entriesView.reveal(entryId);
        editor.contentItem.contentY = 0;
    }

    function newEntry(folder) {
        const parent = selected ? (selected.isFolder ? selected.id : selected.parent) : "";
        populate({ parent: parent, isFolder: folder });
        entryName.forceActiveFocus();
    }

    function save() {
        const parent = parentField.currentValue || "";
        const id = editingFolder
                   ? bridge.save_site_folder(entryId, parent, entryName.text)
                   : bridge.save_site(entryId, parent, [
                       entryName.text, hostField.text, userField.text, portField.text,
                       localField.text, remoteField.text, comments.text,
                       String(uploadMode.currentIndex === 0 ? 1 : uploadWorkers.value), String(uploadMode.currentIndex === 2),
                       String(uploadThreshold.value), String(parallelDisabled.checked)
                   ], keyFile, authField.currentIndex, siteLimit.value);
        if (!id.length) return false;
        populate(entries.find(row => row.id === id));
        return true;
    }

    onAboutToShow: {
        populate(selected || entries[0] || null);
    }

    FileDialog {
        id: keyPicker
        title: qsTr("Choose an SSH private key")
        onAccepted: manager.keyFile = selectedFile
    }

    FileDialog {
        id: exportPicker
        title: qsTr("Choose a site export")
        nameFilters: [qsTr("Site export XML (*.xml *.XML)")]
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
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        onOpened: {
            standardButton(Controls.Dialog.Ok).text = qsTr("Import SFTP sites");
            duplicates.currentIndex = 0;
            sites.positionViewAtBeginning();
        }
        onAccepted: {
            const id = manager.bridge.commit_import(duplicates.currentIndex === 1);
            if (id) manager.populate(manager.entries.find(row => row.id === id));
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
                Controls.Label { text: qsTr("Same name in the same folder") }
                Controls.ComboBox {
                    id: duplicates
                    Accessible.name: qsTr("Duplicate sites")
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
        spacing: 14
        ColumnLayout {
            Layout.preferredWidth: Math.min(255, manager.availableWidth * 0.3)
            Layout.fillHeight: true
            spacing: 8

            Controls.Label { text: qsTr("Select entry:") }
            DialogTree {
                id: entriesView
                description: qsTr("Saved sites and folders")
                rows: manager.treeRows
                selectedId: manager.entryId
                onChosen: key => manager.populate(manager.entries.find(row => row.id === key))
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
                    onClicked: {
                        sections.currentIndex = 0;
                        entryName.forceActiveFocus();
                        entryName.selectAll();
                    }
                }
                TreeButton {
                    text: qsTr("Duplicate")
                    icon.name: "edit-copy"
                    enabled: entriesView.selectionVisible && Boolean(manager.selected)
                    onClicked: {
                        const id = manager.bridge.duplicate_site(manager.entryId);
                        if (id.length) manager.populate(manager.entries.find(row => row.id === id));
                    }
                }
                TreeButton {
                    text: qsTr("Delete")
                    icon.name: "edit-delete"
                    enabled: entriesView.selectionVisible && Boolean(manager.selected)
                    onClicked: deleteDialog.open()
                }
                TreeButton {
                    text: qsTr("Import…")
                    icon.name: "document-import"
                    Accessible.name: qsTr("Import sites from XML…")
                    onClicked: exportPicker.open()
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
                                GridLayout {
                                    columns: 2
                                    enabled: !parallelDisabled.checked
                                    Controls.Label { text: qsTr("Parallel uploads:") }
                                    Controls.ComboBox {
                                        id: uploadMode
                                        model: [qsTr("Off"), qsTr("Fixed"), qsTr("Automatic")]
                                        Accessible.name: qsTr("Parallel upload mode")
                                    }
                                    Controls.Label { text: qsTr("Connections per large upload:") }
                                    Controls.SpinBox {
                                        id: uploadWorkers
                                        from: 2; to: 6
                                        enabled: uploadMode.currentIndex > 0
                                        Accessible.name: qsTr("Connections per large upload")
                                    }
                                    Controls.Label { text: qsTr("Minimum upload size (MiB):") }
                                    Controls.SpinBox {
                                        id: uploadThreshold
                                        from: 8; to: 65536; editable: true
                                        enabled: uploadMode.currentIndex > 0
                                        Accessible.name: qsTr("Minimum parallel upload size in MiB")
                                    }
                                }
                                Note { text: qsTr("Automatic starts with one connection and tests additional connections up to the selected count. Parallel uploads require unattended key authentication and read back the entire file. Reconnect to apply changes.") }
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
                enabled: !manager.editingFolder && manager.canSave && !manager.bridge.mutating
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
            Controls.Button { text: qsTr("Close"); icon.name: "window-close"; onClicked: manager.close() }
        }
    }

    Controls.Dialog {
        id: deleteDialog
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        modal: true
        title: manager.selected?.isFolder
            ? qsTr("Delete folder, saved entries and their bookmarks?")
            : qsTr("Delete saved site and its bookmarks?")
        standardButtons: Controls.Dialog.Yes | Controls.Dialog.Cancel
        contentItem: Controls.Label { text: manager.selected?.name || ""; textFormat: Text.PlainText }
        onAccepted: if (manager.bridge.delete_site(manager.entryId)) manager.populate(null)
    }
}
