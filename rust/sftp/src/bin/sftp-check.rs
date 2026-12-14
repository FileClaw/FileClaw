use std::future::pending;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use fileclaw_sftp::transfer::{
    DestinationPolicy, JournalEvent, TransferControl, TransferIssue, download_file, upload_file,
};
use fileclaw_sftp::{Fixture, list, open_sftp, round_trip};
use russh::Disconnect;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::SftpString;
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;
use uuid::Uuid;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(30), check())
        .await
        .context("Fixture check timed out")?
}

async fn check() -> Result<()> {
    let fixture = Fixture::from_env()?;
    let source = std::env::args_os()
        .nth(1)
        .map_or_else(|| fixture.directory.join("local/upload.txt"), PathBuf::from);

    let ssh = fixture.connect().await?;
    let browser = open_sftp(&ssh).await?;
    let transfer = open_sftp(&ssh).await?;
    ensure!(
        matches!(
            ssh.channel_open_session().await,
            Err(russh::Error::ChannelOpenFailure(_))
        ),
        "Expected the fixture's third session channel to be refused"
    );
    println!("Two SFTP channels opened; a third was refused at MaxSessions 2.");

    let entries = list(&browser).await?;
    ensure!(
        entries
            .iter()
            .any(|entry| entry.name.as_bytes() == b"download.txt"),
        "Fixture listing is missing download.txt"
    );
    for entry in &entries {
        println!(
            "Listed {:?} ({:?}, {:?} bytes)",
            entry.name.as_bytes(),
            entry.kind,
            entry.size
        );
    }
    let bytes = round_trip(&transfer, &source).await?;
    println!("Streamed {bytes} bytes each way and verified an exact match.");
    check_publication(&transfer).await?;
    browser.close().await?;
    transfer.close().await?;
    ssh.disconnect(Disconnect::ByApplication, "Fixture check complete", "en")
        .await?;

    let ssh = fixture.connect().await.context("Reconnecting")?;
    let session = open_sftp(&ssh).await?;
    let (started_tx, started_rx) = oneshot::channel();
    let mut download = session.open("download.txt").await?;
    let task = tokio::spawn(async move {
        let first = download.read_u8().await;
        let _ = started_tx.send(first);
        pending::<()>().await;
        drop(download);
    });
    started_rx
        .await
        .context("Waiting for the first download byte")??;
    task.abort();
    ensure!(
        task.await.is_err_and(|error| error.is_cancelled()),
        "Download task did not cancel"
    );
    session.close().await?;
    ssh.disconnect(Disconnect::ByApplication, "Cancelled fixture read", "en")
        .await?;

    let ssh = fixture
        .connect()
        .await
        .context("Reconnecting after cancellation")?;
    let session = open_sftp(&ssh).await?;
    ensure!(
        !list(&session)
            .await?
            .iter()
            .any(|entry| entry.name.as_bytes().starts_with(b".fileclaw-")),
        "A remote scratch file was left behind"
    );
    session.close().await?;
    ssh.disconnect(Disconnect::ByApplication, "Fixture check complete", "en")
        .await?;
    println!(
        "Cancelled a download after its first byte, reconnected, and verified scratch-file cleanup."
    );
    Ok(())
}

async fn check_publication(sftp: &SftpSession) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let original = b"original destination";
    let payload = vec![0x5a; 512 * 1024];
    let source = temp.path().join("source");
    let destination = temp.path().join("destination");
    std::fs::write(&source, original)?;
    std::fs::write(&destination, original)?;
    let remote = SftpString::from(format!(".fileclaw-{}", Uuid::new_v4()));
    upload_file(
        sftp,
        &source,
        &remote,
        DestinationPolicy::KeepExisting,
        &TransferControl::default(),
    )
    .await?;

    let result: Result<()> = async {
        std::fs::write(&source, &payload)?;
        let control = TransferControl::default();
        let mut progress = control.progress();
        ensure!(control.pause(), "Could not pause the upload");
        let upload = upload_file(sftp, &source, &remote, DestinationPolicy::Replace, &control);
        let cancel = async {
            tokio::task::yield_now().await;
            ensure!(*progress.borrow() == 0, "The paused transfer sent data");
            ensure!(control.resume(), "Could not resume the upload");
            progress.changed().await?;
            ensure!(
                *progress.borrow_and_update() > 0,
                "The upload did not stream"
            );
            ensure!(control.cancel(), "Could not cancel before publication");
            Ok::<_, anyhow::Error>(())
        };
        let (upload, cancel) = tokio::join!(upload, cancel);
        cancel?;
        match upload {
            Err(error) if matches!(error.downcast_ref(), Some(TransferIssue::Cancelled)) => {}
            Err(error) => return Err(error.context("The upload failed during cancellation")),
            Ok(_) => anyhow::bail!("The cancelled upload published its destination"),
        }
        ensure!(
            sftp.read(&remote).await? == original,
            "Cancellation changed the destination"
        );

        let conflict = upload_file(
            sftp,
            &source,
            &remote,
            DestinationPolicy::KeepExisting,
            &TransferControl::default(),
        )
        .await;
        ensure!(
            conflict.is_err(),
            "Upload unexpectedly replaced an existing file"
        );
        ensure!(
            sftp.read(&remote).await? == original,
            "Upload changed an existing destination"
        );

        let failed = upload_file(
            sftp,
            &source,
            &remote,
            DestinationPolicy::Replace,
            &failing_journal(),
        )
        .await;
        check_journal_failure(failed)?;
        ensure!(
            sftp.read(&remote).await? == original,
            "Upload published without a durable journal"
        );

        let replacement = upload_file(
            sftp,
            &source,
            &remote,
            DestinationPolicy::Replace,
            &TransferControl::default(),
        )
        .await;
        let expected = match replacement {
            Ok(bytes) => {
                ensure!(
                    bytes == payload.len() as u64,
                    "Upload replacement was incomplete"
                );
                println!("Replaced the remote destination using POSIX rename.");
                payload.as_slice()
            }
            Err(error)
                if matches!(
                    error.downcast_ref(),
                    Some(TransferIssue::ReplacementUnavailable)
                ) =>
            {
                println!("Preserved the remote destination when POSIX rename was unavailable.");
                original
            }
            Err(error) => return Err(error),
        };
        ensure!(
            sftp.read(&remote).await? == expected,
            "Unexpected remote destination bytes"
        );
        std::fs::write(&destination, b"existing local destination")?;
        let conflict = download_file(
            sftp,
            &remote,
            &destination,
            DestinationPolicy::KeepExisting,
            &TransferControl::default(),
        )
        .await;
        ensure!(
            conflict.is_err(),
            "Download unexpectedly replaced an existing file"
        );
        ensure!(
            std::fs::read(&destination)? == b"existing local destination",
            "Download changed an existing destination"
        );
        let failed = download_file(
            sftp,
            &remote,
            &destination,
            DestinationPolicy::Replace,
            &failing_journal(),
        )
        .await;
        check_journal_failure(failed)?;
        ensure!(
            std::fs::read(&destination)? == b"existing local destination",
            "Download published without a durable journal"
        );
        let bytes = download_file(
            sftp,
            &remote,
            &destination,
            DestinationPolicy::Replace,
            &TransferControl::default(),
        )
        .await?;
        ensure!(
            bytes == expected.len() as u64,
            "Download replacement was incomplete"
        );
        ensure!(
            std::fs::read(&destination)? == expected,
            "Unexpected local destination bytes"
        );
        ensure!(
            std::fs::read_dir(temp.path())?.count() == 2,
            "A local partial was left behind"
        );
        Ok(())
    }
    .await;
    let cleanup = sftp
        .remove_file(&remote)
        .await
        .context("Removing the publication test file");
    match (result, cleanup) {
        (Ok(()), Ok(())) => {
            println!("Verified pause, resume, cancellation, and existing destination handling.");
            println!("Preserved both destinations when the publication journal failed.");
            Ok(())
        }
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(cleanup_error)) => Err(error.context(cleanup_error)),
    }
}

fn failing_journal() -> TransferControl {
    TransferControl::with_journal(|event| match event {
        JournalEvent::PartialPlanned(_) | JournalEvent::Checkpoint(_) => Ok(()),
        JournalEvent::Publishing => Err(std::io::Error::other("Injected journal failure").into()),
    })
}

fn check_journal_failure(result: Result<u64>) -> Result<()> {
    match result {
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|cause| cause.to_string() == "Injected journal failure") =>
        {
            Ok(())
        }
        Err(error) => Err(error.context("Expected the publication journal to fail")),
        Ok(_) => anyhow::bail!("Published a transfer after its journal failed"),
    }
}
