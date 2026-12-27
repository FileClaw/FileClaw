pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Rectangle {
    id: header
    // Rows as an array, or rowCount and rowAt for a model that builds rows on demand.
    property var rows: []
    property int rowCount: rows.length
    property var rowAt: row => rows[row]
    required property var cellText
    // The rows' font, which the column widths follow.
    property font rowFont: Kirigami.Theme.defaultFont
    property int firstColumnIconWidth: 0
    required property var headings
    required property var defaults // Zero widths share the remaining space.
    required property Flickable view
    required property int sortColumn
    required property bool ascending
    required property int numericColumn
    required property string sortLabel
    property int minimumFlexible: 100
    property alias hiddenColumns: menu.hiddenColumns
    property alias countsFolders: menu.countsFolders
    property alias folderCounts: menu.folderCounts
    signal folderCountsRequested(bool shown)
    property string savedLayout: ""
    signal sortRequested(int column)
    signal layoutReset()

    readonly property int sideInset: layoutData.padded ? 20 : 0
    Layout.leftMargin: sideInset
    Layout.rightMargin: sideInset
    Layout.fillWidth: true
    implicitHeight: strip.implicitHeight
    color: Kirigami.Theme.alternateBackgroundColor
    clip: true

    readonly property var layoutData: {
        const identity = headings.map((_, i) => i);
        if (savedLayout) {
            try {
                const data = JSON.parse(savedLayout);
                if (Array.isArray(data.order) && data.order.length === identity.length
                    && identity.every(i => data.order.includes(i))
                    && Array.isArray(data.widths) && data.widths.length === identity.length
                    && data.widths.every(w => Number.isInteger(w) && w >= 0 && w <= 8192))
                    return data;
            } catch (error) {
                // Ignore a malformed preference.
            }
        }
        return { order: identity, widths: defaults.slice(0, identity.length), automatic: true };
    }
    readonly property var order: layoutData.order
    // Older layouts stored zero for columns that still stretched with the view.
    readonly property bool automatic: layoutData.automatic ?? layoutData.widths.includes(0)

    function save(changes) {
        savedLayout = JSON.stringify(Object.assign({}, layoutData, changes));
    }

    function customWidths() {
        return widths.map((w, i) => w || layoutData.widths[i] || minimumFlexible);
    }

    // Bound the work on large folders and during queue progress updates.
    readonly property var preferred: {
        if (!automatic) return [];
        return headings.map((title, column) => {
            if (!defaults[column]) return 0;
            const label = metrics.advanceWidth(title) + 2 * Kirigami.Units.smallSpacing
                + (sortColumn === column ? Kirigami.Units.iconSizes.small + Kirigami.Units.smallSpacing : 0);
            return Math.min(8192, Math.ceil(Math.max(defaults[column], label, contentWidthFor(column, 256))));
        });
    }
    readonly property var widths: {
        const sizes = automatic ? preferred.slice() : layoutData.widths.slice();
        let available = width;
        const flexible = [];
        for (let i = 0; i < sizes.length; ++i) {
            if (!menu.shown(i)) sizes[i] = 0;
            else if (sizes[i]) available -= sizes[i];
            else flexible.push(i);
        }
        // A column shown on its own keeps its longest entry readable: a narrow view scrolls
        // sideways instead of cutting every name off.
        const alone = sizes.filter((size, column) => menu.shown(column)).length === 1;
        flexible.forEach((column, i) => {
            sizes[column] = Math.max(minimumFlexible, Math.floor(available / (flexible.length - i)));
            if (alone) sizes[column] = Math.max(sizes[column], Math.min(8192, Math.ceil(contentWidthFor(column, 256))));
            available -= sizes[column];
        });
        return sizes;
    }
    readonly property int totalWidth: widths.reduce((a, b) => a + b, 0)
    function resize(column, size, initial) {
        const sizes = initial.slice();
        sizes[column] = Math.max(48, Math.min(8192, Math.round(size)));
        save({ automatic: false, widths: sizes });
    }

    FontMetrics {
        id: metrics
        font: Kirigami.Theme.defaultFont
    }

    FontMetrics { id: rowMetrics; font: header.rowFont }

    function contentWidthFor(column, limit) {
        let widest = 0;
        const count = Math.min(rowCount, limit);
        for (let i = 0; i < count; ++i)
            widest = Math.max(widest, rowMetrics.advanceWidth(cellText(rowAt(i), column)));
        const padding = 2 * Kirigami.Units.smallSpacing;
        const icon = column === 0 ? firstColumnIconWidth : 0;
        return widest + padding + icon;
    }

    function fitColumn(button) {
        const column = button.column;
        const heading = button.contentItem.implicitWidth + button.leftPadding + button.rightPadding;
        const size = Math.ceil(Math.max(heading, contentWidthFor(column, rowCount)));
        resize(column, size, customWidths());
    }

    property int moving: -1
    property real pointerX: 0
    readonly property int insertion: {
        let x = -view.contentX;
        for (let i = 0; i < order.length; ++i) {
            const w = widths[order[i]];
            if (w && pointerX < x + w / 2) return i;
            x += w;
        }
        return order.length;
    }
    function finishMove() {
        const from = moving;
        const to = insertion;
        moving = -1;
        if (from < 0 || from === to || from + 1 === to) return;
        const next = order.slice();
        const column = next.splice(from, 1)[0];
        next.splice(to > from ? to - 1 : to, 0, column);
        save({ order: next });
    }

    Timer {
        repeat: true
        interval: 30
        running: header.moving >= 0 && (header.pointerX < 24 || header.pointerX > header.width - 24)
        onTriggered: {
            const dx = header.pointerX < 24 ? -12 : 12;
            header.view.contentX = Math.max(0, Math.min(header.totalWidth - header.width, header.view.contentX + dx));
        }
    }

    ColumnMenu {
        id: menu
        objectName: "columnsMenu"
        headings: header.headings
        sidePadding: header.sideInset > 0
        automatic: header.automatic
        onFolderCountsRequested: shown => header.folderCountsRequested(shown)
        onPaddingRequested: padded => header.save({ padded })
        onModeRequested: automatic => {
            if (automatic === header.automatic) return;
            if (automatic) header.save({ automatic: true });
            else header.save({ automatic: false, widths: header.customWidths() });
        }
        onResetRequested: {
            header.savedLayout = "";
            header.hiddenColumns = 0;
            header.layoutReset();
            header.view.contentX = 0;
        }
    }
    TapHandler {
        acceptedButtons: Qt.RightButton
        onTapped: point => menu.popup(header, point.position.x, point.position.y)
    }
    Row {
        id: strip
        x: -header.view.contentX
        Repeater {
            model: header.headings.length
            SortHeader {
                id: button
                z: header.headings.length - index
                readonly property int column: header.order[index]
                text: header.headings[column]
                // Zooming the rows leaves the titles at their normal size.
                font: Kirigami.Theme.defaultFont
                width: header.widths[column]
                visible: width > 0
                sorted: header.sortColumn === column
                ascending: header.ascending
                numeric: header.numericColumn === column
                opacity: header.moving === index ? 0.5 : 1
                Accessible.name: header.sortLabel.arg(text)
                onClicked: header.sortRequested(column)

                MouseArea {
                    anchors.fill: parent
                    anchors.rightMargin: grip.width / 2
                    preventStealing: true
                    cursorShape: header.moving === button.index ? Qt.ClosedHandCursor : Qt.ArrowCursor
                    property real startX
                    onPressed: mouse => startX = mapToItem(header, mouse.x, 0).x
                    onPositionChanged: mouse => {
                        if (!pressed) return;
                        header.pointerX = mapToItem(header, mouse.x, 0).x;
                        if (Math.abs(header.pointerX - startX) >= Qt.styleHints.startDragDistance)
                            header.moving = button.index;
                    }
                    onReleased: mouse => {
                        if (header.moving >= 0) header.finishMove();
                        else if (containsMouse) button.click();
                    }
                    onCanceled: header.moving = -1
                }
                MouseArea {
                    id: grip
                    anchors.right: parent.right
                    height: parent.height
                    width: 12
                    anchors.rightMargin: -width / 2
                    hoverEnabled: true
                    cursorShape: Qt.SplitHCursor
                    preventStealing: true
                    property real startX
                    property var initial
                    onPressed: mouse => {
                        startX = mapToItem(header, mouse.x, 0).x;
                        // Keep flexible columns from shifting the divider during the drag.
                        initial = header.customWidths();
                    }
                    onPositionChanged: mouse => {
                        if (!pressed) return;
                        const delta = mapToItem(header, mouse.x, 0).x - startX;
                        header.resize(button.column, initial[button.column] + delta, initial);
                    }
                    onDoubleClicked: header.fitColumn(button)
                }
            }
        }
    }
    Rectangle {
        visible: header.moving >= 0
        width: 3
        height: parent.height
        color: Kirigami.Theme.highlightColor
        x: Math.min(header.width - width, header.order.slice(0, header.insertion)
            .reduce((sum, column) => sum + header.widths[column], 0) - header.view.contentX)
    }
}
