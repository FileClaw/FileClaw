mod import;
pub(super) use fileclaw_core::sites::import::Preview;
use fileclaw_core::sites::{Book, Connection, Entry, update};
use fileclaw_sftp::browser::Endpoint;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::pin::Pin;

use anyhow::{Context, Result, ensure};
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QString, QStringList, QUrl, QVariant};
use uuid::Uuid;

use crate::{ConnectionOptions, ffi};

pub(super) trait ConnectionRow {
    fn fill_row(&self, row: &mut Row);
}
impl ConnectionRow for Connection {
    fn fill_row(&self, row: &mut Row) {
        for (key, value) in [
            ("host", self.endpoint.host()),
            ("user", self.endpoint.user()),
            ("localPath", &self.local),
            ("remotePath", &self.remote),
        ] {
            string(row, key, value);
        }
        string(row, "port", &self.endpoint.port().to_string());
        string(row, "label", &self.label());
        let key = self.key.as_ref().map_or_else(QUrl::default, |path| {
            QUrl::from_local_file(&QString::from(path.to_string_lossy().as_ref()))
        });
        row.insert(QString::from("key"), QVariant::from(&key));
        row.insert(QString::from("useKey"), QVariant::from(&self.key.is_some()));
        row.insert(
            QString::from("useWallet"),
            QVariant::from(&self.wallet.is_some()),
        );
        row.insert(
            QString::from("uploadWorkers"),
            QVariant::from(&self.upload_workers),
        );
        row.insert(
            QString::from("parallelDisabled"),
            QVariant::from(&self.parallel.disabled),
        );
        row.insert(
            QString::from("automaticUpload"),
            QVariant::from(&self.parallel.automatic_upload),
        );
        row.insert(
            QString::from("uploadThreshold"),
            QVariant::from(&self.parallel.threshold_mib),
        );
        row.insert(QString::from("limit"), QVariant::from(&self.limit));
    }
}

trait BookRows {
    fn bookmark_rows(&self) -> QVariant;
    fn rows(&self) -> QVariant;
    fn recent_rows(&self) -> QVariant;
}
impl BookRows for Book {
    fn bookmark_rows(&self) -> QVariant {
        let mut rows = QList::<QVariant>::default();
        for bookmark in &self.bookmarks {
            let mut row = Row::default();
            string(&mut row, "id", &bookmark.id.to_string());
            string(
                &mut row,
                "site",
                &bookmark.site.map_or_else(String::new, |id| id.to_string()),
            );
            string(&mut row, "name", &bookmark.name);
            string(&mut row, "localPath", &bookmark.local);
            string(&mut row, "remotePath", &bookmark.remote);
            rows.append(QVariant::from(&row));
        }
        QVariant::from(&rows)
    }

    fn rows(&self) -> QVariant {
        let mut children = HashMap::<Option<Uuid>, Vec<&Entry>>::new();
        for parent in self
            .entries
            .iter()
            .map(|entry| entry.parent)
            .collect::<HashSet<_>>()
        {
            children.insert(parent, self.children(parent));
        }
        let mut rows = QList::<QVariant>::default();
        let mut pending = Vec::new();
        pending.extend(
            children
                .get(&None)
                .into_iter()
                .flatten()
                .rev()
                .map(|entry| (*entry, 0i32)),
        );
        while let Some((entry, depth)) = pending.pop() {
            let mut row = Row::default();
            string(&mut row, "id", &entry.id.to_string());
            string(&mut row, "name", &entry.name);
            string(&mut row, "comments", &entry.comments);
            string(
                &mut row,
                "parent",
                &entry.parent.map_or_else(String::new, |id| id.to_string()),
            );
            row.insert(QString::from("depth"), QVariant::from(&depth));
            row.insert(
                QString::from("isFolder"),
                QVariant::from(&entry.connection.is_none()),
            );
            if let Some(connection) = &entry.connection {
                connection.fill_row(&mut row);
            }
            rows.append(QVariant::from(&row));
            pending.extend(
                children
                    .get(&Some(entry.id))
                    .into_iter()
                    .flatten()
                    .rev()
                    .map(|entry| (*entry, depth + 1)),
            );
        }
        QVariant::from(&rows)
    }

    fn recent_rows(&self) -> QVariant {
        let mut rows = QList::<QVariant>::default();
        for connection in &self.recent {
            let mut row = Row::default();
            connection.fill_row(&mut row);
            rows.append(QVariant::from(&row));
        }
        QVariant::from(&rows)
    }
}

type Row = QMap<QMapPair_QString_QVariant>;

fn string(row: &mut Row, key: &str, value: &str) {
    row.insert(QString::from(key), QVariant::from(&QString::from(value)));
}

fn parse_id(text: &QString) -> Result<Uuid> {
    Uuid::parse_str(&text.to_string()).context("Invalid Site Manager ID")
}

fn optional_id(text: &QString) -> Result<Option<Uuid>> {
    (!text.is_empty()).then(|| parse_id(text)).transpose()
}

impl ffi::ConnectionBrowser {
    pub(super) fn initialize_sites(mut self: Pin<&mut Self>, filename: &QString) {
        let path = PathBuf::from(filename.to_string());
        if !path.is_absolute() {
            self.set_site_error(QString::from(
                "The Site Manager configuration directory is unavailable",
            ));
            return;
        }
        self.as_mut().rust_mut().site_file = Some(path.clone());
        match Book::read(&path) {
            Ok(book) => {
                self.as_mut().set_sites_ready(true);
                self.publish_sites(&book);
            }
            Err(error) => self.set_site_error(QString::from(format!("{error:#}"))),
        }
    }

    fn publish_sites(mut self: Pin<&mut Self>, book: &Book) {
        self.as_mut().set_site_rows(book.rows());
        self.as_mut().set_bookmark_rows(book.bookmark_rows());
        self.as_mut().set_recent_sites(book.recent_rows());
        self.as_mut().set_site_error(QString::default());
        let mut cleanup = QStringList::default();
        for id in &book.wallet_cleanup {
            cleanup.append(QString::from(id.to_string()));
        }
        self.set_wallet_cleanup(cleanup);
    }

    /// Settings → Interface → Passwords → Do not save passwords. Returns how many sites changed.
    pub(super) fn forget_saved_passwords(self: Pin<&mut Self>) -> i32 {
        let mut forgotten = 0;
        let result = self.edit_site(|book| {
            forgotten = book.forget_passwords();
            Ok(Uuid::nil())
        });
        if result.is_empty() {
            -1
        } else {
            forgotten as i32
        }
    }

    pub(super) fn acknowledge_wallet_cleanup(self: Pin<&mut Self>, removed: &QStringList) {
        let deleted: HashSet<_> = removed
            .iter()
            .filter_map(|value| parse_id(value).ok())
            .collect();
        if deleted.is_empty() {
            return;
        }
        self.edit_site(|book| {
            book.wallet_cleanup.retain(|id| !deleted.contains(id));
            Ok(Uuid::nil())
        });
    }

    pub(super) fn wallet_reference_active(&self, reference: &QString) -> bool {
        let Ok(reference) = parse_id(reference) else {
            return false;
        };
        let Some(path) = self.rust().site_file.as_deref() else {
            return false;
        };
        Book::read(path).is_ok_and(|book| book.wallet_reference_active(reference))
    }

    fn edit_site(
        mut self: Pin<&mut Self>,
        change: impl FnOnce(&mut Book) -> Result<Uuid>,
    ) -> QString {
        let result = self
            .rust()
            .site_file
            .as_deref()
            .context("Site Manager is unavailable")
            .and_then(|path| update(path, change));
        match result {
            Ok((book, id)) => {
                self.as_mut().publish_sites(&book);
                QString::from(id.to_string())
            }
            Err(error) => {
                self.set_site_error(QString::from(format!("{error:#}")));
                QString::default()
            }
        }
    }

    pub(super) fn save_bookmark(
        self: Pin<&mut Self>,
        id: &QString,
        site: &QString,
        name: &QString,
        local: &QString,
        remote: &QString,
    ) -> QString {
        self.edit_site(|book| {
            book.save_bookmark(
                optional_id(id)?,
                optional_id(site)?,
                &name.to_string(),
                local.to_string(),
                remote.to_string(),
            )
        })
    }

    pub(super) fn delete_bookmark(self: Pin<&mut Self>, id: &QString) -> QString {
        self.edit_site(|book| book.delete_bookmark(parse_id(id)?))
    }

    pub(super) fn save_site(
        self: Pin<&mut Self>,
        id: &QString,
        parent: &QString,
        fields: &cxx_qt_lib::QStringList,
        key: &QUrl,
        auth_mode: i32,
        limit: i32,
    ) -> QString {
        self.edit_site(|book| {
            let values = fields.iter().map(QString::to_string).collect::<Vec<_>>();
            let [name, host, user, port, local, remote, comments, extra @ ..] = values.as_slice()
            else {
                anyhow::bail!("Incomplete Site Manager form");
            };
            let (upload_workers, parallel) = match extra {
                [] => (1, Default::default()),
                [workers] => (workers.parse()?, Default::default()),
                [workers, auto, threshold, disabled] => (
                    workers.parse()?,
                    fileclaw_core::sites::SiteParallel {
                        automatic_upload: auto.parse()?,
                        threshold_mib: threshold.parse()?,
                        disabled: disabled.parse()?,
                    },
                ),
                _ => anyhow::bail!("Invalid parallel transfer settings"),
            };
            ensure!(
                (0..=2).contains(&auth_mode),
                "Choose a supported authentication method"
            );
            let key = if auth_mode == 1 {
                Some(PathBuf::from(
                    key.to_local_file()
                        .filter(|path| !path.is_empty())
                        .context("Choose an SSH private key file")?
                        .to_string(),
                ))
            } else {
                None
            };
            let endpoint = Endpoint::parse(host, user, port)?;
            let connection = Connection {
                endpoint,
                key,
                wallet: None,
                local: local.clone(),
                remote: remote.clone(),
                limit,
                upload_workers,
                parallel,
            };
            book.save_profile(
                optional_id(id)?,
                optional_id(parent)?,
                name,
                comments.clone(),
                connection,
                auth_mode == 2,
            )
        })
    }

    pub(super) fn save_site_folder(
        self: Pin<&mut Self>,
        id: &QString,
        parent: &QString,
        name: &QString,
    ) -> QString {
        self.edit_site(|book| {
            let id = match optional_id(id)? {
                Some(id) => {
                    book.entry(id)?;
                    id
                }
                None => Uuid::new_v4(),
            };
            let parent = optional_id(parent)?;
            book.save(Entry {
                comments: String::new(),
                id,
                parent,
                name: name.to_string().trim().into(),
                connection: None,
            })
        })
    }

    /// Moves a saved entry into `parent` (empty for My Sites) at `index` among its
    /// entries; a negative index puts it last. Returns the entry's ID, or empty on error.
    pub(super) fn move_site(
        self: Pin<&mut Self>,
        id: &QString,
        parent: &QString,
        index: i32,
    ) -> QString {
        self.edit_site(|book| {
            let id = parse_id(id)?;
            book.move_entry(
                id,
                optional_id(parent)?,
                usize::try_from(index).unwrap_or(usize::MAX),
            )?;
            Ok(id)
        })
    }

    /// Sorts a folder's entries (empty for My Sites): folders first, then by name.
    pub(super) fn sort_site_folder(self: Pin<&mut Self>, parent: &QString) -> bool {
        !self
            .edit_site(|book| {
                book.sort_folder(optional_id(parent)?)?;
                Ok(Uuid::nil())
            })
            .is_empty()
    }

    pub(super) fn duplicate_site(self: Pin<&mut Self>, id: &QString) -> QString {
        self.edit_site(|book| book.duplicate(parse_id(id)?))
    }

    pub(super) fn delete_site(self: Pin<&mut Self>, id: &QString) -> bool {
        !self
            .edit_site(|book| {
                let id = parse_id(id)?;
                book.remove(id)?;
                Ok(id)
            })
            .is_empty()
    }

    /// Edit → Clear private data → Site Manager entries. Returns the number of sites removed, or -1.
    pub(super) fn clear_sites(self: Pin<&mut Self>) -> i32 {
        let mut removed = 0;
        let result = self.edit_site(|book| {
            removed = book.clear();
            Ok(Uuid::nil())
        });
        if result.is_empty() {
            -1
        } else {
            removed as i32
        }
    }

    pub(super) fn clear_recent_sites(self: Pin<&mut Self>) -> bool {
        !self
            .edit_site(|book| {
                book.recent.clear();
                book.recent_generation = book.recent_generation.wrapping_add(1);
                Ok(Uuid::nil())
            })
            .is_empty()
    }

    pub(super) fn current_site(&self) -> QVariant {
        let mut row = Row::default();
        if *self.connected()
            && let Some(options) = &self.rust().last_connection
        {
            Connection::from_options(options).fill_row(&mut row);
        }
        QVariant::from(&row)
    }

    pub(super) fn connect_site(
        mut self: Pin<&mut Self>,
        id: &QString,
        trust_directory: &QString,
    ) -> bool {
        if *self.mutating() {
            return false;
        }
        let result = (|| {
            let path = self
                .rust()
                .site_file
                .as_deref()
                .context("Site Manager is unavailable")?;
            let book = Book::read(path)?;
            let id = parse_id(id)?;
            let connection = book
                .entry(id)?
                .connection
                .clone()
                .context("Select a saved site")?;
            let mut options = connection.options(PathBuf::from(trust_directory.to_string()))?;
            options.profile_id = Some(id);
            Ok::<_, anyhow::Error>(options)
        })();
        match result {
            Ok(options) => {
                self.as_mut().set_site_error(QString::default());
                self.begin_connection(options, None);
                true
            }
            Err(error) => {
                self.set_site_error(QString::from(format!("{error:#}")));
                false
            }
        }
    }

    pub(super) fn recent_generation(&self) -> Option<u64> {
        Book::read(self.rust().site_file.as_deref()?)
            .ok()
            .map(|book| book.recent_generation)
    }

    pub(super) fn remember_quickconnect(
        mut self: Pin<&mut Self>,
        options: &ConnectionOptions,
        generation: u64,
    ) {
        let Some(path) = self.rust().site_file.clone() else {
            return;
        };
        match update(&path, |book| {
            // Compare under the same file lock as the update, across all tabs.
            if book.recent_generation == generation {
                book.remember(options);
            }
            Ok(())
        }) {
            Ok((book, ())) => self.publish_sites(&book),
            Err(error) => self
                .as_mut()
                .set_site_error(QString::from(format!("Quickconnect history · {error:#}"))),
        }
    }
}
