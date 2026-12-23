import QtQuick
import QtQuick.Controls as Controls
import QtTest
import "../qml"

Item {
    id: root
    width: 800
    height: 600

    EditChangedDialog {
        id: dialog
        owner: QtObject {
            property bool queueReady: true
            property string transferError: ""
            property int attempts: 0
            property var declined: []
            property var finished: null
            function upload_edited_file(id, finish) {
                ++attempts;
                finished = finish;
                return queueReady && !transferError ? "queued" : "";
            }
            function decline_edit(id, finish) { declined = declined.concat([id]); finished = finish; }
        }
        entry: ({edit: "file", name: "test.txt", site: "fixture", remote: "/test.txt"})
    }

    TestCase {
        name: "EditDialog"
        when: windowShown
        function init() {
            dialog.owner.attempts = 0;
            dialog.owner.declined = [];
            dialog.owner.queueReady = true;
            dialog.owner.transferError = "";
            dialog.open();
            tryCompare(dialog, "opened", true);
        }
        function test_decision_data() {
            const rows = [];
            for (const action of ["escape", "no", "yes"])
                for (const finish of [false, true]) rows.push({tag: action + "-" + finish, action, finish});
            return rows;
        }
        function test_decision(data) {
            const box = findChild(dialog.contentItem, "finishEditing");
            verify(!box.checked, "never remembered from the last file");
            if (data.finish) mouseClick(box);
            compare(box.checked, data.finish);
            switch (data.action) {
            case "escape": keyClick(Qt.Key_Escape); break;
            case "no": mouseClick(findChild(dialog.footer, "declineUpload")); break;
            case "yes": mouseClick(findChild(dialog.footer, "confirmUpload")); break;
            }
            tryCompare(dialog, "visible", false);
            const upload = data.action === "yes";
            compare(dialog.owner.attempts, upload ? 1 : 0);
            compare(dialog.owner.declined, upload ? [] : ["file"]);
            // Only a button deletes the local copy, never closing the dialog.
            compare(dialog.owner.finished, data.finish && (upload || data.action === "no"));
        }
        // The click that brings FileClaw to the front is not an answer.
        function test_clickOutsideKeepsAsking() {
            mouseClick(root, 5, 5);
            mouseClick(root, root.width - 5, root.height - 5);
            wait(300);
            verify(dialog.opened);
            compare(dialog.owner.declined, []);
        }
        function test_buttons() {
            compare(dialog.footer.count, 2);
            const x = item => item.mapToItem(null, 0, 0).x;
            verify(x(findChild(dialog.footer, "declineUpload")) < x(findChild(dialog.footer, "confirmUpload")));
            compare(findChild(dialog.contentItem, "remoteFolder").text, "/");
        }
        function test_rejectedUploadStaysOpenUntilRetry() {
            dialog.owner.queueReady = false;
            const button = findChild(dialog.footer, "confirmUpload");
            mouseClick(button);
            verify(dialog.opened && dialog.submissionError.length > 0);
            dialog.owner.queueReady = true;
            dialog.owner.transferError = "Queue backlog full";
            mouseClick(button);
            wait(20);
            compare(dialog.submissionError, "Queue backlog full");
            compare(dialog.owner.attempts, 2);
            verify(dialog.opened);
            dialog.owner.transferError = "";
            mouseClick(button);
            tryCompare(dialog, "visible", false);
            compare(dialog.owner.attempts, 3);
            compare(dialog.owner.declined, []);
        }
        function cleanup() {
            dialog.close();
            tryCompare(dialog, "visible", false);
        }
    }

    AlreadyEditingDialog {
        id: existing
        property var log: []
        onReopen: entry => log = log.concat(["reopen " + entry.name])
        onEditAnew: entry => log = log.concat(["anew " + entry.name])
        onFinished: log = log.concat(["finished"])
    }
    TestCase {
        name: "AlreadyEditing"
        when: windowShown
        function part(name) { return findChild(existing.contentItem, name); }
        function press(button) {
            tryCompare(existing, "opened", true);
            mouseClick(existing.footer.standardButton(button));
        }
        function shows(name) { tryVerify(() => existing.opened && part("editedName").text === name); }
        function init() { existing.log = []; }

        function test_asksForEachFile() {
            const file = name => ({name, canReopen: true, canDiscard: true});
            existing.ask([]);
            verify(!existing.visible);
            existing.ask([file("a"), file("b"), file("c")]);
            shows("a");
            mouseClick(root, 5, 5);
            wait(300);
            shows("a");
            verify(part("reopenLocal").checked);
            press(Controls.Dialog.Ok);
            shows("b");
            mouseClick(part("editAnew"));
            press(Controls.Dialog.Ok);
            shows("c");
            verify(part("reopenLocal").checked, "each file starts from the safe choice");
            press(Controls.Dialog.Cancel);
            tryCompare(existing, "visible", false);
            tryCompare(existing, "log", ["reopen a", "anew b", "finished"]);
        }
        function test_offersOnlyWhatIsPossible() {
            existing.ask([{name: "gone", canReopen: false, canDiscard: true},
                          {name: "uploading", canReopen: true, canDiscard: false}]);
            shows("gone");
            verify(!part("reopenLocal").enabled && part("editAnew").checked);
            press(Controls.Dialog.Ok);
            shows("uploading");
            verify(!part("editAnew").enabled && part("reopenLocal").checked);
            press(Controls.Dialog.Ok);
            tryCompare(existing, "log", ["anew gone", "reopen uploading", "finished"]);
        }
    }
}
