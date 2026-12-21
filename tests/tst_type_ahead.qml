import QtQuick
import QtTest
import "../qml"

// Type to jump: a character selects the next entry starting with it, as in FileZilla.
Item {
    width: 700
    height: 420

    readonly property var entries: [
        { entryId: "1", name: "home", kind: "Folder", bytes: "", modified: "1", permissions: "", owner: "" },
        { entryId: "2", name: "alpha.txt", kind: "File", bytes: "1", modified: "2", permissions: "", owner: "" },
        { entryId: "3", name: "hEllo.txt", kind: "File", bytes: "1", modified: "3", permissions: "", owner: "" },
        { entryId: "4", name: "help.md", kind: "File", bytes: "1", modified: "4", permissions: "", owner: "" },
        { entryId: "5", name: "zeta", kind: "File", bytes: "1", modified: "5", permissions: "", owner: "" },
        { entryId: "6", name: "2024.log", kind: "File", bytes: "1", modified: "6", permissions: "", owner: "" }
    ]

    Row {
        anchors.fill: parent
        FileList {
            id: local
            width: parent.width / 2
            height: parent.height
            rows: entries
            revision: "0"; available: true; working: false; remote: false; canTransfer: false; atRoot: false
        }
        FileList {
            id: remote
            width: parent.width / 2
            height: parent.height
            rows: entries
            revision: "0"; available: true; working: false; remote: true; canTransfer: false; atRoot: false
        }
    }

    FileList {
        id: long
        visible: false
        width: 300
        height: 200
        rows: Array.from({ length: 200 }, (_, i) => ({ entryId: String(i), name: (i === 199 ? "x" : "f") + String(i).padStart(3, "0"),
                                                        kind: "File", bytes: "1", modified: "1", permissions: "", owner: "" }))
        revision: "0"; available: true; working: false; remote: false; canTransfer: false; atRoot: true
    }

    TestCase {
        name: "TypeAhead"
        when: windowShown

        function current(list) { return list.selected.map(row => row.name).join(","); }

        function start(list) {
            list.closeSearch();
            list.clearRowSelection();
            list.typedPrefix = "";
            list.focusList();
            verify(list.listFocused);
            // ".." is selected first.
            compare(list.tableView.currentRow, 0);
        }

        function test_order() {
            compare(local.orderedEntries().map(row => row.name),
                    ["..", "home", "2024.log", "alpha.txt", "hEllo.txt", "help.md", "zeta"]);
        }

        function test_repeatedKeyCyclesAndWraps() {
            start(local);
            keyClick("h");
            compare(current(local), "home");
            keyClick("h");
            compare(current(local), "hEllo.txt");
            keyClick("h");
            compare(current(local), "help.md");
            // Past the last match, back to the first.
            keyClick("h");
            compare(current(local), "home");
            // Case does not matter ("hEllo.txt" keeps the order the same in every locale), and the selection moves as one entry.
            keyClick("H");
            compare(current(local), "hEllo.txt");
            compare(local.selected.length, 1);
        }

        function test_lettersAndDigits() {
            start(local);
            keyClick("z");
            compare(current(local), "zeta");
            local.typedPrefix = "";
            keyClick("2");
            compare(current(local), "2024.log");
            // No match leaves the selection alone.
            local.typedPrefix = "";
            keyClick("q");
            compare(current(local), "2024.log");
        }

        function test_quickTypingBuildsPrefix() {
            start(local);
            keyClick("h");
            compare(current(local), "home");
            keyClick("e");
            compare(local.typedPrefix, "he");
            compare(current(local), "hEllo.txt");
            keyClick("l");
            compare(current(local), "hEllo.txt");
            keyClick("p");
            compare(local.typedPrefix, "help");
            compare(current(local), "help.md");
            // A prefix nothing matches keeps the selection.
            keyClick("x");
            compare(current(local), "help.md");
        }

        function test_prefixResetsAfterPause() {
            start(local);
            keyClick("a");
            compare(current(local), "alpha.txt");
            tryCompare(local, "typedPrefix", "", 3000);
            keyClick("h");
            compare(current(local), "hEllo.txt");
        }

        function test_scrollsToTheMatch() {
            long.visible = true;
            long.focusList();
            waitForRendering(long);
            compare(long.tableView.contentY, 0);
            keyClick("x");
            compare(current(long), "x199");
            tryVerify(() => long.tableView.bottomRow === 199);
            long.visible = false;
        }

        function test_remoteListAndShortcuts() {
            start(remote);
            keyClick("h");
            keyClick("h");
            compare(current(remote), "hEllo.txt");
            // Ctrl+A still selects everything instead of jumping to "a".
            keyClick(Qt.Key_A, Qt.ControlModifier);
            compare(remote.selected.length, 6);
            // Space still toggles selection rather than joining the prefix.
            remote.typedPrefix = "";
            keyClick("z");
            compare(current(remote), "zeta");
            keyClick(Qt.Key_Space, Qt.ControlModifier);
            compare(remote.selected.length, 0);
            compare(remote.typedPrefix, "z");
        }
    }
}
