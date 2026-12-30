use cxx_qt_build::{CxxQtBuilder, QmlModule};
#[path = "../kf6.rs"]
mod kf6;

/// The app's QML, as the FileClaw.App module.
const QML: &[&str] = &[
    "qml/ActivityLight.qml",
    "qml/BookmarkManager.qml",
    "qml/BusyDelay.qml",
    "qml/ClearPrivateData.qml",
    "qml/ColumnHeader.qml",
    "qml/ColumnMenu.qml",
    "qml/DebugSettings.qml",
    "qml/DesktopPreferences.qml",
    "qml/WindowLifecycle.qml",
    "qml/DialogButtons.qml",
    "qml/DialogGroup.qml",
    "qml/DialogTree.qml",
    "qml/AlreadyEditingDialog.qml",
    "qml/EditChangedDialog.qml",
    "qml/EditorDialog.qml",
    "qml/EntryIcon.qml",
    "qml/FileList.qml",
    "qml/FolderHistory.qml",
    "qml/FolderPane.qml",
    "qml/ListZoom.qml",
    "qml/Main.qml",
    "qml/MessageLog.qml",
    "qml/PaneMenu.qml",
    "qml/PathBar.qml",
    "qml/PermissionsDialog.qml",
    "qml/PrivateKeySelector.qml",
    "qml/QuickSearch.qml",
    "qml/QuickconnectBar.qml",
    "qml/ProxyCredentials.qml",
    "qml/ProxySettings.qml",
    "qml/QueueCompletion.qml",
    "qml/QuitDialog.qml",
    "qml/SavedSitesMenu.qml",
    "qml/SearchPane.qml",
    "qml/SiteManager.qml",
    "qml/SortHeader.qml",
    "qml/StartupDialog.qml",
    "qml/TransferDropArea.qml",
    "qml/TransferQueue.qml",
    "qml/WheelScroll.qml",
    "qml/ZoomShortcuts.qml",
];

/// Scripts the QML imports by relative path, so they sit next to it.
const SCRIPTS: &[&str] = &["qml/DateFormat.js", "qml/SizeFormat.js"];

fn main() {
    println!("cargo::rerun-if-changed=rust/kf6.rs");
    println!("cargo::rerun-if-changed=rust/app/startup.h");
    let kf6 = kf6::kf6_include_root();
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
            for library in [
                "KService",
                "KCoreAddons",
                "KIOCore",
                "KIOGui",
                "KIO",
                "KDBusAddons",
                "KWindowSystem",
            ] {
                build.include(kf6.join(library));
            }
        })
    }
    .build();
    println!("cargo::rustc-link-lib=KF6DBusAddons");
    println!("cargo::rustc-link-lib=KF6WindowSystem");
}
