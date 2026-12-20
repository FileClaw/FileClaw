//! Only the coordinator creates or publishes a file. Helpers must prove that
//! they see the owner's random marker before they may submit payload writes.
use super::*;
use futures_util::future::join_all;
use russh_sftp::client::fs::File as RemoteFile;

pub(in crate::transfer) type Pool = Vec<Transport>;

#[derive(Debug)]
pub(in crate::transfer) struct UnsafeWrite(pub SourceIdentity);
impl std::fmt::Display for UnsafeWrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Unconfirmed parallel upload")
    }
}

async fn open_writers(
    pool: Pool,
    path: &RemotePath,
    marker: &[u8],
    joining: bool,
) -> Result<Vec<Worker>> {
    let stop = watch::channel(false).0;
    let abort = &stop;
    let opened = join_all(pool.into_iter().map(|(raw, helper)| async move {
        let (opened, limits, stat) = tokio::join!(
            raw.open(
                path,
                OpenFlags::READ | OpenFlags::WRITE,
                FileAttributes::empty()
            ),
            raw.limits(),
            raw.lstat(path)
        );
        let handle = opened?.handle;
        let checked: Result<()> =
            async {
                let (meta, data) = tokio::join!(
                    raw.fstat(handle.clone()),
                    raw.read(handle.clone(), 0, marker.len() as u32)
                );
                for attrs in [stat?.attrs, meta?.attrs] {
                    ensure!(
                        attrs.file_type().is_file()
                            && attrs.size.is_some_and(|n| n == marker.len() as u64
                                || (joining && n >= marker.len() as u64))
                            && attrs.permissions.is_some_and(|p| p & 0o077 == 0),
                        "Unexpected remote staging file"
                    );
                }
                ensure!(
                    data?.data == marker,
                    "Remote staging file differs across connections"
                );
                Ok(())
            }
            .await;
        if let Err(e) = checked {
            let _ = raw.close(handle).await;
            return Err(e);
        }
        let block = match limits {
            Ok(l) => [
                32768,
                l.max_write_len,
                l.max_packet_len
                    .saturating_sub(64 + handle.as_ref().len() as u64),
            ]
            .into_iter()
            .filter(|n| *n > 0)
            .min()
            .unwrap() as usize,
            Err(_) => 32768,
        };
        Ok(Worker {
            primary: helper.is_none(),
            raw,
            handle,
            helper,
            block,
            abort_writes: Some(abort.clone()),
        })
    }))
    .await;
    collect_workers(opened).await
}

async fn collect_workers(opened: Vec<Result<Worker>>) -> Result<Vec<Worker>> {
    let mut group = Vec::new();
    let mut failure = None;
    for result in opened {
        match result {
            Ok(worker) => group.push(worker),
            Err(e) => failure = Some(e),
        }
    }
    if let Some(e) = failure {
        join_all(group.into_iter().map(Worker::close)).await;
        return Err(e);
    }
    Ok(group)
}

async fn mark(
    pool: Pool,
    path: &RemotePath,
    owner: &mut RemoteFile,
) -> Result<(Vec<Worker>, Uuid)> {
    let marker = Uuid::new_v4();
    owner.write_all(marker.as_bytes()).await?;
    owner.flush().await?;
    Ok((
        open_writers(pool, path, marker.as_bytes(), false).await?,
        marker,
    ))
}

async fn probe(pool: Pool, path: &RemotePath, owner: &mut RemoteFile) -> Result<Pool> {
    let (group, _) = mark(pool, path, owner).await?;
    let expected = Uuid::new_v4();
    let bytes = expected.as_bytes();
    let n = group.len();
    // Require a high-offset write before any lower offsets, even if requests
    // are serialized. Append-only servers cannot satisfy this pattern.
    let results = join_all(group.iter().enumerate().map(|(i, w)| async move {
        for offset in [n + i, i] {
            w.raw
                .write(w.handle.clone(), offset as u64, vec![bytes[offset]])
                .await?;
        }
        Ok::<_, anyhow::Error>(())
    }))
    .await;
    let closed = join_all(group.into_iter().map(|w| async move {
        w.raw.close(w.handle).await?;
        Ok::<_, anyhow::Error>((w.raw, w.helper))
    }))
    .await;
    results.into_iter().collect::<Result<()>>()?;
    let pool = closed.into_iter().collect::<Result<Pool>>()?;
    let checks = join_all(pool.iter().map(|(raw, _)| async move {
        let h = raw
            .open(path, OpenFlags::READ, FileAttributes::empty())
            .await?
            .handle;
        let data = raw.read(h.clone(), 0, 17).await;
        raw.close(h).await?;
        let data = data?.data;
        ensure!(
            data.len() == 16 && data[..2 * n] == bytes[..2 * n],
            "Random writes failed the SFTP compatibility test"
        );
        Ok(())
    }))
    .await;
    checks.into_iter().collect::<Result<()>>()?;
    Ok(pool)
}

pub(in crate::transfer) async fn prepare(
    sftp: &SftpSession,
    dir: &RemotePath,
    control: &TransferControl,
    size: u64,
) -> Result<Option<Pool>> {
    let Some((session, options)) = &control.upload else {
        return Ok(None);
    };
    let length = options.range_bytes(size);
    let count = options
        .workers
        .min(options.site_limit)
        .min(8)
        .min(size.div_ceil(length) as usize);
    if count < 2
        || options.channels_only
        || control.journal.is_none()
        || control.edit_digest.is_some()
        || size < options.threshold_mib.max(1).saturating_mul(MIB)
        || size.div_ceil(length) > MAX_RANGES
        || control
            .recovery
            .as_ref()
            .is_some_and(|s| s.ranges.is_none())
    {
        if options.workers > 1 {
            control.connections(
                1,
                if options.site_limit == 1 {
                    "Site limit"
                } else {
                    "Sequential for this file"
                },
            );
        }
        return Ok(None);
    }
    if adaptive::bypass(control, session, *options) {
        return Ok(None);
    }
    if !session.supports_helpers() {
        control.connections(1, "Unattended authentication unavailable");
        session
            .log_upload("Using one writer because unattended authentication is unavailable".into());
        return Ok(None);
    }
    let count = if options.automatic { 1 } else { count };
    let pool = join_all((0..count).map(|i| connect(session, *options, i)))
        .await
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    if pool[0].is_none() || (!options.automatic && pool.iter().flatten().count() < 2) {
        control.connections(1, "No helper connection available");
        session.log_upload("Using one writer because no helper connection is available".into());
        return Ok(None);
    }
    let result = check_pool(sftp, dir, session, pool.into_iter().flatten().collect()).await?;
    if let Some(group) = &result {
        control.connections(
            group.len(),
            if options.automatic {
                "Measuring throughput"
            } else if group.len() < count {
                "Limited helper availability"
            } else {
                "Fixed"
            },
        );
    } else {
        control.connections(1, "Random write or readback probe failed");
    }
    Ok(result)
}

async fn check_pool(
    sftp: &SftpSession,
    dir: &RemotePath,
    session: &crate::browser::BrowserSession,
    pool: Pool,
) -> Result<Option<Pool>> {
    let path = dir.join(format!(".fileclaw-{}.probe", Uuid::new_v4()));
    let mut owner = match sftp
        .open_with_flags_and_attributes(
            &path,
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
            FileAttributes {
                permissions: Some(0o600),
                ..FileAttributes::empty()
            },
        )
        .await
    {
        Ok(f) => f,
        Err(e) => {
            session.log_upload(format!("Cannot create upload probe, using one writer: {e}"));
            return Ok(None);
        }
    };
    let result = probe(pool, &path, &mut owner).await;
    let closed = owner.shutdown().await;
    sftp.remove_file(&path)
        .await
        .context("Removing the upload probe")?;
    match result.and_then(|pool| {
        closed?;
        Ok(pool)
    }) {
        Ok(pool) => {
            session.log_upload(format!("Upload probe passed on {} connections", pool.len()));
            Ok(Some(pool))
        }
        Err(e) => {
            session.log_upload(format!("Upload probe failed, using one writer: {e:#}"));
            Ok(None)
        }
    }
}

pub(super) async fn join_writer(
    sftp: &SftpSession,
    path: &RemotePath,
    session: &crate::browser::BrowserSession,
    extra: Transport,
    marker: &Uuid,
    stop: watch::Sender<bool>,
) -> Result<Option<Worker>> {
    let dir = remote_parent(path)?;
    let Some(mut pool) = check_pool(
        sftp,
        &dir,
        session,
        vec![(session.primary_reader(), None), extra],
    )
    .await?
    else {
        return Ok(None);
    };
    let extra = pool.pop().unwrap();
    // Offset zero is reserved until the last assignment. A late helper
    // must decline the job if the owner marker has already been replaced.
    let Ok(mut writers) = open_writers(vec![extra], path, marker.as_bytes(), true).await else {
        return Ok(None);
    };
    let mut worker = writers.pop().unwrap();
    worker.abort_writes = Some(stop);
    Ok(Some(worker))
}

pub(super) async fn write_range(
    worker: &Worker,
    range: &mut Range,
    file: Arc<std::fs::File>,
    control: &TransferControl,
) -> Result<()> {
    let stop = worker.abort_writes.as_ref().unwrap();
    let mut abort = stop.subscribe();
    let mut pending = VecDeque::new();
    let mut state = control.state.subscribe();
    let mut result: Result<()> = async {
        while range.pos < range.end && *state.borrow() == State::Running {
            let start = range.pos;
            let len = (range.end - start).min(MIB) as usize;
            let input = file.clone();
            let data = tokio::task::spawn_blocking(move || -> Result<_> {
                let mut data = vec![0; len];
                input.read_exact_at(&mut data, start)?;
                Ok(data)
            })
            .await??;
            let mut used = 0;
            while used < len {
                if *abort.borrow_and_update() || *state.borrow_and_update() != State::Running {
                    return Ok(());
                }
                let wanted = worker.block.min(len - used);
                let n = match &control.throttle {
                    Some(t) => {
                        tokio::select! {
                            n = t.grant(wanted) => n,
                            _ = state.changed() => return Ok(()),
                            _ = abort.changed() => return Ok(()),
                        }
                    }
                    None => wanted,
                };
                let block = &data[used..used + n];
                pending.push_back((
                    worker.raw.write_nowait(&worker.handle, range.pos, block)?,
                    n as u64,
                ));
                range.digest.update(block);
                range.pos += n as u64;
                used += n;
                if pending.len() == 64 {
                    let (ack, len) = pending.pop_front().unwrap();
                    ack.await?;
                    control.bytes.send_modify(|b| *b += len);
                }
            }
        }
        Ok(())
    }
    .await;
    if result.is_err() {
        stop.send_replace(true);
    }
    // Never drop a pending acknowledgement on error, pause or cancellation.
    for (ack, len) in pending {
        match ack.await {
            Ok(_) => control.bytes.send_modify(|b| *b += len),
            Err(e) => {
                stop.send_replace(true);
                result = Err(e.into())
            }
        }
    }
    result
}

fn ranges(map: &RangeMap, size: u64, verify: bool) -> VecDeque<Range> {
    (0..size)
        .step_by(map.length as usize)
        .filter_map(|start| {
            let expected = map.completed.get(&start).copied();
            (expected.is_some() == verify).then(|| Range {
                start,
                pos: start,
                end: (start + map.length).min(size),
                digest: Sha256::new(),
                expected,
            })
        })
        .collect()
}

async fn verify(
    pool: Pool,
    path: &RemotePath,
    attrs: FileAttributes,
    file: Arc<std::fs::File>,
    control: &TransferControl,
    checks: &mut Checkpoints,
) -> Result<SourceIdentity> {
    let identity = remote_identity(&attrs).context("Missing remote size")?;
    ensure!(
        attrs.file_type().is_file() && identity.size <= checks.record.size,
        "Unexpected remote upload length or type"
    );
    let opened = join_all(pool.into_iter().map(|(raw, helper)| {
        let primary = helper.is_none();
        Worker::open(raw, helper, path, identity, primary)
    }))
    .await;
    let readers = collect_workers(opened).await?;
    let mut readback = control.clone();
    readback.throttle = control.readback_throttle.clone();
    readback.bytes = watch::channel(0).0;
    let todo = ranges(
        checks.record.ranges.as_ref().unwrap(),
        checks.record.size,
        true,
    );
    control.connections(readers.len(), "Verifying remote data");
    process(None, readers, todo, file, &readback, identity, checks).await?;
    control.connections(1, "Finalizing");
    ensure!(
        *readback.progress().borrow() == checks.offset(),
        "Incomplete upload readback"
    );
    Ok(identity)
}

pub(in crate::transfer) async fn upload(
    sftp: &SftpSession,
    pool: Pool,
    path: &RemotePath,
    owner: &mut RemoteFile,
    input: &File,
    control: &TransferControl,
    checks: &mut Checkpoints,
) -> Result<SourceIdentity> {
    let (session, options) = control.upload.as_ref().unwrap();
    let identity = checks.record.identity.context("No local upload identity")?;
    let size = identity.size;
    let file = Arc::new(input.try_clone().await?.into_std().await);
    let meta = file.metadata()?;
    if control.recovery.is_none() {
        checks.record.ranges = Some(Box::new(RangeMap {
            version: 1,
            length: options.range_bytes(size),
            device: meta.dev(),
            inode: meta.ino(),
            completed: Default::default(),
        }));
    }
    let (writers, marker) = mark(pool, path, owner)
        .await
        .context(UnsafeWrite(identity))?;
    if let Some(saved) = &control.recovery {
        let primary = writers.iter().find(|w| w.primary).unwrap();
        if let Err(e) = copy_saved(primary, saved, control).await {
            let _ = finish_workers(writers, identity).await;
            if e.is::<TransferIssue>() {
                return Err(e);
            }
            return Err(e.context(UnsafeWrite(identity)));
        }
        control.bytes.send_replace(saved.offset);
    }
    let mut todo = ranges(checks.record.ranges.as_ref().unwrap(), size, false);
    let plan = if options.automatic && todo.front().is_some_and(|r| r.start == 0) {
        todo.rotate_left(1);
        Some(adaptive::Plan {
            session,
            path,
            options: *options,
            upload: Some((sftp, marker, writers[0].abort_writes.clone().unwrap())),
        })
    } else {
        None
    };
    let pool = process(plan, writers, todo, file.clone(), control, identity, checks)
        .await
        .map_err(|e| {
            if e.is::<SftpError>() {
                e.context(UnsafeWrite(identity))
            } else {
                e
            }
        })?;
    checks.verify(checks.offset())?;
    owner.flush().await.context(UnsafeWrite(identity))?;
    let attrs = owner.metadata().await?;
    ensure!(attrs.size == Some(size), "Wrong size after parallel upload");
    verify(pool, path, attrs, file, control, checks).await
}

// A disconnected writer might still hold the old inode. Never reopen it
// for writing or rename it into place, even after a complete checkpoint.
pub(in crate::transfer) async fn validate_saved(
    sftp: &SftpSession,
    path: &RemotePath,
    input: &File,
    control: &TransferControl,
    checks: &mut Checkpoints,
) -> Result<SourceIdentity> {
    let saved = control.recovery.as_ref().unwrap();
    let map = saved.ranges.as_ref().unwrap();
    ensure!(
        saved.identity == checks.record.identity,
        "Saved upload identity changed"
    );
    map.validate_layout(saved.size, saved.offset, &input.metadata().await?)?;
    tree::verify_remote_path(sftp, path).await?;
    let attrs = sftp.symlink_metadata(path).await?;
    ensure!(
        attrs.file_type().is_file()
            && attrs.size.is_some_and(|s| s <= saved.size)
            && attrs.permissions.is_some_and(|p| p & 0o077 == 0),
        "Unsafe saved upload partial"
    );
    let (session, _) = control.upload.as_ref().context("Missing upload session")?;
    session.log_upload(format!(
        "Validating {} previously uploaded ranges before restarting in a fresh file",
        map.completed.len()
    ));
    let file = Arc::new(input.try_clone().await?.into_std().await);
    checks.record = saved.clone();
    verify(
        vec![(session.primary_reader(), None)],
        path,
        attrs,
        file,
        control,
        checks,
    )
    .await
}

// SFTP copy-data copies only the verified spans into our new exclusive
// partial. A server that rejects the extension gets a fresh sequential
// upload. Recheck every copied byte again during final readback.
async fn copy_saved(worker: &Worker, saved: &Recovery, control: &TransferControl) -> Result<()> {
    use russh_sftp::protocol::Packet;
    let raw = &worker.raw;
    let old = raw
        .open(
            RemotePath::from(saved.partial.clone()),
            OpenFlags::READ,
            FileAttributes::empty(),
        )
        .await?
        .handle;
    let map = saved.ranges.as_ref().unwrap();
    let result: Result<()> = async {
        for &offset in map.completed.keys() {
            control.wait_running().await?;
            let len = map.length.min(saved.size - offset);
            let mut request = Vec::new();
            for (handle, length) in [(&old, Some(len)), (&worker.handle, None)] {
                let bytes = handle.as_ref();
                request.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                request.extend_from_slice(bytes);
                request.extend_from_slice(&offset.to_be_bytes());
                if let Some(length) = length {
                    request.extend_from_slice(&length.to_be_bytes());
                }
            }
            let reply = raw.extended("copy-data", request).await?;
            ensure!(
                matches!(reply, Packet::Status(s) if s.status_code == StatusCode::Ok),
                "Server refused copy-data"
            );
        }
        Ok(())
    }
    .await;
    let closed = raw.close(old).await;
    result?;
    closed?;
    Ok(())
}

#[cfg(test)]
mod tests;
