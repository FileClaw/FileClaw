//! `DesktopServices`, the desktop calls QML makes: file icons and types,
//! the clipboard, queue-finished actions and the language list. Also the
//! startup language choice.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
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
    }
}

/// Caches hold this many names before starting over.
const CACHE_LIMIT: usize = 8192;

#[derive(Default)]
pub struct DesktopServicesRust {
    file_icons: HashMap<String, QString>,
    file_types: HashMap<String, QString>,
    icon_theme: String,
    theme_icon_names: HashSet<String>,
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

/// Every icon name the theme itself has, leaving out the themes it falls
/// back on.
fn icon_names_in(theme: &str, roots: &[String]) -> HashSet<String> {
    let mut names = HashSet::new();
    if theme.is_empty() {
        return names;
    }
    let mut visited = HashSet::new();
    let mut folders: Vec<PathBuf> = roots
        .iter()
        .map(|root| Path::new(root).join(theme))
        .collect();
    while let Some(folder) = folders.pop() {
        // Links may lead back up the tree.
        let Ok(real) = folder.canonicalize() else {
            continue;
        };
        if !visited.insert(real) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // Follows links, as the theme lookup does.
            let Ok(metadata) = std::fs::metadata(&path) else {
                continue;
            };
            if metadata.is_dir() {
                folders.push(path);
            } else if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("svg" | "svgz" | "png")
            ) && let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
            {
                names.insert(stem.to_owned());
            }
        }
    }
    names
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

    /// A file's icon, from its name alone. As in FileZilla, this is the icon
    /// of the app that opens that type, such as VLC's for "a.mkv". Without
    /// one it is the theme's icon for the type. Like GTK, a name the user's
    /// own theme draws wins over one only a fallback theme has, so a video
    /// gets the theme's video icon, not Breeze's matroska.
    fn file_icon(self: Pin<&mut Self>, name: &QString) -> QString {
        let rust = self.rust_mut().get_mut();
        let theme = qt::icon_theme_name().to_string();
        if theme != rust.icon_theme {
            rust.theme_icon_names = icon_names_in(&theme, &strings(&qt::icon_theme_search_paths()));
            rust.icon_theme = theme;
            rust.file_icons.clear();
        }
        let key = name.to_string();
        if let Some(icon) = rust.file_icons.get(&key) {
            return icon.clone();
        }
        let details = strings(&qt::file_type_details(name));
        let [mime_type, icon, generic, _] = <[String; 4]>::try_from(details).unwrap_or_default();
        let mut candidates = Vec::new();
        if !mime_type.is_empty() {
            let app = qt::preferred_application_icon(&QString::from(mime_type.as_str()));
            if !app.is_empty() && !app.to_string().starts_with('/') && qt::has_theme_icon(&app) {
                candidates.push(app.to_string());
            }
        }
        candidates.extend([icon, generic]);
        candidates.retain(|candidate| !candidate.is_empty());
        let chosen = candidates
            .iter()
            .find(|candidate| rust.theme_icon_names.contains(*candidate))
            .or_else(|| {
                candidates
                    .iter()
                    .find(|candidate| qt::has_theme_icon(&QString::from(candidate.as_str())))
            })
            .map_or("text-x-generic", String::as_str);
        let icon = QString::from(chosen);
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_scan_reads_icon_names_and_survives_link_loops() {
        let root = tempfile_dir();
        let theme = root.join("Test");
        std::fs::create_dir_all(theme.join("16x16/mimetypes")).unwrap();
        for file in [
            "video-x-generic.svg",
            "text-plain.png",
            "a.b.svgz",
            "notes.txt",
        ] {
            std::fs::write(theme.join("16x16/mimetypes").join(file), b"").unwrap();
        }
        std::os::unix::fs::symlink(&theme, theme.join("16x16/loop")).unwrap();
        let names = icon_names_in("Test", &[root.to_string_lossy().into_owned()]);
        let mut names: Vec<_> = names.into_iter().collect();
        names.sort();
        assert_eq!(names, ["a.b", "text-plain", "video-x-generic"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fileclaw-icons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
