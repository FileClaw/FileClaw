//! Connects to a real SFTP server through a real proxy. `tools/proxy-check.sh` starts both
//! and runs this test once per proxy type; it is ignored in a plain `cargo test`.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use fileclaw_sftp::browser::{
    Authentication, BrowserSession, DialOptions, Endpoint, KeyPreferences, Prompt, RemotePath,
    TrustDecision,
};
use fileclaw_sftp::proxy::{Proxy, ProxyKind};
use tokio::sync::mpsc;

fn variable(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("Set {name}"))
}

#[tokio::test]
#[ignore = "needs tools/proxy-check.sh"]
async fn lists_the_server_through_the_proxy() -> Result<()> {
    let directory = PathBuf::from(variable("SFTP_FIXTURE_DIR")?);
    let endpoint = Endpoint::parse(
        "127.0.0.1",
        &variable("SFTP_FIXTURE_USER")?,
        &variable("SFTP_FIXTURE_PORT")?,
    )?;
    let kind = match variable("PROXY_KIND")?.as_str() {
        "http" => ProxyKind::Http,
        "socks4" => ProxyKind::Socks4,
        "socks5" => ProxyKind::Socks5,
        "ssh" => ProxyKind::Ssh,
        other => anyhow::bail!("Unknown PROXY_KIND {other}"),
    };
    let port: i32 = variable("PROXY_PORT")?.parse()?;
    let proxy = Proxy::new(
        kind,
        "127.0.0.1",
        port,
        &std::env::var("PROXY_USER").unwrap_or_default(),
        &std::env::var("PROXY_PASSWORD").unwrap_or_default(),
    )?;
    // The server is addressed by name, so the proxy has to resolve it.
    let endpoint = if std::env::var("PROXY_BY_NAME").is_ok() {
        Endpoint::parse("localhost", endpoint.user(), &endpoint.port().to_string())?
    } else {
        endpoint
    };
    // An SSH proxy without a password logs in with the key, like the SFTP server.
    let dial = DialOptions::new(5, 0)?
        .with_proxy(Some(proxy))
        .with_proxy_keys(KeyPreferences {
            files: vec![directory.join("client_key")],
            agent_socket: None,
        });
    let mut host_prompts = Vec::new();
    let trust = tempfile::tempdir()?;
    let (prompts, mut answers) = mpsc::unbounded_channel();
    let connection = BrowserSession::connect_with_keys(
        endpoint,
        Authentication::KeyFile(directory.join("client_key")),
        trust.path().to_owned(),
        prompts,
        dial,
        KeyPreferences::default(),
    );
    tokio::pin!(connection);
    let session = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            tokio::select! {
                result = &mut connection => break result,
                Some(prompt) = answers.recv() => {
                    if let Prompt::HostKey { answer, proxy, address, .. } = prompt {
                        host_prompts.push((proxy, address));
                        let _ = answer.send(TrustDecision::Once);
                    }
                }
            }
        }
    })
    .await
    .context("Connecting through the proxy timed out")??;
    // The SSH proxy's own key is verified first, then the server's.
    let expected = if kind == ProxyKind::Ssh {
        vec![
            (true, format!("127.0.0.1:{port}")),
            (
                false,
                session
                    .identity()
                    .label()
                    .split_once('@')
                    .unwrap()
                    .1
                    .to_owned(),
            ),
        ]
    } else {
        vec![(
            false,
            session
                .identity()
                .label()
                .split_once('@')
                .unwrap()
                .1
                .to_owned(),
        )]
    };
    ensure!(
        host_prompts == expected,
        "Unexpected host key prompts: {host_prompts:?}"
    );
    let (_, entries) = session.directory(RemotePath::from("."), false).await?;
    ensure!(
        entries
            .iter()
            .any(|entry| entry.name.as_bytes() == b"download.txt"),
        "The listing through the proxy is missing download.txt"
    );
    session.disconnect().await;
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/proxy-check.sh"]
async fn reports_a_rejected_login() -> Result<()> {
    let Ok(port) = std::env::var("PROXY_REJECT_PORT") else {
        return Ok(());
    };
    let kind = if variable("PROXY_KIND")? == "http" {
        ProxyKind::Http
    } else {
        ProxyKind::Socks5
    };
    let proxy = Proxy::new(kind, "127.0.0.1", port.parse()?, "user", "wrong password")?;
    let error = proxy
        .connect("127.0.0.1", variable("SFTP_FIXTURE_PORT")?.parse()?)
        .await
        .err()
        .context("The proxy accepted a wrong password")?;
    ensure!(
        error
            .to_string()
            .contains("rejected the user name or password"),
        "Unexpected error: {error:#}"
    );
    Ok(())
}

/// Connects through the SSH proxy with `decision` for its host key, and returns the error
/// and whether the server's own host key was ever shown.
async fn connect_through_ssh_proxy(
    password: &str,
    decision: TrustDecision,
) -> Result<(anyhow::Error, bool)> {
    let directory = PathBuf::from(variable("SFTP_FIXTURE_DIR")?);
    let endpoint = Endpoint::parse(
        "127.0.0.1",
        &variable("SFTP_FIXTURE_USER")?,
        &variable("SFTP_FIXTURE_PORT")?,
    )?;
    let proxy = Proxy::new(
        ProxyKind::Ssh,
        "127.0.0.1",
        variable("PROXY_PORT")?.parse()?,
        endpoint.user(),
        password,
    )?;
    let dial = DialOptions::new(5, 0)?.with_proxy(Some(proxy));
    let trust = tempfile::tempdir()?;
    let (prompts, mut answers) = mpsc::unbounded_channel();
    let connection = BrowserSession::connect_with_keys(
        endpoint,
        Authentication::KeyFile(directory.join("client_key")),
        trust.path().to_owned(),
        prompts,
        dial,
        KeyPreferences::default(),
    );
    tokio::pin!(connection);
    let mut server_prompted = false;
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            tokio::select! {
                result = &mut connection => break result,
                Some(prompt) = answers.recv() => {
                    if let Prompt::HostKey { answer, proxy, .. } = prompt {
                        server_prompted |= !proxy;
                        let _ = answer.send(if proxy { decision } else { TrustDecision::Once });
                    }
                }
            }
        }
    })
    .await
    .context("Connecting through the SSH proxy timed out")?;
    match result {
        Ok(_) => anyhow::bail!("Connected through the SSH proxy"),
        Err(error) => Ok((error, server_prompted)),
    }
}

#[tokio::test]
#[ignore = "needs tools/proxy-check.sh"]
async fn ssh_proxy_reports_a_rejected_login() -> Result<()> {
    if variable("PROXY_KIND")? != "ssh" {
        return Ok(());
    }
    let (error, server_prompted) =
        connect_through_ssh_proxy("wrong password", TrustDecision::Once).await?;
    ensure!(
        format!("{error:#}").contains("rejected the user name or password") && !server_prompted,
        "Unexpected error: {error:#}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs tools/proxy-check.sh"]
async fn ssh_proxy_reports_a_rejected_host_key() -> Result<()> {
    if variable("PROXY_KIND")? != "ssh" {
        return Ok(());
    }
    let (error, server_prompted) = connect_through_ssh_proxy("", TrustDecision::Reject).await?;
    ensure!(
        format!("{error:#}").contains("SSH proxy host key was rejected") && !server_prompted,
        "Unexpected error: {error:#}"
    );
    Ok(())
}
