//! `TrayIcon`, the system tray icon with Show and Quit entries. QML shows it
//! when Settings asks for it; `available` is false where the desktop has no
//! tray, such as GNOME without the AppIndicator extension.

use std::pin::Pin;

use cxx::UniquePtr;
use cxx_qt::CxxQtType;
use cxx_qt_lib::QString;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("fileclaw_bridge/src/tray.h");
        type QSystemTrayIcon;
        #[namespace = "fileclaw"]
        fn new_tray_icon(tray: Pin<&mut TrayIcon>) -> UniquePtr<QSystemTrayIcon>;
        #[namespace = "fileclaw"]
        fn tray_available() -> bool;
        #[namespace = "fileclaw"]
        fn tray_visible(icon: &QSystemTrayIcon) -> bool;
        #[namespace = "fileclaw"]
        fn set_tray_visible(icon: Pin<&mut QSystemTrayIcon>, visible: bool);
        #[namespace = "fileclaw"]
        fn tray_tool_tip(icon: &QSystemTrayIcon) -> QString;
        #[namespace = "fileclaw"]
        fn set_tray_tool_tip(icon: Pin<&mut QSystemTrayIcon>, text: &QString);
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(bool, visible, READ = is_visible, WRITE = set_visible, NOTIFY)]
        #[qproperty(bool, available, READ = is_available, CONSTANT)]
        #[qproperty(QString, tool_tip, cxx_name = "toolTip", READ = tool_tip, WRITE = set_tool_tip)]
        type TrayIcon = super::TrayIconRust;

        #[cxx_name = "isVisible"]
        fn is_visible(self: &TrayIcon) -> bool;
        #[cxx_name = "setVisible"]
        fn set_visible(self: Pin<&mut TrayIcon>, visible: bool);
        #[cxx_name = "isAvailable"]
        fn is_available(self: &TrayIcon) -> bool;
        #[cxx_name = "toolTipText"]
        fn tool_tip(self: &TrayIcon) -> QString;
        #[cxx_name = "setToolTip"]
        fn set_tool_tip(self: Pin<&mut TrayIcon>, text: QString);

        /// The icon was clicked, or Show was chosen.
        #[qsignal]
        fn activated(self: Pin<&mut TrayIcon>);
        #[qsignal]
        #[cxx_name = "quitRequested"]
        fn quit_requested(self: Pin<&mut TrayIcon>);
    }
}

/// Made the first time the icon is shown.
#[derive(Default)]
pub struct TrayIconRust {
    icon: Option<UniquePtr<ffi::QSystemTrayIcon>>,
}

impl ffi::TrayIcon {
    fn is_visible(&self) -> bool {
        self.icon
            .as_ref()
            .and_then(|icon| icon.as_ref())
            .is_some_and(ffi::tray_visible)
    }

    fn set_visible(mut self: Pin<&mut Self>, visible: bool) {
        if visible == self.is_visible() {
            return;
        }
        if visible && self.icon.is_none() {
            let icon = ffi::new_tray_icon(self.as_mut());
            self.as_mut().rust_mut().get_mut().icon = Some(icon);
        }
        if let Some(icon) = self
            .as_mut()
            .rust_mut()
            .get_mut()
            .icon
            .as_mut()
            .and_then(|icon| icon.as_mut())
        {
            ffi::set_tray_visible(icon, visible);
        }
        self.visible_changed();
    }

    fn is_available(&self) -> bool {
        ffi::tray_available()
    }

    fn tool_tip(&self) -> QString {
        self.icon
            .as_ref()
            .and_then(|icon| icon.as_ref())
            .map(ffi::tray_tool_tip)
            .unwrap_or_default()
    }

    fn set_tool_tip(self: Pin<&mut Self>, text: QString) {
        if let Some(icon) = self
            .rust_mut()
            .get_mut()
            .icon
            .as_mut()
            .and_then(|icon| icon.as_mut())
        {
            ffi::set_tray_tool_tip(icon, &text);
        }
    }
}
