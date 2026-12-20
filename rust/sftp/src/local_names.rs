//! Local names for downloaded files.
//!
//! Linux itself only forbids `/` and NUL, which a remote name cannot contain either. Drives
//! with Windows filesystems (FAT, exFAT, NTFS) and SMB shares reject more: `\ : * ? " < > |`,
//! control characters, and names ending in a space or period. Downloads into such a folder
//! get those characters replaced, so the file can be written.

use std::path::Path;

/// Characters Windows filesystems reject in names, besides control characters.
pub const WINDOWS_RESERVED: &str = "\\:*?\"<>|";

/// Filesystems that store names under Windows rules. `fuseblk` is how ntfs-3g and
/// exfat-fuse mount.
const WINDOWS_FILESYSTEMS: &[&str] = &[
    "vfat", "msdos", "exfat", "ntfs", "ntfs3", "fuseblk", "cifs", "smb3", "smbfs",
];

/// Whether `replacement` may stand in for an invalid character.
pub fn valid_replacement(replacement: char) -> bool {
    !(replacement.is_control()
        || matches!(replacement, '/' | '.' | ' ')
        || WINDOWS_RESERVED.contains(replacement))
}

/// Replaces characters the destination folder's filesystem cannot store. Returns `name`
/// unchanged on Linux filesystems.
pub fn local_name(name: &[u8], windows_rules: bool, replacement: char) -> Vec<u8> {
    if !windows_rules {
        return name.to_vec();
    }
    let mut buffer = [0; 4];
    let replacement = replacement.encode_utf8(&mut buffer).as_bytes();
    let mut result = Vec::with_capacity(name.len());
    for &byte in name {
        if byte < 0x20 || WINDOWS_RESERVED.as_bytes().contains(&byte) {
            result.extend_from_slice(replacement);
        } else {
            result.push(byte);
        }
    }
    // Windows drops trailing spaces and periods, which would silently rename the file.
    let kept = result.len()
        - result
            .iter()
            .rev()
            .take_while(|byte| matches!(byte, b' ' | b'.'))
            .count();
    if kept < result.len() {
        let trailing = result.len() - kept;
        result.truncate(kept);
        for _ in 0..trailing {
            result.extend_from_slice(replacement);
        }
    }
    result
}

/// Reserve each converted basename once per destination directory.
#[derive(Default)]
pub struct DownloadNames(std::collections::HashSet<String>);

impl DownloadNames {
    pub fn reserve(&mut self, name: &[u8]) -> anyhow::Result<()> {
        let text = std::str::from_utf8(name)?;
        anyhow::ensure!(
            crate::files::is_basename(name) && name.len() <= 255 && !text.ends_with(['.', ' ']),
            "Invalid destination name: {text}"
        );
        anyhow::ensure!(
            self.0.insert(text.to_uppercase()),
            "Multiple downloads map to {text}. Rename one before downloading."
        );
        Ok(())
    }
}

/// Whether `folder` (or its nearest existing parent) is on a filesystem with Windows naming
/// rules, judged from the mount table.
pub fn uses_windows_rules(folder: &Path) -> bool {
    let Ok(table) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return false;
    };
    let mut path = folder;
    let resolved = loop {
        if let Ok(resolved) = path.canonicalize() {
            break resolved;
        }
        match path.parent() {
            Some(parent) => path = parent,
            None => return false,
        }
    };
    filesystem_for(&table, &resolved).is_some_and(|kind| WINDOWS_FILESYSTEMS.contains(&kind))
}

/// The filesystem type of the longest mount point containing `path`.
fn filesystem_for<'a>(table: &'a str, path: &Path) -> Option<&'a str> {
    table
        .lines()
        .filter_map(|line| {
            let (mount, rest) = line.split_once(" - ")?;
            let mount_point = unescape(mount.split(' ').nth(4)?);
            let kind = rest.split(' ').next()?;
            path.starts_with(&mount_point)
                .then_some((mount_point.len(), kind))
        })
        .max_by_key(|(length, _)| *length)
        .map(|(_, kind)| kind)
}

/// Decodes the octal escapes mountinfo uses for spaces and other characters.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..i + 4]
                .iter()
                .all(|digit| (b'0'..=b'7').contains(digit))
        {
            let value =
                (bytes[i + 1] - b'0') * 64 + (bytes[i + 2] - b'0') * 8 + (bytes[i + 3] - b'0');
            result.push(value);
            i += 4;
        } else {
            result.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&result).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_linux_names_alone() {
        assert_eq!(local_name(b"a:b?.txt ", false, '_'), b"a:b?.txt ");
    }

    #[test]
    fn replaces_windows_reserved_characters() {
        assert_eq!(
            local_name(b"report: 2026?.txt", true, '_'),
            b"report_ 2026_.txt"
        );
        assert_eq!(
            local_name(b"a\\b|c<d>e\"f*g\x01", true, '-'),
            b"a-b-c-d-e-f-g-"
        );
        assert_eq!(local_name(b"notes. .", true, '_'), b"notes___");
        assert_eq!(
            local_name("caf\u{e9}?".as_bytes(), true, '\u{2010}'),
            "caf\u{e9}\u{2010}".as_bytes()
        );
    }

    #[test]
    fn rejects_collisions_after_conversion() {
        let mut names = DownloadNames::default();
        names.reserve(&local_name(b"a:b", true, '_')).unwrap();
        assert!(names.reserve(&local_name(b"A?b", true, '_')).is_err());
        assert!(!valid_replacement('.') && !valid_replacement(' '));
    }

    #[test]
    fn checks_replacements() {
        assert!(valid_replacement('_'));
        assert!(valid_replacement('-'));
        assert!(!valid_replacement('/'));
        assert!(!valid_replacement(':'));
        assert!(!valid_replacement('\n'));
    }

    #[test]
    fn finds_the_mount_filesystem() {
        let table = "\
22 1 0:21 / / rw - btrfs /dev/nvme0n1p2 rw
40 22 8:17 / /run/media/me/USB\\040STICK rw,nosuid - vfat /dev/sdb1 rw
41 22 8:18 / /run/media/me/Data rw - fuseblk /dev/sdc1 rw
";
        assert_eq!(filesystem_for(table, Path::new("/home/me")), Some("btrfs"));
        assert_eq!(
            filesystem_for(table, Path::new("/run/media/me/USB STICK/photos")),
            Some("vfat")
        );
        assert_eq!(
            filesystem_for(table, Path::new("/run/media/me/USB STICKER")),
            Some("btrfs")
        );
        assert_eq!(
            filesystem_for(table, Path::new("/run/media/me/Data/x")),
            Some("fuseblk")
        );
    }
}
