pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import "SizeFormat.js" as SizeFormat

ColumnLayout {
    id: queue
    // The row menu is built when first opened, which keeps it out of startup.
    property var jobMenu: null
    function contextMenu() {
        if (!jobMenu) jobMenu = jobMenuComponent.createObject(list);
        return jobMenu;
    }
    readonly property alias listZoom: zoom
    property alias zoomLevel: zoom.level

    required property var bridge
    required property bool canPrompt
    required property Controls.Action processAction
    signal exportRequested(var rows)
    property bool autoRemoveSuccessful: false
    property int completionAction: 1
    property string completionCommand: ""

    function requeue(rows) {
        const ids = rows.map(row => row.id);
        if (rows.some(row => row.interrupted)) {
            restart.ids = ids;
            restart.open();
        } else bridge.requeue_transfers(ids);
    }

    Controls.Dialog {
        id: commandDialog
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(480, parent.width - 32)
        modal: true
        title: qsTr("Run command after queue completion")
        footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
        onOpened: {
            command.text = queue.completionCommand;
            command.forceActiveFocus();
        }
        onAccepted: {
            queue.completionCommand = command.text.trim();
            queue.completionAction = queue.completionCommand ? 4 : 0;
        }
        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("Enter a program and its arguments. It will run after each queue finishes during this session.")
            }
            Controls.TextField {
                id: command
                Layout.fillWidth: true
                Accessible.name: qsTr("Command")
                onAccepted: commandDialog.accept()
            }
        }
    }

    // The message log, when the window shows it as a tab here.
    property bool showLogTab: false
    property string logText
    property var logSource
    readonly property alias log: messageLog
    readonly property bool logShown: showLogTab && tabs.currentIndex === 3
    onShowLogTabChanged: if (!showLogTab && tabs.currentIndex === 3) tabs.currentIndex = 0
    // The rows of each tab. The bridge sends one list per tab, so a progress update converts
    // only the rows of the tab shown, and each binding reads only the list it needs.
    readonly property bool grouped: bridge.queuedTransfers !== undefined
    readonly property var ungrouped: {
        const groups = { queued: [], failed: [], successful: [] };
        if (!grouped)
            for (const row of Array.from(bridge.transferRows || [])) groups[row.category]?.push(row);
        return groups;
    }
    function rowsIn(category) {
        if (!grouped) return ungrouped[category];
        // The lists are set one after another, so one can still be missing.
        return (category === "queued" ? bridge.queuedTransfers
              : category === "failed" ? bridge.failedTransfers : bridge.successfulTransfers) || [];
    }
    // Stable ordering and membership between queue edits. Only active rows change on a tick.
    readonly property var layoutRows: rowsIn("queued")
    readonly property var progress: bridge.progressRows ?? null
    function current(row) { return progress?.[row?.id] ?? row; }
    // The status of each running transfer, for sorting by status. Sorting costs time in
    // proportion to the queue, so this changes only as often as the lists.
    property string phases: ""
    function updatePhases() {
        phases = sortColumn === 5 && progress
            ? JSON.stringify(Object.keys(progress).map(id => [id, progress[id].phase ?? progress[id].status])) : "";
    }
    onLayoutRowsChanged: updatePhases()
    onSortColumnChanged: updatePhases()
    readonly property int waiting: layoutRows.length
    readonly property string summary: waiting ? qsTr("Queue: %1").arg(waiting) : qsTr("Queue: empty")
    // Bytes per second across active transfers, by direction.
    readonly property var speeds: {
        const total = { download: 0, upload: 0 };
        for (const row of (progress ? Object.keys(progress).map(id => progress[id]) : Array.from(layoutRows))) {
            if (!row.speed) continue;
            total[row.direction === "Upload" ? "upload" : "download"] += Number(row.speed);
        }
        return total;
    }
    function speedText(speed) { return SizeFormat.speed(speed, sizeFormat, Qt.locale()); }
    // "↓ 2.4 MiB/s  ↑ 310 KiB/s" while transfers move, otherwise empty.
    readonly property string speedSummary: {
        const parts = [];
        if (speeds.download > 0) parts.push(qsTr("↓ %1").arg(speedText(speeds.download)));
        if (speeds.upload > 0) parts.push(qsTr("↑ %1").arg(speedText(speeds.upload)));
        return parts.join("  ");
    }
    // Whether data moved in each direction since the last sample, for the activity lights. The
    // speed is an average, which stays above zero while a transfer is stuck.
    readonly property bool downloading: bridge.transfersRunning && moved.download
    readonly property bool uploading: bridge.transfersRunning && moved.upload
    property var moved: ({ download: false, upload: false, bytes: {} })
    function updateMoved() {
        const next = { download: false, upload: false, bytes: {} };
        for (const id of Object.keys(progress ?? {})) {
            const row = progress[id];
            const bytes = next.bytes[id] = Number(row.bytes);
            // A new transfer opens its file, and a folder to download is listed on the server.
            if (bytes > (moved.bytes[id] ?? -1) || (row.phase === "Scanning folder" && row.direction !== "Upload"))
                next[row.direction === "Upload" ? "upload" : "download"] = true;
        }
        moved = next;
    }
    onProgressChanged: updateMoved()
    readonly property var headings: [qsTr("Server/Local file"), qsTr("Direction"), qsTr("Remote file"),
                                     qsTr("Size"), qsTr("Priority"), qsTr("Status")]

    // Display order is independent of the scheduler. A third click restores queue order.
    property int sortColumn: -1
    property bool ascending: true

    // Settings → Interface → Filesize format.
    property var sizeFormat: ({ mode: 0, thousandsSeparator: true, decimals: 1 })
    function displayField(row, column) {
        return column === 3 ? SizeFormat.format(row.total, sizeFormat, Qt.locale(), false) : field(row, column);
    }
    // Seconds as "01:02:03".
    function clock(seconds) {
        const total = Math.max(0, Math.floor(Number(seconds) || 0));
        const pad = value => String(value).padStart(2, "0");
        return pad(Math.floor(total / 3600)) + ":" + pad(Math.floor(total / 60) % 60) + ":" + pad(total % 60);
    }
    // The share of a transfer done, from 0 to 1, or -1 when its size is unknown.
    function fraction(row) {
        const total = Number(row.total);
        return row.total.length && total > 0 ? Math.min(1, Number(row.bytes) / total) : -1;
    }
    // "5.694.554.112 bytes (148,4 MiB/s)": bytes in the chosen size format, and the speed.
    function progressText(row) {
        const bytesMode = sizeFormat.mode < 1 || sizeFormat.mode > 3;
        const done = SizeFormat.format(row.bytes, sizeFormat, Qt.locale(), false);
        const text = bytesMode ? qsTr("%1 bytes").arg(done) : done;
        return row.speed ? qsTr("%1 (%2)").arg(text).arg(SizeFormat.speed(Number(row.speed), sizeFormat, Qt.locale())) : text;
    }

    // The priority levels from lowest to highest, as rows and set_transfer_priorities name them.
    readonly property var priorityKeys: ["lowest", "low", "normal", "high", "highest"]
    readonly property var priorityLabels: [qsTr("Lowest"), qsTr("Low"), qsTr("Normal"), qsTr("High"), qsTr("Highest")]
    function priorityLevel(row) {
        const level = priorityKeys.indexOf(row.priority);
        return level < 0 ? 2 : level;
    }

    function field(row, column) {
        const upload = row.direction === "Upload";
        switch (column) {
        case 0: return row.site + " · " + (upload ? row.source : row.destination);
        case 1: return upload ? qsTr("Upload →") : qsTr("← Download");
        case 2: return upload ? row.destination : row.source;
        case 3: return row.total;
        case 4: return priorityLabels[priorityLevel(row)];
        default: return row.status;
        }
    }

    property alias hiddenColumns: header.hiddenColumns
    property alias columnLayout: header.savedLayout

    component Cell: Controls.Label {
        font: zoom.rowFont
        required property int column
        visible: width > 0
        width: header.widths[column]
        leftPadding: Kirigami.Units.smallSpacing
        rightPadding: leftPadding
        topPadding: 3
        bottomPadding: 3
        elide: Text.ElideMiddle
        textFormat: Text.PlainText
        horizontalAlignment: column === 3 ? Text.AlignRight : Text.AlignLeft
        Controls.ToolTip.visible: truncated && hover.hovered
        Controls.ToolTip.text: text
        HoverHandler { id: hover }
    }
    TextMetrics {
        id: timeWidth
        font: zoom.rowFont
        text: qsTr("%1 elapsed").arg("00:00:00") + "  "
    }
    readonly property bool dialogOpen: existsDialog.visible || commandDialog.visible || restart.visible || conflict.visible

    function focusFailures() {
        tabs.currentIndex = 1;
        list.currentIndex = list.count ? 0 : -1;
        list.forceActiveFocus();
        list.positionViewAtBeginning();
    }

    spacing: 0

    Timer {
        // Only running transfers change here, which costs about the same for any queue.
        interval: 100
        repeat: true
        running: queue.bridge.transfersRunning
        onTriggered: queue.bridge.sample_transfer_progress()
    }
    Timer {
        // Files that started or ended. This costs time in proportion to the queue, so very
        // long queues do it less often: every 250 ms up to 5,000 waiting jobs, then up to once
        // a second at 20,000. Transfers start as soon as a slot frees up either way; only the
        // rows wait.
        interval: Math.max(250, Math.min(1000, Math.round(queue.waiting / 20)))
        repeat: true
        running: queue.bridge.transfersRunning
        onTriggered: {
            queue.bridge.refresh_transfer_lists();
            queue.updatePhases();
        }
    }

    // Keep only IDs. A preceding queue rule may resolve several jobs.
    property var pendingConflicts: []
    readonly property bool promptReady: canPrompt && !dialogOpen && !bridge.queueSaving
    onPromptReadyChanged: if (promptReady) Qt.callLater(queue.showNextConflict)
    function showNextConflict() {
        if (!promptReady || !pendingConflicts.length) return;
        const failed = rowsIn("failed");
        while (pendingConflicts.length) {
            const id = pendingConflicts.shift();
            const row = failed.find(item => item.id === id && item.canResolve);
            if (!row) continue;
            tabs.currentIndex = 1;
            conflict.showFor(id, row.source, row.destination, row.canReplace,
                             [row.sourceSize, row.sourceModified, row.targetSize, row.targetModified]);
            return;
        }
    }
    Connections {
        target: queue.bridge
        function onTransferConflict(id) {
            if (conflict.visible && conflict.jobId === id || queue.pendingConflicts.includes(id)) return;
            queue.pendingConflicts.push(id);
            Qt.callLater(queue.showNextConflict);
        }
    }

    Controls.Label {
        Layout.fillWidth: true
        Layout.leftMargin: Kirigami.Units.smallSpacing
        Layout.rightMargin: Kirigami.Units.smallSpacing
        visible: text.length > 0
        text: queue.bridge.transferError
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
    }

    MessageLog {
        id: messageLog
        visible: queue.logShown
        source: queue.logSource
        Layout.fillWidth: true
        Layout.fillHeight: true
        text: queue.logText
    }

    ColumnHeader {
        id: header
        rowFont: zoom.rowFont
        visible: !queue.logShown
        objectName: "columnHeader"
        rows: list.visibleJobs
        cellText: queue.displayField
        headings: queue.headings
        defaults: [0, 100, 0, 96, 80, 0]
        view: list
        numericColumn: 3
        sortColumn: queue.sortColumn
        ascending: queue.ascending
        sortLabel: qsTr("Sort queue by %1")
        onSortRequested: column => {
            if (queue.sortColumn !== column) {
                queue.ascending = true;
                queue.sortColumn = column;
            } else if (queue.ascending) {
                queue.ascending = false;
            } else {
                queue.sortColumn = -1;
            }
        }
    }

    Rectangle {
        visible: !queue.logShown
        Layout.fillWidth: true
        Layout.fillHeight: true
        Kirigami.Theme.colorSet: Kirigami.Theme.View
        Kirigami.Theme.inherit: false
        color: Kirigami.Theme.backgroundColor
        ListView {
            id: list
            objectName: "transferList"
            acceptedButtons: Qt.NoButton
            WheelScroll { target: list }
            ListZoom { id: zoom; view: list }
            anchors.leftMargin: header.sideInset
            anchors.rightMargin: header.sideInset
            contentWidth: Math.max(width, header.totalWidth)
            flickableDirection: Flickable.AutoFlickDirection
            boundsBehavior: Flickable.StopAtBounds
            Controls.ScrollBar.horizontal: Controls.ScrollBar {}
            anchors.fill: parent
            clip: true
            Accessible.name: tabs.currentItem ? tabs.currentItem.text : qsTr("Transfer queue")
            readonly property var visibleJobs: {
                const category = ["queued", "failed", "successful"][Math.min(tabs.currentIndex, 2)];
                const column = queue.sortColumn;
                // One copy: indexing the bridge's list directly re-reads it for every row.
                const rows = Array.from(category === "queued" ? queue.layoutRows : queue.rowsIn(category));
                if (column === 5 && category === "queued" && queue.phases) {
                    const phases = Object.create(null);
                    for (const [id, status] of JSON.parse(queue.phases)) phases[id] = status;
                    for (let i = 0; i < rows.length; ++i)
                        if (phases[rows[i].id]) rows[i] = Object.assign({}, rows[i], { status: phases[rows[i].id] });
                }
                if (column < 0) return rows;
                const direction = queue.ascending ? 1 : -1;
                return rows.sort((a, b) => {
                    if (column === 4) return direction * (queue.priorityLevel(a) - queue.priorityLevel(b));
                    const left = queue.field(a, column);
                    const right = queue.field(b, column);
                    if (column === 3 && left.length !== right.length)
                        return direction * (left.length - right.length);
                    return direction * left.localeCompare(right);
                });
            }
            readonly property var emptyJob: ({
                direction: "", site: "", source: "", destination: "", status: "",
                partials: "", category: "queued", bytes: "0", total: "", speed: "", remaining: "", elapsed: "",
                isDirectory: false, canPrioritize: false, canCancel: false, canRetry: false,
                canResolve: false, canReplace: false, canApplyBatch: false, interrupted: false, canResume: false
            })
            model: visibleJobs.length
            Controls.ScrollBar.vertical: Controls.ScrollBar {}

            property var selectedIds: []
            // The same IDs as an object's keys, for quick lookups: rows check it on every progress
            // update. QML's Set and Map search linearly, so they are slow for large selections.
            readonly property var selectedSet: {
                const set = Object.create(null);
                for (const id of selectedIds) set[id] = true;
                return set;
            }
            property string anchorId: ""
            function select(index, modifiers) {
                currentIndex = index;
                const id = visibleJobs[index]?.id;
                const anchorIndex = (modifiers & Qt.ShiftModifier) && anchorId
                    ? visibleJobs.findIndex(row => row.id === anchorId) : -1;
                if (!id) {
                    selectedIds = [];
                    anchorId = "";
                } else if ((modifiers & Qt.ShiftModifier) && anchorIndex >= 0) {
                    selectedIds = visibleJobs.slice(Math.min(index, anchorIndex),
                        Math.max(index, anchorIndex) + 1).map(row => row.id);
                } else {
                    anchorId = id;
                    selectedIds = !(modifiers & Qt.ControlModifier) ? [id]
                        : selectedSet[id] === true ? selectedIds.filter(item => item !== id) : selectedIds.concat(id);
                }
                forceActiveFocus();
            }
            delegate: Rectangle {
                id: job
                required property int index
                readonly property var modelData: queue.current(list.visibleJobs[index]) || list.emptyJob
                width: list.contentWidth
                height: contents.implicitHeight
                color: list.selectedSet[modelData.id] === true && (list.activeFocus || (queue.jobMenu?.visible ?? false))
                    ? Qt.alpha(Kirigami.Theme.highlightColor, 0.3) : "transparent"
                Column {
                    id: contents
                    width: parent.width
                    Row {
                        Repeater {
                            model: queue.headings.length
                            Cell {
                                required property int index
                                column: header.order[index]
                                text: job ? queue.displayField(job.modelData, column) : ""
                            }
                        }
                    }
                    Controls.Label {
                        font: zoom.rowFont
                        visible: job.modelData.partials.length > 0
                        width: parent.width
                        text: qsTr("Possible incomplete files\n%1").arg(job.modelData.partials)
                        textFormat: Text.PlainText
                        wrapMode: Text.WrapAnywhere
                    }
                    Controls.Label {
                        font: zoom.rowFont
                        visible: Boolean(job.modelData.connections) && !job.modelData.isDirectory
                        width: parent.width
                        leftPadding: Kirigami.Units.gridUnit * 3
                        text: job.modelData.connections || ""
                        textFormat: Text.PlainText
                        elide: Text.ElideRight
                        Controls.ToolTip.visible: truncated && detailsHover.hovered
                        Controls.ToolTip.text: text
                        HoverHandler { id: detailsHover }
                    }
                    // Elapsed and remaining time, a progress bar and the bytes done, under a running transfer.
                    Row {
                        objectName: "transferProgress"
                        readonly property var row: job.modelData
                        readonly property real done: queue.fraction(row)
                        visible: row.category === "queued" && !row.isDirectory
                            && (Boolean(row.elapsed) || row.bytes !== "0" || Boolean(row.speed))
                        leftPadding: Kirigami.Units.gridUnit * 3
                        spacing: Kirigami.Units.gridUnit
                        height: visible ? implicitHeight : 0
                        Controls.Label {
                            font: zoom.rowFont
                            width: timeWidth.width
                            anchors.verticalCenter: parent.verticalCenter
                            text: qsTr("%1 elapsed").arg(queue.clock(parent.row.elapsed || 0))
                        }
                        Controls.Label {
                            font: zoom.rowFont
                            width: timeWidth.width
                            anchors.verticalCenter: parent.verticalCenter
                            text: parent.row.remaining ? qsTr("%1 left").arg(queue.clock(parent.row.remaining)) : ""
                        }
                        // A framed bar as tall as the text, with the percentage on it.
                        Rectangle {
                            id: bar
                            objectName: "transferBar"
                            readonly property real value: Math.max(0, parent.done)
                            visible: parent.done >= 0
                            width: Kirigami.Units.gridUnit * 8
                            height: percent.implicitHeight + 2
                            anchors.verticalCenter: parent.verticalCenter
                            color: Kirigami.Theme.alternateBackgroundColor
                            border.width: 1
                            border.color: Qt.alpha(Kirigami.Theme.textColor, 0.3)
                            radius: 2
                            Rectangle {
                                x: 1
                                y: 1
                                height: parent.height - 2
                                width: Math.round((parent.width - 2) * bar.value)
                                radius: 1
                                color: Kirigami.Theme.highlightColor
                            }
                            Controls.Label {
                                id: percent
                                anchors.centerIn: parent
                                font: zoom.rowFont
                                text: Number(bar.value * 100).toLocaleString(Qt.locale(), "f", 1) + "%"
                            }
                        }
                        Controls.Label {
                            font: zoom.rowFont
                            anchors.verticalCenter: parent.verticalCenter
                            text: queue.progressText(parent.row)
                        }
                    }
                }
                MouseArea {
                    anchors.fill: parent
                    acceptedButtons: Qt.LeftButton
                    onClicked: mouse => list.select(job.index, mouse.modifiers)
                }
            }
            activeFocusOnTab: true
            keyNavigationEnabled: true
            TapHandler {
                acceptedButtons: Qt.RightButton
                onTapped: point => {
                    const pos = point.position;
                    const index = list.indexAt(pos.x + list.contentX, pos.y + list.contentY);
                    if (list.selectedSet[list.visibleJobs[index]?.id] === true) list.currentIndex = index;
                    else list.select(index, Qt.NoModifier);
                    list.forceActiveFocus();
                    list.showActions(pos);
                }
            }
            function showActions(pos) {
                const jobMenu = queue.contextMenu();
                jobMenu.entry = queue.current(visibleJobs[currentIndex]) || emptyJob;
                jobMenu.rows = visibleJobs.map(row => queue.current(row));
                jobMenu.selection = selectedSet[jobMenu.entry.id] === true
                    ? jobMenu.rows.filter(row => selectedSet[row.id] === true)
                    : jobMenu.entry.id ? [jobMenu.entry] : [];
                if (pos) jobMenu.popup(list, pos.x, pos.y);
                else if (currentItem) jobMenu.popup(currentItem, 8, currentItem.height);
                else jobMenu.popup(list, 0, 0);
            }
            // As the menu's "Remove selected": running transfers stop and leave the queue.
            function removeSelected() {
                const rows = visibleJobs.filter(row => selectedSet[row.id] === true).map(row => queue.current(row)).filter(row => row.canRemove || row.canCancel);
                if (queue.bridge.queueReady && rows.length) queue.bridge.remove_transfers(rows.map(row => row.id));
            }
            Keys.onReturnPressed: showActions()
            Keys.onPressed: event => {
                if (event.matches(StandardKey.SelectAll)) {
                    list.selectedIds = visibleJobs.map(row => row.id);
                    event.accepted = true;
                } else if (event.key === Qt.Key_Up || event.key === Qt.Key_Down) {
                    if (count) select(Math.min(count - 1, Math.max(0, currentIndex + (event.key === Qt.Key_Up ? -1 : 1))), event.modifiers);
                    event.accepted = true;
                } else if (event.key === Qt.Key_Delete && event.modifiers === Qt.NoModifier) {
                    removeSelected();
                    event.accepted = true;
                } else if (event.key === Qt.Key_Menu || (event.key === Qt.Key_F10 && (event.modifiers & Qt.ShiftModifier))) {
                    showActions();
                    event.accepted = true;
                }
            }
            Component {
                id: jobMenuComponent
                PaneMenu {
                    id: jobMenu
                    objectName: "transferMenu"
                    delegate: Controls.MenuItem { visible: !subMenu || jobMenu.queued }
                    // Near the window edge Qt can keep the menu open for presses
                    // beyond its painted bounds. Leave both menus interactive.
                    property MouseArea outside: MouseArea {
                        parent: jobMenu.visible ? jobMenu.Controls.Overlay.overlay : null
                        anchors.fill: parent
                        visible: jobMenu.visible
                        z: Math.max(jobMenu.z, priorityMenu.z, completionMenu.z) + 1
                        acceptedButtons: Qt.AllButtons
                        function inside(menu, mouse) {
                            if (!menu.visible) return false;
                            const pos = mapToItem(menu.background, mouse.x, mouse.y);
                            return pos.x >= 0 && pos.y >= 0
                                && pos.x < menu.background.width && pos.y < menu.background.height;
                        }
                        onPressed: mouse => {
                            if (inside(jobMenu, mouse) || inside(priorityMenu, mouse) || inside(completionMenu, mouse)) {
                                mouse.accepted = false;
                                return;
                            }
                            jobMenu.dismiss();
                        }
                    }
                    // Keep IDs and export data stable while progress updates or sorting move rows.
                    property var entry: list.emptyJob
                    property var rows: []
                    property var selection: []
                    readonly property bool queued: tabs.currentIndex === 0
                    readonly property bool successful: tabs.currentIndex === 2
                    readonly property var removable: rows.filter(row => row.canRemove)
                    // Running transfers are stopped first.
                    readonly property var selectedRemovable: selection.filter(row => row.canRemove || row.canCancel)
                    readonly property var repeatable: rows.filter(row => row.canRequeue)
                    readonly property var selectedRepeatable: selection.filter(row => row.canRequeue)
                    readonly property var prioritizable: selection.filter(row => row.canPrioritize)
                    Controls.MenuItem {
                        visible: jobMenu.queued
                        text: qsTr("Process Queue")
                        checkable: true
                        checked: !!queue.bridge.processing
                        enabled: visible && queue.processAction.enabled
                        onTriggered: queue.processAction.trigger()
                    }
                    Controls.MenuItem {
                        text: jobMenu.queued ? qsTr("Stop and remove all") : qsTr("Remove all")
                        enabled: queue.bridge.queueReady && (jobMenu.queued ? jobMenu.rows : jobMenu.removable).length > 0
                        onTriggered: jobMenu.queued ? queue.bridge.stop_and_remove_all()
                                                     : queue.bridge.remove_transfers(jobMenu.removable.map(row => row.id))
                    }
                    Controls.MenuItem {
                        visible: !jobMenu.queued
                        text: qsTr("Reset and requeue all")
                        enabled: visible && queue.bridge.queueReady && jobMenu.repeatable.length > 0
                        onTriggered: queue.requeue(jobMenu.repeatable)
                    }
                    Controls.MenuSeparator {}
                    Controls.MenuItem {
                        text: qsTr("Remove selected")
                        enabled: queue.bridge.queueReady && jobMenu.selectedRemovable.length > 0
                        onTriggered: queue.bridge.remove_transfers(jobMenu.selectedRemovable.map(row => row.id))
                    }
                    Controls.MenuItem {
                        visible: !jobMenu.queued
                        text: qsTr("Reset and requeue selected files")
                        enabled: visible && queue.bridge.queueReady && jobMenu.selectedRepeatable.length > 0
                        onTriggered: queue.requeue(jobMenu.selectedRepeatable)
                    }
                    Controls.MenuItem {
                        visible: jobMenu.queued
                        readonly property var eligible: jobMenu.prioritizable.filter(row => row.conflictAction)
                        enabled: visible && queue.bridge.queueReady && eligible.length > 0
                        text: qsTr("Default file exists action…")
                        onTriggered: existsDialog.choose(eligible)
                    }
                    Controls.Menu {
                        id: priorityMenu
                        objectName: "priorityMenu"
                        title: qsTr("Set Priority")
                        enabled: jobMenu.queued && jobMenu.prioritizable.length > 0
                        // Highest first, as the levels read from top to bottom.
                        Repeater {
                            model: [4, 3, 2, 1, 0]
                            Controls.MenuItem {
                                required property int modelData
                                text: queue.priorityLabels[modelData]
                                checkable: true
                                checked: jobMenu.prioritizable.every(row => queue.priorityLevel(row) === modelData)
                                onTriggered: queue.bridge.set_transfer_priorities(jobMenu.prioritizable.map(row => row.id),
                                                                                  queue.priorityKeys[modelData])
                            }
                        }
                    }
                    Controls.Menu {
                        id: completionMenu
                        objectName: "completionMenu"
                        title: qsTr("Action after queue completion")
                        Repeater {
                            model: [qsTr("None"), qsTr("Show notification bubble"), qsTr("Request attention"),
                                    qsTr("Close %1").arg(Qt.application.name), qsTr("Run command…"),
                                    qsTr("Play sound"), qsTr("Close %1 once").arg(Qt.application.name)]
                            Controls.MenuItem {
                                required property int index
                                required property string modelData
                                text: modelData
                                checkable: true
                                checked: queue.completionAction === index
                                onTriggered: {
                                    if (index === 4) commandDialog.open();
                                    else queue.completionAction = index;
                                }
                            }
                        }
                    }
                    Controls.MenuSeparator { visible: jobMenu.successful }
                    Controls.MenuItem {
                        visible: jobMenu.successful
                        enabled: visible
                        text: qsTr("Automatically remove successful transfers")
                        checkable: true
                        checked: queue.autoRemoveSuccessful
                        onTriggered: queue.autoRemoveSuccessful = !queue.autoRemoveSuccessful
                    }
                    Controls.MenuItem {
                        text: qsTr("Cancel transfer")
                        visible: jobMenu.selection.length === 1 && jobMenu.entry.canCancel
                        enabled: visible
                        Accessible.ignored: !visible
                        onTriggered: queue.bridge.cancel_transfer(jobMenu.entry.id)
                    }
                    Controls.MenuItem {
                        text: qsTr("Resume")
                        visible: jobMenu.selection.length === 1 && jobMenu.entry.canResume
                        enabled: visible && queue.bridge.queueReady
                        Accessible.ignored: !visible
                        onTriggered: queue.bridge.resume_transfer(jobMenu.entry.id)
                    }
                    Controls.MenuItem {
                        text: jobMenu.entry.interrupted ? qsTr("Restart…") : qsTr("Retry")
                        visible: jobMenu.selection.length === 1 && jobMenu.entry.canRetry
                        enabled: visible && queue.bridge.queueReady
                        Accessible.ignored: !visible
                        onTriggered: {
                            if (jobMenu.entry.interrupted) {
                                restart.ids = [jobMenu.entry.id];
                                restart.open();
                            } else {
                                queue.bridge.retry_transfer(jobMenu.entry.id);
                            }
                        }
                    }
                    Controls.MenuItem {
                        text: qsTr("Resolve…")
                        visible: jobMenu.selection.length === 1 && jobMenu.entry.canResolve
                        enabled: visible
                        Accessible.ignored: !visible
                        onTriggered: conflict.showFor(jobMenu.entry.id, jobMenu.entry.source, jobMenu.entry.destination,
                            jobMenu.entry.canReplace,
                            [jobMenu.entry.sourceSize, jobMenu.entry.sourceModified,
                             jobMenu.entry.targetSize, jobMenu.entry.targetModified])
                    }
                    Controls.MenuItem {
                        text: qsTr("Export…")
                        enabled: jobMenu.rows.length > 0
                        onTriggered: queue.exportRequested(jobMenu.rows)
                    }
                }
            }
        }
    }

    Controls.TabBar {
        id: tabs
        objectName: "queueTabs"
        onCurrentIndexChanged: {
            list.selectedIds = [];
            list.anchorId = "";
        }
        position: Controls.TabBar.Footer
        Layout.fillWidth: true
        Repeater {
            // The fourth tab holds the message log when the window puts it here.
            model: [qsTr("Queued files"), qsTr("Failed transfers"), qsTr("Successful transfers"), qsTr("Message log")]
            Controls.TabButton {
                required property int index
                required property string modelData
                readonly property int count: index > 2 ? 0 : queue.rowsIn(["queued", "failed", "successful"][index]).length
                objectName: index > 2 ? "messageLogTab" : ""
                visible: index < 3 || queue.showLogTab
                width: visible ? implicitWidth : 0
                text: count ? qsTr("%1 (%2)").arg(modelData).arg(count) : modelData
                Accessible.onPressAction: tabs.currentIndex = index
                TapHandler {
                    enabled: parent.index < 3
                    acceptedButtons: Qt.RightButton
                    onTapped: point => {
                        tabs.currentIndex = parent.index;
                        list.select(-1, Qt.NoModifier);
                        list.showActions(parent.mapToItem(list, point.position));
                    }
                }
            }
        }
    }

    Controls.Dialog {
        id: existsDialog
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        modal: true
        title: qsTr("Default file exists action")
        width: Math.min(380, parent.width - 32)
        footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
        property var ids: []
        readonly property var keys: queue.bridge.conflict_keys()
        function choose(rows) {
            ids = rows.map(row => row.id);
            const first = rows[0].conflictAction;
            rule.currentIndex = rows.every(row => row.conflictAction === first) ? keys.indexOf(first) : 0;
            open();
        }
        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("When a destination file exists for the selected waiting transfers")
            }
            Controls.ComboBox {
                id: rule
                Layout.fillWidth: true
                model: [qsTr("Ask"), qsTr("Overwrite"), qsTr("Overwrite if source newer"),
                        qsTr("Overwrite if different size"), qsTr("Overwrite if different size or source newer"),
                        qsTr("Rename"), qsTr("Skip")]
            }
        }
        onAccepted: queue.bridge.set_transfer_conflict_action(ids, keys[rule.currentIndex])
    }

    Controls.Dialog {
        id: restart
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(510, parent.width - 32)
        modal: true
        title: qsTr("Restart interrupted transfer?")
        footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
        property var ids: []

        onAccepted: queue.bridge.requeue_transfers(ids)

        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                text: qsTr("The transfer will start over. Any incomplete file from the earlier attempt will stay available for review.")
                wrapMode: Text.Wrap
            }
        }
    }

    Controls.Dialog {
        id: conflict
        objectName: "conflictDialog"
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(Kirigami.Units.gridUnit * 44, parent.width - 32)
        modal: true
        title: qsTr("Target file already exists")
        property string jobId
        property string source
        property string destination
        property bool canReplace
        // Source size and time, then the target's, as decimal strings; empty when unknown.
        property var stamps: ["", "", "", ""]
        property string action: "replace"
        readonly property bool single: !allConflicts.checked && !remember.checked
        readonly property bool overwrites: action !== "rename" && action !== "skip"
        readonly property string confirmText: action === "skip" ? qsTr("Skip")
            : action === "rename" ? qsTr("Rename")
            : action === "replace" ? qsTr("Overwrite") : qsTr("Apply rule")
        readonly property bool valid: (!overwrites || canReplace)
            && (!single || action !== "rename" || destinationName.validName)

        function showFor(id, sourcePath, path, replace, fileStamps) {
            if (visible) return;
            jobId = id;
            source = sourcePath || "";
            destination = path;
            canReplace = replace;
            stamps = fileStamps && fileStamps.length === 4 ? fileStamps : ["", "", "", ""];
            action = replace ? "replace" : "rename";
            destinationName.clear();
            allConflicts.checked = false;
            remember.checked = false;
            open();
        }

        function resolve() {
            if (!valid) return;
            if (single)
                queue.bridge.resolve_transfer(jobId, action, action === "rename" ? destinationName.text : "", false);
            else
                queue.bridge.resolve_transfer_with_rule(jobId, action,
                    remember.checked ? (allConflicts.checked ? "queue_and_future" : "future") : "queue");
            close();
        }

        function sizeText(bytes) {
            return bytes ? SizeFormat.format(bytes, { mode: 0, thousandsSeparator: true }, Qt.locale(), true)
                         : qsTr("Size unknown");
        }
        function timeText(seconds) {
            if (!seconds) return qsTr("Date unknown");
            const date = new Date(Number(seconds) * 1000);
            return date.toLocaleDateString(Qt.locale(), Locale.ShortFormat) + " "
                + Qt.formatTime(date, "HH:mm:ss");
        }

        component FileDetails: ColumnLayout {
            id: details
            required property string heading
            required property string path
            required property string size
            required property string modified
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            Controls.Label { text: details.heading; font.bold: true }
            Controls.Label {
                Layout.fillWidth: true
                text: details.path
                textFormat: Text.PlainText
                wrapMode: Text.WrapAnywhere
            }
            RowLayout {
                spacing: Kirigami.Units.largeSpacing
                Kirigami.Icon {
                    source: "text-x-generic"
                    Layout.preferredWidth: Kirigami.Units.iconSizes.medium
                    Layout.preferredHeight: Kirigami.Units.iconSizes.medium
                }
                ColumnLayout {
                    spacing: 0
                    Controls.Label { text: conflict.sizeText(details.size) }
                    Controls.Label { text: conflict.timeText(details.modified) }
                }
            }
        }

        component ActionButton: Controls.RadioButton {
            required property string key
            readonly property bool overwrites: key !== "rename" && key !== "skip"
            enabled: conflict.canReplace || !overwrites
            checked: conflict.action === key
            onToggled: if (checked) conflict.action = key
        }

        contentItem: ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.gridUnit
                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.alignment: Qt.AlignTop
                    spacing: Kirigami.Units.largeSpacing
                    Controls.Label {
                        Layout.fillWidth: true
                        wrapMode: Text.Wrap
                        text: conflict.canReplace
                            ? qsTr("The target file already exists.\nPlease choose an action.")
                            : qsTr("The target file already exists, and the server cannot safely replace it.\nRename or skip it.")
                    }
                    FileDetails {
                        heading: qsTr("Source file:")
                        path: conflict.source
                        size: conflict.stamps[0]
                        modified: conflict.stamps[1]
                    }
                    FileDetails {
                        heading: qsTr("Target file:")
                        path: conflict.destination
                        size: conflict.stamps[2]
                        modified: conflict.stamps[3]
                    }
                }
                Controls.GroupBox {
                    id: actionGroup
                    Layout.alignment: Qt.AlignTop
                    Layout.minimumWidth: Math.max(implicitWidth, ruleOptions.implicitWidth + leftPadding + rightPadding)
                    title: qsTr("Action:")
                    ColumnLayout {
                        id: actions
                        ActionButton { key: "replace"; text: qsTr("Overwrite") }
                        ActionButton { key: "newer"; text: qsTr("Overwrite if source newer") }
                        ActionButton { key: "size"; text: qsTr("Overwrite if different size") }
                        ActionButton { key: "size_or_newer"; text: qsTr("Overwrite if different size or source newer") }
                        ActionButton { key: "rename"; text: qsTr("Rename") }
                        Controls.TextField {
                            id: destinationName
                            Layout.fillWidth: true
                            Layout.leftMargin: Kirigami.Units.gridUnit
                            visible: conflict.action === "rename" && conflict.single
                            placeholderText: qsTr("New filename, or empty for a numbered one")
                            Accessible.name: qsTr("New filename")
                            readonly property bool validName: text !== "." && text !== ".." && !text.includes("/")
                            onAccepted: if (validName) conflict.resolve()
                        }
                        ActionButton { key: "skip"; text: qsTr("Skip") }
                    }
                }
            }
            Controls.ToolSeparator {
                Layout.fillWidth: true
                orientation: Qt.Horizontal
            }
            ColumnLayout {
                id: ruleOptions
                Layout.alignment: Qt.AlignRight
                Layout.rightMargin: actionGroup.rightPadding
                Layout.preferredWidth: actionGroup.availableWidth
                spacing: Kirigami.Units.largeSpacing
                Controls.CheckBox {
                    id: allConflicts
                    objectName: "allConflicts"
                    text: qsTr("Apply to all remaining conflicts in this queue")
                }
                Controls.CheckBox {
                    id: remember
                    objectName: "rememberConflict"
                    text: qsTr("Remember this decision")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    Layout.preferredWidth: 0
                    visible: !conflict.single && conflict.action === "rename"
                    wrapMode: Text.Wrap
                    text: qsTr("FileClaw will add a number to each conflicting filename.")
                }
            }
        }

        footer: DialogButtons {
            Controls.Button {
                text: qsTr("Cancel")
                icon.name: "dialog-cancel"
                Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
                onClicked: conflict.reject()
            }
            Controls.Button {
                objectName: "confirmConflict"
                text: remember.checked ? qsTr("%1…").arg(conflict.confirmText) : conflict.confirmText
                icon.name: "dialog-ok"
                enabled: conflict.valid
                Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.ActionRole
                onClicked: remember.checked ? saveRule.open() : conflict.resolve()
            }
        }

        Controls.Dialog {
            id: saveRule
            objectName: "saveConflictRule"
            parent: Controls.Overlay.overlay
            anchors.centerIn: parent
            width: Math.min(460, parent.width - 32)
            modal: true
            focus: true
            closePolicy: Controls.Popup.CloseOnEscape
            title: qsTr("Remember this decision?")
            contentItem: ColumnLayout {
                spacing: Kirigami.Units.largeSpacing
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    text: qsTr("Use “%1” for future uploads and downloads across all sites?")
                        .arg(actions.children.find(item => item.key === conflict.action)?.text ?? "")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    visible: conflict.overwrites
                    color: Kirigami.Theme.negativeTextColor
                    font.bold: true
                    text: qsTr("Matching files can be overwritten without asking.")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    text: allConflicts.checked
                        ? qsTr("This also applies to all remaining conflicts in this queue.")
                        : qsTr("Other files already in the queue are unaffected.")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    text: qsTr("To ask again, go to Settings → Transfers → File exists action.")
                }
            }
            footer: DialogButtons {
                Controls.Button {
                    text: qsTr("Cancel")
                    Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.RejectRole
                }
                Controls.Button {
                    objectName: "saveConflictDefault"
                    text: qsTr("%1 and save default").arg(conflict.confirmText)
                    Controls.DialogButtonBox.buttonRole: Controls.DialogButtonBox.AcceptRole
                }
            }
            onAccepted: conflict.resolve()
        }
    }
}
