import QtQuick
import QtQuick.Controls as Controls
import QtTest
import org.kde.kirigami as Kirigami
import "../qml"

// The message log: following new messages, reading earlier ones, copying, filtering, finding.
Item {
    id: root
    width: 700
    height: 400

    MessageLog { id: log; width: parent.width; height: 160 }
    TextEdit { id: clipboard; visible: false }

    TestCase {
        name: "MessageLog"
        when: windowShown

        readonly property Item area: part("logText")
        readonly property Flickable flick: log.flick
        function part(name) { return findChild(log, name); }
        function lines(from, to) {
            const result = [];
            for (let i = from; i <= to; ++i) result.push("Status:   Message " + i);
            return result;
        }
        function show(rows) { log.text = rows.join("\n"); }
        function clip() {
            clipboard.clear();
            clipboard.paste();
            return clipboard.text;
        }
        // Where a message is on screen, to see that it does not move.
        function place(text) { return area.positionToRectangle(area.text.indexOf(text)).y - flick.contentY; }

        function init() {
            log.closeSearch();
            log.text = "";
            log.width = root.width;
            log.visible = true;
            log.jumpToLatest();
            wait(50); // the search bar's room goes back to the log
        }

        function test_followsOnlyAtTheEnd() {
            const button = part("jumpToLatest");
            show(lines(1, 60));
            tryVerify(() => log.atEnd() && flick.contentY > 0);
            show(lines(1, 61));
            tryVerify(() => log.atEnd());
            verify(!button.visible);

            // Scrolled up, the messages in view stay where they are...
            mouseWheel(area, 50, flick.contentY + 50, 0, 720);
            tryVerify(() => !log.following);
            verify(button.visible);
            wait(300);
            const reading = area.text.split("\n")[30];
            const before = place(reading);
            show(lines(1, 70));
            compare(place(reading), before);
            // ...also when the oldest ones are dropped, as in a full log.
            show(lines(11, 80));
            fuzzyCompare(place(reading), before, 1);
            compare(area.text, lines(11, 80).join("\n"));
            verify(button.visible && !log.following);

            mouseClick(button);
            tryVerify(() => log.atEnd() && !button.visible);
            show(lines(11, 81));
            tryVerify(() => log.atEnd());

            // Scrolling back down by hand works too.
            flick.contentY = 0;
            verify(!log.following);
            flick.contentY = flick.contentHeight - flick.height;
            verify(log.following && !button.visible);
        }

        function test_staysAtTheEndWhenResized() {
            show(lines(1, 60).map(line => line + " with enough text to wrap in a narrow log"));
            tryVerify(() => log.atEnd());
            for (const width of [180, 700]) {
                log.width = width;
                tryVerify(() => log.atEnd() && log.following);
            }
            log.height = 60;
            tryVerify(() => log.atEnd() && log.following);
            log.height = 160;
            tryVerify(() => log.atEnd() && log.following);
        }

        function test_anotherSourceStartsAtItsEnd() {
            show(lines(1, 60));
            flick.contentY = 0;
            log.source = root;
            show(lines(101, 160));
            tryVerify(() => log.following && log.atEnd());
            compare(area.text, lines(101, 160).join("\n"));
        }

        function test_hiddenLogCatchesUp() {
            show(lines(1, 5));
            log.visible = false;
            show(lines(1, 60));
            compare(area.text, lines(1, 5).join("\n"));
            log.visible = true;
            compare(area.text, lines(1, 60).join("\n"));
            tryVerify(() => log.atEnd());
        }

        function test_selectionSurvivesNewMessages() {
            show(lines(1, 20));
            const text = "Message 20";
            const at = area.text.indexOf(text);
            area.select(at, at + text.length);
            show(lines(1, 25));
            compare(area.selectedText, text, "not extended by what follows");
            show(lines(11, 30));
            compare(area.selectedText, text);
        }

        function test_copy() {
            show(["Status:   One", "Error:    Two <b>", "Status:   Three"]);
            const at = area.positionToRectangle(area.text.indexOf("Two"));
            const menu = findChild(log, "logMenu");
            const pick = name => {
                mouseClick(area, at.x + 2, at.y + at.height / 2, Qt.RightButton);
                tryCompare(menu, "opened", true);
                for (let i = 0; i < menu.count; ++i)
                    if (menu.itemAt(i).objectName === name) mouseClick(menu.itemAt(i));
                tryCompare(menu, "visible", false);
            };
            pick("copyLine");
            compare(clip(), "Error:    Two <b>");
            area.select(0, 7);
            pick("copySelection");
            compare(clip(), "Status:", "the right click keeps the selection");
            log.level = 2;
            compare(area.text, "Error:    Two <b>");
            menu.popup(area, 0, 0);
            tryCompare(menu, "opened", true);
            menu.itemAt(2).triggered();
            menu.close();
            compare(clip(), log.text, "the entire log, also when filtered");
        }

        function test_filter() {
            const all = ["Status:   Connected", "Error:    Lost", "Warning:  Old key", "[10:11:12] Error:    Again",
                         "Status:   Created \"Error: x\""];
            show(all);
            log.level = 1;
            compare(area.text, [all[1], all[2], all[3]].join("\n"));
            verify(part("logBar").visible, "it shows that messages are hidden");
            show(all.concat(["Status:   More", "Error:    Third"]));
            compare(area.text, [all[1], all[2], all[3], "Error:    Third"].join("\n"));
            log.level = 2;
            compare(area.text, [all[1], all[3], "Error:    Third"].join("\n"));
            show(["Status:   Fine"]);
            compare(area.text, "");
            mouseClick(part("logBarClose"));
            compare(log.level, 0);
            compare(area.text, "Status:   Fine");
            verify(!part("logBar").visible);
        }

        function test_find() {
            show(lines(1, 60));
            log.openSearch();
            const field = part("logSearchField");
            verify(field.activeFocus && log.searchFocused);
            for (const letter of "message 5") keyClick(letter);
            compare(log.matches.length, 11);
            tryCompare(area, "selectedText", "Message 5");
            compare(part("logMatches").text, "1 of 11");
            const visibleMatch = () => {
                const place = area.positionToRectangle(area.selectionStart);
                return place.y >= flick.contentY && place.y + place.height <= flick.contentY + flick.height;
            };
            verify(visibleMatch() && !log.following);
            keyClick(Qt.Key_Return);
            compare(part("logMatches").text, "2 of 11");
            verify(visibleMatch());
            keyClick(Qt.Key_Return, Qt.ShiftModifier);
            keyClick(Qt.Key_Return, Qt.ShiftModifier);
            compare(part("logMatches").text, "11 of 11", "wraps around");
            verify(visibleMatch());
            for (const letter of ".*") keyClick(letter);
            compare(part("logMatches").text, "No matches", "not a pattern");
            keyClick(Qt.Key_Escape);
            verify(!part("logBar").visible && area.activeFocus);
        }

        // Errors and warnings have the theme's colors, and nothing else does.
        function test_colors() {
            const has = color => {
                const image = grabImage(log);
                for (let y = 0; y < 40; ++y)
                    for (let x = 0; x < 200; ++x)
                        if (Qt.colorEqual(image.pixel(x, y), color)) return true;
                return false;
            };
            area.font.pixelSize = 30;
            area.font.bold = true;
            for (const [text, error, warning] of [["Status:   MMM", false, false], ["Error:    MMM", true, false],
                                                  ["Warning:  MMM", false, true], ["[10:11:12] Error: MMM", true, false]]) {
                show([text]);
                wait(50);
                compare(has(area.errorColor), error, text);
                compare(has(area.warningColor), warning, text);
            }
            area.font.pixelSize = Kirigami.Theme.defaultFont.pixelSize;
            area.font.bold = false;
        }
    }
}
