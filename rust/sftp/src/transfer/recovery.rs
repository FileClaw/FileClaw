use std::io::SeekFrom;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};
use uuid::Uuid;

use super::{JournalEvent, TransferControl};

const CHECKPOINT_BYTES: u64 = 1024 * 1024;

#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct RangeMap {
    pub version: u8,
    pub length: u64,
    pub device: u64,
    pub inode: u64,
    pub completed: std::collections::BTreeMap<u64, [u8; 32]>,
}

#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct Recovery {
    /// When present, offset counts completed bytes, not a contiguous prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ranges: Option<Box<RangeMap>>,
    pub partial: Vec<u8>,
    pub offset: u64,
    /// SHA-256 of the partial's first `offset` bytes.
    pub prefix: [u8; 32],
    /// SHA-256 of the whole source, in records saved before [`Self::identity`] existed.
    /// Unused once `identity` is set.
    pub source: [u8; 32],
    pub size: u64,
    /// The source's size and modification time when the transfer began. A resume goes on
    /// only while both and the source prefix still match. Older records
    /// lack it and check [`Self::source`] instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<SourceIdentity>,
}

/// What identifies a transfer source between attempts: its size and modification time.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
pub struct SourceIdentity {
    pub size: u64,
    /// Seconds since the epoch, when the server reports it.
    pub modified: Option<i64>,
    /// Local device, inode, nanosecond mtime component and full change time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<(u64, u64, i64, i64, i64)>,
}

/// Whether the file at `path` is named like the incomplete files of transfers.
pub(crate) fn is_partial_name(path: &[u8]) -> bool {
    path.rsplit(|byte| *byte == b'/')
        .next()
        .and_then(|name| name.strip_prefix(b".fileclaw-"))
        .and_then(|name| name.strip_suffix(b".part"))
        .is_some_and(|token| Uuid::try_parse_ascii(token).is_ok())
}

impl Recovery {
    pub(super) fn filename(&self) -> Result<&[u8]> {
        let name = self
            .partial
            .rsplit(|byte| *byte == b'/')
            .next()
            .unwrap_or_default();
        ensure!(
            is_partial_name(name),
            "The incomplete file does not have an app-generated name"
        );
        ensure!(
            self.offset > 0 && self.offset <= self.size,
            "The saved offset is out of range"
        );
        Ok(name)
    }
}

pub(super) struct Checkpoints {
    pub(super) record: Recovery,
    digest: Sha256,
    last: std::time::Instant,
}

impl Checkpoints {
    /// Starts recording checkpoints for a source identified by `identity`. Only a resume of
    /// a record saved by an older version reads the source, to check its saved hash.
    pub(super) async fn prepare(
        input: &mut (impl AsyncRead + AsyncSeek + Unpin),
        identity: Option<SourceIdentity>,
        path: Vec<u8>,
        control: &TransferControl,
    ) -> Result<Option<Self>> {
        if control.journal.is_none() {
            return Ok(None);
        }
        // Without a size there is nothing to resume against: transfer without checkpoints.
        let Some(identity) = identity else {
            ensure!(
                control.recovery.is_none(),
                "The server no longer reports the source size, so the transfer cannot resume"
            );
            return Ok(None);
        };
        let mut record = Recovery {
            ranges: None,
            partial: path,
            offset: 0,
            prefix: [0; 32],
            source: [0; 32],
            size: identity.size,
            identity: Some(identity),
        };
        if let Some(saved) = &control.recovery {
            ensure!(
                saved.partial == record.partial && saved.size == identity.size,
                "The source or incomplete file location changed"
            );
            match saved.identity {
                Some(previous) => ensure!(
                    previous.size == identity.size
                        && previous.modified == identity.modified
                        && (previous.local.is_none() || previous.local == identity.local),
                    "The source changed since the transfer was interrupted"
                ),
                None => {
                    let (size, source) = hash_contents(input, control).await?;
                    input.rewind().await?;
                    ensure!(
                        size == saved.size && source == saved.source,
                        "The source or incomplete file location changed"
                    );
                    // The resumed transfer goes on checking the old way.
                    record.identity = None;
                    record.source = source;
                }
            }
        }
        Ok(Some(Self {
            record,
            digest: Sha256::new(),
            last: std::time::Instant::now(),
        }))
    }

    pub(super) async fn restore(
        &mut self,
        input: &mut (impl AsyncRead + AsyncSeek + Unpin),
        output: &mut (impl AsyncRead + AsyncSeek + Unpin),
        length: u64,
        saved: &Recovery,
        control: &TransferControl,
    ) -> Result<()> {
        ensure!(
            saved.ranges.is_none(),
            "A segmented checkpoint cannot be restored as a prefix"
        );
        ensure!(
            (saved.offset..=saved.size).contains(&length),
            "The incomplete file has an unexpected size"
        );
        // Size and mtime can survive replacement. Compare the current source
        // with the partial before allowing any more writes to it.
        let mut remaining = saved.offset;
        let mut buffer = vec![0; 64 * 1024];
        let mut source = vec![0; buffer.len()];
        while remaining != 0 {
            control.wait_running().await?;
            let n = remaining.min(buffer.len() as u64) as usize;
            output
                .read_exact(&mut buffer[..n])
                .await
                .context("Reading the incomplete file")?;
            if saved.identity.is_some() {
                input
                    .read_exact(&mut source[..n])
                    .await
                    .context("Reading the start of the source file")?;
                ensure!(
                    source[..n] == buffer[..n],
                    "The incomplete file no longer matches the source"
                );
            }
            self.digest.update(&buffer[..n]);
            remaining -= n as u64;
        }
        let actual: [u8; 32] = self.digest.clone().finalize().into();
        ensure!(
            actual == saved.prefix,
            "The incomplete file content changed"
        );
        input.seek(SeekFrom::Start(saved.offset)).await?;
        output.seek(SeekFrom::Start(saved.offset)).await?;
        self.record = Recovery {
            identity: self.record.identity,
            source: self.record.source,
            ..saved.clone()
        };
        Ok(())
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        self.digest.clone().finalize().into()
    }

    pub(super) fn offset(&self) -> u64 {
        self.record.offset
    }

    pub(super) fn feed(&mut self, data: &[u8]) {
        self.digest.update(data);
    }

    pub(super) fn due(&self, bytes: u64) -> bool {
        // Keep the first checkpoint early. On fast streams coalesce subsequent writes,
        // bounded by both elapsed time and the maximum amount to retransmit.
        let delta = bytes.saturating_sub(self.record.offset);
        bytes <= self.record.size
            && delta >= CHECKPOINT_BYTES
            && (self.record.offset == 0
                || delta >= 8 * CHECKPOINT_BYTES
                || self.last.elapsed() >= std::time::Duration::from_secs(2))
    }

    pub(super) async fn record(&mut self, bytes: u64, control: &TransferControl) -> Result<()> {
        let mut next = self.record.clone();
        next.offset = bytes;
        next.prefix = self.digest.clone().finalize().into();
        control
            .record(JournalEvent::Checkpoint(next.clone()))
            .await?;
        self.record = next;
        self.last = std::time::Instant::now();
        Ok(())
    }

    /// Whether the finished partial must be read back and compared with the source hash
    /// of an older record.
    pub(super) fn checks_partial(&self) -> bool {
        self.record.identity.is_none()
    }

    /// Whether the source still has the size and modification time it had at the start.
    pub(super) fn verify_source(&self, identity: SourceIdentity) -> Result<()> {
        if let Some(expected) = self.record.identity {
            ensure!(
                expected == identity,
                "The source changed while it was being transferred"
            );
        }
        Ok(())
    }

    pub(super) async fn verify_partial(
        &self,
        output: &mut (impl AsyncRead + Unpin),
        control: &TransferControl,
    ) -> Result<()> {
        let (size, digest) = hash_contents(output, control).await?;
        ensure!(
            size == self.record.size && digest == self.record.source,
            "The transferred file does not match the source"
        );
        Ok(())
    }

    pub(super) fn verify(&self, bytes: u64) -> Result<()> {
        ensure!(
            bytes == self.record.size,
            "The source changed while it was being transferred"
        );
        if self.record.identity.is_none() {
            let actual: [u8; 32] = self.digest.clone().finalize().into();
            ensure!(
                actual == self.record.source,
                "The source changed while it was being transferred"
            );
        }
        Ok(())
    }
}

pub(super) async fn hash_contents(
    input: &mut (impl AsyncRead + Unpin),
    control: &TransferControl,
) -> Result<(u64, [u8; 32])> {
    let mut digest = Sha256::new();
    let mut size = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        // The last edit comparison runs inside the non-cancellable publication phase.
        if !control.is_publishing() {
            control.wait_running().await?;
        }
        let allowed = if control.verify_download
            && !control.is_publishing()
            && let Some(throttle) = &control.throttle
        {
            throttle.grant(buffer.len()).await
        } else {
            buffer.len()
        };
        let n = input
            .read(&mut buffer[..allowed])
            .await
            .context("Reading data for verification")?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
        size += n as u64;
    }
    Ok((size, digest.finalize().into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_changed_prefix_even_with_matching_metadata() -> Result<()> {
        let mut saved = recovery("partial");
        saved.identity = Some(SourceIdentity {
            size: 2,
            modified: Some(123),
            local: None,
        });
        saved.prefix = Sha256::digest(b"a").into();
        let control = TransferControl::with_journal(|_| Ok(())).resume_from(saved.clone());
        let mut source = std::io::Cursor::new(b"bb");
        let mut partial = std::io::Cursor::new(b"a");
        let mut checks =
            Checkpoints::prepare(&mut source, saved.identity, saved.partial.clone(), &control)
                .await?
                .unwrap();
        let error = checks
            .restore(&mut source, &mut partial, 1, &saved, &control)
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "The incomplete file no longer matches the source"
        );
        Ok(())
    }

    fn recovery(partial: &str) -> Recovery {
        Recovery {
            ranges: None,
            partial: partial.as_bytes().to_vec(),
            offset: 1,
            prefix: [0; 32],
            source: [0; 32],
            size: 2,
            identity: None,
        }
    }

    #[test]
    fn checkpoint_coalescing_is_bounded() {
        let mut c = Checkpoints {
            record: recovery("name"),
            digest: Sha256::new(),
            last: std::time::Instant::now(),
        };
        c.record.size = 32 * CHECKPOINT_BYTES;
        c.record.offset = 0;
        assert!(c.due(CHECKPOINT_BYTES));
        c.record.offset = CHECKPOINT_BYTES;
        assert!(!c.due(2 * CHECKPOINT_BYTES));
        assert!(c.due(9 * CHECKPOINT_BYTES));
        c.last -= std::time::Duration::from_secs(3);
        assert!(c.due(2 * CHECKPOINT_BYTES));
    }
    #[test]
    fn accepts_only_app_generated_partial_names() {
        let id = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let name = format!(".fileclaw-{id}.part");
        assert_eq!(
            recovery(&format!("/remote/{name}")).filename().unwrap(),
            name.as_bytes()
        );
        assert!(
            recovery(&format!("/remote/.other-{id}.part"))
                .filename()
                .is_err()
        );
    }
}
