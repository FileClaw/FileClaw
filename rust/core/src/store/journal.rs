//! On-disk queue snapshot, crash replay and journal durability.
use super::{Entry, File, JobIndex, Path, QueueFile, Result};
use anyhow::Context;
use std::io::{BufRead, BufReader, BufWriter, Write};

pub(super) fn append(journal: &mut File, entry: &Entry) -> Result<()> {
    // Bound encoding memory even when an expansion contains thousands of members.
    let mut writer = BufWriter::with_capacity(64 * 1024, &mut *journal);
    serde_json::to_writer(&mut writer, entry).context("Writing the transfer queue journal")?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    drop(writer);
    journal
        .sync_data()
        .context("Flushing the transfer queue journal")
}

/// Apply the journal that continues `file`. Returns whether it held any change. A last
/// line without its newline was cut off by a crash before the change was confirmed.
pub(super) fn replay(file: &mut QueueFile, journal: File) -> Result<bool> {
    let mut reader = BufReader::new(journal);
    let mut line = Vec::new();
    reader.read_until(b'\n', &mut line)?;
    if !line.ends_with(b"\n")
        || !matches!(serde_json::from_slice::<Entry>(&line)?,Entry::Generation(n) if n==file.generation)
    {
        return Ok(false);
    }
    let mut changed = false;
    let mut index = JobIndex::build(&file.jobs);
    loop {
        line.clear();
        reader.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            break;
        }
        let entry: Entry = serde_json::from_slice(&line)?;
        let structural = matches!(entry, Entry::Expand(..) | Entry::Remove(_));
        entry.apply(file, &index)?;
        if structural {
            index = JobIndex::build(&file.jobs);
        }
        changed = true;
    }
    Ok(changed)
}

/// Write `file` as queue.json and start an empty journal for its generation, returning
/// the journal open for appending. A crash between the two leaves a journal of an older
/// generation, which the next start ignores.
pub(super) fn persist(directory: &Path, file: &QueueFile) -> Result<File> {
    let mut pending =
        tempfile::NamedTempFile::new_in(directory).context("Creating the queue snapshot")?;
    // Unbuffered, serde_json makes a write call for every token: over a second for 10,000 jobs.
    let mut writer = BufWriter::new(&mut pending);
    serde_json::to_writer(&mut writer, file).context("Writing the transfer queue")?;
    writer.flush().context("Writing the transfer queue")?;
    drop(writer);
    pending
        .as_file()
        .sync_all()
        .context("Flushing the transfer queue")?;
    pending
        .persist(directory.join("queue.json"))
        .map_err(|error| error.error)
        .context("Replacing the transfer queue snapshot")?;
    start(directory, file.generation)
}

/// Start at the current snapshot generation after replay has consumed all complete entries.
pub(super) fn start(directory: &Path, generation: u64) -> Result<File> {
    let mut journal =
        tempfile::NamedTempFile::new_in(directory).context("Creating the queue journal")?;
    append(journal.as_file_mut(), &Entry::Generation(generation))?;
    // Still open for writing, just past the first line.
    let journal = journal
        .persist(directory.join("queue.journal"))
        .map_err(|error| error.error)
        .context("Replacing the transfer queue journal")?;
    File::open(directory)?
        .sync_all()
        .context("Flushing the queue directory")?;
    Ok(journal)
}
