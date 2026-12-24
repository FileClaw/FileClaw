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
    property bool markSelected: false
    readonly property bool selectionVisible: visibleRows.some(item => item.row.id === selectedId)
    // IDs of the rows a search matched, or null to show every row. Their ancestors stay
    // in view for context, and folding is ignored while the filter is set.
    property var filterIds: null
    // Shown in place of the rows when the filter matches none.
    property string emptyText: qsTr("No matches")
    readonly property bool filtering: filterIds !== null
    readonly property var visibleRows: filtering ? filteredRows() : foldedRows()
    // With `movable`, rows below the top level can be dragged before, after or into
    // rows marked `container`, and Alt+Up/Down asks to move the current row.
    property bool movable: false
    // `parent` is the container's ID; `index` counts its other rows, -1 for the end.
    signal moveRequested(string key, string parent, int index)
    signal shiftRequested(string key, int delta)
    // Right click, the Menu key or Shift+F10; `item` and the point place the menu.
    signal menuRequested(string key, Item item, real x, real y)
    // The Delete key on a row below the top level.
    signal deleteRequested(string key)
    property string dragKey: ""
    // Valid only while dropPosition is set.
    property string dropTarget: ""
    // "before", "after", "into" (last) or "first" (into, first)
    property string dropPosition: ""

    function rowIndex(key) {
        return rows.findIndex(row => row.id === key);
    }

    // The container that holds the row at `index`, or null for a top-level row.
    function parentOf(index) {
        for (let i = index - 1; i >= 0; --i)
            if (rows[i].depth < rows[index].depth) return rows[i].id;
        return null;
    }

    function childrenOf(key) {
        const index = rowIndex(key);
        const result = [];
        for (let i = index + 1; index >= 0 && i < rows.length && rows[i].depth > rows[index].depth; ++i)
            if (rows[i].depth === rows[index].depth + 1) result.push(rows[i].id);
        return result;
    }

    // True when `target` is `key` or lies anywhere inside it.
    function contains(key, target) {
        const index = rowIndex(key);
        if (index < 0) return false;
        if (key === target) return true;
        for (let i = index + 1; i < rows.length && rows[i].depth > rows[index].depth; ++i)
            if (rows[i].id === target) return true;
        return false;
    }

    function placement(key, target, position) {
        const from = rowIndex(key), to = rowIndex(target);
        if (from < 0 || to < 0 || parentOf(from) === null || contains(key, target)) return null;
        if (position === "into" || position === "first")
            return rows[to].container ? {parent: target, index: position === "first" ? 0 : -1} : null;
        const parent = parentOf(to);
        if (parent === null) return null;
        const siblings = childrenOf(parent).filter(id => id !== key);
        return {parent, index: siblings.indexOf(target) + (position === "after" ? 1 : 0)};
    }

    function canDrop(key, target, position) {
        return placement(key, target, position) !== null;
    }

    function dropEntry(key, target, position) {
        const place = placement(key, target, position);
        if (place) moveRequested(key, place.parent, place.index);
        return place !== null;
    }

    function rowItem(key) {
        return list.itemAtIndex(visibleRows.findIndex(item => item.row.id === key));
    }

    // `point` is in the list's coordinates.
    function trackDrag(point) {
        // Near an edge, scroll rows that do not fit. ListView's content need not start
        // at 0, so stay between its own top (originY) and bottom.
        const top = list.originY, bottom = list.originY + list.contentHeight - list.height;
        if (bottom > top) {
            if (point.y < Kirigami.Units.gridUnit) list.contentY = Math.max(top, list.contentY - 6);
            else if (point.y > list.height - Kirigami.Units.gridUnit) list.contentY = Math.min(bottom, list.contentY + 6);
        }
        const y = point.y + list.contentY;
        const item = list.itemAt(Math.min(Math.max(point.x, 1), list.width - 1), y);
        let target = "", position = "";
        if (item) {
            const part = (y - item.y) / item.height;
            const entry = item.modelData;
            target = entry.row.id;
            if (!entry.row.container) position = part < 0.5 ? "before" : "after";
            else if (part < 0.25) position = "before";
            else if (part > 0.75) position = entry.branch && !entry.folded ? "first" : "after";
            else position = "into";
            // Nothing goes beside a top-level container: its top edge means first inside.
            if (entry.row.depth === 0 && entry.row.container && position === "before") position = "first";
        } else if (list.count > 0 && y >= list.originY + list.contentHeight) {
            // Blank space below the rows: last in the top-level container.
            const tops = rows.filter(row => row.depth === 0);
            const top = tops[tops.length - 1];
            if (top && top.container) [target, position] = [top.id, "into"];
        }
        if (position && !canDrop(dragKey, target, position)) target = position = "";
        dropTarget = target;
        dropPosition = position;
    }

    function finishDrag() {
        const [key, target, position] = [dragKey, dropTarget, dropPosition];
        dragKey = dropTarget = dropPosition = "";
        // A target's ID may be empty, as My Sites' is: the position says whether there is one.
        if (key && position) dropEntry(key, target, position);
    }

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
        WheelScroll { target: list }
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
        Keys.onPressed: event => {
            if (!currentItem) return;
            const key = currentItem.modelData.row.id;
            if (tree.movable && event.modifiers === Qt.AltModifier && (event.key === Qt.Key_Up || event.key === Qt.Key_Down)) {
                if (key !== tree.selectedId) tree.chosen(key);
                tree.shiftRequested(key, event.key === Qt.Key_Up ? -1 : 1);
                event.accepted = true;
            } else if (event.key === Qt.Key_Delete && event.modifiers === Qt.NoModifier && currentItem.modelData.row.depth > 0) {
                if (key !== tree.selectedId) tree.chosen(key);
                tree.deleteRequested(key);
                event.accepted = true;
            } else if (event.key === Qt.Key_Menu || (event.key === Qt.Key_F10 && event.modifiers === Qt.ShiftModifier)) {
                if (key !== tree.selectedId) tree.chosen(key);
                tree.menuRequested(key, currentItem, currentItem.width / 2, currentItem.height / 2);
                event.accepted = true;
            }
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
            readonly property string dropHere: tree.dropPosition && tree.dropTarget === entry.id ? tree.dropPosition : ""
            background: Rectangle {
                radius: 3
                color: node.highlighted ? tree.palette.highlight :
                    node.hovered || node.dropHere === "into" || node.dropHere === "first"
                        ? Qt.alpha(tree.palette.highlight, 0.13) : "transparent"
                border.color: node.dropHere === "into" || node.dropHere === "first" ||
                              (list.activeFocus && node.ListView.isCurrentItem) ? tree.palette.highlight : "transparent"
                opacity: tree.dragKey === node.entry.id ? 0.5 : 1
            }
            // Where a dragged row would land: a line before or after this row.
            Rectangle {
                visible: node.dropHere === "before" || node.dropHere === "after" || node.dropHere === "first"
                x: node.dropHere === "first" ? node.leftPadding + 19 : node.leftPadding
                width: node.width - x
                height: 2
                y: node.dropHere === "before" ? 0 : node.height - height
                color: tree.palette.highlight
            }
            DragHandler {
                target: null
                enabled: tree.movable && !tree.filtering && node.entry.depth > 0
                onActiveChanged: {
                    if (active) tree.dragKey = node.entry.id;
                    else tree.finishDrag();
                }
                onCentroidChanged: if (active) tree.trackDrag(node.mapToItem(list, centroid.position.x, centroid.position.y))
            }
            TapHandler {
                acceptedButtons: Qt.RightButton
                onTapped: (point, button) => {
                    list.currentIndex = node.index;
                    list.forceActiveFocus();
                    if (node.entry.id !== tree.selectedId) tree.chosen(node.entry.id);
                    tree.menuRequested(node.entry.id, node, point.position.x, point.position.y);
                }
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
                    text: node.entry.name + (node.highlighted && tree.markSelected ? " *" : "")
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
