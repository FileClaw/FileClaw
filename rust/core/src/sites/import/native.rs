//! Portable Site Manager data. The live book also contains recent connections,
//! wallet references and pending wallet operations, which stay on this machine.
use super::*;
use std::io::Write;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Archive {
    format: String,
    version: u32,
    ordered: bool,
    // Parents precede children, in the order displayed in Site Manager.
    entries: Vec<Entry>,
    bookmarks: Vec<Bookmark>,
}

const FORMAT: &str = "FileClaw-sites";

pub fn export_sites(source: &Path, destination: &Path) -> Result<()> {
    let dir = destination.parent().context("Choose an export directory")?;
    let target = dir.canonicalize()?.join(
        destination
            .file_name()
            .context("Choose an export filename")?,
    );
    let live = source
        .parent()
        .context("Missing site directory")?
        .canonicalize()?
        .join(source.file_name().context("Missing site filename")?);
    ensure!(
        target != live && target != live.with_extension("lock"),
        "Choose a separate site export"
    );
    let book = Book::read(source)?;
    let mut pending = book.children(None);
    pending.reverse();
    let mut entries = Vec::new();
    while let Some(entry) = pending.pop() {
        if entry.connection.is_none() {
            pending.extend(book.children(Some(entry.id)).into_iter().rev());
        }
        let mut portable = entry.clone();
        if let Some(connection) = &mut portable.connection {
            connection.wallet = None;
        }
        entries.push(portable);
    }
    let archive = Archive {
        format: FORMAT.into(),
        version: 1,
        ordered: book.ordered,
        entries,
        bookmarks: book.bookmarks,
    };
    archive.validate()?;
    let bytes = serde_json::to_vec_pretty(&archive)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "Export exceeds 4 MiB");
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(destination).map_err(|e| e.error)?;
    Ok(())
}

impl Archive {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.format == FORMAT && self.version == 1,
            "Unsupported FileClaw site export"
        );
        ensure!(
            !self.entries.is_empty() || !self.bookmarks.is_empty(),
            "No sites, folders or bookmarks to export"
        );
        ensure!(
            self.entries.len() <= MAX_ENTRIES * 2 && self.bookmarks.len() <= MAX_ENTRIES,
            "Too many entries or bookmarks in site export"
        );
        let mut folders = HashMap::new();
        let mut sites = HashSet::new();
        let mut names = HashSet::new();
        for entry in &self.entries {
            ensure!(
                valid_name(&entry.name) && !entry.name.trim().is_empty(),
                "Invalid site or folder name"
            );
            ensure!(
                names.insert((entry.parent, &entry.name))
                    && !folders.contains_key(&entry.id)
                    && !sites.contains(&entry.id),
                "Duplicate site or folder in export"
            );
            let depth = match entry.parent {
                None => 0,
                Some(id) => {
                    *folders
                        .get(&id)
                        .context("Invalid parent folder in export")?
                        + 1
                }
            };
            ensure!(depth <= 24, "Excessively nested site export");
            if let Some(site) = &entry.connection {
                ensure!(
                    site.wallet.is_none(),
                    "Site exports cannot contain wallet references"
                );
                site.validate()?;
                ensure!(
                    site.key
                        .as_ref()
                        .is_none_or(|key| !key.as_os_str().as_encoded_bytes().contains(&0)),
                    "Invalid private key path"
                );
                sites.insert(entry.id);
            } else {
                folders.insert(entry.id, depth);
            }
        }
        ensure!(
            sites.len() <= MAX_ENTRIES && folders.len() <= MAX_ENTRIES,
            "Export exceeds 2,000 sites or folders"
        );
        let mut marks = HashSet::new();
        for mark in &self.bookmarks {
            Book::validate_bookmark(mark.name.trim(), &mark.local, &mark.remote)?;
            ensure!(
                mark.site.is_none_or(|id| sites.contains(&id)),
                "Invalid site for bookmark"
            );
            ensure!(
                marks.insert((mark.site, mark.name.trim().to_lowercase())),
                "Duplicate bookmark in export"
            );
        }
        Ok(())
    }

    pub(super) fn apply(self, book: &mut Book, copies: bool) -> Result<Option<Uuid>> {
        let mut ids = HashMap::new();
        let mut first = None;
        let mut first_folder = None;
        for mut entry in self.entries {
            let old = entry.id;
            entry.parent = entry.parent.map(|id| ids[&id]);
            let existing = |name: &str| {
                book.entries
                    .iter()
                    .find(|e| e.parent == entry.parent && e.name == name)
            };
            if let Some(found) = existing(&entry.name) {
                if entry.connection.is_none() {
                    ensure!(
                        found.connection.is_none(),
                        "An existing site blocks an imported folder. Rename the site first"
                    );
                    ids.insert(old, found.id);
                    continue;
                }
                if !copies {
                    continue;
                }
                entry.name = numbered(&entry.name, |s| existing(s).is_some());
            }
            if self.ordered {
                book.keep_order();
            }
            entry.id = Uuid::new_v4();
            ids.insert(old, entry.id);
            if entry.connection.is_some() {
                first.get_or_insert(entry.id);
            } else {
                first_folder.get_or_insert(entry.id);
            }
            book.save(entry)?;
        }
        let mut first_bookmark = None;
        let mut names = book
            .bookmarks
            .iter()
            .map(|b| (b.site, b.name.to_lowercase()))
            .collect::<HashSet<_>>();
        for mark in self.bookmarks {
            // Never attach a skipped site's bookmarks to an unrelated namesake.
            let site = match mark.site {
                Some(id) => match ids.get(&id) {
                    Some(id) => Some(*id),
                    None => continue,
                },
                None => None,
            };
            let taken = |name: &str| names.contains(&(site, name.to_lowercase()));
            let mut name = mark.name.trim().to_owned();
            if taken(&name) {
                if !copies {
                    continue;
                }
                name = numbered(&name, taken);
            }
            // The archive was validated before preview. Sort the merged list once.
            names.insert((site, name.to_lowercase()));
            let id = Uuid::new_v4();
            book.bookmarks.push(Bookmark {
                id,
                site,
                name,
                local: mark.local,
                remote: mark.remote,
            });
            first_bookmark.get_or_insert(id);
        }
        if first_bookmark.is_some() {
            book.bookmarks.sort_by_cached_key(|b| b.name.to_lowercase());
        }
        Ok(first.or(first_folder).or(first_bookmark))
    }
}

fn numbered(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut n = 2;
    loop {
        let name = format!("{base} ({n})");
        if !taken(&name) {
            return name;
        }
        n += 1;
    }
}

pub(super) fn preview(text: &str, book: &Book) -> Result<Preview> {
    let archive: Archive = serde_json::from_str(text).context("Invalid FileClaw site export")?;
    archive.validate()?;
    let mut lines = Vec::new();
    let mut paths = HashMap::<Uuid, String>::new();
    let mut matched = HashMap::new();
    for entry in &archive.entries {
        let label = match entry.parent {
            None => entry.name.clone(),
            Some(id) => format!("{} › {}", paths[&id], entry.name),
        };
        let parent = match entry.parent {
            None => Some(None),
            Some(id) => matched.get(&id).copied().map(Some),
        };
        let found = parent.and_then(|id| {
            book.entries
                .iter()
                .find(|e| e.parent == id && e.name == entry.name)
        });
        let mut line = if let Some(c) = &entry.connection {
            let mut line = format!("{label} — {}", c.label());
            if found.is_some() {
                line.push_str(" · Duplicate");
            }
            if !c.local.is_empty() {
                line.push_str(&format!("\nLocal · {}", c.local));
            }
            if !c.remote.is_empty() {
                line.push_str(&format!("\nRemote · {}", c.remote));
            }
            if let Some(key) = &c.key {
                line.push_str(&format!("\nKey · {}", key.display()));
            }
            line
        } else {
            if let Some(folder) = found {
                ensure!(
                    folder.connection.is_none(),
                    "An existing site blocks an imported folder. Rename the site first"
                );
                matched.insert(entry.id, folder.id);
            }
            format!("Folder · {label}")
        };
        if !entry.comments.is_empty() {
            line.push_str(&format!("\nNotes · {}", entry.comments));
        }
        lines.push(line);
        paths.insert(entry.id, label);
    }
    let global_names = book
        .bookmarks
        .iter()
        .filter(|b| b.site.is_none())
        .map(|b| b.name.to_lowercase())
        .collect::<HashSet<_>>();
    for mark in &archive.bookmarks {
        let group = mark.site.map_or("Global", |id| paths[&id].as_str());
        let mut line = format!("Bookmark · {group} › {}", mark.name);
        if mark.site.is_none() && global_names.contains(&mark.name.trim().to_lowercase()) {
            line.push_str(" · Duplicate");
        }
        if !mark.local.is_empty() {
            line.push_str(&format!("\nLocal · {}", mark.local));
        }
        if !mark.remote.is_empty() {
            line.push_str(&format!("\nRemote · {}", mark.remote));
        }
        lines.push(line);
    }
    Ok(Preview {
        native: Some(archive),
        sites: vec![],
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn sample(dir: &Path) -> Result<String> {
        let path = dir.join("sites.json");
        let target = dir.join("FileClaw-sites.json");
        let key = dir.join("private-key");
        fs::write(&key, "excluded-key-material")?;
        update(&path, |book| {
            let folder = book.save(Entry {
                id: Uuid::new_v4(),
                parent: None,
                name: "Team".into(),
                comments: "Folder notes".into(),
                connection: None,
            })?;
            let mut connection = Connection {
                endpoint: Endpoint::parse("example.test", "alice", "2222")?,
                key: None,
                wallet: None,
                local: "/home/alice".into(),
                remote: "/srv/café".into(),
                limit: 3,
                upload_workers: 2,
                parallel: SiteParallel {
                    disabled: false,
                    threshold_mib: 512,
                },
            };
            let site = book.save_profile(
                None,
                Some(folder),
                "Zulu",
                "Notes".into(),
                connection.clone(),
                true,
            )?;
            connection.key = Some(key);
            book.save_profile(
                None,
                Some(folder),
                "Alpha",
                String::new(),
                connection.clone(),
                false,
            )?;
            book.move_entry(site, Some(folder), 0)?;
            book.save(Entry {
                id: Uuid::new_v4(),
                parent: Some(folder),
                name: "Empty".into(),
                comments: String::new(),
                connection: None,
            })?;
            book.save_bookmark(None, Some(site), "Logs", String::new(), "/var/log".into())?;
            book.save_bookmark(None, None, "Home", "/home".into(), String::new())?;
            connection.endpoint = Endpoint::parse("excluded-history.test", "user", "22")?;
            book.recent.push(connection);
            book.wallet_cleanup.push(Uuid::new_v4());
            Ok(())
        })?;
        export_sites(&path, &target)?;
        assert_eq!(fs::metadata(&target)?.permissions().mode() & 0o077, 0);
        read_export(&target)
    }

    #[test]
    fn round_trip_preserves_order_settings_and_bookmarks_without_secrets() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let text = sample(dir.path())?;
        for excluded in [
            "wallet",
            "recent",
            "excluded-history",
            "excluded-key-material",
        ] {
            assert!(!text.contains(excluded));
        }
        let mut book = Book::default();
        let id = parse(&text, &book)?.apply(&mut book, false)?.unwrap();
        let site = book.entry(id)?;
        assert_eq!(site.comments, "Notes");
        assert_eq!(book.entry(site.parent.unwrap())?.comments, "Folder notes");
        let c = site.connection.as_ref().unwrap();
        assert_eq!(
            (
                c.endpoint.port(),
                c.limit,
                c.upload_workers,
                c.parallel.threshold_mib
            ),
            (2222, 3, 2, 512)
        );
        assert_eq!(c.remote, "/srv/café");
        assert_eq!(c.local, "/home/alice");
        assert!(c.wallet.is_none());
        let children = book.children(site.parent);
        assert_eq!(
            children.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["Zulu", "Alpha", "Empty"]
        );
        assert_eq!(
            children[1].connection.as_ref().unwrap().key,
            Some(dir.path().join("private-key"))
        );
        assert!(children[2].connection.is_none());
        assert_eq!(book.bookmarks[0].site, None);
        assert_eq!(book.bookmarks[1].site, Some(id));
        let preview = parse(&text, &book)?;
        assert!(preview.lines.iter().any(|s| s.contains("Duplicate")));
        assert_eq!(preview.apply(&mut book, false)?, None);
        let copy = parse(&text, &book)?.apply(&mut book, true)?.unwrap();
        assert_eq!(book.entry(copy)?.name, "Zulu (2)");
        assert_eq!(book.bookmarks.len(), 4);
        assert!(
            book.bookmarks
                .iter()
                .any(|b| b.name == "Logs" && b.site == Some(copy))
        );
        assert!(
            book.bookmarks
                .iter()
                .any(|b| b.name == "Home (2)" && b.site.is_none())
        );
        Ok(())
    }

    #[test]
    fn global_bookmarks_alone_can_be_migrated() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("sites.json");
        let destination = dir.path().join("portable.json");
        update(&source, |book| {
            book.save_bookmark(None, None, "Home", "/home".into(), String::new())
        })?;
        export_sites(&source, &destination)?;
        let mut book = Book::default();
        let preview = parse(&read_export(&destination)?, &book)?;
        assert!(preview.apply(&mut book, false)?.is_some());
        assert_eq!(book.bookmarks[0].name, "Home");
        assert!(book.entries.is_empty());
        Ok(())
    }

    #[test]
    fn invalid_archives_and_live_file_overwrite_are_rejected() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let text = sample(dir.path())?;
        let path = dir.path().join("sites.json");
        let original = fs::read(&path)?;
        for dest in [path.clone(), path.with_extension("lock")] {
            assert!(export_sites(&path, &dest).is_err());
        }
        assert_eq!(fs::read(path)?, original);
        let original: serde_json::Value = serde_json::from_str(&text)?;
        for (field, value) in [
            ("/version", serde_json::json!(42)),
            ("/entries/1/connection/limit", serde_json::json!(11)),
            ("/entries/0/parent", original["entries"][0]["id"].clone()),
            ("/bookmarks/0/site", original["entries"][0]["id"].clone()),
            ("/entries/1/id", original["entries"][0]["id"].clone()),
        ] {
            let mut data = original.clone();
            *data.pointer_mut(field).unwrap() = value;
            assert!(
                parse(&data.to_string(), &Book::default()).is_err(),
                "{field}"
            );
        }
        let mut data = original;
        data["entries"][1]["connection"]["wallet"] = serde_json::json!(Uuid::new_v4());
        assert!(parse(&data.to_string(), &Book::default()).is_err());
        Ok(())
    }
}
