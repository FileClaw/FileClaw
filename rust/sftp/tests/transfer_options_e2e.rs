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
    use fileclaw_sftp::browser::{
        Authentication, BrowserSession, DialOptions, Endpoint, KeyPreferences, Prompt,
        TrustDecision,
    };
    // A FAT filesystem is needed only for the mount check; the scan writes nothing locally.
    let fat = std::path::Path::new("/boot");
    if !fileclaw_sftp::local_names::uses_windows_rules(fat) {
        println!("SKIP: /boot is not a FAT filesystem here");
        return Ok(());
    }
    let fixture_dir = std::path::PathBuf::from(std::env::var("SFTP_FIXTURE_DIR")?);
    let folder = format!("names-{}", std::process::id());
    let source = fixture_dir.join("remote").join(&folder);
    std::fs::create_dir(&source)?;
    for name in ["report: 2026?.txt", "plain.txt", "ends with dot."] {
        std::fs::write(source.join(name), b"x")?;
    }

    let endpoint = Endpoint::parse(
        "127.0.0.1",
        &std::env::var("SFTP_FIXTURE_USER")?,
        &std::env::var("SFTP_FIXTURE_PORT")?,
    )?;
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
    let remote = SftpString::from(source.to_string_lossy().as_ref());
    let windows = planned_names(
        &session,
        &remote,
        fat.join("fileclaw-missing").join(&folder),
    )
    .await;
    let linux = planned_names(&session, &remote, tempfile::tempdir()?.path().join(&folder)).await;
    std::fs::remove_dir_all(&source)?;
    session.disconnect().await;
    let (windows, linux) = (windows?, linux?);
    println!("FAT: {windows:?}\nLinux: {linux:?}");
    ensure!(
        windows == ["ends with dot_", "plain.txt", "report_ 2026_.txt"],
        "FAT names: {windows:?}"
    );
    ensure!(
        linux == ["ends with dot.", "plain.txt", "report: 2026?.txt"],
        "Linux names: {linux:?}"
    );
    Ok(())
}
