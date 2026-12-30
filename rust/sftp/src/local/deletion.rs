//! Deleting local entries, folders with everything in them.
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::sync::atomic::AtomicBool;

use anyhow::{Error, Result, ensure};
use rustix::fs::{self, AtFlags};
use rustix::io::Errno;

use super::LocalDirectory;
use crate::deletion::{DeleteOutcome, DeleteProgress, Tally};
use crate::files::{EntryKind, require_basename};

impl LocalDirectory {
    /// Deletes `entries`, folders with everything in them. Of a link only the link goes. An
    /// entry that cannot be deleted stays, and so do the folders it is in, but the rest still
    /// goes. Setting `stop` ends the work before the next entry.
    pub fn delete(
        &self,
        entries: &[(OsString, EntryKind)],
        stop: &AtomicBool,
        progress: &DeleteProgress,
    ) -> Result<DeleteOutcome> {
        ensure!(!entries.is_empty(), "Select entries to delete");
        for (name, _) in entries {
            require_basename(name.as_bytes())?;
        }
        let mut tally = Tally::new(stop, progress);
        for (position, (name, kind)) in entries.iter().enumerate() {
            let Some(gone) = self.remove(name, *kind, true, &mut tally) else {
                break;
            };
            tally.settle(position, gone);
        }
        Ok(tally.outcome(entries.len()))
    }

    /// Returns whether the entry is gone, or `None` if the work was stopped first.
    fn remove(
        &self,
        name: &OsStr,
        kind: EntryKind,
        chosen: bool,
        tally: &mut Tally,
    ) -> Option<bool> {
        if tally.stopped() {
            return None;
        }
        let mut unread = None;
        let mut flags = AtFlags::empty();
        if kind == EntryKind::Directory {
            flags = AtFlags::REMOVEDIR;
            // Never through a link that took the folder's place.
            let opened = self
                .open_child(name)
                .and_then(|folder| Ok((folder.entries(true)?, folder)));
            match opened {
                Ok((entries, folder)) => {
                    let mut empty = true;
                    for entry in &entries {
                        empty &= folder.remove(&entry.name, entry.kind, false, tally)?;
                    }
                    if !empty {
                        tally.folder_kept();
                        return Some(false);
                    }
                    if tally.stopped() {
                        return None;
                    }
                }
                // It still goes if it is empty.
                Err(error) => unread = error.downcast::<Errno>().ok(),
            }
        }
        match fs::unlinkat(&self.fd, name, flags) {
            Ok(()) => {
                tally.deleted();
                Some(true)
            }
            // Something else deleted it since the folder was read.
            Err(Errno::NOENT) if !chosen => Some(true),
            Err(error) => {
                // That it cannot be read says more than that it is not empty.
                let error = Error::from(unread.unwrap_or(error));
                tally.failed(kind, self.path.join(name), &error);
                Some(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{Permissions, create_dir, create_dir_all, set_permissions, write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    /// `folder/{file,.hidden,escape → ../kept,inner/deep/leaf}`, `kept/data` and `file`.
    fn tree() -> tempfile::TempDir {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        create_dir_all(root.join("folder/inner/deep")).unwrap();
        create_dir(root.join("kept")).unwrap();
        for file in [
            "folder/file",
            "folder/.hidden",
            "folder/inner/deep/leaf",
            "kept/data",
            "file",
        ] {
            write(root.join(file), "contents").unwrap();
        }
        symlink("../kept", root.join("folder/escape")).unwrap();
        fixture
    }

    fn delete(
        fixture: &tempfile::TempDir,
        entries: &[(&str, EntryKind)],
        stop: bool,
    ) -> (Result<String, String>, DeleteProgress) {
        let entries: Vec<_> = entries
            .iter()
            .map(|(name, kind)| (OsString::from(name), *kind))
            .collect();
        let progress = DeleteProgress::default();
        let outcome = LocalDirectory::open(fixture.path())
            .unwrap()
            .delete(&entries, &AtomicBool::new(stop), &progress)
            .and_then(|outcome| outcome.message(&entries, &mut Vec::new()));
        (
            outcome.map_err(|error| crate::error_message(&error)),
            progress,
        )
    }

    #[test]
    fn folders_go_with_everything_in_them_but_not_what_links_point_to() {
        let fixture = tree();
        let entries = [("folder", EntryKind::Directory), ("file", EntryKind::File)];
        let (message, progress) = delete(&fixture, &entries, false);
        assert_eq!(message.unwrap(), "Deleted 8 entries");
        let news = progress.take();
        assert_eq!((news.deleted, news.gone), (8, vec![0, 1]));
        assert!(news.failures.is_empty() && progress.take().gone.is_empty());
        assert!(!fixture.path().join("folder").exists());
        assert!(fixture.path().join("kept/data").exists());
    }

    #[test]
    fn a_link_in_place_of_a_folder_is_not_followed() {
        let fixture = tree();
        symlink("kept", fixture.path().join("swapped")).unwrap();
        let (message, progress) = delete(&fixture, &[("swapped", EntryKind::Directory)], false);
        assert_eq!(message.unwrap_err(), "Could not delete 1 of 1 entry");
        assert!(progress.take().failures[0].starts_with("Could not delete folder"));
        assert!(fixture.path().join("kept/data").exists());
        let (message, _) = delete(&fixture, &[("swapped", EntryKind::Link)], false);
        assert_eq!(message.unwrap(), r#"Deleted symbolic link "swapped""#);
        assert!(fixture.path().join("kept/data").exists());
    }

    #[test]
    fn a_failure_keeps_its_folders_and_the_rest_still_goes() {
        let fixture = tree();
        if fixture.path().metadata().unwrap().uid() == 0 {
            return; // Root may delete everything.
        }
        let locked = fixture.path().join("folder/inner");
        set_permissions(&locked, Permissions::from_mode(0o555)).unwrap();
        let entries = [("folder", EntryKind::Directory), ("file", EntryKind::File)];
        let (message, progress) = delete(&fixture, &entries, false);
        // The full folder in the locked one is emptied, but it cannot leave.
        assert_eq!(message.unwrap_err(), "Could not delete 3 of 8 entries");
        let news = progress.take();
        assert_eq!((news.deleted, news.gone), (5, vec![1]));
        assert_eq!(news.failures.len(), 1);
        assert!(
            news.failures[0].ends_with("/folder/inner/deep\": Permission denied"),
            "{:?}",
            news.failures
        );
        // An empty folder needs no reading.
        set_permissions(&locked, Permissions::from_mode(0o755)).unwrap();
        set_permissions(locked.join("deep"), Permissions::from_mode(0o000)).unwrap();
        let (message, _) = delete(&fixture, &entries[..1], false);
        assert_eq!(
            message.unwrap(),
            r#"Deleted folder "folder" with 2 entries in it"#
        );
    }

    #[test]
    fn stopping_and_invalid_names_delete_nothing() {
        let fixture = tree();
        let (message, progress) = delete(&fixture, &[("folder", EntryKind::Directory)], true);
        assert_eq!(message.unwrap(), "Stopped · Deleted 0 entries");
        assert!(progress.take().gone.is_empty());
        for name in ["../kept", ".", ".."] {
            let entries = [("file", EntryKind::File), (name, EntryKind::Directory)];
            assert!(delete(&fixture, &entries, false).0.is_err());
        }
        assert!(fixture.path().join("folder/inner/deep/leaf").exists());
        assert!(fixture.path().join("file").exists());
    }
}
