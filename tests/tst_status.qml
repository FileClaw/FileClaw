import QtQuick
import QtTest
import "../qml"

Item {
    width: 540
    height: 420
    StatusDot {
        id: status
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        text: "Remote server"
        available: false
        busy: false
        location: ""
        message: ""
    }
    TestCase {
        name: "Status"
        when: windowShown
        function test_hoverDetails() {
            const tip = findChild(status, "statusTooltip");
            const width = status.width;
            mouseMove(status, status.width / 2, status.height / 2);
            tryCompare(tip, "opened", true);
            compare(tip.contentItem.text, "Remote server\nDisconnected");
            status.available = true;
            compare(status.detail, "Ready");
            status.busy = true;
            status.message = "Reading remote directory…";
            compare(status.width, width);
            status.busy = false;
            status.message = "Warning · Unexpected entry type";
            verify(status.warning && !status.failed);
            status.message = "Error · " + "A long message ".repeat(30);
            status.location = "/folder";
            verify(status.failed);
            compare(tip.contentItem.text, "Remote server\n" + status.message);
            verify(!tip.contentItem.truncated);
            mouseClick(status);
            verify(!status.activeFocus);
            mouseMove(parent, 5, 5);
            tryCompare(tip, "visible", false);
            verify(!findChild(status, "statusDetails"));
        }
        function test_blinksWhileBusy() {
            const light = findChild(status, "statusLight");
            status.busy = false;
            compare(light.opacity, 1);
            status.busy = true;
            tryVerify(() => light.opacity < 0.6, 2000);
            tryVerify(() => light.opacity > 0.9, 2000);
            status.busy = false;
            compare(light.opacity, 1);
        }
    }
}
