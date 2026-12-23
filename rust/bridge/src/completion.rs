//! Tab completion of folder names in the path fields.
//!
//! The folder is read away from the GUI thread and never touches the pane's own listing or
//! busy state. Each reply carries the number of the request it answers, so the path field
//! can drop one that arrives after the text, tab or folder changed.
use std::path::PathBuf;
use std::pin::Pin;

use anyhow::Result;
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QString, QStringList};
use fileclaw_sftp::browser::RemotePath;
use fileclaw_sftp::files::EntryKind;
use fileclaw_sftp::local::LocalDirectory;

use crate::{ffi, runtime};

#[derive(Debug, Default, PartialEq)]
struct Completion {
    /// The typed text, extended as far as every match agrees. May be shorter than the typed
    /// text when the matches differ only in case.
    common: String,
    /// The whole field text for each matching folder, without a trailing slash.
    matches: Vec<String>,
}

/// The folder part of a typed path, up to and including the last slash, and the name begun
/// after it.
fn split(text: &str) -> (&str, &str) {
    text.split_at(text.rfind('/').map_or(0, |slash| slash + 1))
}

/// Completes `text` from the folder `names` in its folder part. Names that match in case win
/// over names that match only without it. Hidden names need a typed dot, or `show_hidden`.
fn complete(text: &str, names: Vec<String>, show_hidden: bool) -> Completion {
    let (folder, typed) = split(text);
    let names: Vec<_> = names
        .into_iter()
        .filter(|name| show_hidden || typed.starts_with('.') || !name.starts_with('.'))
        .collect();
    let mut found: Vec<_> = names
        .iter()
        .filter(|name| name.starts_with(typed))
        .collect();
    if found.is_empty() {
        let typed = typed.to_lowercase();
        found = names
            .iter()
            .filter(|name| name.to_lowercase().starts_with(&typed))
            .collect();
    }
    found.sort_by_cached_key(|name| (name.to_lowercase(), (*name).clone()));
    let Some((first, rest)) = found.split_first() else {
        return Completion::default();
    };
    let mut common = first.as_str();
    for name in rest {
        let length = common
            .chars()
            .zip(name.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        common = &common[..length];
    }
    Completion {
        common: format!("{folder}{common}"),
        matches: found.iter().map(|name| format!("{folder}{name}")).collect(),
    }
}

fn string_list(matches: &[String]) -> QStringList {
    let mut list = QStringList::default();
    for text in matches {
        list.append(QString::from(text));
    }
    list
}

/// Folders and links to them. A name that is not UTF-8 cannot be typed, so it is left out.
fn local_folders(path: &std::path::Path) -> Result<Vec<String>> {
    Ok(LocalDirectory::open(path)?
        .panel_entries(true)?
        .into_iter()
        .filter(|entry| entry.kind == EntryKind::Directory || entry.details.link_to_directory)
        .filter_map(|entry| entry.name.into_string().ok())
        .collect())
}

impl ffi::LocalBrowser {
    pub(super) fn complete_path(mut self: Pin<&mut Self>, request: i32, text: &QString) {
        let text = text.to_string();
        let typed = split(&text).0;
        let folder = match self.rust().directory() {
            Some(directory) => directory.path().join(typed),
            None => PathBuf::from(typed),
        };
        let Ok(runtime) = runtime() else {
            self.as_mut().local_path_completed(
                request,
                &QString::default(),
                &QStringList::default(),
            );
            return;
        };
        let show_hidden = self.rust().shows_hidden();
        let qt_thread = self.qt_thread();
        runtime.spawn_blocking(move || {
            let names = local_folders(&folder).unwrap_or_default();
            let found = complete(&text, names, show_hidden);
            let _ = qt_thread.queue(move |object| {
                object.local_path_completed(
                    request,
                    &QString::from(found.common),
                    &string_list(&found.matches),
                );
            });
        });
    }
}

impl ffi::ConnectionBrowser {
    pub(super) fn complete_path(mut self: Pin<&mut Self>, request: i32, text: &QString) {
        self.as_mut().rust_mut().stop_completion();
        let (Some(session), Ok(runtime)) = (self.rust().session.clone(), runtime()) else {
            self.path_completed(request, &QString::default(), &QStringList::default());
            return;
        };
        let text = text.to_string();
        let typed = split(&text).0;
        let folder = if typed.is_empty() {
            self.rust().current_path.clone()
        } else if typed.starts_with('/') {
            RemotePath::from(typed.to_owned())
        } else {
            self.rust().current_path.join(typed)
        };
        let show_hidden = self.rust().show_hidden;
        let keep_links = self.rust().keep_link_paths;
        let qt_thread = self.qt_thread();
        let task = runtime.spawn(async move {
            let entries = session
                .directory(folder, keep_links)
                .await
                .map(|(_, entries)| entries)
                .unwrap_or_default();
            let names = entries
                .into_iter()
                .filter(|entry| entry.kind.is_dir() || entry.details.link_to_directory)
                .filter_map(|entry| String::from_utf8(entry.name.as_bytes().to_vec()).ok())
                .filter(|name| fileclaw_sftp::files::is_basename(name.as_bytes()))
                .collect();
            let found = complete(&text, names, show_hidden);
            let _ = qt_thread.queue(move |object| {
                object.path_completed(
                    request,
                    &QString::from(found.common),
                    &string_list(&found.matches),
                );
            });
        });
        self.rust_mut().completion = Some(task);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed(text: &str, names: &[&str], show_hidden: bool) -> (String, Vec<String>) {
        let names = names.iter().map(|name| (*name).to_owned()).collect();
        let found = complete(text, names, show_hidden);
        (found.common, found.matches)
    }

    #[test]
    fn splits_after_the_last_slash() {
        assert_eq!(split("/mnt/us"), ("/mnt/", "us"));
        assert_eq!(split("/mnt/"), ("/mnt/", ""));
        assert_eq!(split("us"), ("", "us"));
        assert_eq!(split(""), ("", ""));
    }

    #[test]
    fn completes_to_what_every_match_shares() {
        let names = ["music", "movies", "movie-posters", "docs"];
        let (common, matches) = completed("/data/mo", &names, false);
        assert_eq!(common, "/data/movie");
        assert_eq!(matches, ["/data/movie-posters", "/data/movies"]);
        let (common, matches) = completed("do", &names, false);
        assert_eq!((common.as_str(), matches.len()), ("docs", 1));
        assert_eq!(completed("/data/x", &names, false).1, [""; 0]);
    }

    #[test]
    fn prefers_exact_case_and_falls_back_to_any_case() {
        assert_eq!(completed("/M", &["Movies", "music"], false).1, ["/Movies"]);
        let (common, matches) = completed("/MO", &["Movies", "mounts"], false);
        assert_eq!(common, "/");
        assert_eq!(matches, ["/mounts", "/Movies"]);
    }

    #[test]
    fn hidden_folders_need_a_dot_or_the_setting() {
        let names = [".config", "code"];
        assert_eq!(completed("/", &names, false).1, ["/code"]);
        assert_eq!(completed("/.", &names, false).1, ["/.config"]);
        assert_eq!(completed("/", &names, true).1, ["/.config", "/code"]);
    }

    #[test]
    fn shares_whole_characters_only() {
        assert_eq!(completed("", &["é1", "è1"], false).0, "");
        assert_eq!(completed("", &["日本", "日月"], false).0, "日");
    }

    #[test]
    fn local_folders_leave_out_files_and_keep_links_to_folders() {
        let root = std::env::temp_dir().join(format!("fileclaw-complete-{}", std::process::id()));
        std::fs::create_dir_all(root.join("folder")).unwrap();
        std::fs::write(root.join("file"), "").unwrap();
        std::os::unix::fs::symlink("folder", root.join("link")).unwrap();
        std::os::unix::fs::symlink("file", root.join("file-link")).unwrap();
        let mut names = local_folders(&root).unwrap();
        names.sort();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(names, ["folder", "link"]);
        assert!(local_folders(&root).is_err());
    }
}
