import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

// Quickconnect and the path shortcuts in the real main window. The remote half
// needs the server from tools/sftp-fixture.sh, as in tst_sftp_fixture.qml.
Item {
    id: root

    TestFiles { id: files }

    readonly property string fixture: files.env("SFTP_FIXTURE_DIR")
    readonly property string port: files.env("SFTP_FIXTURE_PORT")
    property string scratch

    DesktopServices { id: services }
    FileEditor { id: editor }
    SecretStore { id: secrets }
    SleepInhibitor { id: inhibitor }
    TrayIcon { id: tray }
    LocalFilesystem { id: tree }

    Component {
        id: factory
        Main {
            desktopServices: services
            fileEditor: editor
            wallet: secrets
            sleepInhibitor: inhibitor
            trayIcon: tray
            filesystem: tree
            initialLocalPath: root.scratch + "/local"
            trustDirectory: root.scratch + "/trust"
            siteFile: root.scratch + "/sites.json"
            queueDirectory: root.scratch + "/queue"
            initialHost: "127.0.0.1"
            initialUser: files.env("USER")
            initialPort: root.port
            initialKey: root.fixture ? "file://" + root.fixture + "/client_key" : ""
        }
    }

    TestCase {
        id: test
        name: "MainWindow"
        when: windowShown

        property var app
        property var localBar
        property var remoteBar
        property var localList
        property var remoteList

        function initTestCase() {
            root.scratch = files.scratch();
            for (const side of ["/local", "/remote"])
                verify(files.makeDirectory(root.scratch + side + "/Movies/New"));
            app = factory.createObject(null);
            verify(app);
            tryVerify(() => app.visible && app.local.path === root.scratch + "/local" && !app.local.busy);
            // Key events go to the window that holds this test case.
            test.parent = app.contentItem;
            app.requestActivate();
            tryCompare(app, "active", true);
            localBar = findChild(app.contentItem, "localPathBar");
            remoteBar = findChild(app.contentItem, "remotePathBar");
            localList = findChild(app.contentItem, "localFiles");
            remoteList = findChild(app.contentItem, "remoteFiles");
        }

        function cleanupTestCase() {
            app.browser.disconnect();
            test.parent = root;
            app.destroy();
        }

        function type(text) {
            for (const letter of text) keyClick(letter);
        }

        // The same steps in either pane.
        function usePane(bar, list, browser, path) {
            const field = bar.field;
            const base = path();
            list.focusList();
            keyClick(Qt.Key_L, Qt.ControlModifier);
            verify(field.activeFocus, "Ctrl+L");
            compare(field.selectedText, base);

            type("Mov");
            keyClick(Qt.Key_Tab);
            tryCompare(field, "text", "Movies/");
            keyClick(Qt.Key_Escape);
            compare(field.text, base);

            // The path field belongs to the pane too.
            keyClick(Qt.Key_N, Qt.ControlModifier | Qt.ShiftModifier);
            verify(list.dialogOpen, "Ctrl+Shift+N");
            tryVerify(() => app.activeFocusItem?.objectName === "folderName" && app.activeFocusItem.selectedText.length > 0);
            type("Made here");
            keyClick(Qt.Key_Return);
            tryVerify(() => files.exists(base + "/Made here") && !browser.busy && !list.dialogOpen);

            for (const breadcrumbs of [true, false]) {
                bar.breadcrumbsToggled(breadcrumbs);
                verify(localBar.breadcrumbs === breadcrumbs && remoteBar.breadcrumbs === breadcrumbs);
                tryCompare(field, "visible", !breadcrumbs);
                list.focusList();
                keyClick(Qt.Key_L, Qt.ControlModifier);
                verify(field.visible && field.activeFocus);
                type(base + "/Mov");
                keyClick(Qt.Key_Tab);
                tryCompare(field, "text", base + "/Movies/");
                keyClick(Qt.Key_Return);
                tryVerify(() => path() === base + "/Movies" && !browser.busy);
                compare(field.text, base + "/Movies");
                compare(field.visible, !breadcrumbs);
                browser.navigate("..");
                tryVerify(() => path() === base && !browser.busy);
            }

            // A folder that does not exist leaves the pane, and its path, where they were.
            list.focusList();
            keyClick(Qt.Key_L, Qt.ControlModifier);
            type("missing");
            keyClick(Qt.Key_Return);
            tryVerify(() => !browser.busy && field.text === base);
            compare(path(), base);
        }

        function test_1_localPane() {
            usePane(localBar, localList, app.local, () => app.local.path);
        }

        // Without a connection there is no remote path to edit, and no other pane steps in.
        function test_2_disconnectedPane() {
            localList.focusList();
            mouseClick(remoteList.tableView, 20, 40);
            keyClick(Qt.Key_L, Qt.ControlModifier);
            verify(!remoteBar.field.activeFocus && !localBar.field.activeFocus);
            keyClick(Qt.Key_N, Qt.ControlModifier | Qt.ShiftModifier);
            verify(!remoteList.dialogOpen && !localList.dialogOpen);
            mouseClick(localBar.field, 20, 5);
            keyClick(Qt.Key_L, Qt.ControlModifier);
            verify(localBar.field.activeFocus);
        }

        function test_3_remotePane() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const browser = app.browser;
            const bar = findChild(app.contentItem, "quickBar");
            const host = findChild(bar, "quickHost");

            // An invalid port connects nothing.
            bar.port = "0";
            mouseClick(findChild(bar, "quickconnectButton"));
            verify(!browser.busy && bar.errors.port.length > 0);
            verify(findChild(bar, "quickPort").activeFocus);

            // A URL opens its folder after connecting.
            bar.port = "";
            bar.user = "";
            bar.host = "sftp://" + files.env("USER") + "@127.0.0.1:" + root.port + root.scratch + "/remote/Movies";
            host.forceActiveFocus();
            keyClick(Qt.Key_Return);
            compare(bar.port, root.port);
            tryVerify(() => browser.hostPrompt.length > 0, 20000);
            browser.accept_host(true, true);
            tryVerify(() => browser.connected && !browser.busy, 20000);
            compare(browser.remotePath, root.scratch + "/remote/Movies");

            // A folder that is not there opens the start folder.
            browser.disconnect();
            bar.host = "127.0.0.1/no/such/folder";
            mouseClick(findChild(bar, "quickconnectButton"));
            tryVerify(() => browser.connected && !browser.busy && browser.remotePath.length > 0, 20000);
            verify(browser.messageLog.includes("/no/such/folder"));

            browser.navigate(root.scratch + "/remote");
            tryVerify(() => browser.remotePath === root.scratch + "/remote" && !browser.busy, 20000);
            usePane(remoteBar, remoteList, browser, () => browser.remotePath);

            // Cancelling the question about the open connection keeps the password.
            findChild(app, "desktopSettings").alreadyConnected = 0;
            bar.useKey = false;
            bar.password = "secret";
            mouseClick(findChild(bar, "quickconnectButton"));
            const dialog = findChild(app, "alreadyConnectedDialog");
            tryCompare(dialog, "opened", true);
            dialog.reject();
            tryCompare(dialog, "visible", false);
            compare(bar.password, "secret");
            verify(browser.connected);
            bar.clearPassword();

            // Pressing the mouse in a pane is enough, wherever the focus is.
            localList.focusList();
            mouseClick(findChild(app.contentItem, "remoteTreePane"), 200, 5);
            keyClick(Qt.Key_L, Qt.ControlModifier);
            verify(remoteBar.field.activeFocus);
            localList.focusList();
            keyClick(Qt.Key_L, Qt.ControlModifier);
            verify(localBar.field.activeFocus);
        }
    }
}
