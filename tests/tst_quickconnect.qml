import QtQuick
import QtQuick.Controls as Controls
import QtTest
import FileClaw.Bridge
import "../qml"

// The Quickconnect fields: checks before connecting, the password, and pasted addresses.
Item {
    id: root
    width: 900
    height: 300

    ConnectionBrowser { id: rules }
    QuickconnectBar {
        id: bar
        width: parent.width
        browser: rules
    }
    TextEdit { id: clipboard; y: 200 }
    SignalSpy { id: submitted; target: bar; signalName: "submitted" }
    SignalSpy { id: chooseKey; target: bar; signalName: "chooseKey" }

    TestCase {
        name: "Quickconnect"
        when: windowShown

        function part(name) { return findChild(bar, name); }
        function type(text) {
            for (const letter of text) keyClick(letter);
        }
        function paste(field, text) {
            clipboard.text = text;
            clipboard.selectAll();
            clipboard.copy();
            field.forceActiveFocus();
            field.selectAll();
            keyClick(Qt.Key_V, Qt.ControlModifier);
            wait(0);
        }

        function init() {
            bar.privateKeyFiles = [];
            bar.restoreForm(["", "", "", "", false]);
            bar.passwordHost = "";
            submitted.clear();
            chooseKey.clear();
        }

        function test_marksInvalidFields() {
            verify(!part("quickError").visible, "nothing is marked before an attempt");
            bar.host = "exa mple.com";
            bar.port = "99999";
            part("quickPassword").forceActiveFocus();
            type("secret");
            keyClick(Qt.Key_Return);
            compare(submitted.count, 0);
            compare(Object.keys(bar.errors).sort(), ["host", "port", "user"]);
            verify(part("quickError").visible);
            verify(part("quickHost").activeFocus, "the first invalid field");
            compare(bar.password, "secret");

            // Each mark goes as its field is corrected, and the password stays.
            type("example.com");
            compare(Object.keys(bar.errors).sort(), ["port", "user"]);
            compare(bar.password, "secret");
            keyClick(Qt.Key_Return);
            verify(part("quickUser").activeFocus);
            type("alex");
            keyClick(Qt.Key_Return);
            verify(part("quickPort").activeFocus);
            type("2222");
            verify(!part("quickError").visible);
            keyClick(Qt.Key_Return);
            compare(submitted.count, 1);
            compare(bar.form().slice(0, 3), ["example.com", "alex", "2222"]);
            compare(bar.password, "secret", "cleared only once the connection starts");
        }

        function test_showPassword() {
            const field = part("quickPassword");
            const button = part("showPassword");
            bar.password = "secret";
            compare(field.echoMode, TextInput.Password);
            mouseClick(button);
            compare(field.echoMode, TextInput.Normal);
            mouseClick(button);
            compare(field.echoMode, TextInput.Password);
            mouseClick(button);
            bar.clearPassword();
            compare(field.echoMode, TextInput.Password, "the next password starts hidden");
        }

        function test_pastedUrl() {
            bar.user = "old";
            bar.port = "22";
            paste(part("quickHost"), "sftp://alex@example.com:2222/var/www");
            compare(bar.form().slice(0, 3), ["example.com/var/www", "alex", "2222"]);
            compare(submitted.count, 0, "pasting does not connect");
            keyClick(Qt.Key_Return);
            compare(submitted.count, 1);

            // The standard port, an encoded password, and a key chosen before.
            bar.useKey = true;
            paste(part("quickHost"), "sftp://sam:p%40ss@other.example/My%20files");
            compare(bar.form().slice(0, 3), ["other.example/My files", "sam", ""]);
            compare(bar.password, "p@ss");
            verify(!bar.useKey);
        }

        function test_typedAddress() {
            part("quickHost").forceActiveFocus();
            type("sftp://alex@example.com:2222/srv");
            compare(bar.host, "sftp://alex@example.com:2222/srv", "left alone while typing");
            part("quickUser").forceActiveFocus();
            compare(bar.form().slice(0, 3), ["example.com/srv", "alex", "2222"]);

            bar.port = "2022";
            bar.host = "sam@example.com";
            part("quickHost").forceActiveFocus();
            keyClick(Qt.Key_Return);
            compare(bar.form().slice(0, 3), ["example.com", "sam", "2022"]);
            compare(submitted.count, 1);
        }

        function test_badUrlStaysToBeFixed() {
            paste(part("quickHost"), "ftp://alex@example.com");
            compare(bar.host, "ftp://alex@example.com");
            keyClick(Qt.Key_Return);
            compare(submitted.count, 0);
            verify(bar.errors.host.includes("sftp://"));
        }

        // A password typed for one server must not go to another from a pasted URL.
        function test_passwordFollowsItsServer() {
            bar.host = "example.com";
            part("quickPassword").forceActiveFocus();
            type("secret");
            paste(part("quickHost"), "sftp://alex@EXAMPLE.com/srv");
            compare(bar.password, "secret");
            paste(part("quickHost"), "sftp://alex@other.example/srv");
            compare(bar.password, "");
            // Correcting an invalid host is not another server.
            bar.host = "exa mple.com";
            part("quickPassword").forceActiveFocus();
            type("secret");
            paste(part("quickHost"), "sftp://alex@example.com");
            compare(bar.password, "secret");
        }

        function test_privateKey() {
            const method = part("quickMethod");
            bar.host = "example.com";
            bar.user = "alex";
            method.forceActiveFocus();
            keyClick(Qt.Key_Down);
            verify(bar.useKey);
            compare(chooseKey.count, 1, "no key yet: asks for one");
            verify(part("quickKeyButton").visible);
            verify(!part("quickPassword").visible);

            bar.submit();
            compare(submitted.count, 0);
            verify(bar.errors.key.length > 0);
            bar.selectKey("file:///home/alex/.ssh/id_ed25519");
            compare(bar.errorText, "");
            compare(part("quickKeyButton").text, "id_ed25519");
            bar.submit();
            compare(submitted.count, 1);

            // Changes from elsewhere show in the box too.
            bar.useKey = false;
            compare(method.currentIndex, 0);
            verify(part("quickPassword").visible);
            bar.privateKeyFiles = ["file:///home/alex/.ssh/work"];
            bar.useKey = true;
            compare(method.currentIndex, 1);
            verify(part("quickKey").visible);
        }

        function test_fitsTheSmallestWindow() {
            bar.width = 840;
            bar.privateKeyFiles = [];
            for (const useKey of [false, true]) {
                bar.useKey = useKey;
                const row = bar.children[0];
                tryVerify(() => row.width <= 840 && row.implicitWidth > 0);
                for (const item of row.children)
                    if (item.visible && item.width) verify(item.x + item.width <= row.width + 1, item.objectName || item.text);
            }
            bar.width = Qt.binding(() => root.width);
        }
    }
}
