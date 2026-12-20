use fileclaw_sftp::transfer::TransferControl;
use std::time::{Duration, Instant};

pub fn observe(control: TransferControl, mode: &str, start: Instant) -> TransferControl {
    let mut connections = control.connection_details();
    let progress = control.progress();
    tokio::spawn(async move {
        while connections.changed().await.is_ok() {
            let (n, reason) = connections.borrow_and_update().clone();
            eprintln!(
                "workers,{:.6},{n},{},{}",
                start.elapsed().as_secs_f64(),
                *progress.borrow(),
                reason
            );
        }
    });
    if mode.starts_with("trial") {
        control.with_sampling_interval(Duration::from_secs(5))
    } else {
        control
    }
}

/// Dispatch a small transfer on the same browser session while the network
/// emulator constrains the link. The runner seeds the sibling source.
pub fn competition(
    session: std::sync::Arc<fileclaw_sftp::browser::BrowserSession>,
    dir: &std::path::Path,
    upload: bool,
    control: &TransferControl,
) -> Option<tokio::task::JoinHandle<anyhow::Result<()>>> {
    use fileclaw_sftp::transfer::{DestinationPolicy, TransferPaths, TransferRequest};
    use std::io::Write;
    std::env::var_os("FILECLAW_BENCH_TIMELINE")?;
    let path = dir.join("local/small");
    let remote = dir.join("remote/small");
    let output = if upload { remote } else { path.clone() };
    let paths = if upload {
        TransferPaths::Upload {
            local: path,
            remote: "small".into(),
        }
    } else {
        TransferPaths::Download {
            local: path,
            remote: "small".into(),
        }
    };
    let control = control.clone();
    println!("ready");
    std::io::stdout().flush().unwrap();
    Some(tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let small = TransferControl::default();
        let mut bytes = small.progress();
        let start = Instant::now();
        let transfer = session.transfer(
            &paths,
            TransferRequest::File,
            DestinationPolicy::KeepExisting,
            &small,
        );
        let wait = async {
            bytes.changed().await?;
            Ok::<_, anyhow::Error>(start.elapsed().as_secs_f64())
        };
        let caps = async {
            for cap in [2, 1, 4] {
                control.set_worker_cap(cap);
                tokio::time::sleep(Duration::from_millis(700)).await;
            }
        };
        let timed = async {
            transfer.await?;
            Ok::<_, anyhow::Error>(start.elapsed().as_secs_f64())
        };
        let (elapsed, first, ()) = tokio::time::timeout(Duration::from_secs(60), async {
            tokio::join!(timed, wait, caps)
        })
        .await?;
        eprintln!("small,{:.6},{:.6}", first?, elapsed?);
        anyhow::ensure!(std::fs::read(&output)? == vec![0xab; 1024 * 1024]);
        std::fs::remove_file(output)?;
        Ok(())
    }))
}
