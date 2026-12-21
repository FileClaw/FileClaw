import QtQuick
import QtTest
import "../qml"

// The file list's context menu for empty space opens at the mouse, however far the list is scrolled.
Item {
    width: 900
    height: 400

    FileList {
        id: files
        anchors.fill: parent
        rows: Array.from({ length: 200 }, (_, i) => ({ entryId: String(i), name: "file" + i, kind: "File",
                                                       bytes: "1", modified: "1", permissions: "", owner: "" }))
        // Narrow columns leave empty space to the right of every row.
        columnLayout: JSON.stringify({ order: [0, 1, 2, 3], widths: [200, 80, 80, 150], automatic: false })
        revision: "0"; available: true; working: false; remote: false; canTransfer: false; atRoot: true
    }

    TestCase {
        name: "FileListMenu"
        when: windowShown

        function test_menuOpensAtMouseBesideRows() {
            const table = files.tableView;
            waitForRendering(files);
            verify(table.contentWidth < table.width - 100);
            for (const scroll of [0, 1500]) {
                table.contentY = scroll;
                waitForRendering(files);
                files.selectRow(5, Qt.NoModifier);
                mouseClick(table, table.contentWidth + 60, 120, Qt.RightButton);
                const menu = findChild(table, "fileMenu");
                tryVerify(() => menu && menu.opened);
                const corner = menu.contentItem.mapToItem(table, 0, 0);
                verify(Math.abs(corner.x - (table.contentWidth + 60)) < 20, "x " + corner.x);
                verify(Math.abs(corner.y - 120) < 20, "scrolled " + scroll + ": y " + corner.y);
                // A click beside the rows is on empty space: nothing stays selected.
                compare(files.selected.length, 0);
                menu.close();
                tryCompare(menu, "visible", false);
            }
        }

        function test_leftClickBesideRowsClearsSelection() {
            const table = files.tableView;
            table.contentY = table.contentHeight - table.height;
            waitForRendering(files);
            files.selectRow(199, Qt.NoModifier);
            // On the last row's name: it stays selected.
            const row = table.itemAtCell(Qt.point(0, 199));
            mouseClick(row, 20, row.height / 2);
            compare(files.selected.length, 1);
            mouseClick(table, table.contentWidth + 60, 30);
            compare(files.selected.length, 0);
        }
    }
}
