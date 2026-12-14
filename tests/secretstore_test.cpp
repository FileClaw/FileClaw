// Opt-in check against the desktop's real secret service. It works in a separate folder,
// so it never touches saved passwords, and removes everything it creates.
//   cmake --build build --target secretstore_test && build/secretstore_test
#include "../cpp/secretstore.h"

#include <QEventLoop>
#include <QGuiApplication>
#include <QTimer>
#include <cstdio>

namespace {
int failures = 0;

void check(bool condition, const char *what)
{
    std::printf("%s: %s\n", condition ? "PASS" : "FAIL", what);
    failures += condition ? 0 : 1;
}

QPair<QString, QString> lookup(SecretStore &store, const QString &id, const QString &scope)
{
    QEventLoop loop;
    QPair<QString, QString> result{QStringLiteral("timeout"), {}};
    const auto connection = QObject::connect(&store, &SecretStore::lookupFinished, &loop,
        [&](const QString &, const QString &status, const QString &password) {
        result = {status, password};
        loop.quit();
    });
    QTimer::singleShot(30000, &loop, &QEventLoop::quit);
    store.lookup(nullptr, QStringLiteral("ticket"), id, scope);
    loop.exec();
    QObject::disconnect(connection);
    return result;
}

void save(SecretStore &store, const QString &id, const QString &scope, const QString &password)
{
    store.stagePassword(QStringLiteral("ticket"), id, scope, password);
    store.authenticationFinished(QStringLiteral("ticket"), true);
    // Saving reports only failures. Give the service time to finish and replace old items.
    QEventLoop loop;
    QTimer::singleShot(1500, &loop, &QEventLoop::quit);
    loop.exec();
}

bool remove(SecretStore &store, const QStringList &ids)
{
    QEventLoop loop;
    QStringList removed;
    const auto connection = QObject::connect(&store, &SecretStore::cleanupFinished, &loop,
        [&](const QStringList &done) { removed = done; loop.quit(); });
    QObject::connect(&store, &SecretStore::notice, &loop, &QEventLoop::quit);
    QTimer::singleShot(30000, &loop, &QEventLoop::quit);
    store.removePasswords(nullptr, ids);
    loop.exec();
    QObject::disconnect(connection);
    removed.sort();
    auto expected = ids;
    expected.sort();
    return removed == expected;
}

template <typename Signal, typename Handler>
void waitFor(SecretStore &store, Signal signal, Handler handler)
{
    QEventLoop loop;
    const auto connection = QObject::connect(&store, signal, &loop, [&](auto... args) {
        handler(args...);
        loop.quit();
    });
    QTimer::singleShot(30000, &loop, &QEventLoop::quit);
    loop.exec();
    QObject::disconnect(connection);
}
}

int main(int argc, char **argv)
{
    qputenv("QT_QPA_PLATFORM", "offscreen");
    const auto folder = QStringLiteral("FileClaw SFTP test");
    qputenv("FILECLAW_SECRETS_FOLDER", folder.toUtf8());
    QGuiApplication app(argc, argv);
    SecretStore store;
    const auto id = QStringLiteral("site-1");
    const auto scope = QStringLiteral("host:22 user SHA256:abc");

    check(lookup(store, id, scope).first == QLatin1String("missing"), "nothing saved yet");
    save(store, id, scope, QStringLiteral("first påsswörd"));
    check(lookup(store, id, scope) == qMakePair(QStringLiteral("found"), QStringLiteral("first påsswörd")),
          "reads a saved password");
    check(lookup(store, id, QStringLiteral("other")).first == QLatin1String("different"),
          "rejects a password saved for another server key");
    save(store, id, scope, QStringLiteral("second"));
    check(lookup(store, id, scope).second == QLatin1String("second"), "replaces a saved password");
    check(remove(store, {id}), "removes a saved password");
    check(lookup(store, id, scope).first == QLatin1String("missing"), "nothing left after removal");

    check(remove(store, {QStringLiteral("never-saved")}), "removing a missing entry succeeds");

    // Plain values, such as the proxy password.
    const auto key = QStringLiteral("generic-proxy");
    const auto load = [&] {
        QPair<QString, QString> result{QStringLiteral("timeout"), {}};
        store.loadValue(nullptr, key);
        waitFor(store, &SecretStore::valueLoaded, [&](const QString &, const QString &status, const QString &value) {
            result = {status, value};
        });
        return result;
    };
    check(load().first == QLatin1String("missing"), "no proxy password yet");
    bool saved = false;
    store.saveValue(key, QStringLiteral("pröxy"));
    waitFor(store, &SecretStore::valueSaved, [&](const QString &, bool ok) { saved = ok; });
    check(saved, "saves a value");
    check(load() == qMakePair(QStringLiteral("found"), QStringLiteral("pröxy")), "reads a value");
    bool removed = false;
    store.removeValue(key);
    waitFor(store, &SecretStore::valueRemoved, [&](const QString &, bool ok) { removed = ok; });
    check(removed, "removes a value");
    check(load().first == QLatin1String("missing"), "no value left");
    return failures ? 1 : 0;
}
