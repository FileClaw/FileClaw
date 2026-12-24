pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

EditorDialog {
    id: manager
    required property var browser
    required property var disk
    required property var sites

    readonly property var bookmarks: Array.from(browser.bookmarkRows || [])
    readonly property var activeSite: browser.connected
        ? sites.find(row => !row.isFolder && row.id === browser.lastSavedSite) : null
    readonly property string activeId: activeSite?.id || ""
    readonly property var globals: group("")
    readonly property var current: activeId ? group(activeId) : []
    readonly property var scopes: {
        const choices = [{id: "", name: qsTr("Global bookmarks")}];
        const parents = [];
        for (const site of sites) {
            parents.length = site.depth;
            if (site.isFolder) parents.push(site.name);
            else choices.push({id: site.id, name: parents.concat(site.name).join(" / ")});
        }
        return choices;
    }
    readonly property var entries: group(filter.currentValue || "")
    readonly property var selected: entries[list.currentIndex] || null
    property bool editing: false
    property bool standalone: false
    property string editingId: ""
    property string error: ""

    function group(site) {
        return bookmarks.filter(item => item.site === site);
    }

    function canVisit(item) {
        return !!item && (!item.site || item.site === activeId)
            && (!item.localPath || !disk.busy)
            && (!item.remotePath || (browser.connected && !browser.busy && !browser.mutating));
    }

    function visit(item) {
        if (!canVisit(item)) return;
        if (item.localPath) disk.navigate(item.localPath);
        if (item.remotePath) browser.navigate(item.remotePath);
        close();
    }

    function manage(site, id) {
        error = "";
        editing = standalone = false;
        filter.currentIndex = Math.max(0, filter.indexOfValue(site));
        list.currentIndex = entries.length ? Math.max(0, entries.findIndex(item => item.id === id)) : -1;
        if (!visible) open();
        list.forceActiveFocus();
    }

    function edit(item, direct) {
        error = "";
        standalone = direct;
        editing = true;
        editingId = item?.id || "";
        const site = item ? item.site : direct ? activeId : filter.currentValue;
        scope.currentIndex = Math.max(0, scope.indexOfValue(site || ""));
        nameField.text = item?.name || "";
        localField.text = item ? item.localPath : disk.path;
        remoteField.text = item ? item.remotePath : browser.connected && (!site || site === activeId) ? browser.remotePath : "";
        if (!visible) open();
        nameField.forceActiveFocus();
        nameField.selectAll();
    }

    function save() {
        const site = scope.currentValue || "";
        const id = browser.save_bookmark(editingId, site, nameField.text, localField.text, remoteField.text);
        if (!id) error = browser.siteError;
        else if (standalone) close();
        else manage(site, id);
    }

    title: !editing ? qsTr("Manage bookmarks") : editingId ? qsTr("Edit bookmark") : qsTr("Add bookmark")
    width: Math.min(570, parent.width - 32)

    FolderDialog {
        id: picker
        title: qsTr("Choose local folder")
        onAccepted: localField.text = decodeURIComponent(selectedFolder.toString().replace(/^file:\/\//, ""))
    }

    Controls.Dialog {
        id: confirm
        objectName: "deleteConfirm"
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        modal: true
        title: qsTr("Delete bookmark?")
        footer: DialogButtons {
            standardButtons: Controls.Dialog.Cancel
            Controls.Button {
                id: confirmButton
                text: qsTr("Delete")
                icon.name: "edit-delete"
                Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.AcceptRole
            }
        }
        // Enter deletes, as in the file list; Escape or Tab to Cancel and Enter keeps it.
        onOpened: confirmButton.forceActiveFocus()
        property var entry
        contentItem: Controls.Label { text: confirm.entry?.name || ""; textFormat: Text.PlainText }
        onAccepted: {
            if (manager.browser.delete_bookmark(entry.id)) manager.manage(entry.site, "");
            else manager.error = manager.browser.siteError;
        }
    }

    component ScopeBox: Controls.ComboBox {
        Layout.fillWidth: true
        Layout.preferredWidth: 250
        model: manager.scopes
        textRole: "name"
        valueRole: "id"
    }

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.largeSpacing
        ColumnLayout {
            visible: !manager.editing
            Layout.fillWidth: true
            ScopeBox {
                id: filter
                Accessible.name: qsTr("Show bookmarks for")
                onActivated: {
                    manager.error = "";
                    list.currentIndex = list.count ? 0 : -1;
                }
            }
            Controls.Frame {
                Layout.fillWidth: true
                padding: 1
                contentItem: ListView {
                    id: list
                    acceptedButtons: Qt.NoButton
                    WheelScroll { target: list }
                    implicitHeight: 236
                    clip: true
                    model: manager.entries
                    Accessible.name: qsTr("Bookmarks")
                    activeFocusOnTab: true
                    keyNavigationEnabled: true
                    Controls.ScrollBar.vertical: Controls.ScrollBar {}
                    Keys.onReturnPressed: manager.visit(manager.selected)
                    delegate: Controls.ItemDelegate {
                        id: row
                        required property int index
                        required property var modelData
                        width: list.width
                        highlighted: ListView.isCurrentItem
                        onClicked: list.currentIndex = index
                        onDoubleClicked: manager.visit(modelData)
                        contentItem: ColumnLayout {
                            Controls.Label {
                                Layout.fillWidth: true
                                text: row.modelData.name
                                textFormat: Text.PlainText
                                elide: Text.ElideRight
                                font.weight: Font.DemiBold
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                text: [row.modelData.localPath ? qsTr("Local: %1").arg(row.modelData.localPath) : "",
                                       row.modelData.remotePath ? qsTr("Remote: %1").arg(row.modelData.remotePath) : ""]
                                    .filter(Boolean).join("    ")
                                textFormat: Text.PlainText
                                elide: Text.ElideMiddle
                            }
                        }
                    }
                    Controls.Label {
                        anchors.centerIn: parent
                        visible: !list.count
                        text: qsTr("No bookmarks in this group")
                    }
                }
            }
            RowLayout {
                Controls.Button { text: qsTr("New…"); icon.name: "list-add"; onClicked: manager.edit(null, false) }
                Controls.Button { text: qsTr("Edit…"); enabled: !!manager.selected; onClicked: manager.edit(manager.selected, false) }
                Controls.Button {
                    text: qsTr("Delete…")
                    enabled: !!manager.selected
                    onClicked: { confirm.entry = manager.selected; confirm.open(); }
                }
                Item { Layout.fillWidth: true }
                Controls.Button { text: qsTr("Open"); enabled: manager.canVisit(manager.selected); onClicked: manager.visit(manager.selected) }
                Controls.Button { text: qsTr("Close"); onClicked: manager.close() }
            }
        }
        ColumnLayout {
            visible: manager.editing
            Layout.fillWidth: true
            Controls.Label { text: qsTr("Save in:") }
            ScopeBox { id: scope; Accessible.name: qsTr("Save in") }
            Controls.Label { text: qsTr("Name:") }
            Controls.TextField {
                id: nameField
                Layout.fillWidth: true
                Accessible.name: qsTr("Bookmark name")
                onAccepted: if (saveButton.enabled) manager.save()
            }
            Controls.Label { text: qsTr("Local folder:") }
            RowLayout {
                Controls.TextField {
                    id: localField
                    Layout.fillWidth: true
                    Accessible.name: qsTr("Local folder")
                    placeholderText: qsTr("Leave unchanged")
                }
                Controls.Button { text: qsTr("Browse…"); onClicked: picker.open() }
            }
            Controls.Label { text: qsTr("Remote folder:") }
            Controls.TextField {
                id: remoteField
                Layout.fillWidth: true
                Accessible.name: qsTr("Remote folder")
                placeholderText: qsTr("Leave unchanged")
            }
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("Enter an absolute path for one or both folders. Leave a field empty to keep that pane where it is.")
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                Controls.Button {
                    id: saveButton
                    text: qsTr("Save")
                    icon.name: "document-save"
                    enabled: nameField.text.trim().length > 0 && (localField.text.length > 0 || remoteField.text.length > 0)
                    onClicked: manager.save()
                }
                Controls.Button {
                    text: qsTr("Cancel")
                    onClicked: manager.standalone ? manager.close() : manager.manage(filter.currentValue, manager.editingId)
                }
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: text.length > 0
            text: manager.error
            textFormat: Text.PlainText
            color: Kirigami.Theme.negativeTextColor
            wrapMode: Text.Wrap
        }
    }
}
