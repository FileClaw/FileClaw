use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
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
    let mut pending = vec![(local.clone(), remote.clone())];
    let mut plan = TreePlan {
        entries: Vec::new(),
        skipped: 0,
    };
    while let Some((local, remote)) = pending.pop() {
        control.wait_running().await?;
        let mut entries = if upload {
            let path = local.clone();
            tokio::task::spawn_blocking(move || {
                let folder = LocalDirectory::open_strict(&path)
                    .with_context(|| format!("Opening source folder {path:?}"))?;
                Ok::<_, anyhow::Error>(
                    folder
                        .entries(true)?
                        .into_iter()
                        .map(|entry| Entry {
                            details: Default::default(),
                            name: entry.name.as_bytes().to_vec(),
                            kind: entry.kind,
                            size: entry.size,
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .await??
        } else {
            check_remote_directory(sftp, &remote, control).await?;
            remote_entries(sftp, &remote).await?
        };
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        ensure!(
            entries.windows(2).all(|pair| pair[0].name != pair[1].name),
            "The source directory returned duplicate names"
        );
        let mut has_children = false;
        for entry in entries {
            require_basename(&entry.name).context("Invalid source directory entry")?;
            let local_name =
                crate::local_names::local_name(&entry.name, windows_rules, control.replacement());
            let child_local = local.join(OsStr::from_bytes(&local_name));
            let child_remote = remote.join(entry.name.as_slice());
            match entry.kind {
                EntryKind::Directory => {
                    has_children = true;
                    pending.push((child_local, child_remote));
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

async fn remote_entries(sftp: &SftpSession, path: &RemotePath) -> Result<Vec<Entry<Vec<u8>>>> {
    Ok(sftp
        .read_dir(path)
        .await
        .with_context(|| format!("Reading source folder {path:?}"))?
        .map(|entry| Entry {
            details: Default::default(),
            name: entry.file_name().as_bytes().to_vec(),
            kind: match entry.file_type() {
                FileType::Dir => EntryKind::Directory,
                FileType::File => EntryKind::File,
                FileType::Symlink => EntryKind::Link,
                FileType::Other => EntryKind::Other,
            },
            size: entry.metadata().size,
        })
        .collect())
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
