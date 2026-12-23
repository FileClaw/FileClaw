//! `DesktopServices`, the desktop calls QML makes: file icons and types,
//! the clipboard, queue-finished actions and the language list. Also the
//! startup language choice.

use std::collections::HashMap;
use std::pin::Pin;

use cxx_qt::CxxQtType;
use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QString, QStringList, QVariant};
use fileclaw_core::{command, language};
use fileclaw_desktop::notifications;

use crate::qt::ffi as qt;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qvariant.h");
        type QVariant = cxx_qt_lib::QVariant;
        include!("cxx-qt-lib/qcolor.h");
        type QColor = cxx_qt_lib::QColor;

        include!("fileclaw_bridge/src/log_colors.h");
        #[namespace = "fileclaw"]
        unsafe fn color_log(document: *mut QObject, error: &QColor, warning: &QColor);
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        type DesktopServices = super::DesktopServicesRust;

        /// Settings → Language lists these; a change applies after a restart.
        #[qinvokable]
        fn languages(self: &DesktopServices) -> QVariant;
        #[qinvokable]
        #[cxx_name = "runQueueCommand"]
        fn run_queue_command(self: &DesktopServices, command: &QString) -> bool;
        #[qinvokable]
        #[cxx_name = "fileIcon"]
        fn file_icon(self: Pin<&mut DesktopServices>, name: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "fileType"]
        fn file_type(self: Pin<&mut DesktopServices>, name: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "playCompletionSound"]
        fn play_completion_sound(self: &DesktopServices);
        #[qinvokable]
        #[cxx_name = "notifyCompletion"]
        fn notify_completion(self: &DesktopServices, message: &QString);
        #[qinvokable]
        #[cxx_name = "copyText"]
        fn copy_text(self: &DesktopServices, text: &QString);
        /// Colors the errors and warnings in a text area that shows a message log.
        #[qinvokable]
        #[cxx_name = "colorLog"]
        unsafe fn color_log_text(
            self: &DesktopServices,
            document: *mut QObject,
            error: &QColor,
            warning: &QColor,
        );
    }
}

/// Caches hold this many names before starting over.
const CACHE_LIMIT: usize = 8192;

#[derive(Default)]
pub struct DesktopServicesRust {
    file_icons: HashMap<String, QString>,
    file_types: HashMap<String, QString>,
}

fn strings(list: &QStringList) -> Vec<String> {
    QList::<QString>::from(list)
        .iter()
        .map(QString::to_string)
        .collect()
}

/// The language codes the app has translations for.
fn translated() -> Vec<String> {
    strings(&qt::translation_files())
        .iter()
        .filter_map(|file| language::code_of(file).map(str::to_owned))
        .collect()
}

/// Installs the translation Settings → Language asks for. Call it before
/// any QML loads.
pub fn apply_saved_language() {
    let setting = qt::saved_language().to_string();
    let system = strings(&qt::system_ui_languages());
    if let Some(code) = language::choose(&setting, &translated(), &system) {
        qt::install_translation(&QString::from(code.as_str()));
    }
}

fn remember(cache: &mut HashMap<String, QString>, name: String, value: QString) {
    if cache.len() > CACHE_LIMIT {
        cache.clear();
    }
    cache.insert(name, value);
}

impl ffi::DesktopServices {
    fn languages(&self) -> QVariant {
        let mut rows = QList::<QVariant>::default();
        for code in language::offered(&translated()) {
            let code = QString::from(code.as_str());
            let name = QString::from(format!("{} ({code})", qt::language_name(&code)));
            let mut row = QMap::<QMapPair_QString_QVariant>::default();
            row.insert(QString::from("code"), QVariant::from(&code));
            row.insert(QString::from("name"), QVariant::from(&name));
            rows.append(QVariant::from(&row));
        }
        QVariant::from(&rows)
    }

    fn run_queue_command(&self, line: &QString) -> bool {
        command::run_detached(&line.to_string())
    }

    /// A file's icon, from its name alone, chosen as KIO chooses it: the theme's icon for the file's type, such as "video-x-matroska",
    /// else the type's generic icon, such as "video-x-generic", else
    /// "unknown".
    fn file_icon(self: Pin<&mut Self>, name: &QString) -> QString {
        let rust = self.rust_mut().get_mut();
        let key = name.to_string();
        if let Some(icon) = rust.file_icons.get(&key) {
            return icon.clone();
        }
        let details = strings(&qt::file_type_details(name));
        let [_, icon, generic, _] = <[String; 4]>::try_from(details).unwrap_or_default();
        let chosen = [icon, generic]
            .into_iter()
            .find(|candidate| {
                !candidate.is_empty() && qt::has_theme_icon(&QString::from(candidate.as_str()))
            })
            .unwrap_or_else(|| "unknown".to_owned());
        let icon = QString::from(chosen.as_str());
        remember(&mut rust.file_icons, key, icon.clone());
        icon
    }

    /// The desktop's description of a file's type from its name, such as
    /// "Matroska video"; empty when the name says nothing about the type.
    fn file_type(self: Pin<&mut Self>, name: &QString) -> QString {
        let rust = self.rust_mut().get_mut();
        let key = name.to_string();
        if let Some(text) = rust.file_types.get(&key) {
            return text.clone();
        }
        let text = QList::<QString>::from(&qt::file_type_details(name))
            .get(3)
            .cloned()
            .unwrap_or_default();
        remember(&mut rust.file_types, key, text.clone());
        text
    }

    fn play_completion_sound(&self) {
        qt::beep();
    }

    fn notify_completion(&self, message: &QString) {
        notifications::notify(
            &qt::application_name().to_string(),
            "folder-sync",
            &message.to_string(),
        );
    }

    fn copy_text(&self, text: &QString) {
        qt::copy_text(text);
    }

    // QML passes the live document of its own text area.
    unsafe fn color_log_text(
        &self,
        document: *mut ffi::QObject,
        error: &ffi::QColor,
        warning: &ffi::QColor,
    ) {
        unsafe { ffi::color_log(document, error, warning) };
    }
}
