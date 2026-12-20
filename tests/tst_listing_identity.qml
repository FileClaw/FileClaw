import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

Item {
    id: root
    width: 600
    height: 400
    TestFiles { id: disk }
    LocalBrowser { id: first }
    LocalBrowser { id: second }
    property var current: first
    FileList {
        id: files
        anchors.fill: parent
        listing: root.current.listing
        revision: root.current.revision
        available: true
        working: root.current.busy
        remote: false
        canTransfer: true
        atRoot: false
    }
    FileListModel { id: other; listing: second.listing }

    TestCase {
        name: "ListingIdentity"
        when: windowShown

        function test_switchWhileSorting() {
            const a = disk.scratch();
            const b = disk.scratch();
            verify(disk.write(a + "/first.txt", "original"));
            verify(disk.fill(b, 6000, 0));
            first.navigate(a);
            second.navigate(b);
            tryVerify(() => !first.busy && !second.busy && files.model.count === 2
                      && !other.sorting && other.rowNamed("f10.txt") >= 0, 15000);
            const oldId = files.model.entry(1).entryId;
            const wanted = other.entry(other.rowNamed("f10.txt")).entryId;
            root.current = second;
            verify(files.sorting);
            verify(!files.canEdit);
            compare(second.file_path(oldId), "");
            files.restoreSelection([wanted]);
            tryVerify(() => !files.sorting && files.selected.length === 1, 15000);
            compare(files.selected[0].name, "f10.txt");
        }
    }
}
