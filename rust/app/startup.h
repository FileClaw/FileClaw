#pragma once

// Starting the app: the calls into Qt that cxx-qt-lib has no Rust version of.
// What to start with is decided in main.rs.

#include "cxx-qt-lib/qcoreapplication.h"
#include "fileclaw_bridge/src/desktop_services.cxxqt.h"
#include "fileclaw_bridge/src/desktop_session.cxxqt.h"
#include "fileclaw_bridge/src/file_editor.cxxqt.h"
#include "fileclaw_bridge/src/local_filesystem.cxxqt.h"
#include "fileclaw_bridge/src/secret_store.cxxqt.h"
#include "fileclaw_bridge/src/tray_icon.cxxqt.h"
#include <KDBusService>
#include <KWindowSystem>
#include <QtCore/QSocketNotifier>
#include <QtCore/QStandardPaths>
#include <QtCore/QTimer>
#include <QtGui/QIcon>
#include <QtQml/QQmlApplicationEngine>
#include <QtQuick/QQuickWindow>
#include <QtWidgets/QApplication>
#include <cerrno>
#include <csignal>
#include <fcntl.h>
#include <memory>
#include <unistd.h>

namespace fileclaw {

// A QApplication, not a QGuiApplication: the KDE desktop style and Plasma's
// file picker need one.
inline std::unique_ptr<QGuiApplication>
new_application(const QVector<QByteArray>& args, const QString& version)
{
    auto storage = std::make_unique<rust::cxxqtlib1::ApplicationArgsData>(args);
    auto application = std::make_unique<QApplication>(storage->size(), storage->data());
    storage->setParent(application.get());
    storage.release();
    QCoreApplication::setApplicationName(QStringLiteral("FileClaw"));
    QCoreApplication::setApplicationVersion(version);
    QCoreApplication::setOrganizationName(QStringLiteral("FileClaw"));
    QApplication::setWindowIcon(QIcon::fromTheme(QStringLiteral("fileclaw"), QIcon(QStringLiteral(":/icons/fileclaw.svg"))));
    return application;
}

// Where the app keeps its settings and its data, such as ~/.config/FileClaw/FileClaw.
inline QString
config_location()
{
    return QStandardPaths::writableLocation(QStandardPaths::AppConfigLocation);
}

inline QString
data_location()
{
    return QStandardPaths::writableLocation(QStandardPaths::AppDataLocation);
}

inline int termination_pipe[2] = { -1, -1 };

// Ctrl+C, a closed terminal and a request to end the app close the window as Quit does,
// so tabs, settings and the queue are saved. The same signal again ends the app at once.
inline void
quit_on_signals(QQuickWindow* window)
{
    if (pipe2(termination_pipe, O_CLOEXEC | O_NONBLOCK) != 0)
        return;
    auto* notifier = new QSocketNotifier(termination_pipe[0], QSocketNotifier::Read, window);
    QObject::connect(notifier, &QSocketNotifier::activated, window, [notifier, window] {
        notifier->setEnabled(false);
        QMetaObject::invokeMethod(window, "terminate");
    });
    struct sigaction action = {};
    // Only async-signal-safe calls here; the event loop does the rest.
    action.sa_handler = [](int) {
        const int error = errno;
        [[maybe_unused]] const auto written = write(termination_pipe[1], "", 1);
        errno = error;
    };
    action.sa_flags = SA_RESTART | SA_RESETHAND;
    sigemptyset(&action.sa_mask);
    for (const int signal : { SIGINT, SIGTERM, SIGHUP }) {
        // Leave signals ignored that were ignored for us, as nohup does.
        struct sigaction before = {};
        if (sigaction(signal, nullptr, &before) == 0 && before.sa_handler != SIG_IGN)
            sigaction(signal, &action, nullptr);
    }
}

// Makes the desktop objects Main.qml takes as required properties, owned by
// the application so they outlive the engine, then loads Main with them and
// `values`.
inline void
load_main(QQmlApplicationEngine& engine, const QVariantMap& values)
{
    auto* app = QCoreApplication::instance();
    // Register before Main.qml can open the queue. A second launch forwards
    // its activation token and exits here. Snapshots need their own window.
    KDBusService* service = nullptr;
    if (qEnvironmentVariableIsEmpty("FILECLAW_SNAPSHOT")) {
        // Without a session bus the queue lock still protects the data.
        service = new KDBusService(KDBusService::Unique | KDBusService::NoExitOnFailure, app);
    }
    auto* filesystem = new LocalFilesystem(app);
    filesystem->setShowHidden(false);
    auto properties = values;
    properties.insert(QStringLiteral("desktopServices"), QVariant::fromValue(static_cast<QObject*>(new DesktopServices(app))));
    properties.insert(QStringLiteral("wallet"), QVariant::fromValue(static_cast<QObject*>(new SecretStore(app))));
    properties.insert(QStringLiteral("sleepInhibitor"), QVariant::fromValue(static_cast<QObject*>(new SleepInhibitor(app))));
    properties.insert(QStringLiteral("fileEditor"), QVariant::fromValue(static_cast<QObject*>(new FileEditor(app))));
    properties.insert(QStringLiteral("trayIcon"), QVariant::fromValue(static_cast<QObject*>(new TrayIcon(app))));
    properties.insert(QStringLiteral("filesystem"), QVariant::fromValue(static_cast<QObject*>(filesystem)));
    engine.setInitialProperties(properties);
    engine.loadFromModule("FileClaw.App", "Main");
    auto* window = engine.rootObjects().isEmpty() ? nullptr : qobject_cast<QQuickWindow*>(engine.rootObjects().first());
    if (window)
        quit_on_signals(window);
    if (service && service->isRegistered() && window) {
        QObject::connect(service, &KDBusService::activateRequested, window, [window] {
            QMetaObject::invokeMethod(window, "restoreWindow");
            KWindowSystem::updateStartupId(window);
            window->raise();
            KWindowSystem::activateWindow(window);
        });
    }
}

// Saves the window as an image after `delay` milliseconds and quits: 0 when
// it was saved, 1 when not.
inline void
save_snapshot_later(QQmlApplicationEngine& engine, const QString& file, ::std::int32_t delay)
{
    QTimer::singleShot(delay, &engine, [&engine, file] {
        const auto roots = engine.rootObjects();
        auto* window = roots.isEmpty() ? nullptr : qobject_cast<QQuickWindow*>(roots.first());
        const bool saved = window && window->grabWindow().save(file);
        QCoreApplication::exit(saved ? 0 : 1);
    });
}

}
