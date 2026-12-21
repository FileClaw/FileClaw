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
            function upload_edited_file(id, finish) {
                ++attempts;
                return queueReady && !transferError ? "queued" : "";
            }
            function decline_edit(id, finish) {}
        }
        entry: ({edit: "file", name: "test.txt", site: "fixture", remote: "/test.txt"})
    }
    SignalSpy { id: decisions; target: dialog; signalName: "decided" }

    TestCase {
        name: "EditDialog"
        when: windowShown
        function test_decision_data() {
            const rows = [];
            for (const action of ["escape", "outside", "cancel", "yes", "no"])
                for (const finish of [false, true])
                    rows.push({tag: action + "-" + finish, action, finish});
            return rows;
        }
        function test_decision(data) {
            decisions.clear();
            dialog.open();
            tryCompare(dialog, "opened", true);
            const finish = findChild(dialog.contentItem, "finishEditing");
            verify(!finish.checked);
            if (data.finish) mouseClick(finish);
            compare(finish.checked, data.finish);
            switch (data.action) {
            case "escape": keyClick(Qt.Key_Escape); break;
            case "outside": mouseClick(root, 5, 5); break;
            case "cancel": mouseClick(findChild(dialog.footer, "cancelEdit")); break;
            case "yes": mouseClick(findChild(dialog.footer, "confirmUpload")); break;
            case "no": mouseClick(findChild(dialog.footer, "declineUpload")); break;
            }
            tryCompare(dialog, "visible", false);
            if (data.action === "yes" || data.action === "no") {
                compare(decisions.count, 1);
                compare(Array.from(decisions.signalArguments[0]), [data.action === "yes", data.finish]);
            } else {
                compare(decisions.count, 0);
            }
        }
        // Cancel on the left, Upload on the right, as in every dialog.
        function test_buttonOrder() {
            dialog.open();
            tryCompare(dialog, "opened", true);
            const x = item => item.mapToItem(null, 0, 0).x;
            const cancel = findChild(dialog.footer, "cancelEdit");
            const no = findChild(dialog.footer, "declineUpload");
            const upload = findChild(dialog.footer, "confirmUpload");
            verify(x(cancel) < x(no) && x(no) < x(upload));
            dialog.close();
            tryCompare(dialog, "visible", false);
        }
        function test_rejectedUploadStaysOpenUntilRetry() {
            decisions.clear();
            dialog.owner.attempts = 0;
            dialog.owner.queueReady = false;
            dialog.open();
            tryCompare(dialog, "opened", true);
            const button = findChild(dialog.footer, "confirmUpload");
            mouseClick(button);
            verify(dialog.opened && dialog.submissionError.length > 0);
            dialog.owner.queueReady = true;
            dialog.owner.transferError = "Queue backlog full";
            mouseClick(button);
            wait(20);
            compare(dialog.submissionError, "Queue backlog full");
            compare(dialog.owner.attempts, 2);
            compare(decisions.count, 0);
            verify(dialog.opened);
            dialog.owner.transferError = "";
            mouseClick(button);
            tryCompare(dialog, "visible", false);
            compare(decisions.count, 1);
            compare(dialog.owner.attempts, 3);
        }
        function cleanup() {
            dialog.close();
            tryCompare(dialog, "visible", false);
        }
    }
}
