use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    println!("cargo::rerun-if-changed=src/runner.h");
    CxxQtBuilder::new_qml_module(QmlModule::new("FileClaw.Testing"))
        .files(["src/main.rs", "src/test_files.rs"])
        .qt_module("QuickTest")
        .qt_module("Quick")
        .crate_include_root(Some("src".into()))
        .build();
}
