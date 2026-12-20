//! View/Edit: which program opens a file, as Settings → File editing
//! describes, and noticing when an opened copy changes.
//!
//! The settings are `editor_mode` (0 no default editor, 1 the system's text
//! editor, 2 the custom editor), `custom_editor` (a command line),
//! `use_associations` (the program the desktop associates with the file type
//! comes before the default editor) and `associations` (lines of "extension
//! command arguments" that always come first).

use crate::command;
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// What the desktop knows. The app asks KDE Frameworks; tests answer
/// themselves.
pub trait Desktop {
    /// The file's type, such as "text/plain".
    fn mime_type(&self, path: &str) -> String;
    /// The desktop entry that opens `mime_type`, such as
    /// "org.kde.kate.desktop".
    fn preferred_application(&self, mime_type: &str) -> Option<String>;
    fn program_exists(&self, program: &str) -> bool;
}

#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub editor_mode: i32,
    pub custom_editor: String,
    pub use_associations: bool,
    pub associations: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    /// A program and its arguments, program first.
    Command(Vec<String>),
    /// A desktop entry ID.
    Desktop(String),
    /// Why nothing can open the file.
    Error(String),
}

/// A command line split as the settings pages describe, with %f replaced by
/// `path`, or `path` appended when there is no %f.
pub fn command_for(line: &str, path: &str) -> Result<Vec<String>, String> {
    let mut words = command::split(line);
    if words.is_empty() {
        return Err("No command is given.".into());
    }
    let mut placed = false;
    for word in words.iter_mut().skip(1) {
        if word.contains("%f") {
            *word = word.replace("%f", path);
            placed = true;
        }
    }
    if !placed {
        words.push(path.to_owned());
    }
    Ok(words)
}

/// The associations text as (lowercase extension, command) pairs, and the
/// first bad line, if any.
pub fn associations(text: &str) -> (Vec<(String, String)>, Option<String>) {
    let mut found = Vec::new();
    let mut error = None;
    for (number, line) in text.split('\n').enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (extension, command) = match line.find(char::is_whitespace) {
            Some(space) => (&line[..space], line[space..].trim()),
            None => (line, ""),
        };
        let extension = extension.strip_prefix('.').unwrap_or(extension);
        if extension.is_empty() || command.is_empty() || command::split(command).is_empty() {
            error.get_or_insert_with(|| {
                format!(
                    "Line {} needs an extension followed by a command.",
                    number + 1
                )
            });
            continue;
        }
        found.push((extension.to_lowercase(), command.to_owned()));
    }
    (found, error)
}

/// What follows the last dot in the file name, as `QFileInfo::suffix` gives it.
fn suffix(path: &str) -> String {
    let name = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.rfind('.')
        .map(|dot| name[dot + 1..].to_lowercase())
        .unwrap_or_default()
}

fn missing(program: &str) -> String {
    format!("The program {program} could not be found.")
}

fn from_command(desktop: &dyn Desktop, line: &str, path: &str) -> Choice {
    match command_for(line, path) {
        Err(error) => Choice::Error(error),
        Ok(words) if !desktop.program_exists(&words[0]) => Choice::Error(missing(&words[0])),
        Ok(words) => Choice::Command(words),
    }
}

/// The program for `path`.
pub fn choose(desktop: &dyn Desktop, path: &str, settings: &Settings) -> Choice {
    // Settings → File editing → Filetype associations come first.
    let suffix = suffix(path);
    if !suffix.is_empty()
        && let Some((_, command)) = associations(&settings.associations)
            .0
            .into_iter()
            .find(|(extension, _)| *extension == suffix)
    {
        return from_command(desktop, &command, path);
    }
    let mode = settings.editor_mode;
    if (settings.use_associations || mode == 0)
        && let Some(service) = desktop.preferred_application(&desktop.mime_type(path))
    {
        return Choice::Desktop(service);
    }
    match mode {
        2 => from_command(desktop, &settings.custom_editor, path),
        1 => desktop.preferred_application("text/plain").map_or_else(
            || Choice::Error("The desktop has no default editor for text files.".into()),
            Choice::Desktop,
        ),
        _ => Choice::Error(
            "No program is set up to open this type of file. Choose one in Settings → File editing."
                .into(),
        ),
    }
}

/// Checks the custom editor setting: `None`, or what is wrong.
pub fn check_command(desktop: &dyn Desktop, line: &str) -> Option<String> {
    match command_for(line, "file") {
        Err(error) => Some(error),
        Ok(words) => (!desktop.program_exists(&words[0])).then(|| missing(&words[0])),
    }
}

/// Checks the associations setting: `None`, or what is wrong.
pub fn check_associations(desktop: &dyn Desktop, text: &str) -> Option<String> {
    let (found, error) = associations(text);
    if error.is_some() {
        return error;
    }
    found.iter().find_map(|(extension, line)| {
        let program = command::split(line).into_iter().next()?;
        (!desktop.program_exists(&program))
            .then(|| format!("The program {program} for .{extension} files could not be found."))
    })
}

/// Whether `program` can be run: an executable file, by path or on `PATH`.
pub fn program_exists(program: &str) -> bool {
    fn executable(path: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }
    let path = Path::new(program);
    if path.is_absolute() {
        return executable(path);
    }
    if program.is_empty() || program.contains('/') {
        return false;
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|folder| executable(&folder.join(program)))
    })
}

/// Shared by the watcher and the upload completion check. Atomic saves can
/// preserve size and mtime while replacing the file behind the same path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LocalVersion {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

pub(crate) fn local_version(path: &Path) -> Option<LocalVersion> {
    let m = path.symlink_metadata().ok()?;
    m.is_file().then(|| LocalVersion {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        modified: (m.mtime(), m.mtime_nsec()),
        changed: (m.ctime(), m.ctime_nsec()),
    })
}

/// Opened copies, checked for changes.
#[derive(Default)]
pub struct Watcher {
    files: HashMap<PathBuf, Option<LocalVersion>>,
}

impl Watcher {
    pub fn watch(&mut self, path: &Path) {
        self.files.insert(path.to_owned(), local_version(path));
    }

    pub fn unwatch(&mut self, path: &Path) {
        self.files.remove(path);
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The files that changed since the last check.
    pub fn changed(&mut self) -> Vec<PathBuf> {
        let mut changed = Vec::new();
        for (path, seen) in &mut self.files {
            // Editors that save by replacing the file leave it missing for a moment.
            let Some(now) = local_version(path) else {
                continue;
            };
            if *seen != Some(now) {
                *seen = Some(now);
                changed.push(path.clone());
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;

    impl Desktop for Fake {
        fn mime_type(&self, path: &str) -> String {
            match suffix(path).as_str() {
                "png" => "image/png",
                "txt" | "ini" => "text/plain",
                _ => "application/octet-stream",
            }
            .into()
        }
        fn preferred_application(&self, mime_type: &str) -> Option<String> {
            match mime_type {
                "text/plain" => Some("text-editor.desktop".into()),
                "image/png" => Some("viewer.desktop".into()),
                _ => None,
            }
        }
        fn program_exists(&self, program: &str) -> bool {
            program != "missing"
        }
    }

    fn pick(path: &str, settings: &Settings) -> String {
        match choose(&Fake, path, settings) {
            Choice::Command(words) => words.join("|"),
            Choice::Desktop(service) => service,
            Choice::Error(error) => format!("error: {error}"),
        }
    }

    fn custom() -> Settings {
        Settings {
            editor_mode: 2,
            custom_editor: "kate -n".into(),
            use_associations: true,
            associations: ".INI kwrite %f --line 1".into(),
        }
    }

    #[test]
    fn own_associations_come_first_in_any_case() {
        assert_eq!(pick("/a/b.ini", &custom()), "kwrite|/a/b.ini|--line|1");
    }

    #[test]
    fn then_the_desktops_program_then_the_custom_editor() {
        assert_eq!(pick("/a/b.png", &custom()), "viewer.desktop");
        assert_eq!(pick("/a/b.bin", &custom()), "kate|-n|/a/b.bin");
    }

    #[test]
    fn always_use_default_editor_skips_the_desktops_program() {
        let always = Settings {
            use_associations: false,
            ..custom()
        };
        assert_eq!(pick("/a/b.png", &always), "kate|-n|/a/b.png");
        let system = Settings {
            editor_mode: 1,
            ..always
        };
        assert_eq!(pick("/a/b.png", &system), "text-editor.desktop");
    }

    #[test]
    fn without_a_default_editor_the_desktop_decides() {
        let none = Settings::default();
        assert_eq!(pick("/a/b.png", &none), "viewer.desktop");
        assert!(pick("/a/b.bin", &none).starts_with("error: No program"));
    }

    #[test]
    fn a_missing_program_is_reported() {
        let broken = Settings {
            custom_editor: "missing --flag".into(),
            ..custom()
        };
        assert_eq!(
            pick("/a/b.bin", &broken),
            "error: The program missing could not be found."
        );
        assert_eq!(
            check_command(&Fake, "missing"),
            Some("The program missing could not be found.".into())
        );
        assert_eq!(
            check_command(&Fake, " "),
            Some("No command is given.".into())
        );
        assert_eq!(check_command(&Fake, "kate"), None);
    }

    #[test]
    fn associations_are_checked_line_by_line() {
        assert_eq!(
            check_associations(&Fake, "ini\n"),
            Some("Line 1 needs an extension followed by a command.".into())
        );
        assert_eq!(
            check_associations(&Fake, "\n  png missing\n"),
            Some("The program missing for .png files could not be found.".into())
        );
        assert_eq!(
            check_associations(&Fake, "txt kate\n.md\tghostwriter %f"),
            None
        );
    }

    #[test]
    fn quoting_follows_the_documented_rules() {
        assert_eq!(
            command_for(r#""/opt/my editor/ed" "a """quoted""" word""#, "/f").unwrap(),
            ["/opt/my editor/ed", r#"a "quoted" word"#, "/f"]
        );
        assert_eq!(command_for("ed %f.bak", "/f").unwrap(), ["ed", "/f.bak"]);
    }

    #[test]
    fn suffixes_follow_qt() {
        assert_eq!(suffix("/a/b.tar.GZ"), "gz");
        assert_eq!(suffix("/a/.bashrc"), "bashrc");
        assert_eq!(suffix("/a/README"), "");
    }

    #[test]
    fn programs_are_found_by_path_or_on_path() {
        assert!(program_exists("sh"));
        assert!(program_exists("/bin/sh"));
        assert!(!program_exists("fileclaw-no-such-program"));
        assert!(!program_exists("/etc/hostname"));
    }

    #[test]
    fn watcher_detects_same_size_saves_with_preserved_mtime() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("edit");
        std::fs::write(&path, "one")?;
        let original = path.metadata()?.modified()?;
        let mut watcher = Watcher::default();
        watcher.watch(&path);
        let replacement = dir.path().join("pending");
        std::fs::write(&replacement, "two")?;
        std::fs::File::open(&replacement)?.set_modified(original)?;
        std::fs::rename(replacement, &path)?;
        assert_eq!(watcher.changed(), std::slice::from_ref(&path));
        assert!(watcher.changed().is_empty());

        // Allow a distinct ctime for the in-place write on the test filesystem.
        std::thread::sleep(std::time::Duration::from_millis(20));
        for text in ["abc", "def", "ghi"] {
            std::fs::write(&path, text)?;
            std::fs::File::open(&path)?.set_modified(original)?;
        }
        assert_eq!(watcher.changed(), [path]);
        assert!(watcher.changed().is_empty());
        Ok(())
    }

    #[test]
    fn the_watcher_reports_each_change_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "one").unwrap();
        let mut watcher = Watcher::default();
        watcher.watch(&file);
        assert!(watcher.changed().is_empty());
        std::fs::write(&file, "one two").unwrap();
        assert_eq!(watcher.changed(), std::slice::from_ref(&file));
        assert!(watcher.changed().is_empty());
        std::fs::remove_file(&file).unwrap();
        assert!(
            watcher.changed().is_empty(),
            "a missing file is not a change"
        );
        watcher.unwatch(&file);
        assert!(watcher.is_empty());
    }
}
