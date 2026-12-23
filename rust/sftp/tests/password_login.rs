use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use fileclaw_sftp::browser::{
    Authentication, BrowserSession, Endpoint, Prompt, RemotePath, Secret, TrustDecision,
    saved_host_keys,
};
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::keys::{HashAlg, PrivateKey};
use russh::server::{Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{
    File, FileAttributes, Handle, Name, SftpHandle, SftpString, Status, StatusCode, Version,
};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const USER: &str = "fixture-user";
const PASSWORD: &str = "fixture-only password";

struct PasswordServer {
    attempts: Arc<AtomicUsize>,
    channel: Option<Channel<Msg>>,
}

impl russh::server::Handler for PasswordServer {
    type Error = anyhow::Error;

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: russh::server::VerifiedPublicKey<'_>,
    ) -> Result<Auth> {
        Ok(
            if user == USER && key.public_key == fixture_key(7).public_key() {
                Auth::Accept
            } else {
                Auth::reject()
            },
        )
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        Ok(if user == USER && password == PASSWORD {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<()> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<()> {
        if name != "sftp" {
            session.channel_failure(id)?;
            return Ok(());
        }
        let channel = self
            .channel
            .take()
            .context("Missing fixture SFTP channel")?;
        session.channel_success(id)?;
        russh_sftp::server::run(channel.into_stream(), FixtureDirectory::default()).await;
        Ok(())
    }
}

#[derive(Default)]
struct FixtureDirectory {
    listed: bool,
}

impl russh_sftp::server::Handler for FixtureDirectory {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, StatusCode> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, _path: SftpString) -> Result<Name, StatusCode> {
        Ok(Name {
            id,
            files: vec![File::dummy("/")],
        })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        self.listed = false;
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn readdir(&mut self, id: u32, _handle: SftpHandle) -> Result<Name, StatusCode> {
        if self.listed {
            return Err(StatusCode::Eof);
        }
        self.listed = true;
        Ok(Name {
            id,
            files: vec![File::new(
                "password-fixture.txt",
                FileAttributes {
                    size: Some(5),
                    uid: Some(1000),
                    user: Some("alice".into()),
                    gid: Some(100),
                    group: Some("staff".into()),
                    permissions: Some(0o100644),
                    ..Default::default()
                },
            )],
        })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, StatusCode> {
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: String::new(),
            language_tag: String::new(),
        })
    }
}

fn fixture_key(seed: u8) -> PrivateKey {
    PrivateKey::new(Ed25519Keypair::from_seed(&[seed; 32]).into(), "").unwrap()
}

async fn attempt(
    endpoint: &Endpoint,
    store: &Path,
    host_decision: Option<(TrustDecision, Option<String>, String)>,
    password: Option<Option<&str>>,
) -> Result<BrowserSession> {
    let (sender, mut prompts) = mpsc::unbounded_channel();
    let connect = tokio::spawn(BrowserSession::connect(
        endpoint.clone(),
        Authentication::Password,
        store.to_owned(),
        sender,
    ));
    if let Some((decision, expected_saved, new_fingerprint)) = host_decision {
        let Some(Prompt::HostKey {
            saved_fingerprint,
            fingerprint,
            answer,
            ..
        }) = prompts.recv().await
        else {
            panic!("expected host-key verification before any credentials");
        };
        assert_eq!(saved_fingerprint, expected_saved);
        assert_eq!(fingerprint, new_fingerprint);
        assert!(answer.send(decision).is_ok());
    }
    if let Some(value) = password {
        let Some(Prompt::Secret {
            is_passphrase: false,
            answer,
            ..
        }) = prompts.recv().await
        else {
            panic!("expected an SSH password prompt after host verification");
        };
        assert!(
            answer
                .send(value.map(|value| Secret {
                    value: value.to_owned(),
                    from_wallet: false
                }))
                .is_ok()
        );
    }
    let result = connect.await?;
    while let Ok(prompt) = prompts.try_recv() {
        assert!(
            matches!(prompt, Prompt::Authenticating),
            "unexpected extra prompt"
        );
    }
    result
}

#[tokio::test]
async fn verifies_host_rotation_and_password_authentication_over_loopback() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let endpoint = Endpoint::parse(
            "127.0.0.1",
            USER,
            &listener.local_addr()?.port().to_string(),
        )?;
        let trust = tempfile::tempdir()?;
        let attempts = Arc::new(AtomicUsize::new(0));
        let meter = attempts.clone();
        let server = tokio::spawn(async move {
            for seed in [1, 1, 1, 2, 2, 2, 2, 2] {
                let config = Arc::new(russh::server::Config {
                    keys: vec![fixture_key(seed)],
                    auth_rejection_time: Duration::ZERO,
                    auth_rejection_time_initial: Some(Duration::ZERO),
                    ..Default::default()
                });
                let (stream, _) = listener.accept().await?;
                let handler = PasswordServer {
                    attempts: meter.clone(),
                    channel: None,
                };
                tokio::spawn(russh::server::run_stream(config, stream, handler));
            }
            Ok::<_, anyhow::Error>(())
        });

        let old = fixture_key(1)
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let new = fixture_key(2)
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let session = attempt(
            &endpoint,
            trust.path(),
            Some((TrustDecision::Save, None, old.clone())),
            Some(Some(PASSWORD)),
        )
        .await?;
        let (_, entries) = session.directory(RemotePath::from("."), false).await?;
        assert_eq!(entries[0].name.as_bytes(), b"password-fixture.txt");
        // The names come from the server's `ls -l` line, the IDs from the attributes.
        assert_eq!(entries[0].details.owner, Some((1000, 100)));
        assert_eq!(
            entries[0].details.owner_names,
            Some(("alice".to_owned(), "staff".to_owned()))
        );
        session.disconnect().await;
        assert_eq!(attempts.load(Ordering::SeqCst), 1);

        assert!(
            attempt(&endpoint, trust.path(), None, Some(None))
                .await
                .is_err()
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        let Err(rejected) = attempt(&endpoint, trust.path(), None, Some(Some("wrong"))).await
        else {
            panic!("invalid password was accepted");
        };
        assert_eq!(
            fileclaw_sftp::error_message(&rejected),
            r#"Authentication failed for "fixture-user". The server did not accept the credentials"#
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 2);

        for decision in [TrustDecision::Reject, TrustDecision::Once] {
            assert!(
                attempt(
                    &endpoint,
                    trust.path(),
                    Some((decision, Some(old.clone()), new.clone())),
                    None
                )
                .await
                .is_err()
            );
            assert_eq!(attempts.load(Ordering::SeqCst), 2);
        }
        let session = attempt(
            &endpoint,
            trust.path(),
            Some((TrustDecision::Replace, Some(old), new)),
            Some(Some(PASSWORD)),
        )
        .await?;
        session.disconnect().await;
        let session = attempt(&endpoint, trust.path(), None, Some(Some(PASSWORD))).await?;
        session.disconnect().await;
        assert_eq!(attempts.load(Ordering::SeqCst), 4);
        let (keys, unreadable) = saved_host_keys(trust.path())?;
        assert_eq!(unreadable, 0);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].address, endpoint.address());
        assert_eq!(
            keys[0].fingerprint,
            fixture_key(2)
                .public_key()
                .fingerprint(HashAlg::Sha256)
                .to_string()
        );

        let (sender, mut prompts) = mpsc::unbounded_channel();
        let connect = tokio::spawn(BrowserSession::connect(
            endpoint,
            Authentication::Password,
            trust.path().to_owned(),
            sender,
        ));
        let Some(Prompt::Secret {
            verified_fingerprint: Some(fingerprint),
            retry: false,
            answer,
            ..
        }) = prompts.recv().await
        else {
            panic!("expected the verified fingerprint on the first password prompt");
        };
        assert_eq!(fingerprint, keys[0].fingerprint);
        assert!(
            answer
                .send(Some(Secret {
                    value: "outdated fixture password".to_owned(),
                    from_wallet: true
                }))
                .is_ok()
        );
        assert!(matches!(prompts.recv().await, Some(Prompt::Authenticating)));
        let Some(Prompt::Secret {
            verified_fingerprint: Some(fingerprint),
            retry: true,
            answer,
            ..
        }) = prompts.recv().await
        else {
            panic!("expected a manual prompt after the wallet password was rejected");
        };
        assert_eq!(fingerprint, keys[0].fingerprint);
        assert!(
            answer
                .send(Some(Secret {
                    value: PASSWORD.to_owned(),
                    from_wallet: false
                }))
                .is_ok()
        );
        let session = connect.await??;
        session.disconnect().await;
        assert_eq!(attempts.load(Ordering::SeqCst), 6);
        server.await??;
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("Password fixture timed out")?
}

#[derive(PartialEq)]
enum ExpectedPrompt {
    None,
    Password,
    Passphrase,
}

async fn connect_with_preferences(
    keys: fileclaw_sftp::browser::KeyPreferences,
    expected: ExpectedPrompt,
) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let endpoint = Endpoint::parse(
        "127.0.0.1",
        USER,
        &listener.local_addr()?.port().to_string(),
    )?;
    let store = tempfile::tempdir()?;
    let attempts = Arc::new(AtomicUsize::new(0));
    let handler = PasswordServer {
        attempts: attempts.clone(),
        channel: None,
    };
    tokio::spawn(async move {
        let config = Arc::new(russh::server::Config {
            keys: vec![fixture_key(1)],
            auth_rejection_time: Duration::ZERO,
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let (stream, _) = listener.accept().await.unwrap();
        russh::server::run_stream(config, stream, handler)
            .await
            .unwrap()
            .await
            .unwrap();
    });
    let (sender, mut prompts) = mpsc::unbounded_channel();
    let task = tokio::spawn(BrowserSession::connect_with_keys(
        endpoint,
        Authentication::Password,
        store.path().into(),
        sender,
        Default::default(),
        keys,
    ));
    let Some(Prompt::HostKey { answer, .. }) = prompts.recv().await else {
        panic!("host verification required");
    };
    assert!(answer.send(TrustDecision::Once).is_ok());
    let mut task = task;
    let mut prompted = false;
    let session = loop {
        tokio::select! {
            result = &mut task => break result??,
            Some(prompt) = prompts.recv() => match prompt {
                Prompt::Authenticating => (),
                Prompt::Secret { is_passphrase, key_name, answer, .. } => {
                    assert!(!prompted && expected != ExpectedPrompt::None);
                    prompted = true;
                    assert_eq!(is_passphrase, expected == ExpectedPrompt::Passphrase);
                    if is_passphrase {
                        assert_eq!(key_name.as_deref(), Some("locked key"));
                    }
                    assert!(answer.send(Some(Secret { value: PASSWORD.into(), from_wallet: false })).is_ok());
                }
                _ => panic!("unexpected host prompt"),
            }
        }
    };
    session.disconnect().await;
    assert_eq!(prompted, expected != ExpectedPrompt::None);
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        usize::from(expected == ExpectedPrompt::Password)
    );
    Ok(())
}

#[tokio::test]
async fn managed_key_login_skips_missing_and_rejected_keys() -> Result<()> {
    use fileclaw_sftp::browser::{KeyPreferences, inspect_private_key};
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("test key");
    let other = temp.path().join("other");
    let bad = temp.path().join("not a key");
    std::fs::write(&bad, "not a private key")?;
    assert!(inspect_private_key(&bad).is_err());
    fixture_key(7).write_openssh_file(&file, Default::default())?;
    fixture_key(8).write_openssh_file(&other, Default::default())?;
    let info = inspect_private_key(&file)?;
    assert_eq!(info.algorithm, "ssh-ed25519");
    assert_eq!(
        info.fingerprint,
        fixture_key(7)
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string()
    );
    tokio::time::timeout(
        Duration::from_secs(8),
        connect_with_preferences(
            KeyPreferences {
                files: vec![temp.path().join("missing"), other, file],
                agent_socket: Some(temp.path().join("missing-agent")),
            },
            ExpectedPrompt::None,
        ),
    )
    .await?
}

#[tokio::test]
#[ignore = "requires OpenSSH ssh-agent and ssh-add"]
async fn signs_via_isolated_ssh_agent() -> Result<()> {
    use std::process::{Command, Stdio};
    let temp = tempfile::tempdir()?;
    let socket = temp.path().join("test-agent");
    let file = temp.path().join("identity");
    fixture_key(7).write_openssh_file(&file, Default::default())?;
    struct Agent(std::process::Child);
    impl Drop for Agent {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _agent = Agent(
        Command::new("ssh-agent")
            .args(["-D", "-a"])
            .arg(&socket)
            .stdout(Stdio::null())
            .spawn()?,
    );
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        Command::new("ssh-add")
            .env("SSH_AUTH_SOCK", &socket)
            .arg(&file)
            .status()?
            .success()
    );
    std::fs::remove_file(file)?;
    tokio::time::timeout(
        Duration::from_secs(8),
        connect_with_preferences(
            fileclaw_sftp::browser::KeyPreferences {
                files: vec![],
                agent_socket: Some(socket),
            },
            ExpectedPrompt::None,
        ),
    )
    .await?
}

#[tokio::test]
async fn unlocks_managed_key_and_falls_back_to_password_after_rejection() -> Result<()> {
    use fileclaw_sftp::browser::{KeyPreferences, inspect_private_key};
    use russh::keys::ssh_key::{Cipher, Kdf};
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("locked key");
    let key = fixture_key(7);
    key.encrypt_with(
        Cipher::Aes256Ctr,
        Kdf::Bcrypt {
            salt: vec![1; 16],
            rounds: 1,
        },
        42,
        PASSWORD,
    )?
    .write_openssh_file(&file, Default::default())?;
    assert_eq!(
        inspect_private_key(&file)?.fingerprint,
        key.public_key().fingerprint(HashAlg::Sha256).to_string()
    );
    let keys = KeyPreferences {
        files: vec![file.clone()],
        agent_socket: None,
    };
    tokio::time::timeout(
        Duration::from_secs(8),
        connect_with_preferences(keys.clone(), ExpectedPrompt::Passphrase),
    )
    .await??;
    fixture_key(8).write_openssh_file(&file, Default::default())?;
    tokio::time::timeout(
        Duration::from_secs(8),
        connect_with_preferences(keys, ExpectedPrompt::Password),
    )
    .await?
}
