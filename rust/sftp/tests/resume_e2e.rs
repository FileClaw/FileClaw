//! Resuming interrupted transfers against a real OpenSSH server. Start one with
//! `bash tools/sftp-fixture.sh`, then run with the printed values:
//!   SFTP_FIXTURE_DIR=… SFTP_FIXTURE_PORT=… SFTP_FIXTURE_USER=… \
//!     cargo test -p fileclaw-sftp --test resume_e2e -- --ignored --test-threads 1

use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Result, ensure};
use fileclaw_sftp::transfer::{
    DestinationPolicy, Recovery, SourceIdentity, TransferControl, download_file, upload_file,
};
use fileclaw_sftp::{Fixture, open_sftp};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::SftpString;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const SIZE: usize = 3 * 1024 * 1024;
const OFFSET: usize = 1024 * 1024;

fn content() -> Vec<u8> {
    (0..SIZE).map(|i| (i * 31 % 251) as u8).collect()
}

fn sha(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn identity(path: &Path) -> Result<SourceIdentity> {
    let metadata = std::fs::metadata(path)?;
    Ok(SourceIdentity {
        size: metadata.len(),
        modified: Some(metadata.mtime()),
        local: None,
    })
}

/// A record for a partial holding the first [`OFFSET`] bytes, as a checkpoint saves it.
fn recovery(partial: &Path, identity: Option<SourceIdentity>) -> Recovery {
    let data = content();
    Recovery {
        partial: partial.as_os_str().as_bytes().to_vec(),
        offset: OFFSET as u64,
        prefix: sha(&data[..OFFSET]),
        // Records from before size-and-time identities carry the whole source's hash.
        source: if identity.is_some() {
            [0; 32]
        } else {
            sha(&data)
        },
        size: SIZE as u64,
        identity,
    }
}

fn partial_name() -> String {
    format!(".fileclaw-{}.part", Uuid::new_v4())
}

fn journal() -> TransferControl {
    TransferControl::with_journal(|_| Ok(()))
}

async fn resume_download(
    sftp: &SftpSession,
    remote: &Path,
    work: &Path,
    identity: Option<SourceIdentity>,
) -> Result<PathBuf> {
    let destination = work.join(format!("download-{}.bin", Uuid::new_v4()));
    let partial = work.join(partial_name());
    std::fs::write(&partial, &content()[..OFFSET])?;
    let control = journal().resume_from(recovery(&partial, identity));
    let result = download_file(
        sftp,
        &SftpString::from(remote.to_string_lossy().as_ref()),
        &destination,
        DestinationPolicy::KeepExisting,
        &control,
    )
    .await;
    let _ = std::fs::remove_file(&partial);
    result?;
    Ok(destination)
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn downloads_resume_while_the_source_is_unchanged() -> Result<()> {
    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    let work = tempfile::tempdir()?;
    let remote = fixture
        .directory
        .join("remote")
        .join(format!("resume-{}.bin", std::process::id()));
    std::fs::write(&remote, content())?;

    let result: Result<()> = async {
        let current = identity(&remote)?;
        let resumed = resume_download(&sftp, &remote, work.path(), Some(current)).await?;
        ensure!(
            std::fs::read(&resumed)? == content(),
            "The resumed download differs"
        );

        // An older record checks the whole source's hash instead.
        let legacy = resume_download(&sftp, &remote, work.path(), None).await?;
        ensure!(
            std::fs::read(&legacy)? == content(),
            "The legacy resume differs"
        );

        // A source touched since the interruption is not resumed.
        std::fs::File::options()
            .write(true)
            .open(&remote)?
            .set_modified(SystemTime::now() + Duration::from_secs(60))?;
        let refused = resume_download(&sftp, &remote, work.path(), Some(current)).await;
        let message = format!(
            "{:#}",
            refused.expect_err("a changed source must not resume")
        );
        ensure!(message.contains("changed"), "Unexpected error: {message}");
        Ok(())
    }
    .await;
    std::fs::remove_file(&remote)?;
    result
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn uploads_resume_while_the_source_is_unchanged() -> Result<()> {
    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    let work = tempfile::tempdir()?;
    let source = work.path().join("source.bin");
    std::fs::write(&source, content())?;
    let remote_directory = fixture.directory.join("remote");
    let destination = remote_directory.join(format!("upload-resume-{}.bin", std::process::id()));
    let partial = remote_directory.join(partial_name());
    std::fs::write(&partial, &content()[..OFFSET])?;

    let control = journal().resume_from(recovery(&partial, Some(identity(&source)?)));
    let result = upload_file(
        &sftp,
        &source,
        &SftpString::from(destination.to_string_lossy().as_ref()),
        DestinationPolicy::KeepExisting,
        &control,
    )
    .await;
    let uploaded = std::fs::read(&destination);
    let _ = std::fs::remove_file(&destination);
    let _ = std::fs::remove_file(&partial);
    result?;
    ensure!(uploaded? == content(), "The resumed upload differs");
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn resumed_upload_preserves_destination_until_approved() -> Result<()> {
    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    let work = tempfile::tempdir()?;
    let source = work.path().join("source.bin");
    std::fs::write(&source, content())?;
    let remote_directory = fixture.directory.join("remote");
    let destination = remote_directory.join(format!("replace-resume-{}.bin", std::process::id()));
    let partial = remote_directory.join(partial_name());
    std::fs::write(&partial, &content()[..OFFSET])?;

    let control = journal().resume_from(recovery(&partial, Some(identity(&source)?)));
    std::fs::write(&destination, b"existing")?;
    let conflict = upload_file(
        &sftp,
        &source,
        &SftpString::from(destination.to_string_lossy().as_ref()),
        DestinationPolicy::KeepExisting,
        &control,
    )
    .await
    .unwrap_err();
    ensure!(matches!(
        conflict.downcast_ref(),
        Some(fileclaw_sftp::transfer::TransferIssue::DestinationExists)
    ));
    ensure!(std::fs::read(&destination)? == b"existing");
    ensure!(std::fs::read(&partial)? == content()[..OFFSET]);
    let control = journal().resume_from(recovery(&partial, Some(identity(&source)?)));
    let result = upload_file(
        &sftp,
        &source,
        &SftpString::from(destination.to_string_lossy().as_ref()),
        DestinationPolicy::Replace,
        &control,
    )
    .await;
    let uploaded = std::fs::read(&destination);
    let _ = std::fs::remove_file(&destination);
    let _ = std::fs::remove_file(&partial);
    result?;
    ensure!(uploaded? == content(), "The resumed upload differs");
    Ok(())
}
