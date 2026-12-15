import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Controls.GroupBox {
    id: group
    // The settings page that shows this group; the page search reads its text.
    property string page: ""
    Layout.fillWidth: true
    padding: Kirigami.Units.largeSpacing + Kirigami.Units.smallSpacing
    topPadding: implicitLabelHeight + Kirigami.Units.largeSpacing

    label: Controls.Label {
        x: group.padding - leftPadding
        leftPadding: Kirigami.Units.smallSpacing
        rightPadding: leftPadding
        text: group.title
        font.weight: Font.DemiBold
        background: Rectangle { color: group.palette.window }
    }
    background: Rectangle {
        y: Math.round(group.implicitLabelHeight / 2)
        height: group.height - y
        color: "transparent"
        radius: Kirigami.Units.smallSpacing
        border.color: Qt.alpha(group.palette.windowText, 0.26)
    }
}
