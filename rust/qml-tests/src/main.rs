//! Runs the QML tests like `qmltestrunner`, with FileClaw's Rust bridge
//! linked in so the QML can create its objects, and `FileClaw.Testing` for
//! scratch files. Runs every test in the repository's tests folder unless
//! -input names others:
//!   cargo run -p fileclaw-qml-tests
//!   cargo run -p fileclaw-qml-tests -- -input tests/tst_panes.qml
//!
//! Tests that need the desktop's secret service run when
//! FILECLAW_SECRET_TESTS=1; tests that need the server from
//! tools/sftp-fixture.sh run when SFTP_FIXTURE_DIR and SFTP_FIXTURE_PORT name
//! it. They pass as skipped otherwise.

mod test_files;

use cxx_qt_lib::{QByteArray, QList};
use std::os::unix::ffi::OsStrExt;
// Links the bridge's QML module into this binary.
use fileclaw_bridge as _;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qlist.h");
        include!("cxx-qt-lib/qbytearray.h");
        type QByteArray = cxx_qt_lib::QByteArray;
        type QList_QByteArray = cxx_qt_lib::QList<cxx_qt_lib::QByteArray>;
    }

    #[namespace = "fileclaw_qml_tests"]
    unsafe extern "C++" {
        include!("fileclaw-qml-tests/runner.h");
        fn run_quick_tests(args: &QList_QByteArray, source_dir: &QByteArray) -> i32;
    }
}

fn main() {
    // Saved passwords go to a folder of their own, so tests never touch the
    // user's.
    // SAFETY: no other thread runs yet.
    unsafe { std::env::set_var("FILECLAW_SECRETS_FOLDER", "FileClaw SFTP test") };
    cxx_qt::init_crate!(fileclaw_bridge);
    let mut args = QList::<QByteArray>::default();
    for arg in std::env::args_os() {
        args.append(QByteArray::from(arg.as_bytes()));
    }
    let tests = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests");
    std::process::exit(ffi::run_quick_tests(&args, &QByteArray::from(tests)));
}
