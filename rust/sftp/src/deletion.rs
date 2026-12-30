//! Deleting entries, folders with everything in them: what both panes share.
use std::fmt::Debug;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use anyhow::{Error, Result, anyhow};

use crate::error_message;
use crate::files::EntryKind;

/// What a running delete has done since the last look at it.
#[derive(Default)]
pub struct DeleteStep {
    /// Entries deleted since the start, with those that folders held.
    pub deleted: usize,
    /// Positions of the chosen entries that are gone now.
    pub gone: Vec<usize>,
    /// Why entries could not be deleted, a message for each.
    pub failures: Vec<String>,
}

/// Where a running delete leaves its news for the pane that shows it.
#[derive(Default)]
pub struct DeleteProgress(Mutex<DeleteStep>);

impl DeleteProgress {
    fn lock(&self) -> MutexGuard<'_, DeleteStep> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The news since the last call.
    pub fn take(&self) -> DeleteStep {
        let mut news = self.lock();
        DeleteStep {
            deleted: news.deleted,
            gone: std::mem::take(&mut news.gone),
            failures: std::mem::take(&mut news.failures),
        }
    }
}

/// How a delete ended.
#[derive(Debug, PartialEq, Eq)]
pub struct DeleteOutcome {
    pub deleted: usize,
    /// Entries that could not be deleted, and the folders that stay because of them.
    pub kept: usize,
    /// It was stopped before it got to every entry.
    pub stopped: bool,
}

impl DeleteOutcome {
    /// The closing message for the chosen `entries`: an error if some could not be deleted.
    /// `failures` are those not reported yet. When the only entry failed, its failure says
    /// it all and becomes the message.
    pub fn message<Name: Debug>(
        &self,
        entries: &[(Name, EntryKind)],
        failures: &mut Vec<String>,
    ) -> Result<String> {
        let Self { deleted, kept, .. } = *self;
        if self.stopped {
            let mut message = format!("Stopped · Deleted {}", counted(deleted));
            if kept > 0 {
                message.push_str(&format!(" · {kept} could not be deleted"));
            }
            return Ok(message);
        }
        if kept > 0 {
            let only = (deleted + kept == 1).then(|| failures.pop()).flatten();
            return Err(only.map_or_else(
                || anyhow!("Could not delete {kept} of {}", counted(deleted + kept)),
                Error::msg,
            ));
        }
        Ok(match entries {
            [(name, kind)] if deleted > 1 => format!(
                "Deleted {} {name:?} with {} in it",
                kind.noun(),
                counted(deleted - 1)
            ),
            [(name, kind)] => format!("Deleted {} {name:?}", kind.noun()),
            _ => format!("Deleted {}", counted(deleted)),
        })
    }
}

fn counted(entries: usize) -> String {
    match entries {
        1 => "1 entry".to_owned(),
        count => format!("{count} entries"),
    }
}

/// Keeps count while a pane's entries are deleted.
pub(crate) struct Tally<'a> {
    stop: &'a AtomicBool,
    progress: &'a DeleteProgress,
    deleted: usize,
    kept: usize,
    /// Chosen entries that are done, whether they are gone or stay.
    settled: usize,
}

impl<'a> Tally<'a> {
    pub fn new(stop: &'a AtomicBool, progress: &'a DeleteProgress) -> Self {
        Self {
            stop,
            progress,
            deleted: 0,
            kept: 0,
            settled: 0,
        }
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn deleted(&mut self) {
        self.deleted += 1;
        self.progress.lock().deleted = self.deleted;
    }

    pub fn failed(&mut self, kind: EntryKind, path: impl Debug, error: &Error) {
        self.kept += 1;
        self.progress.lock().failures.push(format!(
            "Could not delete {} {path:?}: {}",
            kind.noun(),
            error_message(error)
        ));
    }

    /// A folder stays because of something in it, which is reported already.
    pub fn folder_kept(&mut self) {
        self.kept += 1;
    }

    /// The chosen entry at `position` is done.
    pub fn settle(&mut self, position: usize, gone: bool) {
        self.settled += 1;
        if gone {
            self.progress.lock().gone.push(position);
        }
    }

    pub fn outcome(self, chosen: usize) -> DeleteOutcome {
        DeleteOutcome {
            deleted: self.deleted,
            kept: self.kept,
            stopped: self.settled < chosen,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_messages_say_what_is_gone_and_what_stays() {
        let folder = [("New folder", EntryKind::Directory)];
        let both = [("New folder", EntryKind::Directory), ("a", EntryKind::File)];
        let message = |entries: &[_], deleted, kept, stopped| {
            DeleteOutcome {
                deleted,
                kept,
                stopped,
            }
            .message(entries, &mut vec!["Its own failure".to_owned()])
            .map_err(|error| error.to_string())
        };
        let done = |text: &str| Ok::<_, String>(text.to_owned());
        assert_eq!(
            message(&folder, 1, 0, false),
            done(r#"Deleted folder "New folder""#)
        );
        assert_eq!(
            message(&folder, 2, 0, false),
            done(r#"Deleted folder "New folder" with 1 entry in it"#)
        );
        assert_eq!(message(&both, 9, 0, false), done("Deleted 9 entries"));
        assert_eq!(
            message(&both, 1, 0, true),
            done("Stopped · Deleted 1 entry")
        );
        assert_eq!(
            message(&both, 5, 2, true),
            done("Stopped · Deleted 5 entries · 2 could not be deleted")
        );
        assert_eq!(
            message(&folder, 0, 1, false),
            Err("Its own failure".to_owned())
        );
        assert_eq!(
            message(&both, 5, 2, false),
            Err("Could not delete 2 of 7 entries".to_owned())
        );
    }
}
