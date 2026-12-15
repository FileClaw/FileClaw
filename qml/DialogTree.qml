pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Rows are in depth-first order. An entry's stable ID survives folding and sorting.
Controls.Control {
    id: tree

    required property var rows
    required property string selectedId
    required property string description
    signal chosen(string key)
    property var collapsed: []
    // Each row's `icon` beside its name; off for lists of plain categories.
    property bool showIcons: true
    readonly property bool selectionVisible: visibleRows.some(item => item.row.id === selectedId)
    // IDs of the rows a search matched, or null to show every row. Their ancestors stay
    // in view for context, and folding is ignored while the filter is set.
    property var filterIds: null
    // Shown in place of the rows when the filter matches none.
    property string emptyText: qsTr("No matches")
    readonly property bool filtering: filterIds !== null
    readonly property var visibleRows: filtering ? filteredRows() : foldedRows()

    function filteredRows() {
        const matched = new Set(filterIds);
        const keep = rows.map(row => matched.has(row.id));
        // Walking back from a kept row, the next shallower row is its parent.
        let needed = -1;
        for (let i = rows.length - 1; i >= 0; --i) {
            if (keep[i]) needed = rows[i].depth;
            else if (rows[i].depth < needed) {
                keep[i] = true;
                needed = rows[i].depth;
            }
        }
        const kept = rows.filter((row, i) => keep[i]);
        return kept.map((row, i) => ({row, branch: i + 1 < kept.length && kept[i + 1].depth > row.depth, folded: false}));
    }

    function foldedRows() {
        const result = [];
        const hidden = new Set(collapsed);
        let skipDepth = -1;
        for (let i = 0; i < rows.length; ++i) {
            const row = rows[i];
            if (skipDepth >= 0 && row.depth > skipDepth) continue;
            const branch = i + 1 < rows.length && rows[i + 1].depth > row.depth;
            const folded = branch && hidden.has(row.id);
            result.push({row, branch, folded});
            skipDepth = folded ? row.depth : -1;
        }
        return result;
    }

    function reveal(key) {
        const index = rows.findIndex(row => row.id === key);
        if (index < 0) return;
        let depth = rows[index].depth;
        const ancestors = [];
        for (let i = index - 1; i >= 0 && depth > 0; --i) {
            if (rows[i].depth < depth) {
                ancestors.push(rows[i].id);
                --depth;
            }
        }
        if (ancestors.some(id => collapsed.includes(id)))
            collapsed = collapsed.filter(id => !ancestors.includes(id));
        list.currentIndex = visibleRows.findIndex(item => item.row.id === key);
        if (list.currentIndex >= 0) list.positionViewAtIndex(list.currentIndex, ListView.Contain);
    }

    function toggle(item) {
        if (!item.branch || filtering) return;
        collapsed = item.folded ? collapsed.filter(id => id !== item.row.id) : collapsed.concat(item.row.id);
        list.currentIndex = visibleRows.findIndex(node => node.row.id === item.row.id);
    }

    onSelectedIdChanged: Qt.callLater(reveal, selectedId)
    onRowsChanged: Qt.callLater(reveal, selectedId)
    onFilterIdsChanged: Qt.callLater(reveal, selectedId)
    Layout.fillHeight: true
    Layout.fillWidth: true
    padding: 4
    background: Rectangle {
        color: tree.palette.base
        radius: Kirigami.Units.smallSpacing
        border.color: list.activeFocus ? tree.palette.highlight : Qt.alpha(tree.palette.windowText, 0.32)
    }
    contentItem: ListView {
        id: list
        acceptedButtons: Qt.NoButton
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        activeFocusOnTab: true
        Accessible.name: tree.description
        model: tree.visibleRows
        Controls.ScrollBar.vertical: Controls.ScrollBar { id: scroll }
        Controls.Label {
            anchors.fill: parent
            anchors.margins: Kirigami.Units.largeSpacing
            visible: list.count === 0 && tree.filtering
            text: tree.emptyText
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            color: Qt.alpha(tree.palette.text, 0.6)
        }
        Keys.onReturnPressed: if (currentItem) tree.chosen(currentItem.modelData.row.id)
        Keys.onSpacePressed: if (currentItem) tree.chosen(currentItem.modelData.row.id)
        Keys.onLeftPressed: {
            if (!currentItem) return;
            const item = currentItem.modelData;
            if (item.branch && !item.folded) tree.toggle(item);
            else if (item.row.depth > 0) {
                let i = currentIndex - 1;
                while (i > 0 && tree.visibleRows[i].row.depth >= item.row.depth) --i;
                currentIndex = i;
            }
        }
        Keys.onRightPressed: {
            if (!currentItem) return;
            const item = currentItem.modelData;
            if (item.folded) tree.toggle(item);
            else if (item.branch) incrementCurrentIndex();
        }
        delegate: Controls.ItemDelegate {
            id: node
            required property var modelData
            required property int index
            readonly property var entry: modelData.row
            width: list.width - (scroll.visible ? scroll.width : 0)
            highlighted: entry.id === tree.selectedId
            leftPadding: 2 + Math.min(Math.floor(list.width / 2), entry.depth * 19)
            rightPadding: 4
            topPadding: 4
            bottomPadding: 4
            focusPolicy: Qt.NoFocus
            Accessible.name: entry.name
            Accessible.onPressAction: clicked()
            onClicked: {
                list.currentIndex = index;
                list.forceActiveFocus();
                tree.chosen(entry.id);
            }
            background: Rectangle {
                radius: 3
                color: node.highlighted ? tree.palette.highlight :
                    node.hovered ? Qt.alpha(tree.palette.highlight, 0.13) : "transparent"
                border.color: list.activeFocus && node.ListView.isCurrentItem ? tree.palette.highlight : "transparent"
            }
            // Join each child to the disclosure arrow in its parent column.
            Rectangle {
                visible: node.entry.depth > 0
                x: node.leftPadding - 11
                width: 1
                height: tree.visibleRows[node.index + 1]?.row.depth >= node.entry.depth ? node.height : node.height / 2
                color: Qt.alpha(node.highlighted ? tree.palette.highlightedText : tree.palette.text, 0.28)
                Rectangle {
                    y: node.height / 2
                    height: 1
                    width: node.modelData.branch ? 9 : 23
                    color: parent.color
                }
            }
            contentItem: RowLayout {
                spacing: 4
                Kirigami.Icon {
                    Layout.preferredWidth: 16
                    Layout.preferredHeight: 20
                    source: node.modelData.folded ? "arrow-right" : "arrow-down"
                    opacity: node.modelData.branch && !tree.filtering ? 1 : 0
                    selected: node.highlighted
                    MouseArea {
                        anchors.fill: parent
                        enabled: node.modelData.branch && !tree.filtering
                        onClicked: tree.toggle(node.modelData)
                    }
                }
                Kirigami.Icon {
                    visible: tree.showIcons
                    source: node.entry.icon
                    Layout.preferredWidth: 18
                    Layout.preferredHeight: 18
                    selected: node.highlighted
                }
                Controls.Label {
                    Layout.fillWidth: true
                    text: node.entry.name
                    textFormat: Text.PlainText
                    color: node.highlighted ? tree.palette.highlightedText : tree.palette.text
                    elide: Text.ElideRight
                    Controls.ToolTip.visible: truncated && node.hovered
                    Controls.ToolTip.text: text
                }
            }
        }
    }
}
