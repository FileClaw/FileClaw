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
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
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
    readonly property int waiting: rowsIn("queued").length
    readonly property string summary: waiting ? qsTr("Queue: %1").arg(waiting) : qsTr("Queue: empty")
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
    function timing(row) {
        if (!row.speed) return "";
        const speed = SizeFormat.speed(Number(row.speed), sizeFormat, Qt.locale());
        return row.remaining ? qsTr("%1 · %2 s remaining").arg(speed).arg(row.remaining) : speed;
    }

    function field(row, column) {
        const upload = row.direction === "Upload";
        switch (column) {
        case 0: return row.site + " · " + (upload ? row.source : row.destination);
        case 1: return upload ? qsTr("Upload →") : qsTr("← Download");
        case 2: return upload ? row.destination : row.source;
        case 3: return row.total;
        case 4: return row.priority ? qsTr("High") : qsTr("Normal");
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
    readonly property bool dialogOpen: existsDialog.visible || commandDialog.visible || restart.visible || conflict.visible || removal.visible

    function focusFailures() {
        tabs.currentIndex = 1;
        list.currentIndex = list.count ? 0 : -1;
        list.forceActiveFocus();
        list.positionViewAtBeginning();
    }

    spacing: 0

    Timer {
        // Each refresh costs time in proportion to the queue, so very long queues refresh less
        // often: 250 ms up to 5,000 waiting jobs, then up to once a second at 20,000.
        // Transfers start as soon as a slot frees up either way; only the rows wait.
        interval: Math.max(250, Math.min(1000, Math.round(queue.waiting / 20)))
        repeat: true
        running: queue.bridge.transfersRunning
        onTriggered: queue.bridge.sample_transfer_progress()
    }

    Connections {
        target: queue.bridge
        function onTransferConflict(id, destination, upload, canReplace, canBatch) {
            if (!queue.canPrompt) return;
            tabs.currentIndex = 1;
            conflict.showFor(id, destination, upload, canReplace, canBatch);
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
        visible: queue.logShown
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
            acceptedButtons: Qt.NoButton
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
                const rows = Array.from(queue.rowsIn(category));
                if (column < 0) return rows;
                const direction = queue.ascending ? 1 : -1;
                return rows.sort((a, b) => {
                    if (column === 4) return direction * (Number(a.priority) - Number(b.priority));
                    const left = queue.field(a, column);
                    const right = queue.field(b, column);
                    if (column === 3 && left.length !== right.length)
                        return direction * (left.length - right.length);
                    return direction * left.localeCompare(right);
                });
            }
            readonly property var emptyJob: ({
                direction: "", site: "", source: "", destination: "", status: "",
                partials: "", category: "queued", bytes: "0", total: "", speed: "", remaining: "",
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
            property int anchorIndex: -1
            function select(index, modifiers) {
                currentIndex = index;
                const id = visibleJobs[index]?.id;
                if (!id) {
                    selectedIds = [];
                    anchorIndex = -1;
                } else if ((modifiers & Qt.ShiftModifier) && anchorIndex >= 0) {
                    selectedIds = visibleJobs.slice(Math.min(index, anchorIndex),
                        Math.max(index, anchorIndex) + 1).map(row => row.id);
                } else {
                    anchorIndex = index;
                    selectedIds = !(modifiers & Qt.ControlModifier) ? [id]
                        : selectedSet[id] === true ? selectedIds.filter(item => item !== id) : selectedIds.concat(id);
                }
                forceActiveFocus();
            }
            delegate: Rectangle {
                id: job
                required property int index
                readonly property var modelData: list.visibleJobs[index] || list.emptyJob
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
                        text: qsTr("Possible partial files\n%1").arg(job.modelData.partials)
                        textFormat: Text.PlainText
                        wrapMode: Text.WrapAnywhere
                    }
                    Controls.Label {
                        font: zoom.rowFont
                        width: parent.width
                        visible: job.modelData.category === "queued" && !job.modelData.isDirectory
                            && (job.modelData.bytes !== "0" || Boolean(job.modelData.speed))
                        text: (job.modelData.total.length
                            ? qsTr("%1 / %2").arg(SizeFormat.format(job.modelData.bytes, queue.sizeFormat, Qt.locale(), true))
                                             .arg(SizeFormat.format(job.modelData.total, queue.sizeFormat, Qt.locale(), true))
                            : SizeFormat.format(job.modelData.bytes, queue.sizeFormat, Qt.locale(), true)) + "  " + queue.timing(job.modelData)
                        elide: Text.ElideRight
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
                jobMenu.entry = visibleJobs[currentIndex] || emptyJob;
                jobMenu.rows = visibleJobs.slice();
                jobMenu.selection = selectedSet[jobMenu.entry.id] === true
                    ? visibleJobs.filter(row => selectedSet[row.id] === true)
                    : jobMenu.entry.id ? [jobMenu.entry] : [];
                if (pos) jobMenu.popup(list, pos.x, pos.y);
                else if (currentItem) jobMenu.popup(currentItem, 8, currentItem.height);
                else jobMenu.popup(list, 0, 0);
            }
            Keys.onReturnPressed: showActions()
            Keys.onPressed: event => {
                if (event.matches(StandardKey.SelectAll)) {
                    list.selectedIds = visibleJobs.map(row => row.id);
                    event.accepted = true;
                } else if (event.key === Qt.Key_Up || event.key === Qt.Key_Down) {
                    if (count) select(Math.min(count - 1, Math.max(0, currentIndex + (event.key === Qt.Key_Up ? -1 : 1))), event.modifiers);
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
                    readonly property var selectedRemovable: selection.filter(row => row.canRemove)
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
                        text: jobMenu.queued ? qsTr("Stop and remove all…") : qsTr("Remove all…")
                        enabled: queue.bridge.queueReady && (jobMenu.queued ? jobMenu.rows : jobMenu.removable).length > 0
                        onTriggered: removal.confirm(jobMenu.queued ? jobMenu.rows : jobMenu.removable, jobMenu.queued)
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
                        onTriggered: removal.confirm(jobMenu.selectedRemovable, false)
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
                        Repeater {
                            model: [qsTr("Normal"), qsTr("High")]
                            Controls.MenuItem {
                                required property int index
                                required property string modelData
                                text: modelData
                                checkable: true
                                checked: jobMenu.prioritizable.every(row => !!row.priority === (index === 1))
                                onTriggered: queue.bridge.set_transfer_priorities(jobMenu.prioritizable.map(row => row.id), index === 1)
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
                        onTriggered: conflict.showFor(jobMenu.entry.id, jobMenu.entry.destination,
                            jobMenu.entry.direction === "Upload", jobMenu.entry.canReplace, jobMenu.entry.canApplyBatch)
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
            list.anchorIndex = -1;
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
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        property var ids: []
        readonly property var keys: ["ask", "replace", "rename", "skip"]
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
                model: [qsTr("Ask"), qsTr("Overwrite"), qsTr("Rename"), qsTr("Skip")]
            }
        }
        onAccepted: queue.bridge.set_transfer_conflict_action(ids, keys[rule.currentIndex])
    }

    Controls.Dialog {
        id: removal
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(460, parent.width - 32)
        modal: true
        title: qsTr("Remove transfers?")
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        property var ids: []
        property bool stopAll: false
        function confirm(items, stop) {
            stopAll = stop;
            ids = items.map(row => row.id);
            open();
        }
        onAccepted: stopAll ? queue.bridge.stop_and_remove_all() : queue.bridge.remove_transfers(ids)
        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                text: removal.stopAll
                    ? qsTr("Stop processing and remove all queued transfers? Files already written will stay on disk and on the server. Transfers being finalized may still finish.")
                    : qsTr("Remove %1 queue entries? Files will stay on disk and on the server. Information about partial files will be lost. Active transfers will be kept.").arg(removal.ids.length)
                wrapMode: Text.Wrap
            }
        }
    }

    Controls.Dialog {
        id: restart
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(510, parent.width - 32)
        modal: true
        title: qsTr("Restart interrupted transfer?")
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        property var ids: []

        onAccepted: queue.bridge.requeue_transfers(ids)

        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                text: qsTr("The transfer will start from byte zero. Any partial file from the earlier attempt will stay available for review.")
                wrapMode: Text.Wrap
            }
        }
    }

    Controls.Dialog {
        id: conflict
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(510, parent.width - 32)
        modal: true
        title: qsTr("Resolve destination conflict")
        property string jobId
        property string destination
        property bool canReplace
        property bool upload
        property bool canBatch

        function showFor(id, path, isUpload, replace, batch) {
            jobId = id;
            destination = path;
            upload = isUpload;
            canReplace = replace;
            canBatch = batch;
            destinationName.clear();
            applyBatch.checked = false;
            open();
        }

        function resolve(action) {
            queue.bridge.resolve_transfer(jobId, action, destinationName.text, canBatch && applyBatch.checked);
            close();
        }

        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                text: (conflict.canReplace ? qsTr("Destination already exists")
                      : qsTr("The server cannot safely replace the destination")) + "\n" + conflict.destination
                textFormat: Text.PlainText
                wrapMode: Text.WrapAnywhere
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: conflict.upload && conflict.canReplace
                text: qsTr("Remote overwrite requires server support for POSIX rename.")
                wrapMode: Text.Wrap
            }
            Controls.TextField {
                id: destinationName
                Layout.fillWidth: true
                placeholderText: qsTr("New filename (optional)")
                Accessible.name: qsTr("New filename")
                readonly property bool validName: text !== "." && text !== ".." && !text.includes("/")
                onAccepted: if (validName) conflict.resolve("rename");
            }
            Controls.Label {
                Layout.fillWidth: true
                text: qsTr("Rename chooses a numbered filename when this field is empty.")
                wrapMode: Text.Wrap
            }
            Controls.CheckBox {
                id: applyBatch
                visible: conflict.canBatch
                enabled: visible
                Accessible.ignored: !visible
                text: qsTr("Apply to remaining conflicts in this batch")
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: applyBatch.checked
                text: qsTr("Rename chooses a numbered filename for each remaining conflict.")
                wrapMode: Text.Wrap
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                Controls.Button { text: qsTr("Close"); onClicked: conflict.close() }
                Controls.Button { text: qsTr("Skip"); onClicked: conflict.resolve("skip") }
                Controls.Button {
                    text: qsTr("Rename")
                    enabled: destinationName.validName
                    onClicked: conflict.resolve("rename")
                }
                Controls.Button {
                    text: qsTr("Overwrite")
                    visible: conflict.canReplace
                    enabled: visible
                    Accessible.ignored: !visible
                    onClicked: conflict.resolve("replace")
                }
            }
        }
    }
}
