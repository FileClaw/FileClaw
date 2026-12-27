pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQml.Models

PaneMenu {
    id: menu
    required property var headings
    property int hiddenColumns: 0
    required property bool sidePadding
    required property bool automatic
    // Only lists that count what folders hold offer to show it.
    property bool countsFolders: false
    property bool folderCounts: true
    signal folderCountsRequested(bool shown)
    signal paddingRequested(bool padded)
    signal modeRequested(bool automatic)
    signal resetRequested()

    Controls.ButtonGroup { id: modes }
    component WidthOption: Controls.MenuItem {
        id: option
        required property bool automatic
        checkable: true
        checked: menu.automatic === automatic
        Controls.ButtonGroup.group: modes
        onTriggered: menu.modeRequested(automatic)
        indicator: Controls.RadioButton {
            x: option.mirrored ? option.width - width - option.rightPadding : option.leftPadding
            y: (option.height - height) / 2
            checked: option.checked
            focusPolicy: Qt.NoFocus
            Accessible.ignored: true
            onClicked: option.click()
        }
    }

    function shown(column) {
        return column === 0 || !(hiddenColumns & (1 << column));
    }

    Instantiator {
        model: menu.headings
        delegate: Controls.MenuItem {
            required property string modelData
            required property int index
            text: modelData
            enabled: index !== 0
            checkable: true
            checked: menu.shown(index)
            onTriggered: menu.hiddenColumns ^= 1 << index
        }
        onObjectAdded: (index, item) => menu.insertItem(index, item)
        onObjectRemoved: (index, item) => menu.removeItem(item)
    }
    Controls.MenuSeparator {}
    Controls.MenuItem {
        text: qsTr("Show All Columns")
        enabled: menu.hiddenColumns !== 0
        onTriggered: menu.hiddenColumns = 0
    }
    Controls.MenuSeparator {}
    Controls.MenuItem {
        text: qsTr("Side Padding")
        checkable: true
        checked: menu.sidePadding
        onTriggered: menu.paddingRequested(checked)
    }
    Controls.MenuItem {
        objectName: "folderCounts"
        text: qsTr("Show Number of Items in Folders")
        visible: menu.countsFolders
        height: visible ? implicitHeight : 0
        checkable: true
        checked: menu.folderCounts
        onTriggered: menu.folderCountsRequested(checked)
    }
    WidthOption { text: qsTr("Automatic Column Widths"); automatic: true }
    WidthOption { text: qsTr("Custom Column Widths"); automatic: false }
    Controls.MenuSeparator {}
    Controls.MenuItem {
        text: qsTr("Reset Columns to Defaults")
        onTriggered: menu.resetRequested()
    }
}
