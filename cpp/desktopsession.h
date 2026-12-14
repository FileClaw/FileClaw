#pragma once

#include <QDBusObjectPath>
#include <QElapsedTimer>
#include <QObject>
#include <QPointer>

class QMenu;
class QTimer;
class QSystemTrayIcon;

// Holds off idle sleep while `active` is true. Uses the desktop portal, which Plasma
// and GNOME both provide, and falls back to the freedesktop PowerManagement service.
// Only automatic suspend is inhibited: the user can still suspend by hand.
// Work shorter than two seconds, such as a quick folder listing, is not worth an
// inhibition, and the desktop can lose one that is withdrawn before it is registered.
class SleepInhibitor : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool active READ active WRITE setActive NOTIFY activeChanged)
    Q_PROPERTY(bool held READ held NOTIFY heldChanged)
    Q_PROPERTY(QString reason READ reason WRITE setReason)

public:
    explicit SleepInhibitor(QObject *parent = nullptr);
    ~SleepInhibitor() override;

    bool active() const { return m_active; }
    void setActive(bool active);
    // Whether an inhibition is currently registered with the desktop.
    bool held() const { return !m_request.path().isEmpty() || m_cookie != 0; }
    QString reason() const { return m_reason; }
    void setReason(const QString &reason) { m_reason = reason; }

Q_SIGNALS:
    void activeChanged();
    void heldChanged();

private:
    void acquire();
    void release();
    void acquireFallback();
    void settle();

    bool m_active = false;
    bool m_pending = false;
    QString m_reason;
    QDBusObjectPath m_request;
    uint m_cookie = 0;
    QTimer *m_delay;
    QElapsedTimer m_heldFor;
};

// A system tray icon with Show and Quit entries. On Plasma it is a StatusNotifierItem;
// GNOME shows it only with the AppIndicator extension, so `available` can be false.
class TrayIcon : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool visible READ visible WRITE setVisible NOTIFY visibleChanged)
    Q_PROPERTY(bool available READ available CONSTANT)
    Q_PROPERTY(QString toolTip READ toolTip WRITE setToolTip)

public:
    explicit TrayIcon(QObject *parent = nullptr);
    ~TrayIcon() override;

    bool visible() const;
    void setVisible(bool visible);
    bool available() const;
    QString toolTip() const;
    void setToolTip(const QString &text);

Q_SIGNALS:
    void visibleChanged();
    void activated();
    void quitRequested();

private:
    QSystemTrayIcon *m_icon = nullptr;
    QMenu *m_menu = nullptr;
};
