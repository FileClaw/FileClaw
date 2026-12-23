import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

DialogGroup {
    page: "debug"
    property alias level: debugLevel.currentIndex
    property alias showMenu: debugMenu.checked
    property alias raw: rawListing.checked
    component Hint: Controls.Label {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        color: Qt.alpha(palette.windowText, 0.76)
    }
    title: qsTr("Debugging settings")
    ColumnLayout {
        width: parent.width
        Controls.CheckBox {
            id: debugMenu
            text: qsTr("Show debug menu")
        }
        Hint { text: qsTr("Adds a Debug menu with the settings below and commands to copy or clear the message log and open the settings and transfer queue folders.") }
        RowLayout {
            Layout.topMargin: Kirigami.Units.largeSpacing
            Controls.Label { text: qsTr("Debug information in message log:") }
            Controls.ComboBox {
                id: debugLevel
                Accessible.name: qsTr("Debug information in message log")
                model: [qsTr("0 - None"), qsTr("1 - Warning"), qsTr("2 - Info"), qsTr("3 - Verbose"), qsTr("4 - Debug")]
            }
        }
        Hint {
            text: [qsTr("Shows nothing beyond the usual status, warning and error messages."),
                   qsTr("Adds failed connection attempts, failed listings and transfers, and warnings from the SSH library."),
                   qsTr("Adds each step of connecting and the commands sent: listings, transfers, folders created, renamed and deleted, with how long they took."),
                   qsTr("Adds details such as the TCP addresses, resolved paths and transfer channels."),
                   qsTr("Adds symbolic link previews, SFTP response codes, timings and SSH and SFTP library messages for this tab.")][debugLevel.currentIndex] ?? ""
        }
        Hint {
            text: qsTr("The higher the debug level, the more information will be displayed in the message log. Displaying debug information has a negative impact on performance.")
        }
        Hint { text: qsTr("If reporting bugs, please provide logs with \"Verbose\" logging level. Debug lines name servers and paths; review them before sharing.") }
        Controls.CheckBox {
            id: rawListing
            Layout.topMargin: Kirigami.Units.largeSpacing
            text: qsTr("Show raw directory listing")
        }
        Hint { text: qsTr("Logs each line of the server's own directory listing (ls -l style). Reading them takes one extra request per listing.") }
    }
}
