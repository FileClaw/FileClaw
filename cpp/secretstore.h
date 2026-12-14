#pragma once

#include <QDBusMessage>
#include <QDBusObjectPath>
#include <QObject>
#include <QStringList>
#include <functional>
#include <optional>
#include <vector>

class QWindow;

// Saved SFTP passwords in the desktop's secret storage, over the freedesktop Secret Service
// API (org.freedesktop.secrets). KDE Wallet, GNOME Keyring and KeePassXC all provide it.
//
// Each password is one item in the default collection, found by the attributes `server`
// (the folder below), `user` (the site's password ID) and this app's `xdg:schema`.
class SecretStore : public QObject
{
    Q_OBJECT

public:
    explicit SecretStore(QObject *parent = nullptr);
    ~SecretStore() override;

    Q_INVOKABLE void lookup(QWindow *window, const QString &ticket, const QString &id,
                            const QString &scope);
    Q_INVOKABLE void stagePassword(const QString &ticket, const QString &id, const QString &scope,
                                   const QString &password);
    Q_INVOKABLE void authenticationFinished(const QString &ticket, bool mayStore);
    Q_INVOKABLE void removePasswords(QWindow *window, const QStringList &ids);

    // Other secrets the app keeps, such as the proxy password, under a fixed key.
    // loadValue reports "found", "missing" or "unavailable".
    Q_INVOKABLE void loadValue(QWindow *window, const QString &key);
    Q_INVOKABLE void saveValue(const QString &key, const QString &value);
    Q_INVOKABLE void removeValue(const QString &key);

signals:
    void lookupFinished(const QString &ticket, const QString &status, const QString &password);
    void cleanupFinished(const QStringList &ids);
    void notice(const QString &message);
    void valueLoaded(const QString &key, const QString &status, const QString &value);
    void valueSaved(const QString &key, bool saved);
    void valueRemoved(const QString &key, bool removed);

private:
    struct PendingPassword {
        QString ticket;
        QString id;
        QString scope;
        QString password;
    };
    using Paths = QList<QDBusObjectPath>;
    using Reply = std::function<void(const std::optional<QDBusMessage> &)>;
    using Found = std::function<void(const QString &status, const QString &password)>;

    void call(const QString &path, const QString &interface, const QString &method,
              const QVariantList &args, Reply callback, int timeout = 5000);
    void openSession(std::function<void(bool)> task);
    void prompt(const QDBusObjectPath &prompt, std::function<void(std::optional<QVariant>)> done);
    void unlock(const Paths &objects, std::function<void(bool)> done);
    void findItems(const QString &id, std::function<void(std::optional<Paths>)> done);
    void defaultCollection(std::function<void(std::optional<QDBusObjectPath>)> done);
    void deleteItems(const Paths &items, std::function<void(bool)> done);
    void setWindow(QWindow *window);
    void find(const QString &id, const QString &scope, Found done);
    void readItem(const Paths &items, const QString &scope, Found done);
    void store(const QString &id, const QString &scope, const QString &password,
               std::function<void(bool)> done);

    QString m_window;
    QString m_session;
    std::vector<std::function<void(bool)>> m_sessionTasks;
    std::optional<PendingPassword> m_pendingPassword;
};

// Waits for one Secret Service prompt to complete.
class SecretPrompt : public QObject
{
    Q_OBJECT

public:
    SecretPrompt(const QString &path, std::function<void(std::optional<QVariant>)> done,
                 QObject *parent);

    void finish(std::optional<QVariant> result);

public slots:
    void completed(const QDBusMessage &message);

private:

    QString m_path;
    std::function<void(std::optional<QVariant>)> m_done;
};
