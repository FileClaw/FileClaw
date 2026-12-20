//! Speed limits and preallocation against a real OpenSSH server. Start one with
//! `bash tools/sftp-fixture.sh`, then run with the printed values:
//!   SFTP_FIXTURE_DIR=… SFTP_FIXTURE_PORT=… SFTP_FIXTURE_USER=… \
//!     cargo test -p fileclaw-sftp --test transfer_options_e2e -- --ignored --test-threads 1

use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use fileclaw_sftp::throttle::Throttle;
use fileclaw_sftp::transfer::{DestinationPolicy, TransferControl, download_file, upload_file};
use fileclaw_sftp::{Fixture, open_sftp};
use russh_sftp::protocol::SftpString;

const SIZE: usize = 3 * 1024 * 1024;
const RATE: u64 = 1024 * 1024;

fn content() -> Vec<u8> {
    (0..SIZE).map(|i| (i * 31 % 251) as u8).collect()
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn speed_limits_hold_in_both_directions() -> Result<()> {
    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    let work = tempfile::tempdir()?;
    let source = work.path().join("source.bin");
    std::fs::write(&source, content())?;
    let remote = SftpString::from(format!("speed-{}.bin", std::process::id()).as_str());

    let throttle = Arc::new(Throttle::default());
    throttle.set(RATE, Duration::from_secs(1));
    let start = Instant::now();
    let control = TransferControl::default().with_throttle(throttle.clone());
    upload_file(
        &sftp,
        &source,
        &remote,
        DestinationPolicy::KeepExisting,
        &control,
    )
    .await?;
    let upload = start.elapsed().as_secs_f64();

    // Each direction has its own limit in the app, so the download gets a fresh burst.
    let download_throttle = Arc::new(Throttle::default());
    download_throttle.set(RATE, Duration::from_secs(1));
    let destination = work.path().join("downloaded.bin");
    let start = Instant::now();
    let control = TransferControl::default().with_throttle(download_throttle);
    download_file(
        &sftp,
        &remote,
        &destination,
        DestinationPolicy::KeepExisting,
        &control,
    )
    .await?;
    let download = start.elapsed().as_secs_f64();
    sftp.remove_file(String::from_utf8_lossy(remote.as_bytes()).into_owned())
        .await?;
    ensure!(
        std::fs::read(&destination)? == content(),
        "The downloaded bytes differ"
    );

    // 3 MiB at 1 MiB/s with one second of burst takes about two seconds each way.
    println!("upload {upload:.2} s, download {download:.2} s");
    ensure!((1.8..2.8).contains(&upload), "Upload took {upload:.2} s");
    ensure!(
        (1.8..2.8).contains(&download),
        "Download took {download:.2} s"
    );

    // Without a limit the same transfer is much faster.
    throttle.set(0, Duration::from_secs(1));
    let start = Instant::now();
    let again = work.path().join("again.bin");
    let control = TransferControl::default().with_throttle(throttle.clone());
    upload_file(
        &sftp,
        &source,
        &remote,
        DestinationPolicy::KeepExisting,
        &control,
    )
    .await?;
    let control = TransferControl::default().with_throttle(throttle);
    download_file(
        &sftp,
        &remote,
        &again,
        DestinationPolicy::KeepExisting,
        &control,
    )
    .await?;
    sftp.remove_file(String::from_utf8_lossy(remote.as_bytes()).into_owned())
        .await?;
    let unlimited = start.elapsed().as_secs_f64();
    println!("unlimited round trip {unlimited:.2} s");
    ensure!(
        unlimited < 1.5,
        "Unlimited round trip took {unlimited:.2} s"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn preallocation_reserves_the_full_size_up_front() -> Result<()> {
    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    let work = tempfile::tempdir()?;
    let source = work.path().join("source.bin");
    std::fs::write(&source, content())?;
    let remote = SftpString::from(format!("prealloc-{}.bin", std::process::id()).as_str());
    upload_file(
        &sftp,
        &source,
        &remote,
        DestinationPolicy::KeepExisting,
        &TransferControl::default(),
    )
    .await?;

    for preallocate in [true, false] {
        let folder = tempfile::tempdir_in(work.path())?;
        let destination = folder.path().join("downloaded.bin");
        // Slow the download so the partial can be inspected halfway.
        let throttle = Arc::new(Throttle::default());
        throttle.set(RATE, Duration::from_secs(1));
        let control = TransferControl::default()
            .with_throttle(throttle)
            .with_preallocation(preallocate);
        let download = download_file(
            &sftp,
            &remote,
            &destination,
            DestinationPolicy::KeepExisting,
            &control,
        );
        tokio::pin!(download);
        let inspect = async {
            tokio::time::sleep(Duration::from_millis(1300)).await;
            let partial = std::fs::read_dir(folder.path())?
                .filter_map(Result::ok)
                .find(|entry| entry.file_name().to_string_lossy().ends_with(".part"))
                .context("No partial file during the download")?;
            let metadata = partial.metadata()?;
            Ok::<_, anyhow::Error>((metadata.len(), metadata.blocks() * 512))
        };
        let (length, allocated) = tokio::select! {
            result = &mut download => { result?; anyhow::bail!("The download finished too quickly") }
            sizes = inspect => sizes?,
        };
        download.await?;
        println!("preallocate={preallocate}: partial length {length}, allocated {allocated}");
        ensure!(
            length < SIZE as u64,
            "The partial already had its full length"
        );
        if preallocate {
            ensure!(
                allocated >= SIZE as u64,
                "Only {allocated} bytes were reserved"
            );
        } else {
            ensure!(
                allocated < SIZE as u64,
                "{allocated} bytes were reserved without preallocation"
            );
        }
        ensure!(
            std::fs::read(&destination)? == content(),
            "The downloaded bytes differ"
        );
    }
    sftp.remove_file(String::from_utf8_lossy(remote.as_bytes()).into_owned())
        .await?;
    Ok(())
}

/// Plans a folder download and returns the planned local file names, sorted.
async fn planned_names(
    session: &fileclaw_sftp::browser::BrowserSession,
    remote: &SftpString,
    local: std::path::PathBuf,
) -> Result<Vec<String>> {
    use fileclaw_sftp::transfer::{TransferPaths, TransferRequest, TransferResult};
    let paths = TransferPaths::Download {
        remote: remote.clone(),
        local,
    };
    let control = TransferControl::default().with_replacement('_');
    let result = session
        .transfer(
            &paths,
            TransferRequest::ScanTree,
            DestinationPolicy::KeepExisting,
            &control,
        )
        .await?;
    let TransferResult::Expanded(plan) = result else {
        anyhow::bail!("The scan did not return a plan");
    };
    ensure!(
        control.discovered() == 3,
        "progress must include every scanned entry"
    );
    let mut names = plan
        .entries
        .iter()
        .filter_map(|entry| match &entry.paths {
            TransferPaths::Download { local, .. } => {
                Some(local.file_name()?.to_string_lossy().into_owned())
            }
            TransferPaths::Upload { .. } => None,
        })
        .collect::<Vec<_>>();
    names.sort();
    Ok(names)
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn folder_downloads_rename_for_windows_filesystems() -> Result<()> {
    // A FAT filesystem is needed only for the mount check; the scan writes nothing locally.
    let fat = std::path::Path::new("/boot");
    let fixture_dir = std::path::PathBuf::from(std::env::var("SFTP_FIXTURE_DIR")?);
    let folder = format!("names-{}", std::process::id());
    let source = fixture_dir.join("remote").join(&folder);
    std::fs::create_dir(&source)?;
    for name in ["report: 2026?.txt", "plain.txt", "ends with dot."] {
        std::fs::write(source.join(name), b"x")?;
    }

    let session = browser_session(&fixture_dir, &std::env::var("SFTP_FIXTURE_PORT")?).await?;
    let remote = SftpString::from(source.to_string_lossy().as_ref());
    let windows = if fileclaw_sftp::local_names::uses_windows_rules(fat) {
        Some(
            planned_names(
                &session,
                &remote,
                fat.join("fileclaw-missing").join(&folder),
            )
            .await?,
        )
    } else {
        None
    };
    let linux = planned_names(&session, &remote, tempfile::tempdir()?.path().join(&folder)).await;
    std::fs::remove_dir_all(&source)?;
    session.disconnect().await;
    let linux = linux?;
    if let Some(windows) = windows {
        ensure!(
            windows == ["ends with dot_", "plain.txt", "report_ 2026_.txt"],
            "FAT names: {windows:?}"
        );
    }
    ensure!(
        linux == ["ends with dot.", "plain.txt", "report: 2026?.txt"],
        "Linux names: {linux:?}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn replacement_preserves_mode_and_rechecks_conflict() -> anyhow::Result<()> {
    use fileclaw_sftp::transfer::{
        DestinationPolicy, TransferControl, TransferIssue, TransferPaths, download_file,
        upload_file,
    };
    use std::os::unix::fs::PermissionsExt;
    let fixture = fileclaw_sftp::Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = fileclaw_sftp::open_sftp(&ssh).await?;
    let work = tempfile::tempdir_in(fixture.directory.join("remote"))?;
    let target = work.path().join("target");
    let local = work.path().join("source");
    std::fs::write(&local, "new content")?;
    std::fs::write(&target, "old")?;
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))?;
    let remote = fileclaw_sftp::browser::RemotePath::from(target.to_str().unwrap());
    let paths = TransferPaths::Upload {
        local: local.clone(),
        remote: remote.clone(),
    };
    let (source, old) = paths.stamps(&sftp).await;
    std::fs::write(&target, "changed")?;
    let guard = DestinationPolicy::IfUnchanged {
        source,
        target: old,
    };
    let err = upload_file(&sftp, &local, &remote, guard, &TransferControl::default())
        .await
        .unwrap_err();
    assert!(matches!(
        err.downcast_ref(),
        Some(TransferIssue::DestinationExists)
    ));
    assert_eq!(std::fs::read(&target)?, b"changed");
    upload_file(
        &sftp,
        &local,
        &remote,
        DestinationPolicy::Replace,
        &TransferControl::default(),
    )
    .await?;
    assert_eq!(
        std::fs::metadata(&target)?.permissions().mode() & 0o777,
        0o755
    );
    let (old, source) = paths.stamps(&sftp).await;
    std::fs::write(&local, "another change")?;
    let guard = DestinationPolicy::IfUnchanged {
        source,
        target: old,
    };
    let err = download_file(&sftp, &remote, &local, guard, &TransferControl::default())
        .await
        .unwrap_err();
    assert!(matches!(
        err.downcast_ref(),
        Some(TransferIssue::DestinationExists)
    ));
    assert_eq!(std::fs::read(&local)?, b"another change");
    Ok(())
}

async fn browser_session(
    fixture_dir: &std::path::Path,
    port: &str,
) -> Result<fileclaw_sftp::browser::BrowserSession> {
    use fileclaw_sftp::browser::{
        Authentication, BrowserSession, DialOptions, Endpoint, KeyPreferences, Prompt,
        TrustDecision,
    };
    let endpoint = Endpoint::parse("127.0.0.1", &std::env::var("SFTP_FIXTURE_USER")?, port)?;
    let trust = tempfile::tempdir()?;
    let (prompts, mut answers) = tokio::sync::mpsc::unbounded_channel();
    let connection = BrowserSession::connect_with_keys(
        endpoint,
        Authentication::KeyFile(fixture_dir.join("client_key")),
        trust.path().to_owned(),
        prompts,
        DialOptions::default(),
        KeyPreferences::default(),
    );
    tokio::pin!(connection);
    let session = loop {
        tokio::select! {
            result = &mut connection => break result?,
            Some(prompt) = answers.recv() => {
                if let Prompt::HostKey { answer, .. } = prompt {
                    let _ = answer.send(TrustDecision::Once);
                }
            }
        }
    };
    Ok(session)
}

/// Exercise repeated directory checks on a real link and a delayed loopback connection.
/// Timings are diagnostic only. The assertions cover data integrity and path revalidation.
#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn recursive_transfer_costs() -> Result<()> {
    use fileclaw_sftp::transfer::{TransferPaths, TransferRequest, TransferResult};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    let fixture = Fixture::from_env()?;
    let port = std::env::var("SFTP_FIXTURE_PORT")?;
    let remote = tempfile::tempdir_in(fixture.directory.join("remote"))?;
    let deep = remote.path().join("a/b/c/d");
    std::fs::create_dir_all(&deep)?;
    for i in 0..4 {
        std::fs::write(deep.join(i.to_string()), b"small file")?;
    }
    for delay in [0, 10] {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let target = format!("127.0.0.1:{port}");
        let relay = tokio::spawn(async move {
            let (client, _) = listener.accept().await?;
            let server = TcpStream::connect(target).await?;
            let (mut input, mut output) = client.into_split();
            let (mut rx, mut tx) = server.into_split();
            let responses = async {
                let mut bytes = [0; 65536];
                loop {
                    let read = rx.read(&mut bytes).await?;
                    if read == 0 {
                        return Ok::<_, std::io::Error>(());
                    }
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }
                    output.write_all(&bytes[..read]).await?;
                }
            };
            tokio::select! {r=tokio::io::copy(&mut input,&mut tx)=>r.map(|_|()),r=responses=>r}
        });
        let session = browser_session(&fixture.directory, &address.port().to_string()).await?;
        let work = tempfile::tempdir()?;
        let root = TransferPaths::Download {
            remote: SftpString::from(remote.path().to_string_lossy().as_ref()),
            local: work.path().join("output"),
        };
        let start = Instant::now();
        let TransferResult::Expanded(plan) = session
            .transfer(
                &root,
                TransferRequest::ScanTree,
                DestinationPolicy::KeepExisting,
                &TransferControl::default(),
            )
            .await?
        else {
            anyhow::bail!("missing scan")
        };
        ensure!(plan.entries.len() == 4);
        let scan = start.elapsed();
        let start = Instant::now();
        for member in &plan.entries {
            session
                .transfer(
                    &member.paths,
                    TransferRequest::TreeMember {
                        root: &root,
                        directory: false,
                    },
                    DestinationPolicy::KeepExisting,
                    &TransferControl::default(),
                )
                .await?;
            let TransferPaths::Download { local, .. } = &member.paths else {
                unreachable!()
            };
            ensure!(std::fs::read(local)? == b"small file");
        }
        println!(
            "delay={delay}ms scan={scan:?} four deep downloads={:?}",
            start.elapsed()
        );
        // A changed ancestor must still be rejected after a successful scan.
        std::fs::rename(&deep, deep.with_file_name("moved"))?;
        std::os::unix::fs::symlink("moved", &deep)?;
        let retry = session
            .transfer(
                &plan.entries[0].paths,
                TransferRequest::TreeMember {
                    root: &root,
                    directory: false,
                },
                DestinationPolicy::Replace,
                &TransferControl::default(),
            )
            .await;
        ensure!(
            retry
                .err()
                .is_some_and(|e| format!("{e:#}").contains("symbolic links"))
        );
        std::fs::remove_file(&deep)?;
        std::fs::rename(deep.with_file_name("moved"), &deep)?;
        session.disconnect().await;
        relay.abort();
    }
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn journal_sync_costs() -> Result<()> {
    use fileclaw_sftp::transfer::JournalEvent;
    use std::io::Write;
    use std::sync::Mutex;
    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    let work = tempfile::tempdir_in(fixture.directory.join("remote"))?;
    let source = work.path().join("source");
    let data = vec![42u8; 16 * 1024 * 1024];
    std::fs::write(&source, &data)?;
    let journal = tempfile::tempfile()?;
    let timings = Arc::new(Mutex::new(Vec::new()));
    let results = timings.clone();
    let control = TransferControl::with_journal(move |event| {
        if let JournalEvent::Checkpoint(saved) = event {
            let start = Instant::now();
            (&journal).write_all(&saved.prefix)?;
            journal.sync_data()?;
            results
                .lock()
                .unwrap()
                .push((saved.offset, start.elapsed()));
        }
        Ok(())
    });
    let target = work.path().join("destination");
    let start = Instant::now();
    upload_file(
        &sftp,
        &source,
        &SftpString::from(target.to_string_lossy().as_ref()),
        DestinationPolicy::KeepExisting,
        &control,
    )
    .await?;
    let samples = timings.lock().unwrap();
    println!(
        "16 MiB upload {:?}, {} checkpoints, sync time {:?}",
        start.elapsed(),
        samples.len(),
        samples.iter().map(|s| s.1).sum::<Duration>()
    );
    ensure!(!samples.is_empty() && samples[0].0 <= 2 * 1024 * 1024);
    ensure!(samples.windows(2).all(|pair| pair[0].0 < pair[1].0));
    ensure!(std::fs::read(target)? == data);
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn edited_target_is_checked_after_the_publication_journal_write() -> Result<()> {
    use fileclaw_sftp::transfer::{JournalEvent, TransferIssue};
    use sha2::{Digest, Sha256};
    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    let work = tempfile::tempdir_in(fixture.directory.join("remote"))?;
    let local = work.path().join("local");
    let target = work.path().join("remote");
    std::fs::write(&local, b"mine")?;
    std::fs::write(&target, b"old")?;
    let remote = SftpString::from(target.to_str().unwrap());
    let other = target.clone();
    let control = TransferControl::with_journal(move |event| {
        if matches!(event, JournalEvent::Publishing) {
            std::fs::write(&other, b"new")?;
        }
        Ok(())
    });
    let policy = DestinationPolicy::Edited(Sha256::digest(b"old").into());
    let error = upload_file(&sftp, &local, &remote, policy, &control)
        .await
        .unwrap_err();
    ensure!(matches!(
        error.downcast_ref(),
        Some(TransferIssue::DestinationExists)
    ));
    ensure!(std::fs::read(&target)? == b"new");
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn same_size_same_mtime_changes_during_copy_are_rejected() -> Result<()> {
    use fileclaw_sftp::transfer::JournalEvent;
    use std::os::unix::fs::FileExt;
    let fixture = Fixture::from_env()?;
    let ssh = fixture.connect().await?;
    let sftp = open_sftp(&ssh).await?;
    for download in [false, true] {
        let work = tempfile::tempdir_in(fixture.directory.join("remote"))?;
        let source = work.path().join("source");
        let target = work.path().join("target");
        std::fs::write(&source, content())?;
        let modified = std::fs::metadata(&source)?.modified()?;
        let changed = source.clone();
        let control = TransferControl::with_journal(move |event| {
            if matches!(event, JournalEvent::Checkpoint(_)) {
                let file = std::fs::File::options().write(true).open(&changed)?;
                file.write_all_at(b"changed", 0)?;
                file.set_modified(modified)?;
            }
            Ok(())
        })
        .with_download_verification(download);
        let remote = SftpString::from(if download { &source } else { &target }.to_str().unwrap());
        let result = if download {
            download_file(
                &sftp,
                &remote,
                &target,
                DestinationPolicy::KeepExisting,
                &control,
            )
            .await
        } else {
            upload_file(
                &sftp,
                &source,
                &remote,
                DestinationPolicy::KeepExisting,
                &control,
            )
            .await
        };
        let error = result.unwrap_err();
        ensure!(format!("{error:#}").contains("source changed"), "{error:#}");
        ensure!(!target.exists());
    }
    Ok(())
}
