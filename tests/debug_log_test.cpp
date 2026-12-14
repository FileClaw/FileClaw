// Opt-in check of Settings → Debug against the SFTP fixture, through the same calls Main.qml
// makes: debug levels and raw directory listings in a tab's message log.
//   bash tools/sftp-fixture.sh 40222   (in another terminal; note the fixture directory)
//   cmake --build build --target debug_log_test
//   build/debug_log_test <fixture directory> 40222
#include <QCoreApplication>
#include <QDir>
#include <QFileInfo>
#include <QEventLoop>
#include <QFile>
#include <QGuiApplication>
#include <QRegularExpression>
#include <QTemporaryDir>
#include <QTimer>
#include <QUrl>
#include <cstdio>
#include <functional>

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

int main(int argc, char **argv)
{
    QGuiApplication app(argc, argv);
    if (argc != 3) {
        std::fprintf(stderr, "usage: debug_log_test <fixture directory> <port>\n");
        return 2;
    }
    const QDir fixture(QString::fromLocal8Bit(argv[1]));
    QTemporaryDir scratch;
    ConnectionBrowser tab;
    const auto log = [&] { return tab.property("messageLog").toString(); };
    const auto has = [&](const QString &pattern) { return log().contains(QRegularExpression(pattern, QRegularExpression::MultilineOption)); };
    QObject::connect(&tab, &ConnectionBrowser::hostPromptChanged, &tab, [&] {
        if (!tab.property("hostPrompt").toString().isEmpty()) tab.accept_host(true, false);
    });

    tab.set_debug_options(3, true);
    tab.connect_to(QStringLiteral("127.0.0.1"), qEnvironmentVariable("USER"), QString::fromLocal8Bit(argv[2]),
                   QUrl::fromLocalFile(fixture.filePath(QStringLiteral("client_key"))), true, QString(),
                   scratch.filePath(QStringLiteral("trust")));
    check(waitFor([&] { return has(QStringLiteral("^Response: \\d+ entries in \\d+ ms$")); }), "a listing is logged with its result");
    check(waitFor([&] { return has(QStringLiteral("^Listing:  -rw.* download\\.txt$")); }), "raw listing lines come from the server");
    check(has(QStringLiteral("^Trace:    Connecting to 127\\.0\\.0\\.1:")), "Info: the connection step");
    check(has(QStringLiteral("^Trace:    Server host key ssh-ed25519 SHA256:")), "Info: the server's host key");
    check(has(QStringLiteral("^Trace:    Authenticating as \\S+ with the key file client_key$")), "Info: how it authenticates");
    check(has(QStringLiteral("^Trace:    TCP connection from 127\\.0\\.0\\.1:\\d+ to 127\\.0\\.0\\.1:")), "Verbose: the TCP addresses");
    check(has(QStringLiteral("^Command:  ls \"\\.\"$")), "the listing command");
    check(has(QStringLiteral("^Status:   Connected")), "status messages are still there");
    check(!has(QStringLiteral("^Debug:")), "no library messages below Debug");
    check(!tab.property("diagnosticLog").toString().contains(QLatin1String("download.txt")), "debug lines stay out of the redacted diagnostics");

    // The Owner/Group column: names from the server's listing line, IDs from the attributes.
    const QFileInfo download(fixture.filePath(QStringLiteral("remote/download.txt")));
    QVariantMap row;
    for (const auto &entry : tab.property("rows").toList())
        if (entry.toMap().value(QStringLiteral("name")) == QLatin1String("download.txt")) row = entry.toMap();
    check(row.value(QStringLiteral("ownerNames")) == download.owner() + u' ' + download.group(), "rows have the owner and group names");
    check(row.value(QStringLiteral("owner")) == QStringLiteral("%1 %2").arg(download.ownerId()).arg(download.groupId()), "rows have the numeric IDs");

    // Library messages at Debug; the agent client and raw packet traces never appear.
    tab.set_debug_options(4, false);
    const auto before = log().count(QLatin1Char('\n'));
    tab.create_directory(tab.property("revision").toString(), QStringLiteral("made by debug test"));
    check(waitFor([&] { return has(QStringLiteral("^Command:  mkdir \".*/made by debug test\"$")); }), "folder commands are logged");
    check(waitFor([&] { return has(QStringLiteral("^Debug:    russh")); }), "Debug shows the SSH library's messages");
    check(!has(QStringLiteral("^Debug:.*agent")) && !has(QStringLiteral("packet_length|writing, seqn|read_exact|buf.len")), "no agent or packet-buffer records");
    if (failures)
        for (const auto &line : log().split(QLatin1Char('\n')))
            if (line.contains(QLatin1String("agent")) || line.contains(QLatin1String("writing, seqn"))) std::printf("  %s\n", qPrintable(line));
    check(waitFor([&] { return log().count(QLatin1Char('\n')) > before; }), "the log grows");

    // Back to None: new commands are not logged, earlier lines stay until cleared.
    tab.set_debug_options(0, false);
    const auto commands = log().count(QStringLiteral("Command:"));
    tab.refresh();
    check(waitFor([&] { return has(QStringLiteral("^Status:   Connected · \\d+ remote entries$")) && log().count(QStringLiteral("Status:   Connected ·")) >= 2; }),
          "the refresh finishes");
    check(log().count(QStringLiteral("Command:")) == commands, "None adds no debug lines");
    tab.clear_message_log();
    check(log().isEmpty(), "Clear message log empties it");

    tab.disconnect();
    QDir(fixture.filePath(QStringLiteral("remote/made by debug test"))).removeRecursively();
    return failures ? 1 : 0;
}
