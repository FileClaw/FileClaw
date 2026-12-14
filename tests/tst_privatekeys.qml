import QtQuick
import QtTest
import "../qml"

Item {
    width: 640
    height: 360
    PrivateKeySelector {
        id: picker
        width: 160
        files: []
        selectedFile: ""
        onSelected: file => selectedFile = file
    }
    TestCase {
        name: "PrivateKeys"
        when: windowShown
        readonly property string first: "file:///one/work%20key"
        readonly property string second: "file:///two/work%20key"

        function init() {
            picker.compact = false;
            picker.selectedFile = "";
            picker.files = [first, second];
        }
        function test_chooseAndSwitch() {
            compare(picker.currentIndex, -1);
            compare(picker.textAt(0), "/one/work key");
            compare(picker.textAt(1), "/two/work key");
            picker.compact = true;
            picker.selectedFile = first;
            compare(picker.currentIndex, 0);
            mouseClick(picker);
            tryCompare(picker.popup, "opened", true);
            keyClick(Qt.Key_Down);
            keyClick(Qt.Key_Return);
            tryCompare(picker.popup, "visible", false);
            compare(picker.currentIndex, 1);
            compare(picker.currentPath, "/two/work key");
            compare(picker.displayText, "work key");
            picker.selectedFile = first;
            compare(picker.currentIndex, 0);
        }
        function test_preserveSiteKey() {
            picker.selectedFile = second;
            picker.files = [first];
            compare(picker.count, 2);
            compare(picker.currentIndex, 1);
            compare(picker.displayText, "/two/work key");
            picker.files = [];
            compare(picker.count, 1);
            compare(picker.currentIndex, 0);
            picker.selectedFile = "";
            compare(picker.count, 0);
            compare(picker.currentIndex, -1);
        }
    }
}
