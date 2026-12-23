import QtQuick
import QtQuick.Controls as Controls

// Asks before quitting stops transfers that are running.
Controls.Dialog {
    anchors.centerIn: parent
    modal: true
    width: Math.min(540, parent.width - 32)
    title: qsTr("Cancel active transfers and quit?")
    footer: DialogButtons { standardButtons: Controls.Dialog.Yes | Controls.Dialog.Cancel }
    contentItem: Controls.Label {
        wrapMode: Text.Wrap
        text: qsTr("Waiting jobs will be saved. Finalizing transfers will finish.") + "\n\n" + qsTr("Quit anyway?")
    }
}
