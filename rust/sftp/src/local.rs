use std::ffi::OsString;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, RenameFlags};

use crate::files::{Entry, EntryKind, FileChange, is_basename, require_basename};

pub struct LocalLinkTarget {
    pub path: PathBuf,
    pub kind: EntryKind,
    pub size: Option<u64>,
}

pub struct LocalDirectory {
    /// The path the user went to. A link to a folder stays in it.
    path: PathBuf,
    /// The same folder with every link resolved, for transfers that refuse links.
    real: PathBuf,
    fd: OwnedFd,
}

impl LocalDirectory {
    /// Open `path` with every link in it resolved.
    pub fn open(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .with_context(|| format!("Could not resolve path {path:?}"))?;
        let fd = fs::open(
            &path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .with_context(|| format!("Could not open folder {path:?}"))?;
        Ok(Self {
            real: path.clone(),
            path,
            fd,
        })
    }

    /// Open `path` as named: links in it are followed but stay in
    /// [`Self::path`], and `..` goes back by name, as a shell's `cd` does.
    pub fn open_logical(path: &Path) -> Result<Self> {
        let path = if path.is_absolute() {
            logical_path(path)
        } else {
            let current = std::env::current_dir().context("Reading the current folder")?;
            logical_path(&current.join(path))
        };
        let fd = fs::open(
            &path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .with_context(|| format!("Could not open folder {path:?}"))?;
        Self::with_fd(path, fd)
    }

    fn with_fd(path: PathBuf, fd: OwnedFd) -> Result<Self> {
        let real = std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd()))
            .with_context(|| format!("Could not resolve path {path:?}"))?;
        Ok(Self { path, real, fd })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// [`Self::path`] with every link resolved.
    pub fn real_path(&self) -> &Path {
        &self.real
    }

    /// Path-based consumers must still see the directory held by our descriptor.
    pub fn checked_real_path(&self) -> Result<&Path> {
        let opened = fs::fstat(&self.fd)?;
        let current = fs::stat(&self.real).context("Checking the local directory")?;
        anyhow::ensure!(
            (opened.st_dev, opened.st_ino) == (current.st_dev, current.st_ino),
            "The local directory moved. Reopen it before continuing"
        );
        Ok(&self.real)
    }

    pub(crate) fn open_strict(path: &Path) -> Result<Self> {
        anyhow::ensure!(
            path.is_absolute(),
            "The local folder must have an absolute path"
        );
        let mut directory = Self::open(Path::new("/"))?;
        for component in path.components().skip(1) {
            let Component::Normal(name) = component else {
                anyhow::bail!("Invalid component in local folder {path:?}");
            };
            directory = directory.open_child(name)?;
        }
        Ok(directory)
    }

    pub(crate) fn ensure_child(&self, name: &std::ffi::OsStr) -> Result<Self> {
        require_basename(name.as_bytes())?;
        match fs::mkdirat(&self.fd, name, Mode::from_bits_truncate(0o777)) {
            Ok(()) => fs::fsync(&self.fd).context("Syncing the new folder's parent")?,
            Err(rustix::io::Errno::EXIST) => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Creating local folder {name:?}"));
            }
        }
        self.open_child(name)
    }

    pub(crate) fn fd_path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.fd.as_raw_fd()))
    }

    /// Follow an explicitly selected link relative to the directory we actually listed.
    pub fn resolve_link(&self, name: &std::ffi::OsStr) -> Result<LocalLinkTarget> {
        require_basename(name.as_bytes())?;
        let path = self
            .fd_path()
            .join(name)
            .canonicalize()
            .context("Resolving the symbolic link")?;
        let metadata = path.symlink_metadata().context("Reading the link target")?;
        let kind = if metadata.is_dir() {
            EntryKind::Directory
        } else if metadata.is_file() {
            EntryKind::File
        } else {
            anyhow::bail!("The target is not a regular file or directory");
        };
        Ok(LocalLinkTarget {
            path,
            kind,
            size: metadata.is_file().then_some(metadata.len()),
        })
    }

    pub fn open_child(&self, name: &std::ffi::OsStr) -> Result<Self> {
        require_basename(name.as_bytes())?;
        let fd = fs::openat(
            &self.fd,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .with_context(|| format!("Could not open folder {:?}", self.path.join(name)))?;
        Ok(Self {
            path: self.path.join(name),
            real: self.real.join(name),
            fd,
        })
    }

    /// Enter the link `name` to a folder, keeping the link's own name in [`Self::path`].
    pub fn open_link(&self, name: &std::ffi::OsStr) -> Result<Self> {
        require_basename(name.as_bytes())?;
        let fd = fs::openat(
            &self.fd,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .context("Opening the linked local folder")?;
        Self::with_fd(self.path.join(name), fd)
    }

    pub fn panel_entries(&self, show_hidden: bool) -> Result<Vec<Entry<OsString>>> {
        let mut entries = self.entries(show_hidden)?;
        for entry in &mut entries {
            if entry.kind == EntryKind::Link {
                entry.details.link_to_directory =
                    fs::statat(&self.fd, &entry.name, AtFlags::empty()).is_ok_and(|stat| {
                        FileType::from_raw_mode(stat.st_mode) == FileType::Directory
                    });
            }
        }
        Ok(entries)
    }

    /// The number of entries in the folder `name`, or a link to one, as a listing with
    /// `show_hidden` would show them. None if it cannot be read.
    pub fn count_items(
        &self,
        name: &std::ffi::OsStr,
        show_hidden: bool,
        cancelled: impl Fn() -> bool,
    ) -> Option<u64> {
        let fd = fs::openat(
            &self.fd,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        let mut count = 0;
        for entry in Dir::read_from(&fd).ok()? {
            if cancelled() {
                return None;
            }
            let entry = entry.ok()?;
            let bytes = entry.file_name().to_bytes();
            if is_basename(bytes) && (show_hidden || !bytes.starts_with(b".")) {
                count += 1;
            }
        }
        Some(count)
    }

    pub fn entries(&self, show_hidden: bool) -> Result<Vec<Entry<OsString>>> {
        self.entries_checked(show_hidden, Ok)
    }
    pub(crate) fn entries_checked<T>(
        &self,
        show_hidden: bool,
        mut project: impl FnMut(Entry<OsString>) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut entries = Vec::new();
        for entry in Dir::read_from(&self.fd).context("Reading the local directory")? {
            let entry = entry.context("Reading the local directory entry")?;
            let name = entry.file_name();
            let bytes = name.to_bytes();
            if !is_basename(bytes) || (!show_hidden && bytes.starts_with(b".")) {
                continue;
            }
            let stat = match fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                Err(rustix::io::Errno::NOENT) => continue,
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!("Reading metadata for {}", name.to_string_lossy())
                    });
                }
            };
            let kind = match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => EntryKind::Directory,
                FileType::RegularFile => EntryKind::File,
                FileType::Symlink => EntryKind::Link,
                _ => EntryKind::Other,
            };
            entries.push(project(Entry {
                details: crate::files::FileDetails {
                    modified: Some(stat.st_mtime),
                    ..Default::default()
                },
                name: OsString::from_vec(bytes.to_vec()),
                kind,
                size: (kind == EntryKind::File).then_some(stat.st_size as u64),
            })?);
        }
        Ok(entries)
    }

    pub fn change(&self, change: &FileChange<OsString>) -> Result<()> {
        match change {
            FileChange::CreateDirectory(name) => {
                require_basename(name.as_bytes())?;
                fs::mkdirat(&self.fd, name.as_str(), Mode::from_bits_truncate(0o777))
                    .with_context(|| {
                        format!("Could not create folder {:?}", self.path.join(name))
                    })?;
            }
            FileChange::CreateFile(name) => {
                require_basename(name.as_bytes())?;
                fs::openat(
                    &self.fd,
                    name.as_str(),
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::from_bits_truncate(0o666),
                )
                .with_context(|| format!("Could not create file {:?}", self.path.join(name)))?;
            }
            FileChange::Rename {
                source,
                destination,
            } => {
                require_basename(source.as_bytes())?;
                require_basename(destination.as_bytes())?;
                fs::renameat_with(
                    &self.fd,
                    source,
                    &self.fd,
                    destination.as_str(),
                    RenameFlags::NOREPLACE,
                )
                .with_context(|| {
                    format!(
                        "Could not rename {:?} to {:?}",
                        self.path.join(source),
                        self.path.join(destination)
                    )
                })?;
            }
            FileChange::Delete(entries) => {
                for (completed, (name, kind)) in entries.iter().enumerate() {
                    require_basename(name.as_bytes())?;
                    let flags = if *kind == EntryKind::Directory {
                        AtFlags::REMOVEDIR
                    } else {
                        AtFlags::empty()
                    };
                    fs::unlinkat(&self.fd, name, flags).with_context(|| {
                        kind.delete_context(self.path.join(name), completed, entries.len())
                    })?;
                }
            }
        }
        Ok(())
    }
}

/// An absolute `path` with `.` and `..` resolved by name, so links stay in it.
fn logical_path(path: &Path) -> PathBuf {
    let mut logical = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::Normal(name) => logical.push(name),
            Component::ParentDir => {
                logical.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    logical
}

#[cfg(test)]
mod tests {
    use std::fs::{create_dir, read, write};
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn rejects_reused_directory_path() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("original");
        create_dir(&path)?;
        let opened = LocalDirectory::open(&path)?;
        opened.checked_real_path()?;
        std::fs::rename(&path, root.path().join("moved"))?;
        create_dir(&path)?;
        assert!(opened.checked_real_path().is_err());
        Ok(())
    }

    #[test]
    fn manages_native_names_without_overwriting_other_entries() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let raw = OsString::from_vec(b"raw-\xff".to_vec());
        write(root.join(&raw), b"raw").unwrap();
        write(root.join("occupied"), b"keep").unwrap();
        let directory = LocalDirectory::open(root).unwrap();
        assert!(
            directory
                .entries(false)
                .unwrap()
                .iter()
                .any(|entry| entry.name == raw)
        );

        let rename = |destination: &str| FileChange::Rename {
            source: raw.clone(),
            destination: destination.into(),
        };
        assert!(directory.change(&rename("occupied")).is_err());
        assert_eq!(read(root.join("occupied")).unwrap(), b"keep");
        assert_eq!(read(root.join(&raw)).unwrap(), b"raw");
        directory.change(&rename("café")).unwrap();
        assert_eq!(read(root.join("café")).unwrap(), b"raw");
        assert!(!root.join(&raw).exists());
    }

    #[test]
    fn resolves_selected_links_without_changing_the_listed_entry() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path();
        create_dir(root.join("folder"))?;
        write(root.join("folder/data"), b"contents")?;
        symlink("folder", root.join("relative"))?;
        symlink(root.join("relative/data"), root.join("absolute"))?;
        symlink("missing", root.join("broken"))?;
        symlink("loop", root.join("loop"))?;
        let directory = LocalDirectory::open(root)?;
        let folder = directory.resolve_link("relative".as_ref())?;
        assert!(folder.kind == EntryKind::Directory);
        assert_eq!(folder.path, root.join("folder").canonicalize()?);
        let file = directory.resolve_link("absolute".as_ref())?;
        assert!(file.kind == EntryKind::File);
        assert_eq!(file.path, folder.path.join("data"));
        assert_eq!(file.size, Some(8));
        for name in ["broken", "loop", "../outside"] {
            assert!(directory.resolve_link(name.as_ref()).is_err());
        }
        directory.change(&FileChange::Rename {
            source: "absolute".into(),
            destination: "renamed".into(),
        })?;
        assert!(root.join("renamed").is_symlink());
        directory.change(&FileChange::Delete(vec![(
            "renamed".into(),
            EntryKind::Link,
        )]))?;
        assert_eq!(read(file.path)?, b"contents");
        Ok(())
    }

    #[test]
    fn folders_entered_through_links_keep_the_link_in_their_path() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().canonicalize()?;
        create_dir(root.join("storage"))?;
        create_dir(root.join("storage/projects"))?;
        write(root.join("storage/projects/notes"), b"notes")?;
        create_dir(root.join("links"))?;
        symlink(root.join("storage/projects"), root.join("links/projects"))?;

        let links = LocalDirectory::open(&root.join("links"))?;
        let projects = links.open_link("projects".as_ref())?;
        assert_eq!(projects.path(), root.join("links/projects"));
        assert_eq!(projects.real_path(), root.join("storage/projects"));
        assert!(
            projects
                .entries(false)?
                .iter()
                .any(|entry| entry.name == "notes")
        );
        assert!(links.open_link("../storage".as_ref()).is_err());

        let typed = LocalDirectory::open_logical(&root.join("links/./projects/"))?;
        assert_eq!(typed.path(), root.join("links/projects"));
        assert_eq!(typed.real_path(), root.join("storage/projects"));
        let parent = LocalDirectory::open_logical(&typed.path().join(".."))?;
        assert_eq!(parent.path(), root.join("links"));
        assert_eq!(parent.real_path(), root.join("links"));
        let child = typed.open_child("notes".as_ref());
        assert!(child.is_err(), "a file is not a folder");

        // By default, links in the path are resolved.
        let resolved = LocalDirectory::open(&root.join("links/projects/../projects"))?;
        assert_eq!(resolved.path(), root.join("storage/projects"));
        let up = LocalDirectory::open(&resolved.path().join(".."))?;
        assert_eq!(up.path(), root.join("storage"));
        Ok(())
    }

    #[test]
    fn counts_the_entries_of_folders_and_links_to_folders() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path();
        create_dir(root.join("folder"))?;
        write(root.join("folder/one"), b"1")?;
        write(root.join("folder/.hidden"), b"2")?;
        create_dir(root.join("folder/inner"))?;
        create_dir(root.join("empty"))?;
        write(root.join("file"), b"data")?;
        symlink("folder", root.join("link"))?;
        let directory = LocalDirectory::open(root)?;
        let items = |show_hidden: bool| -> Result<Vec<(String, Option<u64>)>> {
            let mut found: Vec<_> = directory
                .panel_entries(show_hidden)?
                .into_iter()
                .map(|entry| {
                    (entry.name.to_string_lossy().into_owned(), {
                        assert!(entry.details.items.is_none());
                        directory.count_items(&entry.name, show_hidden, || false)
                    })
                })
                .collect();
            found.sort();
            Ok(found)
        };
        let expected = |count: u64| {
            vec![
                ("empty".to_owned(), Some(0)),
                ("file".to_owned(), None),
                ("folder".to_owned(), Some(count)),
                ("link".to_owned(), Some(count)),
            ]
        };
        assert_eq!(
            directory.count_items("folder".as_ref(), false, || true),
            None
        );
        assert_eq!(items(false)?, expected(2));
        assert_eq!(items(true)?, expected(3));
        Ok(())
    }

    #[test]
    fn deletes_link_entries_and_refuses_nonempty_directories() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        create_dir(root.join("folder")).unwrap();
        write(root.join("folder/child"), b"preserve").unwrap();
        symlink("folder", root.join("link")).unwrap();
        let directory = LocalDirectory::open(root).unwrap();
        assert!(directory.open_child(std::ffi::OsStr::new("link")).is_err());
        assert!(
            directory
                .change(&FileChange::CreateDirectory("../outside".into()))
                .is_err()
        );
        // New files are empty, never replace an entry and stay in the folder.
        directory
            .change(&FileChange::CreateFile("notes.txt".into()))
            .unwrap();
        assert_eq!(read(root.join("notes.txt")).unwrap(), b"");
        for name in ["notes.txt", "folder", "link", "../outside", "a/b"] {
            assert!(
                directory
                    .change(&FileChange::CreateFile(name.into()))
                    .is_err()
            );
        }
        assert!(!root.join("../outside").exists());
        assert_eq!(read(root.join("folder/child")).unwrap(), b"preserve");
        assert!(
            directory
                .change(&FileChange::Delete(vec![(
                    "folder".into(),
                    EntryKind::Directory
                )]))
                .is_err()
        );
        directory
            .change(&FileChange::Delete(vec![("link".into(), EntryKind::Link)]))
            .unwrap();
        assert!(!root.join("link").exists());
        assert_eq!(read(root.join("folder/child")).unwrap(), b"preserve");
    }
}
