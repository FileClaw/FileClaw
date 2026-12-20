//! `FileEditor`, View/Edit: chooses the program for a file as Settings →
//! File editing describes, starts it, and watches downloaded copies so
//! changes can be offered for upload. The rules are in
//! `fileclaw_core::editor`; this adds the desktop.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QMap, QMapPair_QString_QVariant, QString, QVariant};
use fileclaw_core::command;
use fileclaw_core::editor::{self, Choice, Desktop, Settings, Watcher};

use crate::qt::ffi as qt;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qmap.h");
        type QMap_QString_QVariant = cxx_qt_lib::QMap<cxx_qt_lib::QMapPair_QString_QVariant>;

        include!("fileclaw_bridge/src/kio.h");
        #[namespace = "fileclaw"]
        fn launch_desktop_entry(editor: Pin<&mut FileEditor>, id: &QString, path: &QString)
        -> bool;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(QString, text_editor, cxx_name = "textEditor", READ = text_editor, CONSTANT)]
        type FileEditor = super::FileEditorRust;

        /// The name of the desktop's editor for text files.
        #[cxx_name = "textEditorName"]
        fn text_editor(self: &FileEditor) -> QString;

        /// A new empty folder for one downloaded copy, inside a folder made
        /// for this run and removed when the app quits.
        #[qinvokable]
        #[cxx_name = "newDirectory"]
        fn new_directory(self: Pin<&mut FileEditor>) -> QString;
        /// Opens `path`; returns an error to show, or an empty string.
        #[qinvokable]
        fn open(
            self: Pin<&mut FileEditor>,
            path: &QString,
            settings: &QMap_QString_QVariant,
        ) -> QString;
        /// Checks a settings page: an empty string, or what is wrong.
        #[qinvokable]
        #[cxx_name = "checkCommand"]
        fn check_command(self: &FileEditor, command_line: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "checkAssociations"]
        fn check_associations(self: &FileEditor, text: &QString) -> QString;
        #[qinvokable]
        fn watch(self: Pin<&mut FileEditor>, path: &QString) -> bool;
        #[qinvokable]
        fn unwatch(self: Pin<&mut FileEditor>, path: &QString);
        /// Stops watching and deletes a downloaded copy and the folder made
        /// for it.
        #[qinvokable]
        fn discard(self: Pin<&mut FileEditor>, path: &QString);

        #[qsignal]
        fn modified(self: Pin<&mut FileEditor>, path: &QString);
        #[qsignal]
        #[cxx_name = "launchFailed"]
        fn launch_failed(self: Pin<&mut FileEditor>, path: &QString, message: &QString);
    }

    impl cxx_qt::Threading for FileEditor {}
}

#[derive(Default)]
pub struct FileEditorRust {
    root: Option<tempfile::TempDir>,
    watcher: Watcher,
    /// Set while the one-second check runs.
    polling: Option<Arc<AtomicBool>>,
}

impl Drop for FileEditorRust {
    fn drop(&mut self) {
        if let Some(polling) = self.polling.take() {
            polling.store(false, Ordering::SeqCst);
        }
    }
}

/// KDE Frameworks' answers, so programs match the rest of the desktop.
struct Kde;

impl Desktop for Kde {
    fn mime_type(&self, path: &str) -> String {
        qt::mime_type_for_path(&QString::from(path)).to_string()
    }

    fn preferred_application(&self, mime_type: &str) -> Option<String> {
        let id = qt::preferred_application_id(&QString::from(mime_type)).to_string();
        (!id.is_empty()).then_some(id)
    }

    fn program_exists(&self, program: &str) -> bool {
        editor::program_exists(program)
    }
}

type Map = QMap<QMapPair_QString_QVariant>;

/// A setting as QML passes it, which may be a number of any kind.
fn number(map: &Map, key: &str) -> Option<i32> {
    let value = map.get(&QString::from(key))?;
    value
        .value::<i32>()
        .or_else(|| value.value::<i64>().and_then(|n| i32::try_from(n).ok()))
        .or_else(|| value.value::<f64>().map(|n| n as i32))
}

fn text(map: &Map, key: &str) -> String {
    map.get(&QString::from(key))
        .and_then(|value| value.value::<QString>())
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn settings(map: &Map) -> Settings {
    Settings {
        editor_mode: number(map, "editorMode").unwrap_or(0),
        custom_editor: text(map, "customEditor"),
        use_associations: map
            .get(&QString::from("useAssociations"))
            .and_then(|value: QVariant| value.value::<bool>())
            .unwrap_or(true),
        associations: text(map, "associations"),
    }
}

impl ffi::FileEditor {
    fn text_editor(&self) -> QString {
        qt::text_editor_name()
    }

    fn new_directory(self: Pin<&mut Self>) -> QString {
        let rust = self.rust_mut().get_mut();
        if rust.root.is_none() {
            rust.root = tempfile::Builder::new()
                .prefix("fileclaw-edit-")
                .tempdir()
                .ok();
        }
        let Some(root) = &rust.root else {
            return QString::default();
        };
        let folder = root.path().join(uuid::Uuid::new_v4().to_string());
        match std::fs::create_dir(&folder) {
            Ok(()) => QString::from(folder.to_string_lossy().as_ref()),
            Err(_) => QString::default(),
        }
    }

    fn open(self: Pin<&mut Self>, path: &QString, map: &Map) -> QString {
        let path = path.to_string();
        if std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_symlink()) {
            return QString::from("To edit a linked file, open the target file directly.");
        }
        match editor::choose(&Kde, &path, &settings(map)) {
            Choice::Command(mut words) => {
                let program = words.remove(0);
                let folder = std::path::absolute(&path)
                    .ok()
                    .and_then(|file| file.parent().map(Path::to_owned));
                if command::start_in(&program, &words, folder.as_deref()) {
                    QString::default()
                } else {
                    QString::from(format!("{program} could not be started."))
                }
            }
            Choice::Desktop(service) => {
                let id = QString::from(service.as_str());
                if ffi::launch_desktop_entry(self, &id, &QString::from(path.as_str())) {
                    QString::default()
                } else {
                    QString::from(format!("The program {service} could not be found."))
                }
            }
            Choice::Error(error) => QString::from(error),
        }
    }

    fn check_command(&self, command_line: &QString) -> QString {
        editor::check_command(&Kde, &command_line.to_string())
            .map(QString::from)
            .unwrap_or_default()
    }

    fn check_associations(&self, text: &QString) -> QString {
        editor::check_associations(&Kde, &text.to_string())
            .map(QString::from)
            .unwrap_or_default()
    }

    fn watch(mut self: Pin<&mut Self>, path: &QString) -> bool {
        let thread = self.qt_thread();
        let rust = self.as_mut().rust_mut().get_mut();
        rust.start_watch(Path::new(&path.to_string()), |running| {
            std::thread::Builder::new()
                .name("edit-watcher".into())
                .spawn(move || {
                    while running.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_secs(1));
                        if !running.load(Ordering::SeqCst)
                            || thread.queue(|object| object.poll()).is_err()
                        {
                            break;
                        }
                    }
                })
                .map(|_| ())
        })
    }

    fn unwatch(self: Pin<&mut Self>, path: &QString) {
        let rust = self.rust_mut().get_mut();
        rust.watcher.unwatch(Path::new(&path.to_string()));
        if rust.watcher.is_empty()
            && let Some(polling) = rust.polling.take()
        {
            polling.store(false, Ordering::SeqCst);
        }
    }

    fn discard(mut self: Pin<&mut Self>, path: &QString) {
        self.as_mut().unwatch(path);
        // Only copies inside this run's edit folder are ever deleted.
        let Some(root) = &self.root else { return };
        let Some(folder) = std::path::absolute(path.to_string())
            .ok()
            .and_then(|file| file.parent().map(PathBuf::from))
        else {
            return;
        };
        if folder.parent() == Some(root.path()) {
            let _ = std::fs::remove_dir_all(folder);
        }
    }

    /// Reports copies that changed since the last check.
    fn poll(mut self: Pin<&mut Self>) {
        let changed = self.as_mut().rust_mut().get_mut().watcher.changed();
        for path in changed {
            self.as_mut()
                .modified(&QString::from(path.to_string_lossy().as_ref()));
        }
    }
}

impl FileEditorRust {
    fn start_watch(
        &mut self,
        path: &Path,
        spawn: impl FnOnce(Arc<AtomicBool>) -> std::io::Result<()>,
    ) -> bool {
        if self.polling.is_none() {
            let running = Arc::new(AtomicBool::new(true));
            if spawn(running.clone()).is_err() {
                return false;
            }
            self.polling = Some(running);
        }
        self.watcher.watch(path);
        true
    }
}

#[test]
fn failed_watcher_creation_leaves_monitoring_retryable() {
    let mut editor = FileEditorRust::default();
    let path = Path::new("test.txt");
    assert!(!editor.start_watch(path, |_| Err(std::io::Error::other("no threads"))));
    assert!(editor.watcher.is_empty() && editor.polling.is_none());
    assert!(editor.start_watch(path, |_| Ok(())));
    assert!(editor.polling.is_some() && !editor.watcher.is_empty());
}
