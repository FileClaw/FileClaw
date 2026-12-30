import QtQuick
import QtQuick.Controls as Controls
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

// Quickconnect and the path shortcuts in the real main window. The remote half
// needs the server from tools/sftp-fixture.sh, as in tst_sftp_fixture.qml.
Item {
    id: root

    TestFiles { id: files }
    TextEdit { id: clipboard; visible: false }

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
            keyClick(Qt.Key_F3);
            verify(!app.currentTab.searchPane, "nothing to search without a connection");
        }

        // Ctrl+F in the message log searches the log, and the file list again after that.
        function test_2_findInLog() {
            const log = findChild(app.contentItem, "topLog");
            verify(log.visible && log.text.length > 0);
            mouseClick(log, 20, 20);
            verify(log.activeFocus);
            keyClick(Qt.Key_F, Qt.ControlModifier);
            verify(log.searchFocused && log.searching);
            type("listed");
            tryVerify(() => log.matches.length > 0);
            tryVerify(() => log.flick.height > 20, 5000, "room is left for the messages");
            keyClick(Qt.Key_F, Qt.ControlModifier);
            verify(!log.searching);
            localList.focusList();
            keyClick(Qt.Key_F, Qt.ControlModifier);
            verify(localList.searchFocused && !log.searching);
            keyClick(Qt.Key_Escape);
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
            verify(browser.busy && !app.serverBusy, "the activity lights stay off while the user decides");
            browser.accept_host(true, true);
            verify(app.serverBusy);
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

        // File permissions, from the context menu to the server and back into the list.
        function test_3_remotePermissions() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const browser = app.browser;
            const folder = root.scratch + "/remote/attributes";
            verify(files.makeDirectory(folder + "/work/sub"));
            for (const [name, mode] of [["one.txt", 0o644], ["two.txt", 0o600], ["work/inner.txt", 0o644], ["work/sub/deep.txt", 0o4644]])
                verify(files.write(folder + "/" + name, name) && files.setMode(folder + "/" + name, mode));
            for (const name of ["work", "work/sub"]) verify(files.setMode(folder + "/" + name, 0o755));
            verify(files.symlink("two.txt", folder + "/link"));
            verify(files.symlink("../two.txt", folder + "/work/outward"));
            const modes = (...names) => names.map(name => files.mode(folder + "/" + name)).join(" ");
            const entry = name => remoteList.orderedEntries().find(row => row.name === name);
            const selected = () => remoteList.selected.map(row => row.name).sort().join(" ");
            const part = name => findChild(remoteList.permissionsDialog.contentItem, name);
            const choose = (names, shared) => {
                remoteList.restoreSelection(names.map(name => entry(name).entryId));
                remoteList.showPermissionsDialog();
                tryCompare(remoteList.permissionsDialog, "opened", true);
                compare(part("modeField").text, shared);
            };
            const enter = text => {
                part("modeField").selectAll();
                type(text);
                keyClick(Qt.Key_Return);
                tryVerify(() => !remoteList.dialogOpen && !browser.busy, 20000);
            };
            const reports = text => verify(browser.messageLog.trim().endsWith(text), browser.messageLog.slice(-300));

            browser.navigate(folder);
            tryVerify(() => browser.remotePath === folder && !browser.busy && entry("one.txt"), 20000);
            choose(["one.txt"], "00644");
            enter("755");
            compare(modes("one.txt"), "0755");
            compare(entry("one.txt").permissions, "0755");
            reports('Changed permissions of "one.txt" to 0755');
            tryVerify(() => selected() === "one.txt", 5000, "the entry stays selected");

            // A link shows and changes its target's permissions, not its own rwxrwxrwx.
            choose(["link"], "00600");
            enter("u+x");
            compare(modes("two.txt"), "0700");

            // Only what is typed changes when the entries differ.
            choose(["one.txt", "two.txt"], "u=rwx,g-ws,o-wt");
            enter("g+w");
            compare(modes("one.txt", "two.txt"), "0775 0720");
            tryVerify(() => selected() === "one.txt two.txt", 5000);

            // Files inside the folder only; what a link in there leads to is left alone.
            choose(["work"], "00755");
            mouseClick(part("recurse"));
            mouseClick(part("applyFiles"));
            part("modeField").forceActiveFocus();
            enter("600");
            compare(modes("work", "work/sub", "work/inner.txt", "work/sub/deep.txt", "two.txt"), "0755 0755 0600 4600 0720");
            reports("Changed permissions of 2 entries · Skipped 1 symbolic link");

            // The list refreshing meanwhile, as after an upload, does not lose the change.
            choose(["one.txt"], "00775");
            browser.refresh();
            tryVerify(() => !browser.busy, 20000);
            verify(remoteList.dialogOpen);
            enter("640");
            compare(modes("one.txt"), "0640");

            // Refused by the server: reported, and the list still matches it.
            choose(["two.txt"], "00720");
            verify(files.remove(folder + "/two.txt"));
            enter("600");
            reports('two.txt": No such file');
            verify(!entry("two.txt"));
        }

        // Folders leave the list one after another, the rest stays selected, and Cancel in the
        // toolbar stops the work. Other tabs can be used meanwhile.
        function test_3_remotePaneDeletes() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const browser = app.browser;
            const folder = root.scratch + "/remote/crowded";
            const doomed = Array.from({ length: 10 }, (_, index) => "d" + index);
            for (const name of doomed)
                verify(files.makeDirectory(folder + "/" + name + "/inner")
                       && files.fill(folder + "/" + name, 100, 2) && files.fill(folder + "/" + name + "/inner", 8000, 0));
            verify(files.write(folder + "/kept.txt", "kept") && files.symlink("../../kept.txt", folder + "/d0/inner/out"));
            const names = rows => rows.map(row => row.name);
            const cancel = findChild(app.contentItem, "cancelButton");
            const remove = () => {
                keyClick(Qt.Key_Delete);
                tryCompare(findChild(remoteList, "deleteDialog"), "opened", true);
                keyClick(Qt.Key_Return);
                verify(browser.mutating && browser.stoppable);
            };
            const steps = [];
            const record = () => steps.push({ selected: names(remoteList.selected), listed: names(remoteList.orderedEntries()),
                                              busy: browser.busy });
            browser.navigate(folder);
            tryVerify(() => browser.remotePath === folder && !browser.busy && remoteList.model.count === 12, 20000);
            verify(!cancel.enabled);
            remoteList.focusList();
            remoteList.selectRows(doomed.map(name => remoteList.model.rowNamed(name)), ItemSelectionModel.ClearAndSelect);
            remoteList.model.trimmed.connect(record);
            const started = Date.now();
            remove();
            compare(names(remoteList.selected), doomed, "all stay selected as the work starts");
            tryVerify(() => steps.length === 1, 20000);
            verify(steps[0].busy && steps[0].selected.length > 0, "folders leave while others are still being deleted");
            console.log("first step after", Date.now() - started, "ms:", steps[0].selected.length, "left");

            // Another tab works meanwhile, and this one shows what is left on return.
            const first = app.currentTab;
            keyClick(Qt.Key_T, Qt.ControlModifier);
            verify(app.currentTab !== first);
            verify(!app.canClose(first), "a tab that is deleting cannot be closed");
            app.activate(first);
            tryVerify(() => remoteList.selected.length > 0);
            verify(cancel.enabled);
            mouseClick(cancel);
            compare(browser.status, "Stopping…");
            tryVerify(() => !browser.busy, 20000);
            verify(browser.status.startsWith("Stopped · Deleted "), browser.status);
            const left = doomed.filter(name => files.exists(folder + "/" + name));
            verify(left.length > 0);
            compare(names(remoteList.orderedEntries()), ["..", ...left, "kept.txt"], "the list matches the server");
            tryVerify(() => remoteList.selected.length === left.length);
            compare(files.entries(folder + "/d9/inner").length, 8000, "the last folder is untouched");
            for (const step of steps)
                compare(step.listed, ["..", ...step.selected, "kept.txt"], "what is listed is still selected");

            // Again, to the end.
            steps.length = 0;
            remoteList.focusList();
            remove();
            tryVerify(() => !browser.busy, 60000);
            remoteList.model.trimmed.disconnect(record);
            console.log("to the end after", steps.length, "steps:", browser.status);
            verify(/^Deleted \d+ entries$/.test(browser.status), browser.status);
            compare(files.entries(folder), ["kept.txt"]);
            compare(files.read(folder + "/kept.txt"), "kept");
            compare(names(remoteList.orderedEntries()), ["..", "kept.txt"]);
            verify(!cancel.enabled);
            app.closeSession(app.sessions.find(tab => tab !== first));
        }

        // Remote search, from the menu to a result's folder and to downloads. It runs over SFTP
        // alone, or with the server's find if the fixture was started --with-shell.
        function test_3_remoteSearch() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const browser = app.browser;
            const folder = root.scratch + "/remote/search";
            const local = root.scratch + "/local/found";
            verify(files.makeDirectory(local));
            for (const name of ["a/deep", "b", ".hidden", "Report folder"]) verify(files.makeDirectory(folder + "/" + name));
            for (const name of ["a/deep/report.txt", "b/report.txt", "b/other.txt", ".hidden/report.txt", "REPORT 10.md", "report note.md"])
                verify(files.write(folder + "/" + name, name));
            verify(files.symlink("../b", folder + "/a/report link"));
            browser.navigate(folder);
            app.local.navigate(local);
            tryVerify(() => browser.remotePath === folder && !browser.busy && app.local.path === local && !app.local.busy, 20000);

            // The results have the size set for the list, which zooming in either one changes.
            remoteList.zoomLevel = 4;
            remoteList.focusList();
            keyClick(Qt.Key_F3);
            const pane = app.currentTab.searchPane;
            verify(pane);
            compare(pane.zoomLevel, 4);
            mouseWheel(findChild(pane, "searchResults"), 50, 50, 0, 120, Qt.NoButton, Qt.ControlModifier);
            compare(pane.zoomLevel, 5);
            compare(remoteList.zoomLevel, 5);
            remoteList.zoomLevel = 0;
            compare(pane.zoomLevel, 0);
            const search = pane.search;
            const part = name => findChild(pane, name);
            const names = () => Array.from({ length: search.count }, (_, row) => search.entry(row).name);
            const folders = () => Array.from({ length: search.count }, (_, row) => search.entry(row).folder.slice(folder.length));
            const status = () => part("searchStatus").text;
            const find = name => {
                part("searchName").text = name;
                mouseClick(part("searchStart"));
                tryVerify(() => !search.running && search.ending, 20000);
            };
            // It takes the place of the tree and the list.
            const settled = () => {
                tryVerify(() => pane.height > 200 && pane.width === pane.parent.width);
                verify(waitForPolish(pane.Window.window, 5000));
            };
            verify(pane.expanded && pane.visible && !remoteList.visible);
            settled();
            compare(part("searchFolder").text, folder);
            verify(part("searchName").activeFocus && !part("searchStart").enabled);
            type("REPORT");
            keyClick(Qt.Key_Return);
            tryVerify(() => !search.running && search.ending === "complete", 20000);
            compare(names(), ["REPORT 10.md", "Report folder", "report link", "report note.md", "report.txt", "report.txt"]);
            compare(folders(), ["", "", "/a", "", "/a/deep", "/b"]);
            compare(status(), "6 entries found in " + folder);
            // The log tells how it searched.
            const shell = files.env("SFTP_FIXTURE_SHELL") !== "";
            tryVerify(() => browser.messageLog.includes(shell ? "&& find . " : "Searching folder by folder over SFTP"));
            verify(!browser.messageLog.includes(shell ? "Searching folder by folder over SFTP" : "&& find . "));
            tryVerify(() => browser.messageLog.includes("Search found 6 entries"));

            // The options, and sorting.
            search.sortColumn = 2;
            compare(names()[5], "report.txt");
            compare(search.entry(5).folder, folder + "/a/deep");
            search.descending = true;
            compare(search.entry(0).folder, folder + "/a/deep");
            search.descending = false;
            search.sortColumn = 0;
            find("REPORT ?0*");
            compare(names(), ["REPORT 10.md"]);
            compare(status(), "1 entry found in " + folder);
            part("searchKinds").currentIndex = 2;
            find("report");
            compare(names(), ["Report folder"]);
            part("searchKinds").currentIndex = 1;
            mouseClick(part("searchHidden"));
            find("*.txt");
            compare(folders(), ["/b", "/.hidden", "/a/deep", "/b"]);
            mouseClick(part("searchHidden"));
            find("nothing like this");
            compare(search.count, 0);
            verify(pane.searchFocused, "ready for another name");
            part("searchFolder").text = "no such folder";
            find("report");
            compare(search.ending, "failed");
            verify(status().includes("No such file"), status());
            part("searchFolder").text = "";
            part("searchKinds").currentIndex = 0;
            find("report");
            compare(search.count, 6);

            // Rows are selected with the mouse or the keyboard.
            const table = part("searchResults");
            const cell = row => { table.forceLayout(); return table.itemAtCell(Qt.point(0, row)); };
            const chosen = () => pane.selected.map(entry => entry.name).join(", ");
            tryVerify(() => cell(5));
            mouseClick(cell(0), 40, 5);
            compare(chosen(), "REPORT 10.md");
            keyClick(Qt.Key_Down);
            compare(chosen(), "Report folder");
            keyClick(Qt.Key_Down, Qt.ShiftModifier);
            compare(chosen(), "Report folder, report link");
            keyClick(Qt.Key_C, Qt.ControlModifier);
            clipboard.clear();
            clipboard.paste();
            compare(clipboard.text, folder + "/Report folder\n" + folder + "/a/report link");
            keyClick(Qt.Key_End);
            keyClick(Qt.Key_Home, Qt.ShiftModifier);
            compare(pane.selected.length, 6);
            const menu = part("searchMenu");
            const download = () => {
                mouseClick(cell(5), 40, 5, Qt.RightButton);
                tryVerify(() => menu.opened);
                return menu.itemAt(1);
            };
            compare(download().text, "Download");
            verify(!menu.itemAt(1).enabled, "links are not downloaded");
            keyClick(Qt.Key_Escape);
            tryVerify(() => !menu.visible);
            compare(pane.selected.length, 6);

            // Files with the same name do not end up in each other's place.
            mouseClick(cell(4), 40, 5);
            mouseClick(cell(5), 40, 5, Qt.LeftButton, Qt.ControlModifier);
            mouseClick(cell(1), 40, 5, Qt.LeftButton, Qt.ControlModifier);
            verify(download().enabled);
            mouseClick(menu.itemAt(1));
            compare(status(), "Download to: " + local);
            tryVerify(() => files.entries(local).length === 3, 20000);
            tryVerify(() => files.read(local + "/report.txt") === "a/deep/report.txt"
                      && files.read(local + "/report (1).txt") === "b/report.txt", 20000);
            verify(files.exists(local + "/Report folder"));

            // To a result's folder, where it is selected. A line below the list leads back.
            const back = part("searchBack");
            for (const [row, place] of [[5, folder + "/b"], [4, folder + "/a/deep"], [5, folder + "/b"], [0, folder], [0, folder]]) {
                const name = search.entry(row).name;
                mouseDoubleClickSequence(cell(row), 40, 5);
                tryVerify(() => browser.remotePath === place && !browser.busy, 20000);
                tryVerify(() => remoteList.selected.length === 1 && remoteList.selected[0].name === name, 5000, name);
                compare(app.currentTab.wantedEntry, "");
                verify(!pane.expanded && remoteList.visible && remoteList.listFocused);
                tryVerify(() => back.visible && pane.height > 0 && pane.height < 60);
                mouseClick(back);
                verify(pane.expanded && pane.searchFocused && !remoteList.visible);
                compare(part("searchFolder").text, folder, "still the folder searched");
                compare(search.count, 6);
                settled();
            }

            // Opening a folder in another way shows it as well. F3 returns to the results.
            keyClick(Qt.Key_Down);
            verify(!pane.searchFocused);
            browser.navigate(folder + "/b");
            tryVerify(() => browser.remotePath === folder + "/b" && !browser.busy, 20000);
            verify(!pane.expanded && remoteList.visible && remoteList.listFocused);
            keyClick(Qt.Key_F3);
            verify(pane.expanded && search.count === 6);
            // The arrow gives way to the list again.
            settled();
            mouseClick(part("searchShrink"));
            verify(!pane.expanded && pane.visible && search.count === 6 && remoteList.listFocused);

            // The arrow in Quick Search starts over in this folder, with the name typed there.
            keyClick(Qt.Key_F, Qt.ControlModifier);
            type("other");
            const arrow = findChild(remoteList, "quickSearchExpand");
            tryVerify(() => arrow.visible && arrow.width > 0);
            waitForRendering(remoteList);
            mouseClick(arrow);
            verify(pane.expanded && pane.searchFocused && !remoteList.filtered);
            compare(search.count, 0);
            compare(part("searchName").text, "other");
            compare(part("searchFolder").text, folder + "/b");
            settled();
            // Before a search, it only takes the name back, and follows the folder shown.
            mouseClick(part("searchShrink"));
            verify(!pane.active && !pane.visible && remoteList.searchFocused);
            compare(remoteList.filterText, "other");
            keyClick(Qt.Key_F3);
            compare(part("searchName").text, "other");
            settled();
            browser.navigate(folder);
            tryVerify(() => browser.remotePath === folder && !browser.busy, 20000);
            verify(pane.expanded);
            compare(part("searchFolder").text, folder);

            // Ctrl+F moves to the name, and closes the search from there, as in Quick Search.
            find("report");
            compare(search.count, 6);
            keyClick(Qt.Key_F6);
            verify(localList.listFocused);
            keyClick(Qt.Key_F6);
            verify(pane.activeFocus && !pane.searchFocused);
            compare(chosen(), "REPORT 10.md");
            keyClick(Qt.Key_F, Qt.ControlModifier);
            verify(pane.searchFocused);
            keyClick(Qt.Key_F, Qt.ControlModifier);
            verify(!pane.active && remoteList.visible && remoteList.listFocused);
            compare(search.count, 0);

            // Results stay readable without the connection, but another site's cannot be used.
            keyClick(Qt.Key_F3);
            compare(part("searchName").text, "");
            settled();
            find("report");
            verify(pane.sameSite);
            browser.disconnect();
            verify(!pane.sameSite && !pane.canSearch && search.count === 6);
            browser.reconnect();
            tryVerify(() => browser.connected && !browser.busy, 20000);
            verify(pane.sameSite);
            app.requestActivate();
            if (!pane.expanded) mouseClick(back);
            keyClick(Qt.Key_Escape);
            verify(!pane.active && remoteList.visible);
            app.local.navigate(root.scratch + "/local");
            tryVerify(() => !app.local.busy);
        }

        // Going back to a folder shows it at once as it was, and then what changed since.
        function test_3_remoteVisited() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const browser = app.browser;
            const list = remoteList;
            const base = root.scratch + "/remote/visited";
            const first = base + "/first", second = base + "/second";
            for (const path of [first, second]) verify(files.makeDirectory(path) && files.fill(path, 0, 120));
            const names = () => list.orderedEntries().map(entry => entry.name);
            const settle = path => tryVerify(() => browser.remotePath === path && !browser.busy && !list.sorting, 20000);
            const open = path => { browser.navigate(path); settle(path); };
            // Earlier transfers can still have a refresh of the folder waiting.
            tryVerify(() => !app.currentTab.refreshRemote.running && !browser.busy, 20000);
            open(base);
            open(first);
            const listed = names();
            open(second);

            // Nothing changed: the rows are there at once and are never replaced. Until the
            // server has answered they can be looked at, but not acted on.
            browser.navigate(first);
            compare(browser.remotePath, first);
            compare(names(), listed);
            verify(browser.busy && browser.checking && !list.canEdit && !app.canTransfer);
            const revision = browser.revision;
            settle(first);
            verify(!browser.checking && list.canEdit);
            compare(browser.revision, revision);

            // Changed meanwhile: what is selected and in view stays where it is.
            open(second);
            for (const name of ["a0", "a1", "a2"]) verify(files.makeDirectory(first + "/" + name));
            browser.navigate(first);
            compare(names(), listed);
            const chosen = names()[60];
            list.restoreSelection([list.model.entry(60).entryId]);
            const table = list.tableView;
            table.forceLayout();
            table.positionViewAtRow(55, TableView.AlignTop, 3);
            table.forceLayout();
            const top = () => {
                const cell = table.itemAtCell(Qt.point(table.leftColumn, table.topRow));
                return list.model.entry(table.topRow).name + " " + (cell ? cell.y - table.contentY : "");
            };
            const inView = top();
            verify(table.topRow > 50);
            settle(first);
            compare(names().slice(0, 5), ["..", "a0", "a1", "a2", "d0"]);
            tryVerify(() => list.selected.length === 1 && list.selected[0].name === chosen);
            compare(top(), inView, "the rows in view stay");
            wait(300);
            compare(top(), inView, "and do not slide");

            // ".." and quick steps back do not wait for the server either.
            browser.navigate("..");
            compare(browser.remotePath, base);
            app.currentTab.remoteVisits.move(Qt.BackButton);
            compare(browser.remotePath, first);
            app.currentTab.remoteVisits.move(Qt.ForwardButton);
            compare(browser.remotePath, base);
            settle(base);

            // A folder that cannot be opened from a remembered one leaves the user there.
            browser.navigate(second);
            verify(browser.checking);
            browser.navigate("missing");
            tryVerify(() => browser.messageLog.includes("/second/missing"), 20000);
            settle(second);

            // A folder that is gone leads back to the last one that was listed.
            verify(files.remove(first));
            browser.navigate(first);
            compare(browser.remotePath, first);
            settle(second);
            verify(browser.status.startsWith("Error"));
            compare(names().length, 121);

            // Cancelling does too.
            browser.navigate(base);
            verify(browser.checking);
            browser.cancel();
            compare(browser.remotePath, second);
            verify(!browser.busy && !browser.checking);

            open(root.scratch + "/remote");
        }

        // A folder shows up in the list it is transferred to, without a manual refresh.
        function test_3_remoteTransfers() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const browser = app.browser;
            const folder = root.scratch + "/remote/transfers";
            const local = root.scratch + "/local/transfers";
            const source = root.scratch + "/source/album";
            const entry = (list, name) => {
                for (let row = 0; row < list.model.count; ++row)
                    if (list.model.entry(row).name === name) return list.model.entry(row).entryId;
                return "";
            };
            for (const path of [folder, local, source + "/disc/scans"]) verify(files.makeDirectory(path));
            for (const name of ["cover.txt", "disc/one.txt", "disc/scans/back.txt"])
                verify(files.write(source + "/" + name, name));
            browser.navigate(folder);
            app.local.navigate(local);
            tryVerify(() => browser.remotePath === folder && !browser.busy && app.local.path === local && !app.local.busy, 20000);

            remoteList.droppedEntries([source], "external", "");
            tryVerify(() => files.exists(folder + "/album/disc/scans/back.txt"), 20000);
            tryVerify(() => entry(remoteList, "album") !== "", 5000, "the uploaded folder is listed");
            tryVerify(() => !browser.busy);

            remoteList.transferEntries([entry(remoteList, "album")], true);
            tryVerify(() => files.exists(local + "/album/disc/scans/back.txt"), 20000);
            tryVerify(() => entry(localList, "album") !== "", 5000, "the downloaded folder is listed");

            // The open folder is inside the uploaded one, and only its subfolders get files.
            browser.navigate(folder + "/album");
            tryVerify(() => browser.remotePath === folder + "/album" && !browser.busy, 20000);
            const more = root.scratch + "/more/album";
            verify(files.makeDirectory(more + "/bonus/live"));
            verify(files.write(more + "/bonus/live/two.txt", "two"));
            remoteList.droppedEntries([more], "external", "..");
            tryVerify(() => files.exists(folder + "/album/bonus/live/two.txt"), 20000);
            tryVerify(() => entry(remoteList, "bonus") !== "", 5000, "a new subfolder is listed");

            app.local.navigate(root.scratch + "/local");
            tryVerify(() => !browser.busy && !app.local.busy);
        }

        // A transfer goes on by itself after its connection was cut.
        function test_3_remoteTransfersResume() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const browser = app.browser;
            let view = findChild(app.contentItem, "transferList");
            while (!view.bridge) view = view.parent;
            const queue = view.bridge;
            const settled = () => browser.connected && !browser.busy;
            const folder = root.scratch + "/remote/lost";
            const source = root.scratch + "/source/big";
            verify(files.makeDirectory(folder) && files.makeDirectory(root.scratch + "/source"));
            // Numbered lines, so that a gap or a repeated part shows.
            const lines = Array.from({ length: 6 * 128 * 1024 }, (_, line) => String(line).padStart(7, "0") + "\n");
            verify(files.write(source, lines.join("")));
            browser.navigate(folder);
            tryVerify(() => browser.remotePath === folder && settled(), 20000);
            const parts = () => files.entries(folder).filter(name => name.includes(".part")).length;
            const bytes = row => Number(queue.progressRows[row.id]?.bytes ?? row.bytes);

            verify(queue.apply_transfer_options(true, 1024, 1024, 0, "_", false));
            tryVerify(() => !queue.queueSaving && queue.speedLimits);
            browser.clear_message_log();
            remoteList.droppedEntries([source], "external", "");
            tryVerify(() => queue.transferRows.some(row => row.category === "queued" && bytes(row) > 2.5 * 1024 * 1024), 20000);
            compare(parts(), 1);
            verify(files.cutConnections(root.fixture) > 0);
            tryVerify(() => browser.reconnectDelay > 0, 5000, "the loss is noticed");
            compare(queue.transferRows.filter(row => row.category === "failed").length, 0);
            verify(!queue.transfersRunning);
            verify(browser.messageLog.includes("Warning:  Connection lost. Reconnecting in 5 seconds"), browser.messageLog);
            verify(browser.messageLog.includes(`Warning:  The upload of "${source}" was interrupted`), browser.messageLog);

            tryVerify(() => queue.transfersRunning, 15000, "the transfer goes on");
            compare(browser.reconnectDelay, 0);
            // It had more than 2 MiB, and none of them are sent again.
            tryVerify(() => bytes(queue.transferRows.find(row => row.category === "queued") ?? {}) > 2 * 1024 * 1024, 1500, "from where it was");
            tryVerify(() => files.exists(folder + "/big") && !queue.transfersRunning, 20000);
            verify(files.read(folder + "/big") === files.read(source), "the same content");
            compare(parts(), 0);
            tryVerify(settled);
            compare(browser.remotePath, folder, "the tab is back in its folder");
            verify(!browser.messageLog.includes("Error:"), browser.messageLog);

            // Once nothing waits for the connection any more, it is not restored.
            verify(files.remove(folder + "/big"));
            remoteList.droppedEntries([source], "external", "");
            tryVerify(() => queue.transfersRunning, 20000);
            verify(files.cutConnections(root.fixture) > 0);
            tryVerify(() => browser.reconnectDelay > 0, 5000);
            const lost = queue.transferRows.find(row => row.category === "queued");
            queue.cancel_transfer(lost.id);
            tryVerify(() => !browser.connected && browser.reconnectDelay === 0, 10000);
            verify(!browser.busy);

            verify(queue.apply_transfer_options(false, 1000, 100, 0, "_", false));
            tryVerify(() => !queue.queueSaving);
            browser.reconnect();
            tryVerify(settled, 20000);
        }

        // The rows of running transfers change more often than the lists. A file that is done
        // keeps its row until the lists change, instead of showing up as waiting again.
        function test_3_remoteTransfersUpdate() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const browser = app.browser;
            let view = findChild(app.contentItem, "transferList");
            while (!view.bridge) view = view.parent;
            const queue = view.bridge;
            const folder = root.scratch + "/remote/updates";
            const source = root.scratch + "/source/updates";
            verify(files.makeDirectory(folder) && files.makeDirectory(source));
            const names = Array.from({ length: 60 }, (_, i) => source + "/small" + i);
            for (const name of names) verify(files.write(name, name));
            verify(files.makeFile(source + "/big", 3 * 1024 * 1024));
            browser.navigate(folder);
            tryVerify(() => browser.remotePath === folder && !browser.busy, 20000);
            verify(queue.apply_transfer_options(true, 1024, 1024, 0, "_", false));
            tryVerify(() => !queue.queueSaving && queue.speedLimits);

            const seen = { updates: 0, lists: 0, lost: 0, kept: 0, speeds: 0 };
            let shown = [], missing = false;
            const updated = () => {
                const rows = queue.progressRows;
                const now = Object.keys(rows);
                if (missing) ++seen.lost;
                missing = shown.some(id => !now.includes(id));
                shown = now;
                ++seen.updates;
                if (now.length > queue.transferLimit) ++seen.kept;
                seen.speeds = Math.max(seen.speeds, now.filter(id => rows[id].speed).length);
            };
            const listed = () => { missing = false; ++seen.lists; };
            queue.progressRowsChanged.connect(updated);
            queue.queuedTransfersChanged.connect(listed);
            remoteList.droppedEntries([source + "/big"].concat(names), "external", "");
            tryVerify(() => files.exists(folder + "/big") && files.entries(folder).length === 61 && !queue.transfersRunning, 30000);
            queue.progressRowsChanged.disconnect(updated);
            queue.queuedTransfersChanged.disconnect(listed);
            compare(seen.lost, 0, JSON.stringify(seen));
            verify(seen.kept > 0 && seen.speeds > 0 && seen.speeds <= queue.transferLimit, JSON.stringify(seen));
            verify(seen.updates > seen.lists, JSON.stringify(seen));
            compare(queue.transferRows.filter(row => row.category === "queued").length, 0);

            verify(queue.apply_transfer_options(false, 1000, 100, 0, "_", false));
            tryVerify(() => !queue.queueSaving);
        }

        // Logging in to a server also logs in the tabs restored for it, but not other tabs.
        function test_3_restoredTabs() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const settings = findChild(app, "desktopSettings");
            const trusted = app.trustDirectory;
            const site = (name, user) => app.browser.save_site("", "", [name, "127.0.0.1", user, root.port, "", root.scratch + "/remote", ""],
                                                               "file://" + root.fixture + "/client_key", 1, 0);
            const same = site("Same", files.env("USER"));
            const other = site("Other", "someone-else");
            verify(same && other);
            const restore = () => {
                app.browser.disconnect();
                while (app.sessions.length > 1) app.closeSession(app.sessions[1]);
                settings.tabs = JSON.stringify([same, same, other].map((id, i) => ({ site: id, local: root.scratch + "/local", active: i === 0 })));
                app.restoreDesktop();
                tryVerify(() => app.tabsReady && app.sessions.length === 3);
                verify(app.sessions.every(tab => !tab.net.connected && !tab.net.busy));
            };

            restore();
            let [first, second, third] = app.sessions;
            verify(first.net.connect_site(same, app.trustDirectory));
            tryVerify(() => second.net.connected && !second.net.busy, 20000);
            compare(second.net.remotePath, root.scratch + "/remote");
            compare(app.currentTab, first);
            verify(!third.net.connected && !third.net.busy && third.waiting);

            // A tab disconnected by hand stays that way.
            second.net.disconnect();
            first.net.reconnect();
            tryVerify(() => first.net.connected && !first.net.busy, 20000);
            wait(100);
            verify(!second.net.connected && !second.net.busy);

            // A login that needs an answer opens no dialog from the background.
            app.trustDirectory = root.scratch + "/trust-once";
            restore();
            [first, second, third] = app.sessions;
            verify(first.net.connect_site(same, app.trustDirectory));
            tryVerify(() => first.net.hostPrompt.length > 0, 20000);
            first.net.accept_host(true, false);
            tryVerify(() => second.net.messageLog.includes("Not logged in automatically"), 20000);
            verify(first.net.connected && !second.net.connected && !second.net.busy && !second.net.hostPrompt);

            app.trustDirectory = trusted;
            while (app.sessions.length > 1) app.closeSession(app.sessions[1]);
            tryVerify(() => first.net.connected && !first.net.busy, 20000);
        }

        // At startup, tabs log in behind the one in front. Only a question brings one to the front.
        function test_3_restoredTabsLogIn() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const settings = findChild(app, "desktopSettings");
            const dialog = findChild(app, "hostDialog");
            const trusted = app.trustDirectory;
            const site = (name, host) => app.browser.save_site("", "", [name, host, files.env("USER"), root.port, "", root.scratch + "/remote", ""],
                                                               "file://" + root.fixture + "/client_key", 1, 0);
            const one = site("One", "127.0.0.1");
            const two = site("Two", "localhost");
            verify(one && two);
            let front = [];
            const changed = () => front.push(app.sessions.indexOf(app.currentTab));
            const start = (ids, active) => {
                while (app.sessions.length > 1) app.closeSession(app.sessions[1]);
                app.browser.disconnect();
                tryVerify(() => !app.browser.connected && !app.browser.busy && !app.local.busy);
                settings.tabs = JSON.stringify(ids.map((id, i) => ({ site: id, local: root.scratch + "/local", active: i === active })));
                app.restoreDesktop();
                compare(app.sessions.indexOf(app.currentTab), active);
                verify(app.tabsReady);
                front = [];
            };
            const connected = () => app.sessions.every(tab => tab.net.connected && !tab.net.busy);
            const names = () => app.sessions.map(tab => tab.label);
            settings.autoConnect = true;
            app.currentTabChanged.connect(changed);

            // The first server is known. Accepting the key of the second one counts for both its tabs.
            start([one, two, two, one], 0);
            const expected = names();
            compare(expected[0], files.env("USER") + "@127.0.0.1:" + root.port);
            tryCompare(dialog, "opened", true, 20000);
            compare(front, [1]);
            app.browser.accept_host(true, true);
            tryVerify(connected, 20000);
            tryVerify(() => app.sessions.indexOf(app.currentTab) === 0);
            compare(front, [1, 0]);
            verify(!dialog.visible);
            compare(names(), expected);

            // Nothing to ask: the tab in front stays there.
            start([one, two, two, one], 2);
            tryVerify(connected, 20000);
            wait(100);
            compare(front, []);
            compare(names(), expected);

            // The tab in front asks first. Without saving the key, each tab asks for itself.
            app.trustDirectory = root.scratch + "/trust-startup";
            start([two, one, two], 1);
            for (const [index, shown] of [[1, []], [0, [0]], [2, [0, 2]]]) {
                tryVerify(() => dialog.opened && app.sessions.indexOf(app.currentTab) === index, 20000);
                compare(front, shown);
                app.browser.accept_host(true, false);
                tryCompare(dialog, "visible", false);
            }
            tryVerify(connected, 20000);
            tryVerify(() => app.sessions.indexOf(app.currentTab) === 1);
            compare(front, [0, 2, 1]);

            app.currentTabChanged.disconnect(changed);
            app.trustDirectory = trusted;
            settings.autoConnect = false;
            start([one], 0);
            app.browser.connect_site(one, trusted);
            tryVerify(connected, 20000);
        }

        // Quitting with several tabs asks once what the next start should do with them.
        function test_3_startupQuestion() {
            const settings = findChild(app, "desktopSettings");
            const dialog = findChild(app, "startupDialog");
            const newTab = () => {
                app.showNormal();
                app.requestActivate();
                tryCompare(app, "active", true);
                tryVerify(() => app.tabsReady);
                if (app.sessions.length < 2) keyClick(Qt.Key_T, Qt.ControlModifier);
                compare(app.sessions.length, 2);
                tryVerify(() => app.tabsReady && !app.local.busy);
            };
            const reset = () => {
                settings.restoreSite = true;
                settings.autoConnect = false;
                settings.startupAsked = false;
            };
            const ask = () => {
                app.close();
                tryCompare(dialog, "opened", true);
                verify(app.visible);
            };
            reset();
            newTab();

            // Cancel keeps the app open, and the question for next time.
            ask();
            dialog.reject();
            tryCompare(dialog, "visible", false);
            verify(app.visible && !settings.startupAsked);

            for (const [choice, restore, connect] of [["reopenTabs", true, false], ["reopenAndConnect", true, true], ["startFresh", false, false]]) {
                reset();
                newTab();
                ask();
                verify(findChild(dialog.contentItem, "reopenTabs").checked);
                mouseClick(findChild(dialog.contentItem, choice));
                dialog.accept();
                tryCompare(app, "visible", false);
                compare([settings.restoreSite, settings.autoConnect, settings.startupAsked], [restore, connect, true]);
                compare(settings.tabs.length > 0, restore);
            }

            // Answered: never again, whatever the choice was.
            settings.restoreSite = true;
            newTab();
            app.close();
            tryCompare(app, "visible", false);
            verify(!dialog.visible);

            // The finished queue quits without waiting for an answer.
            reset();
            newTab();
            app.quit(true);
            tryCompare(app, "visible", false);
            verify(!settings.startupAsked);

            // Neither does Ctrl+C in a terminal, which still saves the tabs.
            settings.tabs = "";
            newTab();
            app.terminate();
            tryCompare(app, "visible", false);
            compare(JSON.parse(settings.tabs).length, 2);
            verify(!settings.startupAsked);
            app.exiting = false;

            app.showNormal();
            app.requestActivate();
            tryCompare(app, "active", true);
            app.closeSession(app.sessions[1]);
            compare(app.sessions.length, 1);
        }

        // Editing a remote file, through every question, up to quitting with unsent changes.
        function test_4_editing() {
            if (!root.fixture || !root.port) skip("set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh");
            const browser = app.browser;
            const folder = root.scratch + "/remote";
            const remote = folder + "/notes.txt";
            const entry = name => {
                for (let row = 0; row < remoteList.model.count; ++row)
                    if (remoteList.model.entry(row).name === name) return remoteList.model.entry(row).entryId;
                return "";
            };
            // The "editor" only notes which file it was given.
            const script = root.scratch + "/editor.sh";
            verify(files.write(script, "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '" + root.scratch + "/opened'\n"));
            verify(files.makeExecutable(script));
            const opened = () => files.read(root.scratch + "/opened").split("\n").filter(line => line);
            const settings = findChild(app, "desktopSettings");
            settings.editorMode = 2;
            settings.customEditor = '"' + script + '"';
            settings.useAssociations = false;
            settings.watchEdits = true;

            verify(files.write(remote, "first"));
            browser.navigate(folder);
            tryVerify(() => browser.remotePath === folder && !browser.busy && entry("notes.txt") !== "", 20000);
            app.editRemote([entry("notes.txt")]);
            tryVerify(() => opened().length === 1, 20000);
            const local = opened()[0];
            compare(files.read(local), "first");

            // Yes uploads.
            const changed = findChild(app, "editChangedDialog");
            verify(files.write(local, "second"));
            tryCompare(changed, "opened", true);
            compare(changed.entry.remote, remote);
            mouseClick(findChild(changed.footer, "confirmUpload"));
            tryVerify(() => files.read(remote) === "second", 20000);
            tryVerify(() => !browser.busy && entry("notes.txt") !== "");

            // Opening it again asks, and reopening keeps the same copy.
            const already = findChild(app, "alreadyEditingDialog");
            const ask = choice => {
                tryVerify(() => {
                    if (!already.visible && !browser.busy) app.editRemote([entry("notes.txt")]);
                    return already.opened && already.entry.canDiscard;
                }, 10000);
                mouseClick(findChild(already.contentItem, choice));
                mouseClick(already.footer.standardButton(Controls.Dialog.Ok));
            };
            ask("reopenLocal");
            tryVerify(() => opened().length === 2, 10000);
            compare(opened()[1], local);
            tryCompare(already, "visible", false);

            // Editing it anew replaces the copy.
            ask("editAnew");
            tryVerify(() => opened().length === 3, 20000);
            const fresh = opened()[2];
            verify(fresh !== local && !files.exists(local));
            compare(files.read(fresh), "second");

            // Deleted from the server while the question is open: the question goes too.
            verify(files.write(fresh, "third"));
            tryCompare(changed, "opened", true);
            verify(files.remove(remote));
            browser.refresh();
            tryCompare(changed, "visible", false);
            verify(browser.messageLog.includes("notes.txt is no longer on the server"));
            verify(!files.exists(remote));

            // Quitting with unsent changes asks nothing.
            verify(files.write(remote, "back"));
            browser.refresh();
            tryVerify(() => !browser.busy && entry("notes.txt") !== "");
            app.editRemote([entry("notes.txt")]);
            tryVerify(() => opened().length === 4, 20000);
            verify(files.write(opened()[3], "unsent"));
            tryCompare(changed, "opened", true);
            app.close();
            tryCompare(app, "visible", false);
            compare(files.read(remote), "back");
        }
    }
}
