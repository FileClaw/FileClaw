//! What Quickconnect's Host field accepts: a host name or address, optionally with the user,
//! port and folder around it, or a whole `sftp://` URL.
use anyhow::{Context, Result, ensure};
use cxx_qt_lib::{QMap, QMapPair_QString_QVariant, QString, QVariant};
use fileclaw_sftp::browser::{Endpoint, RemotePath};

use crate::ffi;

/// The parts of an address, not yet checked beyond what splitting it needs.
#[derive(Default, PartialEq)]
pub(super) struct Address {
    /// An IPv6 address with a port keeps its brackets.
    host: String,
    port: Option<String>,
    user: Option<String>,
    password: Option<String>,
    /// An absolute folder. A lone slash means none, as many programs add it to any URL.
    path: Option<String>,
    /// Written with `sftp://`: percent-encoded, and complete without the other fields.
    url: bool,
}

impl Address {
    pub(super) fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        let (url, rest) = match text.split_once("://") {
            Some((scheme, rest)) if !scheme.contains('/') => {
                ensure!(
                    scheme.eq_ignore_ascii_case("sftp"),
                    "Only sftp:// addresses are supported"
                );
                (true, rest)
            }
            _ => (false, text),
        };
        let decode = |part: &str| {
            if url {
                decode(part)
            } else {
                Ok(part.to_owned())
            }
        };
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (login, server) = match authority.rsplit_once('@') {
            Some((login, server)) => (Some(login), server),
            None => (None, authority),
        };
        let (mut user, mut password) = (None, None);
        if let Some(login) = login {
            let (name, secret) = match login.split_once(':') {
                Some((name, secret)) => (name, Some(secret)),
                None => (login, None),
            };
            // WinSCP adds the host key's fingerprint after a semicolon. The host key is
            // verified on connecting, whatever a URL says.
            let name = if url {
                name.split(';').next().unwrap_or_default()
            } else {
                name
            };
            user = Some(decode(name)?);
            password = secret.map(decode).transpose()?;
        }
        let (host, port) = split_port(server);
        let path = decode(path)?;
        ensure!(
            !path.chars().any(char::is_control),
            "The folder in this address contains control characters"
        );
        Ok(Self {
            host: host.to_owned(),
            port: port.filter(|port| !port.is_empty()).map(str::to_owned),
            user: user.filter(|user| !user.is_empty()),
            password: password.filter(|password| !password.is_empty()),
            path: (!path.trim_matches('/').is_empty()).then_some(path),
            url,
        })
    }

    /// The endpoint with the user and port fields filled in, and the folder to open.
    pub(super) fn endpoint(&self, user: &str, port: &str) -> Result<(Endpoint, RemotePath)> {
        let user = self.user.as_deref().unwrap_or(user);
        let port = self.port.as_deref().unwrap_or(port);
        let endpoint = Endpoint::parse(&self.host, user, port)?;
        let folder = self.path.clone().unwrap_or_else(|| ".".into());
        Ok((endpoint, RemotePath::from(folder)))
    }
}

/// `host:port` or `[address]:port`. Anything else stays in the host, for its check to refuse.
fn split_port(server: &str) -> (&str, Option<&str>) {
    if server.parse::<std::net::Ipv6Addr>().is_ok() {
        return (server, None);
    }
    match server.rsplit_once(':') {
        Some((host, port)) if host.ends_with(']') || !host.contains(':') => (host, Some(port)),
        _ => (server, None),
    }
}

fn decode(text: &str) -> Result<String> {
    const INVALID: &str = "This address has an invalid % code";
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let mut digit = || {
            rest.next()
                .and_then(|byte| char::from(byte).to_digit(16))
                .context(INVALID)
        };
        let value = digit()? * 16 + digit()?;
        bytes.push(value as u8);
    }
    // The error of from_utf8 would carry the text, which can be a password.
    String::from_utf8(bytes).ok().context(INVALID)
}

/// What is wrong with each field, by name. Empty when a connection can be attempted.
fn field_errors(address: &str, user: &str, port: &str) -> Vec<(&'static str, String)> {
    let (address, mut errors) = match Address::parse(address) {
        Ok(address) => (address, Vec::new()),
        Err(error) => (Address::default(), vec![("host", error.to_string())]),
    };
    let user = address.user.as_deref().unwrap_or(user);
    let port = address.port.as_deref().unwrap_or(port);
    if errors.is_empty()
        && let Err(error) = Endpoint::parse(&address.host, "user", "")
    {
        errors.push(("host", error.to_string()));
    }
    if let Err(error) = Endpoint::parse("localhost", user, "") {
        errors.push(("user", error.to_string()));
    }
    if let Err(error) = Endpoint::parse("localhost", "user", port) {
        errors.push(("port", error.to_string()));
    }
    errors
}

type Row = QMap<QMapPair_QString_QVariant>;

fn row<'a>(values: impl IntoIterator<Item = (&'a str, &'a str)>) -> QVariant {
    let mut row = Row::default();
    for (key, value) in values {
        row.insert(QString::from(key), QVariant::from(&QString::from(value)));
    }
    QVariant::from(&row)
}

impl ffi::ConnectionBrowser {
    pub(super) fn split_address(&self, text: &QString) -> QVariant {
        let Ok(address) = Address::parse(&text.to_string()) else {
            return row([]);
        };
        let host = format!(
            "{}{}",
            address.host,
            address.path.as_deref().unwrap_or_default()
        );
        let mut parts = vec![("host", host.as_str())];
        for (key, value) in [
            ("user", &address.user),
            ("password", &address.password),
            ("port", &address.port),
        ] {
            if let Some(value) = value {
                parts.push((key, value));
            }
        }
        if address.url {
            parts.push(("url", "sftp"));
        }
        row(parts)
    }

    pub(super) fn quickconnect_errors(
        &self,
        address: &QString,
        user: &QString,
        port: &QString,
    ) -> QVariant {
        let errors = field_errors(&address.to_string(), &user.to_string(), &port.to_string());
        row(errors.iter().map(|(key, text)| (*key, text.as_str())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str) -> [String; 5] {
        let address = Address::parse(text).unwrap();
        [
            address.host,
            address.port.unwrap_or_default(),
            address.user.unwrap_or_default(),
            address.password.unwrap_or_default(),
            address.path.unwrap_or_default(),
        ]
    }

    #[test]
    fn splits_urls_and_short_addresses() {
        for (text, expected) in [
            (
                "sftp://alex@example.com:2222/var/www",
                ["example.com", "2222", "alex", "", "/var/www"],
            ),
            ("  SFTP://example.com/ ", ["example.com", "", "", "", ""]),
            (
                "sftp://a%40b:p%3Aw%2F1@host/My%20files/50%25",
                ["host", "", "a@b", "p:w/1", "/My files/50%"],
            ),
            (
                "sftp://alex;fingerprint=ssh-ed25519-x@host",
                ["host", "", "alex", "", ""],
            ),
            (
                "sftp://alex@[2001:db8::1]:22/srv",
                ["[2001:db8::1]", "22", "alex", "", "/srv"],
            ),
            ("2001:db8::1/srv", ["2001:db8::1", "", "", "", "/srv"]),
            (
                "alex@example.com:/var/www",
                ["example.com", "", "alex", "", "/var/www"],
            ),
            ("host/50%25/a://b", ["host", "", "", "", "/50%25/a://b"]),
            ("example.com:2222", ["example.com", "2222", "", "", ""]),
        ] {
            assert_eq!(parts(text), expected, "{text}");
        }
        for text in [
            "ftp://host",
            "sftp://host/%zz",
            "sftp://host/%f",
            "sftp://host/%ff",
            "sftp://host/a%0Ab",
        ] {
            assert!(Address::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn names_every_invalid_field() {
        let fields = |address, user, port| {
            field_errors(address, user, port)
                .into_iter()
                .map(|(field, _)| field)
                .collect::<Vec<_>>()
        };
        assert_eq!(fields("example.com/srv", "alex", ""), [""; 0]);
        assert_eq!(fields("alex@example.com:2222", "", ""), [""; 0]);
        assert_eq!(fields("exa mple", "", "99999"), ["host", "user", "port"]);
        assert_eq!(fields("ftp://host", "alex", "22"), ["host"]);
        assert_eq!(fields("", "alex", "0"), ["host", "port"]);
        assert_eq!(fields("host:x", "alex", ""), ["port"]);
        assert_eq!(fields("[::1", "alex", ""), ["host"]);
    }

    #[test]
    fn errors_never_repeat_a_password() {
        for (_, error) in field_errors("sftp://alex:secret%ff@host", "alex", "") {
            assert!(!error.contains("secret"), "{error}");
        }
    }

    #[test]
    fn opens_the_folder_or_the_start_folder() {
        let open = |text| {
            Address::parse(text)
                .unwrap()
                .endpoint("alex", "2222")
                .unwrap()
        };
        let (endpoint, folder) = open("example.com/var/www");
        assert_eq!(endpoint.address(), "example.com:2222");
        assert_eq!(
            (endpoint.user(), folder.as_bytes()),
            ("alex", &b"/var/www"[..])
        );
        assert_eq!(open("example.com").1.as_bytes(), b".");
    }
}
