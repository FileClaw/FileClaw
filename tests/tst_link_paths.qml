import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

// Opening a link to a folder in the local pane, as Main.qml does: resolve the link, then
// enter it. By default the folder opens at its target. With keepLinkPaths it keeps the
// link's own path and ".." comes back.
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

        // links/projects is a link to storage/projects.
        function initTestCase() {
            root = testFiles.scratch();
            verify(testFiles.makeDirectory(root + "/storage/projects"));
            verify(testFiles.write(root + "/storage/projects/notes.txt", ""));
            verify(testFiles.makeDirectory(root + "/links"));
            verify(testFiles.symlink(root + "/storage/projects", root + "/links/projects"));
        }

        function enterLink() {
            open(root + "/links");
            tryVerify(() => entryId("projects") !== "", 20000);
            local.resolve_link(entryId("projects"), false);
            tryVerify(() => !local.busy && local.path.endsWith("/projects") && entryId("notes.txt") !== "", 20000,
                      "the link's folder is listed");
        }

        function test_linksOpenAtTheirTargetByDefault() {
            local.keepLinkPaths = false;
            enterLink();
            verify(local.path.endsWith("/storage/projects"), local.path);
            local.navigate("..");
            tryVerify(() => !local.busy && local.path.endsWith("/storage"), 20000, "up goes to the target's parent");
        }

        function test_keepLinkPaths() {
            local.keepLinkPaths = true;
            enterLink();
            compare(local.path, root + "/links/projects");
            compare(local.treePath, root + "/links/projects");
            verify(local.shows_directory(root + "/storage/projects"));
            verify(!local.shows_directory(root + "/storage"));
            local.navigate("..");
            tryCompare(local, "path", root + "/links", 20000, "up returns to the folder holding the link");

            // A typed path through the link keeps it too.
            open(root + "/links/./projects/");
            compare(local.path, root + "/links/projects");
            verify(entryId("notes.txt") !== "");
            local.navigate("../projects");
            tryVerify(() => !local.busy && entryId("notes.txt") !== "", 20000);
            compare(local.path, root + "/links/projects");
            local.keepLinkPaths = false;
        }
    }
}
