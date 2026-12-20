//! Checks against the desktop's real secret service. They work in a separate
//! folder, so they never touch saved passwords, and remove what they create.
//! The storage may ask to be unlocked, so they only run when asked for:
//!   cargo test -p fileclaw-desktop --test secrets -- --ignored

use fileclaw_desktop::secrets::{Lookup, Store, VALUE_SCOPE};

fn store() -> Option<Store> {
    let store = Store::open("").map(|store| store.in_folder("FileClaw SFTP test"));
    if store.is_none() {
        assert!(
            std::env::var_os("FILECLAW_SECRET_TESTS").is_none(),
            "Expected an isolated Secret Service"
        );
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

#[test]
#[ignore = "uses the desktop's secret service"]
fn forget_old_proxies_preserves_current_site_and_unrelated_values() {
    let Some(store) = store() else { return };
    let current = r#"proxy-v2-[4,"jump",22,"alice","new"]"#;
    let obsolete = [
        "generic-proxy",
        r#"proxy-v2-[4,"jump",22,"alice","old"]"#,
        r#"proxy-v2-[4,"other",22,"alice","new"]"#,
        r#"proxy-v2-[4,"jump",2222,"alice","new"]"#,
        r#"proxy-v2-[4,"jump",22,"bob","new"]"#,
        r#"proxy-v2-[3,"jump",22,"alice",""]"#,
    ];
    for key in obsolete.into_iter().chain([current, "unrelated"]) {
        assert!(store.save(key, VALUE_SCOPE, "fixture"));
    }
    let site = "proxy-v2-[site]";
    assert!(store.save(site, "site scope", "server"));
    assert!(store.remove_old_proxies(current));
    for key in obsolete {
        assert_eq!(store.lookup(key, VALUE_SCOPE), Lookup::Missing);
    }
    assert_eq!(store.lookup(site, "site scope"), found("server"));
    assert_eq!(store.lookup(current, VALUE_SCOPE), found("fixture"));
    assert!(store.remove_old_proxies(""));
    assert_eq!(store.lookup(current, VALUE_SCOPE), Lookup::Missing);
    assert_eq!(store.lookup("unrelated", VALUE_SCOPE), found("fixture"));
    assert!(store.remove("unrelated") && store.remove(site));
}
