use cxx_qt_build::{CxxQtBuilder, QmlModule};
use std::path::PathBuf;

/// The app's QML, as the FileClaw.App module.
const QML: &[&str] = &[
    "qml/BookmarkManager.qml",
    "qml/BusyDelay.qml",
    "qml/ClearPrivateData.qml",
    "qml/ColumnHeader.qml",
    "qml/ColumnMenu.qml",
    "qml/DesktopPreferences.qml",
    "qml/DialogGroup.qml",
    "qml/DialogTree.qml",
    "qml/EditorDialog.qml",
    "qml/FileList.qml",
    "qml/FolderHistory.qml",
    "qml/FolderPane.qml",
    "qml/ListZoom.qml",
    "qml/Main.qml",
    "qml/MessageLog.qml",
    "qml/PaneMenu.qml",
    "qml/PrivateKeySelector.qml",
    "qml/QuickSearch.qml",
    "qml/SiteManager.qml",
    "qml/SortHeader.qml",
    "qml/StatusDot.qml",
    "qml/TransferQueue.qml",
    "qml/ZoomShortcuts.qml",
];

/// Scripts the QML imports by relative path, so they sit next to it.
const SCRIPTS: &[&str] = &["qml/DateFormat.js", "qml/SizeFormat.js"];

fn main() {
    println!("cargo::rerun-if-changed=rust/app/startup.h");
    let kf6 = kf6_include_root();
    let builder = CxxQtBuilder::new_qml_module(QmlModule::new("FileClaw.App").qml_files(QML))
        .file("rust/app/main.rs")
        .qrc_resources(SCRIPTS)
        .qrc("data/fileclaw.qrc")
        .qt_module("Quick")
        .qt_module("QuickControls2")
        .qt_module("Widgets");
    // SAFETY: only adds header folders to the C++ compiler's search path.
    unsafe {
        builder.cc_builder(|build| {
            // The bridge's headers include these.
            for library in ["KService", "KCoreAddons", "KIOCore", "KIOGui", "KIO"] {
                build.include(kf6.join(library));
            }
        })
    }
    .build();
}

/// The folder KDE Frameworks 6 keep their headers in, such as
/// /usr/include/KF6, found through KCoreAddons' pkg-config file unless
/// KF6_INCLUDE_DIR names it.
fn kf6_include_root() -> PathBuf {
    println!("cargo::rerun-if-env-changed=KF6_INCLUDE_DIR");
    if let Some(dir) = std::env::var_os("KF6_INCLUDE_DIR") {
        return PathBuf::from(dir);
    }
    let from_pkg_config = std::process::Command::new("pkg-config")
        .args(["--cflags-only-I", "KF6CoreAddons"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            String::from_utf8(output.stdout)
                .expect("pkg-config prints UTF-8")
                .split_whitespace()
                .filter_map(|flag| flag.strip_prefix("-I"))
                .find(|dir| dir.ends_with("KCoreAddons"))
                .and_then(|dir| PathBuf::from(dir).parent().map(PathBuf::from))
        });
    // Debian and Ubuntu ship no pkg-config file for KCoreAddons.
    let root = from_pkg_config.unwrap_or_else(|| PathBuf::from("/usr/include/KF6"));
    assert!(
        root.join("KCoreAddons").is_dir(),
        "no KDE Frameworks 6 headers in {}: install kcoreaddons, or set KF6_INCLUDE_DIR",
        root.display()
    );
    root
}
