use std::env;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream};
use russh::client;
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, check_known_hosts_path};
use russh_sftp::client::{RawSftpSession, SftpSession};
pub use russh_sftp::protocol::FileType;
use russh_sftp::protocol::{FileAttributes, SftpString};
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

pub mod browser;
pub mod deletion;
mod errors;
pub use errors::{error_message, may_connect_later};
pub mod files;
pub mod local;
pub mod local_names;
pub mod permissions;
pub mod proxy;
mod replies;
pub mod throttle;
pub mod trace;
pub mod transfer;

use replies::{Replies, Watched};
use transfer::{DestinationPolicy, TransferControl, download_file, upload_file};

const HOST: &str = "127.0.0.1";

// A sleeping disk answers only once it is up, which takes 10 to 20 seconds, and a folder
// that spans several disks may wake them one after another. So a slow reply is no error:
// the keepalives of `transfer_transport` find out whether the server is gone. These limits
// only end the wait for a server that is there but never answers.
const REPLY_LIMIT: Duration = Duration::from_secs(120);
/// Nobody may be there to start a transfer again, and unlike a file operation in a panel
/// it can be cancelled at any time.
const TRANSFER_REPLY_LIMIT: Duration = Duration::from_secs(600);

// Mirror OpenSSH's client order: post-quantum hybrid first, then curve25519,
// NIST ECDH and finite-field DH for older servers. SHA-1 methods stay off.
const KEX_ORDER: &[russh::kex::Name] = &[
    russh::kex::MLKEM768X25519_SHA256,
    russh::kex::CURVE25519,
    russh::kex::CURVE25519_PRE_RFC_8731,
    russh::kex::ECDH_SHA2_NISTP256,
    russh::kex::ECDH_SHA2_NISTP384,
    russh::kex::ECDH_SHA2_NISTP521,
    russh::kex::DH_GEX_SHA256,
    russh::kex::DH_G16_SHA512,
    russh::kex::DH_G18_SHA512,
    russh::kex::DH_G14_SHA256,
    russh::kex::DH_G15_SHA512,
    russh::kex::DH_G17_SHA512,
    russh::kex::EXTENSION_SUPPORT_AS_CLIENT,
    russh::kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
];

fn ssh_algorithms() -> russh::Preferred {
    // russh also accepts host keys signed as `ssh-rsa`, which uses SHA-1.
    let sha1_rsa = russh::keys::Algorithm::Rsa { hash: None };
    let mut host_keys = russh::Preferred::DEFAULT.key.into_owned();
    host_keys.retain(|algorithm| *algorithm != sha1_rsa);
    russh::Preferred {
        kex: KEX_ORDER.into(),
        key: host_keys.into(),
        ..russh::Preferred::DEFAULT
    }
}

// Keep enough receive credit for a full read pipeline (~4 MiB) while
// the peer waits for the half-window replenishment to arrive.
fn transfer_transport() -> client::Config {
    let mut config = client::Config::default();
    config.window_size = 8 * 1024 * 1024;
    config.preferred = ssh_algorithms();
    // Ends a connection on which nothing at all has arrived for a minute.
    config.keepalive_interval = Some(Duration::from_secs(15));
    config.keepalive_max = 3;
    config
}

fn transfer_config(channel_open: Duration) -> russh_sftp::client::Config {
    // At 1 Gbit/s, the default 512 KiB write pipeline covers about 4 ms.
    // Avoid the measured cost of a deeper queue on low-latency links.
    // At most 2 MiB of outstanding write payload per open file. Keep the
    // conservative 32 KiB framing and honor smaller server limits.
    russh_sftp::client::Config {
        max_concurrent_writes: if channel_open < Duration::from_millis(4) {
            16
        } else {
            64
        },
        request_timeout_secs: TRANSFER_REPLY_LIMIT.as_secs(),
        ..Default::default()
    }
}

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

    /// Exercise the desktop login path with the disposable server's exact key.
    pub async fn browser(&self) -> Result<Arc<browser::BrowserSession>> {
        use browser::{Authentication, BrowserSession, Endpoint, Prompt, TrustDecision};
        let endpoint = Endpoint::parse(HOST, &self.user, &self.port.to_string())?;
        let pin = russh::keys::load_public_key(self.directory.join("host_key.pub"))?
            .fingerprint(russh::keys::HashAlg::Sha256)
            .to_string();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(prompt) = rx.recv().await {
                if let Prompt::HostKey {
                    fingerprint,
                    answer,
                    ..
                } = prompt
                {
                    let _ = answer.send(if fingerprint == pin {
                        TrustDecision::Once
                    } else {
                        TrustDecision::Reject
                    });
                }
            }
        });
        Ok(Arc::new(
            BrowserSession::connect(
                endpoint,
                Authentication::KeyFile(self.directory.join("client_key")),
                self.directory.join("pins"),
                tx,
            )
            .await?,
        ))
    }

    pub async fn connect(&self) -> Result<client::Handle<HostPin>> {
        self.connect_with_config(transfer_transport()).await
    }

    pub async fn connect_with_config(
        &self,
        config: client::Config,
    ) -> Result<client::Handle<HostPin>> {
        tokio::time::timeout(
            Duration::from_secs(8),
            self.connect_and_authenticate(config),
        )
        .await
        .context("SSH login timed out")?
    }

    async fn connect_and_authenticate(
        &self,
        config: client::Config,
    ) -> Result<client::Handle<HostPin>> {
        let verifier = HostPin {
            port: self.port,
            known_hosts: self.directory.join("known_hosts"),
        };
        let mut ssh = client::connect(Arc::new(config), (HOST, self.port), verifier)
            .await
            .context("Connecting to the fixture with its pinned host key")?;
        let key = russh::keys::load_secret_key(self.directory.join("client_key"), None)
            .context("Loading the fixture client key")?;
        let result = ssh
            .authenticate_publickey(
                &self.user,
                PrivateKeyWithHashAlg::new(Arc::new(key), Some(russh::keys::HashAlg::Sha256)),
            )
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
    open_session(ssh, Arc::default()).await
}

/// A low-level SFTP channel, as the browser uses for everything but transfers.
pub async fn open_raw_sftp(ssh: &client::Handle<HostPin>) -> Result<RawSftpSession> {
    open_raw_session(ssh).await
}

async fn open_raw_session<H: client::Handler>(ssh: &client::Handle<H>) -> Result<RawSftpSession> {
    raw_session(ssh, REPLY_LIMIT, Arc::default()).await
}

/// A low-level channel for one of the connections of a parallel transfer.
async fn open_transfer_channel<H: client::Handler>(
    ssh: &client::Handle<H>,
    replies: Arc<Replies>,
) -> Result<RawSftpSession> {
    raw_session(ssh, TRANSFER_REPLY_LIMIT, replies).await
}

async fn raw_session<H: client::Handler>(
    ssh: &client::Handle<H>,
    limit: Duration,
    replies: Arc<Replies>,
) -> Result<RawSftpSession> {
    let channel = ssh
        .channel_open_session()
        .await
        .context("Opening SSH session channel")?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .context("Requesting SFTP subsystem")?;
    let config = russh_sftp::client::Config {
        request_timeout_secs: limit.as_secs(),
        ..Default::default()
    };
    let stream = Watched::new(channel.into_stream(), replies);
    let sftp = RawSftpSession::new_with_config(stream, config);
    sftp.init().await.context("Initializing SFTP")?;
    Ok(sftp)
}

async fn open_session<H: client::Handler>(
    ssh: &client::Handle<H>,
    replies: Arc<Replies>,
) -> Result<SftpSession> {
    let started = std::time::Instant::now();
    let channel = ssh
        .channel_open_session()
        .await
        .context("Opening SSH session channel")?;
    let config = transfer_config(started.elapsed());
    log::debug!(
        "Transfer channel allows {} outstanding writes",
        config.max_concurrent_writes
    );
    channel
        .request_subsystem(true, "sftp")
        .await
        .context("Requesting SFTP subsystem")?;
    SftpSession::new_with_config(Watched::new(channel.into_stream(), replies), config)
        .await
        .context("Initializing SFTP")
}

#[derive(PartialEq)]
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
        sftp.metadata(path).await.ok()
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
            target_permissions: None,
            owner: attrs.uid.zip(attrs.gid),
            owner_names,
            items: None,
        },
        name,
        kind: attrs.file_type(),
        size: attrs.size,
    }
}

/// Adds what links point to and sorts the entries by name. `target` follows a link.
pub(crate) async fn finish_listing<F: Future<Output = Option<FileAttributes>>>(
    path: &SftpString,
    mut entries: Vec<RemoteEntry>,
    target: impl Fn(SftpString) -> F,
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
            let found = target(path);
            async move { (index, found.await) }
        })
        .buffer_unordered(12);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Some((index, found))) = tokio::time::timeout_at(deadline, lookups.next()).await {
        if let Some(attrs) = found {
            entries[index].details.link_to_directory = attrs.file_type().is_dir();
            entries[index].details.target_permissions = attrs.permissions;
        }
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

#[cfg(test)]
mod pipeline_tests {
    use super::*;
    use russh_sftp::protocol::{Data, Handle, OpenFlags, SftpHandle, Status, StatusCode};
    use tokio::io::AsyncWriteExt;
    use tokio::sync::Notify;

    #[test]
    fn write_depth_tracks_channel_open_latency() {
        assert_eq!(
            transfer_config(Duration::from_millis(1)).max_concurrent_writes,
            16
        );
        assert_eq!(
            transfer_config(Duration::from_millis(4)).max_concurrent_writes,
            64
        );
    }

    struct Server(Arc<Notify>);

    impl russh_sftp::server::Handler for Server {
        type Error = StatusCode;

        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }

        async fn open(
            &mut self,
            id: u32,
            path: SftpString,
            _: OpenFlags,
            _: FileAttributes,
        ) -> Result<Handle, StatusCode> {
            Ok(Handle {
                id,
                handle: path.into(),
            })
        }

        async fn read(
            &mut self,
            id: u32,
            _: SftpHandle,
            offset: u64,
            len: u32,
        ) -> Result<Data, StatusCode> {
            if offset >= 100_003 {
                return Err(StatusCode::Eof);
            }
            let end = (offset + u64::from(len.min(4093))).min(100_003);
            Ok(Data {
                id,
                data: (offset..end).map(|i| i as u8).collect(),
            })
        }

        async fn write(
            &mut self,
            _: u32,
            _: SftpHandle,
            _: u64,
            data: Vec<u8>,
        ) -> Result<Status, StatusCode> {
            assert!(data.len() <= 32768);
            self.0.notified().await;
            Err(StatusCode::PermissionDenied)
        }
    }

    async fn session(block: Arc<Notify>, latency_ms: u64) -> Result<SftpSession> {
        let (client, server) = tokio::io::duplex(8192);
        tokio::spawn(russh_sftp::server::run(server, Server(block)));
        Ok(
            SftpSession::new_with_config(
                client,
                transfer_config(Duration::from_millis(latency_ms)),
            )
            .await?,
        )
    }

    #[tokio::test]
    async fn pipeline_handles_short_reads_and_final_tail() -> Result<()> {
        let sftp = session(Arc::default(), 20).await?;
        let mut file = sftp.open("small chunks").await?;
        let mut data = Vec::new();
        file.read_to_end(&mut data).await?;
        assert!(data.iter().copied().eq((0..100_003).map(|i| i as u8)));
        Ok(())
    }

    #[tokio::test]
    async fn pipeline_is_bounded_and_surfaces_delayed_rejection() -> Result<()> {
        use futures_util::FutureExt;
        for (latency, depth) in [(1, 16), (20, 64)] {
            let block = Arc::new(Notify::new());
            let sftp = session(block.clone(), latency).await?;
            let mut file = sftp.create("denied").await?;
            // Withhold acknowledgements. Each poll accepts one bounded frame
            // until the configured depth, then waits for the oldest reply.
            let chunk = vec![0; 65536];
            for _ in 0..depth {
                let sent = file
                    .write(&chunk)
                    .now_or_never()
                    .expect("pipeline stalled early")?;
                assert!((1..=32768).contains(&sent));
            }
            assert!(file.write(&chunk).now_or_never().is_none());
            block.notify_one();
            let err = file.flush().await.unwrap_err();
            assert!(err.to_string().contains("Permission"), "{err}");
        }
        Ok(())
    }
}

#[test]
fn sha1_signatures_are_never_offered() {
    let algorithms = ssh_algorithms();
    let host_keys: Vec<_> = algorithms.key.iter().map(|key| key.to_string()).collect();
    assert!(!host_keys.contains(&"ssh-rsa".to_owned()));
    for expected in [
        "ssh-ed25519",
        "ecdsa-sha2-nistp256",
        "rsa-sha2-512",
        "rsa-sha2-256",
    ] {
        assert!(host_keys.contains(&expected.to_owned()), "{expected}");
    }
    let kex = algorithms.kex.iter().map(|name| name.as_ref());
    let mac = algorithms.mac.iter().map(|name| name.as_ref());
    assert!(!kex.chain(mac).any(|name| name.contains("sha1")));
}
