import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Edit → Clear private data. The window does the clearing when `cleared` is emitted.
Controls.Dialog {
    id: dialog
    function resultMessage(failures, notes) {
        const status = failures.length ? qsTr("Could not clear %1.").arg(failures.join(", "))
            : notes.length ? qsTr("Clear request processed.") : qsTr("Private data cleared.");
        return [status].concat(notes).join(" ");
    }

    signal cleared(bool quickconnect, bool reconnect, bool sites, bool queue)

    anchors.centerIn: parent
    width: Math.min(420, parent ? parent.width - 32 : 420)
    modal: true
    title: qsTr("Clear private data")
    footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
    readonly property bool anything: quickconnect.checked || reconnect.checked || sites.checked || queue.checked

    onAboutToShow: {
        for (const box of [quickconnect, reconnect, sites, queue]) box.checked = false;
    }
    onAnythingChanged: standardButton(Controls.Dialog.Ok).enabled = anything
    Component.onCompleted: standardButton(Controls.Dialog.Ok).enabled = false
    onAccepted: cleared(quickconnect.checked, reconnect.checked, sites.checked, queue.checked)

    contentItem: ColumnLayout {
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            text: qsTr("Select the private data you would like to delete.")
        }
        DialogGroup {
            Layout.fillWidth: true
            title: qsTr("Categories to clear")
            ColumnLayout {
                width: parent.width
                Controls.CheckBox { id: quickconnect; text: qsTr("Quickconnect history") }
                Controls.CheckBox { id: reconnect; text: qsTr("Reconnect information") }
                Controls.CheckBox { id: sites; text: qsTr("Site Manager entries") }
                Controls.CheckBox { id: queue; text: qsTr("Transfer queue") }
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: sites.checked || queue.checked
            wrapMode: Text.Wrap
            color: Kirigami.Theme.neutralTextColor
            text: [sites.checked ? qsTr("All sites, folders and bookmarks are deleted, with their saved passwords. This cannot be undone.") : "",
                   queue.checked ? qsTr("Transfers that are running keep going; everything else leaves the queue. Files on disk and on servers are not touched.") : ""]
                .filter(Boolean).join(" ")
        }
    }
}
