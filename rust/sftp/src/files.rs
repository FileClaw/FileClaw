use anyhow::{Result, ensure};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
    Link,
    Other,
}

#[derive(Default)]
pub struct FileDetails {
    /// Presentation hint only. The entry itself remains a link for every file operation.
    pub link_to_directory: bool,
    /// How many entries a local folder, or a link to one, holds, counted as the pane shows
    /// them. None for files, remote folders and folders that cannot be read.
    pub items: Option<u64>,
    pub modified: Option<i64>,
    pub permissions: Option<u32>,
    /// For a remote link, the permissions of what it points to: changing a link's
    /// permissions changes those.
    pub target_permissions: Option<u32>,
    pub owner: Option<(u32, u32)>,
    /// Owner and group names from the server's `ls -l` style line, when it has one.
    pub owner_names: Option<(String, String)>,
}

/// The owner and group from an `ls -l` style line such as
/// `-rw-r--r--    1 alice    staff        1234 Jan  1 12:00 notes.txt`.
/// SFTP version 3 carries the names only in this line. Returns `None` for any other format.
pub fn owner_from_longname(line: &str) -> Option<(String, String)> {
    let mut fields = line.split_whitespace();
    let mode = fields.next()?.as_bytes();
    let type_char = b"-dlcbpsD";
    let mode_char = b"-rwxsStTl";
    let valid_mode = mode.len() >= 10
        && type_char.contains(&mode[0])
        && mode[1..10].iter().all(|byte| mode_char.contains(byte))
        && mode[10..].iter().all(|byte| b"+@.".contains(byte));
    if !valid_mode || !fields.next()?.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let owner = fields.next()?;
    let group = fields.next()?;
    // Size, date and name follow; without them this is not a full listing line.
    (fields.count() >= 5).then(|| (owner.to_owned(), group.to_owned()))
}

pub struct Entry<Name> {
    pub details: FileDetails,
    pub name: Name,
    pub kind: EntryKind,
    pub size: Option<u64>,
}

pub enum FileChange<Name> {
    CreateDirectory(String),
    CreateFile(String),
    Rename { source: Name, destination: String },
    Delete(Vec<(Name, EntryKind)>),
}

impl EntryKind {
    fn noun(self) -> &'static str {
        match self {
            Self::Directory => "folder",
            Self::Link => "symbolic link",
            Self::File => "file",
            Self::Other => "entry",
        }
    }

    pub(crate) fn delete_context(
        self,
        path: impl std::fmt::Debug,
        completed: usize,
        total: usize,
    ) -> String {
        let mut message = format!("Could not delete {} {path:?}", self.noun());
        if total > 1 {
            message.push_str(&format!(" ({completed} of {total} entries deleted)"));
        }
        message
    }
}

impl<Name: std::fmt::Debug> FileChange<Name> {
    pub fn success_message(&self) -> String {
        match self {
            Self::CreateDirectory(name) => format!("Created folder {name:?}"),
            Self::CreateFile(name) => format!("Created file {name:?}"),
            Self::Rename {
                source,
                destination,
            } => format!("Renamed {source:?} to {destination:?}"),
            Self::Delete(entries) => match entries.as_slice() {
                [(name, kind)] => format!("Deleted {} {name:?}", kind.noun()),
                _ => format!("Deleted {} entries", entries.len()),
            },
        }
    }
}

pub fn is_basename(name: &[u8]) -> bool {
    !name.is_empty() && name != b"." && name != b".." && !name.contains(&b'/') && !name.contains(&0)
}

pub(crate) fn require_basename(name: &[u8]) -> Result<()> {
    ensure!(
        is_basename(name),
        "Enter a single entry name without a path"
    );
    Ok(())
}

#[cfg(test)]
mod owner_tests {
    use super::owner_from_longname;

    fn names(owner: &str, group: &str) -> Option<(String, String)> {
        Some((owner.to_owned(), group.to_owned()))
    }

    #[test]
    fn reads_owner_and_group_from_listing_lines() {
        assert_eq!(
            owner_from_longname(
                "-rw-r--r--    1 alice    staff        1234 Jan  1 12:00 notes.txt"
            ),
            names("alice", "staff")
        );
        assert_eq!(
            owner_from_longname(
                "drwxr-xr-x+  12 www-data www-data     4096 Mar 03  2024 my folder"
            ),
            names("www-data", "www-data")
        );
        assert_eq!(
            owner_from_longname(
                "lrwxrwxrwx    1 1000     1000            7 Dec 14 09:30 link -> target"
            ),
            names("1000", "1000")
        );
    }

    #[test]
    fn ignores_other_formats() {
        assert_eq!(owner_from_longname(""), None);
        assert_eq!(owner_from_longname("notes.txt"), None);
        assert_eq!(
            owner_from_longname("12-14-26  09:30AM       <DIR>          folder"),
            None
        );
        assert_eq!(
            owner_from_longname("-rw-r--r-- alice staff 1234 Jan 1 12:00 notes.txt"),
            None
        );
        assert_eq!(owner_from_longname("-rw-r--r--    1 alice"), None);
    }
}
