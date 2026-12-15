use cxx_qt_build::{CxxQtBuilder, QmlModule};
use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-changed=src/qt.h");
    println!("cargo::rerun-if-changed=src/kde.h");
    println!("cargo::rerun-if-changed=src/kio.h");
    println!("cargo::rerun-if-changed=src/tray.h");
    let kf6 = kf6_include_root();
    let builder = CxxQtBuilder::new_qml_module(QmlModule::new("FileClaw.Bridge"))
        .qt_module("Qml")
        .qt_module("Gui")
        .qt_module("Widgets")
        .file("src/lib.rs")
        .file("src/file_list_model.rs")
        .file("src/secret_store.rs")
        .file("src/desktop_session.rs")
        .file("src/desktop_services.rs")
        .file("src/local_filesystem.rs")
        .file("src/file_editor.rs")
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

/// The folder KDE Frameworks 6 keep their headers in, such as
/// /usr/include/KF6. KService has no pkg-config file, so this goes through
/// KCoreAddons, which every KService install has.
fn kf6_include_root() -> PathBuf {
    let output = std::process::Command::new("pkg-config")
        .args(["--cflags-only-I", "KF6CoreAddons"])
        .output()
        .unwrap_or_else(|error| panic!("run pkg-config for KF6CoreAddons: {error}"));
    assert!(
        output.status.success(),
        "pkg-config does not know KF6CoreAddons: install kcoreaddons"
    );
    String::from_utf8(output.stdout)
        .expect("pkg-config prints UTF-8")
        .split_whitespace()
        .filter_map(|flag| flag.strip_prefix("-I"))
        .find(|dir| dir.ends_with("KCoreAddons"))
        .and_then(|dir| PathBuf::from(dir).parent().map(PathBuf::from))
        .expect("pkg-config names the KCoreAddons header folder")
}
