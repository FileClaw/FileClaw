//! `TestFiles`, the file work QML tests cannot do themselves: scratch
//! folders, reading and writing files, links and permissions.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::pin::Pin;

use cxx_qt::CxxQtType;
use cxx_qt_lib::{QList, QString, QStringList};

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        type TestFiles = super::TestFilesRust;

        /// A new empty folder, removed with this object.
        #[qinvokable]
        fn scratch(self: Pin<&mut TestFiles>) -> QString;
        #[qinvokable]
        fn write(self: &TestFiles, path: &QString, text: &QString) -> bool;
        #[qinvokable]
        fn read(self: &TestFiles, path: &QString) -> QString;
        /// Whether something is at `path`, without following a link.
        #[qinvokable]
        fn exists(self: &TestFiles, path: &QString) -> bool;
        /// Removes a file, link or folder with what it holds.
        #[qinvokable]
        fn remove(self: &TestFiles, path: &QString) -> bool;
        #[qinvokable]
        #[cxx_name = "makeDirectory"]
        fn make_directory(self: &TestFiles, path: &QString) -> bool;
        #[qinvokable]
        #[cxx_name = "makeExecutable"]
        fn make_executable(self: &TestFiles, path: &QString) -> bool;
        /// The permissions at `path` as "0644", following a link; empty when there is nothing.
        #[qinvokable]
        fn mode(self: &TestFiles, path: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "setMode"]
        fn set_mode(self: &TestFiles, path: &QString, mode: i32) -> bool;
        /// A new file of `bytes` zero bytes.
        #[qinvokable]
        #[cxx_name = "makeFile"]
        fn make_file(self: &TestFiles, path: &QString, bytes: i32) -> bool;
        /// `files` files f0.txt… holding i % 7 bytes, and `folders` folders d0….
        #[qinvokable]
        fn fill(self: &TestFiles, folder: &QString, files: i32, folders: i32) -> bool;
        #[qinvokable]
        fn copy(self: &TestFiles, from: &QString, to: &QString) -> bool;
        #[qinvokable]
        fn symlink(self: &TestFiles, target: &QString, link: &QString) -> bool;
        /// Where a link points, or empty for anything else.
        #[qinvokable]
        #[cxx_name = "linkTarget"]
        fn link_target(self: &TestFiles, path: &QString) -> QString;
        /// The names in a folder, sorted.
        #[qinvokable]
        fn entries(self: &TestFiles, folder: &QString) -> QStringList;
        /// "uid gid" of a file.
        #[qinvokable]
        #[cxx_name = "ownerIds"]
        fn owner_ids(self: &TestFiles, path: &QString) -> QString;
        /// "user group" names of a file.
        #[qinvokable]
        #[cxx_name = "ownerNames"]
        fn owner_names(self: &TestFiles, path: &QString) -> QString;
        #[qinvokable]
        fn env(self: &TestFiles, name: &QString) -> QString;
        /// Cuts every connection to the server from tools/sftp-fixture.sh, which goes on
        /// accepting new ones. Returns how many there were.
        #[qinvokable]
        #[cxx_name = "cutConnections"]
        fn cut_connections(self: &TestFiles, fixture: &QString) -> i32;
    }
}

#[derive(Default)]
pub struct TestFilesRust {
    folders: Vec<tempfile::TempDir>,
}

fn children(process: &str) -> Vec<String> {
    std::fs::read_to_string(format!("/proc/{process}/task/{process}/children"))
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn path(text: &QString) -> std::path::PathBuf {
    text.to_string().into()
}

impl ffi::TestFiles {
    fn scratch(self: Pin<&mut Self>) -> QString {
        let Ok(folder) = tempfile::Builder::new().prefix("fileclaw-test-").tempdir() else {
            return QString::default();
        };
        let text = QString::from(folder.path().to_string_lossy().as_ref());
        self.rust_mut().get_mut().folders.push(folder);
        text
    }

    fn write(&self, file: &QString, text: &QString) -> bool {
        std::fs::write(path(file), text.to_string()).is_ok()
    }

    fn read(&self, file: &QString) -> QString {
        std::fs::read_to_string(path(file))
            .map(|text| QString::from(text.as_str()))
            .unwrap_or_default()
    }

    fn exists(&self, file: &QString) -> bool {
        std::fs::symlink_metadata(path(file)).is_ok()
    }

    fn remove(&self, file: &QString) -> bool {
        let file = path(file);
        match std::fs::symlink_metadata(&file) {
            Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(file).is_ok(),
            Ok(_) => std::fs::remove_file(file).is_ok(),
            Err(_) => false,
        }
    }

    fn make_directory(&self, folder: &QString) -> bool {
        std::fs::create_dir_all(path(folder)).is_ok()
    }

    fn make_executable(&self, file: &QString) -> bool {
        let file = path(file);
        std::fs::metadata(&file).is_ok_and(|metadata| {
            let mut permissions = metadata.permissions();
            permissions.set_mode(permissions.mode() | 0o700);
            std::fs::set_permissions(&file, permissions).is_ok()
        })
    }

    fn mode(&self, file: &QString) -> QString {
        std::fs::metadata(path(file))
            .map(|metadata| QString::from(format!("{:04o}", metadata.mode() & 0o7777)))
            .unwrap_or_default()
    }

    fn set_mode(&self, file: &QString, mode: i32) -> bool {
        u32::try_from(mode).is_ok_and(|mode| {
            std::fs::set_permissions(path(file), std::fs::Permissions::from_mode(mode)).is_ok()
        })
    }

    fn make_file(&self, file: &QString, bytes: i32) -> bool {
        std::fs::File::create_new(path(file))
            .and_then(|created| created.set_len(u64::try_from(bytes).unwrap_or(0)))
            .is_ok()
    }

    fn fill(&self, folder: &QString, files: i32, folders: i32) -> bool {
        let folder = path(folder);
        (0..files).all(|i| {
            let bytes = vec![b'x'; usize::try_from(i % 7).unwrap_or(0)];
            std::fs::write(folder.join(format!("f{i}.txt")), bytes).is_ok()
        }) && (0..folders).all(|i| std::fs::create_dir(folder.join(format!("d{i}"))).is_ok())
    }

    fn copy(&self, from: &QString, to: &QString) -> bool {
        std::fs::copy(path(from), path(to)).is_ok()
    }

    fn symlink(&self, target: &QString, link: &QString) -> bool {
        std::os::unix::fs::symlink(path(target), path(link)).is_ok()
    }

    fn link_target(&self, link: &QString) -> QString {
        std::fs::read_link(path(link))
            .map(|target| QString::from(target.to_string_lossy().as_ref()))
            .unwrap_or_default()
    }

    fn entries(&self, folder: &QString) -> QStringList {
        let mut names: Vec<String> = std::fs::read_dir(path(folder))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let mut list = QList::<QString>::default();
        for name in names {
            list.append(QString::from(name.as_str()));
        }
        QStringList::from(&list)
    }

    fn owner_ids(&self, file: &QString) -> QString {
        std::fs::metadata(path(file))
            .map(|metadata| QString::from(format!("{} {}", metadata.uid(), metadata.gid())))
            .unwrap_or_default()
    }

    fn owner_names(&self, file: &QString) -> QString {
        let output = std::process::Command::new("stat")
            .args(["-c", "%U %G"])
            .arg(Path::new(&file.to_string()))
            .output();
        output
            .ok()
            .filter(|output| output.status.success())
            .map(|output| QString::from(String::from_utf8_lossy(&output.stdout).trim()))
            .unwrap_or_default()
    }

    fn cut_connections(&self, fixture: &QString) -> i32 {
        let Ok(server) = std::fs::read_to_string(path(fixture).join("sshd.pid")) else {
            return 0;
        };
        // Each connection has several processes below the server's, and any may hold it.
        let mut ended = children(server.trim());
        let connections = ended.len();
        let mut next = 0;
        while let Some(process) = ended.get(next) {
            let below = children(process);
            ended.extend(below);
            next += 1;
        }
        // Some may end by themselves as soon as another one is gone.
        let kill = std::process::Command::new("kill")
            .arg("-KILL")
            .args(&ended)
            .status();
        if kill.is_ok() { connections as i32 } else { 0 }
    }

    fn env(&self, name: &QString) -> QString {
        QString::from(std::env::var(name.to_string()).unwrap_or_default().as_str())
    }
}
