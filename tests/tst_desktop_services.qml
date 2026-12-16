import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing

// The desktop objects Main.qml is given: the local folder tree, desktop
// services and View/Edit. Nothing here starts a desktop program.
TestCase {
    name: "DesktopServices"

    TestFiles { id: files }
    LocalFilesystem { id: tree }
    DesktopServices { id: services }
    FileEditor { id: editor }
    SignalSpy { id: browsed; target: tree; signalName: "browseChanged" }
    SignalSpy { id: modified; target: editor; signalName: "modified" }

    function test_folderTree() {
        const scratch = files.scratch();
        verify(files.makeDirectory(scratch + "/inner/deeper"));
        verify(files.write(scratch + "/inner/file.txt", "x"));
        tree.setShowHidden(false);
        verify(tree.navigate(scratch));
        compare(tree.browsePath, scratch);
        verify(browsed.count >= 1);
        verify(tree.navigate("inner"), "relative to the folder being browsed");
        compare(tree.browsePath, scratch + "/inner");
        verify(tree.navigate("../inner/./deeper/.."), "dots are cleaned");
        compare(tree.browsePath, scratch + "/inner");
        verify(!tree.navigate("file.txt"), "a file is not a folder");
        verify(!tree.navigate("missing"));
        compare(tree.browsePath, scratch + "/inner");
        compare(tree.pathForIndex(tree.browseIndex), scratch + "/inner");
        compare(tree.pathForIndex(tree.index(-1, -1)), "");

        // The tree skips the desktop's file types, which cost a MIME lookup per entry, but
        // still names a type: with an empty one Qt leaves entries out of the tree.
        for (const name of ["alpha", "beta", "gamma"])
            verify(files.makeDirectory(scratch + "/listed/" + name));
        verify(files.write(scratch + "/listed/notes.txt", "x"));
        verify(tree.navigate(scratch + "/listed"));
        tryVerify(() => tree.rowCount(tree.browseIndex) === 3, 5000, "the three subfolders and no file");
        compare(tree.data(tree.index(0, 2, tree.browseIndex)), "Folder");
    }

    function test_services() {
        compare(services.fileType("notes.txt"), "Plain text document");
        compare(services.fileType("no-type-here"), "");
        verify(services.fileIcon("notes.txt").length > 0);
        // Like Dolphin, the file type's icon, never the icon of the app that opens it.
        verify(["text-plain", "text-x-generic", "unknown"].includes(services.fileIcon("notes.txt")));
        const languages = services.languages();
        compare(languages[0].code, "en_US");
        compare(languages[0].name, "English (en_US)");
        verify(services.runQueueCommand("true"));
        verify(!services.runQueueCommand(""));
        verify(!services.runQueueCommand("fileclaw-no-such-program"));
    }

    function test_viewEdit() {
        const directory = editor.newDirectory();
        verify(directory.length > 0);
        compare(files.entries(directory), []);
        const copy = directory + "/edit me\there.txt";
        verify(files.write(copy, "first line\n"));
        // The "editor" appends a line, like saving in a real editor.
        const script = files.scratch() + "/fake editor.sh";
        verify(files.write(script, "#!/bin/sh\nsleep 1.2\nprintf 'edited in \"%s\" from %s\\n' \"$2\" \"$(basename \"$PWD\")\" >> \"$1\"\n"));
        verify(files.makeExecutable(script));
        const settings = { editorMode: 0, useAssociations: false, associations: "txt \"" + script + "\" %f \"two words\"" };

        editor.watch(copy);
        compare(editor.open(copy, settings), "");
        modified.wait(10000);
        wait(2500);
        compare(modified.count, 1, "the change is reported once");
        compare(modified.signalArguments[0][0], copy);
        const folder = directory.split("/").pop();
        compare(files.read(copy), "first line\nedited in \"two words\" from " + folder + "\n",
                "the program gets the file and the quoted argument, in the file's folder");

        compare(editor.open(copy, { editorMode: 2, customEditor: "fileclaw-missing --x", useAssociations: false }),
                "The program fileclaw-missing could not be found.");
        verify(files.symlink(copy, copy + ".lnk"));
        compare(editor.open(copy + ".lnk", settings), "To edit a linked file, open the target file directly.");
        compare(editor.checkAssociations("ini\n"), "Line 1 needs an extension followed by a command.");
        compare(editor.checkCommand("sh -c true"), "");

        editor.discard(copy);
        verify(!files.exists(directory), "discarding removes the copy and its folder");
        editor.discard(script);
        verify(files.exists(script), "files outside the edit folder are never removed");
    }
}
