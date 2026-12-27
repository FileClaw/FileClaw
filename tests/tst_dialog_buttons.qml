import QtQuick
import QtQuick.Controls as Controls
import QtTest
import FileClaw.Testing
import "../qml"

// Every dialog puts Cancel or No on the left and the action that goes ahead on the
// right, whatever the desktop's own order, so a habit from one dialog never confirms
// something unintended in another.
Item {
    id: root
    width: 800
    height: 600

    TestFiles { id: files }
    QuitDialog { id: quitPrompt; parent: root }
    ClearPrivateData { id: clearPrompt; parent: root }
    StartupDialog { id: startupPrompt; parent: root }
    DialogButtons { id: box; width: 700 }

    TestCase {
        name: "DialogButtons"
        when: windowShown

        // Button texts from left to right.
        function order(buttons) {
            const items = [];
            for (let i = 0; i < buttons.count; ++i) items.push(buttons.itemAt(i));
            items.sort((a, b) => a.mapToItem(null, 0, 0).x - b.mapToItem(null, 0, 0).x);
            return items.filter(item => item.visible).map(item => item.text);
        }

        function test_standardCombinations_data() {
            return [
                {tag: "ok", buttons: Controls.DialogButtonBox.Ok | Controls.DialogButtonBox.Cancel, expected: ["Cancel", "OK"]},
                {tag: "yes", buttons: Controls.DialogButtonBox.Yes | Controls.DialogButtonBox.Cancel, expected: ["Cancel", "Yes"]},
                {tag: "yesNo", buttons: Controls.DialogButtonBox.Yes | Controls.DialogButtonBox.No, expected: ["No", "Yes"]},
                {tag: "apply", buttons: Controls.DialogButtonBox.Ok | Controls.DialogButtonBox.Cancel | Controls.DialogButtonBox.Apply,
                 expected: ["Apply", "Cancel", "OK"]},
            ];
        }

        function test_standardCombinations(data) {
            box.standardButtons = data.buttons;
            waitForRendering(box);
            compare(order(box), data.expected);
        }

        function test_realDialogs() {
            for (const dialog of [quitPrompt, clearPrompt, startupPrompt]) {
                dialog.open();
                tryCompare(dialog, "opened", true);
                const texts = order(dialog.footer);
                compare(texts[0], "Cancel", dialog.title);
                compare(texts.length, 2, dialog.title);
                dialog.close();
                tryCompare(dialog, "visible", false);
            }
        }

        // Standard buttons belong to a DialogButtons footer, never to a dialog's own
        // footer, which follows the desktop's order: on KDE, Yes and OK come first.
        function test_everyDialogUsesTheSharedOrder() {
            const folder = decodeURIComponent(Qt.resolvedUrl("../qml").toString().replace(/^file:\/\//, ""));
            const names = Array.from(files.entries(folder)).filter(name => name.endsWith(".qml"));
            verify(names.length > 20, folder);
            const problems = [];
            for (const name of names) {
                const lines = files.read(folder + "/" + name).split("\n");
                lines.forEach((line, index) => {
                    if (name !== "DialogButtons.qml" && /\bDialogButtonBox\s*\{/.test(line))
                        problems.push(`${name}:${index + 1} builds its own DialogButtonBox`);
                    if (!/^\s*(footer:\s*DialogButtons\s*\{\s*)?standardButtons:/.test(line)) return;
                    if (/footer:\s*DialogButtons\s*\{/.test(line)) return;
                    // The enclosing block: the nearest line above that is less indented.
                    const indent = line.search(/\S/);
                    for (let i = index - 1; i >= 0; --i) {
                        const above = lines[i];
                        if (!above.trim() || above.search(/\S/) >= indent) continue;
                        if (!/\bDialogButtons\s*\{/.test(above))
                            problems.push(`${name}:${index + 1} sets standardButtons outside DialogButtons`);
                        return;
                    }
                });
            }
            compare(problems, []);
        }
    }
}
