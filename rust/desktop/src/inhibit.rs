//! Holds off idle sleep while work runs. Uses the desktop portal, which Plasma
//! and GNOME both provide, and falls back to the freedesktop PowerManagement
//! service. Only automatic suspend is inhibited: the user can still suspend by
//! hand.
//!
//! Work shorter than two seconds, such as a quick folder listing, is not worth
//! an inhibition, and the desktop can lose one that is withdrawn before it is
//! registered, so an inhibition is held for at least a second.

use crate::dbus::Bus;
use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use zbus::{OwnedObjectPath, Variant};

const PORTAL_SERVICE: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const POWER_SERVICE: &str = "org.freedesktop.PowerManagement";
const POWER_PATH: &str = "/org/freedesktop/PowerManagement/Inhibit";
const POWER_INTERFACE: &str = "org.freedesktop.PowerManagement.Inhibit";
/// The portal's flag for "suspend".
const SUSPEND: u32 = 4;
const TIMEOUT: Duration = Duration::from_secs(5);
pub const START_DELAY: Duration = Duration::from_secs(2);
pub const MINIMUM_HOLD: Duration = Duration::from_secs(1);

/// An inhibition the desktop holds for us.
pub enum Handle {
    /// The portal's request, closed to release it.
    Portal(OwnedObjectPath),
    /// PowerManagement's cookie.
    Cookie(u32),
}

/// Where inhibitions come from. Tests replace the desktop with a fake.
pub trait Backend: Send + 'static {
    fn acquire(&mut self, reason: &str) -> Option<Handle>;
    fn release(&mut self, handle: Handle);
}

/// The desktop's own inhibitions, over the session bus.
pub struct Desktop {
    bus: Option<Bus>,
    application: String,
}

impl Desktop {
    /// `application` names the app in PowerManagement's list.
    pub fn new(application: &str) -> Self {
        Self {
            bus: None,
            application: application.to_owned(),
        }
    }

    fn bus(&mut self) -> Option<&Bus> {
        if self.bus.is_none() {
            self.bus = Bus::session();
        }
        self.bus.as_ref()
    }
}

impl Backend for Desktop {
    fn acquire(&mut self, reason: &str) -> Option<Handle> {
        let token = format!("fileclaw{}", std::process::id() ^ rand_token());
        let application = self.application.clone();
        let bus = self.bus()?;
        let options = HashMap::from([
            ("reason", Variant::from(reason)),
            ("handle_token", Variant::from(token.as_str())),
        ]);
        if let Some(request) = bus.call_for::<_, OwnedObjectPath>(
            PORTAL_SERVICE,
            PORTAL_PATH,
            "org.freedesktop.portal.Inhibit",
            "Inhibit",
            &("", SUSPEND, options),
            TIMEOUT,
        ) {
            return Some(Handle::Portal(request));
        }
        let cookie = bus.call_for::<_, u32>(
            POWER_SERVICE,
            POWER_PATH,
            POWER_INTERFACE,
            "Inhibit",
            &(application.as_str(), reason),
            TIMEOUT,
        );
        if cookie.is_none() {
            eprintln!(
                "Could not prevent idle sleep: neither the desktop portal nor PowerManagement answered"
            );
        }
        cookie.map(Handle::Cookie)
    }

    fn release(&mut self, handle: Handle) {
        let Some(bus) = self.bus() else { return };
        // Nothing more can be done if these fail: the desktop drops our
        // inhibitions when the app leaves the bus anyway.
        match handle {
            Handle::Portal(request) => {
                bus.call(
                    PORTAL_SERVICE,
                    request.as_str(),
                    "org.freedesktop.portal.Request",
                    "Close",
                    &(),
                    TIMEOUT,
                );
            }
            Handle::Cookie(cookie) => {
                bus.call(
                    POWER_SERVICE,
                    POWER_PATH,
                    POWER_INTERFACE,
                    "UnInhibit",
                    &(cookie,),
                    TIMEOUT,
                );
            }
        }
    }
}

/// Some bits that differ between requests, for the portal's handle token.
fn rand_token() -> u32 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(Instant::now()) as u32
}

enum Command {
    Active(bool, String),
}

/// Keeps the desktop's inhibition in line with whether work runs. A worker
/// thread makes the calls, so the caller never waits for the desktop.
pub struct Inhibitor {
    commands: Option<mpsc::Sender<Command>>,
    worker: Option<JoinHandle<()>>,
}

impl Inhibitor {
    /// `held` is called on the worker thread whenever the desktop starts or
    /// stops holding an inhibition.
    pub fn new(backend: impl Backend, held: impl Fn(bool) + Send + 'static) -> Self {
        Self::with_timing(backend, held, START_DELAY, MINIMUM_HOLD)
    }

    pub fn with_timing(
        backend: impl Backend,
        held: impl Fn(bool) + Send + 'static,
        start_delay: Duration,
        minimum_hold: Duration,
    ) -> Self {
        let (commands, received) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("sleep-inhibitor".into())
            .spawn(move || run(backend, held, received, start_delay, minimum_hold))
            .expect("start the sleep inhibitor thread");
        Self {
            commands: Some(commands),
            worker: Some(worker),
        }
    }

    /// Whether work runs, and why, as the desktop's list shows it.
    pub fn set_active(&self, active: bool, reason: &str) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::Active(active, reason.to_owned()));
        }
    }
}

impl Drop for Inhibitor {
    /// Releases any inhibition before returning.
    fn drop(&mut self) {
        self.commands = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(
    mut backend: impl Backend,
    held: impl Fn(bool),
    commands: mpsc::Receiver<Command>,
    start_delay: Duration,
    minimum_hold: Duration,
) {
    let mut active = false;
    let mut reason = String::new();
    let mut handle: Option<Handle> = None;
    let mut held_since = Instant::now();
    let mut deadline: Option<Instant> = None;
    loop {
        let command = match deadline {
            Some(at) => commands.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => commands.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match command {
            Ok(Command::Active(now_active, now_reason)) => {
                reason = now_reason;
                if active == now_active {
                    continue;
                }
                active = now_active;
                deadline = match (active, handle.is_some()) {
                    (true, false) => Some(Instant::now() + start_delay),
                    (false, true) => Some(held_since + minimum_hold),
                    _ => None,
                };
            }
            // Bring the desktop in line with `active` once the delay has passed.
            Err(RecvTimeoutError::Timeout) => {
                deadline = None;
                if active && handle.is_none() {
                    handle = backend.acquire(&reason);
                    if handle.is_some() {
                        held_since = Instant::now();
                        held(true);
                    }
                } else if !active && let Some(taken) = handle.take() {
                    backend.release(taken);
                    held(false);
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(taken) = handle.take() {
                    backend.release(taken);
                    held(false);
                }
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Records each call and when it came.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Vec<(String, Instant)>>>);

    impl Fake {
        fn log(&self) -> Vec<String> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(|(call, _)| call.clone())
                .collect()
        }

        fn times(&self) -> Vec<Instant> {
            self.0.lock().unwrap().iter().map(|(_, at)| *at).collect()
        }

        fn record(&self, call: String) {
            self.0.lock().unwrap().push((call, Instant::now()));
        }
    }

    impl Backend for Fake {
        fn acquire(&mut self, reason: &str) -> Option<Handle> {
            self.record(format!("acquire {reason}"));
            Some(Handle::Cookie(7))
        }
        fn release(&mut self, _: Handle) {
            self.record("release".into());
        }
    }

    const DELAY: Duration = Duration::from_millis(100);
    const HOLD: Duration = Duration::from_millis(50);

    fn inhibitor(fake: &Fake) -> (Inhibitor, Arc<Mutex<Vec<bool>>>) {
        let changes = Arc::new(Mutex::new(Vec::new()));
        let seen = changes.clone();
        let inhibitor = Inhibitor::with_timing(
            fake.clone(),
            move |held| seen.lock().unwrap().push(held),
            DELAY,
            HOLD,
        );
        (inhibitor, changes)
    }

    fn wait(time: Duration) {
        std::thread::sleep(time);
    }

    #[test]
    fn long_work_is_inhibited_and_released() {
        let fake = Fake::default();
        let (inhibitor, changes) = inhibitor(&fake);
        inhibitor.set_active(true, "Transferring files");
        wait(DELAY * 2);
        assert_eq!(fake.log(), ["acquire Transferring files"]);
        inhibitor.set_active(false, "Transferring files");
        wait(HOLD * 2);
        assert_eq!(fake.log(), ["acquire Transferring files", "release"]);
        assert_eq!(*changes.lock().unwrap(), [true, false]);
    }

    #[test]
    fn short_work_is_never_inhibited() {
        let fake = Fake::default();
        let (inhibitor, _) = inhibitor(&fake);
        inhibitor.set_active(true, "Working on a server");
        wait(DELAY / 2);
        inhibitor.set_active(false, "Working on a server");
        wait(DELAY * 2);
        assert!(fake.log().is_empty());
    }

    #[test]
    fn quick_toggles_end_released() {
        let fake = Fake::default();
        let (inhibitor, changes) = inhibitor(&fake);
        inhibitor.set_active(true, "a");
        wait(DELAY * 2);
        for active in [false, true, false, true, false] {
            inhibitor.set_active(active, "a");
        }
        wait(HOLD * 2);
        assert_eq!(fake.log(), ["acquire a", "release"]);
        assert_eq!(*changes.lock().unwrap(), [true, false]);
    }

    #[test]
    fn an_inhibition_is_held_for_the_minimum_time() {
        let fake = Fake::default();
        let (inhibitor, _) = inhibitor(&fake);
        inhibitor.set_active(true, "a");
        wait(DELAY + DELAY / 2);
        assert_eq!(fake.log(), ["acquire a"]);
        inhibitor.set_active(false, "a");
        wait(HOLD * 2);
        let times = fake.times();
        assert_eq!(times.len(), 2, "released once the hold is over");
        assert!(times[1] - times[0] >= HOLD);
    }

    #[test]
    fn dropping_releases_the_inhibition() {
        let fake = Fake::default();
        let (inhibitor, changes) = inhibitor(&fake);
        inhibitor.set_active(true, "a");
        wait(DELAY * 2);
        drop(inhibitor);
        assert_eq!(fake.log(), ["acquire a", "release"]);
        assert_eq!(*changes.lock().unwrap(), [true, false]);
    }
}
