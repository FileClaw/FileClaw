import QtQuick
import QtTest
import "../qml"

// The toolbar's ▾ menu: Site Manager folders as submenus, in the Site Manager's order.
Item {
    id: root
    width: 800
    height: 600

    function siteRow(id, name, parent, extra) {
        return Object.assign({id, name, parent, isFolder: false, host: "example.test", user: "", port: "22"}, extra || {});
    }
    function folderRow(id, name, parent) {
        return {id, name, parent, isFolder: true};
    }

    SavedSitesMenu {
        id: menu
        parent: root
        rows: [
            folderRow("work", "Work", ""),
            siteRow("lab", "Lab & Test", "work"),
            folderRow("deep", "Deep", "work"),
            siteRow("inner", "Inner", "deep"),
            folderRow("empty", "Empty", "work"),
            folderRow("hollow", "Hollow", "empty"),
            siteRow("shield", "Nvidia Shield", ""),
            siteRow("bare", "  ", "", {user: "mm", host: "unraid", port: "2222"}),
        ]
    }
    SignalSpy { id: chosen; target: menu; signalName: "chosen" }

    TestCase {
        name: "SavedSitesMenu"
        when: windowShown

        // [text, submenu contents or null] for each item, top to bottom.
        function tree(m) {
            const result = [];
            for (let i = 0; i < m.count; ++i) {
                const item = m.itemAt(i);
                result.push(item.subMenu ? [item.subMenu.title, tree(item.subMenu)] : [item.text, null]);
            }
            return result;
        }

        function test_foldersAreSubmenusInOrder() {
            verify(menu.hasSites);
            compare(tree(menu), [
                ["Work", [["Lab & Test", null], ["Deep", [["Inner", null]]]]],
                ["Nvidia Shield", null],
                ["mm@unraid:2222", null],
            ]);
        }

        function test_reorderAndMoveRebuild() {
            const rows = menu.rows.slice();
            // Nvidia Shield first, then Inner moved to the top level.
            menu.rows = [siteRow("shield", "Nvidia Shield", ""), folderRow("work", "Work", ""), siteRow("lab", "Lab", "work"),
                         folderRow("deep", "Deep", "work"), siteRow("inner", "Inner", "")];
            compare(tree(menu), [
                ["Nvidia Shield", null],
                ["Work", [["Lab", null]]],
                ["Inner", null],
            ]);
            menu.rows = [];
            compare(menu.count, 0);
            verify(!menu.hasSites);
            menu.rows = rows;
            compare(menu.count, 3);
        }

        function test_choosingFromASubmenu() {
            chosen.clear();
            menu.popup(10, 10);
            tryCompare(menu, "opened", true);
            const work = menu.itemAt(0).subMenu;
            const deep = work.itemAt(1).subMenu;
            deep.itemAt(0).triggered();
            compare(chosen.count, 1);
            compare(chosen.signalArguments[0][0], "inner");
            menu.itemAt(1).triggered();
            compare(chosen.signalArguments[1][0], "shield");
            menu.dismiss();
            tryCompare(menu, "visible", false);
        }
    }
}
