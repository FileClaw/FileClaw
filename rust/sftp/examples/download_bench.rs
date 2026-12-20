mod common;
use anyhow::{Result, ensure};
use fileclaw_sftp::{
    throttle::Throttle,
    transfer::{
        DestinationPolicy, JournalEvent, TransferControl, TransferPaths, TransferRequest,
        TransferResult,
    },
};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{Read, Write},
    sync::{Arc, Mutex},
    time::Instant,
};

fn hash(path: &std::path::Path) -> Result<[u8; 32]> {
    let mut file = fs::File::open(path)?;
    let mut buffer = vec![0; 262144];
    let mut h = Sha256::new();
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(h.finalize().into());
        }
        h.update(&buffer[..n]);
    }
}

#[tokio::main(worker_threads = 4)]
async fn main() -> Result<()> {
    let fixture = fileclaw_sftp::Fixture::from_env()?;
    let dir = &fixture.directory;
    let input = dir.join("remote/payload");
    let expected = hash(&input)?;
    let output = dir.join("local/output");
    let paths = TransferPaths::Download {
        remote: "payload".into(),
        local: output.clone(),
    };
    let start = Instant::now();
    let session = fixture.browser().await?;
    let _ = session.stamps(&paths).await;
    let setup = start.elapsed().as_secs_f64();
    let journal = Mutex::new(fs::File::create(dir.join("journal"))?);
    let control = TransferControl::with_journal(move |event| {
        let mut file = journal.lock().unwrap();
        if let JournalEvent::Checkpoint(r) = event {
            writeln!(file, "{r:?}")?;
        }
        file.sync_data()?;
        Ok(())
    })
    .with_throttle(Arc::new(Throttle::default()))
    .with_download_verification(env::var_os("VERIFY").is_some());
    let start = Instant::now();
    let mode = env::args().nth(1).unwrap_or_else(|| "default".into());
    let control = if mode == "default" {
        control
    } else {
        let auto = mode
            .strip_prefix("auto")
            .or_else(|| mode.strip_prefix("trial"));
        let (count, len) = auto
            .unwrap_or(&mode)
            .split_once('-')
            .ok_or_else(|| anyhow::anyhow!("expected N-MiB or channels-MiB"))?;
        let channels_only = count == "channels";
        let workers = if channels_only { 2 } else { count.parse()? };
        let options = fileclaw_sftp::transfer::DownloadOptions {
            workers,
            automatic: auto.is_some(),
            site_limit: 8,
            threshold_mib: if auto.is_some() { 256 } else { 1 },
            range_mib: len.parse()?,
            channels_only,
        };
        control.with_download_workers(session.clone(), options)
    };
    let control = common::observe(control, &mode, start);
    let competition = common::competition(session.clone(), dir, false, &control);
    let result = session
        .transfer(
            &paths,
            TransferRequest::File,
            DestinationPolicy::KeepExisting,
            &control,
        )
        .await?;
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!("discarded,{}", control.discarded_bytes());
    if let Some(task) = competition {
        task.await??;
    }
    let TransferResult::Published(bytes) = result else {
        anyhow::bail!("unexpected tree result")
    };
    ensure!(bytes == fs::metadata(&input)?.len() && hash(&output)? == expected);
    println!("download,{bytes},{setup:.6},{elapsed:.6}");
    fs::remove_file(output)?;
    session.disconnect().await;
    Ok(())
}
