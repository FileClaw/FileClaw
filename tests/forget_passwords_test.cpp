// Opt-in check of "Do not save passwords" and Edit → Clear private data → Site Manager
// entries against the desktop's real Secret Service, through the same calls Main.qml makes:
//   cmake --build build --target forget_passwords_test && build/forget_passwords_test
// It uses its own password folder and a scratch sites file, and removes what it creates.
#include <QCoreApplication>
#include <QEventLoop>
#include <QFile>
#include <QGuiApplication>
#include <QTemporaryDir>
#include <QTimer>
#include <QUuid>
#include <cstdio>

#include "../cpp/secretstore.h"
#include "fileclaw_bridge/src/lib.cxxqt.h"

static int failures = 0;
static void check(bool ok, const char *what)
{
    std::printf("%s: %s\n", ok ? "PASS" : "FAIL", what);
    if (!ok) ++failures;
}

static QString lookup(SecretStore &store, const QString &id)
{
    QEventLoop loop;
    QString status = QStringLiteral("timeout");
    const auto connection = QObject::connect(&store, &SecretStore::lookupFinished, &loop,
        [&](const QString &, const QString &result, const QString &) { status = result; loop.quit(); });
    QTimer::singleShot(30000, &loop, &QEventLoop::quit);
    store.lookup(nullptr, QStringLiteral("ticket"), id, QStringLiteral("scope"));
    loop.exec();
    QObject::disconnect(connection);
    return status;
}

static bool writeFile(const QString &path, const QByteArray &data)
{
    QFile file(path);
    return file.open(QIODevice::WriteOnly) && file.write(data) == data.size();
}

static void wait(int ms)
{
    QEventLoop loop;
    QTimer::singleShot(ms, &loop, &QEventLoop::quit);
    loop.exec();
}

int main(int argc, char **argv)
{
    qputenv("FILECLAW_SECRETS_FOLDER", "FileClaw forget-passwords test");
    QGuiApplication app(argc, argv);
    QTemporaryDir directory;
    const auto first = QUuid::createUuid().toString(QUuid::WithoutBraces);
    const auto second = QUuid::createUuid().toString(QUuid::WithoutBraces);
    const auto site = [](const QString &name, const QString &wallet, const QString &key) {
        return QStringLiteral(R"({"id":"%1","parent":null,"name":"%2","connection":{"endpoint":{"host":"test.invalid","port":22,"user":"user"},"key":%3%4,"local":"","remote":"","limit":0}})")
            .arg(QUuid::createUuid().toString(QUuid::WithoutBraces), name, key,
                 wallet.isEmpty() ? QString() : QStringLiteral(R"(,"wallet":"%1")").arg(wallet));
    };
    const auto sitesFile = directory.filePath(QStringLiteral("sites.json"));
    if (!writeFile(sitesFile, QStringLiteral(R"({"version":1,"entries":[%1,%2,%3]})")
                                  .arg(site(QStringLiteral("Saved one"), first, QStringLiteral("null")),
                                       site(QStringLiteral("Saved two"), second, QStringLiteral("null")),
                                       site(QStringLiteral("Key"), QString(), QStringLiteral(R"("/keys/id")")))
                                  .toUtf8())) {
        check(false, "writes the scratch sites file");
        return 1;
    }

    SecretStore store;
    for (const auto &id : {first, second}) {
        store.stagePassword(QStringLiteral("ticket"), id, QStringLiteral("scope"), QStringLiteral("secret"));
        store.authenticationFinished(QStringLiteral("ticket"), true);
        wait(1500);
    }
    check(lookup(store, first) == QLatin1String("found") && lookup(store, second) == QLatin1String("found"),
          "both site passwords are in the password storage");

    ConnectionBrowser browser;
    QMetaObject::invokeMethod(&browser, "initialize_sites", Q_ARG(QString, sitesFile));
    const auto savedSites = [&] {
        int count = 0;
        for (const auto &row : browser.property("siteRows").toList()) count += row.toMap().value(QStringLiteral("useWallet")).toBool();
        return count;
    };
    check(savedSites() == 2, "two sites use a saved password");

    // DesktopPreferences.forgetPasswords → browser.forget_saved_passwords() → wallet.removePasswords(walletCleanup).
    int forgotten = -2;
    QMetaObject::invokeMethod(&browser, "forget_saved_passwords", Q_RETURN_ARG(int, forgotten));
    check(forgotten == 2, "both sites switched to asking for the password");
    check(savedSites() == 0, "no site uses a saved password any more");
    const auto cleanup = browser.property("walletCleanup").toStringList();
    check(cleanup.size() == 2 && cleanup.contains(first) && cleanup.contains(second), "both passwords are queued for removal");

    QEventLoop loop;
    QStringList removed;
    QObject::connect(&store, &SecretStore::cleanupFinished, &loop, [&](const QStringList &ids) { removed = ids; loop.quit(); });
    QObject::connect(&store, &SecretStore::notice, &loop, [&](const QString &text) {
        std::printf("notice: %s\n", qPrintable(text));
        loop.quit();
    });
    QTimer::singleShot(30000, &loop, &QEventLoop::quit);
    store.removePasswords(nullptr, cleanup);
    loop.exec();
    check(removed.size() == 2, "the password storage reports both removed");
    QMetaObject::invokeMethod(&browser, "acknowledge_wallet_cleanup", Q_ARG(QStringList, removed));
    check(browser.property("walletCleanup").toStringList().isEmpty(), "nothing left to clean up");
    check(lookup(store, first) == QLatin1String("missing") && lookup(store, second) == QLatin1String("missing"),
          "the password storage no longer has either password");

    QFile reread(sitesFile);
    check(reread.open(QIODevice::ReadOnly), "reads the sites file back");
    const auto saved = QString::fromUtf8(reread.readAll());
    check(!saved.contains(QStringLiteral("\"wallet\"")) && saved.contains(QStringLiteral("/keys/id")),
          "the sites file keeps the sites and key, without password references");

    // Edit → Clear private data → Site Manager entries: sites, folders, bookmarks and passwords go.
    const auto third = QUuid::createUuid().toString(QUuid::WithoutBraces);
    check(writeFile(sitesFile, QStringLiteral(R"({"version":1,"entries":[%1,%2],"bookmarks":[{"id":"%3","site":null,"name":"B","local":"/","remote":"/"}]})")
                                   .arg(site(QStringLiteral("Saved three"), third, QStringLiteral("null")),
                                        site(QStringLiteral("Key"), QString(), QStringLiteral(R"("/keys/id")")),
                                        QUuid::createUuid().toString(QUuid::WithoutBraces))
                                   .toUtf8()),
          "rewrites the sites file");
    store.stagePassword(QStringLiteral("ticket"), third, QStringLiteral("scope"), QStringLiteral("secret"));
    store.authenticationFinished(QStringLiteral("ticket"), true);
    wait(1500);
    check(lookup(store, third) == QLatin1String("found"), "a third site password is saved");
    QMetaObject::invokeMethod(&browser, "initialize_sites", Q_ARG(QString, sitesFile));
    int clearedSites = -2;
    QMetaObject::invokeMethod(&browser, "clear_sites", Q_RETURN_ARG(int, clearedSites));
    check(clearedSites == 2, "both sites are removed");
    check(browser.property("siteRows").toList().isEmpty() && browser.property("bookmarkRows").toList().isEmpty(),
          "no sites or bookmarks remain");
    QEventLoop clearLoop;
    QStringList clearedIds;
    QObject::connect(&store, &SecretStore::cleanupFinished, &clearLoop, [&](const QStringList &ids) { clearedIds = ids; clearLoop.quit(); });
    QTimer::singleShot(30000, &clearLoop, &QEventLoop::quit);
    store.removePasswords(nullptr, browser.property("walletCleanup").toStringList());
    clearLoop.exec();
    QMetaObject::invokeMethod(&browser, "acknowledge_wallet_cleanup", Q_ARG(QStringList, clearedIds));
    check(lookup(store, third) == QLatin1String("missing"), "the cleared site's password is gone from the storage");
    check(browser.property("walletCleanup").toStringList().isEmpty(), "nothing left to clean up after clearing");
    return failures ? 1 : 0;
}
