use super::*;
use fileclaw_core::sites::import::{parse, read_export};
impl ffi::ConnectionBrowser {
    pub(crate) fn export_sites(mut self: Pin<&mut Self>, file: &QUrl) -> bool {
        let result = (|| {
            let path = self
                .rust()
                .site_file
                .as_deref()
                .context("Site Manager unavailable")?;
            let destination = PathBuf::from(
                file.to_local_file()
                    .context("Choose a local export")?
                    .to_string(),
            );
            fileclaw_core::sites::import::export_sites(path, &destination)
        })();
        let ok = result.is_ok();
        self.as_mut().set_site_error(
            result
                .err()
                .map(|error| QString::from(format!("Could not export sites · {error:#}")))
                .unwrap_or_default(),
        );
        ok
    }

    pub(crate) fn preview_import(mut self: Pin<&mut Self>, file: &QUrl) -> QStringList {
        self.as_mut().rust_mut().import = None;
        let mut lines = QStringList::default();
        let result = (|| {
            let source = PathBuf::from(
                file.to_local_file()
                    .context("Choose a local export")?
                    .to_string(),
            );
            let path = self
                .rust()
                .site_file
                .as_deref()
                .context("Site Manager unavailable")?;
            ensure!(
                source != path && source != path.with_extension("lock"),
                "Choose a separate site export"
            );
            parse(&read_export(&source)?, &Book::read(path)?)
        })();
        match result {
            Ok(preview) => {
                self.as_mut().set_site_error(QString::default());
                for line in &preview.lines {
                    lines.append(QString::from(line.as_str()));
                }
                self.rust_mut().import = Some(preview);
            }
            Err(error) => self.set_site_error(QString::from(format!("{error:#}"))),
        }
        lines
    }

    pub(crate) fn commit_import(mut self: Pin<&mut Self>, copies: bool) -> QString {
        let Some(preview) = self.as_mut().rust_mut().import.take() else {
            return QString::default();
        };
        self.edit_site(|book| {
            preview
                .apply(book, copies)?
                .context("No new sites, folders or bookmarks to import")
        })
    }
}
