import QtQuick
import QtTest
import "../qml"

Item {
    width: 900
    height: 840
    QtObject {
        id: localDisk
        property bool busy: false
        property string path: "/home"
        function navigate(target) { path = target; }
    }
    QtObject {
        id: server
        property bool connected: false
        property bool busy: false
        property bool mutating: false
        property string remotePath: "/"
        property string lastSavedSite: ""
        property var saved
        property var bookmarkRows: [
            {id: "1", site: "", name: "Local", localPath: "/local", remotePath: ""},
            {id: "2", site: "", name: "Pair", localPath: "/pair", remotePath: "/shared"},
            {id: "3", site: "a", name: "Work", localPath: "", remotePath: "/alpha"},
            {id: "4", site: "b", name: "Work", localPath: "", remotePath: "/beta"}
        ]
        function navigate(target) { remotePath = target; }
        property var deleted: []
        function delete_bookmark(id) { deleted = deleted.concat(id); return id; }
        function save_bookmark(id, site, name, local, remote) {
            saved = [site, name, local, remote];
            return "5";
        }
    }
    BookmarkManager {
        id: manager
        disk: localDisk
        browser: server
        sites: [{id:"a", name:"Alpha", depth:0}, {id:"b", name:"Beta", depth:0}]
    }

    TestCase {
        name: "Bookmarks"
        when: windowShown
        function init() {
            server.connected = false;
            server.lastSavedSite = "";
            server.remotePath = "/";
            localDisk.path = "/home";
        }
        function test_visits() {
            compare(manager.current.length, 0);
            manager.visit(manager.globals[1]);
            compare(localDisk.path, "/home");
            manager.visit(manager.globals[0]);
            compare(localDisk.path, "/local");
            server.connected = true;
            compare(manager.current.length, 0);
            manager.visit(manager.globals[1]);
            compare(localDisk.path, "/pair");
            compare(server.remotePath, "/shared");
            server.lastSavedSite = "a";
            const alpha = manager.current[0];
            manager.visit(alpha);
            compare(server.remotePath, "/alpha");
            server.lastSavedSite = "b";
            verify(!manager.canVisit(alpha));
            compare(manager.current.length, 1);
            manager.visit(manager.current[0]);
            compare(server.remotePath, "/beta");
            compare(localDisk.path, "/pair");
        }
        function test_addAndManage() {
            server.connected = true;
            server.lastSavedSite = "b";
            manager.edit(null, true);
            tryCompare(manager, "opened", true);
            keyClick(Qt.Key_X);
            keyClick(Qt.Key_Return);
            tryCompare(manager, "visible", false);
            compare(server.saved, ["b", "x", "/home", "/"]);
            server.connected = false;
            manager.manage("a", "3");
            tryCompare(manager, "opened", true);
            compare(manager.selected.id, "3");
            verify(!manager.canVisit(manager.selected));
            manager.close();
        }
        // Delete… asks first, with Delete focused: Enter deletes, Escape keeps it.
        function test_deleteWithEnter() {
            manager.manage("", "2");
            tryCompare(manager, "opened", true);
            const dialog = Array.from(manager.contentData).find(item => item.objectName === "deleteConfirm");
            verify(dialog);
            for (const key of [Qt.Key_Escape, Qt.Key_Return]) {
                dialog.entry = manager.selected;
                dialog.open();
                tryCompare(dialog, "opened", true);
                keyClick(key);
                tryCompare(dialog, "visible", false);
            }
            compare(server.deleted, ["2"]);
            manager.close();
        }
    }
}
