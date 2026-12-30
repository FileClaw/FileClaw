//! The folders a tab has listed since it connected, so that going back to one shows it at once
//! while the server is asked for it again.
use std::sync::Arc;

use fileclaw_sftp::RemoteEntry;
use fileclaw_sftp::browser::RemotePath;

pub type Entries = Arc<Vec<RemoteEntry>>;

/// How many entries to keep over all folders: as many as one listing can have.
const LIMIT: usize = 100_000;

#[derive(Default)]
pub struct Visited {
    /// The one listed last comes last.
    folders: Vec<(RemotePath, Entries)>,
}

/// The list on screen was remembered, and the server has not confirmed it yet.
pub struct Unconfirmed {
    pub entries: Entries,
    pub show_hidden: bool,
    /// The folder to go back to if this one can no longer be read.
    pub previous: RemotePath,
}

impl Visited {
    pub fn clear(&mut self) {
        self.folders.clear();
    }

    pub fn recall(&self, path: &RemotePath) -> Option<Entries> {
        self.folders
            .iter()
            .find(|(folder, _)| folder == path)
            .map(|(_, entries)| entries.clone())
    }

    /// Keeps what the server listed in `path`, sorted by name as listings are.
    pub fn remember(&mut self, path: &RemotePath, entries: &Entries) {
        self.folders.retain(|(folder, _)| {
            folder != path
                // A folder that is gone takes those inside it along.
                && first_below(path, folder).is_none_or(|name| {
                    entries
                        .binary_search_by(|entry| entry.name.as_bytes().cmp(name))
                        .is_ok()
                })
        });
        self.folders.push((path.clone(), entries.clone()));
        let mut left = LIMIT;
        let kept = self.folders.iter().rev().take_while(|(_, entries)| {
            // An empty folder takes some room too.
            let fits = left > entries.len();
            left = left.saturating_sub(entries.len() + 1);
            fits
        });
        let dropped = self.folders.len() - kept.count().max(1);
        self.folders.drain(..dropped);
    }

    pub fn forget(&mut self, path: &RemotePath) {
        self.folders
            .retain(|(folder, _)| folder != path && first_below(path, folder).is_none());
    }
}

/// The name in `parent` that leads to `path`, if `path` is somewhere below it.
fn first_below<'a>(parent: &RemotePath, path: &'a RemotePath) -> Option<&'a [u8]> {
    let parent = parent.as_bytes();
    let rest = path.as_bytes().strip_prefix(parent)?;
    let rest = if parent.ends_with(b"/") {
        rest
    } else {
        rest.strip_prefix(b"/")?
    };
    rest.split(|byte| *byte == b'/')
        .next()
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(names: &[&str]) -> Entries {
        let entry = |name: &&str| RemoteEntry {
            details: Default::default(),
            name: RemotePath::from(*name),
            kind: fileclaw_sftp::FileType::Dir,
            size: None,
        };
        Arc::new(names.iter().map(entry).collect())
    }

    fn paths(visited: &Visited) -> Vec<String> {
        let path = |(path, _): &(RemotePath, Entries)| path.to_string_lossy().into_owned();
        visited.folders.iter().map(path).collect()
    }

    #[test]
    fn folders_that_are_gone_are_forgotten_with_those_inside() {
        let mut visited = Visited::default();
        for path in ["/a", "/a/b", "/a/b/c", "/a/bc", "/ab"] {
            visited.remember(&RemotePath::from(path), &entries(&["b", "bc", "c"]));
        }
        visited.remember(&RemotePath::from("/a"), &entries(&["bc"]));
        assert_eq!(paths(&visited), ["/a/bc", "/ab", "/a"]);
        visited.remember(&RemotePath::from("/"), &entries(&["a"]));
        assert_eq!(paths(&visited), ["/a/bc", "/a", "/"]);
        visited.forget(&RemotePath::from("/a"));
        assert_eq!(paths(&visited), ["/"]);
        assert!(visited.recall(&RemotePath::from("/a")).is_none());
    }

    #[test]
    fn the_oldest_folders_go_first_and_the_newest_always_stays() {
        let mut visited = Visited::default();
        let half = entries(&vec!["x"; LIMIT / 2 - 1]);
        for path in ["/a", "/b", "/a", "/c"] {
            visited.remember(&RemotePath::from(path), &half);
        }
        assert_eq!(paths(&visited), ["/a", "/c"]);
        let full = entries(&vec!["x"; LIMIT]);
        visited.remember(&RemotePath::from("/d"), &full);
        assert_eq!(paths(&visited), ["/d"]);
    }
}
