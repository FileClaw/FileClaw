import QtQuick
import QtTest
import org.kde.kirigami as Kirigami
import "../qml"

Item {
    width: 300
    height: 400

    FontMetrics { id: metrics; font: Kirigami.Theme.defaultFont }
    Flickable {
        id: page
        anchors.fill: parent
        contentHeight: 1000
        ListView {
            id: list
            width: 300
            height: 300
            model: 100
            boundsBehavior: Flickable.StopAtBounds
            WheelScroll { id: wheel; target: list }
            delegate: Item { width: 300; height: 20 }
        }
    }

    TestCase {
        name: "WheelScroll"
        when: windowShown

        function init() {
            list.height = 300;
            list.contentY = 0;
            page.contentY = 0;
        }

        function test_stepMatchesDolphin() {
            const step = Application.styleHints.wheelScrollLines * 2 * Math.round(metrics.height);
            verify(step > 0 && step < list.height);
            compare(wheel.verticalStepSize, step);
            mouseWheel(list, 50, 50, 0, -120);
            tryCompare(list, "contentY", step);
            mouseWheel(list, 50, 50, 0, -120);
            tryCompare(list, "contentY", 2 * step);
            mouseWheel(list, 50, 50, 0, 240);
            tryCompare(list, "contentY", 0);
            compare(page.contentY, 0);
        }

        function test_shortListMovesOnePage() {
            list.height = 40;
            mouseWheel(list, 50, 20, 0, -120);
            tryCompare(list, "contentY", 40);
        }

        function test_pageScrollsOnAtTheEnd() {
            list.positionViewAtEnd();
            const end = list.contentY;
            mouseWheel(list, 50, 50, 0, -120);
            tryVerify(() => page.contentY > 0);
            compare(list.contentY, end);
        }
    }
}
