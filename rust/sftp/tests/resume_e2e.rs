//! Resuming interrupted transfers against a real OpenSSH server. Start one with
//! `bash tools/sftp-fixture.sh`, then run with the printed values:
//!   SFTP_FIXTURE_DIR=… SFTP_FIXTURE_PORT=… SFTP_FIXTURE_USER=… \
//!     cargo test -p fileclaw-sftp --test resume_e2e -- --ignored --test-threads 1

use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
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
        ranges: None,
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

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn segmented_download_resumes_holes_and_rejects_tampering() -> Result<()> {
    use fileclaw_sftp::transfer::{DownloadOptions, JournalEvent, TransferPaths, TransferRequest};
    use std::{
        os::unix::fs::FileExt,
        sync::{Arc, Mutex},
    };

    let fixture = Fixture::from_env()?;
    let session = fixture.browser().await?;
    let dir = tempfile::tempdir()?;
    let destination = dir.path().join("result");
    let remote = fixture.directory.join("remote/ranges");
    let bytes: Vec<_> = (0..7 * OFFSET + 311).map(|i| (i % 251) as u8).collect();
    std::fs::write(&remote, &bytes)?;
    let paths = TransferPaths::Download {
        local: destination.clone(),
        remote: "ranges".into(),
    };
    let options = DownloadOptions {
        workers: 3,
        range_mib: 1,
        threshold_mib: 1,
        ..Default::default()
    };
    let saved = Arc::new(Mutex::new(Vec::new()));
    let checkpoints = saved.clone();
    let control = TransferControl::with_journal(move |event| {
        if let JournalEvent::Checkpoint(record) = event {
            let mut list = checkpoints.lock().unwrap();
            ensure!(list.len() < 3, "injected interruption");
            list.push(record);
        }
        Ok(())
    })
    .with_download_workers(session.clone(), options)
    .with_preallocation(true);
    let transfer = |control| {
        session.transfer(
            &paths,
            TransferRequest::File,
            DestinationPolicy::KeepExisting,
            control,
        )
    };
    let err = transfer(&control)
        .await
        .err()
        .expect("expected interruption");
    ensure!(
        format!("{err:#}").contains("injected interruption"),
        "{err:#}"
    );
    assert!(!destination.exists());
    let mut record = saved.lock().unwrap().pop().unwrap();
    let map = record.ranges.as_mut().expect("expected range checkpoint");
    // Simulate loss of an earlier checkpoint while a later range survives.
    let first = map.completed.pop_first().unwrap().0;
    record.offset -= OFFSET as u64;
    let retained = *map.completed.keys().next().unwrap();
    let partial = PathBuf::from(std::ffi::OsStr::from_bytes(&record.partial));
    let disk = std::fs::OpenOptions::new().write(true).open(&partial)?;
    disk.write_all_at(&[255], first)?;
    disk.write_all_at(&[255], retained)?;
    let resume = || {
        journal()
            .with_download_workers(
                session.clone(),
                DownloadOptions {
                    workers: 1,
                    ..options
                },
            )
            .resume_from(record.clone())
            .with_download_verification(true)
    };
    let c = resume();
    let error = transfer(&c).await.err().expect("expected rejection");
    ensure!(format!("{error:#}").contains("Saved range"), "{error:#}");
    assert!(!destination.exists());
    disk.write_all_at(&[bytes[retained as usize]], retained)?;
    let c = resume();
    transfer(&c).await?;
    assert_eq!(*c.progress().borrow(), bytes.len() as u64);
    assert!(std::fs::read(destination)? == bytes);
    assert!(!partial.exists());
    session.disconnect().await;
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn segmented_pause_drains_then_cancel_leaves_destination_intact() -> Result<()> {
    use fileclaw_sftp::{
        throttle::Throttle,
        transfer::{DownloadOptions, TransferPaths, TransferRequest},
    };
    use std::sync::Arc;
    let fixture = Fixture::from_env()?;
    let session = fixture.browser().await?;
    let temp = tempfile::tempdir()?;
    let local = temp.path().join("result");
    std::fs::write(&local, b"existing")?;
    std::fs::write(fixture.directory.join("remote/paused"), content())?;
    let paths = TransferPaths::Download {
        local: local.clone(),
        remote: "paused".into(),
    };
    let throttle = Arc::new(Throttle::default());
    throttle.set(1024 * 1024, Duration::from_secs(1));
    let control = journal().with_throttle(throttle).with_download_workers(
        session.clone(),
        DownloadOptions {
            workers: 2,
            threshold_mib: 1,
            range_mib: 1,
            ..Default::default()
        },
    );
    let mut progress = control.progress();
    let action = async {
        progress.changed().await?;
        ensure!(control.pause());
        while !control.is_paused() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let paused = *progress.borrow();
        tokio::time::sleep(Duration::from_millis(60)).await;
        ensure!(*progress.borrow() == paused && paused < SIZE as u64);
        ensure!(control.resume());
        ensure!(control.cancel());
        Ok::<_, anyhow::Error>(())
    };
    let transfer = session.transfer(
        &paths,
        TransferRequest::File,
        DestinationPolicy::Replace,
        &control,
    );
    let (result, actions) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(transfer, action)
    })
    .await?;
    actions?;
    assert!(result.is_err());
    assert_eq!(std::fs::read(&local)?, b"existing");
    assert_eq!(std::fs::read_dir(temp.path())?.count(), 1);
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn parallel_upload_recovers_high_range_into_a_new_remote_file() -> Result<()> {
    use fileclaw_sftp::transfer::{JournalEvent, ParallelOptions, TransferPaths, TransferRequest};
    use std::{
        os::unix::fs::FileExt,
        sync::{Arc, Mutex},
    };
    let fixture = Fixture::from_env()?;
    let session = fixture.browser().await?;
    let temp = tempfile::tempdir()?;
    let local = temp.path().join("input");
    let remote = fixture
        .directory
        .join("remote")
        .canonicalize()?
        .join("parallel-upload");
    let bytes: Vec<_> = (0..7 * OFFSET + 311).map(|i| (i % 251) as u8).collect();
    std::fs::write(&local, &bytes)?;
    let paths = TransferPaths::Upload {
        local,
        remote: remote.as_os_str().as_bytes().into(),
    };
    let options = ParallelOptions {
        workers: 3,
        range_mib: 1,
        threshold_mib: 1,
        ..Default::default()
    };
    let records = Arc::new(Mutex::new(Vec::new()));
    let list = records.clone();
    let control = TransferControl::with_journal(move |event| {
        if let JournalEvent::Checkpoint(record) = event {
            let mut list = list.lock().unwrap();
            ensure!(list.len() < 3, "injected interruption");
            list.push(record);
        }
        Ok(())
    })
    .with_upload_workers(session.clone(), options, Arc::default());
    let transfer = |control| {
        session.transfer(
            &paths,
            TransferRequest::File,
            DestinationPolicy::KeepExisting,
            control,
        )
    };
    let error = transfer(&control)
        .await
        .err()
        .context("missing interruption")?;
    ensure!(
        format!("{error:#}").contains("injected interruption"),
        "{error:#}"
    );
    assert!(!remote.exists());
    let mut record = records.lock().unwrap().pop().unwrap();
    let map = record.ranges.as_mut().expect("expected segmented upload");
    let high = *map.completed.keys().last().unwrap();
    assert!(high > 0);
    map.completed.retain(|start, _| *start == high);
    record.offset = map.length.min(record.size - high);
    let partial = PathBuf::from(std::ffi::OsStr::from_bytes(&record.partial));
    let old = std::fs::OpenOptions::new().write(true).open(&partial)?;
    old.write_all_at(&[255], 0)?;
    old.write_all_at(&[255], high)?;
    let completed = Arc::new(Mutex::new(Vec::new()));
    let planned = Arc::new(Mutex::new(Vec::new()));
    let resume = || {
        let list = completed.clone();
        let paths = planned.clone();
        TransferControl::with_journal(move |event| {
            match event {
                JournalEvent::PartialPlanned(path) => paths.lock().unwrap().push(path),
                JournalEvent::Checkpoint(record) => list.lock().unwrap().push(record),
                JournalEvent::Publishing => {}
            }
            Ok(())
        })
        .with_upload_workers(session.clone(), options, Arc::default())
        .resume_from(record.clone())
    };
    let c = resume();
    let error = transfer(&c)
        .await
        .err()
        .context("tampered partial accepted")?;
    ensure!(format!("{error:#}").contains("Saved range"), "{error:#}");
    assert!(!remote.exists());
    old.write_all_at(&[bytes[high as usize]], high)?;
    let c = resume();
    transfer(&c).await?;
    assert_eq!(*c.progress().borrow(), bytes.len() as u64);
    assert!(!partial.exists());
    // Simulate a delayed old write after publication.
    old.write_all_at(&[255], high)?;
    assert!(std::fs::read(&remote)? == bytes);
    let list = completed.lock().unwrap();
    let last = list.last().unwrap();
    let attempts = planned.lock().unwrap();
    assert_eq!(attempts.last(), Some(&last.partial));
    for path in attempts.iter() {
        assert_ne!(path, &record.partial);
        assert!(!Path::new(std::ffi::OsStr::from_bytes(path)).exists());
    }
    if std::env::var("SFTP_TEST_MODE").as_deref() == Ok("--without-copy-data") {
        assert_eq!(attempts.len(), 2);
        assert_ne!(attempts[0], attempts[1]);
        assert!(last.ranges.is_none());
    } else {
        assert_eq!(attempts.len(), 1);
        assert_eq!(last.offset, bytes.len() as u64);
        assert!(last.ranges.is_some());
        assert_eq!(
            list.len(),
            7,
            "the saved span should be copied, not reuploaded"
        );
    }
    Ok(())
}

/// Ends every connection to the server at once. The server goes on accepting new ones.
fn cut_connections(fixture: &Fixture) -> Result<()> {
    fn children(process: &str) -> Vec<String> {
        std::fs::read_to_string(format!("/proc/{process}/task/{process}/children"))
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }
    let server = std::fs::read_to_string(fixture.directory.join("sshd.pid"))?;
    let mut ended = children(server.trim());
    ensure!(!ended.is_empty(), "nothing is connected");
    let mut next = 0;
    while let Some(process) = ended.get(next) {
        let below = children(process);
        ended.extend(below);
        next += 1;
    }
    std::process::Command::new("kill")
        .arg("-KILL")
        .args(ended)
        .status()?;
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn parallel_upload_keeps_its_file_when_the_connection_is_cut() -> Result<()> {
    use fileclaw_sftp::{
        throttle::Throttle,
        transfer::{JournalEvent, ParallelOptions, TransferIssue, TransferPaths, TransferRequest},
    };
    use std::sync::{Arc, Mutex};
    let fixture = Fixture::from_env()?;
    let session = fixture.browser().await?;
    let temp = tempfile::tempdir()?;
    let local = temp.path().join("input");
    let dir = tempfile::tempdir_in(fixture.directory.join("remote").canonicalize()?)?;
    let remote = dir.path().join("cut-upload");
    std::fs::write(&local, content().repeat(2))?;
    let paths = TransferPaths::Upload {
        local: local.clone(),
        remote: remote.as_os_str().as_bytes().into(),
    };
    let planned = Arc::new(Mutex::new(Vec::new()));
    let saved = Arc::new(Mutex::new(None));
    let (plans, checkpoints) = (planned.clone(), saved.clone());
    let options = ParallelOptions {
        workers: 2,
        range_mib: 1,
        threshold_mib: 1,
        ..Default::default()
    };
    let throttle = Arc::new(Throttle::default());
    throttle.set(2 * 1024 * 1024, Duration::from_millis(100));
    let control = TransferControl::with_journal(move |event| {
        match event {
            JournalEvent::PartialPlanned(path) => plans.lock().unwrap().push(path),
            JournalEvent::Checkpoint(record) => *checkpoints.lock().unwrap() = Some(record),
            JournalEvent::Publishing => {}
        }
        Ok(())
    })
    .with_throttle(throttle)
    .with_upload_workers(session.clone(), options, Arc::default());
    let cut = async {
        while saved.lock().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        cut_connections(&fixture)
    };
    let policy = DestinationPolicy::KeepExisting;
    let transfer = session.transfer(&paths, TransferRequest::File, policy, &control);
    let (result, cut) = tokio::join!(transfer, cut);
    cut?;
    let error = result.err().context("The upload finished regardless")?;
    ensure!(
        matches!(
            error.downcast_ref(),
            Some(TransferIssue::ConnectionInterrupted)
        ),
        "{error:#}"
    );
    let record = saved.lock().unwrap().take().unwrap();
    ensure!(record.ranges.is_some(), "it was not a parallel upload");
    // Nothing else was begun, so the file with the checkpoint is the only one.
    assert_eq!(
        planned.lock().unwrap().as_slice(),
        std::slice::from_ref(&record.partial)
    );
    let partial = PathBuf::from(std::ffi::OsStr::from_bytes(&record.partial));
    assert!(partial.exists());

    let session = fixture.browser().await?;
    let control = TransferControl::with_journal(|_| Ok(()))
        .resume_from(record.clone())
        .with_upload_workers(session.clone(), options, Arc::default());
    session
        .transfer(&paths, TransferRequest::File, policy, &control)
        .await?;
    assert!(std::fs::read(&remote)? == std::fs::read(&local)?);
    assert!(!partial.exists());

    // Only names of incomplete files are ever removed, and none has to be there.
    session.remove_partial(&paths, &record.partial).await?;
    let other = remote.as_os_str().as_bytes();
    assert!(session.remove_partial(&paths, other).await.is_err());
    std::fs::write(&partial, b"left behind")?;
    session.remove_partial(&paths, &record.partial).await?;
    assert!(!partial.exists() && remote.exists());
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn parallel_upload_compatibility_and_safe_overwrite() -> Result<()> {
    use fileclaw_sftp::transfer::{
        JournalEvent, ParallelOptions, TransferIssue, TransferPaths, TransferRequest,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let mode = std::env::var("SFTP_TEST_MODE").unwrap_or_default();
    let fixture = Fixture::from_env()?;
    let session = fixture.browser().await?;
    let temp = tempfile::tempdir()?;
    let local = temp.path().join("input");
    let remote = fixture
        .directory
        .join("remote")
        .canonicalize()?
        .join("overwrite-upload");
    let data = content();
    std::fs::write(&local, &data)?;
    std::fs::write(&remote, b"existing")?;
    let paths = TransferPaths::Upload {
        local,
        remote: remote.as_os_str().as_bytes().into(),
    };
    let seen = Arc::new(AtomicBool::new(false));
    let observed = seen.clone();
    let control = TransferControl::with_journal(move |event| {
        if let JournalEvent::Checkpoint(r) = event {
            observed.store(r.ranges.is_some(), Ordering::Relaxed);
        }
        Ok(())
    })
    .with_upload_workers(
        session.clone(),
        ParallelOptions {
            workers: 2,
            range_mib: 1,
            threshold_mib: 1,
            ..Default::default()
        },
        Arc::default(),
    );
    let result = session
        .transfer(
            &paths,
            TransferRequest::File,
            DestinationPolicy::Replace,
            &control,
        )
        .await;
    if mode == "--without-extensions" {
        let error = result.err().context("unexpected replacement")?;
        assert!(
            matches!(
                error.downcast_ref(),
                Some(TransferIssue::ReplacementUnavailable)
            ),
            "{error:#}"
        );
        assert_eq!(std::fs::read(&remote)?, b"existing");
    } else {
        result?;
        assert!(std::fs::read(&remote)? == data);
    }
    assert_eq!(seen.load(Ordering::Relaxed), mode != "--without-readback");
    assert!(
        !std::fs::read_dir(remote.parent().unwrap())?
            .flatten()
            .any(|e| e.path().extension().is_some_and(|ext| ext == "probe"))
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn paused_parallel_upload_cancels_without_touching_destination() -> Result<()> {
    use fileclaw_sftp::{
        throttle::Throttle,
        transfer::{ParallelOptions, TransferPaths, TransferRequest},
    };
    use std::sync::Arc;
    let fixture = Fixture::from_env()?;
    let session = fixture.browser().await?;
    let temp = tempfile::tempdir()?;
    let local = temp.path().join("input");
    let dir = tempfile::tempdir_in(fixture.directory.join("remote"))?;
    let remote = dir.path().join("paused-upload");
    std::fs::write(&local, content())?;
    std::fs::write(&remote, b"existing")?;
    let paths = TransferPaths::Upload {
        local,
        remote: remote.as_os_str().as_bytes().into(),
    };
    let throttle = Arc::new(Throttle::default());
    throttle.set(1024 * 1024, Duration::from_secs(1));
    let control = journal().with_throttle(throttle).with_upload_workers(
        session.clone(),
        ParallelOptions {
            workers: 2,
            range_mib: 1,
            threshold_mib: 1,
            ..Default::default()
        },
        Arc::default(),
    );
    let mut progress = control.progress();
    let action = async {
        progress.changed().await?;
        ensure!(control.pause());
        while !control.is_paused() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let paused = *progress.borrow();
        tokio::time::sleep(Duration::from_millis(60)).await;
        ensure!(*progress.borrow() == paused && paused < SIZE as u64);
        ensure!(control.cancel());
        Ok::<_, anyhow::Error>(())
    };
    let transfer = session.transfer(
        &paths,
        TransferRequest::File,
        DestinationPolicy::Replace,
        &control,
    );
    let (result, actions) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(transfer, action)
    })
    .await?;
    actions?;
    assert!(result.is_err());
    assert_eq!(std::fs::read(&remote)?, b"existing");
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn parallel_upload_never_replaces_destination_with_corrupted_data() -> Result<()> {
    use fileclaw_sftp::transfer::{JournalEvent, ParallelOptions, TransferPaths, TransferRequest};
    use std::{
        os::unix::fs::FileExt,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    let fixture = Fixture::from_env()?;
    let session = fixture.browser().await?;
    let temp = tempfile::tempdir()?;
    let local = temp.path().join("input");
    let remote_dir = tempfile::tempdir_in(fixture.directory.join("remote"))?;
    let remote = remote_dir.path().join("published");
    let paths = TransferPaths::Upload {
        local: local.clone(),
        remote: remote.as_os_str().as_bytes().into(),
    };
    std::fs::write(&remote, b"prior contents")?;

    for corrupt_source in [false, true] {
        std::fs::write(&local, content())?;
        let source = local.clone();
        let changed = Arc::new(AtomicBool::new(false));
        let injected = changed.clone();
        let control = TransferControl::with_journal(move |event| {
            if let JournalEvent::Checkpoint(r) = event
                && r.ranges.is_some()
                && r.offset == r.size
            {
                let staged = Path::new(std::ffi::OsStr::from_bytes(&r.partial));
                let target = if corrupt_source {
                    source.as_path()
                } else {
                    staged
                };
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(target)?
                    .write_all_at(&[255], 0)?;
                injected.store(true, Ordering::Relaxed);
            }
            Ok(())
        })
        .with_upload_workers(
            session.clone(),
            ParallelOptions {
                workers: 3,
                threshold_mib: 1,
                range_mib: 1,
                ..Default::default()
            },
            Arc::default(),
        );
        let result = session
            .transfer(
                &paths,
                TransferRequest::File,
                DestinationPolicy::Replace,
                &control,
            )
            .await;
        assert!(changed.load(Ordering::Relaxed));
        assert!(result.is_err());
        assert!(!control.is_publishing());
        assert_eq!(std::fs::read(&remote)?, b"prior contents");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn site_disable_keeps_one_connection_in_both_directions() -> Result<()> {
    use fileclaw_sftp::transfer::{JournalEvent, ParallelOptions, TransferPaths, TransferRequest};
    use std::sync::Arc;
    let fixture = Fixture::from_env()?;
    let session = fixture.browser().await?;
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("input");
    let bytes = content();
    std::fs::write(&input, &bytes)?;
    {
        let options = ParallelOptions {
            workers: 4,
            site_limit: 1,
            range_mib: 1,
            threshold_mib: 1,
            ..Default::default()
        };
        let remote = format!("disabled-{}", Uuid::new_v4());
        let local = dir.path().join(&remote);
        for paths in [
            TransferPaths::Upload {
                local: input.clone(),
                remote: remote.as_str().into(),
            },
            TransferPaths::Download {
                local: local.clone(),
                remote: remote.as_str().into(),
            },
        ] {
            let control = TransferControl::with_journal(|event| {
                if let JournalEvent::Checkpoint(r) = event {
                    ensure!(r.ranges.is_none(), "unexpected segmented checkpoint");
                }
                Ok(())
            });
            let control = match paths {
                TransferPaths::Upload { .. } => {
                    control.with_upload_workers(session.clone(), options, Arc::default())
                }
                TransferPaths::Download { .. } => {
                    control.with_download_workers(session.clone(), options)
                }
            };
            session
                .transfer(
                    &paths,
                    TransferRequest::File,
                    DestinationPolicy::KeepExisting,
                    &control,
                )
                .await?;
            let (count, reason) = control.connection_details().borrow().clone();
            assert_eq!(count, 1);
            assert_eq!(reason, "Site limit");
        }
        assert_eq!(std::fs::read(local)?, bytes);
        std::fs::remove_file(fixture.directory.join("remote").join(remote))?;
    }
    session.disconnect().await;
    Ok(())
}
