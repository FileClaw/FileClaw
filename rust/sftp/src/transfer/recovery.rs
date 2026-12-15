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
    pub prefix: [u8; 32],
    pub source: [u8; 32],
    pub size: u64,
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
    pub(super) async fn prepare(
        input: &mut (impl AsyncRead + AsyncSeek + Unpin),
        path: Vec<u8>,
        control: &TransferControl,
    ) -> Result<Option<Self>> {
        if control.journal.is_none() {
            return Ok(None);
        }
        let (size, source) = hash_contents(input, control).await?;
        input.rewind().await?;
        if let Some(saved) = &control.recovery {
            ensure!(
                saved.partial == path && saved.size == size && saved.source == source,
                "The source or saved partial location changed"
            );
        }
        Ok(Some(Self {
            record: Recovery {
                partial: path,
                offset: 0,
                prefix: [0; 32],
                source,
                size,
            },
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
        let mut remaining = saved.offset;
        let mut buffer = vec![0; 64 * 1024];
        let mut source = vec![0; buffer.len()];
        while remaining != 0 {
            control.wait_running().await?;
            let n = remaining.min(buffer.len() as u64) as usize;
            output
                .read_exact(&mut buffer[..n])
                .await
                .context("Reading the saved partial")?;
            input
                .read_exact(&mut source[..n])
                .await
                .context("Reading the source prefix")?;
            ensure!(
                buffer[..n] == source[..n],
                "The saved partial content changed or no longer matches the source prefix"
            );
            self.digest.update(&buffer[..n]);
            remaining -= n as u64;
        }
        let actual: [u8; 32] = self.digest.clone().finalize().into();
        ensure!(actual == saved.prefix, "The saved partial content changed");
        input.seek(SeekFrom::Start(saved.offset)).await?;
        output.seek(SeekFrom::Start(saved.offset)).await?;
        self.record = saved.clone();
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
        let actual: [u8; 32] = self.digest.clone().finalize().into();
        ensure!(
            bytes == self.record.size && actual == self.record.source,
            "The source changed while it was being transferred"
        );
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
