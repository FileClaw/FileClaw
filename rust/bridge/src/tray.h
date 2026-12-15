#pragma once

// The system tray icon. On Plasma, Qt shows it as a StatusNotifierItem;
// GNOME shows it only with the AppIndicator extension.

#include <QtCore/QCoreApplication>
#include <QtGui/QIcon>
#include <QtWidgets/QApplication>
#include <QtWidgets/QMenu>
#include <QtWidgets/QSystemTrayIcon>
#include <memory>

namespace fileclaw {

// A hidden tray icon with Show and Quit entries, which emit the tray
// object's activated and quitRequested signals.
template<typename Tray>
std::unique_ptr<QSystemTrayIcon>
new_tray_icon(Tray& tray)
{
    auto* menu = new QMenu;
    QObject::connect(menu->addAction(QIcon::fromTheme(QStringLiteral("window")), QStringLiteral("Show FileClaw")),
        &QAction::triggered, &tray, [&tray] { Q_EMIT tray.activated(); });
    menu->addSeparator();
    QObject::connect(menu->addAction(QIcon::fromTheme(QStringLiteral("application-exit")), QStringLiteral("Quit")),
        &QAction::triggered, &tray, [&tray] { Q_EMIT tray.quitRequested(); });
    auto icon = std::make_unique<QSystemTrayIcon>(QApplication::windowIcon());
    icon->setToolTip(QCoreApplication::applicationName());
    icon->setContextMenu(menu);
    // The icon does not own its menu.
    QObject::connect(icon.get(), &QObject::destroyed, [menu] { delete menu; });
    QObject::connect(icon.get(), &QSystemTrayIcon::activated, &tray,
        [&tray](QSystemTrayIcon::ActivationReason reason) {
            if (reason == QSystemTrayIcon::Trigger || reason == QSystemTrayIcon::DoubleClick) {
                Q_EMIT tray.activated();
            }
        });
    return icon;
}

inline bool
tray_available()
{
    return QSystemTrayIcon::isSystemTrayAvailable();
}

inline bool
tray_visible(const QSystemTrayIcon& icon)
{
    return icon.isVisible();
}

inline void
set_tray_visible(QSystemTrayIcon& icon, bool visible)
{
    icon.setVisible(visible);
}

inline QString
tray_tool_tip(const QSystemTrayIcon& icon)
{
    return icon.toolTip();
}

// An empty text shows the app's name.
inline void
set_tray_tool_tip(QSystemTrayIcon& icon, const QString& text)
{
    icon.setToolTip(text.isEmpty() ? QCoreApplication::applicationName() : text);
}

}
