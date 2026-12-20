use std::collections::{BTreeMap, BTreeSet};

use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QString, QVariant};
use fileclaw_sftp::browser::RemotePath;

#[derive(Default)]
pub struct RemoteTree {
    root: Option<RemotePath>,
    children: BTreeMap<RemotePath, Vec<RemotePath>>,
    loaded: BTreeSet<RemotePath>,
    expanded: BTreeSet<RemotePath>,
    pending: BTreeMap<RemotePath, u64>,
    next_fetch: u64,
    visible: Vec<RemotePath>,
    revision: u64,
}

impl RemoteTree {
    pub fn clear(&mut self) {
        self.root = None;
        self.children.clear();
        self.loaded.clear();
        self.expanded.clear();
        self.pending.clear();
        self.visible.clear();
        self.revision += 1;
    }

    pub fn show_directory(&mut self, path: &RemotePath, children: Vec<RemotePath>) {
        // A direct connection can start several levels below the root.
        // Show its ancestry without making extra remote listing requests.
        if path.as_bytes().starts_with(b"/") {
            let mut parent = RemotePath::from("/");
            self.root = Some(parent.clone());
            for part in path
                .as_bytes()
                .split(|b| *b == b'/')
                .filter(|part| !part.is_empty())
            {
                let child = parent.join(part);
                let siblings = self.children.entry(parent.clone()).or_default();
                if let Err(index) = siblings.binary_search(&child) {
                    siblings.insert(index, child.clone());
                }
                self.expanded.insert(parent);
                parent = child;
            }
        } else if self.root.as_ref() != Some(path) {
            self.clear();
            self.root = Some(path.clone());
        }
        self.expanded.insert(path.clone());
        self.set_children(path, children);
    }

    pub fn path_for(&self, id: &QString) -> Option<RemotePath> {
        let id = id.to_string();
        let (revision, row) = id.split_once(':')?;
        if revision.parse::<u64>().ok()? != self.revision {
            return None;
        }
        self.visible.get(row.parse::<usize>().ok()?).cloned()
    }

    pub fn toggle(&mut self, path: &RemotePath) -> Option<u64> {
        if self.expanded.remove(path) {
            return None;
        }
        self.expanded.insert(path.clone());
        if self.loaded.contains(path) || self.pending.contains_key(path) {
            return None;
        }
        self.next_fetch += 1;
        self.pending.insert(path.clone(), self.next_fetch);
        Some(self.next_fetch)
    }

    pub fn complete_fetch(
        &mut self,
        path: &RemotePath,
        fetch: u64,
        children: Option<Vec<RemotePath>>,
    ) -> bool {
        if self.pending.get(path) != Some(&fetch) {
            return false;
        }
        self.pending.remove(path);
        if let Some(children) = children {
            self.set_children(path, children);
        } else {
            self.expanded.remove(path);
        }
        true
    }

    fn set_children(&mut self, path: &RemotePath, mut children: Vec<RemotePath>) {
        children.sort();
        children.dedup();
        self.pending.remove(path);
        if let Some(previous) = self.children.remove(path) {
            for removed in previous
                .iter()
                .filter(|old| children.binary_search(old).is_err())
            {
                self.children
                    .retain(|candidate, _| !in_subtree(candidate, removed));
                self.loaded
                    .retain(|candidate| !in_subtree(candidate, removed));
                self.expanded
                    .retain(|candidate| !in_subtree(candidate, removed));
                self.pending
                    .retain(|candidate, _| !in_subtree(candidate, removed));
            }
        }
        self.loaded.insert(path.clone());
        self.children.insert(path.clone(), children);
    }

    pub fn rows(&mut self, current: &RemotePath) -> QVariant {
        self.visible.clear();
        self.revision += 1;
        let mut rows = QList::<QVariant>::default();
        let mut stack: Vec<_> = self.root.iter().map(|root| (root, 0_i32)).collect();
        while let Some((path, depth)) = stack.pop() {
            let id = QString::from(format!("{}:{}", self.revision, self.visible.len()));
            self.visible.push(path.clone());
            let name = if depth == 0 {
                path.to_string_lossy()
            } else {
                let basename = path
                    .as_bytes()
                    .rsplit(|byte| *byte == b'/')
                    .next()
                    .unwrap_or_default();
                String::from_utf8_lossy(basename)
            };
            let expanded = self.expanded.contains(path);
            let mut row = QMap::<QMapPair_QString_QVariant>::default();
            for (key, value) in [
                ("nodeId", QVariant::from(&id)),
                ("name", QVariant::from(&QString::from(name.as_ref()))),
                ("depth", QVariant::from(&depth)),
                ("expanded", QVariant::from(&expanded)),
                ("loading", QVariant::from(&self.pending.contains_key(path))),
                ("current", QVariant::from(&(path == current))),
                (
                    "expandable",
                    QVariant::from(
                        &self
                            .children
                            .get(path)
                            .is_none_or(|children| !children.is_empty()),
                    ),
                ),
            ] {
                row.insert(QString::from(key), value);
            }
            rows.append(QVariant::from(&row));
            if expanded && let Some(children) = self.children.get(path) {
                stack.extend(children.iter().rev().map(|child| (child, depth + 1)));
            }
        }
        QVariant::from(&rows)
    }
}

fn in_subtree(path: &RemotePath, root: &RemotePath) -> bool {
    path.as_bytes()
        .strip_prefix(root.as_bytes())
        .is_some_and(|suffix| {
            suffix.is_empty() || root.as_bytes().ends_with(b"/") || suffix.starts_with(b"/")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_ancestor_still_fetches_siblings() {
        let mut tree = RemoteTree::default();
        let path = RemotePath::from("/home/user");
        let home = RemotePath::from("/home");
        tree.show_directory(&path, vec![]);
        assert!(tree.toggle(&home).is_none());
        assert!(tree.toggle(&home).is_some());
        assert!(tree.pending.contains_key(&home));
    }
    #[test]
    fn direct_paths_reveal_ancestors_and_preserve_known_siblings() {
        let mut tree = RemoteTree::default();
        let root = RemotePath::from("/");
        let path = RemotePath::from("/home/user");
        let sibling = RemotePath::from("/tmp");
        tree.show_directory(&root, vec![sibling.clone()]);
        tree.show_directory(&path, Vec::new());
        tree.rows(&path);
        assert_eq!(
            tree.visible,
            [root, RemotePath::from("/home"), path, sibling]
        );
    }

    #[test]
    fn removing_a_folder_invalidates_its_in_flight_expansion() {
        let mut tree = RemoteTree::default();
        let root = RemotePath::from("/root");
        let child = root.join("child");
        let sibling = root.join("children");
        tree.show_directory(&root, vec![child.clone(), sibling.clone()]);
        let fetch = tree.toggle(&child).unwrap();
        let other_fetch = tree.toggle(&sibling).unwrap();
        tree.show_directory(&root, vec![sibling.clone()]);
        assert!(!tree.complete_fetch(&child, fetch, Some(vec![child.join("old")])));
        assert!(tree.complete_fetch(&sibling, other_fetch, Some(vec![])));
    }
}
