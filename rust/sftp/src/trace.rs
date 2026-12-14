//! Debug information for a tab's message log (Settings → Debug).
//!
//! Each tab owns a [`Trace`]. The engine reports what it does through it at a level; the
//! tab chooses how much it wants to see, and can change that while connected.
//! [`Level::Debug`] also forwards the SSH and SFTP libraries' own log records. Those carry
//! no connection, so they go to every tab with an open session at that level.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Level {
    Warning = 1,
    Info = 2,
    Verbose = 3,
    Debug = 4,
}

impl Level {
    /// The label a message log line starts with for a level that has no label of its own.
    pub fn label(self) -> &'static str {
        match self {
            Level::Warning => "Warning:",
            Level::Info | Level::Verbose => "Trace:",
            Level::Debug => "Debug:",
        }
    }
}

type Sink = dyn Fn(Level, &'static str, String) + Send + Sync;

struct Inner {
    level: AtomicU8,
    raw_listing: AtomicBool,
    /// Sessions open on this trace; library records go only where a session is open.
    sessions: AtomicUsize,
    sink: Box<Sink>,
}

/// A tab's debug output. The default trace records nothing.
#[derive(Clone, Default)]
pub struct Trace {
    inner: Option<Arc<Inner>>,
}

static TRACES: Mutex<Vec<Weak<Inner>>> = Mutex::new(Vec::new());
static LIBRARY: Once = Once::new();

impl Trace {
    /// `sink` receives the level, the line's label (such as "Command:") and the text.
    pub fn new(sink: impl Fn(Level, &'static str, String) + Send + Sync + 'static) -> Self {
        let inner = Arc::new(Inner {
            level: AtomicU8::new(0),
            raw_listing: AtomicBool::new(false),
            sessions: AtomicUsize::new(0),
            sink: Box::new(sink),
        });
        if let Ok(mut traces) = TRACES.lock() {
            traces.retain(|trace| trace.strong_count() > 0);
            traces.push(Arc::downgrade(&inner));
        }
        LIBRARY.call_once(|| {
            // Another logger may already be installed (tests); then library records are not shown.
            if log::set_logger(&LibraryLog).is_ok() {
                log::set_max_level(log::LevelFilter::Debug);
            }
        });
        Self { inner: Some(inner) }
    }

    /// 0 shows nothing, up to 4 for [`Level::Debug`].
    pub fn set_level(&self, level: u8) {
        if let Some(inner) = &self.inner {
            inner.level.store(level.min(4), Ordering::Relaxed);
        }
    }

    pub fn set_raw_listing(&self, enabled: bool) {
        if let Some(inner) = &self.inner {
            inner.raw_listing.store(enabled, Ordering::Relaxed);
        }
    }

    pub fn raw_listing(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|inner| inner.raw_listing.load(Ordering::Relaxed))
    }

    pub fn enabled(&self, level: Level) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|inner| inner.level.load(Ordering::Relaxed) >= level as u8)
    }

    /// Records `text()` under `label` when the tab wants `level`. The text is only built then.
    pub fn log(&self, level: Level, label: &'static str, text: impl FnOnce() -> String) {
        if let Some(inner) = &self.inner
            && inner.level.load(Ordering::Relaxed) >= level as u8
        {
            (inner.sink)(level, label, text());
        }
    }

    /// A line of the server's own directory listing; shown whenever raw listings are on.
    pub fn listing(&self, line: &str) {
        if let Some(inner) = &self.inner
            && inner.raw_listing.load(Ordering::Relaxed)
        {
            (inner.sink)(Level::Info, "Listing:", line.to_owned());
        }
    }

    /// Marks a session open on this trace until the returned guard drops.
    pub(crate) fn session(&self) -> SessionMark {
        if let Some(inner) = &self.inner {
            inner.sessions.fetch_add(1, Ordering::Relaxed);
        }
        SessionMark(self.clone())
    }
}

pub(crate) struct SessionMark(Trace);

impl SessionMark {
    pub(crate) fn trace(&self) -> &Trace {
        &self.0
    }
}

impl Drop for SessionMark {
    fn drop(&mut self) {
        if let Some(inner) = &self.0.inner {
            inner.sessions.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// Forwards the SSH and SFTP libraries' records. Their `trace!` records are left out: some
/// print raw packet buffers. So is the agent client, whose records include signing requests.
struct LibraryLog;

impl LibraryLog {
    fn wanted(metadata: &log::Metadata) -> bool {
        let target = metadata.target();
        (target.starts_with("russh") || target.starts_with("russh_sftp"))
            && !target.contains("agent")
            && metadata.level() <= log::Level::Debug
    }
}

impl log::Log for LibraryLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        Self::wanted(metadata)
    }

    fn log(&self, record: &log::Record) {
        if !Self::wanted(record.metadata()) {
            return;
        }
        let level = if record.level() <= log::Level::Warn {
            Level::Warning
        } else {
            Level::Debug
        };
        let Ok(traces) = TRACES.lock() else { return };
        let mut text = None;
        for inner in traces.iter().filter_map(Weak::upgrade) {
            if inner.sessions.load(Ordering::Relaxed) == 0
                || inner.level.load(Ordering::Relaxed) < level as u8
            {
                continue;
            }
            let text = text.get_or_insert_with(|| {
                let line: String = format!("{} · {}", record.target(), record.args())
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(400)
                    .collect();
                line
            });
            (inner.sink)(level, level.label(), text.clone());
        }
    }

    fn flush(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_filter_lines_and_build_text_only_when_shown() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        let trace =
            Trace::new(move |level, label, text| seen.lock().unwrap().push((level, label, text)));
        let built = AtomicUsize::new(0);
        let line = |text: &str| {
            built.fetch_add(1, Ordering::Relaxed);
            text.to_owned()
        };
        trace.log(Level::Warning, "Warning:", || line("hidden at 0"));
        trace.set_level(2);
        trace.log(Level::Info, "Command:", || line("ls /"));
        trace.log(Level::Verbose, "Trace:", || line("hidden at 2"));
        trace.listing("drwxr-xr-x hidden without raw listings");
        trace.set_raw_listing(true);
        trace.listing("-rw-r--r-- 1 a a 5 Jan 1 file");
        trace.set_level(9);
        trace.log(Level::Debug, "Debug:", || line("shown at 4"));
        assert_eq!(built.load(Ordering::Relaxed), 2);
        assert_eq!(
            *lines.lock().unwrap(),
            [
                (Level::Info, "Command:", "ls /".to_owned()),
                (
                    Level::Info,
                    "Listing:",
                    "-rw-r--r-- 1 a a 5 Jan 1 file".to_owned()
                ),
                (Level::Debug, "Debug:", "shown at 4".to_owned()),
            ]
        );
        assert!(!Trace::default().enabled(Level::Warning));
    }

    #[test]
    fn library_records_reach_only_tabs_with_a_session_and_skip_raw_buffers() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        let open = Trace::new(move |_, label, text| seen.lock().unwrap().push((label, text)));
        let closed = Trace::new(|_, _, text| panic!("no session, yet got {text}"));
        open.set_level(4);
        closed.set_level(4);
        let _session = open.session();
        let logger = LibraryLog;
        let record = |level, target: &'static str, text: &'static str| {
            log::Log::log(
                &logger,
                &log::Record::builder()
                    .level(level)
                    .target(target)
                    .args(format_args!("{text}"))
                    .build(),
            );
        };
        record(log::Level::Debug, "russh::client", "beginning re-key");
        record(log::Level::Trace, "russh::cipher", "packet bytes");
        record(
            log::Level::Debug,
            "russh::keys::agent::client",
            "sign_request",
        );
        record(log::Level::Warn, "russh_sftp::client", "unexpected packet");
        record(log::Level::Debug, "other_crate", "not ours");
        let lines = lines.lock().unwrap();
        assert_eq!(
            *lines,
            [
                ("Debug:", "russh::client · beginning re-key".to_owned()),
                (
                    "Warning:",
                    "russh_sftp::client · unexpected packet".to_owned()
                ),
            ]
        );
    }
}
