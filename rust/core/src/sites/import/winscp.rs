//! WinSCP's exported INI stores one section per saved session. Only read
//! connection fields, never passwords, commands or cached host keys.
use super::*;

// WinSCP escapes bytes as %HH and prefixes UTF-8 strings with an escaped BOM.
// A literal '+' is not a space. Don't guess a legacy Windows code page.
fn decode(value: &str) -> Result<String> {
    let mut bytes = value.bytes();
    let mut out = Vec::with_capacity(value.len());
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut digit = || {
                bytes
                    .next()
                    .and_then(|b| (b as char).to_digit(16))
                    .context("Invalid WinSCP escape")
            };
            out.push((digit()? * 16 + digit()?) as u8);
        } else {
            out.push(b);
        }
    }
    let text = std::str::from_utf8(&out).context("Unsupported WinSCP text encoding")?;
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

#[derive(Default)]
struct Session<'a> {
    host: &'a str,
    user: &'a str,
    port: &'a str,
    protocol: &'a str,
    local: &'a str,
    remote: &'a str,
    key: &'a str,
    workspace: bool,
    credentials: bool,
    other: bool,
}

impl<'a> Session<'a> {
    fn read(&mut self, line: &'a str) {
        let Some((key, value)) = line.split_once('=') else {
            return;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "hostname" => self.host = value,
            "username" => self.user = value,
            "portnumber" => self.port = value,
            "fsprotocol" => self.protocol = value,
            "localdirectory" => self.local = value,
            "remotedirectory" => self.remote = value,
            "publickeyfile" => self.key = value,
            "isworkspace" => self.workspace = value != "0" && !value.eq_ignore_ascii_case("false"),
            "password" | "passwordplain" | "passphrase" | "passphraseplain" => {
                self.credentials = true
            }
            _ => self.other = true,
        }
    }

    fn connection(&self, notes: &mut Vec<&'static str>) -> Result<Connection> {
        // WinSCP defaults to SFTP with SCP fallback (1). FileClaw uses SFTP only.
        ensure!(
            matches!(self.protocol, "" | "1" | "2"),
            "Only SFTP is supported"
        );
        let host = decode(self.host)?;
        let user = decode(self.user)?;
        let (user, host) = host.rsplit_once('@').unwrap_or((&user, &host));
        ensure!(!user.contains(':'), "Invalid username");
        let endpoint = Endpoint::parse(host, user, self.port)
            .map_err(|_| anyhow::anyhow!("Missing or invalid host, user or port"))?;
        let mut remote = decode(self.remote)?;
        if remote.chars().any(char::is_control)
            || remote.contains('\\')
            || remote.as_bytes().get(1) == Some(&b':')
        {
            notes.push("Unsupported remote path omitted");
            remote.clear();
        }
        if self.credentials {
            notes.push("Stored credentials discarded");
        }
        if self.other {
            notes.push("Additional site settings omitted (unsupported)");
        }
        let key = decode(self.key)?;
        imported_connection(
            endpoint,
            &decode(self.local)?,
            remote,
            (!key.is_empty()).then_some(key.as_str()),
            notes,
        )
    }
}

pub(super) fn parse(text: &str, import: &mut Import) -> Result<()> {
    let mut lines = text.lines().map(str::trim).peekable();
    let mut paths = HashSet::new();
    let mut count = 0;
    while let Some(line) = lines.next() {
        let Some((section, raw)) = line
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.split_once('\\'))
        else {
            continue;
        };
        if !section.eq_ignore_ascii_case("Sessions") || raw.contains('\\') {
            continue;
        }
        count += 1;
        ensure!(count <= MAX_ENTRIES, "Export exceeds 2,000 sites");
        let mut session = Session::default();
        while let Some(field) = lines.next_if(|line| !line.starts_with('[')) {
            session.read(field);
        }
        let Ok(path) = decode(raw) else {
            import
                .preview
                .lines
                .push("Skipped site with invalid WinSCP name encoding".into());
            continue;
        };
        if path.eq_ignore_ascii_case("Default Settings") || session.workspace {
            continue;
        }
        let mut folders = Vec::new();
        let mut rest = path.as_str();
        while let Some((folder, tail)) = rest.split_once('/') {
            ensure!(
                folders.len() < 24 && valid_name(folder.trim()),
                "Invalid or excessively nested WinSCP folder"
            );
            folders.push(folder.trim().to_owned());
            paths.insert(path[..path.len() - tail.len()].to_owned());
            ensure!(paths.len() <= MAX_ENTRIES, "Export exceeds 2,000 folders");
            rest = tail;
        }
        import.add(folders, rest.trim(), |notes| session.connection(notes));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::parse;
    use super::*;

    #[test]
    fn imports_sessions_without_credentials_or_workspace_copies() -> Result<()> {
        let ini = format!(
            "\u{feff}{}",
            include_str!("../fixtures/winscp.ini").replace('\n', "\r\n")
        );
        let mut book = Book::default();
        let preview = parse(&ini, &book)?;
        assert_eq!(preview.lines.len(), 2);
        let line = &preview.lines[0];
        assert!(line.contains("Lab › Team A › Café"));
        assert!(line.contains("Unsupported local path") && line.contains("unsupported key"));
        assert!(line.contains("Stored credentials discarded"));
        assert!(!preview.lines.join("").contains("discard-"));
        let id = preview.apply(&mut book, false)?.unwrap();
        let site = book.entry(id)?;
        assert_eq!(site.name, "Café");
        assert_eq!(book.entry(site.parent.unwrap())?.name, "Team A");
        let c = site.connection.as_ref().unwrap();
        assert_eq!(c.endpoint.user(), "alice+work");
        assert_eq!(c.endpoint.host(), "example.test");
        assert_eq!(c.endpoint.port(), 2222);
        assert_eq!(c.remote, "/srv/My café%");
        assert!(c.local.is_empty() && c.wallet.is_none() && c.key.is_none());
        let other = book.entries.last().unwrap().connection.as_ref().unwrap();
        assert_eq!(other.endpoint.port(), 22);
        assert_eq!(other.local, "/tmp/local");
        assert_eq!(
            other.key.as_deref(),
            Some(Path::new("/home/bob/.ssh/test key"))
        );
        assert!(!serde_json::to_string(&book)?.contains("discard-"));
        let again = parse(&ini, &book)?;
        assert!(again.lines.iter().all(|l| l.contains("Duplicate")));
        assert_eq!(again.apply(&mut book, false)?, None);
        parse(&ini, &book)?.apply(&mut book, true)?;
        assert!(book.entries.iter().any(|e| e.name == "Café (2)"));
        Ok(())
    }

    #[test]
    fn skips_invalid_and_non_sftp_sessions() -> Result<()> {
        let mut ini = String::new();
        for protocol in ["0", "5", "6", "7", "99", "invalid"] {
            ini.push_str(&format!(
                "[Sessions\\other]\nHostName=host\nUserName=user\nFSProtocol={protocol}\n"
            ));
        }
        ini.push_str(
            r"[Sessions\bad%0Aname]
HostName=user@host
[Sessions\bad-port]
HostName=user@host
PortNumber=99999
[Sessions\bad-escape]
HostName=host
UserName=%GG
[Sessions\missing-user]
HostName=host
[Sessions\ok]
FSProtocol=1
HostName=user@host
PublicKeyFile=/tmp/unsupported.PPK
",
        );
        let preview = parse(&ini, &Book::default())?;
        assert_eq!(preview.sites.len(), 1);
        assert_eq!(preview.sites[0].name, "ok");
        assert!(preview.sites[0].connection.key.is_none());
        assert_eq!(
            preview
                .lines
                .iter()
                .filter(|l| l.contains("Skipped"))
                .count(),
            10
        );
        Ok(())
    }

    #[test]
    fn rejects_non_sessions_and_excessive_nesting() {
        for ini in [
            "[Other]\nHostName=host",
            &format!("[Sessions\\{}site]", "a/".repeat(25)),
            &"[Sessions\\a]\n".repeat(2001),
        ] {
            assert!(parse(ini, &Book::default()).is_err());
        }
    }
}
