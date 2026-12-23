import QtQuick
import QtQuick.Controls as Controls
import QtTest
import "../qml"

// Changing permissions from the remote list's context menu, as FileZilla does it.
Item {
    id: root
    width: 900
    // The smallest main window.
    height: 620
    readonly property string longName: "a long name ".repeat(20) + "end"

    component Files: FileList {
        anchors.fill: parent
        rows: [{ entryId: "work", name: "work", kind: "Folder", bytes: "", modified: "1", permissions: "0755", owner: "" },
               { entryId: "docs", name: "docs", kind: "Link", linkToDirectory: true, bytes: "", modified: "1", permissions: "0777", owner: "" },
               { entryId: "long", name: root.longName, kind: "Folder", bytes: "", modified: "1", permissions: "0755", owner: "" },
               { entryId: "one", name: "test1.txt", kind: "File", bytes: "1", modified: "1", permissions: "0644", owner: "" },
               { entryId: "two", name: "test2.txt", kind: "File", bytes: "1", modified: "1", permissions: "0600", owner: "" }]
        revision: "0"; available: true; working: false; canTransfer: true; atRoot: false
    }
    Files {
        id: files
        remote: true
        property var chosenIds: []
        property string shared: "00644"
        choosePermissions: ids => { chosenIds = ids; return shared; }
    }
    Files { id: localFiles; remote: false; visible: false }
    SignalSpy { id: changes; target: files; signalName: "changePermissions" }

    TestCase {
        name: "Permissions"
        when: windowShown

        function child(name) {
            const found = findChild(files.permissionsDialog.contentItem, name);
            verify(found, name);
            return found;
        }
        function button(role) { return files.permissionsDialog.standardButton(role); }
        // The state of all twelve boxes: x on, - off, . left alone.
        function boxes() {
            return [0o400, 0o200, 0o100, 0o40, 0o20, 0o10, 4, 2, 1, 0o4000, 0o2000, 0o1000]
                .map(bit => ({ [Qt.Checked]: "x", [Qt.Unchecked]: "-", [Qt.PartiallyChecked]: "." })[child("mode" + bit.toString(8)).checkState])
                .join("");
        }
        function type(text) {
            child("modeField").selectAll();
            for (const letter of text) keyClick(letter);
        }
        function openFor(ids, shared) {
            files.shared = shared;
            files.restoreSelection(ids);
            files.showPermissionsDialog();
            tryCompare(files.permissionsDialog, "opened", true);
            waitForRendering(files.permissionsDialog.contentItem);
        }

        function init() {
            files.available = true;
            files.working = false;
            changes.clear();
        }
        function cleanup() {
            if (!files.permissionsDialog) return;
            files.permissionsDialog.close();
            tryCompare(files.permissionsDialog, "visible", false);
        }

        function test_menuEndsWithPermissionsOnTheServerOnly() {
            const table = files.tableView;
            const menu = files.contextMenu();
            const last = menu.itemAt(menu.count - 1);
            compare(last.text, "File permissions…");
            waitForRendering(files);
            // The empty space below the rows, then the last row.
            mouseClick(table, 80, table.contentHeight + 20, Qt.RightButton);
            tryCompare(menu, "opened", true);
            verify(last.visible);
            verify(!last.enabled, "nothing is selected");
            menu.close();
            tryCompare(menu, "visible", false);

            mouseClick(table, 80, table.contentHeight - 5, Qt.RightButton);
            tryCompare(menu, "opened", true);
            waitForRendering(menu.contentItem);
            verify(last.enabled);
            mouseClick(last);
            tryVerify(() => files.permissionsDialog?.opened);
            compare(files.chosenIds, ["two"]);
            verify(files.dialogOpen);

            localFiles.restoreSelection(["one"]);
            const local = localFiles.contextMenu();
            const hidden = local.itemAt(local.count - 1);
            verify(!hidden.enabled);
            compare(hidden.height, 0);
        }

        function test_requestNamesTheSelection_data() {
            return [
                { tag: "file", ids: ["one"], text: 'Please select the new attributes for the file "test1.txt".' },
                { tag: "files", ids: ["one", "two"], text: "Please select the new attributes for the selected files." },
                { tag: "folder", ids: ["work"], text: 'Please select the new attributes for the directory "work".' },
                { tag: "long name", ids: ["long"], text: 'Please select the new attributes for the directory "' + root.longName + '".' },
                { tag: "folder link", ids: ["docs"], text: 'Please select the new attributes for the directory "docs".' },
                { tag: "folders", ids: ["work", "docs"], text: "Please select the new attributes for the selected directories." },
                { tag: "both", ids: ["work", "one"], text: "Please select the new attributes for the selected files and directories." },
            ];
        }
        function test_requestNamesTheSelection(data) {
            openFor(data.ids, "00644");
            compare(child("permissionsRequest").text, data.text);
            // Only folders can be recursed into.
            compare(child("recurse").visible, data.tag !== "file" && data.tag !== "files");
            const dialog = files.permissionsDialog;
            verify(dialog.height <= root.height, "fits the smallest window: " + dialog.height);
            verify(dialog.contentItem.height >= dialog.contentItem.implicitHeight, "nothing is squeezed");
        }

        function test_boxesAndTextFollowEachOther() {
            openFor(["one"], "00644");
            compare(boxes(), "xx-x--x-----");
            verify(child("modeField").activeFocus);
            type("755");
            // Three digits leave the special bits alone.
            compare(boxes(), "xxxx-xx-x...");
            type("u+");
            compare(boxes(), "xxxx-xx-x...", "unfinished text changes no box");
            verify(child("modeError").visible);
            verify(!button(Controls.Dialog.Ok).enabled);
            type("u+x,go-w");
            compare(boxes(), "..x.-..-....");
            verify(!child("modeError").visible);
            type("02775");
            compare(boxes(), "xxxxxxx-x-x-");

            // On, left alone, off, and on again.
            const write = child("mode20");
            for (const [state, text] of [[Qt.PartiallyChecked, "u=rwx,g+rxs,o=rx"], [Qt.Unchecked, "02755"], [Qt.Checked, "02775"]]) {
                mouseClick(write);
                compare(write.checkState, state);
                compare(child("modeField").text, text);
            }
        }

        function test_nothingInCommonStartsEmpty() {
            openFor(["one", "two"], "");
            compare(boxes(), "............");
            compare(child("modeField").text, "");
            verify(!child("modeError").visible);
            verify(!button(Controls.Dialog.Ok).enabled);
            keyClick(Qt.Key_Return);
            verify(files.permissionsDialog.opened);
            mouseClick(child("mode100"));
            compare(child("modeField").text, "u-x");
            verify(button(Controls.Dialog.Ok).enabled);
        }

        function test_acceptingChangesOnce_data() {
            return [{ tag: "enter in the field" }, { tag: "enter on a box" }, { tag: "ok" }];
        }
        function test_acceptingChangesOnce(data) {
            openFor(["one"], "00644");
            type("600");
            if (data.tag === "enter on a box") child("mode4").forceActiveFocus();
            if (data.tag === "ok") mouseClick(button(Controls.Dialog.Ok));
            else keyClick(Qt.Key_Return);
            tryCompare(files.permissionsDialog, "visible", false);
            compare(changes.count, 1);
            compare(Array.from(changes.signalArguments[0]), ["600", false, true, true]);
            tryCompare(files, "listFocused", true);
        }

        function test_cancelChangesNothing() {
            openFor(["one"], "00644");
            type("600");
            keyClick(Qt.Key_Escape);
            tryCompare(files.permissionsDialog, "visible", false);
            openFor(["one"], "00644");
            compare(child("modeField").text, "00644");
            mouseClick(button(Controls.Dialog.Cancel));
            tryCompare(files.permissionsDialog, "visible", false);
            compare(changes.count, 0);
        }

        function test_recursion_data() {
            return [
                { tag: "off", recurse: false, box: "applyFiles", expected: [false, true, true] },
                { tag: "all", recurse: true, box: "applyAll", expected: [true, true, true] },
                { tag: "files", recurse: true, box: "applyFiles", expected: [true, true, false] },
                { tag: "folders", recurse: true, box: "applyFolders", expected: [true, false, true] },
            ];
        }
        function test_recursion(data) {
            openFor(["work"], "00755");
            // Each opening starts over.
            verify(!child("recurse").checked);
            verify(child("applyAll").checked);
            if (data.recurse) mouseClick(child("recurse"));
            compare(child(data.box).enabled, data.recurse);
            mouseClick(child(data.box));
            mouseClick(button(Controls.Dialog.Ok));
            tryCompare(changes, "count", 1);
            compare(Array.from(changes.signalArguments[0]), ["00755", ...data.expected]);
        }

        function test_refreshKeepsTheDialogAndDisconnectingClosesIt() {
            openFor(["one"], "00644");
            files.working = true;
            verify(files.permissionsDialog.opened);
            verify(!button(Controls.Dialog.Ok).enabled);
            files.working = false;
            verify(button(Controls.Dialog.Ok).enabled);
            files.available = false;
            tryCompare(files.permissionsDialog, "visible", false);
        }
    }
}
