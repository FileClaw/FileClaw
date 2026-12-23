import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The Quick Search bar above a file list's status line. The list shows only the entries whose
// names contain the text, or match it when it has * or ? wildcards.
RowLayout {
    id: bar

    property alias text: field.text
    readonly property bool fieldFocused: field.activeFocus
    // Expands the bar to a search of the folders below; null where there is none.
    property Controls.Action fullSearch: null
    // Down, Return or Enter in the field: move to the file list.
    signal leave()
    // The close button or Escape.
    signal closed()

    function activate() {
        field.forceActiveFocus();
        field.selectAll();
    }
    function clear() {
        field.clear();
    }

    spacing: Kirigami.Units.smallSpacing
    Layout.fillWidth: true
    Layout.margins: Kirigami.Units.smallSpacing

    Controls.Label {
        text: qsTr("Quick Search:")
    }
    Controls.TextField {
        id: field
        objectName: "quickSearchField"
        Layout.fillWidth: true
        Accessible.name: qsTr("Quick Search")
        placeholderText: qsTr("Filter by name, such as report or *.txt")
        Controls.ToolTip.text: qsTr("Shows the entries whose names contain this text. With * (any characters) or ? (one character), the whole name must match.")
        Controls.ToolTip.visible: hovered && !text
        Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
        Keys.onDownPressed: bar.leave()
        Keys.onReturnPressed: bar.leave()
        Keys.onEnterPressed: bar.leave()
        Keys.onEscapePressed: bar.closed()
    }
    Controls.ToolButton {
        objectName: "quickSearchExpand"
        visible: !!bar.fullSearch
        enabled: bar.fullSearch?.enabled ?? false
        icon.name: "arrow-down"
        display: Controls.AbstractButton.IconOnly
        text: qsTr("Search in subfolders")
        Accessible.name: text
        Controls.ToolTip.text: text
        Controls.ToolTip.visible: hovered
        Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
        onClicked: bar.fullSearch.trigger()
    }
    Controls.ToolButton {
        icon.name: "dialog-close"
        display: Controls.AbstractButton.IconOnly
        text: qsTr("Close Quick Search")
        Accessible.name: text
        Controls.ToolTip.text: text
        Controls.ToolTip.visible: hovered
        Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
        onClicked: bar.closed()
    }
}
