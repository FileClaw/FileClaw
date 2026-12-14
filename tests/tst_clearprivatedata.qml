import QtQuick
import QtQuick.Controls as Controls
import QtTest
import "../qml"

Item {
    width: 600
    height: 500

    ClearPrivateData { id: dialog }
    SignalSpy { id: cleared; target: dialog; signalName: "cleared" }

    TestCase {
        name: "ClearPrivateData"
        when: windowShown
        function findText(item, text) {
            for (const child of item.children) {
                if (child.text === text) return child;
                const found = findText(child, text);
                if (found) return found;
            }
            return null;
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
