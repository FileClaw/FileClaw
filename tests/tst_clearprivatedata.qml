import QtQuick
import QtQuick.Controls as Controls
import QtTest
import FileClaw.Bridge
import "../qml"

Item {
    width: 600
    height: 500

    QuitDialog { id: quitPrompt; names: ["a.txt"]; running: true }
    SignalSpy { id: confirmed; target: quitPrompt; signalName: "accepted" }
    ClearPrivateData { id: dialog }
    ConnectionBrowser { id: unavailable }
    SignalSpy { id: cleared; target: dialog; signalName: "cleared" }

    TestCase {
        name: "ClearPrivateData"
        when: windowShown
        function test_unavailableStorage() {
            verify(!unavailable.clear_recent_sites());
            compare(unavailable.clear_sites(), -1);
            compare(unavailable.clear_queue(), -1);
        }
        function test_partialFailure() {
            const message = dialog.resultMessage(["sites", "queue"], ["running"]);
            verify(message.includes("sites, queue"));
            verify(message.includes("running"));
            verify(!message.includes("Private data cleared."));
            verify(!dialog.resultMessage([], ["pending"]).includes("Private data cleared."));
        }
        function findText(item, text) {
            for (const child of item.children) {
                if (child.text === text) return child;
                const found = findText(child, text);
                if (found) return found;
            }
            return null;
        }
        function test_quitCancelDoesNotApproveDiscard() {
            quitPrompt.open();
            tryCompare(quitPrompt, "opened", true);
            verify(quitPrompt.contentItem.text.includes("a.txt"));
            verify(quitPrompt.contentItem.text.includes("Waiting jobs"));
            quitPrompt.reject();
            tryCompare(quitPrompt, "visible", false);
            compare(confirmed.count, 0);
            quitPrompt.names = ["b.txt"];
            quitPrompt.running = false;
            quitPrompt.open();
            tryCompare(quitPrompt, "opened", true);
            verify(quitPrompt.contentItem.text.includes("b.txt"));
            quitPrompt.accept();
            compare(confirmed.count, 1);
        }

        function test_clearsOnlyChosenCategories() {
            dialog.open();
            tryCompare(dialog, "opened", true);
            const ok = dialog.standardButton(Controls.Dialog.Ok);
            verify(!ok.enabled);
            const sites = findText(dialog.contentItem, "Site Manager entries");
            const queue = findText(dialog.contentItem, "Transfer queue");
            sites.checked = true;
            verify(ok.enabled);
            verify(findText(dialog.contentItem, "All sites, folders and bookmarks are deleted, with their saved passwords. This cannot be undone.").visible);
            queue.checked = true;
            ok.clicked();
            tryCompare(dialog, "visible", false);
            compare(cleared.count, 1);
            compare(Array.from(cleared.signalArguments[0]), [false, false, true, true]);

            // Reopening starts with nothing ticked; Cancel clears nothing.
            dialog.open();
            tryCompare(dialog, "opened", true);
            verify(!sites.checked && !queue.checked && !ok.enabled);
            findText(dialog.contentItem, "Quickconnect history").checked = true;
            dialog.standardButton(Controls.Dialog.Cancel).clicked();
            tryCompare(dialog, "visible", false);
            compare(cleared.count, 1);
        }
    }
}
