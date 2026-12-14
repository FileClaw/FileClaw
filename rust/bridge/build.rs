use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    CxxQtBuilder::new_qml_module(QmlModule::new("FileClaw.Bridge"))
        .qt_module("Qml")
        .file("src/lib.rs")
        .file("src/file_list_model.rs")
        .build();
}
