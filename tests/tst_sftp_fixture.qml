import QtQuick
import QtQuick.Controls as Controls
import QtTest
import FileClaw.Bridge
import FileClaw.Testing
import "../qml"

// End-to-end checks against the disposable server from tools/sftp-fixture.sh,
// through the calls Main.qml makes. They run when SFTP_FIXTURE_DIR and
// SFTP_FIXTURE_PORT name the fixture:
//   bash tools/sftp-fixture.sh 40222   (in another terminal; note the fixture directory)
//   SFTP_FIXTURE_DIR=<fixture directory> SFTP_FIXTURE_PORT=40222 \
//       cargo run -p fileclaw-qml-tests -- -input tests/tst_sftp_fixture.qml
Item {
    id: root

    TestFiles { id: files }

    readonly property string fixture: files.env("SFTP_FIXTURE_DIR")
    readonly property string port: files.env("SFTP_FIXTURE_PORT")
    readonly property string user: files.env("USER")

    readonly property bool ready: fixture.length > 0 && port.length > 0
    readonly property string skipReason: "set SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT to the server from tools/sftp-fixture.sh"

    function randomName(prefix) {
        return prefix + Math.random().toString(36).slice(2, 10);
    }

    function connect(tab, scratch) {
        tab.connect_to("127.0.0.1", user, port, "file://" + fixture + "/client_key", true, "", scratch + "/trust");
    }

    TestCase {
        name: "QuickconnectPrivacy"
        ConnectionBrowser {
            id: connecting
            onHostPromptChanged: if (hostPrompt) accept_host(true, false)
        }
        ConnectionBrowser { id: clearing }
        function test_clearDuringConnection() {
            if (!root.ready) skip(root.skipReason);
            const scratch = files.scratch();
            const path = scratch + "/sites.json";
            connecting.initialize_sites(path);
            clearing.initialize_sites(path);
            root.connect(connecting, scratch);
            verify(connecting.busy);
            verify(clearing.clear_recent_sites());
            tryVerify(() => connecting.connected && !connecting.busy, 20000);
            compare(JSON.parse(files.read(path)).recent.length, 0);
            connecting.disconnect();
            root.connect(connecting, scratch);
            tryVerify(() => connecting.connected && !connecting.busy, 20000);
            compare(JSON.parse(files.read(path)).recent.length, 1);
            connecting.disconnect();
        }
    }

    // The entry ID of `name` in a listing, of the given kind if one is named.
    function entryId(model, name, kind) {
        for (let row = 0; row < model.count; ++row) {
            const entry = model.entry(row);
            if (entry.name === name && (!kind || entry.kind === kind))
                return entry.entryId;
        }
        return "";
    }

    function entries(model) {
        const result = [];
        for (let row = 0; row < model.count; ++row)
            result.push(model.entry(row));
        return result;
    }

    // Links in a panel: only the folder link gets a folder icon, a resolved
    // link cannot be edited, and rename and delete touch only the links.
    function checkLinks(test, browser, model, base, canEdit, resolvedSpy) {
        const folder = base + "/" + randomName("links-");
        const target = folder + "/target/nested/keep.txt";
        test.verify(files.makeDirectory(folder + "/target/nested"));
        test.verify(files.write(target, "preserve"));
        const links = [["file.txt", target], ["folder", "target"], ["chain", "folder/nested/keep.txt"],
                       ["broken", "missing"], ["loop", "loop"]];
        for (const [name, destination] of links)
            test.verify(files.symlink(destination, folder + "/" + name), "created link " + name);
        const idle = () => !browser.busy;

        browser.navigate(folder);
        test.tryVerify(() => idle() && entryId(model, "file.txt", "Link") !== "", 20000, "opened the link test folder");
        for (const entry of entries(model).filter(entry => entry.kind === "Link"))
            test.compare(!!entry.linkToDirectory, entry.name === "folder", "only the folder link gets a folder icon: " + entry.name);

        test.compare(browser.status, 'Listed "' + folder + '" · 6 entries');
        resolvedSpy.clear();
        browser.resolve_link(entryId(model, "file.txt", "Link"), false);
        resolvedSpy.wait(20000);
        test.compare(browser.status, 'Following symbolic link "' + folder + '/file.txt" → "' + target + '"');
        test.verify(!resolvedSpy.signalArguments[0][1], "the file link resolves to a file");
        test.verify(!canEdit(resolvedSpy.signalArguments[0][0]), "a resolved link cannot be used for View/Edit");
        test.tryVerify(idle, 20000);

        // Entering the folder link, as Main.qml does while the link is resolved: at its target
        // by default, and under its own name with keepLinkPaths.
        const remote = browser.remotePath !== undefined;
        const location = () => remote ? browser.remotePath : browser.path;
        const enter = (id, isFolder) => { if (isFolder) browser.enter_directory(id); };
        browser.linkResolved.connect(enter);
        for (const keep of [false, true]) {
            browser.keepLinkPaths = keep;
            browser.resolve_link(entryId(model, "folder", "Link"), false);
            test.tryVerify(() => idle() && entryId(model, "nested") !== "", 20000, "entered the folder link");
            test.compare(location(), folder + (keep ? "/folder" : "/target"), "the path after entering the link");
            if (remote && keep) {
                const current = browser.treeRows.filter(row => row.current);
                test.compare(current.length, 1);
                test.compare(current[0].name, "folder", "the tree shows the link's folder as current");
            }
            browser.navigate("..");
            test.tryVerify(() => idle() && location() === folder && entryId(model, "folder", "Link") !== "", 20000,
                           "went up to the folder holding the link");
            if (remote && keep)
                test.verify(browser.treeRows.some(row => row.name === "folder"), "the tree lists links to folders");
        }
        browser.linkResolved.disconnect(enter);
        browser.keepLinkPaths = false;

        for (const [name, destination] of links) {
            browser.rename_entry(entryId(model, name, "Link"), "renamed-" + name);
            test.tryVerify(() => idle() && entryId(model, "renamed-" + name, "Link") !== "", 20000);
            test.compare(browser.status, 'Renamed "' + name + '" to "renamed-' + name + '"');
            test.compare(files.linkTarget(folder + "/renamed-" + name), destination, "rename moved only the link");
            test.verify(!files.exists(folder + "/" + name));
        }
        browser.delete_entries([entryId(model, "renamed-file.txt", "Link")]);
        test.tryVerify(() => idle() && files.entries(folder).length === 5, 20000);
        test.compare(browser.status, 'Deleted symbolic link "renamed-file.txt"');
        browser.delete_entries(links.slice(1).map(([name]) => entryId(model, "renamed-" + name, "Link")));
        test.tryVerify(() => idle() && files.entries(folder).length === 1, 20000);
        test.compare(browser.status, "Deleted 4 entries");
        test.compare(files.entries(folder), ["target"], "batch delete removed only the links");
        test.compare(files.read(target), "preserve", "the nested target file is intact");
        files.remove(folder);
    }

    // View/Edit of a remote file: download, open, notice the change, upload.
    TestCase {
        id: editTest
        name: "SftpEdit"

        ConnectionBrowser {
            id: editQueue
            onEditReady: path => editTest.readyPaths.push(path)
            onDiscardEdit: path => editTest.discardedPaths.push(path)
            onEditUploaded: name => editTest.uploadedNames.push(name)
            onEditEnded: (edit, path, name) => editTest.endedEdits.push(edit)
        }
        ConnectionBrowser {
            id: editTab
            onRemoteListed: editQueue.end_deleted_edits(editTab)
            onConnectedChanged: if (connected) editQueue.attach_session(editTab, 1)
            onHostPromptChanged: if (hostPrompt) accept_host(true, false)
        }
        FileListModel { id: editRemote; listing: editTab.listing }
        LocalBrowser { id: disk }
        FileListModel { id: diskModel; listing: disk.listing }
        FileEditor { id: editor }
        // Drive pause acknowledgements just as the transfer pane does.
        Timer {
            interval: 100
            repeat: true
            running: editQueue.transfersRunning
            onTriggered: {
                editQueue.sample_transfer_progress();
                editQueue.refresh_transfer_lists();
            }
        }
        SignalSpy { id: completed; target: editQueue; signalName: "transferCompleted" }
        SignalSpy { id: modified; target: editor; signalName: "modified" }
        SignalSpy { id: remoteLinks; target: editTab; signalName: "linkResolved" }
        SignalSpy { id: localLinks; target: disk; signalName: "linkResolved" }
        SignalSpy { id: completions; target: editTab; signalName: "pathCompleted" }
        property var readyPaths: []
        property var discardedPaths: []
        property var uploadedNames: []
        property var endedEdits: []

        function init() { if (!root.ready) skip(root.skipReason); }

        // Tab in the remote path field, with folders the server lists.
        function test_completePath() {
            const scratch = files.scratch();
            const base = root.fixture + "/remote/" + root.randomName("complete-");
            verify(files.makeDirectory(base + "/Movies/New"));
            verify(files.makeDirectory(base + "/Music"));
            verify(files.makeDirectory(base + "/.hidden"));
            verify(files.write(base + "/Mono.txt", ""));
            verify(files.symlink("Movies", base + "/Shows"));
            root.connect(editTab, scratch);
            tryVerify(() => editTab.connected && !editTab.busy, 20000);
            editTab.navigate(base);
            tryVerify(() => editTab.remotePath === base && !editTab.busy, 20000);
            const status = editTab.status;

            function complete(text) {
                completions.clear();
                editTab.complete_path(7, text);
                verify(!editTab.busy, "completion leaves the pane alone");
                tryCompare(completions, "count", 1, 20000);
                const [request, common, matches] = completions.signalArguments[0];
                compare(request, 7);
                return [common, Array.from(matches)];
            }
            compare(complete(base + "/M"), [base + "/M", [base + "/Movies", base + "/Music"]]);
            compare(complete(base + "/mu"), [base + "/Music", [base + "/Music"]]);
            compare(complete("Movies/"), ["Movies/New", ["Movies/New"]]);
            compare(complete("Sh"), ["Shows", ["Shows"]], "a link to a folder");
            compare(complete(base + "/."), [base + "/.hidden", [base + "/.hidden"]]);
            compare(complete(base + "/missing/x"), ["", []]);
            compare(editTab.status, status);

            // A newer request replaces one still waiting, and disconnecting drops it.
            completions.clear();
            editTab.complete_path(8, base + "/Mo");
            editTab.complete_path(9, base + "/Mu");
            tryVerify(() => completions.count > 0 && completions.signalArguments[completions.count - 1][0] === 9, 20000);
            completions.clear();
            editTab.complete_path(10, base + "/Mo");
            editTab.disconnect();
            wait(300);
            compare(completions.count, 0);
            editTab.complete_path(11, base + "/Mo");
            compare(completions.signalArguments[0][0], 11, "answers at once without a connection");
            files.remove(base);
        }

        function test_remoteEditRoundTrip() {
            const scratch = files.scratch();
            const remoteFile = root.fixture + "/remote/edit me\there.txt";
            verify(files.write(remoteFile, "first line\n"));
            editQueue.initialize_queue(scratch + "/queue");
            tryVerify(() => editQueue.queueReady, 20000, "the queue opens");
            root.connect(editTab, scratch);
            tryVerify(() => editTab.connected && root.entryId(editRemote, "edit me\there.txt") !== "", 20000,
                      "connected and listed the remote folder");

            // The "editor" appends a line, like saving in a real editor.
            const script = scratch + "/fake editor.sh";
            verify(files.write(script, "#!/bin/sh\nsleep 1.2\nprintf 'edited in \"%s\"\\n' \"$2\" >> \"$1\"\n"));
            verify(files.makeExecutable(script));
            const settings = { editorMode: 0, useAssociations: false, associations: "txt \"" + script + "\" %f \"two words\"" };

            // Opening an editor must leave unrelated uploads paused.
            disk.navigate(scratch);
            tryVerify(() => !disk.busy && disk.path.length > 0);
            const paused = root.randomName("paused-upload");
            verify(files.makeFile(scratch + "/" + paused, 512 * 1024));
            editQueue.apply_transfer_settings(1, 1, 1, "ask", "ask");
            verify(editQueue.apply_transfer_options(true, 64, 1, 0, "_", false));
            editQueue.queue_selection(editTab, disk, [scratch + "/" + paused], "external", true, "");
            tryVerify(() => editQueue.transfersRunning && !editQueue.queueSaving
                      && Number(editQueue.progressRows[editQueue.transferRows[0]?.id]?.bytes) > 0, 10000);
            editQueue.process_queue(false);
            tryVerify(() => !editQueue.transfersWorking && editQueue.transfersRunning, 10000);

            // Edit → download into a folder of its own.
            const directory = editor.newDirectory();
            verify(directory && files.entries(directory).length === 0, "an empty edit folder is made");
            editQueue.set_auto_remove_successful(true);
            const reply = editQueue.edit_remote_file(editTab, root.entryId(editRemote, "edit me\there.txt"), directory);
            verify(editQueue.queueSaving);
            verify(reply.edit && reply.job && reply.local, "the download is queued");
            compare(reply.local, directory + "/edit me\there.txt", "the copy keeps spaces and a tab in the remote name");
            tryVerify(() => completed.count === 1 && completed.signalArguments[0][2] === reply.job, 20000, "the download finishes");
            verify(!editQueue.processing);
            tryVerify(() => !editQueue.queueSaving && editQueue.queuedTransfers.length === 1
                      && !editQueue.transferRows.some(row => row.id === reply.job), 10000);
            verify(!files.exists(root.fixture + "/remote/" + paused));
            tryVerify(() => !editQueue.queueSaving);
            verify(!editQueue.transfersWorking && editQueue.transfersRunning);
            compare(readyPaths, [reply.local], "the editor receives the complete path");
            compare(files.read(reply.local), "first line\n");


            // Open with the association and watch, as Main.qml does after the download.
            editor.watch(reply.local);
            compare(editor.open(reply.local, settings), "", "the associated program starts");
            modified.wait(10000);
            wait(1500);
            compare(modified.count, 1, "the change is reported once");
            compare(modified.signalArguments[0][0], reply.local);
            compare(files.read(reply.local), "first line\nedited in \"two words\"\n", "the program got the file and the quoted argument");


            // No drops only this change: the next save asks again.
            editQueue.edited_file_changed(reply.local);
            editQueue.decline_edit(editQueue.edit_prompt().edit, false);
            verify(!editQueue.edit_prompt());
            editQueue.edited_file_changed(reply.local);
            compare(editQueue.edit_prompt().edit, reply.edit, "the change belongs to this edit");
            const upload = editQueue.upload_edited_file(reply.edit, false);
            verify(upload, "the upload is queued");
            tryVerify(() => completed.count === 2 && completed.signalArguments[1][0] === "upload"
                      && completed.signalArguments[1][1] === 1 && completed.signalArguments[1][2] === upload, 20000,
                      "the upload finishes and names this tab");
            compare(files.read(remoteFile), files.read(reply.local), "the server has the edited file");
            verify(uploadedNames.length === 1 && discardedPaths.length === 0
                   && editQueue.editedNames.length === 1, "the copy stays open for more changes");
            tryVerify(() => !editQueue.queueSaving && !editQueue.transfersWorking && editQueue.transfersRunning);
            verify(!files.exists(root.fixture + "/remote/" + paused));
            editQueue.stop_and_remove_all();
            tryVerify(() => !editQueue.queueSaving && !editQueue.transfersRunning && !editQueue.transferRows.length, 10000);
            verify(editQueue.apply_transfer_options(false, 64, 1, 0, "_", false));

            // The file is known as already open, and starting anew drops the unsent changes.
            verify(files.write(reply.local, "unsent"));
            editQueue.edited_file_changed(reply.local);
            const known = editQueue.existing_edit(editTab, root.entryId(editRemote, "edit me\there.txt"));
            compare(known.edit, reply.edit);
            verify(known.downloaded && known.canReopen && known.canDiscard);
            const anew = editor.newDirectory();
            verify(editQueue.edit_again(reply.edit, anew));
            compare(discardedPaths, [reply.local]);
            const copyPath = anew + "/edit me\there.txt";
            tryVerify(() => readyPaths.includes(copyPath), 10000);
            compare(files.read(copyPath), files.read(remoteFile));
            verify(!editQueue.edit_prompt() && editQueue.editedNames.length === 1);
            verify(!editQueue.edit_again(reply.edit, anew), "the old edit is over");

            // Finish editing, without uploading.
            verify(files.write(copyPath, "unsent"));
            editQueue.edited_file_changed(copyPath);
            editQueue.decline_edit(editQueue.edit_prompt().edit, true);
            verify(discardedPaths.includes(copyPath) && !editQueue.editedNames.length);
            verify(!editQueue.existing_edit(editTab, root.entryId(editRemote, "edit me\there.txt")));
            editor.discard(copyPath);
            readyPaths = readyPaths.slice(0, 1);
            editor.discard(reply.local);
            verify(!files.exists(directory), "discarding removes the copy and its folder");

            // Same-size remote changes still need explicit conflict resolution.
            const next = editQueue.edit_remote_file(editTab, root.entryId(editRemote, "edit me\there.txt"), editor.newDirectory());
            tryVerify(() => readyPaths.length === 2, 10000);
            const external = "x".repeat(files.read(remoteFile).length);
            verify(files.write(remoteFile, external));
            verify(files.write(next.local, "my revision"));
            editQueue.edited_file_changed(next.local);
            verify(editQueue.upload_edited_file(next.edit, false));
            tryVerify(() => editQueue.transferRows[0]?.canResolve, 10000);
            compare(files.read(remoteFile), external);
            compare(files.read(next.local), "my revision");
            editQueue.resolve_transfer(editQueue.transferRows[0].id, "skip", "", false);
            tryVerify(() => !editQueue.queueSaving);
            // Keep editing after a rename. Both the digest and destination must follow it.
            const copy = root.randomName("renamed-");
            const renamed = root.fixture + "/remote/" + copy;
            verify(files.remove(next.local));
            const retry = editQueue.upload_edited_file(next.edit, false);
            verify(retry);
            tryVerify(() => editQueue.transferRows.some(row => row.id === retry && row.canRetry), 10000);
            verify(files.write(next.local, "my revision"));
            verify(!editQueue.processing);
            editQueue.retry_transfer(retry);
            tryVerify(() => editQueue.transferRows.some(row => row.id === retry && row.canResolve), 10000);
            editQueue.resolve_transfer(retry, "rename", copy, false);
            tryVerify(() => !editQueue.queueSaving && uploadedNames.includes(copy), 10000);
            compare(files.read(renamed), "my revision");
            const revision = "z".repeat(8192);
            verify(editQueue.apply_transfer_options(true, 64, 4, 0, "_", false));
            verify(files.write(next.local, revision));
            editQueue.edited_file_changed(next.local);
            compare(editQueue.edit_prompt().name, copy);
            const last = editQueue.upload_edited_file(next.edit, false);
            verify(last);
            tryVerify(() => editQueue.progressRows[last]?.status === "Transferring" && !editQueue.processing, 10000);
            tryVerify(() => !editQueue.queueSaving && uploadedNames.filter(name => name === copy).length === 2, 10000);
            compare(files.read(renamed), revision);
            compare(files.read(remoteFile), external);

            // Deleted elsewhere: the next refresh ends the edit, without asking about its changes.
            verify(files.write(next.local, "unsent"));
            editQueue.edited_file_changed(next.local);
            editTab.refresh();
            tryVerify(() => !editTab.busy);
            compare(endedEdits, [], "the file is still there");
            verify(files.remove(renamed));
            editTab.refresh();
            tryCompare(endedEdits, "length", 1);
            compare(endedEdits[0], next.edit);
            verify(!editQueue.edit_prompt() && !editQueue.upload_edited_file(next.edit, false));
            compare(files.read(next.local), "unsent");
            editor.discard(next.local);

            // Deleted elsewhere and not refreshed: the upload finds out, and does not bring it back.
            const names = [root.randomName("gone-"), root.randomName("gone-")];
            for (const name of names) verify(files.write(root.fixture + "/remote/" + name, "short lived"));
            editTab.refresh();
            tryVerify(() => names.every(name => root.entryId(editRemote, name) !== ""), 10000);
            const opened = [];
            for (const name of names) {
                const count = readyPaths.length;
                opened.push(editQueue.edit_remote_file(editTab, root.entryId(editRemote, name), editor.newDirectory()));
                tryVerify(() => readyPaths.length === count + 1, 10000);
            }
            verify(files.remove(root.fixture + "/remote/" + names[0]));
            verify(files.write(opened[0].local, "unsent"));
            const late = editQueue.upload_edited_file(opened[0].edit, false);
            verify(late);
            tryCompare(endedEdits, "length", 2, 10000);
            compare(endedEdits[1], opened[0].edit);
            verify(!files.exists(root.fixture + "/remote/" + names[0]));
            compare(files.entries(root.fixture + "/remote").filter(name => name.includes("fileclaw") || name.includes(".part")), []);

            // Deleted in FileClaw.
            verify(files.write(opened[1].local, "unsent"));
            editQueue.edited_file_changed(opened[1].local);
            editTab.delete_entries([root.entryId(editRemote, names[1])]);
            tryCompare(endedEdits, "length", 3, 10000);
            compare(endedEdits[2], opened[1].edit);
            verify(!editQueue.edit_prompt());
            tryVerify(() => !editTab.busy);
            root.checkLinks(this, disk, diskModel, root.fixture + "/local", id => disk.file_path(id) !== "", localLinks);
            root.checkLinks(this, editTab, editRemote, root.fixture + "/remote",
                            id => { const r = editQueue.edit_remote_file(editTab, id, scratch); return r !== undefined && r !== null; },
                            remoteLinks);
            verify(editTab.canReconnect);
            editTab.forget_reconnect();
            verify(!editTab.canReconnect);
            editTab.disconnect();
            verify(!editTab.canReconnect);
            editTab.reconnect();
            verify(!editTab.busy);
            files.remove(remoteFile);
        }
    }

    // A refresh turns the bridges' busy state on and off. Toolbar buttons bound to it flashed
    // disabled and back; the shown state from BusyDelay stays off for a quick refresh.
    TestCase {
        name: "SftpRefresh"

        ConnectionBrowser {
            id: refreshTab
            onHostPromptChanged: if (hostPrompt) accept_host(true, false)
        }
        LocalBrowser { id: refreshDisk }
        BusyDelay { id: remoteShown; busy: refreshTab.busy; immediate: !refreshTab.connected || refreshTab.mutating }
        BusyDelay { id: localShown; busy: refreshDisk.busy }
        SignalSpy { id: remoteBusy; target: refreshTab; signalName: "busyChanged" }
        SignalSpy { id: remoteShownChanges; target: remoteShown; signalName: "shownChanged" }
        SignalSpy { id: localBusy; target: refreshDisk; signalName: "busyChanged" }
        SignalSpy { id: localShownChanges; target: localShown; signalName: "shownChanged" }

        function init() { if (!root.ready) skip(root.skipReason); }

        function test_quickRefreshShowsNoBusyState() {
            const scratch = files.scratch();
            root.connect(refreshTab, scratch);
            tryVerify(() => refreshTab.connected && !refreshTab.busy, 20000, "connected");
            refreshDisk.navigate(root.fixture + "/local");
            tryVerify(() => refreshDisk.path === root.fixture + "/local" && !refreshDisk.busy, 20000, "opened the local folder");
            wait(remoteShown.interval * 2);
            verify(!remoteShown.shown && !localShown.shown);

            for (const [browser, busy, shown] of [[refreshTab, remoteBusy, remoteShownChanges],
                                                  [refreshDisk, localBusy, localShownChanges]]) {
                busy.clear();
                shown.clear();
                const started = Date.now();
                browser.refresh();
                verify(browser.busy, "a refresh is busy while it reads the folder");
                tryVerify(() => !browser.busy, 20000, "the refresh finishes");
                const took = Date.now() - started;
                compare(busy.count, 2, "the bridge's own busy state turned on and off");
                if (took < remoteShown.interval / 2) {
                    wait(remoteShown.interval * 2);
                    compare(shown.count, 0, "a " + took + " ms refresh shows no busy state");
                } else {
                    warn("The refresh took " + took + " ms, too slow to check the delay");
                }
            }
            refreshTab.disconnect();
        }
    }

    TestCase {
        name: "DropDestinations"
        ConnectionBrowser { id: dropQueue }
        ConnectionBrowser {
            id: dropTab
            onHostPromptChanged: if (hostPrompt) accept_host(true, false)
        }
        LocalBrowser { id: dropDisk }
        FileListModel { id: remoteRows; listing: dropTab.listing }
        FileListModel { id: localRows; listing: dropDisk.listing }

        function test_dropWithoutNavigating() {
            if (!root.ready) skip(root.skipReason);
            const scratch = files.scratch();
            const local = scratch + "/source";
            const remote = root.fixture + "/remote/" + root.randomName("drop-") + "/source";
            for (const dir of [remote, local]) {
                verify(files.makeDirectory(dir + "/New folder"));
                verify(files.write(dir + "/sample.txt", dir));
            }
            dropQueue.initialize_queue(scratch + "/queue");
            root.connect(dropTab, scratch);
            tryVerify(() => dropQueue.queueReady && !dropTab.busy && dropTab.connected, 20000);
            dropQueue.attach_session(dropTab, 1);
            dropDisk.navigate(local);
            dropTab.navigate(remote);
            tryVerify(() => root.entryId(localRows, "sample.txt") && root.entryId(remoteRows, "sample.txt") !== "", 20000);
            const upload = root.entryId(localRows, "sample.txt");
            const download = root.entryId(remoteRows, "sample.txt");
            const folder = root.entryId(remoteRows, "New folder");
            const tree = "tree:" + dropTab.treeRows.find(row => row.name === "New folder").nodeId;
            const localFolder = root.entryId(localRows, "New folder");
            compare(dropTab.drop_path(tree), remote + "/New folder");
            compare(dropDisk.drop_path(localFolder), local + "/New folder");
            compare(dropTab.drop_path(download), "");
            compare(dropDisk.drop_path(upload), "");
            compare(dropTab.drop_path(".."), remote.slice(0, remote.lastIndexOf("/")));
            compare(dropDisk.drop_path(".."), scratch);
            function transfer(id, source, target, destination, contents) {
                dropQueue.queue_selection(dropTab, dropDisk, [id], source, true, target);
                tryVerify(() => !dropQueue.queueSaving && !dropQueue.transfersRunning &&
                    files.exists(destination), 20000, "transfer to " + destination);
                compare(files.read(destination), contents);
                compare(dropTab.remotePath, remote);
                compare(dropDisk.path, local);
                verify(files.remove(destination));
            }
            for (const key of [folder, tree, ".."])
                transfer(upload, "local", key, dropTab.drop_path(key) + "/sample.txt", local);
            for (const key of [localFolder, local + "/New folder", ".."])
                transfer(download, "remote", key, dropDisk.drop_path(key) + "/sample.txt", remote);
            transfer(local + "/sample.txt", "external", tree, remote + "/New folder/sample.txt", local);
            dropTab.navigate(remote + "/New folder");
            tryVerify(() => dropTab.remotePath === remote + "/New folder", 20000);
            compare(dropTab.drop_path(tree), "");
            compare(dropTab.drop_path(folder), "");
            dropTab.disconnect();
        }
    }

    // Queue actions: priorities, conflict actions, requeueing, automatic
    // removal and stopping, against an isolated remote folder.
    TestCase {
        name: "SftpPermissions"
        ConnectionBrowser {
            id: modeTab
            onHostPromptChanged: if (hostPrompt) accept_host(true, false)
        }
        FileListModel { id: modeRows; listing: modeTab.listing }

        // Changing a large folder's contents can be stopped, unlike the short changes.
        function test_cancelStopsRecursion() {
            if (!root.ready) skip(root.skipReason);
            const folder = root.fixture + "/remote/" + root.randomName("modes-");
            verify(files.makeDirectory(folder + "/big") && files.fill(folder + "/big", 3000, 0));
            root.connect(modeTab, files.scratch());
            tryVerify(() => modeTab.connected && !modeTab.busy, 20000);
            modeTab.navigate(folder);
            tryVerify(() => !modeTab.busy && root.entryId(modeRows, "big") !== "", 20000);
            const change = recurse => {
                modeTab.choose_permissions([root.entryId(modeRows, "big")]);
                modeTab.change_permissions("u+x", recurse, true, true);
                verify(modeTab.mutating);
                compare(modeTab.stoppable, recurse);
                modeTab.cancel();
                tryVerify(() => !modeTab.busy && !modeTab.mutating, 20000);
                verify(!modeTab.stoppable);
            };
            change(true);
            const changed = /^Stopped · Changed permissions of (\d+) entr/.exec(modeTab.status);
            verify(changed && Number(changed[1]) < 3000, modeTab.status);
            compare(files.mode(folder + "/big/f2999.txt").slice(0, 2), "06");
            change(false);
            verify(modeTab.status.startsWith('Changed permissions of "big" to 07'), modeTab.status);
            modeTab.disconnect();
            files.remove(folder);
        }
    }

    TestCase {
        name: "SftpQueue"

        ConnectionBrowser { id: queue }
        ConnectionBrowser {
            id: queueTab
            onHostPromptChanged: if (hostPrompt) accept_host(true, false)
        }
        LocalBrowser { id: queueLocal }
        SignalSpy { id: conflicts; target: queue; signalName: "transferConflict" }
        SignalSpy { id: destinations; target: queue; signalName: "destinationChanged" }
        SignalSpy { id: finished; target: queue; signalName: "queueFinished" }
        // The queue pane, reading the rows the bridge publishes for each tab.
        TransferQueue {
            id: queueView
            width: 600; height: 200
            bridge: queue
            canPrompt: false
            processAction: Controls.Action {}
        }

        function init() { if (!root.ready) skip(root.skipReason); }

        function ids(category) {
            return queue.transferRows.filter(row => row.category === category).map(row => row.id);
        }

        function test_queueActions() {
            const scratch = files.scratch();
            const remote = root.fixture + "/remote/" + root.randomName("queue-");
            verify(files.makeDirectory(remote));
            queue.initialize_queue(scratch + "/queue");
            root.connect(queueTab, scratch);
            tryVerify(() => queue.queueReady && !queueTab.busy && queueTab.connected, 20000, "connected");
            queueTab.navigate(remote);
            tryVerify(() => queueTab.remotePath === remote, 20000, "isolated remote directory");
            const one = scratch + "/one", two = scratch + "/two", three = scratch + "/three";
            verify(files.makeFile(one, 512 * 1024) && files.makeFile(two, 512 * 1024));
            queueLocal.navigate(scratch);
            tryVerify(() => !queueLocal.busy, 20000, "local directory ready");

            queue.queue_selection(queueTab, queueLocal, [one, two], "external", false, "");
            verify(queue.queueSaving);
            tryVerify(() => !queue.queueSaving && ids("queued").length === 2, 20000, "queued two files");
            compare(queueView.waiting, 2);
            verify(queue.transferRows.every(row => row.status === "Waiting for the original site"));
            queue.attach_session(queueTab, 1);
            queue.attach_session(queueTab, 2);
            verify(queue.transferRows.every(row => row.status === "Queued"),
                   "a repeated site updates every cached row");
            queue.set_transfer_conflict_action([ids("queued")[0]], "skip");
            tryVerify(() => !queue.queueSaving && queue.transferRows[0].conflictAction === "skip");
            compare(queue.transferRows[1].conflictAction, "ask");
            queue.set_transfer_priorities(ids("queued"), "high");
            tryVerify(() => !queue.queueSaving && queue.transferRows.every(row => row.priority === "high"));
            queue.cancel_transfer(ids("queued")[0]);
            tryVerify(() => !queue.queueSaving && ids("failed").length === 1);
            queue.requeue_transfers(ids("failed"));
            tryVerify(() => ids("queued").length === 2, 20000, "reset a cancelled job");
            verify(queue.transferRows.every(row => row.conflictAction === "ask"));
            // Dispatch must wake after the last write fails validation.
            queue.set_transfer_priorities(ids("queued"), "high");
            queue.retry_transfer("00000000-0000-0000-0000-000000000001");
            verify(queue.queueSaving);
            queue.process_queue(true);
            tryVerify(() => !queue.queueSaving && queue.transferError.includes("no longer available"));
            tryVerify(() => ids("successful").length === 2 && finished.count === 1, 20000, "one completion per batch");
            compare(destinations.count, 4);
            compare(destinations.signalArguments.map(args => args[1]).sort(), [1, 1, 2, 2]);
            verify(destinations.signalArguments.every(args => args[0] && args[2] === remote));
            compare(queueView.waiting, 0);
            compare(queueView.rowsIn("successful").map(row => row.id).sort(), ids("successful").sort());
            queue.process_queue(false);
            queue.requeue_transfers(ids("successful"));
            tryVerify(() => ids("queued").length === 2, 20000, "requeued successful files");
            verify(files.remove(remote + "/one") && files.remove(remote + "/two"));
            queue.set_auto_remove_successful(true);
            queue.process_queue(true);
            tryVerify(() => queue.transferRows.length === 0 && finished.count === 2, 20000, "automatically removed successful rows");

            verify(queue.apply_transfer_options(true, 1, 1, 0, "_", false));
            tryVerify(() => !queue.queueSaving && queue.speedLimits);
            verify(files.copy(one, three));
            queue.queue_selection(queueTab, queueLocal, [three], "external", true, "");
            tryVerify(() => queue.transfersRunning, 20000, "started a throttled upload");
            queue.queue_selection(queueTab, queueLocal, [one, two], "external", false, "");
            queue.stop_and_remove_all();
            tryVerify(() => !queue.transfersRunning && queue.transferRows.length === 0, 20000,
                      "stopped and removed active and waiting jobs");
            compare(finished.count, 2);
            verify(files.exists(remote + "/one") && files.exists(one));

            // A running transfer shows its elapsed time and bytes, and removing it stops it.
            const four = scratch + "/four";
            verify(files.copy(one, four));
            queue.process_queue(true);
            queue.queue_selection(queueTab, queueLocal, [four], "external", true, "");
            tryVerify(() => queue.transfersRunning, 20000, "started another throttled upload");
            tryVerify(() => Number(queueView.current(queue.transferRows[0])?.elapsed) >= 2, 20000, "elapsed time ticks");
            tryVerify(() => Number(queueView.current(queue.transferRows[0])?.bytes) > 0, 20000, "bytes reported");
            queueView.sortColumn = 5;
            const stableRows = queueView.layoutRows;
            const activeRow = stableRows[0];
            tryVerify(() => Number(queueView.current(activeRow).bytes) > 0, 10000);
            verify(queueView.layoutRows === stableRows);
            queueView.sortColumn = -1;
            verify(queue.transfersWorking);
            queue.process_queue(false);
            tryVerify(() => !queue.transfersWorking && queue.transfersRunning, 10000, "paused workers allow sleep");
            queue.process_queue(true);
            tryVerify(() => queue.transfersWorking, 10000, "resume inhibits sleep");
            // Starting at once keeps normal priority, and a running transfer's can be changed.
            compare(queue.transferRows[0].priority, "normal");
            verify(queue.transferRows[0].canPrioritize);
            queue.set_transfer_priorities([queue.transferRows[0].id], "highest");
            tryVerify(() => queue.transferRows[0].priority === "highest", 20000, "raised a running transfer");
            queue.remove_transfers([queue.transferRows[0].id]);
            tryVerify(() => !queue.transfersRunning && queue.transferRows.length === 0, 20000,
                      "removed a running transfer");

            conflicts.clear();
            // A real conflict carries both sides' size and time, and "if different size" skips
            // a file of the same size.
            verify(!queue.apply_transfer_options(false, 0, 0, 0, "_", false));
            tryVerify(() => !queue.queueSaving && queue.speedLimits);
            verify(queue.apply_transfer_options(false, 1, 1, 0, "_", false));
            tryVerify(() => !queue.queueSaving && !queue.speedLimits);
            queue.queue_selection(queueTab, queueLocal, [one], "external", true, "");
            tryVerify(() => queue.transferRows[0]?.canResolve, 20000, "a destination conflict");
            const conflicted = queue.transferRows[0];
            tryCompare(conflicts, "count", 1);
            const prompt = conflicts.signalArguments[0];
            compare(prompt[0], conflicted.id);
            compare(prompt[1], conflicted.destination);
            compare(prompt[2], true);
            compare(prompt[4], conflicted.source);
            compare(conflicted.sourceSize, String(512 * 1024));
            compare(conflicted.targetSize, String(512 * 1024));
            verify(Number(conflicted.sourceModified) > 0 && Number(conflicted.targetModified) > 0);
            const beforeSkip = finished.count;
            queue.resolve_transfer_with_rule(conflicted.id, "size", "queue");
            // The final conflict is resolved while an unrelated settings write remains.
            queue.apply_transfer_settings(2, 1, 1, "ask", "ask");
            verify(queue.queueSaving);
            tryVerify(() => !queue.queueSaving && queue.transferLimit === 2);
            tryVerify(() => queue.transferRows[0]?.status === "Skipped", 20000, "skipped the same size");
            compare(finished.count, beforeSkip + 1);
            compare(queue.clear_queue(), 0);
            verify(queue.queueSaving);
            tryVerify(() => !queue.queueSaving && !queue.transferRows.length);
            compare(finished.count, beforeSkip + 1);

            // A failed transfer says why in its tab's message log, whatever the debug level.
            const problems = () => queueTab.messageLog.split("\n").filter(line => /^(Error|Warning):/.test(line));
            compare(problems(), []);
            const five = scratch + "/five";
            verify(files.copy(one, five) && files.setMode(remote, 0o555));
            queue.queue_selection(queueTab, queueLocal, [five], "external", true, "");
            tryVerify(() => ids("failed").length === 1, 20000, "a locked folder");
            verify(files.setMode(remote, 0o755));
            compare(problems().length, 1);
            verify(problems()[0].startsWith(`Error:    Could not upload "${five}" · `), problems()[0]);
            verify(problems()[0].endsWith("Permission denied"), problems()[0]);
            queueTab.disconnect();
            files.remove(remote);
        }
    }

    // Settings → Debug: debug levels and raw directory listings in a tab's message log.
    TestCase {
        name: "SftpDebugLog"

        ConnectionBrowser {
            id: debugTab
            onHostPromptChanged: if (hostPrompt) accept_host(true, false)
        }
        FileListModel { id: debugRemote; listing: debugTab.listing; ownerNames: true }

        function init() { if (!root.ready) skip(root.skipReason); }

        function has(pattern) { return new RegExp(pattern, "m").test(debugTab.messageLog); }
        function count(text) { return debugTab.messageLog.split(text).length - 1; }

        function test_debugLog() {
            const scratch = files.scratch();
            files.remove(root.fixture + "/remote/made by debug test");
            const preview = root.fixture + "/remote/preview-link";
            verify(files.symlink("download.txt", preview));
            debugTab.set_debug_options(3, true);
            root.connect(debugTab, scratch);
            tryVerify(() => has("^Response: \\d+ entries in \\d+ ms$"), 20000, "a listing is logged with its result");
            tryVerify(() => has("^Listing:  -rw.* download\\.txt$"), 20000, "raw listing lines come from the server");
            verify(has("^Trace:    Connecting to 127\\.0\\.0\\.1:"), "Info: the connection step");
            verify(has("^Trace:    Server host key ssh-ed25519 SHA256:"), "Info: the server's host key");
            verify(has("^Trace:    Authenticating as \\S+ with the key file client_key$"), "Info: how it authenticates");
            verify(has("^Trace:    TCP connection from 127\\.0\\.0\\.1:\\d+ to 127\\.0\\.0\\.1:"), "Verbose: the TCP addresses");
            verify(has("^Command:  ls \"\\.\"$"), "the listing command");
            verify(has("^Status:   Connected"), "status messages are still there");
            verify(!has("^Debug:"), "no library messages below Debug");

            // The Owner/Group column: names from the server's listing line, IDs from the attributes.
            tryVerify(() => root.entryId(debugRemote, "download.txt") !== "", 20000);
            const row = root.entries(debugRemote).find(entry => entry.name === "download.txt");
            const download = root.fixture + "/remote/download.txt";
            compare(row.ownerNames, files.ownerNames(download), "rows have the owner and group names");
            compare(row.owner, files.ownerIds(download), "rows have the numeric IDs");

            const previewId = root.entryId(debugRemote, "preview-link", "Link");
            verify(previewId !== "");
            const beforePreview = debugTab.status;
            debugTab.resolve_link(previewId, true);
            wait(150);
            compare(debugTab.status, beforePreview);
            verify(!debugTab.messageLog.includes("Previewing symbolic link"));
            // Session-specific SFTP messages at Debug; the agent client and raw packet traces never appear.
            debugTab.set_debug_options(4, false);
            debugTab.resolve_link(previewId, true);
            tryVerify(() => has("^Debug:    Previewing symbolic link "), 10000);
            compare(debugTab.status, beforePreview);
            files.remove(preview);
            const before = count("\n");
            debugTab.create_directory(debugTab.revision, "made by debug test");
            tryVerify(() => has("^Command:  mkdir \".*/made by debug test\"$"), 20000, "folder commands are logged");
            tryVerify(() => has("^Debug:    SFTP READDIR · [0-9]+ entries in [0-9]+ µs"), 20000, "Debug shows this session’s directory read");
            verify(!has("^Debug:.*agent") && !has("packet_length|writing, seqn|read_exact|buf.len"), "no agent or packet-buffer records");
            verify(count("\n") > before, "the log grows");
            tryVerify(() => !debugTab.mutating && !debugTab.busy, 20000, "the folder change finishes");
            debugTab.create_file(debugTab.revision, "made by debug test.txt");
            tryVerify(() => has("^Command:  touch \".*/made by debug test.txt\"$"), 20000, "file commands are logged");
            tryVerify(() => !debugTab.mutating && !debugTab.busy, 20000, "the file change finishes");
            verify(files.exists(root.fixture + "/remote/made by debug test.txt"), "the empty file is on the server");
            compare(files.read(root.fixture + "/remote/made by debug test.txt"), "");

            verify(debugTab.messageLog.includes('Status:   Created folder "made by debug test"'));
            verify(debugTab.messageLog.includes('Status:   Created file "made by debug test.txt"'));
            // Back to None: new commands are not logged, earlier lines stay until cleared.
            debugTab.set_debug_options(0, false);
            const commands = count("Command:");
            debugTab.refresh();
            tryVerify(() => has("^Status:   Listed \".*/remote\" · \\d+ entries$") && count("Status:   Listed ") >= 2, 20000,
                      "the refresh finishes");
            compare(count("Command:"), commands, "None adds no debug lines");
            debugTab.clear_message_log();
            compare(debugTab.messageLog, "", "Clear message log empties it");
            debugTab.disconnect();
            files.remove(root.fixture + "/remote/made by debug test");
            files.remove(root.fixture + "/remote/made by debug test.txt");
        }
    }
}
