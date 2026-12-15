import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

// The production path of the file list: LocalBrowser publishes a listing,
// FileList's Rust model picks it up by key and sorts it in the background,
// and a revealed entry waits for that sort.
Item {
    width: 600
    height: 400

    // Past the model's synchronous limit, so the order arrives from the worker thread.
    readonly property int fileCount: 9000
    readonly property int folderCount: 10

    TestFiles { id: testFiles }
    LocalBrowser { id: local; onEntryChanged: id => files.revealEntry(id) }
    FileList {
        id: files
        anchors.fill: parent
        listing: local.listing
        revision: local.revision
        available: local.path.length > 0
        working: local.busy
        remote: false
        canTransfer: false
        atRoot: local.path === "/"
        nameSort: 2
    }
    SignalSpy { id: sorting; target: files.model; signalName: "sortingChanged" }

    TestCase {
        name: "FileListModel"
        when: windowShown

        function name(row) { return files.model.entry(row).name; }

        function test_listingSortsAndReveals() {
            const model = files.model;
            const scratch = testFiles.scratch();
            verify(testFiles.fill(scratch, fileCount, folderCount));

            local.navigate(scratch);
            tryVerify(() => !local.busy && !model.sorting && model.count === fileCount + folderCount + 1,
                      20000, "the listing arrives");
            verify(sorting.count >= 2, "a 9,010 entry listing sorts in the background");
            // "..", folders in natural order, then files in natural order.
            compare(name(0), "..");
            compare(name(1), "d0");
            compare(name(10), "d9");
            compare(name(11), "f0.txt");
            compare(name(12), "f1.txt");
            compare(name(21), "f10.txt");
            compare(name(fileCount + folderCount), "f8999.txt");
            const summary = model.summary([]);
            compare(summary.files, fileCount);
            compare(summary.folders, folderCount);
            verify(model.hasName("f42.txt"));

            // Creating a folder publishes a new listing; the reveal must wait for its background sort.
            const key = local.listing;
            const version = model.rowsVersion;
            local.create_directory(local.revision, "d5a");
            tryVerify(() => files.selected.length === 1 && files.selected[0].name === "d5a", 20000,
                      "the new folder is revealed");
            verify(local.listing !== key && model.rowsVersion !== version, "a new listing is published");
            compare(name(7), "d5a");
            compare(model.rowNamed("d5a"), 7);

            // Reversing sorts the same rows again without changing rowsVersion.
            const same = model.rowsVersion;
            files.ascending = false;
            tryVerify(() => !model.sorting, 20000);
            compare(name(1), "f8999.txt");
            compare(model.rowsVersion, same);
        }
    }
}
