import QtQuick
import QtTest
import "../qml"

Item {
    width: 540
    height: 420
    ActivityLight {
        id: light
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        text: "Receiving"
        details: "Download: 0 B/s"
        accent: "#27ae60"
        active: false
    }
    TestCase {
        name: "ActivityLight"
        when: windowShown

        function init() {
            light.active = false;
            tryCompare(findChild(light, "glow"), "opacity", 0, 2000);
        }
        function test_blinksWhileActive() {
            const glow = findChild(light, "glow");
            light.active = true;
            for (let blink = 0; blink < 2; ++blink) {
                tryCompare(glow, "opacity", 1, 2000);
                tryCompare(glow, "opacity", 0, 2000);
            }
        }
        // Work that ends at once still shows, and leaves the light off.
        function test_blinksOnceForShortWork() {
            const glow = findChild(light, "glow");
            light.active = true;
            light.active = false;
            tryCompare(glow, "opacity", 1, 2000);
            tryCompare(glow, "opacity", 0, 2000);
            wait(1200);
            compare(glow.opacity, 0);
        }
        // Off, the light is darker than its colour but still that colour.
        function test_offKeepsItsColour() {
            const lens = findChild(light, "lens");
            for (const accent of ["#27ae60", "#da4453"]) {
                light.accent = accent;
                verify(!Qt.colorEqual(lens.color, accent));
                const red = lens.color.r > lens.color.g;
                compare(red, accent === "#da4453");
            }
        }
        function test_tooltip() {
            const tip = findChild(light, "lightTooltip");
            mouseMove(light, light.width / 2, light.height / 2);
            tryCompare(tip, "opened", true);
            compare(tip.contentItem.text, "Download: 0 B/s");
            light.details = "A long message ".repeat(30);
            verify(!tip.contentItem.truncated);
            mouseClick(light);
            verify(!light.activeFocus);
            mouseMove(parent, 5, 5);
            tryCompare(tip, "visible", false);
        }
    }
}
