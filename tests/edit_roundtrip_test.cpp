// Opt-in end-to-end check of View/Edit against the SFTP fixture, through the same calls
// Main.qml makes: download into an edit folder, open with a custom editor, notice the change,
// upload it back, finish editing.
//   bash tools/sftp-fixture.sh 40222   (in another terminal; note the fixture directory)
//   cmake --build build --target edit_roundtrip_test
//   build/edit_roundtrip_test <fixture directory> 40222
#include <QApplication>
#include <QDir>
#include <QEventLoop>
#include <QFile>
#include <QSignalSpy>
#include <QTemporaryDir>
#include <QTimer>
#include <QUrl>
#include <cstdio>

#include "../cpp/fileeditor.h"
#include "fileclaw_bridge/src/lib.cxxqt.h"

static int failures = 0;
static void check(bool ok, const char *what)
{
    std::printf("%s: %s\n", ok ? "PASS" : "FAIL", what);
    if (!ok) ++failures;
}

static bool waitFor(const std::function<bool()> &done, int ms = 20000)
{
    QEventLoop loop;
    QTimer poll;
    QObject::connect(&poll, &QTimer::timeout, &loop, [&] { if (done()) loop.quit(); });
    poll.start(50);
    QTimer::singleShot(ms, &loop, &QEventLoop::quit);
    if (!done()) loop.exec();
    return done();
}

static QString read(const QString &path)
{
    QFile file(path);
    return file.open(QIODevice::ReadOnly) ? QString::fromUtf8(file.readAll()) : QStringLiteral("<missing>");
}

// Exercise the actual selection IDs and mutation calls used by both panels.
template<class Browser, class TryEdit>
static void checkLinks(Browser &browser, const QString &base, TryEdit tryEdit)
{
    QTemporaryDir scratch(base + "/links-XXXXXX");
    if (!scratch.isValid()) {
        check(false, "created an isolated link test folder");
        return;
    }
    const QDir root(scratch.path());
    const QString target = root.filePath("target/nested/keep.txt");
    check(root.mkpath("target/nested"), "created nested target");
    {
        QFile file(target);
        check(file.open(QIODevice::NewOnly | QIODevice::WriteOnly) && file.write("preserve") == 8,
              "created target contents");
    }
    const QList<QPair<QString, QString>> links{
        {"file.txt", target}, {"folder", "target"}, {"chain", "folder/nested/keep.txt"},
        {"broken", "missing"}, {"loop", "loop"}
    };
    for (const auto &[name, dest] : links)
        check(QFile::link(dest, root.filePath(name)), "created test symlink");

    const auto linkId = [&](const QString &name) {
        for (const auto &row : browser.property("rows").toList()) {
            const auto map = row.toMap();
            if (map.value("name") == name && map.value("kind") == "Link")
                return map.value("entryId").toString();
        }
        return QString();
    };
    const auto idle = [&] { return !browser.property("busy").toBool(); };
    browser.navigate(root.path());
    if (!waitFor([&] { return idle() && !linkId("file.txt").isEmpty(); })) {
        check(false, "opened the isolated link test folder");
        return;
    }

    for (const auto &row : browser.property("rows").toList()) {
        const auto map = row.toMap();
        if (map.value("kind") == "Link")
            check(map.value("linkToDirectory").toBool() == (map.value("name") == "folder"),
                  "only the directory link gets a folder icon");
    }

    // Test the editor guard during the brief interval when the resolved source is available.
    bool resolved = false;
    const auto connection = QObject::connect(&browser, &Browser::linkResolved, &browser,
        [&](const QString &id, bool folder) {
            resolved = !folder;
            check(!tryEdit(id), "resolved link cannot be used for View/Edit");
        });
    browser.resolve_link(linkId("file.txt"), false);
    check(waitFor([&] { return resolved && idle(); }), "resolved the file link");
    QObject::disconnect(connection);

    for (const auto &[name, dest] : links) {
        const auto renamed = "renamed-" + name;
        browser.rename_entry(linkId(name), renamed);
        check(waitFor(idle) && !linkId(renamed).isEmpty()
              && QFileInfo(root.filePath(renamed)).readSymLink() == dest
              && !QFileInfo(root.filePath(name)).isSymLink(), "rename moved only the link");
    }
    QStringList ids;
    for (const auto &[name, dest] : links)
        ids.append(linkId("renamed-" + name));
    browser.delete_entries(ids);
    check(waitFor(idle) && root.entryList(QDir::AllEntries | QDir::System | QDir::NoDotAndDotDot)
              == QStringList{"target"}, "batch delete removed only the links");
    check(read(target) == "preserve", "nested target file is intact");
}

int main(int argc, char **argv)
{
    QApplication app(argc, argv);
    if (argc != 3) {
        std::fprintf(stderr, "usage: edit_roundtrip_test <fixture directory> <port>\n");
        return 2;
    }
    const QDir fixture(QString::fromLocal8Bit(argv[1]));
    const auto port = QString::fromLocal8Bit(argv[2]);
    QTemporaryDir scratch;
    const auto remoteFile = fixture.filePath(QStringLiteral("remote/edit me\there.txt"));
    {
        QFile file(remoteFile);
        file.open(QIODevice::WriteOnly);
        file.write("first line\n");
    }

    ConnectionBrowser queueOwner;
    ConnectionBrowser tab;
    queueOwner.initialize_queue(scratch.filePath(QStringLiteral("queue")));
    check(waitFor([&] { return queueOwner.property("queueReady").toBool(); }), "the queue opens");
    QObject::connect(&tab, &ConnectionBrowser::connectedChanged, &tab, [&] {
        if (tab.property("connected").toBool()) queueOwner.attach_session(&tab, 1);
    });
    QObject::connect(&tab, &ConnectionBrowser::hostPromptChanged, &tab, [&] {
        if (!tab.property("hostPrompt").toString().isEmpty()) tab.accept_host(true, false);
    });
    tab.connect_to(QStringLiteral("127.0.0.1"), qEnvironmentVariable("USER"), port,
                   QUrl::fromLocalFile(fixture.filePath(QStringLiteral("client_key"))), true, QString(),
                   scratch.filePath(QStringLiteral("trust")));
    const auto rowId = [&](const QString &name) {
        for (const auto &row : tab.property("rows").toList()) {
            const auto map = row.toMap();
            if (map.value(QStringLiteral("name")).toString() == name) return map.value(QStringLiteral("entryId")).toString();
        }
        return QString();
    };
    check(waitFor([&] { return !rowId(QStringLiteral("edit me\there.txt")).isEmpty(); }), "connected and listed the remote folder");

    FileEditor editor;
    // The "editor" appends a line, like saving in a real editor.
    const auto script = scratch.filePath(QStringLiteral("fake editor.sh"));
    {
        QFile file(script);
        file.open(QIODevice::WriteOnly);
        file.write("#!/bin/sh\nsleep 1.2\nprintf 'edited in \"%s\"\\n' \"$2\" >> \"$1\"\n");
        file.setPermissions(file.permissions() | QFileDevice::ExeOwner);
    }
    const QVariantMap settings{
        {QStringLiteral("editorMode"), 0},
        {QStringLiteral("useAssociations"), false},
        {QStringLiteral("associations"), QStringLiteral("txt \"%1\" %f \"two words\"").arg(script)},
    };

    // Edit → download into a folder of its own.
    const auto directory = editor.newDirectory();
    check(!directory.isEmpty() && QDir(directory).isEmpty(), "an empty edit folder is made");
    QSignalSpy completed(&queueOwner, &ConnectionBrowser::transferCompleted);
    QSignalSpy ready(&queueOwner, &ConnectionBrowser::editReady);
    QSignalSpy discard(&queueOwner, &ConnectionBrowser::discardEdit);
    QSignalSpy uploaded(&queueOwner, &ConnectionBrowser::editUploaded);
    queueOwner.set_auto_remove_successful(true);
    const auto reply = queueOwner.edit_remote_file(&tab, rowId(QStringLiteral("edit me\there.txt")), directory).toMap();
    check(reply.size() == 3, "the download is queued");
    const auto edit = reply.value("edit").toString(), job = reply.value("job").toString(), local = reply.value("local").toString();
    check(local == QDir(directory).filePath(QStringLiteral("edit me\there.txt")), "the copy keeps spaces and a tab in the remote name");
    check(waitFor([&] { return completed.size() == 1 && completed.first().at(2).toString() == job; }), "the download finishes");
    check(ready.size() == 1 && ready.first().first().toString() == local, "the editor receives the complete path");
    check(read(local) == QLatin1String("first line\n"), "the copy has the remote contents");

    // Open with the association and watch, as Main.qml does after the download.
    QSignalSpy modified(&editor, &FileEditor::modified);
    editor.watch(local);
    check(editor.open(local, settings).isEmpty(), "the associated program starts");
    check(waitFor([&] { return modified.count() > 0; }, 10000), "the change is noticed");
    check(modified.count() == 1 && modified.at(0).at(0).toString() == local, "it is reported once, for that file");
    check(read(local) == QLatin1String("first line\nedited in \"two words\"\n"), "the program got the file and the quoted argument");

    // Yes on "File has changed" with Finish editing ticked.
    queueOwner.edited_file_changed(local);
    check(queueOwner.edit_prompt().toMap().value("edit").toString() == edit, "the change belongs to this edit");
    const auto upload = queueOwner.upload_edited_file(edit, true);
    check(!upload.isEmpty(), "the upload is queued");
    check(waitFor([&] { return completed.size() == 2 && completed.last().at(0).toString() == "upload"
                      && completed.last().at(1).toInt() == 1 && completed.last().at(2).toString() == upload; }),
          "the upload finishes and names this tab");
    check(read(remoteFile) == read(local), "the server has the edited file");
    check(uploaded.size() == 1 && discard.size() == 1 && discard.first().first().toString() == local
          && queueOwner.property("editedNames").toStringList().isEmpty(), "only a published upload finishes the edit");
    if (!discard.isEmpty()) editor.discard(discard.first().first().toString());
    check(!QFileInfo::exists(directory), "finishing removes the copy and its folder");
    check(queueOwner.upload_edited_file(edit, false).isEmpty(), "a finished edit cannot be uploaded again");

    // Which program is chosen, with the desktop lookups stubbed.
    FileEditor rules;
    rules.programExists = [](const QString &program) { return program != QLatin1String("missing"); };
    rules.preferredApplication = [](const QString &mime) {
        return mime == QLatin1String("text/plain") ? QStringLiteral("text-editor.desktop")
             : mime == QLatin1String("image/png") ? QStringLiteral("viewer.desktop") : QString();
    };
    const auto pick = [&](const QString &file, QVariantMap options) {
        const auto choice = rules.choose(file, options);
        return choice.kind == FileEditor::Choice::Command ? choice.command.join(QLatin1Char('|'))
             : choice.kind == FileEditor::Choice::Desktop ? choice.service : QStringLiteral("error: ") + choice.error;
    };
    const QVariantMap custom{{QStringLiteral("editorMode"), 2}, {QStringLiteral("customEditor"), QStringLiteral("kate -n")},
                             {QStringLiteral("useAssociations"), true}, {QStringLiteral("associations"), QStringLiteral(".INI kwrite %f --line 1")}};
    check(pick(QStringLiteral("/a/b.ini"), custom) == QLatin1String("kwrite|/a/b.ini|--line|1"), "own associations come first, any case");
    check(pick(QStringLiteral("/a/b.png"), custom) == QLatin1String("viewer.desktop"), "then the desktop's program for the type");
    check(pick(QStringLiteral("/a/b.bin"), custom) == QLatin1String("kate|-n|/a/b.bin"), "then the custom editor, file appended");
    auto always = custom;
    always[QStringLiteral("useAssociations")] = false;
    check(pick(QStringLiteral("/a/b.png"), always) == QLatin1String("kate|-n|/a/b.png"), "Always use default editor skips the desktop's program");
    auto system = always;
    system[QStringLiteral("editorMode")] = 1;
    check(pick(QStringLiteral("/a/b.png"), system) == QLatin1String("text-editor.desktop"), "the system editor is the one for text files");
    const QVariantMap none{{QStringLiteral("editorMode"), 0}, {QStringLiteral("useAssociations"), false}};
    check(pick(QStringLiteral("/a/b.png"), none) == QLatin1String("viewer.desktop"), "without a default editor the desktop's program is used");
    check(pick(QStringLiteral("/a/b.bin"), none).startsWith(QLatin1String("error: No program")), "and with neither, open reports why");
    auto broken = custom;
    broken[QStringLiteral("customEditor")] = QStringLiteral("missing --flag");
    check(pick(QStringLiteral("/a/b.bin"), broken) == QLatin1String("error: The program missing could not be found."), "a missing program is reported");
    check(rules.checkAssociations(QStringLiteral("ini\n")) == QLatin1String("Line 1 needs an extension followed by a command."), "a line without a command is rejected");
    check(rules.checkAssociations(QStringLiteral("\n  png missing\n")) == QLatin1String("The program missing for .png files could not be found."), "an association to a missing program is rejected");
    check(FileEditor::commandFor(QStringLiteral(R"("/opt/my editor/ed" "a """quoted""" word")"), QStringLiteral("/f"), nullptr)
              == QStringList({QStringLiteral("/opt/my editor/ed"), QStringLiteral(R"(a "quoted" word)"), QStringLiteral("/f")}),
          "quoting follows the documented rules");

    LocalBrowser disk;
    checkLinks(disk, fixture.filePath("local"), [&](const QString &id) {
        return !disk.file_path(id).isEmpty();
    });
    checkLinks(tab, fixture.filePath("remote"), [&](const QString &id) {
        return queueOwner.edit_remote_file(&tab, id, scratch.path()).isValid();
    });
    tab.disconnect();
    QFile::remove(remoteFile);
    return failures ? 1 : 0;
}
