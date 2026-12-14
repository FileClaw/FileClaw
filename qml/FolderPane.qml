import QtQuick
import QtQuick.Layouts

FocusScope {
    id: pane
    required property FolderHistory history
    default property alias content: layout.data
    readonly property bool hovered: pointer.hovered

    HoverHandler { id: pointer }
    ColumnLayout {
        id: layout
        anchors.fill: parent
        spacing: 0
    }

    // Observe thumb presses without covering child controls and their cursors.
    Item {
        anchors.fill: parent
        PointHandler {
            acceptedButtons: Qt.BackButton | Qt.ForwardButton
            onActiveChanged: if (active) pane.history.move(point.pressedButtons & Qt.BackButton
                                                          ? Qt.BackButton : Qt.ForwardButton)
        }
    }
}
