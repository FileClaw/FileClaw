import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

// Site Manager organisation against the real bridge and a scratch sites.json:
// new folders at any depth, Move Up/Down, moving into folders, drag and drop,
// and the order surviving a reload.
Item {
    id: root
    width: 1000
    height: 760

    TestFiles { id: files }
    ConnectionBrowser { id: browser }
    QtObject {
        id: queue
        property bool queueReady: false
        property int transferLimit: 2
        property int downloadLimit: 0
        property int uploadLimit: 0
        function max_transfers() { return 10; }
    }
    SiteManager {
        id: manager
        parent: root
        bridge: browser
        transfers: queue
        privateKeyFiles: []
        currentLocalPath: "/tmp"
        trustDirectory: "/tmp"
        connectSite: id => false
    }

    TestCase {
        id: test
        name: "SiteManager"
        when: windowShown

        property string file: ""

        function initTestCase() {
            file = files.scratch() + "/sites.json";
            browser.initialize_sites(file);
            verify(browser.sitesReady);
        }

        function init() {
            browser.clear_sites();
            manager.populate(null);
            manager.open();
            tryCompare(manager, "opened", true);
        }

        function cleanup() {
            manager.close();
            tryCompare(manager, "visible", false);
        }

        function rows() { return Array.from(browser.siteRows); }
        function row(id) { return rows().find(entry => entry.id === id); }
        function named(name) { return rows().find(entry => entry.name === name); }
        function names(parent) { return rows().filter(entry => entry.parent === parent).map(entry => entry.name); }

        function folder(name, parent) {
            const id = browser.save_site_folder("", parent || "", name);
            verify(id.length, browser.siteError);
            return id;
        }
        function site(name, parent) {
            const id = browser.save_site("", parent || "", [name, "example.test", "user", "22", "", "", ""], "", 0, 0);
            verify(id.length, browser.siteError);
            return id;
        }
        function select(id) {
            manager.populate(row(id));
            compare(manager.entryId, id);
        }
        function findItem(item, test) {
            if (!item) return null;
            if (test(item)) return item;
            for (const child of item.children) {
                const found = findItem(child, test);
                if (found) return found;
            }
            return null;
        }
        function button(text) {
            const match = item => item.text === text && item.clicked !== undefined;
            return findItem(manager.contentItem, match) || findItem(manager.footer, match);
        }
        function newFolder(name) {
            mouseClick(button("New folder"));
            // The folder exists at once, named for renaming.
            verify(manager.entryNameField.activeFocus);
            compare(manager.entryNameField.selectedText, manager.entryNameField.text);
            manager.entryNameField.text = name;
            verify(manager.save(), browser.siteError);
            return named(name).id;
        }

        function decide(text) {
            const dialog = manager.changesDialog;
            tryCompare(dialog, "opened", true);
            for (let i = 0; i < dialog.footer.count; ++i) {
                const choice = dialog.footer.itemAt(i);
                if (choice.text === text) {
                    verify(choice.enabled);
                    mouseClick(choice);
                    tryCompare(dialog, "visible", false);
                    return;
                }
            }
            fail("Missing choice " + text);
        }

        function shown() { return manager.treeView.visibleRows.map(item => item.row.name); }

        function test_search() {
            const work = folder("Work"), alpha = site("Alpha"), beta = site("Béta", work), gamma = site("Gamma", work);
            select(alpha);
            const field = manager.searchField;
            keyClick(Qt.Key_F, Qt.ControlModifier);
            verify(field.activeFocus);

            // Names without regard to case and accents, with the folders that lead there.
            for (const letter of "beta") keyClick(letter);
            compare(shown(), ["My Sites", "Work", "Béta"]);
            compare(manager.entryId, alpha, "typing opens nothing");
            verify(!manager.canMoveUp && !manager.canMoveDown && !button("Delete").enabled);
            keyClick(Qt.Key_Return);
            compare(manager.entryId, beta);
            verify(manager.treeView.contentItem.activeFocus && button("Delete").enabled);

            // A folder's name finds what it holds. Host and user count too.
            field.text = "work gam";
            compare(shown(), ["My Sites", "Work", "Gamma"]);
            field.text = "example.test";
            compare(shown().length, 5);
            field.text = "nothing";
            compare(shown(), []);

            // Escape clears the search first, then closes.
            field.forceActiveFocus();
            keyClick(Qt.Key_Escape);
            compare(field.text, "");
            verify(manager.opened);
            compare(shown().length, 5);

            // What was just made is never hidden.
            field.text = "alpha";
            newFolder("Later");
            compare(field.text, "");
            verify(shown().includes("Later"));

            field.text = "alpha";
            manager.close();
            tryCompare(manager, "visible", false);
            manager.open();
            tryCompare(manager, "opened", true);
            compare(field.text, "");
        }

        function test_searchIsLevelWithTheTabs() {
            select(site("Alpha"));
            waitForRendering(manager.contentItem);
            const field = manager.searchField;
            const tab = findItem(manager.contentItem, item => item.text === "General" && item.checked !== undefined);
            const y = item => item.mapToItem(root, 0, 0).y;
            compare(y(field), y(tab));
            compare(y(field) + field.height, y(tab) + tab.height);
        }

        function test_unsavedSiteSwitch() {
            const a = site("Alpha"), b = site("Bravo");
            select(a);
            verify(!button("Save").enabled && button("Connect").enabled);
            manager.entryNameField.text = "Changed";
            verify(manager.dirty && manager.title.endsWith("*") && button("Save").enabled);
            mouseClick(manager.treeView.rowItem(b));
            decide("Cancel");
            compare(manager.entryId, a);
            compare(manager.entryNameField.text, "Changed");
            compare(row(a).name, "Alpha");
            manager.entryNameField.text = "Alpha";
            verify(!manager.dirty);
            manager.entryNameField.text = "Updated";
            mouseClick(manager.treeView.rowItem(b));
            decide("Save");
            compare(row(a).name, "Updated");
            compare(manager.entryId, b);
            verify(!manager.dirty);
            manager.entryNameField.text = "Unsaved";
            mouseClick(manager.treeView.rowItem(a));
            decide("Discard");
            compare(row(b).name, "Bravo");
            compare(manager.entryId, a);
        }

        function test_unsavedDraftAndInvalidSave() {
            const a = site("Alpha");
            select(a);
            mouseClick(button("New site"));
            verify(!manager.dirty);
            manager.entryNameField.text = "Draft";
            mouseClick(manager.treeView.rowItem(a));
            decide("Save");
            verify(browser.siteError.length > 0);
            compare(manager.entryNameField.text, "Draft");
            compare(manager.entryId, "");
            verify(manager.dirty && manager.opened);
            mouseClick(button("New folder"));
            decide("Cancel");
            compare(rows().length, 1);
            mouseClick(button("Close"));
            decide("Discard");
            tryCompare(manager, "visible", false);
            compare(rows().length, 1);
        }

        function test_unsavedFolderAndKeyboard() {
            const id = folder("Work");
            select(id);
            manager.entryNameField.forceActiveFocus();
            manager.entryNameField.text = "New name";
            keyClick(Qt.Key_S, Qt.ControlModifier);
            tryVerify(() => !manager.dirty);
            compare(row(id).name, "New name");
            manager.entryNameField.text = "Discard me";
            keyClick(Qt.Key_Escape);
            tryCompare(manager.changesDialog, "opened", true);
            keyClick(Qt.Key_Escape);
            tryCompare(manager.changesDialog, "visible", false);
            verify(manager.dirty && manager.opened);
            compare(manager.entryNameField.text, "Discard me");
            mouseClick(button("Close"));
            decide("Save");
            tryCompare(manager, "visible", false);
            compare(row(id).name, "Discard me");
        }

        function test_newFolderAtAnyDepth() {
            const top = folder("Top");
            // A real click on the folder row, as in the window.
            mouseClick(manager.treeView.rowItem(top));
            compare(manager.entryId, top);
            const second = newFolder("Second");
            compare(row(second).parent, top);
            const third = newFolder("Third");
            compare(row(third).parent, second);
            compare(row(third).depth, 2);
            // A selected site puts the new folder beside it.
            const server = site("Server", third);
            select(server);
            const fourth = newFolder("Fourth");
            compare(row(fourth).parent, third);
            compare(row(fourth).depth, 3);
            // Unique names when nothing is renamed.
            select(third);
            mouseClick(button("New folder"));
            select(third);
            mouseClick(button("New folder"));
            compare(names(third).filter(name => name.startsWith("New folder")), ["New folder", "New folder (2)"]);
        }

        function test_moveUpAndDown() {
            const a = site("Alpha"), b = site("Bravo"), c = site("Charlie");
            compare(names(""), ["Alpha", "Bravo", "Charlie"]);
            select(c);
            verify(manager.canMoveUp && !manager.canMoveDown);
            manager.moveBy(-1);
            compare(names(""), ["Alpha", "Charlie", "Bravo"]);
            compare(manager.entryId, c);
            manager.moveBy(-1);
            compare(names(""), ["Charlie", "Alpha", "Bravo"]);
            verify(!manager.canMoveUp);
            select(a);
            manager.moveBy(1);
            compare(names(""), ["Charlie", "Bravo", "Alpha"]);
            // Keyboard: Alt+Up in the tree.
            mouseClick(manager.treeView.rowItem(a));
            keyClick(Qt.Key_Up, Qt.AltModifier);
            compare(names(""), ["Charlie", "Alpha", "Bravo"]);
            keyClick(Qt.Key_Down, Qt.AltModifier);
            compare(names(""), ["Charlie", "Bravo", "Alpha"]);
            // New entries go to the end of their folder once the order is manual.
            site("Able");
            compare(names(""), ["Charlie", "Bravo", "Alpha", "Able"]);
            // Sort restores the alphabetical order, folders first.
            folder("Zulu");
            manager.sortFolder();
            compare(names(""), ["Zulu", "Able", "Alpha", "Bravo", "Charlie"]);
        }

        function test_moveIntoFolders() {
            const work = folder("Work");
            const lab = folder("Lab", work);
            const deep = folder("Deep", lab);
            const server = site("Server");
            select(server);
            manager.moveTo(deep);
            compare(row(server).parent, deep);
            compare(row(server).depth, 3);
            compare(manager.entryId, server);
            verify(manager.savedForm, "the Folder field follows the move");
            // A folder cannot go into itself or below itself.
            const choices = manager.moveTargets(work).map(choice => choice.id);
            verify(!choices.includes(work) && !choices.includes(lab) && !choices.includes(deep));
            verify(choices.includes(""));
            verify(!manager.bridge.move_site(work, deep, 0).length);
            verify(browser.siteError.length);
            compare(row(work).parent, "");
            select(lab);
            manager.moveTo("");
            compare(row(lab).parent, "");
            compare(row(deep).parent, lab);
            compare(row(server).parent, deep);
            // Same name in the target folder is refused and changes nothing.
            const other = site("Server");
            select(other);
            manager.moveTo(deep);
            verify(browser.siteError.length);
            compare(row(other).parent, "");
        }

        function test_dragAndDrop() {
            const a = site("Alpha"), b = site("Bravo");
            const box = folder("Box");
            const tree = manager.treeView;
            // Drop onto a folder's middle: inside it.
            verify(tree.dropEntry(a, box, "into"));
            compare(row(a).parent, box);
            // Drop before or after a row: beside it, in its folder.
            verify(tree.dropEntry(b, a, "before"));
            compare(row(b).parent, box);
            compare(names(box), ["Bravo", "Alpha"]);
            verify(tree.dropEntry(b, box, "after"));
            compare(row(b).parent, "");
            compare(names(""), ["Box", "Bravo"]);
            // Never into itself or a subfolder.
            const inner = folder("Inner", box);
            verify(!tree.canDrop(box, inner, "into"));
            verify(!tree.canDrop(box, box, "into"));
            verify(!tree.canDrop(box, a, "before"));
            verify(!tree.canDrop(a, a, "after"));
            verify(tree.canDrop(inner, "", "into"));
            // A real mouse drag of a site onto a folder row.
            drag(b, tree.rowItem(inner), 0.5, 0.5);
            compare(row(b).parent, inner);
            compare(manager.entryId, b);
            compare(tree.dragKey, "");
        }

        // A real mouse drag of `key` to a point in `target`, as fractions of its size.
        function drag(key, target, fx, fy) {
            const source = manager.treeView.rowItem(key);
            const from = source.mapToItem(root, source.width / 2, source.height / 2);
            const to = target.mapToItem(root, target.width * fx, target.height * fy);
            mousePress(root, from.x, from.y);
            for (let i = 1; i <= 10; ++i)
                mouseMove(root, from.x + (to.x - from.x) * i / 10, from.y + (to.y - from.y) * i / 10, -1, Qt.LeftButton);
            mouseRelease(root, to.x, to.y);
        }

        function test_dragOutOfFolder() {
            const box = folder("New folder");
            const media = site("Media box", box);
            const nas = site("nas");
            const tree = manager.treeView;
            // Onto My Sites, whose ID is empty.
            drag(media, tree.rowItem(""), 0.5, 0.5);
            compare(row(media).parent, "");
            compare(names(""), ["New folder", "nas", "Media box"]);
            verify(browser.move_site(media, box, 0).length);
            // Hovering over the top row, near the list's edge, leaves rows that fit in place.
            const list = tree.contentItem;
            const top = list.contentY;
            const source = tree.rowItem(media);
            const from = source.mapToItem(root, source.width / 2, source.height / 2);
            const to = tree.rowItem("").mapToItem(root, 20, 2);
            mousePress(root, from.x, from.y);
            for (let i = 1; i <= 20; ++i)
                mouseMove(root, from.x + (to.x - from.x) * Math.min(i, 10) / 10, from.y + (to.y - from.y) * Math.min(i, 10) / 10, -1, Qt.LeftButton);
            compare(list.contentY, top);
            compare(tree.dropPosition, "first");
            mouseRelease(root, to.x, to.y);
            compare(names(""), ["Media box", "New folder", "nas"]);
            verify(browser.move_site(media, box, 0).length);
            // Onto the blank space below the rows.
            drag(media, tree.rowItem(nas), 0.5, 4);
            compare(row(media).parent, "");
            compare(names(""), ["New folder", "nas", "Media box"]);
            verify(browser.move_site(media, box, 0).length);
            // Onto the lower half of a top-level site: after it.
            drag(media, tree.rowItem(nas), 0.5, 0.9);
            compare(row(media).parent, "");
            compare(names(""), ["New folder", "nas", "Media box"]);
            compare(tree.dropPosition, "");
        }

        function test_deleteKey() {
            const box = folder("Box");
            const s = site("Server", box);
            const other = site("Other");
            const tree = manager.treeView;
            // My Sites cannot be deleted.
            mouseClick(tree.rowItem(""));
            keyClick(Qt.Key_Delete);
            verify(!manager.deleteDialog.visible);
            // Enter deletes, as in the file list; Escape keeps the entry.
            const keep = site("Keep"), gone = site("Gone");
            mouseClick(tree.rowItem(keep));
            keyClick(Qt.Key_Delete);
            tryCompare(manager.deleteDialog, "opened", true);
            keyClick(Qt.Key_Escape);
            tryCompare(manager.deleteDialog, "visible", false);
            verify(row(keep));
            mouseClick(tree.rowItem(gone));
            keyClick(Qt.Key_Delete);
            tryCompare(manager.deleteDialog, "opened", true);
            keyClick(Qt.Key_Return);
            tryCompare(manager.deleteDialog, "visible", false);
            verify(!row(gone));
            // Focus is back in the tree, so Delete works again without clicking.
            tryVerify(() => manager.treeView.contentItem.activeFocus);
            mouseClick(tree.rowItem(keep));
            keyClick(Qt.Key_Delete);
            tryCompare(manager.deleteDialog, "opened", true);
            keyClick(Qt.Key_Enter);
            tryCompare(manager.deleteDialog, "visible", false);
            verify(!row(keep));
            // A site, after confirming.
            mouseClick(tree.rowItem(other));
            keyClick(Qt.Key_Delete);
            tryCompare(manager.deleteDialog, "opened", true);
            // Cancel on the left, Delete on the right, as in every dialog.
            const footer = manager.deleteDialog.footer;
            const buttons = [footer.itemAt(0), footer.itemAt(1)].sort((p, q) => p.mapToItem(null, 0, 0).x - q.mapToItem(null, 0, 0).x);
            compare(buttons.map(button => button.text), ["Cancel", "Delete"]);
            manager.deleteDialog.reject();
            tryCompare(manager.deleteDialog, "visible", false);
            verify(row(other));
            mouseClick(tree.rowItem(other));
            keyClick(Qt.Key_Delete);
            tryCompare(manager.deleteDialog, "opened", true);
            manager.deleteDialog.accept();
            tryCompare(manager.deleteDialog, "visible", false);
            verify(!row(other));
            // A folder, with what it holds.
            mouseClick(tree.rowItem(box));
            keyClick(Qt.Key_Delete);
            tryCompare(manager.deleteDialog, "opened", true);
            compare(manager.deleteDialog.title, "Delete folder, saved entries and their bookmarks?");
            manager.deleteDialog.accept();
            tryCompare(manager.deleteDialog, "visible", false);
            compare(rows().length, 0);
        }

        function test_contextMenuByKeyboard() {
            const box = folder("Box");
            const s = site("Server");
            mouseClick(manager.treeView.rowItem(s));
            keyClick(Qt.Key_F10, Qt.ShiftModifier);
            const menu = manager.entryMenu;
            tryCompare(menu, "opened", true);
            const moveMenu = findMenu(menu, "Move to");
            verify(moveMenu);
            const titles = [];
            for (let i = 0; i < moveMenu.count; ++i) titles.push(moveMenu.itemAt(i).text);
            compare(titles, ["My Sites", "Box"]);
            verify(!moveMenu.itemAt(0).enabled, "already in My Sites");
            moveMenu.itemAt(1).triggered();
            compare(row(s).parent, box);
            menu.close();
            tryCompare(menu, "visible", false);
        }

        function findMenu(menu, title) {
            for (let i = 0; i < menu.count; ++i) {
                const item = menu.itemAt(i);
                if (item && item.subMenu && item.subMenu.title === title) return item.subMenu;
            }
            return null;
        }

        function test_nativeSiteExportAndImport() {
            const path = files.scratch() + "/FileClaw-sites.json";
            verify(!button("Export…").enabled);
            const work = folder("Work");
            const old = site("Build", work);
            verify(browser.save_bookmark("", old, "Logs", "", "/var/log").length);
            verify(button("Export…").enabled);
            verify(!browser.export_sites("file://" + file));
            verify(browser.export_sites("file://" + path), browser.siteError);
            browser.clear_sites();
            const lines = Array.from(browser.preview_import("file://" + path));
            verify(lines.some(l => l.includes("Work › Build")), browser.siteError);
            verify(lines.some(l => l.includes("Logs")));
            compare(rows().length, 0);
            const id = browser.commit_import(false);
            verify(id.length && id !== old, browser.siteError);
            compare(row(id).parent, named("Work").id);
            compare(browser.bookmarkRows[0].site, id);
            compare(browser.bookmarkRows[0].remotePath, "/var/log");
        }

        function test_winScpImport() {
            const path = files.scratch() + "/WinSCP.ini";
            verify(files.write(path, "[Sessions\\Work/Build%20server]\r\nHostName=example.test\r\nUserName=alice\r\nPasswordPlain=discard-me\r\n"));
            const lines = Array.from(browser.preview_import("file://" + path));
            compare(lines.length, 1, browser.siteError);
            verify(lines[0].includes("Work › Build server"));
            verify(!lines[0].includes("discard-me"));
            compare(rows().length, 0);
            const id = browser.commit_import(false);
            verify(id.length, browser.siteError);
            compare(row(id).parent, named("Work").id);
            compare(row(id).name, "Build server");
            verify(!files.read(file).includes("discard-me"));
        }

        function test_orderPersistsAfterReload() {
            const work = folder("Work");
            const z = site("Zed", work), y = site("Yak", work);
            const top = site("Top");
            select(top);
            manager.moveBy(-1);
            select(z);
            manager.moveBy(1);
            const before = rows().map(entry => [entry.id, entry.parent, entry.depth]);
            compare(names(""), ["Top", "Work"]);
            compare(names(work), ["Yak", "Zed"]);
            const reloaded = Qt.createQmlObject("import FileClaw.Bridge; ConnectionBrowser {}", test);
            reloaded.initialize_sites(file);
            compare(Array.from(reloaded.siteRows).map(entry => [entry.id, entry.parent, entry.depth]), before);
            reloaded.destroy();
        }

        function test_existingFeaturesStillWork() {
            const box = folder("Box");
            const s = site("Server", box);
            select(s);
            button("Duplicate").clicked();
            compare(names(box), ["Server", "Server (1)"]);
            compare(manager.entryId, named("Server (1)").id);
            manager.entryNameField.text = "Renamed";
            verify(manager.save());
            compare(names(box), ["Renamed", "Server"]);
            verify(browser.save_bookmark("", s, "Docs", "", "/docs").length);
            select(box);
            manager.moveTo("");
            compare(Array.from(browser.bookmarkRows).length, 1);
            verify(browser.delete_site(box));
            compare(rows().length, 0);
            compare(Array.from(browser.bookmarkRows).length, 0);
        }
    }
}
