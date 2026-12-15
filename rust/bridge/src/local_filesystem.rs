//! `LocalFilesystem`, the local folder tree: Qt's file-system model, showing
//! folders only, with the folder being browsed as its root.

use std::path::{Component, Path, PathBuf};
use std::pin::Pin;

use cxx_qt_lib::{QModelIndex, QString};

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qmodelindex.h");
        type QModelIndex = cxx_qt_lib::QModelIndex;

        include!(<QtGui/QFileSystemModel>);
        type QFileSystemModel;

        include!("fileclaw_bridge/src/qt.h");
        #[namespace = "fileclaw"]
        fn show_hidden_folders(model: Pin<&mut LocalFilesystem>, show: bool);
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[base = QFileSystemModel]
        #[qproperty(QModelIndex, browse_index, cxx_name = "browseIndex", READ = current_index, NOTIFY = browse_changed)]
        #[qproperty(QString, browse_path, cxx_name = "browsePath", READ = current_path, NOTIFY = browse_changed)]
        type LocalFilesystem = super::LocalFilesystemRust;

        #[qsignal]
        #[cxx_name = "browseChanged"]
        fn browse_changed(self: Pin<&mut LocalFilesystem>);

        #[cxx_name = "currentIndex"]
        fn current_index(self: &LocalFilesystem) -> QModelIndex;
        #[cxx_name = "currentPath"]
        fn current_path(self: &LocalFilesystem) -> QString;

        /// The folder at `item`, or empty for anything else.
        #[qinvokable]
        #[cxx_name = "pathForIndex"]
        fn path_for_index(self: &LocalFilesystem, item: &QModelIndex) -> QString;
        /// Browses `path`, relative to the current folder; false when it is
        /// not a folder that can be read.
        #[qinvokable]
        fn navigate(self: Pin<&mut LocalFilesystem>, path: &QString) -> bool;
        #[qinvokable]
        #[cxx_name = "setShowHidden"]
        fn set_show_hidden(self: Pin<&mut LocalFilesystem>, show: bool);
    }

    unsafe extern "RustQt" {
        #[inherit]
        #[cxx_name = "rootPath"]
        fn root_path(self: &LocalFilesystem) -> QString;
        #[inherit]
        #[cxx_name = "setRootPath"]
        fn set_root_path(self: Pin<&mut LocalFilesystem>, path: &QString) -> QModelIndex;
        #[inherit]
        #[cxx_name = "index"]
        fn index_of_path(self: &LocalFilesystem, path: &QString, column: i32) -> QModelIndex;
        #[inherit]
        #[cxx_name = "isDir"]
        fn is_dir(self: &LocalFilesystem, item: &QModelIndex) -> bool;
        #[inherit]
        #[cxx_name = "filePath"]
        fn file_path(self: &LocalFilesystem, item: &QModelIndex) -> QString;
    }
}

#[derive(Default)]
pub struct LocalFilesystemRust;

/// `path` without "." and "..", as `QDir::cleanPath` gives it.
fn clean(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other),
        }
    }
    clean
}

/// The folder `path` names, relative to `root`, if it can be browsed.
fn browsable(root: &str, path: &str) -> Option<PathBuf> {
    let target = clean(&Path::new(root).join(path));
    (target.is_dir() && std::fs::read_dir(&target).is_ok()).then_some(target)
}

impl ffi::LocalFilesystem {
    fn current_index(&self) -> QModelIndex {
        self.index_of_path(&self.root_path(), 0)
    }

    fn current_path(&self) -> QString {
        self.root_path()
    }

    fn path_for_index(&self, item: &QModelIndex) -> QString {
        if item.is_valid() && self.is_dir(item) {
            self.file_path(item)
        } else {
            QString::default()
        }
    }

    fn navigate(mut self: Pin<&mut Self>, path: &QString) -> bool {
        let Some(target) = browsable(&self.root_path().to_string(), &path.to_string()) else {
            return false;
        };
        let path = QString::from(target.to_string_lossy().as_ref());
        if self.root_path() != path {
            self.as_mut().set_root_path(&path);
            self.browse_changed();
        }
        true
    }

    fn set_show_hidden(self: Pin<&mut Self>, show: bool) {
        ffi::show_hidden_folders(self, show);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_dots_like_qt() {
        assert_eq!(clean(Path::new("/home/a/../b/./c")), Path::new("/home/b/c"));
        assert_eq!(clean(Path::new("/..")), Path::new("/"));
    }

    #[test]
    fn browses_readable_folders_relative_to_the_root() {
        let temp = std::env::temp_dir();
        let root = temp.to_string_lossy();
        assert_eq!(browsable(&root, "."), Some(clean(&temp)));
        assert_eq!(browsable("/", root.as_ref()), Some(clean(&temp)));
        assert_eq!(browsable(&root, "fileclaw-no-such-folder"), None);
    }
}
