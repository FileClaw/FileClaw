//! Thin calls into Qt and KDE Frameworks that cxx-qt-lib has no Rust version
//! of, declared once for the whole bridge: a C++ function declared in two
//! bridges would be defined twice.

#[cxx_qt::bridge]
pub mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        type QStringList = cxx_qt_lib::QStringList;

        include!("fileclaw_bridge/src/qt.h");
        #[namespace = "fileclaw"]
        fn application_name() -> QString;
        #[namespace = "fileclaw"]
        fn file_type_details(name: &QString) -> QStringList;
        #[namespace = "fileclaw"]
        fn has_theme_icon(name: &QString) -> bool;
        #[namespace = "fileclaw"]
        fn icon_theme_name() -> QString;
        #[namespace = "fileclaw"]
        fn icon_theme_search_paths() -> QStringList;
        #[namespace = "fileclaw"]
        fn copy_text(text: &QString);
        #[namespace = "fileclaw"]
        fn beep();
        #[namespace = "fileclaw"]
        fn translation_files() -> QStringList;
        #[namespace = "fileclaw"]
        fn language_name(code: &QString) -> QString;
        #[namespace = "fileclaw"]
        fn system_ui_languages() -> QStringList;
        #[namespace = "fileclaw"]
        fn saved_language() -> QString;
        #[namespace = "fileclaw"]
        fn install_translation(code: &QString) -> bool;

        include!("fileclaw_bridge/src/kde.h");
        #[namespace = "fileclaw"]
        fn preferred_application_icon(mime_type: &QString) -> QString;
        #[namespace = "fileclaw"]
        fn preferred_application_id(mime_type: &QString) -> QString;
        #[namespace = "fileclaw"]
        fn text_editor_name() -> QString;
        #[namespace = "fileclaw"]
        fn mime_type_for_path(path: &QString) -> QString;
    }
}
