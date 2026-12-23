import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtTest
import "../qml"

// Quick Search: a bar above a file list's status line filters that list by name.
Item {
    width: 700
    height: 420

    FileList {
        id: files
        anchors.fill: parent
        rows: [
            { entryId: "1", name: "Report.pdf", kind: "File", bytes: "5", modified: "1", permissions: "", owner: "" },
            { entryId: "2", name: "notes.txt", kind: "File", bytes: "2048", modified: "2", permissions: "", owner: "" },
            { entryId: "3", name: "notes.txt.bak", kind: "File", bytes: "7", modified: "3", permissions: "", owner: "" },
            { entryId: "4", name: "reports", kind: "Folder", bytes: "", modified: "4", permissions: "", owner: "" },
            { entryId: "5", name: "Archive", kind: "Folder", bytes: "", modified: "5", permissions: "", owner: "" }
        ]
        revision: "0"; available: true; working: false; remote: false; canTransfer: false; atRoot: false
    }

    Controls.Action { id: fullSearch; enabled: false }
    SignalSpy { id: expanded; target: fullSearch; signalName: "triggered" }

    TestCase {
        name: "QuickSearch"
        when: windowShown

        function names() { return files.orderedEntries().map(row => row.name); }
        function field() { return findChild(files, "quickSearchField"); }

        function init() {
            files.closeSearch();
        }

        function test_opensAboveTheStatusLine() {
            verify(!files.quickSearch.visible);
            files.openSearch();
            verify(files.quickSearch.visible);
            verify(files.searchFocused);
            const bar = files.quickSearch;
            const status = files.children[files.children.indexOf(bar) + 1];
            compare(status.text, files.summary);
            waitForRendering(files);
            const table = files.tableView.mapToItem(files, 0, 0);
            tryVerify(() => bar.height > 0 && bar.y + bar.height <= status.y);
            verify(bar.y >= table.y + files.tableView.height);
        }

        function test_filtersByName() {
            compare(files.filtered, false);
            compare(names(), ["..", "Archive", "reports"].concat(["notes.txt", "notes.txt.bak", "Report.pdf"].sort((a,b) => a.localeCompare(b))));

            // Plain text matches anywhere in the name, in any case; ".." stays.
            files.openSearch();
            keyClick("r"); keyClick("E"); keyClick("p");
            compare(files.filterText, "rEp");
            verify(files.filtered);
            compare(names(), ["..", "reports", "Report.pdf"]);
            compare(files.summary, "1 file and 1 directory. Total size: 5 B (filtered)");

            field().text = "repo rt";
            compare(names(), [".."]);
            compare(files.summary, "No entries match the Quick Search");

            // Wildcards match the whole name.
            field().text = "*.txt";
            compare(names(), ["..", "notes.txt"]);
            field().text = "notes.txt?b?k";
            compare(names(), ["..", "notes.txt.bak"]);

            // Emptying the field shows every entry again.
            field().text = "";
            compare(files.filtered, false);
            compare(names().length, 6);
            verify(!files.summary.includes("filtered"));
        }

        function test_keyboard() {
            files.openSearch();
            keyClick("n");
            // Down moves to the list and keeps the filter.
            keyClick(Qt.Key_Down);
            verify(files.listFocused);
            verify(files.filtered);
            // Escape in the field closes the bar, clears the filter and returns to the list.
            files.openSearch();
            verify(files.searchFocused);
            keyClick(Qt.Key_Escape);
            verify(!files.quickSearch.visible);
            compare(files.filterText, "");
            verify(!files.filtered);
            verify(files.listFocused);
        }

        // The arrow expands the bar to a search of the folders below, where there is one.
        function test_expanding() {
            files.openSearch();
            const arrow = findChild(files, "quickSearchExpand");
            verify(!arrow.visible);
            files.fullSearch = fullSearch;
            verify(arrow.visible && !arrow.enabled);
            fullSearch.enabled = true;
            mouseClick(arrow);
            compare(expanded.count, 1);
            files.fullSearch = null;
            // Coming back from there with a name filters the list by it.
            files.closeSearch();
            files.openSearch("notes");
            compare(names().length, 3);
            files.openSearch();
            compare(field().text, "notes");
        }

        function test_closingHidesTheFilter() {
            files.openSearch();
            field().text = "notes";
            compare(names().length, 3);
            files.closeSearch();
            compare(names().length, 6);
            // The bar opens empty next time.
            files.openSearch();
            compare(field().text, "");
        }

        function test_selectionKeepsToShownRows() {
            files.focusList();
            files.restoreSelection(["1", "2"]);
            compare(files.selected.length, 2);
            // A new filter shows other rows, and the selection starts over.
            files.openSearch();
            field().text = "notes";
            compare(files.selected.length, 0);
            compare(files.model.summary([]).files, 2);
        }
    }
}
