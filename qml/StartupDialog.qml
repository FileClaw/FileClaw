import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Asks once, when quitting with several tabs open, what the next start should do with tabs.
Controls.Dialog {
    id: dialog
    objectName: "startupDialog"
    property int tabs: 0
    signal chosen(bool restoreTabs, bool connect)

    anchors.centerIn: parent
    modal: true
    closePolicy: Controls.Popup.CloseOnEscape
    width: Math.min(460, parent.width - 32)
    title: qsTr("Reopen tabs next time?")
    footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
    // What happens without an answer is the choice to start from.
    onAboutToShow: reopen.checked = true
    onAccepted: chosen(!fresh.checked, connect.checked)
    contentItem: ColumnLayout {
        spacing: Kirigami.Units.largeSpacing
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            text: qsTr("You have %1 tabs open. The next time FileClaw starts:").arg(dialog.tabs)
        }
        Controls.RadioButton { id: reopen; objectName: "reopenTabs"; text: qsTr("Reopen the tabs") }
        Controls.RadioButton { id: connect; objectName: "reopenAndConnect"; text: qsTr("Reopen the tabs and log in to saved sites") }
        Controls.Label {
            Layout.fillWidth: true
            Layout.leftMargin: connect.contentItem.leftPadding + connect.leftPadding
            Layout.topMargin: -Kirigami.Units.largeSpacing
            wrapMode: Text.Wrap
            opacity: 0.7
            text: qsTr("Asks at startup for passwords that aren't saved")
        }
        Controls.RadioButton { id: fresh; objectName: "startFresh"; text: qsTr("Start with one empty tab") }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            opacity: 0.7
            text: qsTr("FileClaw asks this once. You can change it in Settings → Interface.")
        }
    }
}
