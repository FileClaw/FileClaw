//! One queue job owns the partial and publication. Only the coordinator can
//! assign a range, advance the durable coverage map or acknowledge a pause.
use super::*;
pub(crate) mod adaptive;
pub(super) mod uploads;
use crate::browser::{Helper, KeyMismatch};
use futures_util::{
    StreamExt,
    stream::{self, FuturesUnordered},
};
use russh_sftp::{client::RawSftpSession, protocol::SftpHandle};
use std::{collections::VecDeque, os::unix::fs::FileExt, time::Duration};

const MIB: u64 = 1024 * 1024;
const MAX_RANGES: u64 = 8192;

#[derive(Clone, Copy)]
pub struct ParallelOptions {
    pub workers: usize,
    pub automatic: bool,
    pub site_limit: usize,
    pub threshold_mib: u64,
    pub range_mib: u64,
    /// Diagnostic comparison on a single transport.
    pub channels_only: bool,
}
impl Default for ParallelOptions {
    fn default() -> Self {
        Self {
            workers: 1,
            automatic: false,
            site_limit: 6,
            threshold_mib: 256,
            range_mib: 8,
            channels_only: false,
        }
    }
}

impl ParallelOptions {
    // Limit checkpoint growth for large images while keeping small ranges
    // available for balancing the last few workers.
    fn range_bytes(self, size: u64) -> u64 {
        self.range_mib.max(size.div_ceil(1024 * MIB)).clamp(1, 128) * MIB
    }
}

fn eligible(control: &TransferControl, identity: Option<SourceIdentity>) -> Result<bool> {
    if let Some(saved) = &control.recovery {
        if saved.ranges.is_none() {
            return Ok(false);
        }
        ensure!(
            saved.identity.is_some()
                && control.download.is_some()
                && control.journal.is_some()
                && control.edit_digest.is_none(),
            "Cannot restore segmented download without its site and journal"
        );
        return Ok(true);
    }
    let (Some((session, options)), Some(source)) = (&control.download, identity) else {
        return Ok(false);
    };
    Ok((options.channels_only || session.supports_helpers())
        && control.journal.is_some()
        && control.edit_digest.is_none()
        && options.workers > 1
        && options.site_limit > 1
        && source.size >= options.threshold_mib.max(1).saturating_mul(MIB)
        && source.size > options.range_bytes(source.size)
        && source.size.div_ceil(options.range_bytes(source.size)) <= MAX_RANGES)
}

impl RangeMap {
    pub(super) fn validate(&self, size: u64, offset: u64, meta: &std::fs::Metadata) -> Result<()> {
        ensure!(meta.nlink() == 1, "The local partial changed");
        self.validate_layout(size, offset, meta)
    }

    fn validate_layout(&self, size: u64, offset: u64, meta: &std::fs::Metadata) -> Result<()> {
        ensure!(
            self.version == 1
                && (MIB..=128 * MIB).contains(&self.length)
                && self.length.is_multiple_of(MIB)
                && size.div_ceil(self.length) <= MAX_RANGES,
            "Unsupported range layout"
        );
        ensure!(
            (self.device, self.inode) == (meta.dev(), meta.ino()) && meta.len() <= size,
            "The local range file changed"
        );
        let mut bytes = 0;
        for &start in self.completed.keys() {
            ensure!(
                start < size && start.is_multiple_of(self.length),
                "Invalid range boundary"
            );
            let len = self.length.min(size - start);
            ensure!(start + len <= meta.len(), "Truncated local range");
            bytes += len;
        }
        ensure!(bytes == offset, "Inconsistent range coverage");
        Ok(())
    }
}

pub(super) struct Worker {
    block: usize,
    raw: Arc<RawSftpSession>,
    handle: SftpHandle,
    helper: Option<Helper>,
    primary: bool,
    abort_writes: Option<watch::Sender<bool>>,
}
impl Worker {
    async fn open(
        raw: Arc<RawSftpSession>,
        helper: Option<Helper>,
        source: &RemotePath,
        identity: SourceIdentity,
        primary: bool,
    ) -> Result<Self> {
        let (handle, limits) = tokio::join!(
            raw.open(source, OpenFlags::READ, FileAttributes::empty()),
            raw.limits()
        );
        let handle = handle?.handle;
        let block = match limits {
            Ok(limits) => [
                240 * 1024,
                limits.max_read_len,
                limits.max_packet_len.saturating_sub(13),
            ]
            .into_iter()
            .filter(|n| *n > 0)
            .min()
            .unwrap() as usize,
            Err(_) => 32 * 1024,
        };
        let reader = Self {
            raw,
            handle,
            helper,
            primary,
            abort_writes: None,
            block,
        };
        if let Err(e) = reader.check(identity).await {
            let _ = reader.close().await;
            return Err(e);
        }
        Ok(reader)
    }
    async fn check(&self, identity: SourceIdentity) -> Result<()> {
        let attrs = self.raw.fstat(self.handle.clone()).await?.attrs;
        ensure!(
            attrs.file_type().is_file() && remote_identity(&attrs) == Some(identity),
            "A download handle points to a different source"
        );
        Ok(())
    }
    async fn close(self) -> Result<()> {
        self.raw.close(self.handle.clone()).await?;
        Ok(())
    }
}

type Transport = (Arc<RawSftpSession>, Option<Helper>);
async fn connect(
    session: &crate::browser::BrowserSession,
    options: ParallelOptions,
    i: usize,
) -> Result<Option<Transport>> {
    let endpoint = tokio::time::timeout(Duration::from_secs(10), async {
        if i == 0 {
            // A server with MaxSessions=2 already hosts browsing and the
            // transfer subsystem. Reuse its multiplexed raw channel there.
            let raw = session
                .extra_channel()
                .await
                .unwrap_or_else(|_| session.primary_reader());
            return Ok::<_, anyhow::Error>(Some((raw, None)));
        }
        if options.channels_only {
            return Ok(Some((session.extra_channel().await?, None)));
        }
        Ok(session
            .helper(options.site_limit.min(8))
            .await?
            .map(|h| (h.raw.clone(), Some(h))))
    })
    .await;
    let (raw, helper) = match endpoint {
        Ok(Ok(Some(pair))) => pair,
        Ok(Err(e)) if e.is::<KeyMismatch>() => return Err(e),
        _ => return Ok(None),
    };
    Ok(Some((raw, helper)))
}
pub(super) async fn prepare(
    control: &TransferControl,
    source: &RemotePath,
    identity: Option<SourceIdentity>,
) -> Result<Option<Vec<Worker>>> {
    if !eligible(control, identity)? {
        if let Some((session, options)) = &control.download
            && options.workers > 1
        {
            control.connections(
                1,
                if options.site_limit == 1 {
                    "Site limit"
                } else if !session.supports_helpers() {
                    "Unattended authentication unavailable"
                } else {
                    "Sequential for this file"
                },
            );
        }
        return Ok(None);
    }
    let (session, options) = control.download.as_ref().unwrap();
    let identity = identity.unwrap();
    if control.recovery.is_none() && adaptive::bypass(control, session, *options) {
        return Ok(None);
    }
    let length = control
        .recovery
        .as_ref()
        .and_then(|r| r.ranges.as_ref())
        .map_or(options.range_bytes(identity.size), |m| m.length.max(1));
    let count = options
        .workers
        .min(options.site_limit)
        .clamp(1, 8)
        .min(identity.size.div_ceil(length) as usize);
    let count = if options.automatic { 1 } else { count };
    let mut group = Vec::new();
    let mut failure = None;
    // Open and validate each handle concurrently. No writes until every
    // helper has proved its identity or been excluded.
    let mut pending = stream::iter(0..count)
        .map(|i| async move {
            let Some((raw, helper)) = connect(session, *options, i).await? else {
                return Ok(None);
            };
            match Worker::open(raw, helper, source, identity, i == 0).await {
                Err(e) if e.is::<SftpError>() => Ok(None),
                other => other.map(Some),
            }
        })
        .buffer_unordered(8);
    while let Some(result) = pending.next().await {
        match result {
            Ok(Some(reader)) => group.push(reader),
            Err(e) => failure = Some(e),
            Ok(None) => {}
        }
    }
    session.log_workers(group.len().max(1));
    let usable = group.iter().any(|r| r.primary)
        && (options.automatic || group.len() > 1 || control.recovery.is_some());
    if !usable || failure.is_some() {
        for reader in group {
            let _ = reader.close().await;
        }
        if let Some(e) = failure {
            return Err(e);
        }
        ensure!(
            control.recovery.is_none(),
            "Cannot reopen the primary range reader"
        );
        control.connections(1, "Helper unavailable");
        return Ok(None);
    }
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
    Ok(Some(group))
}

struct Range {
    start: u64,
    pos: u64,
    end: u64,
    digest: Sha256,
    expected: Option<[u8; 32]>,
}

async fn read_block(
    reader: &Worker,
    start: u64,
    len: usize,
    control: &TransferControl,
) -> Result<Option<Vec<u8>>> {
    let mut data = Vec::with_capacity(len);
    while data.len() < len {
        if *control.state.borrow() != State::Running {
            return Ok(None);
        }
        let remaining = len - data.len();
        let wanted = match &control.throttle {
            Some(t) if t.rate() != 0 => {
                let mut state = control.state.subscribe();
                if *state.borrow_and_update() != State::Running {
                    return Ok(None);
                }
                tokio::select! {
                    n=t.grant(remaining)=>n,
                    _=state.changed()=>return Ok(None),
                }
            }
            Some(t) => t.grant(remaining).await,
            None => remaining,
        };
        let block = reader
            .raw
            .read(
                reader.handle.clone(),
                start + data.len() as u64,
                wanted as u32,
            )
            .await?
            .data;
        ensure!(
            !block.is_empty() && block.len() <= wanted,
            "Invalid or premature end of SFTP range"
        );
        data.extend_from_slice(&block);
    }
    Ok(Some(data))
}

async fn run_range(
    reader: Worker,
    mut range: Range,
    file: Arc<std::fs::File>,
    control: &TransferControl,
) -> (Worker, Range, Result<()>) {
    if reader.abort_writes.is_some() {
        let result = uploads::write_range(&reader, &mut range, file, control).await;
        return (reader, range, result);
    }
    let rate = control.throttle.as_ref().map_or(0, |t| t.rate());
    let block = if rate == 0 {
        reader.block
    } else {
        reader.block.min((rate / 20).max(1) as usize)
    };
    // Give the primary an extra window during the gradual ramp. Bound the
    // extra payload to 16 reads (3.75 MiB) across the entire job.
    let depth = if rate != 0 {
        1
    } else if reader.primary
        && control
            .download
            .as_ref()
            .is_some_and(|(_, o)| o.automatic && o.workers > 1 && o.site_limit > 1)
    {
        32
    } else {
        16
    };
    let result = async {
        let end = range.end;
        let mut blocks = stream::iter((range.pos..end).step_by(block))
            .map(|pos| {
                read_block(
                    &reader,
                    pos,
                    (end - pos).min(block as u64) as usize,
                    control,
                )
            })
            .buffered(depth);
        while let Some(response) = blocks.next().await {
            let Some(data) = response? else { break };
            let pos = range.pos;
            let len = data.len() as u64;
            let target = file.clone();
            let validate = range.expected.is_some();
            let mut digest = std::mem::take(&mut range.digest);
            range.digest = tokio::task::spawn_blocking(move || -> Result<_> {
                if validate {
                    let mut disk = vec![0; data.len()];
                    target.read_exact_at(&mut disk, pos)?;
                    ensure!(disk == data, "Saved range differs from the remote source");
                } else {
                    target
                        .write_all_at(&data, pos)
                        .context("Writing local download range")?;
                }
                digest.update(&data);
                Ok(digest)
            })
            .await??;
            range.pos += len;
            control.bytes.send_modify(|bytes| *bytes += len);
            if *control.state.borrow() != State::Running {
                break;
            }
        }
        // Drain already issued reads before acknowledging pause. No further
        // network work is issued by read_block while paused.
        if control.is_pausing() && depth > 1 {
            for _ in 1..depth {
                if blocks.next().await.is_none() {
                    break;
                }
            }
        }
        Ok(())
    }
    .await;
    (reader, range, result)
}

async fn finish_workers(readers: Vec<Worker>, identity: SourceIdentity) -> Result<Vec<Transport>> {
    let closing = readers.into_iter().map(|reader| async move {
        let checked = if reader.abort_writes.is_some() {
            Ok(())
        } else {
            reader.check(identity).await
        };
        let closed = reader.raw.close(reader.handle).await;
        checked?;
        closed?;
        Ok((reader.raw, reader.helper))
    });
    futures_util::future::join_all(closing)
        .await
        .into_iter()
        .collect()
}

// Paused jobs must not indefinitely reserve helper transports. The primary
// alone can finish any remaining gaps after a long pause.
async fn wait_for_resume(
    control: &TransferControl,
    idle: &mut Vec<Worker>,
    identity: SourceIdentity,
) -> Result<()> {
    if idle.len() > 1 && control.is_pausing() {
        if let Ok(result) =
            tokio::time::timeout(Duration::from_secs(30), control.wait_running()).await
        {
            return result;
        }
        let (primary, helpers) = std::mem::take(idle)
            .into_iter()
            .partition(|reader| reader.primary);
        *idle = primary;
        finish_workers(helpers, identity).await?;
        control.connections(idle.len(), "Paused, helpers released");
    }
    control.wait_running().await
}

async fn process(
    plan: Option<adaptive::Plan<'_>>,
    mut idle: Vec<Worker>,
    mut todo: VecDeque<Range>,
    file: Arc<std::fs::File>,
    control: &TransferControl,
    identity: SourceIdentity,
    checks: &mut Checkpoints,
) -> Result<Vec<Transport>> {
    use adaptive::Action;
    let mut feedback = adaptive::Feedback::new(control.sampling);
    if control.recovery.is_some() {
        // A resumed upload can already include server-side copies.
        feedback.reset(*control.bytes.borrow());
    }
    let mut pending = FuturesUnordered::new();
    let mut started = tokio::time::Instant::now();
    let mut retire = None;
    let abort = idle.first().and_then(|w| w.abort_writes.clone());
    let mut running = FuturesUnordered::new();
    let mut failure = None;
    let mut unrecorded = 0;
    let mut durable = checks.offset();
    let mut verifying = todo.front().is_some_and(|r| r.expected.is_some());
    loop {
        if running.is_empty() && todo.front().is_none_or(|r| r.expected.is_none()) {
            if verifying {
                feedback.reset(*control.bytes.borrow());
            }
            verifying = false
        }
        while (!verifying || todo.front().is_some_and(|r| r.expected.is_some()))
            && failure.is_none()
            && !abort.as_ref().is_some_and(|s| *s.borrow())
            && !idle.is_empty()
            && !todo.is_empty()
            && *control.state.borrow() == State::Running
        {
            running.push(run_range(
                idle.pop().unwrap(),
                todo.pop_front().unwrap(),
                file.clone(),
                control,
            ));
        }
        // Connection setup must never stall current payload requests. Always
        // finish a started probe, including cleanup, on pause or cancellation.
        let next = tokio::select! {
            joined = pending.next(), if !pending.is_empty() => {
                let bytes = *control.bytes.borrow();
                let current = idle.len() + running.len();
                match joined.unwrap() {
                    Ok(Some(worker)) => {
                        let plan = plan.as_ref().unwrap();
                        if current >= plan.cap(control)
                            || adaptive::contested(plan.session.identity())
                            || todo.is_empty()
                            || failure.is_some()
                        {
                            if let Err(e) = finish_workers(vec![worker], identity).await {
                                failure.get_or_insert(e);
                            }
                            feedback.backoff(bytes);
                            control.connections(current, "No remaining capacity or work");
                        } else {
                            idle.push(worker);
                            feedback.joined(bytes, started.elapsed());
                            control.connections(current + 1, "Automatic");
                        }
                    }
                    Ok(None) => {
                        feedback.backoff(bytes);
                        control.connections(current, "Helper unavailable or site limit reached");
                    }
                    Err(e) => {
                        failure.get_or_insert(e);
                    }
                }
                if failure.is_some() && let Some(stop) = &abort {
                    stop.send_replace(true);
                }
                continue
            }
            next = running.next(), if !running.is_empty() || pending.is_empty() => next,
        };
        let Some((reader, range, result)) = next else {
            if failure.is_some() {
                break;
            }
            // All writes have returned before pause or cancellation is acknowledged.
            if unrecorded > 0 && control.is_pausing() {
                if let Err(e) = control
                    .record(JournalEvent::Checkpoint(checks.record.clone()))
                    .await
                {
                    failure = Some(e);
                    break;
                }
                unrecorded = 0;
                durable = checks.offset();
            }
            if let Err(e) = wait_for_resume(control, &mut idle, identity).await {
                failure = Some(e);
                break;
            }
            if todo.is_empty() {
                break;
            }
            feedback.reset(*control.bytes.borrow());
            control.connections(idle.len(), "Resumed");
            continue;
        };
        if let Err(e) = result {
            if control.upload.is_none()
                && reader.abort_writes.is_none()
                && !reader.primary
                && e.is::<SftpError>()
            {
                // A failed helper cannot write again. Its remaining suffix gets
                // another owner. Retiring the helper bounds retries by pool size.
                let _ = reader.close().await;
                feedback.backoff(*control.bytes.borrow());
                control.connections(
                    idle.len() + running.len(),
                    "Helper failed, retrying unread bytes",
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
                todo.push_front(range);
                continue;
            }
            failure.get_or_insert(e);
        } else if range.pos != range.end {
            todo.push_front(range);
        } else if failure.is_none() {
            let digest: [u8; 32] = range.digest.finalize().into();
            if let Some(expected) = range.expected {
                if digest != expected {
                    failure = Some(anyhow::anyhow!("Saved range digest changed"));
                }
            } else {
                let map = checks.record.ranges.as_mut().unwrap();
                map.completed.insert(range.start, digest);
                checks.record.offset += range.end - range.start;
                unrecorded += 1;
                // Positional writes have completed. Cap the number of full
                // snapshots for large files, always recording the first and last.
                let every = identity.size.div_ceil(map.length).div_ceil(256);
                if map.completed.len() == 1
                    || unrecorded >= every
                    || checks.record.offset == identity.size
                {
                    if let Err(e) = control
                        .record(JournalEvent::Checkpoint(checks.record.clone()))
                        .await
                    {
                        failure = Some(e);
                    } else {
                        unrecorded = 0;
                        durable = checks.offset()
                    }
                }
            }
        }
        if failure.is_some()
            && let Some(stop) = &abort
        {
            stop.send_replace(true);
        }
        idle.push(reader);
        if let Some(plan) = &plan
            && !verifying
            && pending.is_empty()
            && failure.is_none()
            && *control.state.borrow() == State::Running
            && !todo.is_empty()
        {
            let bytes = *control.bytes.borrow();
            let count = idle.len() + running.len();
            let cap = plan.cap(control);
            let limit = control.throttle.as_ref().map_or(0, |t| t.rate());
            // Upload helpers can also serve the mandatory readback. Count
            // that work for amortization, never for measured goodput.
            let work = if abort.is_some() {
                identity.size.saturating_mul(2)
            } else {
                identity.size
            };
            let action = feedback.observe(
                bytes,
                work,
                count,
                cap,
                limit,
                adaptive::contested(plan.session.identity()),
            );
            if let Action::Remove(reason) = action {
                retire = Some(reason);
            }
            match retire.map_or(action, Action::Remove) {
                Action::Add
                    if todo.len() > count
                        && (abort.is_none() || todo.iter().any(|r| r.start == 0)) =>
                {
                    started = tokio::time::Instant::now();
                    pending.push(plan.add(identity));
                }
                Action::Remove(reason) => {
                    if let Some(i) = idle.iter().position(|w| !w.primary) {
                        retire = None;
                        let worker = idle.swap_remove(i);
                        if let Err(e) = finish_workers(vec![worker], identity).await {
                            failure = Some(e);
                            if let Some(stop) = &abort {
                                stop.send_replace(true);
                            }
                        }
                        feedback.backoff(bytes);
                        control.connections(count - 1, reason);
                    }
                }
                _ => {}
            }
        }
    }
    let closed = finish_workers(idle, identity).await;
    if let Some(e) = failure {
        checks.record.offset = durable;
        return Err(e);
    }
    closed
}

pub(super) async fn download(
    source: &RemotePath,
    pool: Vec<Worker>,
    output: &mut File,
    control: &TransferControl,
    checks: &mut Checkpoints,
) -> Result<(u64, Option<[u8; 32]>)> {
    let (session, options) = control.download.as_ref().unwrap();
    let identity = checks
        .record
        .identity
        .context("Missing download identity")?;
    let size = identity.size;
    let meta = output.metadata().await?;
    if let Some(saved) = &control.recovery {
        checks.record = saved.clone();
    } else {
        checks.record.ranges = Some(Box::new(RangeMap {
            version: 1,
            length: options.range_bytes(size),
            device: meta.dev(),
            inode: meta.ino(),
            completed: Default::default(),
        }));
    }
    let map = checks.record.ranges.as_ref().unwrap();
    map.validate(size, checks.offset(), &meta)?;
    let mut todo = VecDeque::new();
    for start in (0..size).step_by(map.length as usize) {
        let expected = map.completed.get(&start).copied();
        let range = Range {
            start,
            pos: start,
            end: start.saturating_add(map.length).min(size),
            digest: Sha256::new(),
            expected,
        };
        if expected.is_some() {
            todo.push_front(range)
        } else {
            todo.push_back(range)
        }
    }
    let file = Arc::new(output.try_clone().await?.into_std().await);

    let plan = options.automatic.then_some(adaptive::Plan {
        session,
        path: source,
        options: *options,
        upload: None,
    });
    process(plan, pool, todo, file, control, identity, checks).await?;
    control.connections(1, "Finalizing");
    checks.record.ranges.as_ref().unwrap().validate(
        size,
        checks.offset(),
        &output.metadata().await?,
    )?;
    checks.verify(checks.offset())?;
    let digest = if control.verify_download {
        output.rewind().await?;
        let mut local = control.clone();
        local.throttle = None;
        Some(recovery::hash_contents(output, &local).await?.1)
    } else {
        None
    };
    Ok((size, digest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::{Attrs, Data, Handle, Status};

    #[test]
    fn range_map_rejects_bad_layout_identity_coverage_and_truncation() -> Result<()> {
        let named = tempfile::NamedTempFile::new()?;
        let file = named.as_file();
        file.set_len(3 * MIB)?;
        let meta = file.metadata()?;
        let mut map = RangeMap {
            version: 1,
            length: MIB,
            device: meta.dev(),
            inode: meta.ino(),
            completed: [(2 * MIB, [1; 32])].into(),
        };
        map.validate(3 * MIB, MIB, &meta)?;
        assert!(map.validate(3 * MIB, 3 * MIB, &meta).is_err());
        file.set_len(2 * MIB)?;
        assert!(map.validate(3 * MIB, MIB, &file.metadata()?).is_err());
        map.length = 0;
        assert!(map.validate(3 * MIB, MIB, &meta).is_err());
        map.length = MIB;
        map.version = 2;
        assert!(map.validate(3 * MIB, MIB, &meta).is_err());
        map.version = 1;
        map.inode += 1;
        assert!(map.validate(3 * MIB, MIB, &meta).is_err());
        map.inode -= 1;
        map.completed.insert(1, [2; 32]);
        assert!(map.validate(3 * MIB, 2 * MIB, &meta).is_err());
        Ok(())
    }

    struct Server {
        fail: bool,
    }
    impl russh_sftp::server::Handler for Server {
        type Error = StatusCode;
        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }
        async fn open(
            &mut self,
            id: u32,
            path: RemotePath,
            _: OpenFlags,
            _: FileAttributes,
        ) -> Result<Handle, StatusCode> {
            Ok(Handle {
                id,
                handle: path.into(),
            })
        }
        async fn fstat(&mut self, id: u32, _: SftpHandle) -> Result<Attrs, StatusCode> {
            let mut attrs = FileAttributes::empty();
            attrs.set_regular(true);
            attrs.size = Some(2 * MIB);
            Ok(Attrs { id, attrs })
        }
        async fn read(
            &mut self,
            id: u32,
            _: SftpHandle,
            offset: u64,
            len: u32,
        ) -> Result<Data, StatusCode> {
            if self.fail && offset >= 32768 {
                return Err(StatusCode::Failure);
            }
            let data = (offset..offset + u64::from(len.min(8191)))
                .map(|i| (i % 251) as u8)
                .collect();
            Ok(Data { id, data })
        }
        async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: String::new(),
                language_tag: String::new(),
            })
        }
    }

    async fn reader(primary: bool, identity: SourceIdentity) -> Result<Worker> {
        let (client, server) = tokio::io::duplex(8192);
        tokio::spawn(russh_sftp::server::run(server, Server { fail: !primary }));
        let raw = Arc::new(RawSftpSession::new(client));
        raw.init().await?;
        Worker::open(raw, None, &"source".into(), identity, primary).await
    }

    #[tokio::test]
    async fn mismatched_handle_and_failed_disk_write_cannot_complete() -> Result<()> {
        let identity = SourceIdentity {
            size: 2 * MIB,
            modified: None,
            local: None,
        };
        assert!(
            reader(
                true,
                SourceIdentity {
                    size: MIB,
                    ..identity
                }
            )
            .await
            .is_err()
        );
        let control = TransferControl::default();
        let full = Arc::new(std::fs::File::options().write(true).open("/dev/full")?);
        let work = Range {
            start: 0,
            pos: 0,
            end: MIB,
            expected: None,
            digest: Sha256::new(),
        };
        let (reader, work, result) =
            run_range(reader(true, identity).await?, work, full, &control).await;
        assert!(result.is_err());
        assert_eq!(work.pos, 0);
        assert_eq!(*control.progress().borrow(), 0);
        reader.close().await
    }

    #[tokio::test(start_paused = true)]
    async fn paused_download_releases_idle_helpers() -> Result<()> {
        let control = TransferControl::default();
        let identity = SourceIdentity {
            size: 2 * MIB,
            modified: None,
            local: None,
        };
        let mut idle = vec![
            reader(true, identity).await?,
            reader(false, identity).await?,
        ];
        assert!(control.pause());
        let resume = async {
            tokio::time::sleep(Duration::from_secs(31)).await;
            assert!(control.resume());
        };
        let (result, ()) = tokio::join!(wait_for_resume(&control, &mut idle, identity), resume);
        result?;
        assert_eq!(idle.len(), 1);
        assert!(idle[0].primary);
        finish_workers(idle, identity).await?;
        Ok(())
    }

    #[tokio::test]
    async fn failing_helper_requeues_only_the_missing_suffix() -> Result<()> {
        let control = TransferControl::with_journal(|_| Ok(()));
        let identity = SourceIdentity {
            size: 2 * MIB,
            modified: None,
            local: None,
        };
        let file = Arc::new(tempfile::tempfile()?);
        let mut checks = Checkpoints::prepare(
            &mut std::io::Cursor::new(vec![]),
            Some(identity),
            vec![],
            &control,
        )
        .await?
        .unwrap();
        checks.record.ranges = Some(Box::new(RangeMap {
            version: 1,
            length: MIB,
            device: 0,
            inode: 0,
            completed: Default::default(),
        }));
        let pool = vec![
            reader(true, identity).await?,
            reader(false, identity).await?,
        ];
        let todo = [0, MIB]
            .map(|start| Range {
                start,
                pos: start,
                end: start + MIB,
                digest: Sha256::new(),
                expected: None,
            })
            .into();
        process(
            None,
            pool,
            todo,
            file.clone(),
            &control,
            identity,
            &mut checks,
        )
        .await?;
        assert_eq!(checks.offset(), 2 * MIB);
        assert_eq!(*control.progress().borrow(), 2 * MIB);
        let mut data = vec![0; 2 * MIB as usize];
        file.read_exact_at(&mut data, 0)?;
        assert!(
            data.into_iter()
                .enumerate()
                .all(|(i, b)| b == (i % 251) as u8)
        );
        Ok(())
    }
}
