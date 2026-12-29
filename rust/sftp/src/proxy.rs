//! Generic proxies for the SFTP connection: HTTP/1.1 CONNECT, SOCKS 4 (with the 4a
//! hostname extension), SOCKS 5 and SSH (a jump host). Each opens a tunnel to the SFTP
//! server, and the SSH session then runs inside it, so the server's host key is still
//! verified end to end.
//!
//! Hostnames go to the proxy unresolved, so the proxy resolves them. SOCKS 4 can only
//! carry IPv4 addresses and hostnames. The SSH proxy is dialled in `browser.rs`, because it
//! needs the host-key verifier and the login prompts; this module only checks its settings.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr};

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::errors::Unreachable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Socks4,
    Socks5,
    /// An SSH server that forwards the connection (`direct-tcpip`), like `ssh -J`.
    Ssh,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Proxy {
    kind: ProxyKind,
    host: String,
    port: u16,
    user: String,
    password: zeroize::Zeroizing<String>,
    password_host: std::sync::Arc<std::sync::OnceLock<String>>,
}

impl fmt::Debug for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Proxy")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field(
                "password",
                &if self.password.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .finish()
    }
}

impl Proxy {
    pub fn new(kind: ProxyKind, host: &str, port: i32, user: &str, password: &str) -> Result<Self> {
        let host = host.trim();
        ensure!(!host.is_empty(), "Enter the proxy host");
        let port = u16::try_from(port)
            .ok()
            .filter(|port| *port > 0)
            .context("The proxy port must be 1–65535")?;
        ensure!(
            kind != ProxyKind::Socks5 || (user.len() <= 255 && password.len() <= 255),
            "SOCKS 5 user names and passwords are limited to 255 bytes"
        );
        ensure!(
            !user.contains('\0') && !(kind == ProxyKind::Http && user.contains(':')),
            "The proxy user name contains an unsupported character"
        );
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let host = if kind == ProxyKind::Ssh {
            ensure!(!user.trim().is_empty(), "Enter the SSH proxy user name");
            // Normalised like a server address, so its saved host key matches a direct connection.
            crate::browser::Endpoint::parse(host, user, &port.to_string())
                .context("Enter a valid SSH proxy host")?
                .host()
                .to_owned()
        } else {
            host.to_owned()
        };
        Ok(Self {
            kind,
            host,
            port,
            user: if kind == ProxyKind::Ssh {
                user.trim().to_owned()
            } else {
                user.to_owned()
            },
            password: zeroize::Zeroizing::new(password.to_owned()),
            password_host: Default::default(),
        })
    }

    /// Bind an SSH password to its first verified host key, including across retries.
    pub fn bind_password(&self, fingerprint: &str) -> Result<()> {
        ensure!(
            !fingerprint.is_empty()
                && self.password_host.get_or_init(|| fingerprint.to_owned()) == fingerprint,
            "The SSH proxy key changed. Re-enter the proxy password in Settings."
        );
        Ok(())
    }

    pub fn password_host(&self) -> Option<&str> {
        self.password_host.get().map(String::as_str)
    }

    pub fn kind(&self) -> ProxyKind {
        self.kind
    }

    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn user(&self) -> &str {
        &self.user
    }

    pub(crate) fn password(&self) -> &str {
        &self.password
    }

    /// The proxy's address, for messages.
    pub fn address(&self) -> String {
        authority(&self.host, self.port)
    }

    fn requires_tls(&self) -> bool {
        matches!(self.kind, ProxyKind::Http | ProxyKind::Socks5)
            && !self.user.is_empty()
            && !self.host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    }

    async fn secure_stream<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
    ) -> Result<tokio_rustls::client::TlsStream<S>> {
        use tokio_rustls::{
            TlsConnector,
            rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
        };
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[expect(
            deprecated,
            reason = "Share the existing russh ring backend for conventional TLS"
        )]
        let config = ClientConfig::builder_with_provider(
            tokio_rustls::rustls::crypto::ring::default_provider().into(),
        )
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let name = ServerName::try_from(self.host.clone()).context("Invalid TLS proxy host")?;
        TlsConnector::from(std::sync::Arc::new(config))
            .connect(name, stream)
            .await
            .context("Proxy TLS verification failed. Authenticated remote proxies require TLS")
    }

    /// Connects to the proxy and asks it for a tunnel to `host:port`. Not for SSH proxies,
    /// which `DialOptions` dials with host-key verification.
    pub async fn connect(&self, host: &str, port: u16) -> Result<Box<dyn crate::browser::Tunnel>> {
        let stream = tokio::net::TcpStream::connect((self.host.as_str(), self.port))
            .await
            .with_context(|| format!("Could not reach the proxy at {}", self.address()))?;
        let mut stream: Box<dyn crate::browser::Tunnel> = if self.requires_tls() {
            Box::new(self.secure_stream(stream).await?)
        } else {
            Box::new(stream)
        };
        self.open_tunnel(&mut stream, host, port).await?;
        Ok(stream)
    }

    /// Runs the handshake on a stream that is already connected to the proxy.
    async fn open_tunnel<S>(&self, stream: &mut S, host: &str, port: u16) -> Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        match self.kind {
            ProxyKind::Http => self.http(stream, host, port).await,
            ProxyKind::Socks4 => self.socks4(stream, host, port).await,
            ProxyKind::Socks5 => self.socks5(stream, host, port).await,
            ProxyKind::Ssh => bail!("SSH proxies open their tunnel through an SSH session"),
        }
    }

    async fn http<S>(&self, stream: &mut S, host: &str, port: u16) -> Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let target = authority(host, port);
        let mut request =
            zeroize::Zeroizing::new(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n"));
        if !self.user.is_empty() {
            let plain = zeroize::Zeroizing::new(format!("{}:{}", self.user, self.password()));
            let credentials = zeroize::Zeroizing::new(base64(plain.as_bytes()));
            request.push_str("Proxy-Authorization: Basic ");
            request.push_str(&credentials);
            request.push_str("\r\n");
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).await?;
        stream.flush().await?;
        // Read byte by byte: the SSH server's greeting may follow the header in the same packet.
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            ensure!(
                header.len() < 16 * 1024,
                "The HTTP proxy sent an oversized reply"
            );
            let byte = stream
                .read_u8()
                .await
                .context("The HTTP proxy closed the connection")?;
            header.push(byte);
        }
        let status_line = header
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap_or_default();
        let status_line = String::from_utf8_lossy(status_line);
        let mut parts = status_line.split_whitespace();
        let version = parts.next().unwrap_or_default();
        let status = parts.next().and_then(|code| code.parse::<u16>().ok());
        ensure!(
            version.starts_with("HTTP/1."),
            "The proxy did not answer as an HTTP proxy"
        );
        match status {
            Some(200..=299) => Ok(()),
            Some(407) if self.user.is_empty() => {
                bail!("The HTTP proxy requires a user name and password")
            }
            Some(407) => bail!("The HTTP proxy rejected the user name or password"),
            Some(code) => Err(Unreachable(format!(
                "The HTTP proxy refused the connection: {}",
                status_line
                    .trim()
                    .split_once(' ')
                    .map_or(code.to_string(), |(_, rest)| rest.to_owned())
            ))
            .into()),
            None => bail!("The proxy did not answer as an HTTP proxy"),
        }
    }

    async fn socks4<S>(&self, stream: &mut S, host: &str, port: u16) -> Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let mut request = vec![4, 1];
        request.extend_from_slice(&port.to_be_bytes());
        match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(address)) => {
                request.extend_from_slice(&address.octets());
                request.extend_from_slice(self.user.as_bytes());
                request.push(0);
            }
            Ok(IpAddr::V6(_)) => bail!("SOCKS 4 proxies cannot connect to IPv6 addresses"),
            Err(_) => {
                // SOCKS 4a: an invalid address 0.0.0.x asks the proxy to resolve the hostname.
                ensure!(
                    !host.contains('\0'),
                    "The server name contains an unsupported character"
                );
                request.extend_from_slice(&Ipv4Addr::new(0, 0, 0, 1).octets());
                request.extend_from_slice(self.user.as_bytes());
                request.push(0);
                request.extend_from_slice(host.as_bytes());
                request.push(0);
            }
        }
        stream.write_all(&request).await?;
        stream.flush().await?;
        let mut reply = [0; 8];
        stream
            .read_exact(&mut reply)
            .await
            .context("The SOCKS 4 proxy closed the connection")?;
        ensure!(reply[0] == 0, "The proxy did not answer as a SOCKS 4 proxy");
        match reply[1] {
            0x5a => Ok(()),
            0x5c | 0x5d => bail!("The SOCKS 4 proxy could not verify the user name"),
            _ => Err(Unreachable("The SOCKS 4 proxy refused the connection".into()).into()),
        }
    }

    async fn socks5<S>(&self, stream: &mut S, host: &str, port: u16) -> Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let authenticate = !self.user.is_empty();
        let greeting: &[u8] = if authenticate {
            &[5, 2, 0, 2]
        } else {
            &[5, 1, 0]
        };
        stream.write_all(greeting).await?;
        stream.flush().await?;
        let mut choice = [0; 2];
        stream
            .read_exact(&mut choice)
            .await
            .context("The SOCKS 5 proxy closed the connection")?;
        ensure!(
            choice[0] == 5,
            "The proxy did not answer as a SOCKS 5 proxy"
        );
        match choice[1] {
            0 => {}
            2 if authenticate => {
                let mut login = zeroize::Zeroizing::new(Vec::with_capacity(
                    3 + self.user.len() + self.password.len(),
                ));
                login.extend([1, self.user.len() as u8]);
                login.extend_from_slice(self.user.as_bytes());
                login.push(self.password.len() as u8);
                login.extend_from_slice(self.password.as_bytes());
                stream.write_all(&login).await?;
                stream.flush().await?;
                let mut status = [0; 2];
                stream
                    .read_exact(&mut status)
                    .await
                    .context("The SOCKS 5 proxy closed the connection")?;
                ensure!(
                    status[1] == 0,
                    "The SOCKS 5 proxy rejected the user name or password"
                );
            }
            _ if !authenticate => bail!("The SOCKS 5 proxy requires a user name and password"),
            _ => bail!("The SOCKS 5 proxy offers no supported login method"),
        }

        let mut request = vec![5, 1, 0];
        match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(address)) => {
                request.push(1);
                request.extend_from_slice(&address.octets());
            }
            Ok(IpAddr::V6(address)) => {
                request.push(4);
                request.extend_from_slice(&address.octets());
            }
            Err(_) => {
                ensure!(
                    host.len() <= 255,
                    "The server name is too long for a SOCKS 5 proxy"
                );
                request.push(3);
                request.push(host.len() as u8);
                request.extend_from_slice(host.as_bytes());
            }
        }
        request.extend_from_slice(&port.to_be_bytes());
        stream.write_all(&request).await?;
        stream.flush().await?;

        let mut reply = [0; 4];
        stream
            .read_exact(&mut reply)
            .await
            .context("The SOCKS 5 proxy closed the connection")?;
        ensure!(reply[0] == 5, "The proxy did not answer as a SOCKS 5 proxy");
        if reply[1] != 0 {
            return Err(Unreachable(format!(
                "The SOCKS 5 proxy could not connect: {}",
                socks5_error(reply[1])
            ))
            .into());
        }
        // Skip the address the proxy bound for the tunnel.
        let length = match reply[3] {
            1 => 4,
            4 => 16,
            3 => stream.read_u8().await? as usize,
            _ => bail!("The SOCKS 5 proxy sent an invalid reply"),
        };
        let mut bound = vec![0; length + 2];
        stream.read_exact(&mut bound).await?;
        Ok(())
    }
}

fn socks5_error(code: u8) -> &'static str {
    match code {
        1 => "general failure",
        2 => "connection not allowed by its rules",
        3 => "network unreachable",
        4 => "host unreachable",
        5 => "connection refused",
        6 => "TTL expired",
        7 => "command not supported",
        8 => "address type not supported",
        _ => "unknown error",
    }
}

fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = chunk.iter().enumerate().fold(0u32, |value, (i, byte)| {
            value | (u32::from(*byte) << (16 - 8 * i))
        });
        for i in 0..4 {
            if i <= chunk.len() {
                text.push(ALPHABET[(value >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[test]
    fn proxy_password_stays_bound_to_the_verified_key() {
        let proxy = proxy(ProxyKind::Ssh, "alice", "secret");
        let retry = proxy.clone();
        let _: &zeroize::Zeroizing<String> = &proxy.password;
        proxy.bind_password("first").unwrap();
        assert!(retry.bind_password("other").is_err());
        retry.bind_password("first").unwrap();
    }

    fn proxy(kind: ProxyKind, user: &str, password: &str) -> Proxy {
        Proxy::new(kind, "proxy.example", 1080, user, password).unwrap()
    }

    #[tokio::test]
    async fn remote_credentials_require_tls_before_proxy_authentication() {
        for kind in [ProxyKind::Http, ProxyKind::Socks5] {
            let proxy = proxy(kind, "alice", "secret");
            assert!(proxy.requires_tls());
            let (client, mut server) = duplex(8192);
            let (result, first) = tokio::join!(proxy.secure_stream(client), async move {
                let first = server.read_u8().await.unwrap();
                server.shutdown().await.unwrap();
                first
            });
            assert_eq!(first, 22); // TLS handshake record
            assert!(result.is_err());
            assert!(
                !Proxy::new(kind, "127.0.0.1", 1080, "alice", "secret")
                    .unwrap()
                    .requires_tls()
            );
        }
    }

    #[test]
    fn encodes_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64("user:pässword".as_bytes()), "dXNlcjpww6Rzc3dvcmQ=");
    }

    #[test]
    fn validates_settings() {
        assert!(Proxy::new(ProxyKind::Http, " ", 8080, "", "").is_err());
        assert!(Proxy::new(ProxyKind::Http, "proxy", 0, "", "").is_err());
        assert!(Proxy::new(ProxyKind::Http, "proxy", 65536, "", "").is_err());
        assert!(Proxy::new(ProxyKind::Http, "proxy", 8080, "a:b", "").is_err());
        assert_eq!(
            Proxy::new(ProxyKind::Socks5, "[::1]", 1080, "", "")
                .unwrap()
                .address(),
            "[::1]:1080"
        );
        assert!(Proxy::new(ProxyKind::Ssh, "jump.example", 22, " ", "secret").is_err());
        assert!(Proxy::new(ProxyKind::Ssh, "jump_host", 22, "user", "").is_err());
        let ssh = Proxy::new(ProxyKind::Ssh, "Jump.Example", 2222, " user ", "").unwrap();
        assert_eq!(
            (ssh.address(), ssh.user()),
            ("jump.example:2222".to_owned(), "user")
        );
        assert_eq!(
            Proxy::new(ProxyKind::Ssh, "[::1]", 22, "u", "")
                .unwrap()
                .address(),
            "[::1]:22"
        );
        let debug = format!("{:?}", proxy(ProxyKind::Http, "user", "secret"));
        assert!(!debug.contains("secret"));
    }

    #[tokio::test]
    async fn http_connect_with_login_keeps_following_bytes() {
        let (mut client, mut server) = duplex(4096);
        let proxy = proxy(ProxyKind::Http, "user", "pass");
        let server = tokio::spawn(async move {
            let mut request = vec![0; 4096];
            let read = server.read(&mut request).await.unwrap();
            let request = String::from_utf8(request[..read].to_vec()).unwrap();
            server
                .write_all(
                    b"HTTP/1.1 200 Connection established\r\nVia: test\r\n\r\nSSH-2.0-test\r\n",
                )
                .await
                .unwrap();
            request
        });
        proxy
            .open_tunnel(&mut client, "sftp.example", 22)
            .await
            .unwrap();
        let request = server.await.unwrap();
        assert_eq!(
            request,
            "CONNECT sftp.example:22 HTTP/1.1\r\nHost: sftp.example:22\r\nProxy-Authorization: Basic dXNlcjpwYXNz\r\n\r\n"
        );
        let mut banner = [0; 14];
        client.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"SSH-2.0-test\r\n");
    }

    #[tokio::test]
    async fn http_reports_rejection() {
        for (reply, message) in [
            (
                &b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n"[..],
                "requires a user name",
            ),
            (
                b"HTTP/1.0 403 Forbidden\r\n\r\n",
                "refused the connection: 403 Forbidden",
            ),
            (
                b"SSH-2.0-OpenSSH\r\n\r\n",
                "did not answer as an HTTP proxy",
            ),
        ] {
            let (mut client, mut server) = duplex(4096);
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let _ = server.read(&mut request).await;
                let _ = server.write_all(reply).await;
            });
            let error = proxy(ProxyKind::Http, "", "")
                .open_tunnel(&mut client, "[::1]", 22)
                .await
                .unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
    }

    #[tokio::test]
    async fn socks4a_sends_hostname() {
        let (mut client, mut server) = duplex(4096);
        let server = tokio::spawn(async move {
            let mut request = vec![0; 64];
            let read = server.read(&mut request).await.unwrap();
            server
                .write_all(&[0, 0x5a, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
            request.truncate(read);
            request
        });
        proxy(ProxyKind::Socks4, "me", "")
            .open_tunnel(&mut client, "sftp.example", 2222)
            .await
            .unwrap();
        let mut expected = vec![4, 1, 0x08, 0xae, 0, 0, 0, 1, b'm', b'e', 0];
        expected.extend_from_slice(b"sftp.example\0");
        assert_eq!(server.await.unwrap(), expected);
        assert!(
            proxy(ProxyKind::Socks4, "", "")
                .open_tunnel(&mut client, "::1", 22)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn socks5_with_login() {
        let (mut client, mut server) = duplex(4096);
        let server = tokio::spawn(async move {
            let mut greeting = [0; 4];
            server.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting, [5, 2, 0, 2]);
            server.write_all(&[5, 2]).await.unwrap();
            let mut login = [0; 11];
            server.read_exact(&mut login).await.unwrap();
            assert_eq!(&login, b"\x01\x04user\x04pass");
            server.write_all(&[1, 0]).await.unwrap();
            let mut request = [0; 10];
            server.read_exact(&mut request).await.unwrap();
            assert_eq!(request, [5, 1, 0, 1, 127, 0, 0, 1, 0, 22]);
            // A domain-name bound address, followed by the SSH greeting.
            server
                .write_all(&[5, 0, 0, 3, 3, b'a', b'b', b'c', 0, 1])
                .await
                .unwrap();
            server.write_all(b"SSH").await.unwrap();
        });
        proxy(ProxyKind::Socks5, "user", "pass")
            .open_tunnel(&mut client, "127.0.0.1", 22)
            .await
            .unwrap();
        server.await.unwrap();
        let mut banner = [0; 3];
        client.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"SSH");
    }

    #[tokio::test]
    async fn socks5_reports_failures() {
        let (mut client, mut server) = duplex(4096);
        tokio::spawn(async move {
            let mut greeting = [0; 3];
            server.read_exact(&mut greeting).await.unwrap();
            server.write_all(&[5, 0xff]).await.unwrap();
        });
        let error = proxy(ProxyKind::Socks5, "", "")
            .open_tunnel(&mut client, "sftp.example", 22)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("requires a user name"),
            "{error}"
        );

        let (mut client, mut server) = duplex(4096);
        tokio::spawn(async move {
            let mut greeting = [0; 3];
            server.read_exact(&mut greeting).await.unwrap();
            server.write_all(&[5, 0]).await.unwrap();
            let mut request = vec![0; 64];
            let _ = server.read(&mut request).await.unwrap();
            server
                .write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
        });
        let error = proxy(ProxyKind::Socks5, "", "")
            .open_tunnel(&mut client, "sftp.example", 22)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("connection refused"), "{error}");
    }
}
