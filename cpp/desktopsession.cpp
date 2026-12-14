#include "desktopsession.h"

#include <QCoreApplication>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QApplication>
#include <QIcon>
#include <QMenu>
#include <QRandomGenerator>
#include <QSystemTrayIcon>
#include <QTimer>

namespace {
const auto portalService = QStringLiteral("org.freedesktop.portal.Desktop");
const auto portalPath = QStringLiteral("/org/freedesktop/portal/desktop");
const auto powerService = QStringLiteral("org.freedesktop.PowerManagement");
const auto powerPath = QStringLiteral("/org/freedesktop/PowerManagement/Inhibit");
constexpr uint suspendFlag = 4;
constexpr int startDelayMs = 2000;
constexpr int minimumHoldMs = 1000;
}

SleepInhibitor::SleepInhibitor(QObject *parent)
    : QObject(parent)
    , m_reason(QStringLiteral("Transferring files"))
    , m_delay(new QTimer(this))
{
    m_delay->setSingleShot(true);
    connect(m_delay, &QTimer::timeout, this, &SleepInhibitor::settle);
}

SleepInhibitor::~SleepInhibitor()
{
    m_active = false;
    m_delay->stop();
    release();
}

void SleepInhibitor::setActive(bool active)
{
    if (m_active == active) return;
    m_active = active;
    Q_EMIT activeChanged();
    if (active && !held()) {
        m_delay->start(startDelayMs);
    } else if (!active && held()) {
        m_delay->start(qMax(0, minimumHoldMs - int(m_heldFor.elapsed())));
    } else {
        m_delay->stop();
    }
}

// Brings the desktop in line with `active` once the delay has passed.
void SleepInhibitor::settle()
{
    if (m_pending) return; // The reply handler settles again.
    if (m_active && !held()) acquire();
    else if (!m_active && held()) release();
}

void SleepInhibitor::acquire()
{
    m_pending = true;
    auto message = QDBusMessage::createMethodCall(portalService, portalPath,
        QStringLiteral("org.freedesktop.portal.Inhibit"), QStringLiteral("Inhibit"));
    const QVariantMap options{
        {QStringLiteral("reason"), m_reason},
        {QStringLiteral("handle_token"), QStringLiteral("fileclaw%1").arg(QRandomGenerator::global()->generate())},
    };
    message << QString() << suspendFlag << options;
    auto *watcher = new QDBusPendingCallWatcher(QDBusConnection::sessionBus().asyncCall(message), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this](QDBusPendingCallWatcher *call) {
        call->deleteLater();
        QDBusPendingReply<QDBusObjectPath> reply = *call;
        if (reply.isError()) {
            acquireFallback();
            return;
        }
        m_pending = false;
        m_request = reply.value();
        m_heldFor.start();
        Q_EMIT heldChanged();
        if (!m_active) m_delay->start(minimumHoldMs);
    });
}

void SleepInhibitor::acquireFallback()
{
    auto message = QDBusMessage::createMethodCall(powerService, powerPath, powerService + QStringLiteral(".Inhibit"),
                                                  QStringLiteral("Inhibit"));
    message << QCoreApplication::applicationName() << m_reason;
    auto *watcher = new QDBusPendingCallWatcher(QDBusConnection::sessionBus().asyncCall(message), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this](QDBusPendingCallWatcher *call) {
        call->deleteLater();
        m_pending = false;
        QDBusPendingReply<uint> reply = *call;
        if (!reply.isError()) {
            m_cookie = reply.value();
            m_heldFor.start();
            Q_EMIT heldChanged();
        }
        if (!m_active) m_delay->start(minimumHoldMs);
        else if (!held()) qWarning("Could not prevent idle sleep: %s", qPrintable(reply.error().message()));
    });
}

void SleepInhibitor::release()
{
    if (!m_request.path().isEmpty()) {
        QDBusConnection::sessionBus().asyncCall(QDBusMessage::createMethodCall(portalService, m_request.path(),
            QStringLiteral("org.freedesktop.portal.Request"), QStringLiteral("Close")));
        m_request = QDBusObjectPath();
        Q_EMIT heldChanged();
    }
    if (m_cookie != 0) {
        auto message = QDBusMessage::createMethodCall(powerService, powerPath, powerService + QStringLiteral(".Inhibit"),
                                                      QStringLiteral("UnInhibit"));
        message << m_cookie;
        QDBusConnection::sessionBus().asyncCall(message);
        m_cookie = 0;
        Q_EMIT heldChanged();
    }
}

TrayIcon::TrayIcon(QObject *parent)
    : QObject(parent)
{
}

TrayIcon::~TrayIcon()
{
    delete m_icon;
    delete m_menu;
}

bool TrayIcon::visible() const
{
    return m_icon && m_icon->isVisible();
}

bool TrayIcon::available() const
{
    return QSystemTrayIcon::isSystemTrayAvailable();
}

void TrayIcon::setVisible(bool visible)
{
    if (visible == this->visible()) return;
    if (visible && !m_icon) {
        m_menu = new QMenu;
        connect(m_menu->addAction(QIcon::fromTheme(QStringLiteral("window")), tr("Show FileClaw")),
                &QAction::triggered, this, &TrayIcon::activated);
        m_menu->addSeparator();
        connect(m_menu->addAction(QIcon::fromTheme(QStringLiteral("application-exit")), tr("Quit")),
                &QAction::triggered, this, &TrayIcon::quitRequested);
        m_icon = new QSystemTrayIcon(QApplication::windowIcon());
        m_icon->setToolTip(QCoreApplication::applicationName());
        m_icon->setContextMenu(m_menu);
        connect(m_icon, &QSystemTrayIcon::activated, this, [this](QSystemTrayIcon::ActivationReason reason) {
            if (reason == QSystemTrayIcon::Trigger || reason == QSystemTrayIcon::DoubleClick) Q_EMIT activated();
        });
    }
    if (m_icon) m_icon->setVisible(visible);
    Q_EMIT visibleChanged();
}

QString TrayIcon::toolTip() const
{
    return m_icon ? m_icon->toolTip() : QString();
}

void TrayIcon::setToolTip(const QString &text)
{
    if (m_icon) m_icon->setToolTip(text.isEmpty() ? QCoreApplication::applicationName() : text);
}
