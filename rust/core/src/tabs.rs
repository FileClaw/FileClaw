//! The existing Desktop/tabs JSON format. Store references, never credentials.
use crate::sites::{Book, Connection};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

#[derive(Default, Deserialize, Serialize)]
pub struct Tab {
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub local: String,
    #[serde(default)]
    pub recent: String,
    #[serde(default)]
    pub active: bool,
}

pub struct Restored<'a> {
    pub tab: Tab,
    pub recent: Option<&'a Connection>,
    pub connect: bool,
}

fn recent<'a>(book: &'a Book, label: &str) -> Option<&'a Connection> {
    book.recent.iter().find(|row| row.label() == label)
}

pub fn encode(mut tabs: Vec<Tab>, book: &Book) -> String {
    for tab in &mut tabs {
        if !tab.site.is_empty() || recent(book, &tab.recent).is_none() {
            tab.recent.clear();
        }
    }
    serde_json::to_string(&tabs).expect("tab fields are strings and booleans")
}

pub fn restore<'a>(
    json: &str,
    last_site: &str,
    book: &'a Book,
    restore_tabs: bool,
    reconnect: bool,
    show_manager: bool,
) -> Vec<Restored<'a>> {
    let mut tabs = Vec::new();
    if restore_tabs && let Ok(rows) = serde_json::from_str::<Vec<serde_json::Value>>(json) {
        for row in rows {
            if !row.is_object()
                || !(row.get("site").is_some()
                    || row.get("local").is_some()
                    || row.get("recent").is_some())
            {
                continue;
            }
            let Ok(tab) = serde_json::from_value::<Tab>(row) else {
                continue;
            };
            if tab.local.contains('\0')
                || (!tab.local.is_empty() && !Path::new(&tab.local).is_absolute())
            {
                continue;
            }
            tabs.push(tab);
        }
    }
    if tabs.is_empty() {
        tabs.push(Tab {
            site: last_site.into(),
            ..Tab::default()
        });
    }
    let active = tabs.iter().position(|tab| tab.active).unwrap_or(0);
    tabs.into_iter()
        .enumerate()
        .map(|(index, mut tab)| {
            tab.active = index == active;
            let saved = Uuid::parse_str(&tab.site)
                .ok()
                .and_then(|id| book.entry(id).ok())
                .filter(|entry| entry.connection.is_some());
            let recent = tab
                .site
                .is_empty()
                .then(|| recent(book, &tab.recent))
                .flatten();
            tab.site = saved.map(|entry| entry.id.to_string()).unwrap_or_default();
            let connect = reconnect && !show_manager && saved.is_some();
            Restored {
                tab,
                recent,
                connect,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::Entry;
    use fileclaw_sftp::browser::Endpoint;
    #[test]
    fn invalid_entries_stale_references_and_active_selection() {
        let book = Book::default();
        let rows = restore(
            r#"[null,{},[],{"local":1},{"local":"relative"},{"local":"/tmp","site":"deleted"},{"active":true,"recent":"gone"},{"active":true,"local":"/"}]"#,
            "",
            &book,
            true,
            true,
            false,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].tab.local, "/tmp");
        assert!(rows[1].tab.active && !rows[0].tab.active && !rows[2].tab.active);
        assert!(
            rows.iter()
                .all(|r| r.recent.is_none() && r.tab.site.is_empty() && !r.connect)
        );
    }

    #[test]
    fn fallback_reconnect_preferences_and_recent_history() {
        let mut book = Book::default();
        let id = Uuid::new_v4();
        let connection = Connection {
            endpoint: Endpoint::parse("localhost", "user", "22").unwrap(),
            wallet: Some(Uuid::new_v4()),
            key: None,
            local: String::new(),
            remote: String::new(),
            limit: 0,
            upload_workers: 1,
            parallel: Default::default(),
        };
        book.save(Entry {
            id,
            parent: None,
            name: "profile".into(),
            comments: String::new(),
            connection: Some(connection.clone()),
        })
        .unwrap();
        let label = connection.label();
        book.recent.push(connection);
        let id = id.to_string();
        for bad in ["[null]", "not JSON", "[]"] {
            let rows = restore(bad, &id, &book, true, true, false);
            assert_eq!(rows[0].tab.site, id);
            assert!(rows[0].tab.active && rows[0].connect);
        }
        let saved = encode(
            vec![Tab {
                recent: label,
                ..Tab::default()
            }],
            &book,
        );
        assert!(!saved.contains("wallet"));
        assert!(
            restore(&saved, &id, &book, true, true, false)[0]
                .recent
                .is_some()
        );
        assert!(!restore(&saved, &id, &book, false, true, true)[0].connect);
        assert!(!restore("", &id, &book, true, false, false)[0].connect);
        book.remove(Uuid::parse_str(&id).unwrap()).unwrap();
        assert!(!restore("", &id, &book, true, true, false)[0].connect);
    }
}
