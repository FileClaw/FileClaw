//! Deletes in the panes: rows leave the list while the work goes on.
use std::sync::Arc;
use std::time::Duration;

use fileclaw_sftp::deletion::{DeleteProgress, DeleteStep};
use fileclaw_sftp::files::EntryKind;
use tokio::time::{Instant, interval_at};

use crate::file_list::Listing;

/// How often the pane shows what is gone.
const PACE: Duration = Duration::from_secs(1);

pub struct Deletion<Name> {
    /// The chosen entries, in the order their rows are shown.
    pub entries: Vec<(Name, EntryKind)>,
    /// Where each of them is in `listing`.
    pub rows: Vec<usize>,
    /// The listing they were chosen from.
    pub listing: Option<Arc<Listing>>,
}

impl<Name: Clone + std::fmt::Debug> Deletion<Name> {
    pub fn names(&self) -> Vec<Name> {
        self.entries.iter().map(|(name, _)| name.clone()).collect()
    }

    /// The message as the work starts, unless it is over in a moment.
    pub fn announcement(&self, folder: impl std::fmt::Debug) -> Option<String> {
        match self.entries.as_slice() {
            [(name, EntryKind::Directory)] => Some(format!("Deleting folder {name:?}")),
            [_] => None,
            entries => Some(format!(
                "Deleting {} entries from {folder:?}",
                entries.len()
            )),
        }
    }

    /// Takes the entries at these positions off the listing. Returns whether there are any.
    pub fn take_off(&self, gone: &[usize]) -> bool {
        if let Some(listing) = &self.listing {
            for position in gone {
                listing.mark_deleted(self.rows[*position]);
            }
        }
        !gone.is_empty()
    }
}

pub fn status(deleted: usize) -> String {
    match deleted {
        0 => "Deleting…".to_owned(),
        1 => "Deleting… · 1 entry deleted".to_owned(),
        count => format!("Deleting… · {count} entries deleted"),
    }
}

/// Waits for `work` and hands its news to `show` about once a second. The news since the last
/// time are still in `progress` afterwards.
pub async fn watched<T>(
    work: impl Future<Output = T>,
    progress: &DeleteProgress,
    show: impl Fn(DeleteStep),
) -> T {
    let mut work = std::pin::pin!(work);
    let mut pace = interval_at(Instant::now() + PACE, PACE);
    loop {
        tokio::select! {
            biased;
            done = &mut work => return done,
            _ = pace.tick() => show(progress.take()),
        }
    }
}
