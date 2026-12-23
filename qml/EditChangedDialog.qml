import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Asks once for each save of a remote file opened for editing. After No the local copy
// stays, and the next save asks again, unless editing is finished.
Controls.Dialog {
    id: editChangedDialog
    objectName: "editChangedDialog"
    required property var owner
    property string submissionError: ""
    property var entry: null
    property bool answered: false
    parent: Controls.Overlay.overlay
    anchors.centerIn: parent
    modal: true
    // It opens while another program is in front, so the click that comes back to FileClaw
    // must not dismiss it unanswered.
    closePolicy: Controls.Popup.CloseOnEscape
    width: Math.min(460, parent.width - 32)
    title: qsTr("File has changed")

    function answer(send) {
        answered = send(entry.edit, finishBox.checked);
        if (answered) close();
    }
    // Both are actions: Yes must stay open when the queue refuses the upload, so it cannot
    // be the dialog's accept button.
    footer: DialogButtons {
        Controls.Button {
            objectName: "declineUpload"
            text: qsTr("No")
            icon.name: "dialog-cancel"
            Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
            onClicked: editChangedDialog.answer((edit, finish) => {
                editChangedDialog.owner.decline_edit(edit, finish);
                return true;
            })
        }
        Controls.Button {
            objectName: "confirmUpload"
            text: qsTr("Yes")
            icon.name: "dialog-ok-apply"
            Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
            onClicked: editChangedDialog.answer((edit, finish) => {
                const owner = editChangedDialog.owner;
                if (owner.upload_edited_file(edit, finish)) return true;
                editChangedDialog.submissionError = owner.queueReady
                    ? owner.transferError || qsTr("Could not queue the upload. Please try again.")
                    : qsTr("The transfer queue is unavailable. Your local copy is still open.");
                return false;
            })
        }
    }
    onAboutToShow: {
        answered = false;
        finishBox.checked = false;
        submissionError = "";
    }
    // Closing without an answer is a No that never deletes the local copy.
    onAboutToHide: if (!answered) owner.decline_edit(entry.edit, false)
    contentItem: ColumnLayout {
        spacing: Kirigami.Units.largeSpacing
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            text: qsTr("A file previously opened has been changed.")
        }
        GridLayout {
            columns: 2
            columnSpacing: Kirigami.Units.largeSpacing
            component Value: Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.WrapAtWordBoundaryOrAnywhere
                textFormat: Text.PlainText
            }
            Controls.Label { text: qsTr("Filename:"); Layout.alignment: Qt.AlignTop }
            Value { text: editChangedDialog.entry?.name ?? "" }
            Controls.Label { text: qsTr("Server:"); Layout.alignment: Qt.AlignTop }
            Value { text: editChangedDialog.entry ? "sftp://" + editChangedDialog.entry.site : "" }
            Controls.Label { text: qsTr("Remote path:"); Layout.alignment: Qt.AlignTop }
            Value {
                objectName: "remoteFolder"
                readonly property string remote: editChangedDialog.entry?.remote ?? ""
                text: remote.slice(0, remote.lastIndexOf("/")) || "/"
            }
        }
        Kirigami.Separator { Layout.fillWidth: true }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            text: qsTr("Upload this file back to the server?")
        }
        Controls.CheckBox {
            id: finishBox
            objectName: "finishEditing"
            text: qsTr("Finish editing and delete local file")
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: text.length > 0
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            color: Kirigami.Theme.negativeTextColor
            text: editChangedDialog.submissionError
        }
    }
}
