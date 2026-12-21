import QtQuick
import QtQuick.Controls as Controls

// One confirmation covers both risks. Cancelling leaves no permission to discard edits.
Controls.Dialog {
    id: dialog
    required property var names
    required property bool running
    anchors.centerIn: parent
    modal: true
    width: Math.min(540, parent.width - 32)
    title: running ? qsTr("Cancel active transfers and quit?") : qsTr("Changes haven’t been uploaded")
    footer: DialogButtons { standardButtons: Controls.Dialog.Yes | Controls.Dialog.Cancel }
    contentItem: Controls.Label {
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        text: (dialog.names.length ? qsTr("Quitting will delete these local copies and any changes you haven’t uploaded.")
              + "\n\n" + dialog.names.join("\n") + "\n\n" : "")
              + (dialog.running ? qsTr("Waiting jobs will be saved. Finalizing transfers will finish.") + "\n\n" : "")
              + qsTr("Quit anyway?")
    }
}
