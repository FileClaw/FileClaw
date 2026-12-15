//! Checks against the desktop's real power management. On Plasma they read
//! PowerDevil's inhibition list, which shows an inhibition about five seconds
//! after it is taken; elsewhere they only check that one was held.
//!   cargo test -p fileclaw-desktop --test inhibit -- --ignored

use fileclaw_desktop::dbus::Bus;
use fileclaw_desktop::inhibit::{Desktop, Inhibitor};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn wait_for(condition: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !condition() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
    condition()
}

/// Whether Plasma lists an inhibition with this reason, or `None` if it
/// cannot be asked.
fn plasma_lists(reason: &str) -> Option<bool> {
    let entries: Vec<Vec<String>> = Bus::session()?.call_for(
        "org.kde.Solid.PowerManagement",
        "/org/kde/Solid/PowerManagement/PolicyAgent",
        "org.kde.Solid.PowerManagement.PolicyAgent",
        "ListInhibitions",
        &(),
        Duration::from_secs(5),
    )?;
    // Each entry is [application, reason].
    Some(
        entries
            .iter()
            .any(|entry| entry.get(1).map(String::as_str) == Some(reason)),
    )
}

fn listed(reason: &str) -> bool {
    plasma_lists(reason).unwrap_or(false)
}

#[test]
#[ignore = "uses the desktop's power management"]
fn inhibits_idle_sleep_while_work_runs() {
    let reason = format!("FileClaw inhibitor test {}", std::process::id());
    let held = Arc::new(AtomicBool::new(false));
    let seen = held.clone();
    let inhibitor = Inhibitor::new(Desktop::new("FileClaw test"), move |now| {
        seen.store(now, Ordering::SeqCst)
    });
    let is_held = || held.load(Ordering::SeqCst);
    let plasma = plasma_lists(&reason).is_some();

    inhibitor.set_active(true, &reason);
    assert!(wait_for(is_held), "inhibition registered");
    if plasma {
        assert!(wait_for(|| listed(&reason)), "Plasma lists the inhibition");
    }
    inhibitor.set_active(false, &reason);
    assert!(wait_for(|| !is_held()), "inhibition released");
    if plasma {
        assert!(wait_for(|| !listed(&reason)), "Plasma no longer lists it");
    }

    // Short work never takes an inhibition.
    inhibitor.set_active(true, &reason);
    std::thread::sleep(Duration::from_millis(1500));
    inhibitor.set_active(false, &reason);
    std::thread::sleep(Duration::from_secs(3));
    assert!(!is_held(), "work under two seconds is not inhibited");

    // Work that stops just after the inhibition is taken still ends released.
    inhibitor.set_active(true, &reason);
    assert!(wait_for(is_held), "inhibition registered again");
    inhibitor.set_active(false, &reason);
    std::thread::sleep(Duration::from_secs(3));
    assert!(!is_held(), "released right after it was taken");

    // Toggling faster than the desktop answers must still end released.
    for active in [true, false, true, false] {
        inhibitor.set_active(active, &reason);
    }
    std::thread::sleep(Duration::from_secs(3));
    assert!(!is_held(), "quick toggles end released");
    if plasma {
        assert!(wait_for(|| !listed(&reason)), "Plasma has nothing left");
    }
}
