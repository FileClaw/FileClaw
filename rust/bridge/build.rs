use cxx_qt_build::{CxxQtBuilder, QmlModule};
#[path = "../kf6.rs"]
mod kf6;

fn main() {
    println!("cargo::rerun-if-changed=../kf6.rs");
    println!("cargo::rerun-if-changed=src/qt.h");
    println!("cargo::rerun-if-changed=src/kde.h");
    println!("cargo::rerun-if-changed=src/kio.h");
    println!("cargo::rerun-if-changed=src/tray.h");
    println!("cargo::rerun-if-changed=src/log_colors.h");
    let kf6 = kf6::kf6_include_root();
    let builder = CxxQtBuilder::new_qml_module(QmlModule::new("FileClaw.Bridge"))
        .qt_module("Qml")
        .qt_module("Gui")
        .qt_module("Quick")
        .qt_module("Widgets")
        .file("src/lib.rs")
        .file("src/file_list_model.rs")
        .file("src/secret_store.rs")
        .file("src/desktop_session.rs")
        .file("src/desktop_services.rs")
        .file("src/local_filesystem.rs")
        .file("src/file_editor.rs")
        .file("src/file_mode.rs")
        .file("src/tray_icon.rs")
        .file("src/qt.rs");
    // SAFETY: only adds header folders to the C++ compiler's search path.
    unsafe {
        builder.cc_builder(|build| {
            for library in ["KService", "KCoreAddons", "KIOCore", "KIOGui", "KIO"] {
                build.include(kf6.join(library));
            }
        })
    }
    .build()
    .export();
    println!("cargo::rustc-link-lib=KF6KIOGui");
    println!("cargo::rustc-link-lib=KF6KIOCore");
    println!("cargo::rustc-link-lib=KF6Service");
    println!("cargo::rustc-link-lib=KF6CoreAddons");
}
