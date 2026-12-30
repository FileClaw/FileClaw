import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

// Deleting from a file list through the real local browser, wired as in Main.qml.
Item {
    id: root
    width: 600
    height: 400

    TestFiles { id: disk }
    ConnectionBrowser { id: logTab }
    LocalBrowser {
        id: local
        onLogMessage: (message, debug) => logTab.log_local_message(message, debug)
        onSelectionKept: ids => Qt.callLater(() => files.restoreSelection(ids))
    }
    FileList {
        id: files
        anchors.fill: parent
        listing: local.listing
        deletions: local.deletions
        revision: local.revision
        available: local.path.length > 0
        working: local.busy
        remote: false
        canTransfer: false
        atRoot: false
        onDeleteEntries: ids => {
            local.delete_entries(ids);
            // A small delete may be over before the test goes on.
            test.started = { stoppable: local.busy && local.stoppable, selected: test.names(files.selected) };
            if (test.cancelAtOnce) {
                local.cancel();
                test.started.status = local.status;
            }
        }
    }

    TestCase {
        id: test
        name: "Delete"
        when: windowShown

        property string scratch
        // What the list showed each time rows left it during a delete.
        property var steps: []
        Connections {
            target: files.model
            function onTrimmed() {
                test.steps.push({ rows: files.model.count, selected: test.names(files.selected), busy: local.busy });
            }
        }
        property var started: null
        property bool cancelAtOnce: false

        function names(entries) { return entries.map(entry => entry.name); }
        function open(folder) {
            local.navigate(folder);
            tryVerify(() => !local.busy && local.path === folder && !files.sorting, 10000);
            files.tableView.forceLayout();
        }
        function select(names) {
            files.selectRows(names.map(name => files.model.rowNamed(name)), ItemSelectionModel.ClearAndSelect);
            compare(files.selected.length, names.length);
        }
        function confirm() {
            const dialog = findChild(files, "deleteDialog");
            files.showDeleteDialog();
            tryCompare(dialog, "opened", true);
            steps = [];
            keyClick(Qt.Key_Return);
        }
        function finished() {
            tryVerify(() => !local.busy && !files.sorting, 20000);
            verify(!local.stoppable);
            wait(0);
        }

        function init() {
            scratch = disk.scratch();
            steps = [];
        }

        function test_foldersGoWithWhatTheyHold() {
            for (const name of ["a", "b", "c", "d"])
                verify(disk.makeDirectory(scratch + "/" + name + "/deep/er") && disk.fill(scratch + "/" + name, 20, 3));
            verify(disk.write(scratch + "/z.txt", "keep") && disk.symlink("../z.txt", scratch + "/b/link"));
            open(scratch);
            select(["a", "b", "c"]);
            const notice = findChild(files, "deleteFolderNotice");
            confirm();
            compare(notice.text, "Everything in them will be deleted too.");
            verify(started.stoppable);
            // Nothing is unselected until it is gone.
            compare(started.selected, ["a", "b", "c"]);
            finished();
            compare(disk.entries(scratch), ["d", "z.txt"]);
            compare(disk.read(scratch + "/z.txt"), "keep");
            // 4 folders, 3 more and 20 files each, and the link.
            compare(local.status, "Deleted 79 entries");
            verify(logTab.messageLog.includes('Status:   Local · Deleting 3 entries from "' + scratch + '"'), logTab.messageLog);
            verify(steps.length > 0 && steps[steps.length - 1].busy, "the rows leave before the folder is read again");
            compare(steps[steps.length - 1].rows, 3);
            compare(names(files.orderedEntries()), ["..", "d", "z.txt"]);
            compare(files.selected.length, 0);

            select(["d"]);
            confirm();
            compare(notice.text, "Everything in it will be deleted too.");
            finished();
            compare(local.status, 'Deleted folder "d" with 25 entries in it');
            select(["z.txt"]);
            confirm();
            verify(!notice.visible);
            finished();
            compare(local.status, 'Deleted file "z.txt"');
        }

        function test_theQuestionSaysHowMuchGoes() {
            const long = "Some.Long.Release.Name.".repeat(9);
            verify(disk.fill(scratch, 1200, 7) && disk.makeDirectory(scratch + "/" + long));
            verify(disk.write(scratch + "/two\nlines", "") && disk.symlink("f1.txt", scratch + "/link"));
            open(scratch);
            const dialog = findChild(files, "deleteDialog");
            const notice = findChild(files, "deleteFolderNotice");
            const more = findChild(files, "deleteMore");
            const folders = Array.from({ length: 7 }, (_, index) => "d" + index);
            const many = Array.from({ length: 1200 }, (_, index) => "f" + index + ".txt");
            const number = count => count.toLocaleString(Qt.locale(), "f", 0);
            const cases = [
                // [selected, total, about folders, how many more than the names shown]
                [["f1.txt"], "1 file", "", ""],
                [["d1"], "1 folder", "Everything in it will be deleted too.", ""],
                [folders.slice(0, 5), "5 folders", "Everything in them will be deleted too.", ""],
                [folders, "7 folders", "Everything in them will be deleted too.", "… and 2 more"],
                [["d1", "f1.txt", "f2.txt"], "2 files and 1 folder", "Everything in the folder will be deleted too.", ""],
                [["d1", "d2", "f1.txt", "link"], "1 file, 2 folders and 1 symbolic link", "Everything in the folders will be deleted too.", ""],
                [many, number(1200) + " files", "", "… and " + number(1195) + " more"],
            ];
            for (const [chosen, total, about, rest] of cases) {
                select(chosen);
                files.showDeleteDialog();
                tryCompare(dialog, "opened", true);
                compare(dialog.title, "Delete " + total + " from this computer?");
                compare(notice.visible ? notice.text : "", about);
                compare(more.visible ? more.text : "", rest);
                compare(shownNames().map(label => label.text), names(files.selected).slice(0, 5));
                dialog.close();
                tryCompare(dialog, "visible", false);
            }

            // Each name keeps to one line, for which the dialog grows as far as it can.
            select([long, "two\nlines"]);
            files.showDeleteDialog();
            tryCompare(dialog, "opened", true);
            tryCompare(dialog, "width", root.width - 32);
            const [first, second] = shownNames();
            compare(second.text, "two lines");
            compare(first.height, second.height);
            verify(first.truncated && first.width <= dialog.availableWidth);
            dialog.close();
            tryCompare(dialog, "visible", false);
            compare(disk.entries(scratch).length, 1210, "asking deletes nothing");
        }
        function shownNames() {
            const labels = [], shown = findChild(files, "deleteDialog").contentItem;
            for (let index = 0, label; (label = findChild(shown, "deleteName" + index)); ++index) labels.push(label);
            return labels;
        }

        function test_whatCannotBeDeletedStaysSelected() {
            if (disk.ownerIds(scratch) === "0 0") skip("root may delete everything");
            for (const name of ["a", "b", "c"])
                verify(disk.makeDirectory(scratch + "/" + name) && disk.fill(scratch + "/" + name, 5, 0));
            verify(disk.setMode(scratch + "/b", 0o555));
            open(scratch);
            select(["a", "b", "c"]);
            confirm();
            finished();
            verify(disk.setMode(scratch + "/b", 0o755));
            compare(disk.entries(scratch), ["b"]);
            compare(disk.entries(scratch + "/b").length, 5);
            tryVerify(() => files.selected.length === 1);
            compare(names(files.selected), ["b"]);
            compare(steps[steps.length - 1].selected, ["b"], "it stays selected throughout");
            compare(local.status, "Error · Could not delete 6 of 18 entries");
            const errors = logTab.messageLog.split("\n").filter(line => line.includes(scratch + "/b/f"));
            compare(errors.length, 5, "each file is reported");
            verify(errors[0].includes("Error:") && errors[0].includes("Permission denied"), errors[0]);
        }

        function test_theListStaysWhereItIs() {
            verify(disk.fill(scratch, 0, 400));
            open(scratch);
            const view = files.tableView;
            const doomed = ["d200", "d201", "d203"];
            const row = files.model.rowNamed("d200");
            view.positionViewAtRow(row, TableView.AlignVCenter);
            view.forceLayout();
            const position = view.contentY;
            verify(position > 0);
            select(doomed);
            confirm();
            finished();
            view.forceLayout();
            compare(files.model.count, 398);
            compare(view.contentY, position, "the list does not scroll");
            for (const name of doomed) compare(files.model.rowNamed(name), -1);
            compare(files.model.entry(row).name, "d202");
            tryVerify(() => view.itemAtCell(0, row) !== null);
            compare(view.itemAtCell(0, row).entry.name, "d202", "the row shows the next folder");
        }

        // Rows sorted and filtered while a delete runs leave out what is gone.
        function test_sortAndSearchLeaveOutDeletedEntries() {
            verify(disk.fill(scratch, 30, 0));
            open(scratch);
            const counts = [];
            const look = () => {
                files.ascending = !files.ascending;
                files.openSearch("f1");
                counts.push([files.model.rowNamed("f1.txt"), files.model.hasName("f1.txt"), files.model.count]);
                files.closeSearch();
            };
            files.model.trimmed.connect(look);
            select(["f1.txt"]);
            confirm();
            finished();
            files.model.trimmed.disconnect(look);
            // "..", f10 to f19.
            compare(counts, [[-1, false, 11]]);
            files.ascending = true;
        }

        function test_cancelStops() {
            for (const name of ["a", "b", "c"])
                verify(disk.makeDirectory(scratch + "/" + name) && disk.fill(scratch + "/" + name, 4000, 0));
            open(scratch);
            select(["a", "b", "c"]);
            cancelAtOnce = true;
            confirm();
            cancelAtOnce = false;
            verify(started.stoppable);
            compare(started.status, "Stopping…");
            finished();
            const deleted = /^Stopped · Deleted (\d+) entr/.exec(local.status);
            verify(deleted && Number(deleted[1]) < 12000, local.status);
            const left = disk.entries(scratch);
            verify(left.includes("c"));
            compare(disk.entries(scratch + "/c").length, 4000, "nothing more is deleted");
            tryVerify(() => files.selected.length === left.length);
            // Nothing to stop.
            local.cancel();
            verify(local.status.startsWith("Stopped"));
        }
    }
}
