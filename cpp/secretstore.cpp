#include "secretstore.h"

#include <QCoreApplication>
#include <QDBusArgument>
#include <QDBusConnection>
#include <QDBusMetaType>
#include <QDBusPendingCallWatcher>
#include <QDBusServiceWatcher>
#include <QDBusVariant>
#include <QGuiApplication>
#include <QPointer>
#include <QTimer>
#include <QWindow>
#include <memory>
#include <utility>

namespace {
const auto service = QStringLiteral("org.freedesktop.secrets");
const auto servicePath = QStringLiteral("/org/freedesktop/secrets");
const auto serviceInterface = QStringLiteral("org.freedesktop.Secret.Service");
const auto collectionInterface = QStringLiteral("org.freedesktop.Secret.Collection");
const auto itemInterface = QStringLiteral("org.freedesktop.Secret.Item");
const auto sessionInterface = QStringLiteral("org.freedesktop.Secret.Session");
const auto promptInterface = QStringLiteral("org.freedesktop.Secret.Prompt");
const auto propertiesInterface = QStringLiteral("org.freedesktop.DBus.Properties");
// Names this app's items for tools such as Seahorse.
const auto schema = QStringLiteral("org.mm_linux.fileclaw.Password");
// The path the API returns in place of a prompt or an object.
const auto none = QStringLiteral("/");
// The bus may have to start the secret service first.
constexpr int startTimeout = 25000;
// The user may have to type a password to unlock the storage first.
constexpr int promptTimeout = 120000;

// The folder for this app's entries. Tests use a separate folder so they never touch
// saved passwords.
QString folder()
{
    const auto custom = qEnvironmentVariable("FILECLAW_SECRETS_FOLDER");
    return custom.isEmpty() ? QStringLiteral("FileClaw SFTP") : custom;
}

// A secret as the API passes it: session, parameters, value, content type.
struct Secret {
    QDBusObjectPath session;
    QByteArray parameters;
    QByteArray value;
    QString contentType;
};

QDBusArgument &operator<<(QDBusArgument &argument, const Secret &secret)
{
    argument.beginStructure();
    argument << secret.session << secret.parameters << secret.value << secret.contentType;
    argument.endStructure();
    return argument;
}

const QDBusArgument &operator>>(const QDBusArgument &argument, Secret &secret)
{
    argument.beginStructure();
    argument >> secret.session >> secret.parameters >> secret.value >> secret.contentType;
    argument.endStructure();
    return argument;
}

using Attributes = QMap<QString, QString>;
}

Q_DECLARE_METATYPE(Secret)

SecretPrompt::SecretPrompt(const QString &path, std::function<void(std::optional<QVariant>)> done,
                           QObject *parent)
    : QObject(parent)
    , m_path(path)
    , m_done(std::move(done))
{
}

void SecretPrompt::completed(const QDBusMessage &message)
{
    const auto args = message.arguments();
    if (args.size() != 2 || args[0].toBool()) {
        finish(std::nullopt);
    } else {
        finish(args[1].value<QDBusVariant>().variant());
    }
}

void SecretPrompt::finish(std::optional<QVariant> result)
{
    if (!m_done) {
        return;
    }
    QDBusConnection::sessionBus().disconnect(service, m_path, promptInterface,
                                             QStringLiteral("Completed"), this,
                                             SLOT(completed(QDBusMessage)));
    if (!result) {
        // Close a prompt nobody answered, so it does not linger.
        QDBusConnection::sessionBus().asyncCall(
            QDBusMessage::createMethodCall(service, m_path, promptInterface, QStringLiteral("Dismiss")));
    }
    std::exchange(m_done, nullptr)(std::move(result));
    deleteLater();
}

SecretStore::SecretStore(QObject *parent)
    : QObject(parent)
{
    qDBusRegisterMetaType<Secret>();
    qDBusRegisterMetaType<Attributes>();
    qDBusRegisterMetaType<QList<QDBusObjectPath>>();
    auto *watcher = new QDBusServiceWatcher(service, QDBusConnection::sessionBus(),
                                            QDBusServiceWatcher::WatchForUnregistration, this);
    connect(watcher, &QDBusServiceWatcher::serviceUnregistered, this, [this] { m_session.clear(); });
}

SecretStore::~SecretStore()
{
    if (!m_session.isEmpty()) {
        QDBusConnection::sessionBus().send(QDBusMessage::createMethodCall(
            service, m_session, sessionInterface, QStringLiteral("Close")));
    }
}

void SecretStore::call(const QString &path, const QString &interface, const QString &method,
                       const QVariantList &args, Reply callback, int timeout)
{
    auto message = QDBusMessage::createMethodCall(service, path, interface, method);
    message.setArguments(args);
    auto *watcher = new QDBusPendingCallWatcher(
        QDBusConnection::sessionBus().asyncCall(message, timeout), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this,
            [callback = std::move(callback)](QDBusPendingCallWatcher *finished) {
        finished->deleteLater();
        const auto reply = finished->reply();
        callback(reply.type() == QDBusMessage::ReplyMessage ? std::optional(reply) : std::nullopt);
    });
}

void SecretStore::openSession(std::function<void(bool)> task)
{
    if (!m_session.isEmpty()) {
        task(true);
        return;
    }
    m_sessionTasks.push_back(std::move(task));
    if (m_sessionTasks.size() != 1) {
        return;
    }
    call(servicePath, serviceInterface, QStringLiteral("OpenSession"),
         {QStringLiteral("plain"), QVariant::fromValue(QDBusVariant(QString()))},
         [this](const std::optional<QDBusMessage> &reply) {
        if (reply && reply->arguments().size() == 2) {
            m_session = reply->arguments()[1].value<QDBusObjectPath>().path();
        }
        const bool opened = !m_session.isEmpty();
        for (const auto &task : std::exchange(m_sessionTasks, {})) {
            task(opened);
        }
    }, startTimeout);
}

void SecretStore::prompt(const QDBusObjectPath &path, std::function<void(std::optional<QVariant>)> done)
{
    auto *watcher = new SecretPrompt(path.path(), std::move(done), this);
    // Subscribe first, so the answer cannot arrive before the connection.
    QDBusConnection::sessionBus().connect(service, path.path(), promptInterface,
                                          QStringLiteral("Completed"), watcher,
                                          SLOT(completed(QDBusMessage)));
    call(path.path(), promptInterface, QStringLiteral("Prompt"), {m_window},
         [watcher = QPointer(watcher)](const std::optional<QDBusMessage> &reply) {
        if (!reply && watcher) {
            watcher->finish(std::nullopt);
        }
    });
    QTimer::singleShot(promptTimeout, watcher, [watcher] { watcher->finish(std::nullopt); });
}

void SecretStore::unlock(const Paths &objects, std::function<void(bool)> done)
{
    if (objects.isEmpty()) {
        done(true);
        return;
    }
    call(servicePath, serviceInterface, QStringLiteral("Unlock"), {QVariant::fromValue(objects)},
         [this, done](const std::optional<QDBusMessage> &reply) {
        if (!reply || reply->arguments().size() != 2) {
            done(false);
            return;
        }
        const auto path = reply->arguments()[1].value<QDBusObjectPath>();
        if (path.path() == none) {
            done(true);
        } else {
            prompt(path, [done](const std::optional<QVariant> &result) { done(result.has_value()); });
        }
    });
}

void SecretStore::findItems(const QString &id, std::function<void(std::optional<Paths>)> done)
{
    const Attributes attributes{{QStringLiteral("server"), folder()}, {QStringLiteral("user"), id},
                                {QStringLiteral("xdg:schema"), schema}};
    call(servicePath, serviceInterface, QStringLiteral("SearchItems"), {QVariant::fromValue(attributes)},
         [this, done](const std::optional<QDBusMessage> &reply) {
        if (!reply || reply->arguments().size() != 2) {
            done(std::nullopt);
            return;
        }
        const auto unlocked = qdbus_cast<Paths>(reply->arguments()[0]);
        const auto locked = qdbus_cast<Paths>(reply->arguments()[1]);
        unlock(locked, [done, items = unlocked + locked](bool success) {
            done(success ? std::optional(items) : std::nullopt);
        });
    }, startTimeout);
}

void SecretStore::defaultCollection(std::function<void(std::optional<QDBusObjectPath>)> done)
{
    call(servicePath, serviceInterface, QStringLiteral("ReadAlias"), {QStringLiteral("default")},
         [this, done](const std::optional<QDBusMessage> &reply) {
        if (!reply || reply->arguments().isEmpty()) {
            done(std::nullopt);
            return;
        }
        const auto collection = reply->arguments()[0].value<QDBusObjectPath>();
        if (collection.path() != none) {
            done(collection);
            return;
        }
        // The desktop has no default collection yet. The service asks the user for a password.
        const QVariantMap properties{{QStringLiteral("org.freedesktop.Secret.Collection.Label"),
                                      QStringLiteral("Login")}};
        call(servicePath, serviceInterface, QStringLiteral("CreateCollection"),
             {properties, QStringLiteral("default")},
             [this, done](const std::optional<QDBusMessage> &created) {
            if (!created || created->arguments().size() != 2) {
                done(std::nullopt);
                return;
            }
            const auto collection = created->arguments()[0].value<QDBusObjectPath>();
            if (collection.path() != none) {
                done(collection);
                return;
            }
            prompt(created->arguments()[1].value<QDBusObjectPath>(),
                   [done](const std::optional<QVariant> &result) {
                const auto path = result ? result->value<QDBusObjectPath>() : QDBusObjectPath();
                done(path.path().isEmpty() || path.path() == none ? std::nullopt : std::optional(path));
            });
        });
    }, startTimeout);
}

void SecretStore::deleteItems(const Paths &items, std::function<void(bool)> done)
{
    if (items.isEmpty()) {
        done(true);
        return;
    }
    const auto item = items.first();
    const auto rest = items.mid(1);
    call(item.path(), itemInterface, QStringLiteral("Delete"), {},
         [this, rest, done](const std::optional<QDBusMessage> &reply) {
        if (!reply || reply->arguments().isEmpty()) {
            done(false);
            return;
        }
        const auto next = [this, rest, done](bool deleted) {
            if (deleted) {
                deleteItems(rest, done);
            } else {
                done(false);
            }
        };
        const auto path = reply->arguments()[0].value<QDBusObjectPath>();
        if (path.path() == none) {
            next(true);
        } else {
            prompt(path, [next](const std::optional<QVariant> &result) { next(result.has_value()); });
        }
    });
}

void SecretStore::setWindow(QWindow *window)
{
    // Prompts take a parent window ID only on X11.
    m_window = window && QGuiApplication::platformName() == QLatin1String("xcb")
        ? QString::number(window->winId()) : QString();
}

void SecretStore::lookup(QWindow *window, const QString &ticket, const QString &id,
                         const QString &scope)
{
    setWindow(window);
    find(id, scope, [this, ticket](const QString &status, const QString &password) {
        emit lookupFinished(ticket, status, password);
    });
}

void SecretStore::find(const QString &id, const QString &scope, Found done)
{
    openSession([this, id, scope, done](bool opened) {
        if (!opened) {
            done(QStringLiteral("unavailable"), {});
            return;
        }
        findItems(id, [this, scope, done](const std::optional<Paths> &items) {
            if (!items) {
                done(QStringLiteral("unavailable"), {});
            } else if (items->isEmpty()) {
                done(QStringLiteral("missing"), {});
            } else {
                readItem(*items, scope, done);
            }
        });
    });
}

void SecretStore::readItem(const Paths &items, const QString &scope, Found done)
{
    // Saving replaces earlier items, so there is normally one. Any of them will do.
    const auto item = items.first();
    call(item.path(), propertiesInterface, QStringLiteral("Get"),
         {itemInterface, QStringLiteral("Attributes")},
         [this, item, scope, done](const std::optional<QDBusMessage> &reply) {
        if (!reply || reply->arguments().isEmpty()) {
            done(QStringLiteral("unavailable"), {});
            return;
        }
        const auto value = reply->arguments()[0].value<QDBusVariant>().variant();
        const auto savedScope = qdbus_cast<Attributes>(value).value(QStringLiteral("scope"));
        if (savedScope.isEmpty() || savedScope != scope) {
            done(QStringLiteral("different"), {});
            return;
        }
        call(item.path(), itemInterface, QStringLiteral("GetSecret"),
             {QVariant::fromValue(QDBusObjectPath(m_session))},
             [done](const std::optional<QDBusMessage> &secretReply) {
            if (!secretReply || secretReply->arguments().isEmpty()) {
                done(QStringLiteral("unavailable"), {});
                return;
            }
            done(QStringLiteral("found"),
                 QString::fromUtf8(qdbus_cast<Secret>(secretReply->arguments()[0]).value));
        });
    });
}

void SecretStore::stagePassword(const QString &ticket, const QString &id, const QString &scope,
                                const QString &password)
{
    m_pendingPassword = PendingPassword{ticket, id, scope, password};
}

void SecretStore::authenticationFinished(const QString &ticket, bool mayStore)
{
    if (!m_pendingPassword || m_pendingPassword->ticket != ticket) {
        return;
    }
    auto pending = *std::exchange(m_pendingPassword, std::nullopt);
    if (mayStore) {
        store(pending.id, pending.scope, pending.password, [this](bool saved) {
            if (!saved) {
                emit notice(tr("Connected, but the password could not be saved in the desktop's password storage."));
            }
        });
    }
}

void SecretStore::store(const QString &id, const QString &scope, const QString &password,
                        std::function<void(bool)> done)
{
    const PendingPassword pending{{}, id, scope, password};
    const auto failed = [done] { done(false); };
    openSession([this, pending, failed, done](bool opened) {
        if (!opened) {
            failed();
            return;
        }
        // Note the items stored so far, to replace them once the new one is saved.
        findItems(pending.id, [this, pending, failed, done](const std::optional<Paths> &before) {
            defaultCollection([this, pending, failed, done, before](const std::optional<QDBusObjectPath> &collection) {
                if (!collection) {
                    failed();
                    return;
                }
                unlock({*collection}, [this, pending, failed, done, before, collection = *collection](bool unlocked) {
                    if (!unlocked) {
                        failed();
                        return;
                    }
                    const Attributes attributes{
                        {QStringLiteral("server"), folder()},
                        {QStringLiteral("user"), pending.id},
                        {QStringLiteral("scope"), pending.scope},
                        {QStringLiteral("xdg:schema"), schema},
                    };
                    const QVariantMap properties{
                        {QStringLiteral("org.freedesktop.Secret.Item.Label"),
                         QStringLiteral("%1/%2").arg(folder(), pending.id)},
                        {QStringLiteral("org.freedesktop.Secret.Item.Attributes"),
                         QVariant::fromValue(attributes)},
                    };
                    const Secret secret{QDBusObjectPath(m_session), {}, pending.password.toUtf8(),
                                        QStringLiteral("text/plain")};
                    const auto replace = [this, before, done](const QDBusObjectPath &item) {
                        Paths old;
                        for (const auto &path : before.value_or(Paths{})) {
                            if (path != item) {
                                old.append(path);
                            }
                        }
                        // Leftover entries are harmless: lookups prefer the new item.
                        deleteItems(old, [](bool) {});
                        done(true);
                    };
                    call(collection.path(), collectionInterface, QStringLiteral("CreateItem"),
                         {properties, QVariant::fromValue(secret), true},
                         [this, failed, replace](const std::optional<QDBusMessage> &reply) {
                        if (!reply || reply->arguments().size() != 2) {
                            failed();
                            return;
                        }
                        const auto item = reply->arguments()[0].value<QDBusObjectPath>();
                        if (item.path() != none) {
                            replace(item);
                            return;
                        }
                        prompt(reply->arguments()[1].value<QDBusObjectPath>(),
                               [failed, replace](const std::optional<QVariant> &result) {
                            const auto created = result ? result->value<QDBusObjectPath>() : QDBusObjectPath();
                            if (created.path().isEmpty() || created.path() == none) {
                                failed();
                            } else {
                                replace(created);
                            }
                        });
                    });
                });
            });
        });
    });
}

void SecretStore::removePasswords(QWindow *window, const QStringList &ids)
{
    if (ids.isEmpty()) {
        return;
    }
    setWindow(window);
    auto remaining = std::make_shared<qsizetype>(ids.size());
    auto removed = std::make_shared<QStringList>();
    const auto report = [this, remaining, removed, count = ids.size()](const QString &id, bool success) {
        if (success) {
            removed->append(id);
        }
        if (--*remaining == 0) {
            if (removed->size() != count) {
                emit notice(tr("Some passwords still need to be removed from the desktop's password storage."));
            }
            if (!removed->isEmpty()) {
                emit cleanupFinished(*removed);
            }
        }
    };
    for (const auto &id : ids) {
        findItems(id, [this, id, report](const std::optional<Paths> &items) {
            if (!items) {
                report(id, false);
            } else {
                deleteItems(*items, [id, report](bool deleted) { report(id, deleted); });
            }
        });
    }
}

namespace {
// Values other than site passwords are tied to this scope, so they never match a site.
const auto valueScope = QStringLiteral("value");
}

void SecretStore::loadValue(QWindow *window, const QString &key)
{
    setWindow(window);
    find(key, valueScope, [this, key](const QString &status, const QString &value) {
        emit valueLoaded(key, status == QLatin1String("different") ? QStringLiteral("missing") : status, value);
    });
}

void SecretStore::saveValue(const QString &key, const QString &value)
{
    store(key, valueScope, value, [this, key](bool saved) { emit valueSaved(key, saved); });
}

void SecretStore::removeValue(const QString &key)
{
    findItems(key, [this, key](const std::optional<Paths> &items) {
        if (!items) {
            emit valueRemoved(key, false);
        } else {
            deleteItems(*items, [this, key](bool deleted) { emit valueRemoved(key, deleted); });
        }
    });
}
