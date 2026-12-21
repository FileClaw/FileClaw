import QtQuick
import QtQuick.Controls as Controls

// The toolbar's ▾ list of saved sites, with each Site Manager folder as a submenu, in
// the Site Manager's order. Folders that hold no sites, at any depth, are left out.
Controls.Menu {
    id: menu

    // Depth-first rows, as in the bridge's siteRows: id, name, parent, isFolder, …
    property var rows: []
    // The folder this menu lists; empty for My Sites.
    property string folder: ""
    signal chosen(string id)
    readonly property bool hasSites: rows.some(row => !row.isFolder)

    property var submenus: []

    // Plasma's menu style shows "&" as it is and would show "&&" doubled, so names are not
    // escaped for keyboard shortcuts.
    function label(row) {
        return row.name?.trim() || (row.user ? row.user + "@" : "") + row.host + ":" + row.port;
    }

    // Whether `folder` holds a site, directly or in a subfolder.
    function holdsSites(folder) {
        return rows.some(row => row.parent === folder && (!row.isFolder || holdsSites(row.id)));
    }

    function rebuild() {
        for (const submenu of submenus) removeMenu(submenu);
        while (count > 0) takeItem(0).destroy();
        for (const submenu of submenus) submenu.destroy();
        submenus = [];
        const made = [];
        for (const row of rows) {
            if (row.parent !== folder) continue;
            if (row.isFolder) {
                if (!holdsSites(row.id)) continue;
                const submenu = Qt.createComponent("SavedSitesMenu.qml").createObject(menu, {
                    title: label(row), folder: row.id, rows: rows, "icon.name": "folder"
                });
                submenu.chosen.connect(menu.chosen);
                addMenu(submenu);
                made.push(submenu);
            } else {
                addItem(siteItem.createObject(menu.contentItem, {text: label(row), siteId: row.id}));
            }
        }
        submenus = made;
    }

    onRowsChanged: rebuild()
    Component.onCompleted: rebuild()

    Component {
        id: siteItem
        Controls.MenuItem {
            property string siteId
            icon.name: "network-server"
            onTriggered: menu.chosen(siteId)
        }
    }
}
