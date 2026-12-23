import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

// The path above each file list: editing, Tab completion, breadcrumbs and the context menu.
Item {
    id: root
    width: 700
    height: 420

    TestFiles { id: files }

    // Answers only when a test says so, like a slow server.
    component Server: QtObject {
        property var requests: []
        signal pathCompleted(int request, string common, var matches)
        function complete_path(request, text) { requests = requests.concat([{ request: request, text: text }]); }
    }
    Server { id: server }
    Server { id: otherServer }
    LocalBrowser { id: disk }
    SignalSpy { id: diskReplies; target: disk; signalName: "pathCompleted" }
    FolderHistory { id: visits; browser: QtObject { property bool busy: false } }

    FolderPane {
        id: pane
        width: 700
        height: 200
        history: visits
        RowLayout {
            Layout.fillWidth: true
            Controls.Button { id: before; text: "Before" }
            PathBar {
                id: bar
                Layout.fillWidth: true
                browser: server
                path: "/mnt/user"
                history: ["/mnt/user", "/srv"]
                name: "Remote path"
                onLeave: list.forceActiveFocus()
            }
            Controls.TextField { id: after }
        }
        Item { id: list; Layout.fillWidth: true; Layout.fillHeight: true }
    }

    SignalSpy { id: navigated; target: bar; signalName: "navigate" }
    SignalSpy { id: copied; target: bar; signalName: "copyPath" }
    SignalSpy { id: toggled; target: bar; signalName: "breadcrumbsToggled" }
    SignalSpy { id: pressed; target: pane; signalName: "pressed" }

    TestCase {
        name: "PathBar"
        when: windowShown

        readonly property var field: bar.field

        function init() {
            before.forceActiveFocus();
            bar.browser = server;
            bar.path = "/mnt/user";
            bar.breadcrumbs = false;
            bar.busy = false;
            bar.readOnly = false;
            bar.width = Qt.binding(() => 500);
            pane.width = 700;
            bar.restore();
            server.requests = [];
            otherServer.requests = [];
            for (const spy of [navigated, copied, toggled, pressed, diskReplies]) spy.clear();
        }

        function type(text) {
            for (const letter of text) keyClick(letter);
        }
        function crumbs() {
            const found = [];
            function walk(item) {
                if (item.objectName === "crumb" && item.visible) found.push(item);
                for (const child of item.children) walk(child);
            }
            walk(findChild(bar, "breadcrumbs"));
            return found;
        }
        function crumbNames() { return crumbs().map(crumb => crumb.text); }

        function test_editSelectsThePath() {
            bar.edit();
            verify(field.activeFocus);
            compare(field.selectedText, "/mnt/user");
            type("/srv");
            keyClick(Qt.Key_Return);
            compare(navigated.count, 1);
            compare(navigated.signalArguments[0][0], "/srv");
        }

        function test_escapeRestoresThePath() {
            bar.edit();
            type("/other");
            compare(field.text, "/other");
            keyClick(Qt.Key_Escape);
            compare(field.text, "/mnt/user");
            verify(field.activeFocus);
            compare(navigated.count, 0);
        }

        function test_refreshKeepsTypedText() {
            bar.edit();
            type("/ot");
            bar.busy = true;
            bar.busy = false;
            compare(field.text, "/ot");
            // A folder that could not be opened gives the current path back.
            keyClick(Qt.Key_Return);
            bar.busy = true;
            bar.busy = false;
            compare(field.text, "/mnt/user");
        }

        function test_tabMovesFocusWithNothingToComplete() {
            bar.edit();
            keyClick(Qt.Key_Tab);
            verify(!field.activeFocus, "an unchanged path");
            compare(server.requests.length, 0);

            bar.edit();
            keyClick(Qt.Key_Backtab, Qt.ShiftModifier);
            verify(before.activeFocus);

            bar.edit();
            type("/mnt/x");
            keyClick(Qt.Key_Tab);
            verify(field.activeFocus, "waits for the answer");
            keyClick(Qt.Key_Tab);
            compare(server.requests.length, 1, "Tab again does not ask or leave");
            server.pathCompleted(server.requests[0].request, "", []);
            verify(!field.activeFocus, "no match");
            compare(field.text, "/mnt/x");
        }

        function test_completesInTheField() {
            bar.edit();
            type("/mnt/mo");
            keyClick(Qt.Key_Tab);
            compare(server.requests[0].text, "/mnt/mo");
            server.pathCompleted(server.requests[0].request, "/mnt/movie", ["/mnt/movie-posters", "/mnt/movies"]);
            compare(field.text, "/mnt/movie");
            compare(field.cursorPosition, field.length);

            // Nothing more in common: Tab and Shift+Tab step through the matches.
            keyClick(Qt.Key_Tab);
            server.pathCompleted(server.requests[1].request, "/mnt/movie", ["/mnt/movie-posters", "/mnt/movies"]);
            compare(field.text, "/mnt/movie-posters");
            keyClick(Qt.Key_Tab);
            compare(field.text, "/mnt/movies");
            keyClick(Qt.Key_Tab);
            compare(field.text, "/mnt/movie-posters");
            keyClick(Qt.Key_Backtab, Qt.ShiftModifier);
            compare(field.text, "/mnt/movies");
            compare(server.requests.length, 2);

            // Typing goes on from there with a new lookup, and one match gets its slash.
            type("/n");
            keyClick(Qt.Key_Tab);
            compare(server.requests[2].text, "/mnt/movies/n");
            server.pathCompleted(server.requests[2].request, "/mnt/movies/new", ["/mnt/movies/new"]);
            compare(field.text, "/mnt/movies/new/");
            compare(navigated.count, 0);
        }

        function test_stepsPastAFolderAlreadyTyped() {
            bar.edit();
            type("/a");
            keyClick(Qt.Key_Tab);
            server.pathCompleted(server.requests[0].request, "/a", ["/a", "/ab", "/ac"]);
            compare(field.text, "/ab");
        }

        function test_staleRepliesAreIgnored() {
            bar.edit();
            type("/m");
            keyClick(Qt.Key_Tab);
            const first = server.requests[0].request;
            type("n");
            server.pathCompleted(first, "/music", ["/music"]);
            compare(field.text, "/mn", "the text changed");

            keyClick(Qt.Key_Tab);
            const second = server.requests[1].request;
            verify(second !== first);
            server.pathCompleted(first, "/music", ["/music"]);
            compare(field.text, "/mn", "an earlier request");
            keyClick(Qt.Key_Escape);
            server.pathCompleted(second, "/mnt", ["/mnt"]);
            compare(field.text, "/mnt/user", "Escape cancelled it");

            // Another tab may show the same path and have asked for the same text.
            bar.edit();
            type("/m");
            keyClick(Qt.Key_Tab);
            const third = server.requests[2].request;
            bar.browser = otherServer;
            compare(field.text, "/mnt/user");
            otherServer.pathCompleted(third, "/music", ["/music"]);
            compare(field.text, "/mnt/user", "another tab");

            bar.browser = server;
            bar.edit();
            type("/m");
            keyClick(Qt.Key_Tab);
            after.forceActiveFocus();
            server.pathCompleted(server.requests[3].request, "/music", ["/music"]);
            compare(field.text, "/m", "the field lost the focus");
            verify(after.activeFocus);
        }

        function test_localFolders() {
            const folder = files.scratch();
            verify(files.makeDirectory(folder + "/Movies/New"));
            verify(files.makeDirectory(folder + "/Music"));
            verify(files.makeDirectory(folder + "/.hidden"));
            verify(files.write(folder + "/Mono.txt", ""));
            disk.navigate(folder);
            tryVerify(() => disk.path === folder && !disk.busy);
            bar.browser = disk;
            bar.path = disk.path;
            function complete(text, expected) {
                bar.edit();
                bar.complete(text);
                bar.forget();
                diskReplies.clear();
                keyClick(Qt.Key_Tab);
                verify(!disk.busy, "completion leaves the pane alone");
                tryCompare(diskReplies, "count", 1);
                compare(field.text, expected);
            }
            complete(folder + "/M", folder + "/Movies");
            complete(folder + "/Mo", folder + "/Movies/");
            complete(folder + "/mu", folder + "/Music/");
            complete("Movies/", "Movies/New/");
            complete(folder + "/.h", folder + "/.hidden/");
            complete(folder + "/missing/x", folder + "/missing/x");
            verify(!field.activeFocus);
        }

        function test_breadcrumbs() {
            bar.path = "/mnt/user/data/Movies";
            bar.breadcrumbs = true;
            verify(!field.visible);
            compare(crumbNames(), ["/", "mnt", "user", "data", "Movies"]);
            tryVerify(() => crumbs()[4].mapToItem(bar, 0, 0).x > 50);
            mouseClick(crumbs()[2]);
            compare(navigated.signalArguments[0][0], "/mnt/user");
            mouseClick(crumbs()[0]);
            compare(navigated.signalArguments[1][0], "/");
            bar.path = "/";
            compare(crumbNames(), ["/"]);
            bar.path = "";
            compare(crumbNames(), []);
        }

        function test_editBreadcrumbs() {
            bar.breadcrumbs = true;
            // The empty part of the bar edits the path.
            mouseClick(bar, 400, bar.height / 2);
            verify(field.visible);
            verify(field.activeFocus);
            keyClick(Qt.Key_Escape);
            verify(!field.visible);
            verify(list.activeFocus);

            bar.edit();
            type("/srv");
            keyClick(Qt.Key_Return);
            compare(navigated.signalArguments[0][0], "/srv");
            verify(!field.visible);
            verify(list.activeFocus);

            // Leaving an unchanged path brings the breadcrumbs back; typed text stays.
            bar.edit();
            after.forceActiveFocus();
            verify(!field.visible);
            bar.edit();
            type("/x");
            after.forceActiveFocus();
            verify(field.visible);
            compare(field.text, "/x");
            bar.path = "/srv";
            verify(!field.visible);

            // Switching the view while the field has the focus must not leave keys in a hidden field.
            bar.breadcrumbs = false;
            bar.edit();
            bar.breadcrumbs = true;
            tryVerify(() => list.activeFocus);
        }

        function test_longBreadcrumbsFit() {
            bar.breadcrumbs = true;
            bar.path = "/a-long-folder-name/another-long-folder-name/and-one-more/Movies";
            const all = crumbNames().length;
            compare(all, 5);
            pane.width = 420;
            bar.width = 200;
            const more = findChild(bar, "moreCrumbs");
            tryVerify(() => more.visible && crumbNames().length < all);
            const names = crumbNames();
            compare(names[names.length - 1], "Movies");
            const recent = findChild(bar, "recentDirectories");
            tryVerify(() => {
                const last = crumbs()[names.length - 1];
                return last.mapToItem(bar, last.width, 0).x <= recent.x;
            });
            // One name wider than the bar is shortened, not cut off.
            bar.path = "/" + "wide".repeat(40);
            compare(crumbNames().length, 1);
            tryVerify(() => {
                const last = crumbs()[0];
                return last.width > 0 && last.mapToItem(bar, last.width, 0).x <= recent.x;
            });
        }

        function test_contextMenu_data() {
            return [{ tag: "field", breadcrumbs: false }, { tag: "breadcrumbs", breadcrumbs: true }];
        }
        function test_contextMenu(data) {
            bar.breadcrumbs = data.breadcrumbs;
            mouseClick(bar, 40, bar.height / 2, Qt.RightButton);
            const menu = findChild(bar, "pathMenu");
            tryCompare(menu, "opened", true);
            const items = Array.from({ length: menu.count }, (_, index) => menu.itemAt(index));
            waitForRendering(menu.contentItem);
            mouseClick(items.find(item => item.objectName === "copyPath"));
            compare(copied.count, 1);
            tryCompare(menu, "visible", false);
            items.find(item => item.objectName === "showBreadcrumbs").click();
            compare(toggled.count, 1);
            compare(toggled.signalArguments[0][0], !data.breadcrumbs);
        }

        // A press where nothing takes the focus still tells which pane is in use.
        function test_panePress() {
            before.forceActiveFocus();
            mouseClick(list, 20, 20);
            compare(pressed.count, 1);
            mouseClick(bar.field, 20, 5);
            compare(pressed.count, 2);
            verify(field.activeFocus);
        }
    }
}
