//! Export the menu snapshot, including its order and exact decimal byte counts.
use std::io::{self, BufWriter, Write};
use std::path::Path;

pub struct Row {
    pub site: String,
    pub direction: String,
    pub source: String,
    pub destination: String,
    pub total: String,
    pub bytes: String,
    pub priority: bool,
    pub status: String,
}

fn write_csv(mut out: impl Write, rows: &[Row]) -> io::Result<()> {
    out.write_all(
        b"Site,Direction,Source,Destination,Total bytes,Transferred bytes,Priority,Status\r\n",
    )?;
    for row in rows {
        let priority = if row.priority { "High" } else { "Normal" };
        for (index, value) in [
            row.site.as_str(),
            &row.direction,
            &row.source,
            &row.destination,
            &row.total,
            &row.bytes,
            priority,
            &row.status,
        ]
        .into_iter()
        .enumerate()
        {
            if index != 0 {
                out.write_all(b",")?;
            }
            out.write_all(b"\"")?;
            // Quoting alone does not stop spreadsheets from evaluating filenames.
            if value.trim_start().starts_with(['=', '+', '-', '@']) {
                out.write_all(b"'")?;
            }
            out.write_all(value.replace('"', "\"\"").as_bytes())?;
            out.write_all(b"\"")?;
        }
        out.write_all(b"\r\n")?;
    }
    out.flush()
}

pub fn save(path: &Path, rows: &[Row]) -> io::Result<()> {
    atomic_write(path, |file| write_csv(BufWriter::new(file), rows))
}

fn atomic_write(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    write(temp.as_file_mut())?;
    temp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_cells_and_formula_protection() {
        let mut bytes = vec![];
        write_csv(
            &mut bytes,
            &[Row {
                site: "café".into(),
                direction: "Upload".into(),
                source: " \t=1,\"x\"\n".into(),
                destination: "+a".into(),
                total: u64::MAX.to_string(),
                bytes: String::new(),
                priority: true,
                status: "@test".into(),
            }],
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            concat!(
                "Site,Direction,Source,Destination,Total bytes,Transferred bytes,Priority,Status\r\n",
                "\"café\",\"Upload\",\"' \t=1,\"\"x\"\"\n\",\"'+a\",\"18446744073709551615\",\"\",\"High\",\"'@test\"\r\n"
            )
        );
    }

    #[test]
    fn failed_write_leaves_previous_export_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export.csv");
        std::fs::write(&path, "original").unwrap();
        assert!(
            atomic_write(&path, |out| {
                out.write_all(b"partial")?;
                Err(io::Error::other("write failed"))
            })
            .is_err()
        );
        assert_eq!(std::fs::read(path).unwrap(), b"original");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
