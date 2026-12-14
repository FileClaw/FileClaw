#include <KApplicationTrader>
#include <QApplication>
#include <QClipboard>
#include <QDir>
#include <QHash>
#include <QSet>
#include <QDirIterator>
#include <QIcon>
#include <QMimeDatabase>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QProcess>
#include <QFileInfo>
#include <QFileSystemModel>
#include <QQmlApplicationEngine>
#include <QQuickWindow>
#include <QTimer>
#include <QStandardPaths>
#include <QUrl>

#include "desktopsession.h"
#include "fileeditor.h"
#include "language.h"
#include "secretstore.h"

class LocalFilesystem : public QFileSystemModel
{
    Q_OBJECT
    Q_PROPERTY(QModelIndex browseIndex READ browseIndex NOTIFY browseChanged)
    Q_PROPERTY(QString browsePath READ rootPath NOTIFY browseChanged)

public:
    LocalFilesystem()
    {
        connect(this, &QFileSystemModel::rootPathChanged, this, &LocalFilesystem::browseChanged);
    }

    QModelIndex browseIndex() const { return index(rootPath()); }

    Q_INVOKABLE QString pathForIndex(const QModelIndex &item) const
    {
        return item.isValid() && isDir(item) ? filePath(item) : QString();
    }

    Q_INVOKABLE bool navigate(const QString &path)
    {
        const QFileInfo target(QDir(rootPath()).absoluteFilePath(path));
        if (!target.isDir() || !target.isReadable()) {
            return false;
        }
        setRootPath(QDir::cleanPath(target.absoluteFilePath()));
        return true;
    }

    Q_INVOKABLE void setShowHidden(bool show)
    {
        QDir::Filters filters = QDir::Dirs | QDir::AllDirs | QDir::NoDotAndDotDot;
        if (show) {
            filters |= QDir::Hidden;
        }
        setFilter(filters);
    }

signals:
    void browseChanged();
};

class DesktopServices : public QObject
{
    Q_OBJECT

public:
    // Settings → Language lists these; a change applies after a restart.
    Q_INVOKABLE QVariantList languages() const
    {
        return Language::available();
    }

    Q_INVOKABLE bool runQueueCommand(const QString &command)
    {
        auto parts = QProcess::splitCommand(command);
        if (parts.isEmpty()) return false;
        const auto program = parts.takeFirst();
        return QProcess::startDetached(program, parts);
    }

    // A file's icon, from its name alone (remote files cannot be read). As in FileZilla, this is
    // the icon of the app that opens that type, such as VLC's for "a.mkv". Without one it is
    // the theme's icon for the type. Like GTK, a name the user's own theme draws wins over one
    // only a fallback theme has, so a video gets the theme's video icon, not Breeze's matroska.
    Q_INVOKABLE QString fileIcon(const QString &name)
    {
        if (QIcon::themeName() != m_iconTheme) {
            m_iconTheme = QIcon::themeName();
            m_themeIconNames = iconNamesIn(m_iconTheme);
            m_fileIcons.clear();
        }
        if (const auto cached = m_fileIcons.constFind(name); cached != m_fileIcons.cend()) return *cached;
        const auto type = m_mimeTypes.mimeTypeForFile(name, QMimeDatabase::MatchExtension);
        QStringList candidates{type.iconName(), type.genericIconName()};
        if (!type.isDefault()) {
            if (const auto app = KApplicationTrader::preferredService(type.name());
                app && !app->icon().isEmpty() && !app->icon().startsWith(u'/') && QIcon::hasThemeIcon(app->icon()))
                candidates.prepend(app->icon());
        }
        candidates.removeAll(QString());
        QString icon;
        for (const auto &candidate : candidates) {
            if (m_themeIconNames.contains(candidate)) {
                icon = candidate;
                break;
            }
        }
        for (const auto &candidate : candidates) {
            if (icon.isEmpty() && QIcon::hasThemeIcon(candidate)) icon = candidate;
        }
        if (icon.isEmpty()) icon = QStringLiteral("text-x-generic");
        if (m_fileIcons.size() > 8192) m_fileIcons.clear();
        m_fileIcons.insert(name, icon);
        return icon;
    }

    // The desktop's description of a file's type from its name, such as "Matroska video";
    // empty when the name says nothing about the type.
    Q_INVOKABLE QString fileType(const QString &name)
    {
        if (const auto cached = m_fileTypes.constFind(name); cached != m_fileTypes.cend()) return *cached;
        const auto type = m_mimeTypes.mimeTypeForFile(name, QMimeDatabase::MatchExtension);
        const auto text = type.isDefault() ? QString() : type.comment();
        if (m_fileTypes.size() > 8192) m_fileTypes.clear();
        m_fileTypes.insert(name, text);
        return text;
    }

    Q_INVOKABLE void playCompletionSound()
    {
        QApplication::beep();
    }

    Q_INVOKABLE void notifyCompletion(const QString &message)
    {
        auto call = QDBusMessage::createMethodCall("org.freedesktop.Notifications",
            "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "Notify");
        call << QCoreApplication::applicationName() << uint(0) << QStringLiteral("folder-sync")
             << message << QString() << QStringList() << QVariantMap() << 5000;
        QDBusConnection::sessionBus().call(call, QDBus::NoBlock);
    }

    Q_INVOKABLE void copyText(const QString &text)
    {
        QApplication::clipboard()->setText(text);
    }

private:
    // Every icon name the theme itself has, leaving out the themes it falls back on.
    static QSet<QString> iconNamesIn(const QString &theme)
    {
        QSet<QString> names;
        if (theme.isEmpty()) return names;
        for (const auto &root : QIcon::themeSearchPaths()) {
            QDirIterator files(root + u'/' + theme, {QStringLiteral("*.svg"), QStringLiteral("*.svgz"), QStringLiteral("*.png")},
                               QDir::Files, QDirIterator::Subdirectories | QDirIterator::FollowSymlinks);
            while (files.hasNext()) names.insert(files.nextFileInfo().completeBaseName());
        }
        return names;
    }

    QMimeDatabase m_mimeTypes;
    QHash<QString, QString> m_fileIcons;
    QHash<QString, QString> m_fileTypes;
    QString m_iconTheme;
    QSet<QString> m_themeIconNames;
};

int main(int argc, char **argv)
{
    QApplication app(argc, argv);
    QCoreApplication::setApplicationName(QStringLiteral("FileClaw"));
    QCoreApplication::setApplicationVersion(QStringLiteral(FILECLAW_VERSION));
    QCoreApplication::setOrganizationName(QStringLiteral("FileClaw"));
    QApplication::setWindowIcon(QIcon::fromTheme(QStringLiteral("fileclaw"), QIcon(QStringLiteral(":/icons/fileclaw.svg"))));
    Language::apply(app, Language::saved());

    const auto fixture = qEnvironmentVariable("SFTP_FIXTURE_DIR");
    const auto path = fixture.isEmpty() ? QDir::homePath() : QDir(fixture).filePath(QStringLiteral("local"));
    LocalFilesystem filesystem;
    filesystem.setShowHidden(false);
    const auto configPath = QStandardPaths::writableLocation(QStandardPaths::AppConfigLocation);
    const auto dataPath = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation);

    DesktopServices desktopServices;
    SecretStore wallet;
    SleepInhibitor sleepInhibitor;
    FileEditor fileEditor;
    TrayIcon trayIcon;
    QQmlApplicationEngine engine;
    engine.setInitialProperties({
        {QStringLiteral("desktopServices"), QVariant::fromValue(&desktopServices)},
        {QStringLiteral("wallet"), QVariant::fromValue(&wallet)},
        {QStringLiteral("sleepInhibitor"), QVariant::fromValue(&sleepInhibitor)},
        {QStringLiteral("fileEditor"), QVariant::fromValue(&fileEditor)},
        {QStringLiteral("trayIcon"), QVariant::fromValue(&trayIcon)},
        {QStringLiteral("filesystem"), QVariant::fromValue(&filesystem)},
        {QStringLiteral("initialLocalPath"), path},
        {QStringLiteral("trustDirectory"), configPath.isEmpty() ? QString() : QDir(configPath).filePath(QStringLiteral("host-keys"))},
        {QStringLiteral("siteFile"), configPath.isEmpty() ? QString() : QDir(configPath).filePath(QStringLiteral("sites.json"))},
        {QStringLiteral("queueDirectory"), dataPath.isEmpty() ? QString() : QDir(dataPath).filePath(QStringLiteral("transfer-queue"))},
        {QStringLiteral("initialHost"), fixture.isEmpty() ? QString() : QStringLiteral("127.0.0.1")},
        {QStringLiteral("initialUser"), qEnvironmentVariable("SFTP_FIXTURE_USER")},
        {QStringLiteral("initialPort"), qEnvironmentVariable("SFTP_FIXTURE_PORT")},
        {QStringLiteral("initialKey"), fixture.isEmpty() ? QUrl() : QUrl::fromLocalFile(QDir(fixture).filePath(QStringLiteral("client_key")))},
    });
    QObject::connect(&engine, &QQmlApplicationEngine::objectCreationFailed, &app, [] {
        QCoreApplication::exit(1);
    }, Qt::QueuedConnection);
    engine.loadFromModule(QStringLiteral("FileClaw.App"), QStringLiteral("Main"));

    // For documentation and layout checks: FILECLAW_SNAPSHOT=file.png saves the
    // window a few seconds after startup and quits. Works with QT_QPA_PLATFORM=offscreen.
    if (const auto snapshot = qEnvironmentVariable("FILECLAW_SNAPSHOT"); !snapshot.isEmpty()) {
        QTimer::singleShot(4000, &app, [&engine, snapshot] {
            const auto roots = engine.rootObjects();
            auto *window = roots.isEmpty() ? nullptr : qobject_cast<QQuickWindow *>(roots.first());
            const bool saved = window && window->grabWindow().save(snapshot);
            QCoreApplication::exit(saved ? 0 : 1);
        });
    }
    return app.exec();
}

#include "main.moc"
