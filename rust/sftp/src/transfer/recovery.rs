use std::io::SeekFrom;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};
use uuid::Uuid;

use super::{JournalEvent, TransferControl};

const CHECKPOINT_BYTES: u64 = 1024 * 1024;

#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct Recovery {
    pub partial: Vec<u8>,
    pub offset: u64,
    /// SHA-256 of the partial's first `offset` bytes.
    pub prefix: [u8; 32],
    /// SHA-256 of the whole source, in records saved before [`Self::identity`] existed.
    /// Unused once `identity` is set.
    pub source: [u8; 32],
    pub size: u64,
    /// The source's size and modification time when the transfer began. A resume goes on
    /// only while both still match, so the source is not read in advance. Older records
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
}

impl Recovery {
    pub(super) fn filename(&self) -> Result<&[u8]> {
        let name = self
            .partial
            .rsplit(|byte| *byte == b'/')
            .next()
            .unwrap_or_default();
        let token = name
            .strip_prefix(b".fileclaw-")
            .and_then(|name| name.strip_suffix(b".part"))
            .context("The saved partial does not have an app-generated name")?;
        Uuid::try_parse_ascii(token).context("The saved partial has an invalid ID")?;
        ensure!(
            self.offset > 0 && self.offset <= self.size,
            "The saved offset is out of range"
        );
        Ok(name)
    }
}

pub(super) struct Checkpoints {
    record: Recovery,
    digest: Sha256,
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
                "The source or saved partial location changed"
            );
            match saved.identity {
                Some(previous) => ensure!(
                    previous == identity,
                    "The source changed since the transfer was interrupted"
                ),
                None => {
                    let (size, source) = hash_contents(input, control).await?;
                    input.rewind().await?;
                    ensure!(
                        size == saved.size && source == saved.source,
                        "The source or saved partial location changed"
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
            (saved.offset..=saved.size).contains(&length),
            "The partial length is outside the saved range"
        );
        // The partial must still hold what was recorded. The source is not read again: its
        // identity was checked in `prepare`.
        let mut remaining = saved.offset;
        let mut buffer = vec![0; 64 * 1024];
        while remaining != 0 {
            control.wait_running().await?;
            let n = remaining.min(buffer.len() as u64) as usize;
            output
                .read_exact(&mut buffer[..n])
                .await
                .context("Reading the saved partial")?;
            self.digest.update(&buffer[..n]);
            remaining -= n as u64;
        }
        let actual: [u8; 32] = self.digest.clone().finalize().into();
        ensure!(actual == saved.prefix, "The saved partial content changed");
        input.seek(SeekFrom::Start(saved.offset)).await?;
        output.seek(SeekFrom::Start(saved.offset)).await?;
        self.record = Recovery {
            identity: self.record.identity,
            source: self.record.source,
            ..saved.clone()
        };
        Ok(())
    }

    pub(super) fn offset(&self) -> u64 {
        self.record.offset
    }

    pub(super) fn feed(&mut self, data: &[u8]) {
        self.digest.update(data);
    }

    pub(super) fn due(&self, bytes: u64) -> bool {
        bytes.saturating_sub(self.record.offset) >= CHECKPOINT_BYTES && bytes <= self.record.size
    }

    pub(super) async fn record(&mut self, bytes: u64, control: &TransferControl) -> Result<()> {
        let mut next = self.record.clone();
        next.offset = bytes;
        next.prefix = self.digest.clone().finalize().into();
        control
            .record(JournalEvent::Checkpoint(next.clone()))
            .await?;
        self.record = next;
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
            "The completed partial does not match the verified source"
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

async fn hash_contents(
    input: &mut (impl AsyncRead + Unpin),
    control: &TransferControl,
) -> Result<(u64, [u8; 32])> {
    let mut digest = Sha256::new();
    let mut size = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        control.wait_running().await?;
        let n = input
            .read(&mut buffer)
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
    use super::Recovery;

    fn recovery(partial: &str) -> Recovery {
        Recovery {
            partial: partial.as_bytes().to_vec(),
            offset: 1,
            prefix: [0; 32],
            source: [0; 32],
            size: 2,
            identity: None,
        }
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
