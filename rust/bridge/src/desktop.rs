use crate::ffi;
use anyhow::{Context, Result};
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QString, QUrl, QVariant};
use fileclaw_core::{export, sites::Book, store::Priority, tabs};
use std::path::PathBuf;

type Map = QMap<QMapPair_QString_QVariant>;

fn text(row: &Map, key: &str) -> Result<String> {
    row.get(&QString::from(key))
        .and_then(|v| v.value::<QString>())
        .with_context(|| format!("Missing field {key}"))
        .map(|v| v.to_string())
}

fn flag(row: &Map, key: &str) -> Result<bool> {
    row.get(&QString::from(key))
        .and_then(|v| v.value::<bool>())
        .with_context(|| format!("Missing field {key}"))
}

fn export_row(value: &QVariant) -> Result<export::Row> {
    let row = value.value::<Map>().context("Invalid transfer row")?;
    Ok(export::Row {
        site: text(&row, "site")?,
        direction: text(&row, "direction")?,
        source: text(&row, "source")?,
        destination: text(&row, "destination")?,
        total: text(&row, "total")?,
        bytes: text(&row, "bytes")?,
        priority: Priority::from_key(&text(&row, "priority")?)?
            .label()
            .to_owned(),
        status: text(&row, "status")?,
    })
}

impl ffi::ConnectionBrowser {
    pub(super) fn export_queue(&self, destination: &QUrl, rows: &QList<QVariant>) -> QString {
        let result = (|| -> Result<()> {
            let path = destination
                .to_local_file()
                .context("Choose a local file.")?;
            let rows = rows.iter().map(export_row).collect::<Result<Vec<_>>>()?;
            export::save(&PathBuf::from(path.to_string()), &rows)?;
            Ok(())
        })();
        result
            .err()
            .map(|error| QString::from(format!("Could not export transfers · {error:#}")))
            .unwrap_or_default()
    }

    fn tab_book(&self) -> Book {
        self.rust()
            .site_file
            .as_deref()
            .and_then(|path| Book::read(path).ok())
            .unwrap_or_default()
    }

    pub(super) fn save_tabs(&self, rows: &QList<QVariant>) -> QString {
        let tabs = rows
            .iter()
            .filter_map(|value| {
                let row = value.value::<Map>()?;
                Some(tabs::Tab {
                    site: text(&row, "site").ok()?,
                    local: text(&row, "local").ok()?,
                    recent: text(&row, "recent").ok()?,
                    active: flag(&row, "active").ok()?,
                })
            })
            .collect();
        QString::from(tabs::encode(tabs, &self.tab_book()))
    }

    pub(super) fn restore_tabs(
        &self,
        saved: &QString,
        last: &QString,
        restore: bool,
        reconnect: bool,
        manager: bool,
    ) -> QVariant {
        use super::sites::ConnectionRow;
        let book = self.tab_book();
        let mut rows = QList::<QVariant>::default();
        for plan in tabs::restore(
            &saved.to_string(),
            &last.to_string(),
            &book,
            restore,
            reconnect,
            manager,
        ) {
            let mut row = Map::default();
            for (key, value) in [("site", plan.tab.site), ("local", plan.tab.local)] {
                row.insert(QString::from(key), QVariant::from(&QString::from(value)));
            }
            row.insert(QString::from("active"), QVariant::from(&plan.tab.active));
            row.insert(QString::from("connect"), QVariant::from(&plan.connect));
            if let Some(recent) = plan.recent {
                let mut form = Map::default();
                recent.fill_row(&mut form);
                row.insert(QString::from("recent"), QVariant::from(&form));
            }
            rows.append(QVariant::from(&row));
        }
        QVariant::from(&rows)
    }
}
