mod native;
mod winscp;
pub use native::export_sites;

use super::*;
use roxmltree::{Document, Node, ParsingOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;

const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 2000;

pub struct Preview {
    sites: Vec<Candidate>,
    native: Option<native::Archive>,
    pub lines: Vec<String>,
}

struct Candidate {
    folders: Vec<String>,
    name: String,
    connection: Connection,
}

pub fn read_export(path: &Path) -> Result<String> {
    let file = File::options()
        .read(true)
        .custom_flags((OFlags::NONBLOCK | OFlags::NOFOLLOW).bits() as i32)
        .open(path)
        .context("Open a regular site export")?;
    ensure!(file.metadata()?.is_file(), "Choose a regular site export");
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "Export exceeds 4 MiB");
    String::from_utf8(bytes).context("Choose a UTF-8 export")
}

// Exported Unix paths contain a type, prefix length, then length-prefixed components.
// Count Unicode scalar values as the Linux client does, preserving spaces inside names.
fn unix_path(value: &str) -> Option<String> {
    if value.is_empty() {
        return Some(String::new());
    }
    let mut rest = value.strip_prefix("1 0")?;
    let mut path = String::new();
    while !rest.is_empty() {
        let (length, text) = rest.strip_prefix(' ')?.split_once(' ')?;
        let length: usize = length.parse().ok()?;
        if length == 0 {
            return None;
        }
        let mut chars = text.chars();
        chars.nth(length - 1)?;
        rest = chars.as_str();
        let name = &text[..text.len() - rest.len()];
        if matches!(name, "." | "..") || name.contains('/') || name.chars().any(char::is_control) {
            return None;
        }
        path.push('/');
        path.push_str(name);
    }
    Some(if path.is_empty() { "/".into() } else { path })
}

fn field<'a>(node: Node<'a, '_>, tag: &str) -> &'a str {
    node.children()
        .find(|child| child.has_tag_name(tag))
        .and_then(|n| n.text())
        .unwrap_or("")
}

fn connection(node: Node, notes: &mut Vec<&'static str>) -> Result<Connection> {
    ensure!(
        field(node, "Protocol") == "1",
        "Only SFTP is supported (FTP/FTPS skipped)"
    );
    let endpoint = Endpoint::parse(
        field(node, "Host"),
        field(node, "User"),
        field(node, "Port"),
    )
    .map_err(|_| anyhow::anyhow!("Missing or invalid host, user or port"))?;
    let remote = unix_path(field(node, "RemoteDir")).unwrap_or_else(|| {
        notes.push("Unsupported RemoteDir encoding omitted");
        String::new()
    });
    if node
        .children()
        .any(|n| n.has_tag_name("Pass") || n.has_tag_name("Account"))
    {
        notes.push("Stored credentials discarded");
    }
    if node.children().filter(Node::is_element).any(|n| {
        !matches!(
            n.tag_name().name(),
            "Name"
                | "Host"
                | "Port"
                | "Protocol"
                | "User"
                | "Logontype"
                | "Pass"
                | "Account"
                | "Keyfile"
                | "LocalDir"
                | "RemoteDir"
        )
    }) {
        notes.push("Additional site settings omitted (unsupported)");
    }
    let key = (field(node, "Logontype") == "5").then(|| field(node, "Keyfile"));
    imported_connection(endpoint, field(node, "LocalDir"), remote, key, notes)
}

fn imported_connection(
    endpoint: Endpoint,
    local: &str,
    remote: String,
    key: Option<&str>,
    notes: &mut Vec<&'static str>,
) -> Result<Connection> {
    let mut local = local.to_owned();
    if !local.is_empty()
        && (!local.starts_with('/')
            || local.starts_with("//")
            || local.chars().any(char::is_control))
    {
        notes.push("Unsupported local path omitted. Choose a local folder on this computer");
        local.clear();
    }
    let key = match key {
        Some(path)
            if path.starts_with('/')
                && !path.starts_with("//")
                && !path.chars().any(char::is_control)
                && !path.to_ascii_lowercase().ends_with(".ppk") =>
        {
            notes.push("Key checked at connection only");
            Some(PathBuf::from(path))
        }
        Some(_) => {
            notes.push("Missing or unsupported key reference omitted. Choose an OpenSSH key before connecting");
            None
        }
        None => None,
    };
    if key.is_none() {
        notes.push("Ask for password");
    }
    let site = Connection {
        endpoint,
        key,
        local,
        remote,
        wallet: None,
        limit: 0,
        upload_workers: 1,
        parallel: Default::default(),
    };
    site.validate()?;
    Ok(site)
}

pub fn parse(text: &str, book: &Book) -> Result<Preview> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim_start().starts_with('{') {
        return native::preview(text, book);
    }
    let mut import = Import {
        book,
        seen: HashSet::new(),
        preview: Preview {
            sites: vec![],
            native: None,
            lines: vec![],
        },
    };
    if text.trim_start().starts_with('<') {
        filezilla(text, &mut import)?;
    } else {
        winscp::parse(text, &mut import)?;
    }
    ensure!(
        !import.preview.lines.is_empty(),
        "No sites found. Choose a FileClaw JSON, FileZilla XML or WinSCP INI export"
    );
    Ok(import.preview)
}

fn filezilla(xml: &str, import: &mut Import) -> Result<()> {
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 80_000,
            ..Default::default()
        },
    )
    .map_err(|_| {
        anyhow::anyhow!("Invalid or oversized XML. DTDs and external entities are disabled")
    })?;
    let root = doc.root_element();
    // The root element names the export format, version 3.
    ensure!(
        root.has_tag_name("FileZilla3")
            && root
                .attribute("version")
                .is_none_or(|v| v.starts_with("3.")),
        "Choose a supported site export"
    );
    let servers = root
        .children()
        .find(|n| n.has_tag_name("Servers"))
        .context("Export contains no Site Manager section")?;
    ensure!(
        servers
            .descendants()
            .filter(|n| n.has_tag_name("Folder"))
            .count()
            <= MAX_ENTRIES,
        "Export exceeds 2,000 folders"
    );
    for node in servers.descendants().filter(|n| n.has_tag_name("Server")) {
        ensure!(
            import.preview.lines.len() < MAX_ENTRIES,
            "Export exceeds 2,000 sites"
        );
        let mut folders = Vec::new();
        for folder in node.ancestors().skip(1).take_while(|n| *n != servers) {
            ensure!(
                folder.has_tag_name("Folder") && folders.len() < 24,
                "Invalid or excessively nested Site Manager folder"
            );
            let name = folder.text().unwrap_or("").trim();
            ensure!(valid_name(name), "Invalid folder name");
            folders.push(name.to_owned());
        }
        folders.reverse();
        let name = field(node, "Name").trim();
        import.add(folders, name, |notes| connection(node, notes));
    }
    Ok(())
}

struct Import<'a> {
    book: &'a Book,
    seen: HashSet<(Vec<String>, String)>,
    preview: Preview,
}

impl Import<'_> {
    fn add(
        &mut self,
        folders: Vec<String>,
        name: &str,
        build: impl FnOnce(&mut Vec<&'static str>) -> Result<Connection>,
    ) {
        if !valid_name(name) {
            self.preview
                .lines
                .push("Skipped site with missing or invalid name".into());
            return;
        }
        let label = folders
            .iter()
            .map(String::as_str)
            .chain([name])
            .collect::<Vec<_>>()
            .join(" › ");
        let mut notes = Vec::new();
        match build(&mut notes) {
            Ok(connection) => {
                let mut parent = Some(None);
                for folder in &folders {
                    parent = parent.and_then(|id| {
                        self.book
                            .entries
                            .iter()
                            .find(|e| e.parent == id && e.name == *folder && e.connection.is_none())
                            .map(|e| Some(e.id))
                    });
                }
                if !self.seen.insert((folders.clone(), name.to_owned()))
                    || parent.is_some_and(|id| {
                        self.book
                            .entries
                            .iter()
                            .any(|e| e.parent == id && e.name == name)
                    })
                {
                    notes.push("Duplicate");
                }
                let mut line = format!(
                    "{label} — {}@{}",
                    connection.endpoint.user(),
                    connection.endpoint.address()
                );
                for (title, value) in [
                    ("Local", connection.local.as_str()),
                    ("Remote", &connection.remote),
                    (
                        "Key",
                        connection
                            .key
                            .as_deref()
                            .and_then(Path::to_str)
                            .unwrap_or(""),
                    ),
                ] {
                    if !value.is_empty() {
                        line.push_str(&format!("\n{title} · {value}"));
                    }
                }
                line.push_str(&format!("\n{}", notes.join(" · ")));
                self.preview.lines.push(line);
                self.preview.sites.push(Candidate {
                    folders,
                    name: name.into(),
                    connection,
                });
            }
            Err(error) => self
                .preview
                .lines
                .push(format!("{label} — Skipped · {error}")),
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
}

impl Preview {
    pub fn apply(self, book: &mut Book, copies: bool) -> Result<Option<Uuid>> {
        if let Some(archive) = self.native {
            return archive.apply(book, copies);
        }
        let mut first = None;
        let mut suffixes = HashMap::new();
        'sites: for site in self.sites {
            let mut parent = None;
            for folder in site.folders {
                let id = if let Some(entry) = book
                    .entries
                    .iter()
                    .find(|e| e.parent == parent && e.name == folder)
                {
                    ensure!(
                        entry.connection.is_none(),
                        "An existing site blocks an imported folder. Rename the site first"
                    );
                    entry.id
                } else {
                    book.save(Entry {
                        comments: String::new(),
                        id: Uuid::new_v4(),
                        name: folder,
                        parent,
                        connection: None,
                    })?
                };
                parent = Some(id);
            }
            let mut name = site.name.clone();
            let suffix = suffixes.entry((parent, site.name.clone())).or_insert(2);
            while book
                .entries
                .iter()
                .any(|e| e.parent == parent && e.name == name)
            {
                if !copies {
                    continue 'sites;
                }
                name = format!("{} ({suffix})", site.name);
                *suffix += 1;
            }
            let id = book.save(Entry {
                comments: String::new(),
                id: Uuid::new_v4(),
                name,
                parent,
                connection: Some(site.connection),
            })?;
            first.get_or_insert(id);
        }
        Ok(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const EXPORT: &str = include_str!("fixtures/site-export.xml");

    #[test]
    fn imports_linux_export_without_secrets_or_key_access() -> Result<()> {
        let mut book = Book::default();
        let preview = parse(EXPORT, &book)?;
        assert!(!preview.lines.join("").contains("dGVzdA=="));
        let id = preview.apply(&mut book, false)?.unwrap();
        let profile = book.entry(id)?;
        let folder = book.entry(profile.parent.unwrap())?;
        assert_eq!(folder.name, "Nested");
        assert_eq!(book.entry(folder.parent.unwrap())?.name, "Lab");
        let site = profile.connection.as_ref().unwrap();
        assert_eq!(site.endpoint.port(), 40222);
        assert_eq!(site.remote, "/My docs/café");
        assert_eq!(site.local, "/tmp/local");
        assert!(site.key.is_none() && site.wallet.is_none());
        assert_eq!(
            book.entries[3].connection.as_ref().unwrap().key.as_deref(),
            Some(Path::new("/tmp/fixture_key"))
        );
        assert!(!serde_json::to_string(&book)?.contains("dGVzdA=="));
        let again = parse(EXPORT, &book)?;
        assert!(again.lines.iter().all(|l| l.contains("Duplicate")));
        assert_eq!(again.apply(&mut book, false)?, None);
        assert_eq!(book.entries.len(), 4);
        parse(EXPORT, &book)?.apply(&mut book, true)?;
        assert_eq!(book.entries.len(), 6);
        assert_eq!(book.entries[4].name, "Unicode (2)");
        Ok(())
    }

    #[test]
    fn imported_folders_join_an_arranged_book_and_can_be_moved() -> Result<()> {
        let mut book = Book::default();
        let mine = book.save(Entry {
            comments: String::new(),
            id: Uuid::new_v4(),
            name: "Mine".into(),
            parent: None,
            connection: None,
        })?;
        let lab = book.save(Entry {
            comments: String::new(),
            id: Uuid::new_v4(),
            name: "Lab".into(),
            parent: None,
            connection: None,
        })?;
        book.move_entry(mine, None, 1)?;
        let id = parse(EXPORT, &book)?.apply(&mut book, false)?.unwrap();
        // The export's Lab folder merges into the existing one, which keeps its place.
        let top = book.children(None).iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(top[..2], [lab, mine]);
        let nested = book.entry(id)?.parent.unwrap();
        assert_eq!(book.entry(nested)?.parent, Some(lab));
        // Imported folders move like any other, contents included.
        book.move_entry(nested, Some(mine), 0)?;
        assert_eq!(book.entry(id)?.parent, Some(nested));
        assert_eq!(book.entry(nested)?.parent, Some(mine));
        Ok(())
    }

    #[test]
    fn reports_unsupported_values() -> Result<()> {
        let xml = EXPORT
            .replacen("<Protocol>1", "<Protocol>4", 1)
            .replace("/tmp/fixture_key", "/tmp/unsupported.ppk");
        let preview = parse(&xml, &Book::default())?;
        assert_eq!(preview.sites.len(), 1);
        assert!(preview.lines[0].contains("FTP/FTPS"));
        assert!(preview.lines[1].contains("unsupported key"));
        assert!(preview.sites[0].connection.key.is_none());
        let xml = EXPORT
            .replace("1 0 7", "3 0 7")
            .replace("/tmp/fixture_key", "");
        let preview = parse(&xml, &Book::default())?;
        assert!(preview.lines[0].contains("RemoteDir"));
        assert!(preview.sites[0].connection.remote.is_empty());
        assert!(preview.lines[1].contains("Missing"));
        Ok(())
    }

    #[test]
    fn rejects_malformed_or_oversized_input() {
        for xml in [
            "<FileZilla3>",
            "<!DOCTYPE FileZilla3 [<!ENTITY x SYSTEM 'file:///not-read'>]><FileZilla3><Servers>&x;</Servers></FileZilla3>",
            "<other/>",
        ] {
            assert!(parse(xml, &Book::default()).is_err());
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_BYTES + 1).unwrap();
        assert!(read_export(file.path()).is_err());
        for path in ["1 0 3 ab", "1 0 2 ..", "1 0 1 /", "2 0", "1 0 2 🚀"] {
            assert!(unix_path(path).is_none());
        }
        assert_eq!(unix_path("1 0 1 🚀 4 a b ").as_deref(), Some("/🚀/a b "));
        assert_eq!(unix_path("1 0").as_deref(), Some("/"));
    }
}
