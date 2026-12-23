import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Asks what to do with a remote file that is already open for editing, one file at a time.
Controls.Dialog {
    id: dialog
    objectName: "alreadyEditingDialog"
    property var entry: null
    property var waiting: []
    signal reopen(var entry)
    signal editAnew(var entry)
    signal finished()

    function ask(entries) {
        waiting = waiting.concat(entries);
        next();
    }
    function next() {
        if (visible) return;
        if (!waiting.length) {
            if (entry) finished();
            entry = null;
            return;
        }
        entry = waiting[0];
        waiting = waiting.slice(1);
        // Reopening loses nothing, so it is the choice to start from.
        (entry.canReopen ? reopenChoice : anewChoice).checked = true;
        open();
    }

    parent: Controls.Overlay.overlay
    anchors.centerIn: parent
    modal: true
    closePolicy: Controls.Popup.CloseOnEscape
    width: Math.min(460, parent.width - 32)
    title: qsTr("Selected file already being edited")
    footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
    onAccepted: if (reopenChoice.checked) reopen(entry); else editAnew(entry)
    onClosed: Qt.callLater(next)
    contentItem: ColumnLayout {
        spacing: Kirigami.Units.largeSpacing
        Controls.Label { text: qsTr("The selected file is already being edited:") }
        Controls.Label {
            objectName: "editedName"
            Layout.fillWidth: true
            elide: Text.ElideMiddle
            textFormat: Text.PlainText
            text: dialog.entry?.name ?? ""
        }
        Controls.Label { text: qsTr("Action to perform:") }
        Controls.RadioButton {
            id: reopenChoice
            objectName: "reopenLocal"
            enabled: !!dialog.entry?.canReopen
            text: qsTr("Reopen local file")
        }
        Controls.RadioButton {
            id: anewChoice
            objectName: "editAnew"
            // Not while the copy is being uploaded.
            enabled: !!dialog.entry?.canDiscard
            text: qsTr("Discard local file then download and edit file anew")
        }
    }
}
