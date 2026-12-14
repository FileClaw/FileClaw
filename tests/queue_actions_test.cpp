// Run with the disposable server from tools/sftp-fixture.sh and its directory and port.
#include <QCoreApplication>
#include <QDir>
#include <QFile>
#include <QSignalSpy>
#include <QTemporaryDir>
#include <QTest>
#include <QUrl>

#include "fileclaw_bridge/src/lib.cxxqt.h"

int main(int argc, char **argv)
{
    QCoreApplication app(argc, argv);
    if (argc != 3) return 2;
    const QDir fixture(QString::fromLocal8Bit(argv[1]));
    QTemporaryDir scratch;
    QTemporaryDir remote(fixture.filePath("remote/queue-XXXXXX"));
    if (!scratch.isValid() || !remote.isValid()) return 2;
    ConnectionBrowser queue, tab;
    LocalBrowser local;
    QSignalSpy finished(&queue, &ConnectionBrowser::queueFinished);
    const auto wait = [&](auto predicate, const char *description) {
        if (!QTest::qWaitFor(predicate, 10000)) {
            qCritical() << description << tab.property("status") << queue.property("transferError")
                        << queue.property("transferRows");
            std::exit(1);
        }
        qInfo() << "PASS" << description;
    };
    QObject::connect(&tab, &ConnectionBrowser::hostPromptChanged, &tab, [&] {
        if (!tab.property("hostPrompt").toString().isEmpty()) tab.accept_host(true, false);
    });
    queue.initialize_queue(scratch.filePath("queue"));
    tab.connect_to("127.0.0.1", qEnvironmentVariable("USER"), QString::fromLocal8Bit(argv[2]),
                   QUrl::fromLocalFile(fixture.filePath("client_key")), true, {}, scratch.filePath("trust"));
    wait([&] { return queue.property("queueReady").toBool() && !tab.property("busy").toBool()
                     && tab.property("connected").toBool(); }, "connected");
    tab.navigate(remote.path());
    wait([&] { return tab.property("remotePath").toString() == remote.path(); }, "isolated remote directory");
    queue.attach_session(&tab, 1);
    const auto rows = [&] { return queue.property("transferRows").toList(); };
    const auto ids = [&](QString category) {
        QStringList result;
        for (auto row : rows()) {
            const auto map = row.toMap();
            if (map["category"] == category) result.append(map["id"].toString());
        }
        return result;
    };
    const auto one = scratch.filePath("one");
    const auto two = scratch.filePath("two");
    for (const auto &path : {one, two}) {
        QFile file(path);
        if (!file.open(QIODevice::NewOnly | QIODevice::WriteOnly) || !file.resize(1024 * 512)) return 2;
    }
    local.navigate(scratch.path());
    wait([&] { return !local.property("busy").toBool(); }, "local directory ready");
    queue.queue_selection(&tab, &local, {one, two}, true, true, false);
    wait([&] { return ids("queued").size() == 2; }, "queued two files");
    queue.set_transfer_conflict_action({ids("queued").first()}, "skip");
    if (rows().first().toMap()["conflictAction"] != "skip" || rows().last().toMap()["conflictAction"] != "ask") return 1;
    queue.set_transfer_priorities(ids("queued"), true);
    for (auto row : rows()) if (!row.toMap()["priority"].toBool()) return 1;
    queue.cancel_transfer(ids("queued").first());
    queue.requeue_transfers(ids("failed"));
    wait([&] { return ids("queued").size() == 2; }, "reset a cancelled job");
    for (auto row : rows()) if (row.toMap()["conflictAction"] != "ask") return 1;
    queue.process_queue(true);
    wait([&] { return ids("successful").size() == 2 && finished.count() == 1; }, "one completion per batch");
    queue.process_queue(false);
    queue.requeue_transfers(ids("successful"));
    wait([&] { return ids("queued").size() == 2; }, "requeued successful files");
    if (!QFile::remove(remote.filePath("one")) || !QFile::remove(remote.filePath("two"))) return 1;
    queue.set_auto_remove_successful(true);
    queue.process_queue(true);
    wait([&] { return rows().isEmpty() && finished.count() == 2; }, "automatically removed successful rows");
    queue.apply_transfer_options(true, 1, 1, 0, "_", false);
    const auto three = scratch.filePath("three");
    if (!QFile::copy(one, three)) return 2;
    queue.queue_selection(&tab, &local, {three}, true, true, true);
    wait([&] { return queue.property("transfersRunning").toBool(); }, "started throttled upload");
    queue.queue_selection(&tab, &local, {one, two}, true, true, false);
    queue.stop_and_remove_all();
    wait([&] { return !queue.property("transfersRunning").toBool() && rows().isEmpty(); }, "stopped and removed active and waiting jobs");
    if (finished.count() != 2 || !QFile::exists(remote.filePath("one")) || !QFile::exists(one)) return 1;
    tab.disconnect();
}
