mod deletion;
mod helpers;
pub(crate) use helpers::{Helper, KeyMismatch};
mod keys;
pub use keys::{KeyPreferences, inspect_private_key};
mod permissions;
pub use permissions::PermissionChange;
mod search;
pub use search::{Found, MAX_FOUND, SearchEnd, SearchEvent, SearchOutcome, SearchRequest};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::net::Ipv6Addr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use futures_util::stream::{FuturesOrdered, StreamExt};
use russh::client;
use russh::keys::{HashAlg, PublicKey, PublicKeyOrCertificate};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::{RawSftpSession, SftpSession};
pub use russh_sftp::protocol::SftpString as RemotePath;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::errors::{no_reply, tidy};
use crate::files::{EntryKind, FileChange, owner_from_longname, require_basename};
use crate::proxy::ProxyKind;
use crate::replies::Replies;
use crate::trace::{Level, SessionMark, Trace};
use crate::transfer::{
    DestinationPolicy, FileStamp, TransferControl, TransferIssue, TransferPaths, TransferRequest,
    TransferResult,
};
use crate::{
    REPLY_LIMIT, RemoteEntry, finish_listing, open_raw_session, open_session,
    open_transfer_channel, remote_entry,
};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Hash, Serialize)]
pub struct Endpoint {
    host: String,
    port: u16,
    user: String,
}

impl Endpoint {
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn parse(address: &str, user: &str, port_field: &str) -> Result<Self> {
        let address = address.trim();
        let user = user.trim();
        ensure!(
            !user.is_empty() && !user.chars().any(char::is_control),
            "Enter a valid username"
        );
        let address = match address.split_once("://") {
            Some((scheme, address)) if scheme.eq_ignore_ascii_case("sftp") => address,
            Some(_) => bail!("Only sftp:// addresses are supported"),
            None => address,
        };
        let (host, inline_port) = if let Some(bracketed) = address.strip_prefix('[') {
            let (literal, suffix) = bracketed
                .split_once(']')
                .context("Close the IPv6 address with ]")?;
            let host = literal
                .parse::<Ipv6Addr>()
                .context("Invalid IPv6 address")?
                .to_string();
            let port = if suffix.is_empty() {
                None
            } else {
                Some(parse_port(
                    suffix
                        .strip_prefix(':')
                        .context("Expected a port after ]")?,
                )?)
            };
            (host, port)
        } else if let Ok(ip) = address.parse::<Ipv6Addr>() {
            (ip.to_string(), None)
        } else {
            let (hostname, port) = match address.split_once(':') {
                Some((host, port)) => (host, Some(parse_port(port)?)),
                None => (address, None),
            };
            let labels = hostname.strip_suffix('.').unwrap_or(hostname);
            ensure!(
                !labels.is_empty()
                    && labels.len() <= 253
                    && labels.split('.').all(|label| {
                        !label.is_empty()
                            && label.len() <= 63
                            && !label.starts_with('-')
                            && !label.ends_with('-')
                            && label
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    }),
                "Enter a valid hostname or IP address"
            );
            (hostname.to_ascii_lowercase(), port)
        };
        let field_port = if port_field.trim().is_empty() {
            None
        } else {
            Some(parse_port(port_field.trim())?)
        };
        ensure!(
            inline_port
                .zip(field_port)
                .is_none_or(|(inline, field)| inline == field),
            "The two ports differ"
        );
        Ok(Self {
            host,
            port: inline_port.or(field_port).unwrap_or(22),
            user: user.into(),
        })
    }

    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn pin_path(&self, store: &Path) -> PathBuf {
        // A DNS name can reach 253 bytes. Split it so each file name stays within NAME_MAX.
        let mut path = store.to_path_buf();
        let mut label = String::new();
        for chunk in self.host.as_bytes().chunks(60) {
            label.clear();
            for byte in chunk {
                use std::fmt::Write as _;
                let _ = write!(label, "{byte:02x}");
            }
            path.push(&label);
        }
        path.join(format!("{}.pub", self.port))
    }
}

pub struct SavedHostKey {
    pub address: String,
    pub algorithm: String,
    pub fingerprint: String,
}

pub fn saved_host_keys(store: &Path) -> Result<(Vec<SavedHostKey>, usize)> {
    let mut keys = Vec::new();
    let mut unreadable = 0;
    let mut pending = vec![(store.to_path_buf(), Vec::new())];
    while let Some((directory, prefix)) = pending.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if directory == store && error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) if directory == store => {
                return Err(error).context("Reading saved host keys");
            }
            Err(_) => {
                unreadable += 1;
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                unreadable += 1;
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                unreadable += 1;
                continue;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let path = entry.path();
            if kind.is_dir()
                && prefix.len() < 253
                && name.len() <= 120
                && name.len() % 2 == 0
                && name.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                let mut host = prefix.clone();
                host.extend(name.as_bytes().as_chunks::<2>().0.iter().map(|pair| {
                    let hex = str::from_utf8(pair).expect("ASCII digits");
                    u8::from_str_radix(hex, 16).expect("validated hexadecimal")
                }));
                if host.len() <= 253 {
                    pending.push((path, host));
                }
            } else if kind.is_file()
                && let Some(port) = name.strip_suffix(".pub")
            {
                let Ok(host) = str::from_utf8(&prefix) else {
                    continue;
                };
                let Ok(endpoint) = Endpoint::parse(host, "host-key-review", port) else {
                    continue;
                };
                if path != endpoint.pin_path(store) {
                    continue;
                }
                match read_optional_pin(&path) {
                    Ok(Some(key)) => keys.push(SavedHostKey {
                        address: endpoint.address(),
                        algorithm: key.algorithm().to_string(),
                        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
                    }),
                    Ok(None) => {}
                    Err(_) => unreadable += 1,
                }
            }
        }
    }
    keys.sort_by(|left, right| left.address.cmp(&right.address));
    Ok((keys, unreadable))
}

fn parse_port(value: &str) -> Result<u16> {
    ensure!(
        !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()),
        "Enter a port from 1 to 65535"
    );
    let port = value
        .parse::<u16>()
        .context("Enter a port from 1 to 65535")?;
    ensure!(port != 0, "Enter a port from 1 to 65535");
    Ok(port)
}

#[derive(Clone)]
pub enum Authentication {
    Password,
    KeyFile(PathBuf),
}

#[derive(Clone, Copy)]
pub enum TrustDecision {
    Reject,
    Once,
    Save,
    Replace,
}

impl Drop for Secret {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.value);
    }
}
pub struct Secret {
    pub value: String,
    pub from_wallet: bool,
}

pub enum Prompt {
    HostKey {
        address: String,
        algorithm: String,
        fingerprint: String,
        saved_fingerprint: Option<String>,
        /// The key belongs to the SSH proxy (jump host), not to the SFTP server.
        proxy: bool,
        answer: oneshot::Sender<TrustDecision>,
    },
    Secret {
        is_passphrase: bool,
        key_name: Option<String>,
        verified_fingerprint: Option<String>,
        retry: bool,
        answer: oneshot::Sender<Option<Secret>>,
    },
    Authenticating,
}

struct HostVerifier {
    address: String,
    path: PathBuf,
    accepted: Arc<OnceLock<PublicKey>>,
    prompts: mpsc::UnboundedSender<Prompt>,
    proxy: bool,
}

impl HostVerifier {
    fn new(
        endpoint: &Endpoint,
        trust_store: &Path,
        prompts: &mpsc::UnboundedSender<Prompt>,
        proxy: bool,
    ) -> Self {
        Self {
            address: endpoint.address(),
            path: endpoint.pin_path(trust_store),
            accepted: Arc::new(OnceLock::new()),
            prompts: prompts.clone(),
            proxy,
        }
    }

    fn who(&self) -> &'static str {
        if self.proxy { "SSH proxy" } else { "SSH" }
    }
}

impl client::Handler for HostVerifier {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, presented: &PublicKeyOrCertificate) -> Result<bool> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else {
            bail!("Unexpected SSH host certificate");
        };
        // A rekey must present the same key as the original handshake, even for Trust Once.
        if let Some(accepted) = self.accepted.get() {
            if accepted.key_data() != key.key_data() {
                return Err(KeyMismatch.into());
            }
            return Ok(true);
        }
        let saved = read_optional_pin(&self.path)?;
        if !saved.as_ref().is_some_and(|saved| same_key(saved, key)) {
            let (answer, response) = oneshot::channel();
            self.prompts
                .send(Prompt::HostKey {
                    address: self.address.clone(),
                    algorithm: key.algorithm().to_string(),
                    fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
                    saved_fingerprint: saved
                        .as_ref()
                        .map(|saved| saved.fingerprint(HashAlg::Sha256).to_string()),
                    proxy: self.proxy,
                    answer,
                })
                .map_err(|_| anyhow::anyhow!("Connection cancelled"))?;
            match (
                saved.as_ref(),
                response.await.unwrap_or(TrustDecision::Reject),
            ) {
                (Some(previous), TrustDecision::Replace) => {
                    write_pin(&self.path, key, Some(previous))?
                }
                (Some(_), _) => {
                    bail!(
                        "The saved {} host key has changed. Authentication was blocked.",
                        self.who()
                    )
                }
                (None, TrustDecision::Once) => {
                    if let Some(saved) = read_optional_pin(&self.path)? {
                        ensure!(
                            same_key(&saved, key),
                            "A different host key was saved while this dialog was open"
                        );
                    }
                }
                (None, TrustDecision::Save) => write_pin(&self.path, key, None)?,
                (None, _) if self.proxy => bail!("The SSH proxy host key was rejected"),
                (None, _) => bail!("Server host key was rejected"),
            }
        }
        let _ = self.accepted.set(key.clone());
        Ok(true)
    }
}

fn read_optional_pin(path: &Path) -> Result<Option<PublicKey>> {
    match fs::read_to_string(path) {
        Ok(saved) => PublicKey::from_openssh(saved.trim())
            .map(Some)
            .context("Invalid saved SSH host key"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("Reading the saved SSH host key"),
    }
}

fn same_key(left: &PublicKey, right: &PublicKey) -> bool {
    left.key_data() == right.key_data()
}

fn write_pin(path: &Path, key: &PublicKey, previous: Option<&PublicKey>) -> Result<()> {
    persist_pin(path, key, previous, |parent| {
        fs::File::open(parent)?
            .sync_all()
            .context("Flushing the SSH trust directory")
    })
}
fn persist_pin(
    path: &Path,
    key: &PublicKey,
    previous: Option<&PublicKey>,
    sync: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let parent = path.parent().context("Missing trust directory")?;
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(parent)
        .context("Creating the SSH trust directory")?;
    // Keep a stable lock inode so concurrent instances serialize updates to this endpoint.
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path.with_extension("lock"))
        .context("Opening the SSH host key lock")?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .context("Locking the saved SSH host key")?;
    if let Some(previous) = previous {
        let current = read_optional_pin(path)?;
        ensure!(
            current
                .as_ref()
                .is_some_and(|current| same_key(current, previous)),
            "The saved SSH host key was updated while this dialog was open. Reconnect and verify it again."
        );
    }
    let mut pending =
        tempfile::NamedTempFile::new_in(parent).context("Creating a temporary host pin")?;
    writeln!(pending, "{}", key.to_openssh()?).context("Writing the host pin")?;
    pending
        .as_file()
        .sync_all()
        .context("Flushing the host pin")?;
    if previous.is_some() {
        pending
            .persist(path)
            .map_err(|error| error.error)
            .context("Replacing the saved SSH host key")?;
        return sync(parent);
    }
    match pending.persist_noclobber(path) {
        Ok(_) => sync(parent),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            let current = read_optional_pin(path)?;
            ensure!(
                current
                    .as_ref()
                    .is_some_and(|current| same_key(current, key)),
                "A different host key was saved while this dialog was open"
            );
            Ok(())
        }
        Err(error) => Err(error.error).context("Saving the SSH host key"),
    }
}

#[derive(Clone)]
pub struct DialOptions {
    timeout: Duration,
    retries: u8,
    proxy: Option<crate::proxy::Proxy>,
    /// Set when the proxy settings are unusable. Connections then fail rather than bypass the proxy.
    proxy_error: Option<String>,
    /// Keys an SSH proxy tries when it has no password: the agent and key files from Settings.
    proxy_keys: KeyPreferences,
    jump_pin: Option<PublicKey>,
    /// Where the connection reports what it does (Settings → Debug).
    trace: Trace,
}

/// The tunnel a connection's SSH session runs over: a TCP socket or a forwarded channel.
pub trait Tunnel: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Tunnel for T {}

struct Dialed {
    jump_pin: Option<PublicKey>,
    stream: Box<dyn Tunnel>,
    /// The SSH proxy session that carries `stream`; it must outlive the SFTP session.
    jump: Option<client::Handle<HostVerifier>>,
}

impl DialOptions {
    pub fn new(seconds: i32, retries: i32) -> Result<Self> {
        ensure!(
            (3..=60).contains(&seconds),
            "Connection timeout must be 3–60 seconds"
        );
        ensure!((0..=3).contains(&retries), "Choose 0–3 connection retries");
        Ok(Self {
            timeout: Duration::from_secs(seconds as u64),
            retries: retries as u8,
            proxy: None,
            proxy_error: None,
            proxy_keys: KeyPreferences::default(),
            jump_pin: None,
            trace: Trace::default(),
        })
    }

    /// Routes new connections through `proxy`, or connects directly with `None`.
    pub fn with_proxy(mut self, proxy: Option<crate::proxy::Proxy>) -> Self {
        self.proxy = proxy;
        self.proxy_error = None;
        self
    }

    /// Blocks new connections with `message` until valid proxy settings arrive.
    pub fn with_proxy_error(mut self, message: String) -> Self {
        self.proxy = None;
        self.proxy_error = Some(message);
        self
    }

    /// Keeps the proxy settings of `other`.
    pub fn with_proxy_of(mut self, other: &Self) -> Self {
        self.proxy = other.proxy.clone();
        self.proxy_error = other.proxy_error.clone();
        self
    }

    /// The agent and key files an SSH proxy tries when no proxy password is set.
    pub fn with_proxy_keys(mut self, keys: KeyPreferences) -> Self {
        self.proxy_keys = keys;
        self
    }

    /// Reports this connection's steps to `trace`.
    pub fn with_trace(mut self, trace: Trace) -> Self {
        self.trace = trace;
        self
    }

    pub fn proxy(&self) -> Option<&crate::proxy::Proxy> {
        self.proxy.as_ref()
    }

    async fn connect(
        &self,
        endpoint: &Endpoint,
        trust_store: &Path,
        prompts: &mpsc::UnboundedSender<Prompt>,
    ) -> Result<Dialed> {
        if let Some(message) = &self.proxy_error {
            anyhow::bail!("Proxy settings · {message}");
        }
        let trace = &self.trace;
        match &self.proxy {
            Some(proxy) if proxy.kind() == ProxyKind::Ssh => {
                trace.log(Level::Info, "Trace:", || {
                    format!("Connecting to the SSH proxy at {}", proxy.address())
                });
                let socket = self
                    .retry(|| async {
                        tokio::time::timeout(
                            self.timeout,
                            tokio::net::TcpStream::connect((proxy.host(), proxy.port())),
                        )
                        .await
                        .with_context(|| {
                            format!(
                                "The SSH proxy at {} timed out after {} seconds",
                                proxy.address(),
                                self.timeout.as_secs()
                            )
                        })?
                        .with_context(|| {
                            format!("Could not reach the proxy at {}", proxy.address())
                        })
                    })
                    .await?;
                self.jump(proxy, socket, endpoint, trust_store, prompts)
                    .await
            }
            // The limit covers reaching the proxy and its tunnel to the server.
            Some(proxy) => self
                .retry(|| async {
                    trace.log(Level::Info, "Trace:", || {
                        format!(
                            "Connecting to {} through the {:?} proxy at {}",
                            endpoint.address(),
                            proxy.kind(),
                            proxy.address()
                        )
                    });
                    tokio::time::timeout(self.timeout, proxy.connect(&endpoint.host, endpoint.port))
                        .await
                        .with_context(|| {
                            format!(
                                "The proxy at {} timed out after {} seconds",
                                proxy.address(),
                                self.timeout.as_secs()
                            )
                        })?
                })
                .await
                .map(|stream| Dialed {
                    stream,
                    jump: None,
                    jump_pin: None,
                }),
            None => self
                .retry(|| async {
                    trace.log(Level::Info, "Trace:", || {
                        format!("Connecting to {}", endpoint.address())
                    });
                    tokio::time::timeout(
                        self.timeout,
                        tokio::net::TcpStream::connect((endpoint.host.as_str(), endpoint.port)),
                    )
                    .await
                    .with_context(|| {
                        format!(
                            "Connection to {} timed out after {} seconds",
                            endpoint.address(),
                            self.timeout.as_secs()
                        )
                    })?
                    .inspect_err(|error| {
                        trace.log(Level::Debug, "Debug:", || {
                            format!("TCP connection failed: {error:?}")
                        });
                    })
                    .with_context(|| format!("Could not connect to {}", endpoint.address()))
                })
                .await
                .map(|stream| {
                    trace.log(Level::Verbose, "Trace:", || {
                        match (stream.local_addr(), stream.peer_addr()) {
                            (Ok(local), Ok(peer)) => {
                                format!("TCP connection from {local} to {peer} established")
                            }
                            _ => "TCP connection established".to_owned(),
                        }
                    });
                    Dialed {
                        stream: Box::new(stream),
                        jump: None,
                        jump_pin: None,
                    }
                }),
        }
    }

    async fn retry<T, F, A>(&self, mut attempt: A) -> Result<T>
    where
        A: FnMut() -> F,
        F: Future<Output = Result<T>>,
    {
        for count in 0..=self.retries {
            let result = attempt().await;
            if result.is_ok() || count == self.retries {
                return result;
            }
            if let Err(error) = &result {
                self.trace.log(Level::Warning, "Warning:", || {
                    format!(
                        "Attempt {} of {} failed · {error:#}. Retrying in 1 second",
                        count + 1,
                        self.retries + 1
                    )
                });
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        unreachable!("the final connection attempt always returns")
    }

    /// Logs in to the SSH proxy over `socket` and forwards a channel to `endpoint`, like
    /// `ssh -J`. The proxy's own host key goes through the same trust store and prompt.
    async fn jump(
        &self,
        proxy: &crate::proxy::Proxy,
        socket: tokio::net::TcpStream,
        endpoint: &Endpoint,
        trust_store: &Path,
        prompts: &mpsc::UnboundedSender<Prompt>,
    ) -> Result<Dialed> {
        let proxy_endpoint = Endpoint {
            host: proxy.host().to_owned(),
            port: proxy.port(),
            user: proxy.user().to_owned(),
        };
        let address = proxy_endpoint.address();
        let mut config = client::Config::default();
        config.keepalive_interval = Some(Duration::from_secs(30));
        config.keepalive_max = 3;
        config.preferred = crate::ssh_algorithms();
        let verifier = HostVerifier::new(&proxy_endpoint, trust_store, prompts, true);
        if let Some(key) = &self.jump_pin {
            let _ = verifier.accepted.set(key.clone());
        }
        let accepted = verifier.accepted.clone();
        let mut jump = tokio::time::timeout(
            Duration::from_secs(150),
            client::connect_stream(Arc::new(config), socket, verifier),
        )
        .await
        .with_context(|| format!("The SSH proxy at {address} timed out during the handshake"))?
        .with_context(|| format!("Connecting to the SSH proxy at {address}"))?;
        if proxy.password().is_empty() {
            ensure!(
                self.proxy_keys
                    .clone()
                    .authenticate(&mut jump, proxy.user(), prompts)
                    .await?,
                "The SSH proxy at {address} did not accept the SSH agent or key files for {}. Enter the proxy password in Settings.",
                proxy.user()
            );
        } else {
            let key = accepted.get().context("Missing verified SSH proxy key")?;
            proxy.bind_password(&key.fingerprint(HashAlg::Sha256).to_string())?;
            let _ = prompts.send(Prompt::Authenticating);
            let result = tokio::time::timeout(
                Duration::from_secs(20),
                jump.authenticate_password(proxy.user(), proxy.password()),
            )
            .await
            .context("Authentication with the SSH proxy timed out")??;
            ensure!(
                result.success(),
                "The SSH proxy at {address} rejected the user name or password"
            );
        }
        self.trace.log(Level::Info, "Trace:", || {
            format!(
                "Logged in to the SSH proxy; forwarding to {}",
                endpoint.address()
            )
        });
        let channel = tokio::time::timeout(
            self.timeout,
            jump.channel_open_direct_tcpip(
                endpoint.host.as_str(),
                u32::from(endpoint.port),
                "127.0.0.1",
                0,
            ),
        )
        .await
        .with_context(|| {
            format!(
                "The SSH proxy timed out connecting to {}",
                endpoint.address()
            )
        })?
        .with_context(|| {
            format!(
                "The SSH proxy at {address} could not connect to {}",
                endpoint.address()
            )
        })?;
        Ok(Dialed {
            stream: Box::new(channel.into_stream()),
            jump: Some(jump),
            jump_pin: accepted.get().cloned(),
        })
    }
}

impl Default for DialOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(12),
            retries: 0,
            proxy: None,
            proxy_error: None,
            proxy_keys: KeyPreferences::default(),
            jump_pin: None,
            trace: Trace::default(),
        }
    }
}

pub struct BrowserSession {
    helpers: Option<helpers::Recipe>,
    _transport: Arc<Endpoint>,
    ssh: client::Handle<HostVerifier>,
    /// The SSH proxy session that carries `ssh`, dropped after it.
    jump: Option<client::Handle<HostVerifier>>,
    /// Browsing: listings, links, folders, renames and deletes. The low-level session keeps
    /// each listing entry's `ls -l` line, which has the owner and group names.
    sftp: Arc<RawSftpSession>,
    transfer_channel: Mutex<Option<Arc<SftpSession>>>,
    /// The replies owed on each channel that serves transfers.
    replies: std::sync::Mutex<Vec<Weak<Replies>>>,
    /// The server turned out to run no commands, only SFTP.
    no_shell: AtomicBool,
    identity: SiteIdentity,
    trace: SessionMark,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Hash, Serialize)]
pub struct SiteIdentity {
    endpoint: Endpoint,
    fingerprint: String,
}

impl SiteIdentity {
    /// Whether `fingerprint` is the host key this site was verified with.
    pub fn has_key(&self, fingerprint: &str) -> bool {
        self.fingerprint == fingerprint
    }

    pub fn label(&self) -> String {
        format!("{}@{}", self.endpoint.user, self.endpoint.address())
    }

    pub fn shares_server_with(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint
            || (self.endpoint.host == other.endpoint.host
                && self.endpoint.port == other.endpoint.port)
    }
}

pub struct LinkTarget {
    pub path: RemotePath,
    pub kind: EntryKind,
    pub size: Option<u64>,
}

/// Resolve only explicitly selected links. Recursive transfers still skip nested links.
pub async fn resolve_link(sftp: &RawSftpSession, path: RemotePath) -> Result<LinkTarget> {
    let path = canonicalize(sftp, path)
        .await
        .context("Resolving the symbolic link")?;
    ensure!(
        path.as_bytes().starts_with(b"/"),
        "Expected an absolute target path"
    );
    let attrs = sftp
        .lstat(path.clone())
        .await
        .context("Reading the link target")?
        .attrs;
    let kind = if attrs.file_type().is_dir() {
        EntryKind::Directory
    } else if attrs.file_type().is_file() {
        EntryKind::File
    } else {
        bail!("The target is not a regular file or directory");
    };
    Ok(LinkTarget {
        path,
        kind,
        size: attrs.size,
    })
}

/// Compare the successful mkdir with its refresh before hidden entries are filtered.
/// Missing entries or unknown attributes do not establish a different type.
pub fn folder_warning(
    change: &FileChange<RemotePath>,
    directory: &RemotePath,
    entries: &[RemoteEntry],
) -> Option<String> {
    if let FileChange::CreateDirectory(name) = change
        && let Some(entry) = entries
            .iter()
            .find(|entry| entry.name.as_bytes() == name.as_bytes())
    {
        let kind = if entry.kind.is_symlink() {
            "a symbolic link"
        } else if entry.kind.is_file() {
            "a regular file"
        } else {
            return None;
        };
        return Some(format!(
            "The server lists {:?} as {kind}.",
            directory.join(name)
        ));
    }
    None
}

/// Whether a transfer ended for a reason that says nothing about the connection.
fn decided(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref(),
        Some(
            TransferIssue::Cancelled
                | TransferIssue::DestinationExists
                | TransferIssue::EditedFileDeleted
                | TransferIssue::ReplacementUnavailable
        )
    )
}

/// Whether a transfer that ended with `error` may go on or start again later.
fn resumable(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref(),
        Some(TransferIssue::ConnectionInterrupted | TransferIssue::ResumeRejected)
    )
}

impl BrowserSession {
    pub async fn resolve_link(&self, path: RemotePath) -> Result<LinkTarget> {
        self.trace
            .trace()
            .scope(resolve_link(&self.sftp, path))
            .await
    }

    pub async fn connect(
        endpoint: Endpoint,
        authentication: Authentication,
        trust_store: PathBuf,
        prompts: mpsc::UnboundedSender<Prompt>,
    ) -> Result<Self> {
        Self::connect_with_options(
            endpoint,
            authentication,
            trust_store,
            prompts,
            DialOptions::default(),
        )
        .await
    }

    pub async fn connect_with_options(
        endpoint: Endpoint,
        authentication: Authentication,
        trust_store: PathBuf,
        prompts: mpsc::UnboundedSender<Prompt>,
        dial: DialOptions,
    ) -> Result<Self> {
        Self::connect_with_keys(
            endpoint,
            authentication,
            trust_store,
            prompts,
            dial,
            KeyPreferences::default(),
        )
        .await
    }

    pub async fn connect_with_keys(
        endpoint: Endpoint,
        authentication: Authentication,
        trust_store: PathBuf,
        prompts: mpsc::UnboundedSender<Prompt>,
        dial: DialOptions,
        preferences: KeyPreferences,
    ) -> Result<Self> {
        dial.trace
            .clone()
            .scope(async move {
                let config = crate::transfer_transport();
                let verifier = HostVerifier::new(&endpoint, &trust_store, &prompts, false);
                let accepted = verifier.accepted.clone();
                let trace = dial.trace.session();
                // The user may take time comparing a fingerprint. The TCP dial has a separate bound.
                let Dialed {
                    stream,
                    jump,
                    jump_pin,
                } = dial.connect(&endpoint, &trust_store, &prompts).await?;
                let mut ssh = tokio::time::timeout(
                    Duration::from_secs(150),
                    client::connect_stream(Arc::new(config), stream, verifier),
                )
                .await
                .context(
                    "Connecting or verifying the server identity timed out after 150 seconds",
                )??;
                if let Some(key) = accepted.get() {
                    trace.trace().log(Level::Info, "Trace:", || {
                        format!(
                            "Server host key {} {}",
                            key.algorithm().as_str(),
                            key.fingerprint(HashAlg::Sha256)
                        )
                    });
                }
                trace
                    .trace()
                    .log(Level::Info, "Trace:", || match &authentication {
                        Authentication::Password => format!("Authenticating as {}", endpoint.user),
                        Authentication::KeyFile(path) => format!(
                            "Authenticating as {} with the key file {}",
                            endpoint.user,
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ),
                    });
                let mut recipe = Some(helpers::Recipe {
                    authentication: authentication.clone(),
                    preferences: preferences.clone(),
                    trust_store: trust_store.clone(),
                    dial: DialOptions {
                        jump_pin,
                        retries: 0,
                        ..dial
                    },
                    key: accepted.get().context("Missing verified key")?.clone(),
                });
                let authenticated = match authentication {
                    Authentication::Password
                        if preferences
                            .authenticate(&mut ssh, &endpoint.user, &prompts)
                            .await? =>
                    {
                        trace.trace().log(Level::Verbose, "Trace:", || {
                            "The SSH agent or a key file from Settings was accepted".to_owned()
                        });
                        true
                    }
                    Authentication::Password => {
                        trace.trace().log(Level::Verbose, "Trace:", || {
                            "Trying password authentication".to_owned()
                        });
                        let fingerprint = accepted
                            .get()
                            .context("The SSH session has no verified host key")?
                            .fingerprint(HashAlg::Sha256)
                            .to_string();
                        recipe = None; // Never retain a login password for helper connections.
                        let mut retry = false;
                        loop {
                            let secret =
                                request_secret(&prompts, None, Some(fingerprint.clone()), retry)
                                    .await?;
                            let _ = prompts.send(Prompt::Authenticating);
                            let result = tokio::time::timeout(
                                Duration::from_secs(20),
                                ssh.authenticate_password(&endpoint.user, secret.value.as_str()),
                            )
                            .await
                            .context("Authentication timed out after 20 seconds")??;
                            if result.success() || !secret.from_wallet || retry {
                                break result.success();
                            }
                            retry = true;
                        }
                    }
                    Authentication::KeyFile(path) => {
                        keys::authenticate_file(&mut ssh, &endpoint.user, path, &prompts, false)
                            .await?
                            .is_some_and(|r| r.success())
                    }
                };
                ensure!(
                    authenticated,
                    "Authentication failed for {:?}. The server did not accept the credentials",
                    endpoint.user
                );
                trace.trace().log(Level::Info, "Trace:", || {
                    "Authenticated; opening the SFTP channel".to_owned()
                });
                // Starting the SFTP server reads the user's home folder, which may be asleep.
                let sftp = tokio::time::timeout(REPLY_LIMIT, open_raw_session(&ssh))
                    .await
                    .context("Opening the SFTP session timed out")??;
                let fingerprint = accepted
                    .get()
                    .context("The SSH session has no verified host key")?
                    .fingerprint(HashAlg::Sha256)
                    .to_string();
                Ok(Self {
                    helpers: recipe,
                    _transport: helpers::register(&endpoint, None).unwrap(),
                    ssh,
                    jump,
                    sftp: Arc::new(sftp),
                    transfer_channel: Mutex::new(None),
                    replies: Default::default(),
                    no_shell: AtomicBool::new(false),
                    identity: SiteIdentity {
                        endpoint,
                        fingerprint,
                    },
                    trace,
                })
            })
            .await
    }

    pub fn identity(&self) -> &SiteIdentity {
        &self.identity
    }

    /// The SFTP channel transfers share, opened on first use.
    async fn transfer_sftp(&self, trace: &Trace) -> Result<Arc<SftpSession>> {
        let mut channel = self.transfer_channel.lock().await;
        if let Some(sftp) = channel.as_ref() {
            return Ok(sftp.clone());
        }
        trace.log(Level::Verbose, "Trace:", || {
            "Opening a transfer channel".to_owned()
        });
        let opening = open_session(&self.ssh, self.watched_channel());
        let opened = tokio::time::timeout(REPLY_LIMIT, opening)
            .await
            .context("Connecting the transfer channel timed out")??;
        let sftp = Arc::new(opened);
        *channel = Some(sftp.clone());
        Ok(sftp)
    }

    /// The size and modification time of `paths`' source and destination, for a conflict
    /// prompt. Unknown where they cannot be read.
    pub async fn stamps(&self, paths: &TransferPaths) -> (FileStamp, FileStamp) {
        match self.transfer_sftp(self.trace.trace()).await {
            Ok(sftp) => paths.stamps(&sftp).await,
            Err(_) => Default::default(),
        }
    }

    pub async fn transfer(
        &self,
        paths: &TransferPaths,
        request: TransferRequest<'_>,
        policy: DestinationPolicy,
        control: &TransferControl,
    ) -> Result<TransferResult> {
        for (owner, _) in control.download.iter().chain(control.upload.iter()) {
            ensure!(
                std::ptr::eq(self, owner.as_ref()),
                "Transfer settings belong to another session"
            );
        }
        self.trace
            .trace()
            .scope(async move {
                let trace = self.trace.trace();
                trace.log(Level::Info, "Command:", || {
                    let (verb, from, to) = match paths {
                        TransferPaths::Upload { local, remote } => (
                            "put",
                            local.to_string_lossy().into_owned(),
                            remote.to_string_lossy().into_owned(),
                        ),
                        TransferPaths::Download { remote, local } => (
                            "get",
                            remote.to_string_lossy().into_owned(),
                            local.to_string_lossy().into_owned(),
                        ),
                    };
                    let verb = match request {
                        TransferRequest::ScanTree => "scan",
                        TransferRequest::TreeMember {
                            directory: true, ..
                        } => "mkdir",
                        _ => verb,
                    };
                    format!("{verb} \"{from}\" \"{to}\"")
                });
                let started = std::time::Instant::now();
                let result = self.run_transfer(paths, request, policy, control).await;
                match &result {
                    Ok(TransferResult::Published(bytes)) => {
                        trace.log(Level::Info, "Response:", || {
                            let seconds = started.elapsed().as_secs_f64();
                            format!("{bytes} bytes transferred in {seconds:.2} s")
                        })
                    }
                    Ok(TransferResult::Expanded(plan)) => {
                        trace.log(Level::Info, "Response:", || {
                            format!("{} entries to transfer", plan.entries.len())
                        })
                    }
                    Err(error) if control.is_cancelled() || decided(error) || resumable(error) => {
                        trace.log(Level::Warning, "Warning:", || {
                            format!("Transfer stopped · {}", crate::error_message(error))
                        })
                    }
                    Err(error) => self.log_failure(paths, error),
                }
                result
            })
            .await
    }

    /// Say in the tab's log that a transfer failed. [`Self::transfer`] does so itself, except
    /// after a lost connection or a refused resume, which the caller may try again.
    pub fn log_failure(&self, paths: &TransferPaths, error: &anyhow::Error) {
        let (verb, source) = paths.described();
        let reason = crate::error_message(error);
        self.trace
            .trace()
            .always("Error:", format!("Could not {verb} {source} · {reason}"));
    }

    /// Say in the tab's log that the caller tries a transfer again after `error`.
    pub fn log_retry(&self, paths: &TransferPaths, error: &anyhow::Error) {
        let (verb, source) = paths.described();
        let next = match error.downcast_ref() {
            Some(TransferIssue::ResumeRejected) => "could not go on and starts again",
            _ => "was interrupted and will go on when the server is back",
        };
        self.trace
            .trace()
            .always("Warning:", format!("The {verb} of {source} {next}"));
    }

    /// Whether the connection has ended. Nothing works on this session any more then.
    pub fn is_closed(&self) -> bool {
        self.ssh.is_closed()
    }

    /// Remove an incomplete file that an earlier attempt at the transfer to `paths` could
    /// not remove without a connection. It may be gone already.
    pub async fn remove_partial(&self, paths: &TransferPaths, partial: &[u8]) -> Result<()> {
        ensure!(
            crate::transfer::is_partial_name(partial),
            "The incomplete file does not have an app-generated name"
        );
        match paths {
            TransferPaths::Upload { .. } => {
                let sftp = self.transfer_sftp(self.trace.trace()).await?;
                match sftp.remove_file(RemotePath::from(partial)).await {
                    Err(SftpError::Status(status))
                        if status.status_code == StatusCode::NoSuchFile => {}
                    removed => removed?,
                }
            }
            TransferPaths::Download { .. } => {
                match tokio::fs::remove_file(Path::new(OsStr::from_bytes(partial))).await {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    removed => removed?,
                }
            }
        }
        Ok(())
    }

    async fn run_transfer(
        &self,
        paths: &TransferPaths,
        request: TransferRequest<'_>,
        policy: DestinationPolicy,
        control: &TransferControl,
    ) -> Result<TransferResult> {
        let sftp = match self.transfer_sftp(self.trace.trace()).await {
            Err(error) if self.is_closed() => {
                return Err(error.context(TransferIssue::ConnectionInterrupted));
            }
            opened => opened?,
        };
        let mut scan;
        let control = if matches!(request, TransferRequest::ScanTree) {
            scan = control.clone();
            scan.scan_channel = Some(self.sftp.clone());
            &scan
        } else {
            control
        };
        let result = paths.transfer(&sftp, request, policy, control).await;
        if let Err(error) = &result
            && !decided(error)
        {
            if tidy(no_reply(error), sftp.canonicalize(".")).await.is_err() {
                let mut channel = self.transfer_channel.lock().await;
                if channel
                    .as_ref()
                    .is_some_and(|cached| Arc::ptr_eq(cached, &sftp))
                {
                    let _ = sftp.close().await;
                    *channel = None;
                }
                if !control.is_publishing() {
                    return result.context(TransferIssue::ConnectionInterrupted);
                }
            }
            if control.is_resuming() && !control.is_publishing() {
                return result.context(TransferIssue::ResumeRejected);
            }
        }
        result
    }

    /// List `path`. With `keep_links` an absolute path is listed as named; otherwise the
    /// server resolves it first.
    pub async fn directory(
        &self,
        path: RemotePath,
        keep_links: bool,
    ) -> Result<(RemotePath, Vec<RemoteEntry>)> {
        self.trace
            .trace()
            .scope(async move {
                let trace = self.trace.trace();
                trace.log(Level::Info, "Command:", || {
                    format!("ls \"{}\"", path.to_string_lossy())
                });
                let started = std::time::Instant::now();
                let listing: Result<_> = async {
                    let actual = match logical_path(&path).filter(|_| keep_links) {
                        Some(logical) => logical,
                        None => canonicalize(&self.sftp, path.clone())
                            .await
                            .with_context(|| format!("Could not resolve remote path {path:?}"))?,
                    };
                    if actual.as_bytes() != path.as_bytes() {
                        trace.log(Level::Verbose, "Trace:", || {
                            format!("Resolved to \"{}\"", actual.to_string_lossy())
                        });
                    }
                    let read_started = std::time::Instant::now();
                    let files = ListingBudget::new()
                        .read(&self.sftp, &actual)
                        .await
                        .with_context(|| format!("Could not read remote folder {actual:?}"))?;
                    trace.log(Level::Debug, "Debug:", || {
                        format!(
                            "SFTP READDIR · {} entries in {} µs",
                            files.len(),
                            read_started.elapsed().as_micros()
                        )
                    });
                    Ok((actual, files))
                }
                .await;
                let (actual, files) = match listing {
                    Ok(listing) => listing,
                    Err(error) => {
                        trace.log(Level::Warning, "Warning:", || {
                            format!("Listing failed · {}", crate::error_message(&error))
                        });
                        return Err(error);
                    }
                };
                if trace.raw_listing() {
                    for file in &files {
                        if file.longname.is_empty() {
                            trace.listing(&file.filename.to_string_lossy());
                        } else {
                            trace.listing(&file.longname);
                        }
                    }
                }
                let entries = files
                    .into_iter()
                    .map(|file| {
                        let names = owner_from_longname(&file.longname);
                        remote_entry(file.filename, &file.attrs, names)
                    })
                    .collect();
                let sftp = &self.sftp;
                let rows = finish_listing(&actual, entries, |path| async move {
                    sftp.stat(path).await.ok().map(|found| found.attrs)
                })
                .await;
                trace.log(Level::Info, "Response:", || {
                    format!(
                        "{} entries in {} ms",
                        rows.len(),
                        started.elapsed().as_millis()
                    )
                });
                Ok((actual, rows))
            })
            .await
    }

    pub async fn disconnect(&self) {
        self.trace
            .trace()
            .log(Level::Info, "Trace:", || "Disconnecting".to_owned());
        let _ = self.sftp.close_session();
        let _ = self
            .ssh
            .disconnect(russh::Disconnect::ByApplication, "Disconnected", "en")
            .await;
        if let Some(jump) = &self.jump {
            let _ = jump
                .disconnect(russh::Disconnect::ByApplication, "Disconnected", "en")
                .await;
        }
    }

    pub async fn change(
        &self,
        directory: &RemotePath,
        change: &FileChange<RemotePath>,
    ) -> Result<()> {
        self.trace
            .trace()
            .scope(async move {
                match change {
                    FileChange::CreateDirectory(name) => {
                        require_basename(name.as_bytes())?;
                        self.trace.trace().log(Level::Info, "Command:", || {
                            format!("mkdir \"{}\"", directory.join(name).to_string_lossy())
                        });
                        self.sftp
                            .mkdir(directory.join(name), FileAttributes::empty())
                            .await
                            .with_context(|| {
                                format!("Could not create folder {:?}", directory.join(name))
                            })?;
                    }
                    FileChange::CreateFile(name) => {
                        require_basename(name.as_bytes())?;
                        self.trace.trace().log(Level::Info, "Command:", || {
                            format!("touch \"{}\"", directory.join(name).to_string_lossy())
                        });
                        // Exclusive, so an existing file of that name is never emptied.
                        let handle = self
                            .sftp
                            .open(
                                directory.join(name),
                                OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
                                FileAttributes::empty(),
                            )
                            .await
                            .with_context(|| {
                                format!("Could not create file {:?}", directory.join(name))
                            })?
                            .handle;
                        self.sftp.close(handle).await.with_context(|| {
                            format!("Could not close file {:?}", directory.join(name))
                        })?;
                    }
                    FileChange::Rename {
                        source,
                        destination,
                    } => {
                        require_basename(source.as_bytes())?;
                        require_basename(destination.as_bytes())?;
                        self.trace.trace().log(Level::Info, "Command:", || {
                            format!(
                                "mv \"{}\" \"{}\"",
                                directory.join(source).to_string_lossy(),
                                directory.join(destination).to_string_lossy()
                            )
                        });
                        // Standard SFTP v3 rename refuses existing targets. The POSIX extension overwrites them.
                        self.sftp
                            .rename(directory.join(source), directory.join(destination))
                            .await
                            .with_context(|| {
                                format!(
                                    "Could not rename {:?} to {:?}",
                                    directory.join(source),
                                    directory.join(destination)
                                )
                            })?;
                    }
                }
                Ok(())
            })
            .await
    }
}

/// An absolute `path` with `.` and `..` resolved by name, as a shell's `cd` does, so a
/// link to a folder stays in the path and `..` returns to the folder that holds the link.
/// `None` for a relative path, which only the server can resolve.
pub fn logical_path(path: &RemotePath) -> Option<RemotePath> {
    let bytes = path.as_bytes();
    if !bytes.starts_with(b"/") {
        return None;
    }
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in bytes.split(|byte| *byte == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let mut logical = Vec::with_capacity(bytes.len());
    for part in &parts {
        logical.push(b'/');
        logical.extend_from_slice(part);
    }
    if logical.is_empty() {
        logical.push(b'/');
    }
    Some(RemotePath::from(logical))
}

/// The absolute form of `path`, as the server resolves it.
async fn canonicalize(sftp: &RawSftpSession, path: RemotePath) -> Result<RemotePath> {
    let name = sftp.realpath(path).await?;
    let file = name
        .files
        .into_iter()
        .next()
        .context("The server returned no path")?;
    Ok(file.filename)
}

/// Bound the raw data accumulated across READDIR pages before sorting or
/// publishing. The entry limit separately bounds fixed per-row overhead.
struct ListingBudget {
    entries_left: usize,
    bytes_left: usize,
}

impl ListingBudget {
    fn new() -> Self {
        Self {
            entries_left: 100_000,
            bytes_left: 64 * 1024 * 1024,
        }
    }

    async fn read(
        mut self,
        session: &Arc<RawSftpSession>,
        path: &RemotePath,
    ) -> Result<Vec<russh_sftp::protocol::File>> {
        read_folder(session, path, None, move |file| self.retain(file)).await
    }

    fn retain(&mut self, file: russh_sftp::protocol::File) -> Result<russh_sftp::protocol::File> {
        let bytes = file
            .filename
            .as_bytes()
            .len()
            .saturating_add(file.longname.len())
            .saturating_add(file.attrs.user.as_ref().map_or(0, String::len))
            .saturating_add(file.attrs.group.as_ref().map_or(0, String::len));
        ensure!(
            self.entries_left > 0 && bytes <= self.bytes_left,
            "Remote directory too large to display (limit 100,000 entries or 64 MiB of names and metadata)"
        );
        self.entries_left -= 1;
        self.bytes_left -= bytes;
        Ok(file)
    }
}

#[cfg(test)]
mod listing_limits {
    use super::*;
    use russh_sftp::protocol::{File, Handle, Name, SftpHandle, Status, StatusCode};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn listing_limits_count_raw_names_and_metadata() -> Result<()> {
        let mut budget = ListingBudget::new();
        let mut file = File::dummy(&b"a\xff"[..]);
        file.longname = "long".into();
        file.attrs.user = Some("user".into());
        file.attrs.group = Some("group".into());
        budget.retain(file.clone())?;
        assert_eq!(budget.bytes_left, 64 * 1024 * 1024 - 15);
        assert_eq!(budget.entries_left, 99_999);
        budget.bytes_left = 15;
        budget.retain(file.clone())?;
        assert!(budget.retain(file.clone()).is_err());
        budget = ListingBudget::new();
        budget.entries_left = 1;
        budget.retain(file.clone())?;
        assert!(budget.retain(file).is_err());
        Ok(())
    }

    struct Directory {
        page: usize,
        closed: Arc<AtomicUsize>,
    }

    impl russh_sftp::server::Handler for Directory {
        type Error = StatusCode;
        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }
        async fn opendir(&mut self, id: u32, path: RemotePath) -> Result<Handle, StatusCode> {
            self.page = 0;
            Ok(Handle {
                id,
                handle: path.into(),
            })
        }
        async fn readdir(&mut self, id: u32, _: SftpHandle) -> Result<Name, StatusCode> {
            self.page += 1;
            let files = match self.page {
                1 => vec![File::dummy("a")],
                2 => vec![File::dummy("b"), File::dummy("c")],
                _ => return Err(StatusCode::Eof),
            };
            Ok(Name { id, files })
        }
        async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
            self.closed.fetch_add(1, Ordering::SeqCst);
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: String::new(),
                language_tag: String::new(),
            })
        }
    }

    /// Answers each READDIR with the next page, whatever came before it.
    struct Pages(std::vec::IntoIter<Result<Vec<File>, StatusCode>>);

    impl russh_sftp::server::Handler for Pages {
        type Error = StatusCode;
        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }
        async fn opendir(&mut self, id: u32, path: RemotePath) -> Result<Handle, StatusCode> {
            Ok(Handle {
                id,
                handle: path.into(),
            })
        }
        async fn readdir(&mut self, id: u32, _: SftpHandle) -> Result<Name, StatusCode> {
            let files = self.0.next().unwrap_or(Err(StatusCode::Eof))?;
            Ok(Name { id, files })
        }
    }

    #[tokio::test]
    async fn pages_asked_for_together_are_all_kept() -> Result<()> {
        let page = |name: String| Ok(vec![File::dummy(name.as_str())]);
        let many: Vec<_> = (0..100).map(|index| page(format!("{index}"))).collect();
        // The last page can come after the end, and reading on can count as a failure.
        let late = vec![
            page("0".into()),
            Err(StatusCode::Eof),
            page("1".into()),
            Err(StatusCode::Failure),
        ];
        let broken = vec![page("0".into()), Err(StatusCode::Failure)];
        for (pages, expected) in [(many, Some(100)), (late, Some(2)), (broken, None)] {
            let (client, server) = tokio::io::duplex(8192);
            tokio::spawn(russh_sftp::server::run(server, Pages(pages.into_iter())));
            let session = Arc::new(RawSftpSession::new(client));
            session.init().await?;
            let files = ListingBudget::new().read(&session, &"/".into()).await;
            let names = files.ok().map(|files| {
                let names = files.iter().map(|file| file.filename.to_string());
                names.collect::<Vec<_>>()
            });
            let expected =
                expected.map(|count| (0..count).map(|index| index.to_string()).collect());
            assert_eq!(names, expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn oversized_page_closes_handle_and_next_listing_succeeds() -> Result<()> {
        let (client, server) = tokio::io::duplex(8192);
        let closed = Arc::new(AtomicUsize::new(0));
        tokio::spawn(russh_sftp::server::run(
            server,
            Directory {
                page: 0,
                closed: closed.clone(),
            },
        ));
        let session = Arc::new(RawSftpSession::new(client));
        session.init().await?;
        let path = RemotePath::from("/");
        for (index, (entries_left, bytes_left)) in [(2, 3), (3, 2), (3, 3)].into_iter().enumerate()
        {
            let budget = ListingBudget {
                entries_left,
                bytes_left,
            };
            let result = budget.read(&session, &path).await;
            if entries_left < 3 || bytes_left < 3 {
                assert!(result.unwrap_err().to_string().contains("too large"));
            } else {
                assert_eq!(result?.len(), 3);
            }
            assert_eq!(closed.load(Ordering::SeqCst), index + 1);
        }
        Ok(())
    }
}

/// How many pages of a folder are asked for at once: a few at first, so that a small folder
/// costs little, and more while they keep coming, so that a large one does not take a round trip
/// for each.
const FIRST_PAGES: usize = 4;
const MOST_PAGES: usize = 16;

/// Every entry of a folder except `.` and `..`, each with the server's `ls -l` style line.
// Keep the handle owner alive through OPENDIR and CLOSE even if the caller times out.
pub(crate) async fn read_folder<T: Send + 'static>(
    sftp: &Arc<RawSftpSession>,
    path: &RemotePath,
    scan: Option<TransferControl>,
    mut project: impl FnMut(russh_sftp::protocol::File) -> Result<T> + Send + 'static,
) -> Result<Vec<T>> {
    let (mut send, recv) = oneshot::channel();
    let sftp = sftp.clone();
    let path = path.clone();

    tokio::spawn(async move {
        let handle = match sftp.opendir(path).await {
            Ok(opened) => opened.handle,
            Err(error) => {
                let _ = send.send(Err(error.into()));
                return;
            }
        };
        let read = async {
            let mut files = Vec::new();
            let mut pages = FuturesOrdered::new();
            let mut ahead = FIRST_PAGES;
            let mut ended = false;
            loop {
                if let Some(control) = &scan {
                    control.wait_running().await?;
                }
                while !ended && pages.len() < ahead {
                    pages.push_back(sftp.readdir(handle.clone()));
                }
                // After the end, the replies still on their way can hold entries too.
                let Some(page) = pages.next().await else {
                    return Ok(files);
                };
                match page {
                    Ok(name) => {
                        ahead = (ahead + 1).min(MOST_PAGES);
                        for file in name
                            .files
                            .into_iter()
                            .filter(|file| file.filename != "." && file.filename != "..")
                        {
                            files.push(project(file)?);
                        }
                    }
                    Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => {
                        ended = true;
                    }
                    // Some servers call it a failure to read on past the end.
                    Err(SftpError::Status(_)) if ended => {}
                    Err(error) => return Err(error.into()),
                }
            }
        };
        if let Some(result) = close_after_read(&mut send, read, async {
            let _ = sftp.close(handle.clone()).await;
        })
        .await
        {
            let _ = send.send(result);
        }
    });
    recv.await?
}

async fn close_after_read<T>(
    send: &mut oneshot::Sender<T>,
    read: impl Future<Output = T>,
    close: impl Future<Output = ()>,
) -> Option<T> {
    let result = tokio::select! {_ = send.closed()=>None, value=read=>Some(value)};
    close.await;
    result
}
#[tokio::test]
async fn cancelled_listing_closes_handle() {
    let (mut send, recv) = oneshot::channel::<()>();
    let mut closed = false;
    drop(recv);
    assert!(
        close_after_read(&mut send, std::future::pending(), async {
            closed = true;
        })
        .await
        .is_none()
    );
    assert!(closed);
}

async fn request_secret(
    prompts: &mpsc::UnboundedSender<Prompt>,
    key_name: Option<String>,
    verified_fingerprint: Option<String>,
    retry: bool,
) -> Result<Secret> {
    let (answer, response) = oneshot::channel();
    prompts
        .send(Prompt::Secret {
            is_passphrase: key_name.is_some(),
            key_name,
            verified_fingerprint,
            retry,
            answer,
        })
        .map_err(|_| anyhow::anyhow!("Authentication cancelled"))?;
    response
        .await
        .ok()
        .flatten()
        .context("Authentication cancelled")
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::client::Handler;
    use russh::keys::ssh_key::private::Ed25519Keypair;

    #[test]
    fn folder_confirmation_uses_the_exact_listing_entry_and_its_own_type() {
        use russh_sftp::protocol::FileType;
        let parent = RemotePath::from("/remote");
        let change = FileChange::CreateDirectory(".New folder".into());
        let mut row = remote_entry(".New folder".into(), &FileAttributes::empty(), None);
        let message =
            |row: &RemoteEntry| folder_warning(&change, &parent, std::slice::from_ref(row));
        assert_eq!(message(&row), None);
        row.kind = FileType::Dir;
        assert_eq!(message(&row), None);
        row.kind = FileType::File;
        assert!(message(&row).unwrap().contains("a regular file"));
        row.kind = FileType::Symlink;
        row.details.link_to_directory = true;
        assert_eq!(
            message(&row).unwrap(),
            r#"The server lists "/remote/.New folder" as a symbolic link."#
        );
        row.name = ".new folder".into();
        assert_eq!(message(&row), None);
        assert_eq!(folder_warning(&change, &parent, &[]), None);
    }

    #[test]
    fn logical_paths_keep_links_and_resolve_dots_by_name() {
        let logical = |path: &str| logical_path(&RemotePath::from(path)).map(|p| p.to_string());
        for (path, expected) in [
            ("/srv/links/projects", "/srv/links/projects"),
            ("/srv/links/projects/..", "/srv/links"),
            ("/srv/links/projects/../", "/srv/links"),
            ("/srv//links/./projects/", "/srv/links/projects"),
            (
                "/srv/links/projects/../../storage/projects",
                "/srv/storage/projects",
            ),
            ("/..", "/"),
            ("/", "/"),
            ("/srv/..", "/"),
        ] {
            assert_eq!(logical(path).as_deref(), Some(expected), "{path}");
        }
        for path in [".", "", "home/user", "~/files"] {
            assert_eq!(logical(path), None, "{path}");
        }
    }

    #[test]
    fn parses_hostnames_ipv6_and_ports() {
        for (host, port, expected) in [
            ("Server.Example", "", "server.example:22"),
            ("sftp://server.example:2222", "", "server.example:2222"),
            ("2001:0db8::1", "2222", "[2001:db8::1]:2222"),
            ("sftp://[::1]:2222", "2222", "[::1]:2222"),
        ] {
            assert_eq!(
                Endpoint::parse(host, "user", port).unwrap().address(),
                expected
            );
        }
        for (host, port) in [
            ("ftp://server.example", ""),
            ("sftp://user@server.example", ""),
            ("server.example/path", ""),
            ("server.example:0", ""),
            ("server.example:2222", "22"),
            ("[::1", "22"),
        ] {
            assert!(
                Endpoint::parse(host, "user", port).is_err(),
                "{host} with port {port}"
            );
        }
    }

    #[tokio::test]
    async fn rejects_untrusted_keys_and_does_not_replace_a_pin() {
        let directory = tempfile::tempdir().unwrap();
        let path = Endpoint::parse("example.test", "user", "2222")
            .unwrap()
            .pin_path(directory.path());
        let (prompts, mut received) = mpsc::unbounded_channel();
        let mut verifier = HostVerifier {
            address: "example.test:2222".into(),
            path: path.clone(),
            accepted: Arc::new(OnceLock::new()),
            prompts,
            proxy: false,
        };
        let original = PublicKey::from(Ed25519Keypair::from_seed(&[1; 32]).public);
        let replacement = PublicKey::from(Ed25519Keypair::from_seed(&[2; 32]).public);

        let presented = original.clone().into();
        let decline = async {
            let Some(Prompt::HostKey { answer, .. }) = received.recv().await else {
                panic!("expected a host key prompt");
            };
            answer
                .send(TrustDecision::Reject)
                .unwrap_or_else(|_| panic!("missing response receiver"));
        };
        let (decision, ()) = tokio::join!(verifier.check_server_key(&presented), decline);
        assert!(decision.is_err());
        assert!(!path.exists());

        let other = path.with_extension("test");
        for (key, prior) in [(&original, None), (&replacement, Some(&original))] {
            let result = persist_pin(&other, key, prior, |dir| {
                assert_eq!(dir, path.parent().unwrap());
                anyhow::bail!("sync failed")
            });
            assert_eq!(result.unwrap_err().to_string(), "sync failed");
        }
        write_pin(&path, &original, None).unwrap();
        assert!(verifier.check_server_key(&presented).await.unwrap());
        let changed = replacement.clone().into();
        assert!(verifier.check_server_key(&changed).await.is_err());
        assert!(received.try_recv().is_err());
        assert!(write_pin(&path, &replacement, None).is_err());

        verifier.accepted = Arc::new(OnceLock::new());
        let concurrent = PublicKey::from(Ed25519Keypair::from_seed(&[3; 32]).public);
        let accept_stale = async {
            let Some(Prompt::HostKey {
                answer,
                saved_fingerprint,
                ..
            }) = received.recv().await
            else {
                panic!("expected a changed host key prompt");
            };
            assert_eq!(
                saved_fingerprint,
                Some(original.fingerprint(HashAlg::Sha256).to_string())
            );
            write_pin(&path, &concurrent, Some(&original)).unwrap();
            assert!(answer.send(TrustDecision::Replace).is_ok());
        };
        let (decision, ()) = tokio::join!(verifier.check_server_key(&changed), accept_stale);
        assert!(
            decision
                .unwrap_err()
                .to_string()
                .contains("while this dialog was open")
        );
        assert!(same_key(
            &read_optional_pin(&path).unwrap().unwrap(),
            &concurrent
        ));
    }
}
