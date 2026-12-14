//! Run with the environment printed by tools/sftp-fixture.sh.
use std::os::unix::fs::symlink;

use anyhow::{Result, ensure};
use fileclaw_sftp::browser::{RemotePath, resolve_link};
use fileclaw_sftp::files::EntryKind;
use fileclaw_sftp::transfer::{DestinationPolicy, TransferControl, download_file};
use fileclaw_sftp::{Fixture, open_raw_sftp, open_sftp};

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn resolve_remote_links() -> Result<()> {
    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    let raw = open_raw_sftp(&ssh).await?;
    let work = tempfile::tempdir_in(fixture.directory.join("remote"))?;
    let root = work.path();
    std::fs::create_dir(root.join("folder"))?;
    std::fs::write(root.join("folder/data"), b"linked contents")?;
    symlink("folder", root.join("relative"))?;
    symlink(root.join("relative/data"), root.join("absolute"))?;
    symlink("missing", root.join("broken"))?;
    symlink("loop", root.join("loop"))?;

    let remote =
        |name: &str| RemotePath::from(root.join(name).as_os_str().as_encoded_bytes().to_vec());
    let folder = resolve_link(&raw, remote("relative")).await?;
    ensure!(folder.kind == EntryKind::Directory && folder.path == remote("folder"));
    let file = resolve_link(&raw, remote("absolute")).await?;
    ensure!(file.kind == EntryKind::File && file.path == remote("folder/data"));
    ensure!(file.size == Some(15));
    let local = tempfile::tempdir()?;
    let output = local.path().join("absolute");
    download_file(
        &sftp,
        &file.path,
        &output,
        DestinationPolicy::KeepExisting,
        &TransferControl::default(),
    )
    .await?;
    assert_eq!(std::fs::read(output)?, b"linked contents");
    for name in ["broken", "loop"] {
        ensure!(resolve_link(&raw, remote(name)).await.is_err());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh with POSIX rename"]
async fn replacing_a_link_never_overwrites_its_target() -> Result<()> {
    use fileclaw_sftp::transfer::upload_file;

    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    let work = tempfile::tempdir_in(fixture.directory.join("remote"))?;
    let root = work.path();
    let target = root.join("keep");
    let source = root.join("source");
    std::fs::write(&target, b"preserve")?;
    std::fs::write(&source, b"replacement")?;
    let remote =
        |name: &str| RemotePath::from(root.join(name).as_os_str().as_encoded_bytes().to_vec());
    let control = TransferControl::default();
    symlink("keep", root.join("upload"))?;
    upload_file(
        &sftp,
        &source,
        &remote("upload"),
        DestinationPolicy::Replace,
        &control,
    )
    .await?;
    assert_eq!(std::fs::read(root.join("upload"))?, b"replacement");
    assert_eq!(std::fs::read(&target)?, b"preserve");

    let local = tempfile::tempdir()?;
    let destination = local.path().join("download");
    symlink(&target, &destination)?;
    download_file(
        &sftp,
        &remote("source"),
        &destination,
        DestinationPolicy::Replace,
        &TransferControl::default(),
    )
    .await?;
    assert_eq!(std::fs::read(destination)?, b"replacement");
    assert_eq!(std::fs::read(target)?, b"preserve");
    Ok(())
}
