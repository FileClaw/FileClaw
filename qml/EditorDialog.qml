import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

// A window-colored work surface keeps the navigation tree and input fields distinct.
Controls.Dialog {
    id: editor
    modal: true
    anchors.centerIn: parent
    padding: 14
    background: Kirigami.ShadowedRectangle {
        color: editor.palette.window
        radius: Kirigami.Units.cornerRadius
        shadow.size: radius * 2
        shadow.yOffset: 1
        shadow.color: Qt.rgba(0, 0, 0, 0.3)
        border.width: 1
        border.color: Qt.alpha(editor.palette.windowText, 0.22)
    }
}
