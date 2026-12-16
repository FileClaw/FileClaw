use std::env;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream};
use russh::client;
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, check_known_hosts_path};
use russh_sftp::client::{RawSftpSession, SftpSession};
use russh_sftp::protocol::{FileAttributes, FileType, SftpString};
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

pub mod browser;
pub mod files;
pub mod local;
pub mod local_names;
pub mod proxy;
pub mod throttle;
pub mod trace;
pub mod transfer;

use transfer::{DestinationPolicy, TransferControl, download_file, upload_file};

const HOST: &str = "127.0.0.1";

pub struct Fixture {
    pub directory: PathBuf,
    port: u16,
    user: String,
}

impl Fixture {
    pub fn from_env() -> Result<Self> {
        let directory = env::var_os("SFTP_FIXTURE_DIR").context("Set SFTP_FIXTURE_DIR")?;
        let port = env::var("SFTP_FIXTURE_PORT")
            .context("Set SFTP_FIXTURE_PORT")?
            .parse::<u16>()
            .context("Invalid SFTP_FIXTURE_PORT")?;
        ensure!(port >= 1024, "The fixture requires an unprivileged port");
        let user = env::var("SFTP_FIXTURE_USER").context("Set SFTP_FIXTURE_USER")?;
        ensure!(!user.is_empty(), "SFTP_FIXTURE_USER is empty");
        Ok(Self {
            directory: directory.into(),
            port,
            user,
        })
    }

    pub async fn connect(&self) -> Result<client::Handle<HostPin>> {
        tokio::time::timeout(Duration::from_secs(8), self.connect_and_authenticate())
            .await
            .context("SSH login timed out")?
    }

    async fn connect_and_authenticate(&self) -> Result<client::Handle<HostPin>> {
        let verifier = HostPin {
            port: self.port,
            known_hosts: self.directory.join("known_hosts"),
        };
        let mut ssh = client::connect(
            Arc::new(client::Config::default()),
            (HOST, self.port),
            verifier,
        )
        .await
        .context("Connecting to the fixture with its pinned host key")?;
        let key = russh::keys::load_secret_key(self.directory.join("client_key"), None)
            .context("Loading the fixture client key")?;
        let result = ssh
            .authenticate_publickey(&self.user, PrivateKeyWithHashAlg::new(Arc::new(key), None))
            .await
            .context("Authenticating with the fixture client key")?;
        ensure!(result.success(), "The fixture rejected the client key");
        Ok(ssh)
    }
}

pub struct HostPin {
    port: u16,
    known_hosts: PathBuf,
}

impl client::Handler for HostPin {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        check_known_hosts_path(HOST, self.port, key, &self.known_hosts)
            .context("Checking the host pin")
    }
}

pub async fn open_sftp(ssh: &client::Handle<HostPin>) -> Result<SftpSession> {
    open_session(ssh).await
}

/// A low-level SFTP channel, as the browser uses for everything but transfers.
pub async fn open_raw_sftp(ssh: &client::Handle<HostPin>) -> Result<RawSftpSession> {
    open_raw_session(ssh).await
}

async fn open_raw_session<H: client::Handler>(ssh: &client::Handle<H>) -> Result<RawSftpSession> {
    let channel = ssh
        .channel_open_session()
        .await
        .context("Opening SSH session channel")?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .context("Requesting SFTP subsystem")?;
    let sftp = RawSftpSession::new(channel.into_stream());
    sftp.init().await.context("Initializing SFTP")?;
    Ok(sftp)
}

async fn open_session<H: client::Handler>(ssh: &client::Handle<H>) -> Result<SftpSession> {
    let channel = ssh
        .channel_open_session()
        .await
        .context("Opening SSH session channel")?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .context("Requesting SFTP subsystem")?;
    SftpSession::new(channel.into_stream())
        .await
        .context("Initializing SFTP")
}

pub struct RemoteEntry {
    pub details: files::FileDetails,
    pub name: SftpString,
    pub kind: FileType,
    pub size: Option<u64>,
}

pub async fn list(sftp: &SftpSession) -> Result<Vec<RemoteEntry>> {
    list_at(sftp, SftpString::from(".")).await
}

async fn list_at(sftp: &SftpSession, path: SftpString) -> Result<Vec<RemoteEntry>> {
    let entries = sftp
        .read_dir(path.clone())
        .await
        .context("Reading the remote directory")?
        .map(|entry| remote_entry(entry.file_name(), &entry.metadata(), None))
        .collect();
    Ok(finish_listing(&path, entries, |path| async move {
        sftp.metadata(path)
            .await
            .is_ok_and(|attrs| attrs.file_type().is_dir())
    })
    .await)
}

pub(crate) fn remote_entry(
    name: SftpString,
    attrs: &FileAttributes,
    owner_names: Option<(String, String)>,
) -> RemoteEntry {
    RemoteEntry {
        details: files::FileDetails {
            link_to_directory: false,
            modified: attrs.mtime.map(i64::from),
            permissions: attrs.permissions,
            owner: attrs.uid.zip(attrs.gid),
            owner_names,
            items: None,
        },
        name,
        kind: attrs.file_type(),
        size: attrs.size,
    }
}

/// Marks links to folders and sorts the entries by name. `is_folder` follows a link.
pub(crate) async fn finish_listing<F: Future<Output = bool>>(
    path: &SftpString,
    mut entries: Vec<RemoteEntry>,
    is_folder: impl Fn(SftpString) -> F,
) -> Vec<RemoteEntry> {
    // READDIR describes the link itself. Ask only for target metadata, in parallel,
    // with a shared deadline so a slow or broken link cannot block the listing.
    let links: Vec<_> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.kind.is_symlink() && files::is_basename(entry.name.as_bytes()))
        .map(|(index, entry)| (index, path.join(&entry.name)))
        .collect();
    let mut lookups = stream::iter(links)
        .map(|(index, path)| {
            let folder = is_folder(path);
            async move { (index, folder.await) }
        })
        .buffer_unordered(12);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Some((index, folder))) = tokio::time::timeout_at(deadline, lookups.next()).await {
        entries[index].details.link_to_directory = folder;
    }
    entries.sort_by(|left, right| left.name.as_bytes().cmp(right.name.as_bytes()));
    entries
}

pub async fn round_trip(sftp: &SftpSession, source: &Path) -> Result<u64> {
    let directory = tempfile::tempdir().context("Creating a local fixture scratch directory")?;
    let download = directory.path().join("download");
    let remote_name = SftpString::from(format!(".fileclaw-{}", Uuid::new_v4()));
    let uploaded = upload_file(
        sftp,
        source,
        &remote_name,
        DestinationPolicy::KeepExisting,
        &TransferControl::default(),
    )
    .await?;

    let result = async {
        let downloaded = download_file(
            sftp,
            &remote_name,
            &download,
            DestinationPolicy::KeepExisting,
            &TransferControl::default(),
        )
        .await?;
        ensure!(uploaded == downloaded, "Transfer lengths differ");
        let input = File::open(source).await?;
        let output = File::open(&download).await?;
        verify_bytes(input, output, uploaded).await?;
        Ok(uploaded)
    }
    .await;

    let cleanup = sftp
        .remove_file(remote_name)
        .await
        .context("Removing the remote scratch file");
    match (result, cleanup) {
        (Ok(bytes), Ok(())) => Ok(bytes),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup_error)) => Err(error.context(cleanup_error)),
    }
}

async fn verify_bytes(mut input: File, mut download: File, mut remaining: u64) -> Result<()> {
    let mut expected = [0; 8192];
    let mut actual = [0; 8192];
    while remaining > 0 {
        let count = remaining.min(expected.len() as u64) as usize;
        input.read_exact(&mut expected[..count]).await?;
        download.read_exact(&mut actual[..count]).await?;
        ensure!(
            actual[..count] == expected[..count],
            "Downloaded bytes differ from the source"
        );
        remaining -= count as u64;
    }
    ensure!(
        input.read(&mut expected).await? == 0,
        "Upload source length changed"
    );
    ensure!(
        download.read(&mut actual).await? == 0,
        "Download has trailing bytes"
    );
    Ok(())
}
