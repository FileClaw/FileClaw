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
/// KCoreAddons, which every KService install has, unless KF6_INCLUDE_DIR
/// names it.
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
