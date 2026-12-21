import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts

Controls.Dialog {
    id: editChangedDialog
    objectName: "editChangedDialog"
    required property var owner
    property string submissionError: ""
    property var entry: null
    parent: Controls.Overlay.overlay
    anchors.centerIn: parent
    modal: true
    width: Math.min(520, parent.width - 32)
    title: qsTr("File has changed")
    signal decided(bool upload, bool finish)
    // Dismissal leaves the edit pending. Only explicit decisions reach the backend.
    // All three are actions so they keep this order: Cancel, No, Upload. Upload must
    // stay open when the queue refuses it, so it cannot be the dialog's accept button.
    footer: DialogButtons {
        Controls.Button {
            objectName: "cancelEdit"
            text: qsTr("Cancel")
            icon.name: "dialog-cancel"
            Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
            onClicked: editChangedDialog.close()
        }
        Controls.Button {
            objectName: "declineUpload"
            text: finishBox.checked ? qsTr("Discard local copy") : qsTr("No")
            Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
            onClicked: {
                editChangedDialog.owner.decline_edit(editChangedDialog.entry.edit, finishBox.checked);
                editChangedDialog.close();
                editChangedDialog.decided(false, finishBox.checked);
            }
        }
        Controls.Button {
            objectName: "confirmUpload"
            text: qsTr("Upload")
            Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
            onClicked: {
                const dialog = editChangedDialog;
                if (!dialog.owner.upload_edited_file(dialog.entry.edit, finishBox.checked)) {
                    dialog.submissionError = dialog.owner.queueReady
                        ? dialog.owner.transferError || qsTr("Could not queue the upload. Please try again.")
                        : qsTr("The transfer queue is unavailable. Your local copy is still open.");
                    return;
                }
                dialog.close();
                dialog.decided(true, finishBox.checked);
            }
        }
    }
    onAboutToShow: {
        finishBox.checked = false;
        submissionError = "";
    }
    contentItem: ColumnLayout {
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: editChangedDialog.entry
                  ? qsTr("A file opened for editing has been changed.") + "\n\n"
                    + qsTr("File: %1").arg(editChangedDialog.entry.name) + "\n"
                    + qsTr("Server: %1").arg(editChangedDialog.entry.site) + "\n"
                    + qsTr("Remote file: %1").arg(editChangedDialog.entry.remote) + "\n\n"
                    + qsTr("Upload this file back to the server?")
                  : ""
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: text.length > 0
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: editChangedDialog.submissionError
        }
        Controls.CheckBox {
            id: finishBox
            objectName: "finishEditing"
            text: qsTr("Finish editing")
            Controls.ToolTip.visible: hovered
            Controls.ToolTip.text: qsTr("Stop watching the file and delete the downloaded copy.")
        }
    }
}
