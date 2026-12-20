use std::ffi::OsStr;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path};

use anyhow::{Context, Result, ensure};
use russh_sftp::client::{SftpSession, error::Error as SftpError};
use russh_sftp::protocol::{FileType, StatusCode};

use crate::browser::RemotePath;
use crate::files::{Entry, EntryKind, require_basename};
use crate::local::LocalDirectory;

use super::{
    DestinationPolicy, TransferControl, TransferPaths, download_into, remote_parent, upload_from,
};

pub enum TransferRequest<'a> {
    File,
    ScanTree,
    TreeMember {
        root: &'a TransferPaths,
        directory: bool,
    },
}

pub enum TransferResult {
    Published(u64),
    Expanded(TreePlan),
}

pub struct TreePlan {
    pub entries: Vec<TreeEntry>,
    pub skipped: usize,
}

pub struct TreeEntry {
    pub paths: TransferPaths,
    pub directory: bool,
    pub size: Option<u64>,
}

// Limit both wide trees and path amplification before publishing a queue expansion.
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 128;
const MAX_PATH_BYTES: usize = 64 * 1024 * 1024;
fn check_budget(entries: usize, depth: usize, bytes: usize) -> Result<()> {
    ensure!(
        entries <= MAX_ENTRIES && depth <= MAX_DEPTH && bytes <= MAX_PATH_BYTES,
        "Folder exceeds the transfer scan limit. Queue smaller subfolders separately."
    );
    Ok(())
}
#[test]
fn traversal_budget_bounds_width_depth_and_memory() {
    assert!(check_budget(MAX_ENTRIES, MAX_DEPTH, MAX_PATH_BYTES).is_ok());
    for (count, depth, bytes) in [
        (MAX_ENTRIES + 1, 1, 1),
        (1, MAX_DEPTH + 1, 1),
        (1, 1, MAX_PATH_BYTES + 1),
    ] {
        assert!(check_budget(count, depth, bytes).is_err());
    }
}
// Charge both destination and source paths before retaining a directory entry.
// Only one directory is being read, so this starts at the plan's current totals.
struct DirectoryBudget {
    entries: usize,
    bytes: usize,
    parent_bytes: usize,
    depth: usize,
}
impl DirectoryBudget {
    fn reserve(&mut self, name: usize, directory: bool) -> Result<()> {
        self.entries += 1;
        self.bytes = self
            .bytes
            .saturating_add(self.parent_bytes)
            .saturating_add(name.saturating_mul(2));
        check_budget(
            self.entries,
            self.depth + usize::from(directory),
            self.bytes,
        )
    }
}

#[test]
fn rejects_an_oversized_page_before_retaining_all_names() {
    let mut budget = DirectoryBudget {
        entries: 0,
        depth: 0,
        bytes: MAX_PATH_BYTES - 12,
        parent_bytes: 4,
    };
    let mut retained = Vec::new();
    for name in [b"test", b"more", b"last"] {
        if budget.reserve(name.len(), false).is_err() {
            break;
        }
        retained.push(name);
    }
    assert_eq!(retained, vec![b"test"]);
}

pub(super) async fn scan(
    sftp: &SftpSession,
    root: &TransferPaths,
    control: &TransferControl,
) -> Result<TreePlan> {
    let (local, remote, upload) = match root {
        TransferPaths::Upload { local, remote } => (local, remote, true),
        TransferPaths::Download { local, remote } => (local, remote, false),
    };
    // Downloads into a folder on a Windows filesystem need names it can store.
    let windows_rules = !upload && {
        let folder = local.clone();
        tokio::task::spawn_blocking(move || crate::local_names::uses_windows_rules(&folder)).await?
    };
    let mut pending = vec![(local.clone(), remote.clone(), 0usize)];
    let mut bytes = 0usize;
    let mut discovered = 0usize;
    let mut plan = TreePlan {
        entries: Vec::new(),
        skipped: 0,
    };
    while let Some((local, remote, depth)) = pending.pop() {
        control.wait_running().await?;
        let mut budget = DirectoryBudget {
            entries: discovered,
            bytes,
            depth,
            parent_bytes: local.as_os_str().len() + remote.as_bytes().len() + 2,
        };
        let mut entries = if upload {
            let path = local.clone();
            let control = control.clone();
            tokio::task::spawn_blocking(move || {
                let folder = LocalDirectory::open_strict(&path)
                    .with_context(|| format!("Opening source folder {path:?}"))?;
                folder.entries_checked(true, |entry| {
                    if *control.state.borrow() == super::State::Cancelled {
                        return Err(super::TransferIssue::Cancelled.into());
                    }
                    budget.reserve(entry.name.len(), entry.kind == EntryKind::Directory)?;
                    Ok(Entry {
                        details: Default::default(),
                        name: entry.name.into_vec(),
                        kind: entry.kind,
                        size: entry.size,
                    })
                })
            })
            .await??
        } else {
            check_remote_directory(sftp, &remote, control).await?;
            let raw = control
                .scan_channel
                .as_ref()
                .context("Missing directory scan channel")?;
            crate::browser::read_folder(raw, &remote, Some(control.clone()), move |file| {
                let kind = match file.attrs.file_type() {
                    FileType::Dir => EntryKind::Directory,
                    FileType::File => EntryKind::File,
                    FileType::Symlink => EntryKind::Link,
                    FileType::Other => EntryKind::Other,
                };
                budget.reserve(file.filename.as_bytes().len(), kind == EntryKind::Directory)?;
                Ok(Entry {
                    details: Default::default(),
                    name: file.filename.as_bytes().to_vec(),
                    kind,
                    size: file.attrs.size,
                })
            })
            .await?
        };
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        ensure!(
            entries.windows(2).all(|pair| pair[0].name != pair[1].name),
            "The source directory returned duplicate names"
        );
        let mut names = crate::local_names::DownloadNames::default();
        let mut has_children = false;
        for entry in entries {
            if discovered.is_multiple_of(128) {
                control.wait_running().await?;
                tokio::task::yield_now().await;
            }
            discovered += 1;
            control
                .discovered
                .store(discovered, std::sync::atomic::Ordering::Relaxed);
            bytes = bytes.saturating_add(
                local.as_os_str().len() + remote.as_bytes().len() + 2 * entry.name.len() + 2,
            );
            check_budget(
                discovered,
                depth + usize::from(entry.kind == EntryKind::Directory),
                bytes,
            )?;
            require_basename(&entry.name).context("Invalid source directory entry")?;
            let local_name =
                crate::local_names::local_name(&entry.name, windows_rules, control.replacement());
            if windows_rules && matches!(entry.kind, EntryKind::File | EntryKind::Directory) {
                names.reserve(&local_name)?;
            }
            let child_local = local.join(OsStr::from_bytes(&local_name));
            let child_remote = remote.join(entry.name.as_slice());
            match entry.kind {
                EntryKind::Directory => {
                    has_children = true;
                    pending.push((child_local, child_remote, depth + 1));
                }
                EntryKind::File => {
                    has_children = true;
                    let paths = if upload {
                        TransferPaths::Upload {
                            local: child_local,
                            remote: child_remote,
                        }
                    } else {
                        TransferPaths::Download {
                            remote: child_remote,
                            local: child_local,
                        }
                    };
                    plan.entries.push(TreeEntry {
                        paths,
                        directory: false,
                        size: entry.size,
                    });
                }
                EntryKind::Link | EntryKind::Other => plan.skipped += 1,
            }
        }
        if !has_children {
            let paths = if upload {
                TransferPaths::Upload { local, remote }
            } else {
                TransferPaths::Download { remote, local }
            };
            plan.entries.push(TreeEntry {
                paths,
                directory: true,
                size: None,
            });
        }
    }
    Ok(plan)
}

pub(super) async fn transfer_member(
    sftp: &SftpSession,
    paths: &TransferPaths,
    root: &TransferPaths,
    directory: bool,
    policy: DestinationPolicy,
    control: &TransferControl,
) -> Result<u64> {
    control.wait_running().await?;
    match (paths, root) {
        (
            TransferPaths::Upload { local, remote },
            TransferPaths::Upload {
                local: local_root,
                remote: remote_root,
            },
        ) => {
            ensure!(
                local.starts_with(local_root),
                "Local source escaped the queued folder"
            );
            remote_suffix(remote_root, remote)?;
            let source_folder = if directory {
                local
            } else {
                local.parent().context("Missing local source folder")?
            };
            let source_folder = source_folder.to_owned();
            let source =
                tokio::task::spawn_blocking(move || LocalDirectory::open_strict(&source_folder))
                    .await?
                    .context("Checking local source folder for symbolic links")?;
            let destination_folder = if directory {
                remote.clone()
            } else {
                remote_parent(remote)?
            };
            ensure_remote_directory(
                sftp,
                &remote_parent(remote_root)?,
                &destination_folder,
                control,
            )
            .await?;
            if directory {
                return Ok(0);
            }
            let name = local.file_name().context("Missing local source filename")?;
            require_basename(name.as_bytes())?;
            upload_from(
                sftp,
                &source.fd_path().join(name),
                remote,
                policy,
                control,
                true,
            )
            .await
        }
        (
            TransferPaths::Download { remote, local },
            TransferPaths::Download {
                remote: remote_root,
                local: local_root,
            },
        ) => {
            ensure!(
                local.starts_with(local_root),
                "Local destination escaped the queued folder"
            );
            remote_suffix(remote_root, remote)?;
            let source_folder = if directory {
                remote.clone()
            } else {
                remote_parent(remote)?
            };
            check_remote_directory(sftp, &source_folder, control).await?;
            let destination_folder = if directory {
                local
            } else {
                local.parent().context("Missing local destination folder")?
            };
            let base = local_root
                .parent()
                .context("Missing queued local destination parent")?
                .to_owned();
            let destination_folder = destination_folder.to_owned();
            let target = tokio::task::spawn_blocking(move || {
                ensure_local_directory(&base, &destination_folder)
            })
            .await?
            .context("Checking local destination folder for symbolic links")?;
            if directory {
                return Ok(0);
            }
            let name = local
                .file_name()
                .context("Missing local destination filename")?;
            require_basename(name.as_bytes())?;
            download_into(
                sftp,
                remote,
                &target.fd_path().join(name),
                local,
                policy,
                control,
            )
            .await
        }
        _ => anyhow::bail!("The folder member direction differs from the queued folder"),
    }
}

fn ensure_local_directory(base: &Path, path: &Path) -> Result<LocalDirectory> {
    let mut folder = LocalDirectory::open_strict(base)?;
    for component in path
        .strip_prefix(base)
        .context("Local destination escaped the queued parent")?
        .components()
    {
        let Component::Normal(name) = component else {
            anyhow::bail!("Invalid local destination folder {path:?}");
        };
        folder = folder.ensure_child(name)?;
    }
    Ok(folder)
}

async fn check_remote_directory(
    sftp: &SftpSession,
    path: &RemotePath,
    control: &TransferControl,
) -> Result<()> {
    let root = RemotePath::from("/");
    let mut current = root.clone();
    for component in remote_suffix(&root, path)?
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty())
    {
        control.wait_running().await?;
        current = current.join(component);
        let attributes = sftp
            .symlink_metadata(&current)
            .await
            .with_context(|| format!("Inspecting remote folder {current:?}"))?;
        ensure!(
            attributes.file_type().is_dir(),
            "Remote path {current:?} must be a directory without symbolic links"
        );
    }
    Ok(())
}

async fn ensure_remote_directory(
    sftp: &SftpSession,
    base: &RemotePath,
    path: &RemotePath,
    control: &TransferControl,
) -> Result<()> {
    check_remote_directory(sftp, base, control).await?;
    let mut current = base.clone();
    for component in remote_suffix(base, path)?
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty())
    {
        control.wait_running().await?;
        current = current.join(component);
        let attributes = match sftp.symlink_metadata(&current).await {
            Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
                verify_remote_path(sftp, &remote_parent(&current)?).await?;
                let create = sftp.create_dir(&current).await;
                // Another process may have created the directory while this request was in flight.
                match (create, sftp.symlink_metadata(&current).await) {
                    (_, Ok(attributes)) => attributes,
                    (Err(error), Err(_)) | (Ok(()), Err(error)) => {
                        return Err(error)
                            .with_context(|| format!("Creating remote folder {current:?}"));
                    }
                }
            }
            result => result.with_context(|| format!("Inspecting remote folder {current:?}"))?,
        };
        ensure!(
            attributes.file_type().is_dir(),
            "Remote destination {current:?} must be a directory without symbolic links"
        );
    }
    Ok(())
}

pub(super) async fn verify_remote_path(sftp: &SftpSession, path: &RemotePath) -> Result<()> {
    let resolved = sftp
        .canonicalize(path)
        .await
        .with_context(|| format!("Rechecking remote folder {path:?}"))?;
    ensure!(
        resolved == *path,
        "Remote folder {path:?} now resolves to {resolved:?}"
    );
    Ok(())
}

fn remote_suffix<'a>(base: &RemotePath, path: &'a RemotePath) -> Result<&'a [u8]> {
    let base = base.as_bytes();
    let path = path.as_bytes();
    let suffix = if path == base {
        b"".as_slice()
    } else if base == b"/" {
        path.strip_prefix(b"/")
            .context("The remote folder path must be absolute")?
    } else {
        path.strip_prefix(base)
            .and_then(|tail| tail.strip_prefix(b"/"))
            .context("The remote path escaped the queued folder")?
    };
    if !suffix.is_empty() {
        for component in suffix.split(|byte| *byte == b'/') {
            require_basename(component).context("Invalid remote folder component")?;
        }
    }
    Ok(suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_and_outside_remote_components() {
        let base = RemotePath::from("/base");
        for bad in [
            "/base/../other",
            "/base//child",
            "/base/./child",
            "/base\0/child",
            "/based/child",
            "base/child",
        ] {
            assert!(
                remote_suffix(&base, &RemotePath::from(bad)).is_err(),
                "{bad:?}"
            );
        }
        let target = RemotePath::from(b"/base/raw-\xff/a".as_slice());
        assert_eq!(remote_suffix(&base, &target).unwrap(), b"raw-\xff/a");
    }
}
