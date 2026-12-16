import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

// Opening a link to a folder in the local pane, as Main.qml does: resolve the link, then
// enter it. By default the folder opens at its target, as in FileZilla. With keepLinkPaths
// it keeps the link's own path and ".." comes back, as in Dolphin.
Item {
    width: 600
    height: 400

    TestFiles { id: testFiles }
    LocalBrowser {
        id: local
        onLinkResolved: (id, folder) => { if (folder) enter_directory(id); }
    }
    FileList {
        id: files
        anchors.fill: parent
        listing: local.listing
        revision: local.revision
        available: local.path.length > 0
        working: local.busy
        remote: false
        canTransfer: false
        atRoot: local.path === "/"
    }

    TestCase {
        name: "LinkPaths"
        when: windowShown

        property string root: ""

        function entryId(name) {
            for (let row = 0; row < files.model.count; ++row) {
                const entry = files.model.entry(row);
                if (entry.name === name) return entry.entryId;
            }
            return "";
        }

        function open(path) {
            local.navigate(path);
            tryVerify(() => !local.busy && local.path.length > 0 && !files.model.sorting, 20000);
        }

        // /mnt/user/tv is a link to /mnt/cache/tv, as on an Unraid server.
        function initTestCase() {
            root = testFiles.scratch();
            verify(testFiles.makeDirectory(root + "/cache/tv"));
            verify(testFiles.write(root + "/cache/tv/show.mkv", ""));
            verify(testFiles.makeDirectory(root + "/user"));
            verify(testFiles.symlink(root + "/cache/tv", root + "/user/tv"));
        }

        function enterLink() {
            open(root + "/user");
            tryVerify(() => entryId("tv") !== "", 20000);
            local.resolve_link(entryId("tv"), false);
            tryVerify(() => !local.busy && local.path.endsWith("/tv") && entryId("show.mkv") !== "", 20000,
                      "the link's folder is listed");
        }

        function test_linksOpenAtTheirTargetByDefault() {
            local.keepLinkPaths = false;
            enterLink();
            verify(local.path.endsWith("/cache/tv"), local.path);
            local.navigate("..");
            tryVerify(() => !local.busy && local.path.endsWith("/cache"), 20000, "up goes to the target's parent");
        }

        function test_keepLinkPaths() {
            local.keepLinkPaths = true;
            enterLink();
            compare(local.path, root + "/user/tv");
            compare(local.treePath, root + "/user/tv");
            local.navigate("..");
            tryCompare(local, "path", root + "/user", 20000, "up returns to the folder holding the link");

            // A typed path through the link keeps it too.
            open(root + "/user/./tv/");
            compare(local.path, root + "/user/tv");
            verify(entryId("show.mkv") !== "");
            local.navigate("../tv");
            tryVerify(() => !local.busy && entryId("show.mkv") !== "", 20000);
            compare(local.path, root + "/user/tv");
            local.keepLinkPaths = false;
        }
    }
}
