use super::{HostVerifier, Prompt, request_secret};
use anyhow::{Context, Result, bail, ensure};
use russh::client::{AuthResult, Handle};
use russh::keys::agent::{AgentIdentity, client::AgentClient};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, decode_secret_key};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::timeout;

#[derive(Clone, Default)]
pub struct KeyPreferences {
    pub files: Vec<PathBuf>,
    pub agent_socket: Option<PathBuf>,
}

pub struct KeyInfo {
    pub algorithm: String,
    pub fingerprint: String,
    pub comment: String,
}

fn read_key(path: &Path) -> Result<zeroize::Zeroizing<String>> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::File::options()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)
        .context("Cannot open private key file")?;
    ensure!(file.metadata()?.is_file(), "Choose a regular key file");
    let mut text = zeroize::Zeroizing::new(String::new());
    file.take(1024 * 1024 + 1)
        .read_to_string(&mut text)
        .context("Cannot read private key file")?;
    ensure!(text.len() <= 1024 * 1024, "Key file is too large");
    Ok(text)
}

#[test]
fn private_key_input_is_zeroizing() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), "test key input").unwrap();
    let input: zeroize::Zeroizing<String> = read_key(file.path()).unwrap();
    assert_eq!(input.as_str(), "test key input");
}

pub fn inspect_private_key(path: &Path) -> Result<KeyInfo> {
    let text = read_key(path)?;
    // OpenSSH keeps the public portion available even when the key is locked.
    let key = match PrivateKey::from_openssh(text.as_bytes()) {
        Ok(key) => key,
        Err(_) => match decode_secret_key(&text, None) {
            Ok(key) => key,
            Err(russh::keys::Error::KeyIsEncrypted) => {
                return Ok(KeyInfo {
                    algorithm: "Encrypted".into(),
                    fingerprint: String::new(),
                    comment: String::new(),
                });
            }
            Err(_) => bail!("Choose a supported SSH private key file"),
        },
    };
    Ok(KeyInfo {
        algorithm: key.algorithm().to_string(),
        fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
        comment: key.comment().to_string(),
    })
}

type Session = Handle<HostVerifier>;

async fn try_agent(ssh: &mut Session, user: &str, socket: &Path) -> Result<bool> {
    let Ok(Ok((mut agent, identities))) = timeout(Duration::from_secs(5), async {
        let mut agent = AgentClient::connect_uds(socket).await?;
        let identities = agent.request_identities().await?;
        Ok::<_, russh::keys::Error>((agent, identities))
    })
    .await
    else {
        return Ok(false);
    };
    for identity in identities {
        let result = timeout(Duration::from_secs(30), async {
            match identity {
                AgentIdentity::PublicKey { key, .. } => {
                    ssh.authenticate_publickey_with(user, key, Some(HashAlg::Sha256), &mut agent)
                        .await
                }
                AgentIdentity::Certificate { certificate, .. } => {
                    ssh.authenticate_certificate_with(
                        user,
                        certificate,
                        Some(HashAlg::Sha256),
                        &mut agent,
                    )
                    .await
                }
            }
        })
        .await
        .context("SSH agent authentication timed out after 30 seconds")??;
        if result.success() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) async fn authenticate_file(
    ssh: &mut Session,
    user: &str,
    path: PathBuf,
    prompts: &mpsc::UnboundedSender<Prompt>,
    optional: bool,
) -> Result<Option<AuthResult>> {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let input = tokio::task::spawn_blocking(move || read_key(&path)).await?;
    let text = match input {
        Ok(text) => text,
        Err(_) if optional => return Ok(None),
        Err(error) => return Err(error),
    };
    let key = match decode_secret_key(&text, None) {
        Ok(key) => key,
        Err(russh::keys::Error::KeyIsEncrypted) => {
            let secret = request_secret(prompts, Some(name), None, false).await?;
            tokio::task::spawn_blocking(move || decode_secret_key(&text, Some(&secret.value)))
                .await?
                .map_err(|_| anyhow::anyhow!("Could not unlock the selected key file"))?
        }
        Err(_) if optional => return Ok(None),
        Err(_) => bail!("Could not open the selected private key file"),
    };
    let _ = prompts.send(Prompt::Authenticating);
    let result = timeout(
        Duration::from_secs(20),
        ssh.authenticate_publickey(
            user,
            PrivateKeyWithHashAlg::new(Arc::new(key), Some(HashAlg::Sha256)),
        ),
    )
    .await
    .context("Authentication timed out after 20 seconds")??;
    Ok(Some(result))
}

impl KeyPreferences {
    pub(super) async fn authenticate(
        self,
        ssh: &mut Session,
        user: &str,
        prompts: &mpsc::UnboundedSender<Prompt>,
    ) -> Result<bool> {
        if let Some(socket) = self.agent_socket
            && try_agent(ssh, user, &socket).await?
        {
            return Ok(true);
        }
        for path in self.files {
            if authenticate_file(ssh, user, path, prompts, true)
                .await?
                .is_some_and(|r| r.success())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
