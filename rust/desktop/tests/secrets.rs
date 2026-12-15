//! Checks against the desktop's real secret service. They work in a separate
//! folder, so they never touch saved passwords, and remove what they create.
//! The storage may ask to be unlocked, so they only run when asked for:
//!   cargo test -p fileclaw-desktop --test secrets -- --ignored

use fileclaw_desktop::secrets::{Lookup, Store, VALUE_SCOPE};

fn store() -> Option<Store> {
    let store = Store::open("").map(|store| store.in_folder("FileClaw SFTP test"));
    if store.is_none() {
        eprintln!("skipped: no secret service on the session bus");
    }
    store
}

fn found(text: &str) -> Lookup {
    Lookup::Found(text.to_owned().into())
}

#[test]
#[ignore = "uses the desktop's secret service"]
fn saves_reads_replaces_and_removes_passwords() {
    let Some(store) = store() else { return };
    let id = "site-1";
    let scope = "host:22 user SHA256:abc";
    assert!(store.remove(id), "starts from a clean folder");

    assert_eq!(
        store.lookup(id, scope),
        Lookup::Missing,
        "nothing saved yet"
    );
    assert!(store.save(id, scope, "first påsswörd"));
    assert_eq!(
        store.lookup(id, scope),
        found("first påsswörd"),
        "reads a saved password"
    );
    assert_eq!(
        store.lookup(id, "other"),
        Lookup::Different,
        "rejects a password saved for another server key"
    );
    assert!(store.save(id, scope, "second"));
    assert_eq!(
        store.lookup(id, scope),
        found("second"),
        "replaces a saved password"
    );
    assert!(store.remove(id), "removes a saved password");
    assert_eq!(
        store.lookup(id, scope),
        Lookup::Missing,
        "nothing left after removal"
    );
    assert!(
        store.remove("never-saved"),
        "removing a missing entry succeeds"
    );
}

#[test]
#[ignore = "uses the desktop's secret service"]
fn saves_reads_and_removes_values() {
    let Some(store) = store() else { return };
    let key = "generic-proxy";
    assert!(store.remove(key), "starts from a clean folder");

    assert_eq!(
        store.lookup(key, VALUE_SCOPE),
        Lookup::Missing,
        "no proxy password yet"
    );
    assert!(store.save(key, VALUE_SCOPE, "pröxy"), "saves a value");
    assert_eq!(
        store.lookup(key, VALUE_SCOPE),
        found("pröxy"),
        "reads a value"
    );
    assert!(store.remove(key), "removes a value");
    assert_eq!(
        store.lookup(key, VALUE_SCOPE),
        Lookup::Missing,
        "no value left"
    );
}
