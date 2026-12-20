use anyhow::{Result, ensure};
use fileclaw_sftp::{
    Fixture, open_raw_sftp, open_sftp,
    throttle::Throttle,
    transfer::{DestinationPolicy, JournalEvent, TransferControl, download_file, upload_file},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    sync::{Arc, Mutex},
    time::Instant,
};

fn digest(path: &std::path::Path) -> Result<Vec<u8>> {
    let mut hash = Sha256::new();
    let mut file = fs::File::open(path)?;
    let mut buf = vec![0; 262144];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().to_vec())
}

#[tokio::main(worker_threads = 4)]
async fn main() -> Result<()> {
    let fixture = Fixture::from_env()?;
    let dir = &fixture.directory;
    let input = dir.join("local/input");
    let output = dir.join("local/output");
    let uploaded = dir.join("remote/payload");
    let remote = "payload".into();
    let expected = digest(&input)?;
    let start = Instant::now();
    let mode = std::env::args().nth(1).unwrap_or_else(|| "default".into());
    let mut transport = russh::client::Config::default();
    let mut config = russh_sftp::client::Config::default();
    let mut buffer = None;
    if mode != "default" && mode != "dual" {
        for option in mode.split('+') {
            let (key, value) = option
                .split_at_checked(1)
                .ok_or_else(|| anyhow::anyhow!("empty option"))?;
            let n = value.parse::<u32>()?;
            match key {
                "w" if matches!(n, 2 | 8 | 16) => transport.window_size = n * 1024 * 1024,
                "r" if (1..=64).contains(&n) => config.max_concurrent_reads = n as usize,
                "a" if (1..=64).contains(&n) => config.max_concurrent_writes = n as usize,
                "p" if matches!(n, 32 | 64 | 128) => config.max_write_packet_len = n * 1024,
                "b" if matches!(n, 64 | 256 | 1024) => buffer = Some(n as usize),
                _ => anyhow::bail!("unknown option {key}"),
            }
        }
    }
    let ssh = if matches!(mode.as_str(), "default" | "dual") {
        fixture.connect().await?
    } else {
        fixture.connect_with_config(transport).await?
    };
    let dual = mode == "dual";
    let browser = if dual {
        None
    } else {
        Some(open_raw_sftp(&ssh).await?)
    };
    let second = if dual {
        Some(open_sftp(&ssh).await?)
    } else {
        None
    };
    let sftp = if matches!(mode.as_str(), "default" | "dual") {
        open_sftp(&ssh).await?
    } else {
        let channel = ssh.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        russh_sftp::client::SftpSession::new_with_config(channel.into_stream(), config).await?
    };
    let setup = start.elapsed().as_secs_f64();
    let diagnostics = std::env::var_os("DIAGNOSTICS").is_some();
    if diagnostics && let Some(browser) = &browser {
        eprintln!("Server limits {:?}", browser.limits().await);
    }
    for direction in ["upload", "download"] {
        let journal = Mutex::new(fs::File::create(dir.join("journal"))?);
        let epoch = Instant::now();
        let control = TransferControl::with_journal(move |event| {
            if diagnostics {
                match &event {
                    JournalEvent::Checkpoint(r) => eprintln!(
                        "{direction} checkpoint {} at {:?}",
                        r.offset,
                        epoch.elapsed()
                    ),
                    JournalEvent::Publishing => {
                        eprintln!("{direction} publishing at {:?}", epoch.elapsed())
                    }
                    _ => {}
                }
            }
            let mut file = journal.lock().unwrap();
            match event {
                JournalEvent::Checkpoint(record) => writeln!(file, "{record:?}")?,
                JournalEvent::PartialPlanned(path) => writeln!(file, "{path:?}")?,
                JournalEvent::Publishing => writeln!(file, "publish")?,
            }
            file.sync_data()?;
            Ok(())
        })
        .with_throttle(Arc::new(Throttle::default()))
        .with_download_verification(std::env::var_os("VERIFY").is_some());
        let control = if let Some(kib) = buffer {
            control.with_buffer_size(kib * 1024)
        } else {
            control
        };
        let start = Instant::now();
        let policy = DestinationPolicy::KeepExisting;
        let bytes = if direction == "upload" {
            upload_file(&sftp, &input, &remote, policy, &control).await?
        } else {
            download_file(&sftp, &remote, &output, policy, &control).await?
        };
        let seconds = start.elapsed().as_secs_f64();
        let path = if direction == "upload" {
            &uploaded
        } else {
            &output
        };
        ensure!(bytes == fs::metadata(&input)?.len() && digest(path)? == expected);
        println!("{direction},{bytes},{setup:.6},{seconds:.6}");
    }
    if let Some(second) = second {
        // Diagnostic only. Two complete reads avoid introducing a range
        // scheduler or changing the production one-file transfer path.
        let first_path = dir.join("local/first");
        let second_path = dir.join("local/second");
        let first_control = TransferControl::default();
        let second_control = TransferControl::default();
        let policy = DestinationPolicy::KeepExisting;
        let start = Instant::now();
        let (a, b) = tokio::try_join!(
            download_file(&sftp, &remote, &first_path, policy, &first_control),
            download_file(&second, &remote, &second_path, policy, &second_control)
        )?;
        let elapsed = start.elapsed().as_secs_f64();
        ensure!(digest(&first_path)? == expected && digest(&second_path)? == expected);
        println!("dual_download,{},{setup:.6},{elapsed:.6}", a + b);
        fs::remove_file(first_path)?;
        fs::remove_file(second_path)?;
    }
    if diagnostics {
        for line in fs::read_to_string("/proc/self/status")?
            .lines()
            .filter(|l| l.starts_with("VmHWM:"))
        {
            eprintln!("{line}");
        }
    }
    fs::remove_file(output)?;
    fs::remove_file(uploaded)?;
    Ok(())
}
