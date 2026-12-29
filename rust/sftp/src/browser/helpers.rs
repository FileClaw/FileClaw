//! Extra transports belong to a single transfer. No cross-tab credential pool.
use super::*;

#[derive(Debug)]
pub(crate) struct KeyMismatch;
impl std::fmt::Display for KeyMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The SSH host key changed during the session")
    }
}
impl std::error::Error for KeyMismatch {}

pub(super) struct Recipe {
    pub authentication: Authentication,
    pub preferences: KeyPreferences,
    pub trust_store: PathBuf,
    pub dial: DialOptions,
    pub key: PublicKey,
}

// User logins always take precedence. Helpers reserve slots before dialing,
// including when another tab owns the same endpoint.
pub(super) fn register(endpoint: &Endpoint, limit: Option<usize>) -> Option<Arc<Endpoint>> {
    static LIVE: std::sync::Mutex<Vec<Weak<Endpoint>>> = std::sync::Mutex::new(Vec::new());
    let mut live = LIVE.lock().unwrap();
    live.retain(|e| e.strong_count() != 0);
    if let Some(limit) = limit {
        let site = live
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|e| e.host == endpoint.host && e.port == endpoint.port)
            .count();
        if live.len() >= 12 || site >= limit {
            return None;
        }
    }
    let slot = Arc::new(endpoint.clone());
    live.push(Arc::downgrade(&slot));
    Some(slot)
}

pub(crate) struct Helper {
    pub raw: Arc<RawSftpSession>,
    _ssh: client::Handle<HostVerifier>,
    _jump: Option<client::Handle<HostVerifier>>,
    _slot: Arc<Endpoint>,
}

impl BrowserSession {
    pub(crate) fn supports_helpers(&self) -> bool {
        self.helpers.is_some() && !self.ssh.is_closed()
    }
    pub(crate) fn log_upload(&self, message: String) {
        self.trace.trace().log(Level::Info, "Trace:", || message);
    }

    pub(crate) fn log_workers(&self, count: usize) {
        self.trace.trace().log(Level::Info, "Trace:", || {
            if count > 1 {
                format!("Downloading in parallel with {count} SFTP readers")
            } else {
                "Using a single SFTP reader for this download".to_owned()
            }
        });
    }

    /// The replies of a new channel, which [`BrowserSession::silence`] looks at while it is open.
    pub(super) fn watched_channel(&self) -> Arc<Replies> {
        let replies = Arc::default();
        let mut channels = self.replies.lock().unwrap();
        channels.retain(|channel| channel.strong_count() != 0);
        channels.push(Arc::downgrade(&replies));
        replies
    }

    /// How long this server has left transfers without a reply it owes them. With several
    /// connections at work, the last one to hear anything counts.
    pub fn silence(&self) -> Option<Duration> {
        let channels = self.replies.lock().unwrap();
        let open = channels.iter().filter_map(Weak::upgrade);
        open.filter_map(|channel| channel.silence()).min()
    }

    pub(crate) fn primary_reader(&self) -> Arc<RawSftpSession> {
        self.sftp.clone()
    }

    pub(crate) async fn extra_channel(&self) -> Result<Arc<RawSftpSession>> {
        Ok(Arc::new(
            open_transfer_channel(&self.ssh, self.watched_channel()).await?,
        ))
    }

    pub(crate) async fn helper(&self, limit: usize) -> Result<Option<Helper>> {
        let Some(recipe) = &self.helpers else {
            return Ok(None);
        };
        let endpoint = &self.identity.endpoint;
        let Some(slot) = register(endpoint, Some(limit)) else {
            return Ok(None);
        };
        // A closed receiver makes passphrase and trust requests fail immediately.
        let (prompts, _) = mpsc::unbounded_channel();
        let verifier = HostVerifier::new(endpoint, &recipe.trust_store, &prompts, false);
        let _ = verifier.accepted.set(recipe.key.clone());
        let Dialed { stream, jump, .. } = recipe
            .dial
            .connect(endpoint, &recipe.trust_store, &prompts)
            .await?;
        let mut ssh =
            client::connect_stream(Arc::new(crate::transfer_transport()), stream, verifier).await?;
        let ok = match &recipe.authentication {
            Authentication::KeyFile(path) => {
                keys::authenticate_file(&mut ssh, &endpoint.user, path.clone(), &prompts, false)
                    .await?
                    .is_some_and(|r| r.success())
            }
            Authentication::Password => {
                recipe
                    .preferences
                    .clone()
                    .authenticate(&mut ssh, &endpoint.user, &prompts)
                    .await?
            }
        };
        if !ok {
            return Ok(None);
        }
        let raw = Arc::new(open_transfer_channel(&ssh, self.watched_channel()).await?);
        Ok(Some(Helper {
            raw,
            _ssh: ssh,
            _jump: jump,
            _slot: slot,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn primary_and_pending_logins_count_toward_site_cap() -> Result<()> {
        let endpoint = Endpoint::parse("limited.example", "alice", "2222")?;
        let _primary = register(&endpoint, None).unwrap();
        assert!(register(&endpoint, Some(1)).is_none());
        let helper = register(&endpoint, Some(2)).unwrap();
        assert!(register(&endpoint, Some(2)).is_none());
        drop(helper);
        assert!(register(&endpoint, Some(2)).is_some());
        Ok(())
    }
}
