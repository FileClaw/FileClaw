import QtQuick
import QtQuick.Controls as Controls

// The connection message log. The main window shows it above the file lists,
// next to the transfer queue or as a tab in the queue pane.
Controls.ScrollView {
    id: log
    property string text
    Controls.TextArea {
        Accessible.name: qsTr("Connection messages")
        textFormat: TextEdit.PlainText
        text: log.text
        readOnly: true
        selectByMouse: true
        wrapMode: Text.Wrap
        onTextChanged: cursorPosition = length
    }
}
