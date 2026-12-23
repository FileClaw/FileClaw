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

    // The Filetype column worked out on the sort thread, next to the same column from QML.
    DesktopServices { id: services }
    LocalBrowser { id: typedLocal }
    LocalBrowser { id: plainLocal }
    ConnectionBrowser { id: logTab }
    LocalBrowser {
        id: creator
        property string changed
        onEntryChanged: id => changed = id
        onLogMessage: (message, debug) => logTab.log_local_message(message, debug)
    }
    FileList {
        id: typed
        width: 300; height: 200; visible: false
        listing: typedLocal.listing; revision: typedLocal.revision
        available: true; working: false; remote: false; canTransfer: false; atRoot: false
        typeForFile: name => services.fileType(name)
        desktopTypes: true
    }
    FileList {
        id: plain
        width: 300; height: 200; visible: false
        listing: plainLocal.listing; revision: plainLocal.revision
        available: true; working: false; remote: false; canTransfer: false; atRoot: false
        typeForFile: name => services.fileType(name)
    }

    TestCase {
        name: "FileListModel"
        when: windowShown

        function name(row) { return files.model.entry(row).name; }

        // File list → New file, through the real local browser.
        function test_newFileIsEmptyAndNeverReplaces() {
            const scratch = testFiles.scratch();
            verify(testFiles.write(scratch + "/kept.txt", "keep me"));
            creator.navigate(scratch);
            tryVerify(() => !creator.busy && creator.revision.length > 0, 10000);
            compare(creator.status, 'Listed "' + scratch + '" · 1 entry');
            creator.create_file(creator.revision, "notes.txt");
            tryVerify(() => !creator.busy && creator.changed.length > 0, 10000, "the new file is reported");
            verify(testFiles.exists(scratch + "/notes.txt"));
            compare(testFiles.read(scratch + "/notes.txt"), "");
            compare(creator.status, 'Created file "notes.txt"');
            verify(logTab.messageLog.includes('Status:   Local · Created file "notes.txt"'));
            verify(!logTab.diagnosticLog.includes(scratch));
            verify(!logTab.diagnosticLog.includes("notes.txt"));
            // An existing name is an error and the file keeps its contents.
            creator.create_file(creator.revision, "kept.txt");
            tryVerify(() => !creator.busy && creator.status.startsWith("Error"), 10000, creator.status);
            verify(logTab.messageLog.includes('Error:    Local · Could not create file "' + scratch + '/kept.txt"'));
            compare(testFiles.read(scratch + "/kept.txt"), "keep me");
            creator.create_file(creator.revision, "../outside.txt");
            tryVerify(() => !creator.busy && creator.status.startsWith("Error"), 10000);
            verify(!testFiles.exists(scratch + "/../outside.txt"));
        }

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
            tryVerify(() => model.entry(1).items === "0", 10000, "visible folder counts arrive independently");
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

            // Quick Search filters the sorted rows without sorting them again.
            files.openSearch();
            const search = findChild(files, "quickSearchField");
            search.text = "f12?.txt";
            verify(model.sorting); tryCompare(model, "count", 11);
            compare(name(1), "f120.txt");
            compare(name(10), "f129.txt");
            compare(model.summary([]).files, 10);
            compare(model.listingCount(), fileCount + folderCount + 1);
            files.closeSearch();
            tryCompare(model, "count", fileCount + folderCount + 2);

            // Reversing sorts the same rows again without changing rowsVersion.
            const same = model.rowsVersion;
            files.ascending = false;
            tryVerify(() => !model.sorting, 20000);
            compare(name(1), "f8999.txt");
            compare(model.rowsVersion, same);
        }

        function test_typeSortOnTheSortThread() {
            const scratch = testFiles.scratch();
            verify(testFiles.fill(scratch, fileCount, folderCount));
            // Names whose type the extension alone doesn't decide, and the fallbacks.
            for (const extra of ["CMakeLists.txt", "Makefile", "a.C", "b.c", "x.tar.gz", "noext",
                                 "trail.", "song.qqq", "kort.ÆØÅ"])
                verify(testFiles.write(scratch + "/" + extra, ""));
            const names = list => {
                const out = [];
                for (let row = 0; row < list.model.count; ++row) out.push(list.model.entry(row).name);
                return out;
            };
            const typesNeeded = Qt.createQmlObject(
                'import QtTest; SignalSpy { signalName: "typesNeeded" }', this);
            typesNeeded.target = typed.model;
            typedLocal.navigate(scratch);
            plainLocal.navigate(scratch);
            const total = fileCount + folderCount + 10;
            tryVerify(() => typed.model.count === total && plain.model.count === total
                      && !typed.model.sorting && !plain.model.sorting, 20000, "both listings arrive");
            for (const ascending of [true, false]) {
                typed.ascending = plain.ascending = ascending;
                typed.sortKey = plain.sortKey = 1;
                tryVerify(() => !typed.model.sorting && !plain.model.sorting, 20000);
                compare(names(typed), names(plain), ascending ? "ascending" : "descending");
                typed.sortKey = plain.sortKey = 0;
                tryVerify(() => !typed.model.sorting && !plain.model.sorting, 20000);
            }
            compare(typesNeeded.count, 0, "the sort thread worked out the types itself");
            typesNeeded.destroy();
        }
    }
}
