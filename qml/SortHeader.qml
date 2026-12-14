import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Controls.AbstractButton {
    id: heading
    required property int index
    required property bool sorted
    required property bool ascending
    required property bool numeric

    padding: Kirigami.Units.smallSpacing
    implicitHeight: contentItem.implicitHeight + 2 * padding
    Accessible.description: sorted ? (ascending ? qsTr("Ascending") : qsTr("Descending")) : ""
    background: Rectangle {
        color: heading.hovered || heading.visualFocus ? Kirigami.Theme.highlightColor : "transparent"
        opacity: 0.25
    }
    contentItem: RowLayout {
        spacing: Kirigami.Units.smallSpacing
        Controls.Label {
            Layout.fillWidth: true
            text: heading.text
            horizontalAlignment: heading.numeric ? Text.AlignRight : Text.AlignLeft
            elide: Text.ElideRight
        }
        Kirigami.Icon {
            visible: heading.sorted
            source: heading.ascending ? "arrow-up" : "arrow-down"
            Layout.preferredWidth: Kirigami.Units.iconSizes.small
            Layout.preferredHeight: Layout.preferredWidth
        }
    }
    Kirigami.Separator { anchors.right: parent.right; height: parent.height; width: 1 }
}
