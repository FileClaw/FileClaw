//! FileClaw's startup: makes the application, picks the language, gives
//! Main.qml its paths and desktop objects, and runs.

use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use cxx_qt_lib::{
    QByteArray, QMap, QMapPair_QString_QVariant, QQmlApplicationEngine, QString, QUrl, QVariant,
    QVector,
};

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qguiapplication.h");
        type QGuiApplication = cxx_qt_lib::QGuiApplication;
        include!("cxx-qt-lib/qqmlapplicationengine.h");
        type QQmlApplicationEngine = cxx_qt_lib::QQmlApplicationEngine;
        include!("cxx-qt-lib/core/qvector/qvector_QByteArray.h");
        type QVector_QByteArray = cxx_qt_lib::QVector<cxx_qt_lib::QByteArray>;
        include!("cxx-qt-lib/qmap.h");
        type QMap_QString_QVariant = cxx_qt_lib::QMap<cxx_qt_lib::QMapPair_QString_QVariant>;
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    #[namespace = "fileclaw"]
    unsafe extern "C++" {
        include!("fileclaw/rust/app/startup.h");
        fn new_application(
            args: &QVector_QByteArray,
            version: &QString,
        ) -> UniquePtr<QGuiApplication>;
        fn config_location() -> QString;
        fn data_location() -> QString;
        fn load_main(engine: Pin<&mut QQmlApplicationEngine>, values: &QMap_QString_QVariant);
        fn save_snapshot_later(engine: Pin<&mut QQmlApplicationEngine>, file: &QString, delay: i32);
    }
}

type Map = QMap<QMapPair_QString_QVariant>;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// `name` inside `folder`, or empty when the folder is unknown.
fn inside(folder: &QString, name: &str) -> String {
    let folder = folder.to_string();
    if folder.is_empty() {
        String::new()
    } else {
        Path::new(&folder).join(name).to_string_lossy().into_owned()
    }
}

/// What Main.qml starts with. SFTP_FIXTURE_DIR, from tools/sftp-fixture.sh,
/// points the app at the test server.
fn initial_values() -> Map {
    let fixture = env("SFTP_FIXTURE_DIR");
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let local_path = if fixture.is_empty() {
        home
    } else {
        Path::new(&fixture).join("local")
    };
    let config = ffi::config_location();
    let data = ffi::data_location();
    let texts = [
        (
            "initialLocalPath",
            local_path.to_string_lossy().into_owned(),
        ),
        ("trustDirectory", inside(&config, "host-keys")),
        ("siteFile", inside(&config, "sites.json")),
        ("queueDirectory", inside(&data, "transfer-queue")),
        (
            "initialHost",
            if fixture.is_empty() {
                String::new()
            } else {
                "127.0.0.1".into()
            },
        ),
        ("initialUser", env("SFTP_FIXTURE_USER")),
        ("initialPort", env("SFTP_FIXTURE_PORT")),
    ];
    let mut values = Map::default();
    for (key, value) in texts {
        values.insert(
            QString::from(key),
            QVariant::from(&QString::from(value.as_str())),
        );
    }
    let key = if fixture.is_empty() {
        QUrl::default()
    } else {
        QUrl::from_local_file(&QString::from(
            Path::new(&fixture)
                .join("client_key")
                .to_string_lossy()
                .as_ref(),
        ))
    };
    values.insert(QString::from("initialKey"), QVariant::from(&key));
    values
}

fn main() {
    cxx_qt::init_crate!(fileclaw_bridge);
    let mut args = QVector::<QByteArray>::default();
    for arg in std::env::args_os() {
        args.append(QByteArray::from(arg.as_bytes()));
    }
    let mut application = ffi::new_application(&args, &QString::from(env!("CARGO_PKG_VERSION")));
    fileclaw_bridge::apply_saved_language();

    let mut engine = QQmlApplicationEngine::new();
    engine
        .pin_mut()
        .on_object_creation_failed(|_, _| std::process::exit(1))
        .release();
    ffi::load_main(engine.pin_mut(), &initial_values());

    // For documentation and layout checks: FILECLAW_SNAPSHOT=file.png saves
    // the window a few seconds after startup and quits. Works with
    // QT_QPA_PLATFORM=offscreen.
    let snapshot = env("FILECLAW_SNAPSHOT");
    if !snapshot.is_empty() {
        ffi::save_snapshot_later(engine.pin_mut(), &QString::from(snapshot.as_str()), 4000);
    }
    let code = application.pin_mut().exec();
    drop(engine);
    drop(application);
    std::process::exit(code);
}
