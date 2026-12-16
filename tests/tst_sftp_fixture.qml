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

        resolvedSpy.clear();
        browser.resolve_link(entryId(model, "file.txt", "Link"), false);
        resolvedSpy.wait(20000);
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
            test.compare(files.linkTarget(folder + "/renamed-" + name), destination, "rename moved only the link");
            test.verify(!files.exists(folder + "/" + name));
        }
        browser.delete_entries(links.map(([name]) => entryId(model, "renamed-" + name, "Link")));
        test.tryVerify(() => idle() && files.entries(folder).length === 1, 20000);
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
        }
        ConnectionBrowser {
            id: editTab
            onConnectedChanged: if (connected) editQueue.attach_session(editTab, 1)
            onHostPromptChanged: if (hostPrompt) accept_host(true, false)
        }
        FileListModel { id: editRemote; listing: editTab.listing }
        LocalBrowser { id: disk }
        FileListModel { id: diskModel; listing: disk.listing }
        FileEditor { id: editor }
        SignalSpy { id: completed; target: editQueue; signalName: "transferCompleted" }
        SignalSpy { id: modified; target: editor; signalName: "modified" }
        SignalSpy { id: remoteLinks; target: editTab; signalName: "linkResolved" }
        SignalSpy { id: localLinks; target: disk; signalName: "linkResolved" }
        property var readyPaths: []
        property var discardedPaths: []
        property var uploadedNames: []

        function init() { if (!root.ready) skip(root.skipReason); }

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

            // Edit → download into a folder of its own.
            const directory = editor.newDirectory();
            verify(directory && files.entries(directory).length === 0, "an empty edit folder is made");
            editQueue.set_auto_remove_successful(true);
            const reply = editQueue.edit_remote_file(editTab, root.entryId(editRemote, "edit me\there.txt"), directory);
            verify(reply.edit && reply.job && reply.local, "the download is queued");
            compare(reply.local, directory + "/edit me\there.txt", "the copy keeps spaces and a tab in the remote name");
            tryVerify(() => completed.count === 1 && completed.signalArguments[0][2] === reply.job, 20000, "the download finishes");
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

            // Yes on "File has changed" with Finish editing ticked.
            editQueue.edited_file_changed(reply.local);
            compare(editQueue.edit_prompt().edit, reply.edit, "the change belongs to this edit");
            const upload = editQueue.upload_edited_file(reply.edit, true);
            verify(upload, "the upload is queued");
            tryVerify(() => completed.count === 2 && completed.signalArguments[1][0] === "upload"
                      && completed.signalArguments[1][1] === 1 && completed.signalArguments[1][2] === upload, 20000,
                      "the upload finishes and names this tab");
            compare(files.read(remoteFile), files.read(reply.local), "the server has the edited file");
            verify(uploadedNames.length === 1 && discardedPaths.length === 1 && discardedPaths[0] === reply.local
                   && editQueue.editedNames.length === 0, "only a published upload finishes the edit");
            editor.discard(discardedPaths[0]);
            verify(!files.exists(directory), "finishing removes the copy and its folder");
            compare(editQueue.upload_edited_file(reply.edit, false), "", "a finished edit cannot be uploaded again");

            root.checkLinks(this, disk, diskModel, root.fixture + "/local", id => disk.file_path(id) !== "", localLinks);
            root.checkLinks(this, editTab, editRemote, root.fixture + "/remote",
                            id => { const r = editQueue.edit_remote_file(editTab, id, scratch); return r !== undefined && r !== null; },
                            remoteLinks);
            editTab.disconnect();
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

    // Queue actions: priorities, conflict actions, requeueing, automatic
    // removal and stopping, against an isolated remote folder.
    TestCase {
        name: "SftpQueue"

        ConnectionBrowser { id: queue }
        ConnectionBrowser {
            id: queueTab
            onHostPromptChanged: if (hostPrompt) accept_host(true, false)
        }
        LocalBrowser { id: queueLocal }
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
            queue.attach_session(queueTab, 1);
            const one = scratch + "/one", two = scratch + "/two", three = scratch + "/three";
            verify(files.makeFile(one, 512 * 1024) && files.makeFile(two, 512 * 1024));
            queueLocal.navigate(scratch);
            tryVerify(() => !queueLocal.busy, 20000, "local directory ready");

            queue.queue_selection(queueTab, queueLocal, [one, two], true, true, false);
            tryVerify(() => ids("queued").length === 2, 20000, "queued two files");
            compare(queueView.waiting, 2);
            queue.set_transfer_conflict_action([ids("queued")[0]], "skip");
            compare(queue.transferRows[0].conflictAction, "skip");
            compare(queue.transferRows[1].conflictAction, "ask");
            queue.set_transfer_priorities(ids("queued"), "high");
            verify(queue.transferRows.every(row => row.priority === "high"));
            queue.cancel_transfer(ids("queued")[0]);
            queue.requeue_transfers(ids("failed"));
            tryVerify(() => ids("queued").length === 2, 20000, "reset a cancelled job");
            verify(queue.transferRows.every(row => row.conflictAction === "ask"));
            queue.process_queue(true);
            tryVerify(() => ids("successful").length === 2 && finished.count === 1, 20000, "one completion per batch");
            compare(queueView.waiting, 0);
            compare(queueView.rowsIn("successful").map(row => row.id).sort(), ids("successful").sort());
            queue.process_queue(false);
            queue.requeue_transfers(ids("successful"));
            tryVerify(() => ids("queued").length === 2, 20000, "requeued successful files");
            verify(files.remove(remote + "/one") && files.remove(remote + "/two"));
            queue.set_auto_remove_successful(true);
            queue.process_queue(true);
            tryVerify(() => queue.transferRows.length === 0 && finished.count === 2, 20000, "automatically removed successful rows");

            queue.apply_transfer_options(true, 1, 1, 0, "_", false);
            verify(files.copy(one, three));
            queue.queue_selection(queueTab, queueLocal, [three], true, true, true);
            tryVerify(() => queue.transfersRunning, 20000, "started a throttled upload");
            queue.queue_selection(queueTab, queueLocal, [one, two], true, true, false);
            queue.stop_and_remove_all();
            tryVerify(() => !queue.transfersRunning && queue.transferRows.length === 0, 20000,
                      "stopped and removed active and waiting jobs");
            compare(finished.count, 2);
            verify(files.exists(remote + "/one") && files.exists(one));

            // A running transfer shows its elapsed time and bytes, and removing it stops it.
            const four = scratch + "/four";
            verify(files.copy(one, four));
            queue.process_queue(true);
            queue.queue_selection(queueTab, queueLocal, [four], true, true, true);
            tryVerify(() => queue.transfersRunning, 20000, "started another throttled upload");
            tryVerify(() => Number(queue.transferRows[0]?.elapsed) >= 2, 20000, "elapsed time ticks");
            tryVerify(() => Number(queue.transferRows[0]?.bytes) > 0, 20000, "bytes reported");
            // Starting at once keeps normal priority, and a running transfer's can be changed.
            compare(queue.transferRows[0].priority, "normal");
            verify(queue.transferRows[0].canPrioritize);
            queue.set_transfer_priorities([queue.transferRows[0].id], "highest");
            tryVerify(() => queue.transferRows[0].priority === "highest", 20000, "raised a running transfer");
            queue.remove_transfers([queue.transferRows[0].id]);
            tryVerify(() => !queue.transfersRunning && queue.transferRows.length === 0, 20000,
                      "removed a running transfer");

            // A real conflict carries both sides' size and time, and "if different size" skips
            // a file of the same size.
            queue.apply_transfer_options(false, 0, 0, 0, "_", false);
            queue.queue_selection(queueTab, queueLocal, [one], true, true, true);
            tryVerify(() => queue.transferRows[0]?.canResolve, 20000, "a destination conflict");
            const conflicted = queue.transferRows[0];
            compare(conflicted.sourceSize, String(512 * 1024));
            compare(conflicted.targetSize, String(512 * 1024));
            verify(Number(conflicted.sourceModified) > 0 && Number(conflicted.targetModified) > 0);
            queue.resolve_transfer_always(conflicted.id, "size", "", true, false);
            tryVerify(() => queue.transferRows[0]?.status === "Skipped", 20000, "skipped the same size");
            queue.remove_transfers([queue.transferRows[0].id]);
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
            verify(!debugTab.diagnosticLog.includes("download.txt"), "debug lines stay out of the redacted diagnostics");

            // The Owner/Group column: names from the server's listing line, IDs from the attributes.
            tryVerify(() => root.entryId(debugRemote, "download.txt") !== "", 20000);
            const row = root.entries(debugRemote).find(entry => entry.name === "download.txt");
            const download = root.fixture + "/remote/download.txt";
            compare(row.ownerNames, files.ownerNames(download), "rows have the owner and group names");
            compare(row.owner, files.ownerIds(download), "rows have the numeric IDs");

            // Library messages at Debug; the agent client and raw packet traces never appear.
            debugTab.set_debug_options(4, false);
            const before = count("\n");
            debugTab.create_directory(debugTab.revision, "made by debug test");
            tryVerify(() => has("^Command:  mkdir \".*/made by debug test\"$"), 20000, "folder commands are logged");
            tryVerify(() => has("^Debug:    russh"), 20000, "Debug shows the SSH library's messages");
            verify(!has("^Debug:.*agent") && !has("packet_length|writing, seqn|read_exact|buf.len"), "no agent or packet-buffer records");
            verify(count("\n") > before, "the log grows");
            tryVerify(() => !debugTab.mutating && !debugTab.busy, 20000, "the folder change finishes");

            // Back to None: new commands are not logged, earlier lines stay until cleared.
            debugTab.set_debug_options(0, false);
            const commands = count("Command:");
            debugTab.refresh();
            tryVerify(() => has("^Status:   Connected · \\d+ remote entries$") && count("Status:   Connected ·") >= 2, 20000,
                      "the refresh finishes");
            compare(count("Command:"), commands, "None adds no debug lines");
            debugTab.clear_message_log();
            compare(debugTab.messageLog, "", "Clear message log empties it");
            debugTab.disconnect();
            files.remove(root.fixture + "/remote/made by debug test");
        }
    }
}
