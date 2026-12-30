import QtQuick
import QtQuick.Controls as Controls
import QtTest
import FileClaw.Bridge
import QtQuick.Layouts
import "../qml"

Item {
    width: 900
    height: 840

    ConnectionBrowser { id: rules }
    QtObject {
        id: backend
        function conflict_keys() { return rules.conflict_keys(); }
        property bool busy: false
        property bool queueReady: true
        property var progressRows: null
        property bool queueSaving: false
        property bool processing: false
        property var requeued: []
        function requeue_transfers(ids) { requeued = ids; }
        property var removed: []
        function remove_transfers(ids) { removed = ids; }
        property var resolved: []
        function resolve_transfer(id, action, name, batch) { resolved = ["once", id, action, name, batch]; }
        function resolve_transfer_with_rule(id, action, scope) {
            resolved = ["rule", id, action, scope];
        }
        property bool transfersRunning: false
        property int progressUpdates: 0
        property int listUpdates: 0
        function sample_transfer_progress() { ++progressUpdates; }
        function refresh_transfer_lists() { ++listUpdates; }
        property string transferError: ""
        property var transferRows: [{id: "first", category: "queued", site: "host", source: "/a",
            direction: "Upload", destination: "/b", total: "1", status: "Waiting", priority: "normal",
            canRemove: true, canCancel: true, canPrioritize: true, canRetry: false, canResume: false,
            canResolve: false, partials: "", bytes: "0", speed: "", remaining: ""}]
        signal transferConflict(string id, string destination, bool upload, bool canReplace, string source, var stamps)
        function navigate(path) { visits.visit(path); }
    }

    FolderHistory { id: visits; browser: backend }
    FolderPane {
        width: parent.width
        height: 250
        history: visits
        Controls.TextField {
            id: pathField
            Layout.fillWidth: true
            text: "/a"
        }
        FileList {
            id: files
            Layout.fillWidth: true
            Layout.fillHeight: true
            rows: []
            revision: "0"
            available: true
            working: false
            remote: true
            canTransfer: false
            atRoot: false
            fileActivation: 0
        }
    }
    FileList {
        id: sorter
        y: 520
        width: 600; height: 300
        rows: [
            { entryId: "1", name: "file10", kind: "File", bytes: "5", modified: "1", permissions: "", owner: "" },
            { entryId: "2", name: "File2", kind: "File", bytes: "2048", modified: "2", permissions: "", owner: "" },
            { entryId: "3", name: "file2", kind: "File", bytes: "7", modified: "3", permissions: "", owner: "" },
            { entryId: "4", name: "docs", kind: "Folder", bytes: "", modified: "4", permissions: "", owner: "" },
            { entryId: "5", name: "Archive", kind: "Folder", bytes: "", modified: "5", permissions: "", owner: "" }
        ]
        revision: "0"; available: true; working: false; remote: false; canTransfer: true; atRoot: true; fileActivation: 0
    }
    SignalSpy { id: openedEntries; target: sorter; signalName: "openEntry" }
    SignalSpy { id: transferred; target: sorter; signalName: "transferEntries" }
    SignalSpy { id: edited; target: sorter; signalName: "editEntries" }
    SignalSpy { id: refreshed; target: files; signalName: "refreshRequested" }
    SignalSpy { id: deleted; target: sorter; signalName: "deleteEntries" }
    TransferQueue {
        id: queue
        y: 250
        width: parent.width
        height: 250
        bridge: backend
        canPrompt: true
        processAction: Controls.Action { text: "Process Queue" }
    }
    ZoomShortcuts { views: [files.listZoom, sorter.listZoom, queue.listZoom] }
    Component {
        id: treeTargets
        Item {
            width: 900; height: 100
            TreeView {
                id: localTree
                width: 420; height: 100
                model: LocalFilesystem {}
                columnWidthProvider: column => column === 0 ? width : 0
                delegate: Controls.TreeViewDelegate {}
                TransferDropArea { parent: localTree; receiver: sorter }
            }
            ListView {
                id: remoteTree
                x: 450; width: 420; height: 100
                model: [{nodeId: "7:1"}]
                delegate: Item {
                    required property var modelData
                    width: 420; height: 30
                }
                TransferDropArea { parent: remoteTree; receiver: files }
            }
            property alias localView: localTree
            property alias remoteView: remoteTree
        }
    }
    TestCase {
        name: "Panes"
        when: windowShown
        function chooseColumnOption(header, menu, index) {
            mouseClick(header, 50, 10, Qt.RightButton);
            tryCompare(menu, "opened", true);
            waitForRendering(menu.contentItem);
            mouseClick(menu.itemAt(index));
            tryCompare(menu, "visible", false);
            waitForRendering(header);
        }

        function test_zoom() {
            for (const pane of [sorter, queue]) {
                const header = findChild(pane, "columnHeader");
                const view = header.view;
                const initial = header.rowFont.pointSize;
                waitForRendering(view, 100);
                const row = pane === sorter ? view.itemAtCell(Qt.point(0, 0)) : view.itemAtIndex(0);
                const height = row.height;
                const headerHeight = header.height;
                pathField.forceActiveFocus();
                mouseMove(view, 30, 10);
                tryCompare(pane.listZoom.pointer, "hovered", true);
                keyClick(Qt.Key_Plus, Qt.ControlModifier);
                tryVerify(() => row.height > height);
                verify(header.rowFont.pointSize > initial);
                waitForRendering(header, 100);
                compare(header.height, headerHeight, "the column titles keep their size");
                keyClick(Qt.Key_Minus, Qt.ControlModifier);
                compare(header.rowFont.pointSize, initial);
                keyClick(Qt.Key_Plus, Qt.ControlModifier | Qt.ShiftModifier);
                verify(header.rowFont.pointSize > initial);
                keyClick(Qt.Key_Minus, Qt.ControlModifier);
                compare(header.rowFont.pointSize, initial);
                mouseMove(pathField, 10, 10);
                view.forceActiveFocus();
                keyClick(Qt.Key_Plus, Qt.ControlModifier | Qt.KeypadModifier);
                verify(header.rowFont.pointSize > initial);
                keyClick(Qt.Key_Minus, Qt.ControlModifier | Qt.KeypadModifier);
                compare(header.rowFont.pointSize, initial);
                mouseWheel(view, 30, 10, 0, 120, Qt.NoButton, Qt.ControlModifier);
                verify(header.rowFont.pointSize > initial);
                mouseWheel(view, 30, 10, 0, -120, Qt.NoButton, Qt.ControlModifier);
                compare(header.rowFont.pointSize, initial);
            }
        }

        function test_compactRows() {
            const view = findChild(sorter, "columnHeader").view;
            waitForRendering(view, 100);
            const height = view.itemAtCell(Qt.point(0, 0)).height;
            sorter.compactRows = true;
            tryVerify(() => view.itemAtCell(Qt.point(0, 0)).height < height);
            sorter.compactRows = false;
            tryVerify(() => view.itemAtCell(Qt.point(0, 0)).height === height);
        }

        function test_clickEmptySpace() {
            const table = findChild(sorter, "columnHeader").view;
            waitForRendering(table, 100);
            const first = table.itemAtCell(Qt.point(0, 0));
            const second = table.itemAtCell(Qt.point(0, 1));
            mouseClick(first, 10, 10);
            compare(sorter.selected.length, 1);
            mouseClick(second, 10, 10, Qt.LeftButton, Qt.ControlModifier);
            compare(sorter.selected.length, 2);
            mouseClick(table, 40, table.height - 15);
            compare(sorter.selected.length, 0);
            compare(table.currentRow, -1);
            mouseClick(first, 10, 10, Qt.LeftButton, Qt.ShiftModifier);
            compare(sorter.selected.length, 1);
            mouseClick(table, 40, table.height - 15);
            compare(sorter.selected.length, 0);
            findChild(sorter, "columnHeader").save({ padded: true });
            waitForRendering(table, 100);
            mouseClick(first, 10, 10);
            compare(sorter.selected.length, 1);
            mouseClick(table.parent, 5, 10);
            sorter.columnLayout = "";
            compare(sorter.selected.length, 0);
        }

        function test_columnModes() {
            for (const pane of [files, queue]) {
                const header = findChild(pane, "columnHeader");
                const menu = findChild(pane, "columnsMenu");
                const full = header.width;
                const sizes = header.widths.slice();
                verify(header.automatic);
                chooseColumnOption(header, menu, 11);
                verify(!header.automatic);
                verify(menu.itemAt(11).checked && !menu.itemAt(10).checked);
                chooseColumnOption(header, menu, 9);
                compare(header.width, full - 40);
                compare(header.view.width, header.width);
                compare(header.view.x, header.x);
                compare(header.widths, sizes);
                const saved = pane.columnLayout;
                pane.columnLayout = "";
                pane.columnLayout = saved;
                compare(header.sideInset, 20);
                verify(!header.automatic);
                chooseColumnOption(header, menu, 10);
                verify(header.automatic);
                verify(menu.itemAt(10).checked && !menu.itemAt(11).checked);
                verify(header.widths[0] < sizes[0]);
                mouseDrag(header, header.widths[0] - 3, 10, -20, 0, Qt.LeftButton);
                verify(!header.automatic);
                compare(header.sideInset, 20);
                chooseColumnOption(header, menu, 13);
                verify(header.automatic);
                compare(header.sideInset, 0);
                compare(header.widths, sizes);
            }
        }
        function test_columns() {
            for (const pane of [files, queue]) {
                mouseClick(pane, 50, 10, Qt.RightButton);
                const menu = findChild(pane, "columnsMenu");
                tryCompare(menu, "opened", true);
                waitForRendering(menu.contentItem);
                compare(menu.count, 14);
                verify(!menu.itemAt(0).enabled);
                mouseClick(menu.itemAt(1));
                tryCompare(pane, "hiddenColumns", 2);
                tryCompare(menu, "visible", false);
                mouseClick(pane, 50, 10, Qt.RightButton);
                tryCompare(menu, "opened", true);
                waitForRendering(menu.contentItem);
                verify(!menu.itemAt(1).checked);
                mouseClick(menu.itemAt(7));
                tryCompare(pane, "hiddenColumns", 0);
                tryCompare(menu, "visible", false);
            }
        }
        function test_dismissColumns() {
            for (const pane of [files, queue]) {
                const menu = findChild(pane, "columnsMenu");
                for (const y of [10, 40, 180]) {
                    mouseClick(pane, 50, 10, Qt.RightButton);
                    tryCompare(menu, "opened", true);
                    waitForRendering(menu.contentItem);
                    const previousSort = pane.sortColumn;
                    mouseClick(pane, 800, y, Qt.LeftButton);
                    tryCompare(menu, "visible", false, 500);
                    compare(pane.sortColumn, previousSort);
                    compare(pane.hiddenColumns, 0);
                }
            }
        }
        function test_queueMenuEdges() {
            for (const y of [10, 100, 35]) {
                const menu = y === 10 ? findChild(queue, "columnsMenu") : queue.contextMenu();
                for (const edge of ["left", "right", "top", "bottom"]) {
                    mouseClick(queue, 200, y, Qt.RightButton);
                    tryCompare(menu, "opened", true);
                    waitForRendering(menu.contentItem);
                    if (y !== 10) compare(!!menu.entry.id, y === 35);
                    const bg = menu.background;
                    const x = edge === "left" ? -1 : edge === "right" ? bg.width + 1 : bg.width / 2;
                    const yPos = edge === "top" ? -1 : edge === "bottom" ? bg.height + 1 : bg.height / 2;
                    const pos = bg.mapToItem(queue, x, yPos);
                    mouseMove(queue, pos.x, pos.y);
                    mouseClick(queue, pos.x, pos.y, Qt.LeftButton);
                    tryCompare(menu, "visible", false, 500, edge);
                }
            }
        }
        function test_dismissQueue() {
            const menu = queue.contextMenu();
            for (const y of [35, 100, 35]) {
                mouseClick(queue, 50, y, Qt.RightButton);
                tryCompare(menu, "opened", true);
                waitForRendering(menu.contentItem);
                const sort = queue.sortColumn;
                mouseClick(queue, 800, 10, Qt.LeftButton);
                tryCompare(menu, "visible", false, 500);
                compare(queue.sortColumn, sort);
            }
            mouseClick(queue, 50, 35, Qt.RightButton);
            tryCompare(menu, "opened", true);
            waitForRendering(menu.contentItem);
            const priority = findChild(queue, "priorityMenu");
            mouseClick(menuItem(menu, "Set Priority"));
            tryCompare(priority, "opened", true, 500);
            mouseClick(files, 800, 100, Qt.LeftButton);
            tryCompare(priority, "visible", false, 500);
            tryCompare(menu, "visible", false, 500);
        }
        function findLabel(item, text) {
            for (const child of item.children) {
                if (child.text === text && child.visible) return child;
                const found = findLabel(child, text);
                if (found) return found;
            }
            return null;
        }
        function doubleClickRow(name) {
            const label = findLabel(sorter, name);
            verify(label, name);
            mouseDoubleClickSequence(label, 5, label.height / 2);
        }
        SignalSpy { id: previewed; target: files; signalName: "previewLink" }
        SignalSpy { id: followed; target: files; signalName: "openLink" }
        SignalSpy { id: blockedEdit; target: followed.target; signalName: "linkEditBlocked" }
        SignalSpy { id: editRequested; target: followed.target; signalName: "editEntries" }
        function test_links_data() {
            return [{tag: "local", remote: false}, {tag: "remote", remote: true}];
        }
        function test_links(data) {
            const pane = data.remote ? files : sorter;
            const originalRows = pane.rows;
            previewed.target = pane;
            followed.target = pane;
            pane.rows = [{entryId: "link", name: "shortcut", kind: "Link", bytes: "",
                           modified: "", permissions: "", owner: ""}];
            tryVerify(() => !!findLabel(pane, "shortcut"));
            const label = findLabel(pane, "shortcut");
            previewed.clear();
            followed.clear();
            mouseClick(label, 5, label.height / 2);
            tryCompare(previewed, "count", 1);
            compare(followed.count, 0);
            pane.fileActivation = 1;
            pane.folderActivation = 2;
            mouseDoubleClickSequence(findLabel(pane, "shortcut"), 5, 8);
            compare(Array.from(followed.signalArguments[0]), ["link", 1, 2]);
            keyClick(Qt.Key_Return);
            compare(Array.from(followed.signalArguments[1]), ["link", 0, 0]);
            blockedEdit.clear();
            editRequested.clear();
            pane.activateLink("link", false, 3, 0);
            compare(blockedEdit.count, 1);
            compare(editRequested.count, 0);
            pane.fileActivation = 0;
            pane.folderActivation = 0;
            pane.showDeleteDialog();
            const prompt = findChild(pane, "deleteDialog");
            tryCompare(prompt, "opened", true);
            compare(prompt.title, data.remote ? "Delete 1 symbolic link from the server?" : "Delete 1 symbolic link from this computer?");
            verify(findChild(pane, "deleteLinkNotice").visible);
            prompt.reject();
            tryCompare(prompt, "visible", false);
            pane.rows = originalRows;
        }

        function test_doubleClickActions() {
            waitForRendering(sorter);
            const cases = [
                // [file action, folder action, name, expected open, expected transfer (start)]
                [0, 0, "docs", ["4"], null],
                [0, 0, "file10", [], true],
                [1, 0, "file10", [], false],
                [2, 0, "file10", [], null],
                [0, 1, "docs", [], true],
                [0, 2, "docs", [], false],
                [0, 3, "docs", [], null],
            ];
            for (const [file, folder, name, open, start] of cases) {
                sorter.fileActivation = file;
                sorter.folderActivation = folder;
                openedEntries.clear();
                transferred.clear();
                doubleClickRow(name);
                compare(openedEntries.signalArguments.map(args => args[0]), open, `${file}/${folder} ${name}`);
                if (start === null) {
                    compare(transferred.count, 0, `${file}/${folder} ${name}`);
                } else {
                    compare(transferred.count, 1, `${file}/${folder} ${name}`);
                    compare(transferred.signalArguments[0][1], start);
                }
            }
            // View/Edit opens files only; a folder still follows its own action.
            sorter.fileActivation = 3;
            sorter.folderActivation = 0;
            edited.clear();
            transferred.clear();
            doubleClickRow("file10");
            compare(edited.count, 1);
            compare(edited.signalArguments[0][0], [sorter.orderedEntries().find(row => row.name === "file10").entryId]);
            openedEntries.clear();
            doubleClickRow("docs");
            compare([edited.count, transferred.count, openedEntries.count], [1, 0, 1]);
            sorter.fileActivation = 0;
            sorter.folderActivation = 0;
        }

        function test_viewEditMenu() {
            const menuItem = text => {
                const menu = sorter.contextMenu();
                for (let i = 0; i < menu.count; ++i) if (menu.itemAt(i).text === text) return menu.itemAt(i);
                return null;
            };
            const edit = menuItem("View/Edit");
            verify(edit);
            sorter.selectRow(sorter.orderedEntries().findIndex(row => row.name === "docs"), 0);
            verify(!edit.enabled, "folders cannot be edited");
            sorter.selectRow(sorter.orderedEntries().findIndex(row => row.name === "file10"), 0);
            sorter.selectRow(sorter.orderedEntries().findIndex(row => row.name === "file2"), Qt.ControlModifier);
            verify(edit.enabled);
            edited.clear();
            edit.action.trigger();
            compare(edited.count, 1);
            compare(edited.signalArguments[0][0].length, 2);
        }

        // A shift-click over hundreds of rows changes the selection once, not once per row.
        function test_shiftSelectsRangeAtOnce() {
            files.rows = Array.from({ length: 900 }, (_, i) => ({ entryId: String(i), name: "dir" + i,
                kind: "Folder", bytes: "", modified: String(i), permissions: "", owner: "" }));
            const changes = createTemporaryObject(spy, this, { target: files, signalName: "selectedChanged" });
            files.selectRow(10, Qt.NoModifier);
            compare(files.selected.length, 1);
            changes.clear();
            files.selectRow(609, Qt.ShiftModifier);
            compare(changes.count, 1);
            compare(files.selected.length, 600);
            compare(files.selected.map(row => row.entryId),
                    files.orderedEntries().slice(10, 610).map(row => row.entryId));
            // Shift from the same anchor replaces the range; Ctrl+Shift adds to it.
            files.selectRow(5, Qt.ShiftModifier);
            compare(files.selected.length, 6);
            files.selectRow(800, Qt.ShiftModifier | Qt.ControlModifier);
            compare(files.selected.length, 796);
            changes.clear();
            files.restoreSelection(Array.from({ length: 300 }, (_, i) => String(i * 3)));
            compare(changes.count, 2); // cleared, then selected
            compare(files.selected.length, 300);
            files.rows = [];
        }
        Component { id: spy; SignalSpy {} }

        function test_selectAllSkipsParentRow() {
            files.rows = Array.from({ length: 900 }, (_, i) => ({ entryId: String(i), name: "dir" + i,
                kind: "Folder", bytes: "", modified: String(i), permissions: "", owner: "" }));
            const changes = createTemporaryObject(spy, this, { target: files, signalName: "selectedChanged" });
            const table = findChild(files, "columnHeader").view;
            files.selectRow(5, Qt.NoModifier);
            table.forceActiveFocus();
            changes.clear();
            keySequence(StandardKey.SelectAll);
            compare(changes.count, 1);
            // Every entry, without the ".." row.
            compare(files.selected.length, 900);
            verify(!files.selectedRows.includes(0));
            // Shift extends from the first entry afterwards.
            files.selectRow(3, Qt.ShiftModifier);
            compare(files.selected.length, 3);
            files.rows = [];
        }

        function test_linkSorting() {
            const original = files.rows;
            files.rows = [
                {entryId: "1", name: "music", kind: "Folder", bytes: ""},
                {entryId: "2", name: "appdata", kind: "Link", linkToDirectory: true, bytes: ""},
                {entryId: "3", name: "data", kind: "Folder", bytes: ""},
                {entryId: "4", name: "backup.txt", kind: "Link", bytes: ""},
                {entryId: "5", name: "a.txt", kind: "File", bytes: "7"}
            ].map(row => Object.assign({modified: "", permissions: "", owner: ""}, row));
            const names = () => files.orderedEntries().map(row => row.name);
            compare(names(), ["..", "appdata", "data", "music", "a.txt", "backup.txt"]);
            compare(files.orderedEntries()[1].kind, "Link");
            files.ascending = false;
            compare(names(), ["..", "backup.txt", "a.txt", "music", "data", "appdata"]);
            files.folderSort = 1;
            compare(names(), ["..", "music", "data", "appdata", "backup.txt", "a.txt"]);
            files.ascending = true;
            files.folderSort = 0;
            files.rows = original;
        }

        function test_sortingModes() {
            const names = () => sorter.orderedEntries().map(row => row.name);
            sorter.sortKey = 0;
            sorter.ascending = true;
            const lexical = ["file10", "file2", "File2"].sort((a,b) => a.localeCompare(b));
            const natural = ["file2", "File2"].sort((a,b) => a.localeCompare(b)).concat("file10");
            compare(names(), ["Archive", "docs"].concat(lexical));
            sorter.nameSort = 1; // Case sensitive: uppercase first, by code point.
            compare(names(), ["Archive", "docs", "File2", "file10", "file2"]);
            sorter.nameSort = 2; // Natural: 2 before 10.
            compare(names(), ["Archive", "docs"].concat(natural));
            // Prioritize flips folders to the bottom when descending; keep-on-top does not.
            sorter.ascending = false;
            compare(names(), natural.slice().reverse().concat(["docs", "Archive"]));
            sorter.folderSort = 1;
            compare(names(), ["docs", "Archive"].concat(natural.slice().reverse()));
            sorter.folderSort = 2; // Inline: folders sorted among files.
            sorter.ascending = true;
            compare(names(), ["Archive", "docs"].concat(natural));
            // Sizes follow the chosen format.
            sorter.sizeFormat = { mode: 1, thousandsSeparator: true, decimals: 1 };
            compare(sorter.displayText(sorter.rows[1], 1), "2" + Qt.locale().decimalPoint + "0 KiB");
            compare(sorter.displayText(sorter.rows[0], 1), "5 B");
            // Local folders show how many entries they hold instead of a size.
            compare(sorter.displayText({ kind: "Folder", bytes: "", items: "8" }, 1), "8 items");
            compare(sorter.displayText({ kind: "Folder", bytes: "", items: "1" }, 1), "1 item");
            compare(sorter.displayText({ kind: "Folder", bytes: "", items: "0" }, 1), "0 items");
            compare(sorter.displayText({ kind: "Folder", bytes: "", items: "" }, 1), "");
            sorter.nameSort = 0;
            sorter.folderSort = 0;
        }

        function test_dragDestinations() {
            const original = files.rows;
            files.rows = [{entryId: "movies", name: "Movies", kind: "Folder"},
                          {entryId: "notes", name: "notes.txt", kind: "File"}];
            files.canTransfer = true;
            files.dropPath = key => ({ "": "/data", "..": "/", movies: "/data/Movies", "tree:7:1": "/media" })[key];
            sorter.dropPath = key => key === "5" ? "/home/Archive" : key;
            const remote = findChild(files, "columnHeader").view;
            const local = findChild(sorter, "columnHeader").view;
            const upload = createTemporaryObject(spy, this, {target: files, signalName: "droppedEntries"});
            const download = createTemporaryObject(spy, this, {target: sorter, signalName: "droppedEntries"});
            function dragBetweenRows(source, destination, path, area) {
                const from = source.mapToItem(sorter, 15, 8);
                const to = destination.mapToItem(sorter, 46, 10);
                mousePress(sorter, from.x, from.y);
                mouseMove(sorter, from.x, from.y + 25, 20, Qt.LeftButton);
                mouseMove(sorter, from.x, from.y + 40, 20, Qt.LeftButton);
                mouseMove(sorter, to.x - 1, to.y, 20, Qt.LeftButton);
                mouseMove(sorter, to.x, to.y, 20, Qt.LeftButton);
                tryCompare(area, "showing", true);
                compare(area.path, path);
                const hotspot = area.mapToItem(sorter, area.drag.x, area.drag.y);
                verify(Math.abs(hotspot.x - to.x) <= 1 && Math.abs(hotspot.y - to.y) <= 1);
                compare(!!area.rowItem, path !== "/data");
                mouseRelease(sorter, to.x, to.y);
                tryCompare(area, "showing", false);
            }
            tryVerify(() => !!remote.itemAtCell(Qt.point(0, 2)) && !!local.itemAtCell(Qt.point(0, 2)));
            waitForRendering(remote);
            const area = findChild(files, "transferDropArea");
            for (const [row, key, path] of [[1, "movies", "/data/Movies"], [0, "..", "/"], [2, "", "/data"]]) {
                upload.clear();
                dragBetweenRows(local.itemAtCell(Qt.point(0, 2)), remote.itemAtCell(Qt.point(0, row)), path, area);
                compare(upload.count, 1);
                compare(upload.signalArguments[0][1], "local");
                compare(upload.signalArguments[0][2], key);
            }
            dragBetweenRows(remote.itemAtCell(Qt.point(0, 2)), local.itemAtCell(Qt.point(0, 0)),
                "/home/Archive", findChild(sorter, "transferDropArea"));
            compare(Array.from(download.signalArguments[0]), [["notes"], "remote", "5"]);
            const trees = createTemporaryObject(treeTargets, sorter.parent, {y: 300, z: 20});
            trees.localView.model.navigate("/");
            tryVerify(() => !!trees.localView.itemAtCell(Qt.point(0, 0)));
            sorter.selectRow(2, Qt.NoModifier);
            sorter.selectRow(3, Qt.ControlModifier);
            dragBetweenRows(local.itemAtCell(Qt.point(0, 2)), trees.remoteView.itemAtIndex(0),
                "/media", findChild(trees.remoteView, "transferDropArea"));
            compare(upload.signalArguments[1][0].length, 2);
            compare(upload.signalArguments[1][2], "tree:7:1");
            dragBetweenRows(remote.itemAtCell(Qt.point(0, 2)), trees.localView.itemAtCell(Qt.point(0, 0)),
                "/", findChild(trees.localView, "transferDropArea"));
            compare(download.signalArguments[1][2], "/");
            files.canTransfer = false;
            files.rows = original;
            files.dropPath = sorter.dropPath = null;
        }
        function test_dragColumns() {
            for (const pane of [files, queue]) {
                const header = findChild(pane, "columnHeader");
                const first = header.widths[0];
                const second = header.widths[1];
                const sort = pane.sortColumn;
                mouseDrag(header, first - 3, 10, -40, 0, Qt.LeftButton);
                compare(header.widths[0], first - 40);
                mouseDrag(header, 40, 10, first - 40 + second - 45, 0, Qt.LeftButton);
                compare(header.order, [1, 0, 2, 3, 4, 5]);
                compare(pane.sortColumn, sort);
                waitForRendering(header);
                if (pane === files) {
                    const name = header.view.itemAtCell(Qt.point(1, 0));
                    compare(name.value, "..");
                    compare(name.x, second);
                    compare(name.width, first - 40);
                }
                const saved = pane.columnLayout;
                pane.columnLayout = "";
                compare(header.order[0], 0);
                pane.columnLayout = saved;
                compare(header.order[0], 1);
                compare(header.widths[0], first - 40);
                pane.hiddenColumns = 2;
                compare(header.widths[1], 0);
                pane.hiddenColumns = 0;
                compare(header.widths[1], second);
                pane.columnLayout = "";
            }
        }
        function test_resetColumns() {
            for (const pane of [files, queue]) {
                const other = pane === files ? queue : files;
                const header = findChild(pane, "columnHeader");
                const defaults = header.widths.slice();
                const sort = pane.sortColumn;
                const custom = JSON.stringify({ order: [1, 0, 2, 3, 5, 4], widths: [150, 100, 120, 110, 90, 130] });
                if (pane === files) {
                    files.sizeWidth = 123;
                    files.typeWidth = 145;
                }
                pane.columnLayout = other.columnLayout = custom;
                pane.hiddenColumns = other.hiddenColumns = 4;
                mouseClick(pane, 50, 10, Qt.RightButton);
                const menu = findChild(pane, "columnsMenu");
                tryCompare(menu, "opened", true);
                waitForRendering(menu.contentItem);
                mouseClick(menu.itemAt(menu.count - 1));
                tryCompare(menu, "visible", false);
                compare(pane.columnLayout, "");
                compare(pane.hiddenColumns, 0);
                compare(header.order, [0, 1, 2, 3, 4, 5]);
                compare(header.widths, defaults);
                compare(pane.sortColumn, sort);
                compare(other.columnLayout, custom);
                compare(other.hiddenColumns, 4);
                other.columnLayout = "";
                other.hiddenColumns = 0;
            }
        }
        function test_resizeFromRightSide() {
            for (const pane of [files, queue]) {
                const header = findChild(pane, "columnHeader");
                waitForRendering(header);
                const column = header.order[0];
                const before = header.widths[column];
                mouseDrag(header, before + 2, 10, -20, 0, Qt.LeftButton);
                compare(header.widths[column], before - 20);
                pane.columnLayout = "";
            }
        }
        function test_resizeEveryColumn() {
            for (const pane of [files, queue]) {
                const header = findChild(pane, "columnHeader");
                let edge = 0;
                for (const column of header.order) {
                    waitForRendering(header);
                    const before = header.widths[column];
                    edge += before;
                    mouseDrag(header, edge - 3, 10, -20, 0, Qt.LeftButton);
                    compare(header.widths[column], before - 20);
                    edge -= 20;
                }
                pane.columnLayout = "";
            }
        }
        SignalSpy { id: renamed; target: files; signalName: "renameEntry" }
        SignalSpy { id: opened; target: files; signalName: "openEntry" }
        SignalSpy { id: created; target: files; signalName: "createDirectory" }
        SignalSpy { id: createdFile; target: files; signalName: "createFile" }
        // Right-click → New file, just below New folder.
        function test_newFile() {
            const table = findChild(files, "columnHeader").view;
            const menu = files.contextMenu();
            files.rows = [{entryId: "f", name: "New file", bytes: "0", kind: "File",
                           modified: "", permissions: "", owner: ""}];
            for (const cancel of [true, false]) {
                mouseClick(table, 80, 85, Qt.RightButton);
                tryCompare(menu, "opened", true);
                waitForRendering(menu.contentItem);
                compare(menu.itemAt(6).text, "New folder");
                compare(menu.itemAt(7).text, "New file");
                mouseClick(menu.itemAt(7));
                const dialog = findChild(files, "folderDialog");
                tryCompare(dialog, "opened", true);
                compare(dialog.title, "Create new file");
                const editor = findChild(dialog.contentItem, "folderName");
                tryVerify(() => editor.activeFocus);
                compare(editor.selectedText, "New file (2)", "an unused name is offered");
                editor.text = "New file";
                verify(!findChild(dialog.contentItem, "createFolderButton").enabled, "existing names are refused");
                editor.text = "notes.txt";
                keyClick(cancel ? Qt.Key_Escape : Qt.Key_Return);
                tryCompare(dialog, "visible", false);
                compare(createdFile.count, cancel ? 0 : 1);
            }
            compare(Array.from(createdFile.signalArguments[0]), [files.revision, "notes.txt"]);
            compare(created.count, 0, "no folder is made");
            createdFile.clear();
            // New folder afterwards is a folder again.
            files.startNewFolder();
            const dialog = findChild(files, "folderDialog");
            tryCompare(dialog, "opened", true);
            compare(dialog.title, "Create directory");
            keyClick(Qt.Key_Escape);
            tryCompare(dialog, "visible", false);
            files.rows = [];
        }
        function test_newFolder() {
            const table = findChild(files, "columnHeader").view;
            const menu = files.contextMenu();
            for (const cancel of [true, false]) {
                mouseClick(table, 80, 85, Qt.RightButton);
                tryCompare(menu, "opened", true);
                waitForRendering(menu.contentItem);
                mouseClick(menu.itemAt(6));
                const dialog = findChild(files, "folderDialog");
                tryCompare(dialog, "opened", true);
                verify(!findChild(table, "renameEditor"));
                const editor = findChild(dialog.contentItem, "folderName");
                tryVerify(() => editor.activeFocus);
                compare(editor.selectedText, "New folder");
                editor.text = "Projects";
                keyClick(cancel ? Qt.Key_Escape : Qt.Key_Return);
                tryCompare(dialog, "visible", false);
                compare(created.count, cancel ? 0 : 1);
                compare(files.orderedEntries().length, 1);
            }
            compare(Array.from(created.signalArguments[0]), [files.revision, "Projects"]);
            created.clear();
        }
        // Refresh sits between the edit and creation sections; Main.qml runs F5's Refresh for it.
        function test_refreshMenu() {
            const table = findChild(files, "columnHeader").view;
            const menu = files.contextMenu();
            refreshed.clear();
            mouseClick(table, 80, 85, Qt.RightButton);
            tryCompare(menu, "opened", true);
            waitForRendering(menu.contentItem);
            compare(menu.itemAt(2).text, "View/Edit");
            const item = menu.itemAt(4);
            compare(menu.itemAt(6).text, "New folder");
            compare(item.text, "Refresh");
            compare(item.icon.name, "view-refresh");
            verify(item.enabled);
            mouseClick(item);
            tryCompare(menu, "visible", false);
            compare(refreshed.count, 1);
            files.available = false;
            verify(!item.enabled, "a list with no folder has nothing to refresh");
            item.action.trigger();
            compare(refreshed.count, 1);
            files.available = true;
        }
        function test_newFolderRejectsExisting() {
            files.rows = [{entryId: "dir", name: "New folder", bytes: "", kind: "Folder",
                           modified: "", permissions: "", owner: ""}];
            const dialog = findChild(files, "folderDialog");
            files.startNewFolder();
            tryCompare(dialog, "opened", true);
            const editor = findChild(dialog.contentItem, "folderName");
            compare(editor.text, "New folder (2)");
            editor.text = "New folder";
            verify(!findChild(dialog.contentItem, "createFolderButton").enabled);
            keyClick(Qt.Key_Return);
            compare(created.count, 0);
            verify(dialog.visible);
            editor.text = "Other";
            keyClick(Qt.Key_Return);
            tryCompare(dialog, "visible", false);
            compare(created.count, 1);
            created.clear();
            files.rows = [];
        }
        function test_revealFolder() {
            const table = findChild(files, "columnHeader").view;
            files.rows = Array.from({length: 60}, (_, i) => ({
                entryId: String(i), name: "Dir" + String(i).padStart(2, "0"), kind: "Folder", bytes: "",
                modified: "", permissions: "", owner: ""
            }));
            files.revealFolder("Dir55");
            tryCompare(table, "currentRow", 56);
            compare(files.selected.length, 1);
            compare(files.selected[0].name, "Dir55");
            tryVerify(() => {
                const cell = table.itemAtCell(Qt.point(0, 56));
                return cell && cell.y >= table.contentY && cell.y + cell.height <= table.contentY + table.height;
            });
            files.rows = [];
        }
        function test_revealAfterChange() {
            const table = findChild(files, "columnHeader").view;
            const entries = Array.from({length: 50}, (_, i) => ({
                entryId: String(i), name: "Item" + i, kind: "File", bytes: "1",
                modified: "", permissions: "", owner: ""
            }));
            for (const name of ["ZZZ", "AAA"]) {
                files.rows = entries.concat([Object.assign({}, entries[0], {entryId: name, name})]);
                files.revealEntry(name);
                const row = name === "ZZZ" ? 51 : 1;
                tryCompare(table, "currentRow", row);
                compare(files.selected[0].entryId, name);
                tryVerify(() => {
                    const cell = table.itemAtCell(Qt.point(0, row));
                    return cell && cell.y >= table.contentY && cell.y + cell.height <= table.contentY + table.height;
                });
            }
            files.rows = [];
        }
        function test_renameActions() {
            const table = findChild(files, "columnHeader").view;
            const menu = files.contextMenu();
            files.columnLayout = JSON.stringify({order: [1, 0, 2, 3, 4, 5], widths: [200, 90, 100, 100, 100, 100]});
            files.rows = [{entryId: "doc", name: "Report.txt", bytes: "1", kind: "File",
                           modified: "", permissions: "", owner: ""}];
            waitForRendering(table);
            const size = table.itemAtCell(Qt.point(0, 1));
            mouseClick(size);
            keyClick(Qt.Key_F2);
            tryVerify(() => findChild(table, "renameEditor")?.activeFocus);
            compare(findChild(table, "renameEditor").selectedText, "Report");
            keyClick(Qt.Key_Escape);
            tryVerify(() => !findChild(table, "renameEditor"));
            mouseClick(size, 30, 12, Qt.RightButton);
            tryCompare(menu, "opened", true);
            waitForRendering(menu.contentItem);
            const rename = Array.from({length: menu.count}, (_, i) => menu.itemAt(i)).find(item => item.text === "Rename");
            mouseClick(rename);
            tryCompare(menu, "visible", false);
            tryVerify(() => findChild(table, "renameEditor")?.activeFocus);
            compare(findChild(table, "renameEditor").text, "Report.txt");
            keyClick(Qt.Key_Escape);
            files.rows = [];
            files.columnLayout = "";
        }
        function test_slowRename() {
            const table = findChild(files, "columnHeader").view;
            files.rows = [{entryId: "dir", name: "Folder", bytes: "", kind: "Folder",
                           modified: "", permissions: "", owner: ""}];
            waitForRendering(table);
            const cell = table.itemAtCell(Qt.point(0, 1));
            mouseClick(cell, 32, 12);
            wait(Qt.styleHints.mouseDoubleClickInterval + 50);
            mouseClick(cell, 32, 12);
            tryVerify(() => findChild(table, "renameEditor") !== null);
            const editor = findChild(table, "renameEditor");
            compare(editor.text, "Folder");
            // The editor starts after the icon, so the icon stays visible while renaming.
            verify(editor.mapToItem(cell, 0, 0).x >= 16 + cell.leftPadding);
            // The text line, and with it the selection, is centred vertically in the row.
            const line = editor.positionToRectangle(0);
            verify(Math.abs(line.y + line.height / 2 - editor.height / 2) <= 1);
            editor.text = "Updated";
            keyClick(Qt.Key_Return);
            tryCompare(renamed, "count", 1);
            compare(Array.from(renamed.signalArguments[0]), ["dir", "Updated"]);
            // Focus leaving the editor accepts the edit, Escape still cancels it.
            for (const cancel of [false, true]) {
                renamed.clear();
                mouseClick(cell, 32, 12);
                keyClick(Qt.Key_F2);
                tryVerify(() => findChild(table, "renameEditor")?.activeFocus);
                findChild(table, "renameEditor").text = "Clicked";
                if (cancel) keyClick(Qt.Key_Escape);
                else pathField.forceActiveFocus();
                tryVerify(() => !findChild(table, "renameEditor"));
                wait(50);
                compare(renamed.count, cancel ? 0 : 1);
                if (!cancel) compare(Array.from(renamed.signalArguments[0]), ["dir", "Clicked"]);
            }
            renamed.clear();
            // Clicking another row in the list also accepts it.
            files.rows = [{entryId: "dir", name: "Folder", bytes: "", kind: "Folder",
                           modified: "", permissions: "", owner: ""},
                          {entryId: "other", name: "Other", bytes: "", kind: "Folder",
                           modified: "", permissions: "", owner: ""}];
            waitForRendering(table);
            mouseClick(table.itemAtCell(Qt.point(0, 1)), 32, 12);
            keyClick(Qt.Key_F2);
            tryVerify(() => findChild(table, "renameEditor")?.activeFocus);
            findChild(table, "renameEditor").text = "Clicked";
            mouseClick(table.itemAtCell(Qt.point(0, 2)), 32, 12);
            tryVerify(() => !findChild(table, "renameEditor"));
            compare(renamed.count, 1);
            compare(Array.from(renamed.signalArguments[0]), ["dir", "Clicked"]);
            compare(files.selected[0].entryId, "other");
            renamed.clear();
            // Clicks inside the editor keep editing; a click on empty space accepts.
            keyClick(Qt.Key_F2);
            tryVerify(() => findChild(table, "renameEditor")?.activeFocus);
            const open = findChild(table, "renameEditor");
            open.text = "Empty";
            mouseClick(open, 10, open.height / 2);
            wait(50);
            verify(findChild(table, "renameEditor")?.activeFocus);
            compare(renamed.count, 0);
            mouseClick(table, table.width / 2, table.height - 20);
            tryVerify(() => !findChild(table, "renameEditor"));
            compare(renamed.count, 1);
            compare(Array.from(renamed.signalArguments[0]), ["other", "Empty"]);
            renamed.clear();
            files.rows = [{entryId: "dir", name: "Folder", bytes: "", kind: "Folder",
                           modified: "", permissions: "", owner: ""}];
            waitForRendering(table);
            mouseDoubleClickSequence(table.itemAtCell(Qt.point(0, 1)), 32, 12);
            tryCompare(opened, "count", 1);
            wait(Qt.styleHints.mouseDoubleClickInterval + 50);
            verify(!findChild(table, "renameEditor"));
            files.rows = [];
        }
        function test_fitColumns() {
            const original = backend.transferRows;
            const longText = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW";
            files.rows = Array.from({length: 50}, (_, i) => ({
                entryId: String(i), name: i === 49 ? "z" + longText : "a" + i,
                bytes: "1", kind: "File", modified: "1700000000", permissions: "", owner: ""
            }));
            backend.transferRows = Array.from({length: 50}, (_, i) => Object.assign({}, original[0],
                {id: String(i), source: i === 49 ? longText : "a"}));
            for (const pane of [files, queue]) {
                const header = findChild(pane, "columnHeader");
                pane.columnLayout = JSON.stringify({order: [1, 0, 2, 3, 4, 5], widths: [90, 100, 100, 100, 100, 100]});
                waitForRendering(header);
                mouseDoubleClickSequence(header, 187, 10);
                const fitted = header.widths[0];
                verify(fitted > 300);
                compare(header.widths[1], 100);
                compare(JSON.parse(pane.columnLayout).widths[0], fitted);
                if (pane === files) files.rows = [];
                else backend.transferRows = original;
                waitForRendering(header);
                mouseDoubleClickSequence(header, 100 + fitted - 3, 10);
                verify(header.widths[0] < fitted);
                compare(header.order[0], 1);
                pane.columnLayout = "";
            }
        }
        function test_history() {
            visits.visit("/a");
            visits.visit("/b");
            visits.visit("/a");
            mousePress(files, 50, 40, Qt.BackButton);
            compare(visits.current, 1);
            mouseMove(files, 110, 65);
            mouseRelease(files, 110, 65, Qt.BackButton);
            compare(visits.current, 1);
            mouseClick(pathField, 50, 10, Qt.ForwardButton);
            compare(visits.current, 2);
            mouseClick(files, 50, 40, Qt.BackButton);
            visits.visit("/c");
            compare(visits.paths, ["/a", "/b", "/c"]);
        }
        function test_order() {
            mouseClick(files, 50, 10);
            compare(files.ascending, false);
            mouseClick(files, 50, 10);
            compare(files.ascending, true);
            for (const state of [[0, true], [0, false], [-1, false]]) {
                mouseClick(queue, 50, 10);
                compare(queue.sortColumn, state[0]);
                compare(queue.ascending, state[1]);
            }
        }
        function menuItem(menu, text) {
            for (let i = 0; i < menu.count; ++i) {
                const item = menu.itemAt(i);
                if (item.text === text) return item;
            }
            fail("Missing queue action " + text);
        }
        function test_queueTabs() {
            const menu = queue.contextMenu();
            const tabs = findChild(queue, "queueTabs");
            const original = backend.transferRows;
            for (const [index, category] of ["queued", "failed", "successful"].entries()) {
                backend.transferRows = ["one", "two"].map(id => Object.assign({}, original[0],
                    {id, category, canRequeue: index > 0}));
                mouseClick(tabs.itemAt(index), 15, 8, Qt.RightButton);
                tryCompare(menu, "opened", true);
                compare(tabs.currentIndex, index);
                compare(menuItem(menu, "Process Queue").visible, index === 0);
                compare(menuItem(menu, "Set Priority").visible, index === 0);
                compare(menuItem(menu, "Action after queue completion").visible, index === 0);
                compare(menuItem(menu, "Reset and requeue all").visible, index > 0);
                compare(menuItem(menu, "Automatically remove successful transfers").visible, index === 2);
                verify(!menuItem(menu, "Remove selected").enabled);
                verify(menuItem(menu, "Export…").enabled);
                menu.dismiss();
                tryCompare(menu, "visible", false);
                mouseClick(queue, 50, 35, Qt.LeftButton);
                mouseClick(queue, 50, 59, Qt.LeftButton, Qt.ControlModifier);
                mouseClick(queue, 50, 35, Qt.RightButton);
                tryCompare(menu, "opened", true);
                compare(menu.selection.length, 2);
                if (index) {
                    backend.requeued = [];
                    mouseClick(menuItem(menu, "Reset and requeue selected files"));
                    tryCompare(menu, "visible", false);
                    compare(backend.requeued, ["one", "two"]);
                } else {
                    const completion = findChild(queue, "completionMenu");
                    mouseClick(menuItem(menu, "Action after queue completion"));
                    tryCompare(completion, "opened", true);
                    compare(completion.count, 7);
                    mouseClick(completion.itemAt(2));
                    tryCompare(queue, "completionAction", 2);
                    tryCompare(menu, "visible", false);
                }
            }
            tabs.currentIndex = 0;
            backend.transferRows = original;
        }
        function test_queueAnchorFollowsJob() {
            const list = findChild(queue, "transferList");
            const original = backend.transferRows, sort = queue.sortColumn, asc = queue.ascending;
            try {
                queue.sortColumn = -1;
                backend.transferRows = ["3", "1", "2"].map(id => Object.assign({}, original[0], {id, total:id}));
                list.select(0, Qt.NoModifier);
                queue.ascending = true;
                queue.sortColumn = 3;
                list.select(1, Qt.ShiftModifier);
                compare(list.selectedIds, ["2", "3"]);
                backend.transferRows = backend.transferRows.slice(1);
                list.select(1, Qt.ShiftModifier);
                compare(list.selectedIds, ["2"]);
            } finally {
                list.select(-1, Qt.NoModifier);
                queue.sortColumn = sort;
                queue.ascending = asc;
                backend.transferRows = original;
            }
        }
        function test_scanCountsPreserveSortedQueue() {
            const previous = queue.sortColumn;
            queue.sortColumn = 5;
            const list = findChild(queue, "transferList");
            const progress = count => ({first: Object.assign({}, backend.transferRows[0], {phase:"Scanning folder", status:"Scanning folder · " + count})});
            backend.progressRows = progress(1);
            const first = list.visibleJobs;
            backend.progressRows = progress(900);
            verify(list.visibleJobs === first);
            compare(queue.current(first[0]).status, "Scanning folder · 900");
            backend.progressRows = null;
            queue.sortColumn = previous;
        }
        // Sorting a long queue takes long as well, so a new status moves a row with the lists.
        function test_queueSortsRunningByStatus() {
            const list = findChild(queue, "transferList");
            const original = backend.transferRows, sort = queue.sortColumn, asc = queue.ascending;
            const row = (id, status) => Object.assign({}, original[0], { id, status });
            queue.sortColumn = 5;
            queue.ascending = true;
            backend.transferRows = [row("a", "Queued"), row("b", "Queued")];
            backend.progressRows = { a: row("a", "Transferring") };
            compare(list.visibleJobs.map(job => job.id), ["a", "b"]);
            compare(queue.current(list.visibleJobs[0]).status, "Transferring");
            backend.transfersRunning = true;
            tryVerify(() => list.visibleJobs[0].id === "b", 5000);
            backend.transfersRunning = false;
            backend.progressRows = null;
            backend.transferRows = original;
            queue.sortColumn = sort;
            queue.ascending = asc;
        }
        // Running transfers move as smoothly in a long queue, whose lists take long to rebuild.
        function test_queueProgressInLongQueue() {
            const original = backend.transferRows;
            backend.transferRows = Array.from({ length: 20000 }, (_, i) => Object.assign({}, original[0], { id: "job" + i }));
            backend.progressUpdates = backend.listUpdates = 0;
            backend.transfersRunning = true;
            tryVerify(() => backend.progressUpdates >= 3, 5000);
            compare(backend.listUpdates, 0);
            tryVerify(() => backend.listUpdates > 0, 5000);
            verify(backend.progressUpdates > backend.listUpdates);
            backend.transfersRunning = false;
            backend.transferRows = original;
        }
        // The activity lights follow the bytes: a stuck transfer still has an average speed.
        function test_queueActivity() {
            const row = (direction, bytes, phase) => ({ direction, bytes, phase: phase ?? "Transferring", speed: "1024" });
            backend.transfersRunning = true;
            backend.progressRows = { a: row("Download", "0") };
            verify(queue.downloading && !queue.uploading);
            backend.progressRows = { a: row("Download", "0") };
            verify(!queue.downloading);
            backend.progressRows = { a: row("Download", "0"), b: row("Upload", "10") };
            verify(!queue.downloading && queue.uploading);
            backend.progressRows = { a: row("Download", "5"), b: row("Upload", "20") };
            verify(queue.downloading && queue.uploading);
            backend.progressRows = { a: row("Download", "0", "Scanning folder"), b: row("Upload", "20") };
            verify(queue.downloading && !queue.uploading);
            backend.transfersRunning = false;
            verify(!queue.downloading && !queue.uploading);
            backend.progressRows = null;
        }
        function test_queueSpeedAndDelete() {
            const original = backend.transferRows;
            const row = (id, direction, speed, canRemove, canCancel) => Object.assign({}, original[0],
                { id, direction, speed, canRemove, canCancel: canCancel ?? true });
            // "up" is finalizing: it can be neither removed nor stopped.
            backend.transferRows = [row("up", "Upload", "2048", false, false), row("down", "Download", "1024", false),
                                    row("down2", "Download", "1024", true), row("idle", "Download", "", true)];
            queue.sizeFormat = { mode: 1, thousandsSeparator: true, decimals: 1 };
            const point = Qt.locale().decimalPoint;
            compare(queue.speedSummary, "↓ 2" + point + "0 KiB/s  ↑ 2" + point + "0 KiB/s");
            // Del removes the selection at once, stopping running transfers ("down") and keeping
            // those that can no longer be stopped.
            mouseClick(queue, 50, 35, Qt.LeftButton);
            keyClick(Qt.Key_Down, Qt.ShiftModifier);
            compare(findChild(queue, "transferList").selectedIds, ["up", "down"]);
            backend.removed = [];
            keyClick(Qt.Key_Delete);
            compare(backend.removed, ["down"]);
            backend.transferRows = [row("idle", "Download", "", true)];
            compare(queue.speedSummary, "");
            // The line under a running transfer.
            compare(queue.clock(3725), "01:02:05");
            compare(queue.clock(""), "00:00:00");
            const running = Object.assign({}, original[0], { bytes: "500", total: "2000", speed: "1024" });
            compare(queue.fraction(running), 0.25);
            compare(queue.fraction(Object.assign({}, running, { total: "" })), -1);
            compare(queue.progressText(running), "500 B (1" + point + "0 KiB/s)");
            queue.sizeFormat = { mode: 0, thousandsSeparator: true, decimals: 1 };
            compare(queue.progressText(Object.assign({}, running, { bytes: "5694554112", speed: "" })),
                    "5" + Qt.locale().groupSeparator + "694" + Qt.locale().groupSeparator + "554"
                    + Qt.locale().groupSeparator + "112 bytes");
            backend.transferRows = original;
        }
        function conflictRow(id) {
            return Object.assign({}, backend.transferRows[0], {
                id, category: "failed", canResolve: true, canReplace: true,
                source: "/local/" + id, destination: "/remote/" + id,
                sourceSize: "", sourceModified: "", targetSize: "", targetModified: ""
            });
        }
        function test_serialConflictPrompts() {
            const original = backend.transferRows;
            const dialog = findChild(queue, "conflictDialog");
            backend.transferRows = ["a","b","c","d"].map(conflictRow);
            const notify = id => backend.transferConflict(id, "/remote/"+id, true, true, "/local/"+id, []);
            notify("a");
            tryCompare(dialog, "opened", true);
            dialog.action = "rename";
            queue.canPrompt = false;
            notify("b");
            notify("b");
            notify("c");
            notify("d");
            compare(dialog.jobId, "a");
            compare(dialog.action, "rename");
            backend.queueSaving = true;
            mouseClick(findChild(dialog, "confirmConflict"));
            tryCompare(dialog, "visible", false);
            queue.canPrompt = true;
            // A batch decision resolved b and another operation removed c.
            backend.transferRows = backend.transferRows.filter(row => row.id === "d");
            backend.queueSaving = false;
            tryCompare(dialog, "opened", true);
            compare(dialog.jobId, "d");
            compare(queue.pendingConflicts.length, 0);
            dialog.close();
            tryCompare(dialog, "visible", false);
            backend.transferRows = original;
            findChild(queue, "queueTabs").currentIndex = 0;
        }
        function test_conflictPrompt() {
            const original = backend.transferRows;
            backend.transferRows = [
                Object.assign(conflictRow("job"), {source: "/mnt/file.vbk", destination: "/home/me/file.vbk",
                    direction: "Download", sourceSize: "132304031744", sourceModified: "1764579255",
                    targetSize: "7743995904", targetModified: "1765925726"}),
                Object.assign(conflictRow("up"), {canReplace: false})
            ];
            const dialog = findChild(queue, "conflictDialog");
            backend.transferConflict("job", "/home/me/file.vbk", false, true, "/mnt/file.vbk",
                                     ["132304031744", "1764579255", "7743995904", "1765925726"]);
            tryCompare(dialog, "opened", true);
            const group = Qt.locale().groupSeparator;
            const texts = [];
            const collect = item => {
                if (item.text !== undefined && item.visible) texts.push(item.text);
                for (const child of item.children) collect(child);
            };
            collect(dialog.contentItem);
            verify(texts.includes("/mnt/file.vbk"));
            verify(texts.includes("/home/me/file.vbk"));
            verify(texts.includes("132" + group + "304" + group + "031" + group + "744 B"), texts.join("|"));
            verify(texts.includes("7" + group + "743" + group + "995" + group + "904 B"));
            const all = findChild(dialog, "allConflicts");
            const remember = findChild(dialog, "rememberConflict");
            const confirm = findChild(dialog, "confirmConflict");
            const save = findChild(dialog, "saveConflictRule");
            verify(!all.checked && !remember.checked);
            compare(confirm.text, "Overwrite");
            compare(dialog.action, "replace");
            dialog.action = "size_or_newer";
            mouseClick(findChild(dialog, "confirmConflict"));
            compare(backend.resolved, ["once", "job", "size_or_newer", "", false]);
            tryCompare(dialog, "visible", false);

            // Without safe replacement only Rename and Skip apply.
            backend.transferConflict("up", "/remote/a", true, false, "/local/a", ["", "", "", ""]);
            tryCompare(dialog, "opened", true);
            compare(dialog.action, "rename");
            texts.length = 0;
            collect(dialog.contentItem);
            verify(texts.includes("Size unknown") && texts.includes("Date unknown"));
            compare(confirm.text, "Rename");
            mouseClick(all);
            dialog.action = "skip";
            compare(confirm.text, "Skip");
            mouseClick(confirm);
            compare(backend.resolved, ["rule", "up", "skip", "queue"]);
            tryCompare(dialog, "visible", false);

            for (const applyAll of [false, true]) {
                dialog.showFor("job", "/a", "/b", true, []);
                tryCompare(dialog, "opened", true);
                verify(!all.checked && !remember.checked);
                if (applyAll) mouseClick(all);
                mouseClick(remember);
                backend.resolved = [];
                mouseClick(confirm);
                tryCompare(save, "opened", true);
                texts.length = 0;
                collect(save.contentItem);
                verify(texts.some(text => text.includes("without asking")));
                verify(texts.some(text => text.includes("Overwrite")));
                keyClick(Qt.Key_Escape);
                tryCompare(save, "visible", false);
                verify(dialog.opened && remember.checked && all.checked === applyAll);
                compare(backend.resolved, []);
                mouseClick(confirm);
                tryCompare(save, "opened", true);
                mouseClick(findChild(save, "saveConflictDefault"));
                compare(backend.resolved, ["rule", "job", "replace", applyAll ? "queue_and_future" : "future"]);
                tryCompare(dialog, "visible", false);
            }
            backend.transferRows = original;
            tryCompare(dialog, "visible", false);
            findChild(queue, "queueTabs").currentIndex = 0;
        }
        function test_deletePromptKeys() {
            const dialog = findChild(sorter, "deleteDialog");
            // Enter confirms with the default button.
            deleted.clear();
            dialog.entryIds = ["1"];
            dialog.open();
            tryCompare(dialog, "opened", true);
            verify(findChild(sorter, "deleteButton").activeFocus);
            keyClick(Qt.Key_Return);
            tryCompare(dialog, "visible", false);
            compare(deleted.count, 1);
            compare(deleted.signalArguments[0][0], ["1"]);
            // Escape cancels.
            dialog.open();
            tryCompare(dialog, "opened", true);
            keyClick(Qt.Key_Escape);
            tryCompare(dialog, "visible", false);
            compare(deleted.count, 1);
        }
        function test_queue() {
            const menu = queue.contextMenu();
            mouseClick(queue, 50, 35, Qt.RightButton);
            tryCompare(menu, "opened", true);
            waitForRendering(menu.contentItem);
            compare(menu.entry.id, "first");
            const levels = findChild(queue, "priorityMenu");
            compare(levels.count, 5);
            compare([0, 1, 2, 3, 4].map(index => levels.itemAt(index).text),
                    ["Highest", "High", "Normal", "Low", "Lowest"]);
            verify(levels.itemAt(2).checked && !levels.itemAt(1).checked);
            const originalRows = backend.transferRows;
            backend.transferRows = [];
            compare(menu.entry.id, "first");
            menu.close();
            tryCompare(menu, "visible", false);
            mouseClick(queue, 50, 100, Qt.RightButton);
            tryCompare(menu, "opened", true);
            waitForRendering(menu.contentItem);
            verify(!menu.entry.id);
            verify(!menuItem(menu, "Remove selected").enabled);
            menu.close();
            backend.transferRows = originalRows;
        }
    }
}
