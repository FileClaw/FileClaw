//! Saved passwords in the desktop's secret storage, over the freedesktop
//! Secret Service API (`org.freedesktop.secrets`). KDE Wallet, GNOME Keyring
//! and KeePassXC all provide it.
//!
//! Each password is one item in the default collection, found by the
//! attributes `server` (the folder below), `user` (the site's password ID) and
//! this app's `xdg:schema`. A `scope` attribute ties the password to the
//! server it was saved for. These are the attributes the C++ store used, so
//! passwords saved by earlier versions are still found.

use crate::dbus::Bus;
use serde::Serialize;
use std::collections::HashMap;
use std::time::Duration;
use zbus::wire::DynamicDeserialize;
use zbus::{DynamicType, ObjectPath, OwnedObjectPath, OwnedVariant, Str, Variant};
use zeroize::Zeroizing;

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE_INTERFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_INTERFACE: &str = "org.freedesktop.Secret.Collection";
const ITEM_INTERFACE: &str = "org.freedesktop.Secret.Item";
const SESSION_INTERFACE: &str = "org.freedesktop.Secret.Session";
const PROMPT_INTERFACE: &str = "org.freedesktop.Secret.Prompt";
const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
/// Names this app's items for tools such as Seahorse.
pub const SCHEMA: &str = "org.mm_linux.fileclaw.Password";
/// The path the API returns in place of a prompt or an object.
const NONE: &str = "/";
const TIMEOUT: Duration = Duration::from_secs(5);
/// The bus may have to start the secret service first.
const START_TIMEOUT: Duration = Duration::from_secs(25);
/// The user may have to type a password to unlock the storage first.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

/// The scope of values other than site passwords, such as the proxy
/// password, so they never match a site.
pub const VALUE_SCOPE: &str = "value";

/// A secret as the API passes it: session, parameters, value, content type.
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

/// The folder for this app's entries. Tests use a separate folder so they
/// never touch saved passwords.
pub fn folder() -> String {
    std::env::var("FILECLAW_SECRETS_FOLDER")
        .ok()
        .filter(|folder| !folder.is_empty())
        .unwrap_or_else(|| "FileClaw SFTP".to_owned())
}

/// What a lookup found.
#[derive(Debug, PartialEq, Eq)]
pub enum Lookup {
    Found(Zeroizing<String>),
    /// Nothing is saved under the ID.
    Missing,
    /// A password is saved, but for another server.
    Different,
    /// The storage did not answer, or the user did not unlock it.
    Unavailable,
}

impl Lookup {
    /// The status QML expects: found, missing, different or unavailable.
    pub fn status(&self) -> &'static str {
        match self {
            Self::Found(_) => "found",
            Self::Missing => "missing",
            Self::Different => "different",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Whether an item saved with `attributes` belongs to `scope`. An item
/// without a scope belongs to none.
fn same_scope(attributes: &HashMap<String, String>, scope: &str) -> bool {
    attributes
        .get("scope")
        .is_some_and(|saved| !saved.is_empty() && saved == scope)
}

/// Fail closed if duplicate entries have the same scope or cannot be inspected.
fn unique_item<T>(items: &[T], mut matches: impl FnMut(&T) -> Option<bool>) -> Result<&T, Lookup> {
    let mut found = None;
    for item in items {
        if matches(item).ok_or(Lookup::Unavailable)? && found.replace(item).is_some() {
            return Err(Lookup::Unavailable);
        }
    }
    found.ok_or(if items.is_empty() {
        Lookup::Missing
    } else {
        Lookup::Different
    })
}

/// `path`, or `None` for the API's "no object" path.
fn object(path: OwnedObjectPath) -> Option<OwnedObjectPath> {
    (path.as_str() != NONE).then_some(path)
}

/// The object a prompt's result names, such as a created item.
fn created_object(result: OwnedVariant) -> Option<OwnedObjectPath> {
    OwnedObjectPath::try_from(result).ok().and_then(object)
}

/// A session with the desktop's secret service. Dropping it closes the
/// session. Each request opens its own, so a restarted service never leaves a
/// stale one behind.
pub struct Store {
    bus: Bus,
    session: OwnedObjectPath,
    folder: String,
    /// Parents prompts: an X11 window ID, or empty.
    window: String,
}

impl Store {
    /// Opens a session, or returns `None` when there is no secret service.
    /// `window` parents the prompts the service shows.
    pub fn open(window: &str) -> Option<Self> {
        let bus = Bus::session()?;
        let (_, session): (OwnedVariant, OwnedObjectPath) = bus.call_for(
            SERVICE,
            SERVICE_PATH,
            SERVICE_INTERFACE,
            "OpenSession",
            &("plain", Variant::from("")),
            START_TIMEOUT,
        )?;
        Some(Self {
            bus,
            session,
            folder: folder(),
            window: window.to_owned(),
        })
    }

    /// Uses `folder` in place of the app's own, so tests never touch saved
    /// passwords.
    pub fn in_folder(mut self, folder: &str) -> Self {
        folder.clone_into(&mut self.folder);
        self
    }

    fn call<B, R>(&self, path: &str, interface: &str, method: &str, body: &B) -> Option<R>
    where
        B: Serialize + DynamicType,
        R: for<'d> DynamicDeserialize<'d>,
    {
        self.bus
            .call_for(SERVICE, path, interface, method, body, TIMEOUT)
    }

    /// Shows a prompt and waits for the user. Returns its result, or `None`
    /// when the user dismissed it, it failed or nobody answered in time.
    fn prompt(&self, prompt: &OwnedObjectPath) -> Option<OwnedVariant> {
        let connection = self.bus.connection();
        let completed = zbus::block_on(async {
            // Subscribe first, so the answer cannot arrive before the stream.
            let rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface(PROMPT_INTERFACE)
                .member("Completed")
                .path(prompt.as_str())
                .build()
                .ok()?;
            let stream = zbus::MessageStream::for_match_rule(rule, connection, None)
                .await
                .ok()?;
            let mut stream = std::pin::pin!(stream);
            connection
                .call_method(
                    Some(SERVICE),
                    prompt.as_str(),
                    Some(PROMPT_INTERFACE),
                    "Prompt",
                    &(self.window.as_str(),),
                )
                .await
                .ok()?;
            let next = std::future::poll_fn(|cx| {
                zbus::export::futures_core::Stream::poll_next(stream.as_mut(), cx)
            });
            let message = zruntime::SharedRuntime::current()
                .ok()?
                .timeout(PROMPT_TIMEOUT, next)
                .await
                .ok()??
                .ok()?;
            message.body().deserialize::<(bool, OwnedVariant)>().ok()
        });
        match completed {
            Some((false, result)) => Some(result),
            Some((true, _)) => None,
            None => {
                // Close a prompt nobody answered, so it does not linger.
                let _: Option<()> = self.call(prompt.as_str(), PROMPT_INTERFACE, "Dismiss", &());
                None
            }
        }
    }

    /// Unlocks `objects`, prompting the user if the service asks to.
    fn unlock(&self, objects: &[OwnedObjectPath]) -> bool {
        if objects.is_empty() {
            return true;
        }
        let Some((_, prompt)) = self.call::<_, (Vec<OwnedObjectPath>, OwnedObjectPath)>(
            SERVICE_PATH,
            SERVICE_INTERFACE,
            "Unlock",
            &(objects,),
        ) else {
            return false;
        };
        prompt.as_str() == NONE || self.prompt(&prompt).is_some()
    }

    fn search_attributes<'a>(&'a self, id: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([
            ("server", self.folder.as_str()),
            ("user", id),
            ("xdg:schema", SCHEMA),
        ])
    }

    /// The items saved under `id`, unlocked. `None` means the service did not
    /// answer or the user did not unlock them.
    fn items(&self, id: &str) -> Option<Vec<OwnedObjectPath>> {
        self.search(self.search_attributes(id))
    }

    fn search(&self, attributes: HashMap<&str, &str>) -> Option<Vec<OwnedObjectPath>> {
        let (mut unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
            self.bus.call_for(
                SERVICE,
                SERVICE_PATH,
                SERVICE_INTERFACE,
                "SearchItems",
                &(attributes,),
                START_TIMEOUT,
            )?;
        if !self.unlock(&locked) {
            return None;
        }
        unlocked.extend(locked);
        Some(unlocked)
    }

    fn attributes(&self, item: &OwnedObjectPath) -> Option<HashMap<String, String>> {
        self.call::<_, OwnedVariant>(
            item.as_str(),
            PROPERTIES_INTERFACE,
            "Get",
            &(ITEM_INTERFACE, "Attributes"),
        )
        .and_then(|value| HashMap::<String, String>::try_from(value).ok())
    }

    /// Explicit cleanup includes old endpoint keys and the original shared key.
    /// Search only this application's values, never site passwords.
    pub fn remove_old_proxies(&self, keep: &str) -> bool {
        let query = HashMap::from([
            ("server", self.folder.as_str()),
            ("xdg:schema", SCHEMA),
            ("scope", VALUE_SCOPE),
        ]);
        let Some(items) = self.search(query) else {
            return false;
        };
        let mut complete = true;
        for item in items {
            let Some(attrs) = self.attributes(&item) else {
                complete = false;
                continue;
            };
            if same_scope(&attrs, VALUE_SCOPE)
                && attrs.get("user").is_some_and(|id| {
                    id != keep && (id == "generic-proxy" || id.starts_with("proxy-v2-["))
                })
            {
                complete &= self.delete(&item);
            }
        }
        complete
    }

    /// Reads the password saved under `id` for `scope`.
    pub fn lookup(&self, id: &str, scope: &str) -> Lookup {
        let Some(items) = self.items(id) else {
            return Lookup::Unavailable;
        };
        let item = match unique_item(&items, |item| {
            let attributes = self.attributes(item)?;
            Some(same_scope(&attributes, scope))
        }) {
            Ok(item) => item,
            Err(status) => return status,
        };
        let Some((_, _, value, _)) = self.call::<_, Secret>(
            item.as_str(),
            ITEM_INTERFACE,
            "GetSecret",
            &(&self.session,),
        ) else {
            return Lookup::Unavailable;
        };
        let value = Zeroizing::new(value);
        match std::str::from_utf8(&value) {
            Ok(text) => Lookup::Found(Zeroizing::new(text.to_owned())),
            Err(_) => Lookup::Unavailable,
        }
    }

    /// The collection the desktop keeps passwords in. Creates it on a desktop
    /// that has none yet: the service asks the user for its password.
    fn default_collection(&self) -> Option<OwnedObjectPath> {
        let collection: OwnedObjectPath = self.bus.call_for(
            SERVICE,
            SERVICE_PATH,
            SERVICE_INTERFACE,
            "ReadAlias",
            &("default",),
            START_TIMEOUT,
        )?;
        if let Some(collection) = object(collection) {
            return Some(collection);
        }
        let properties = HashMap::from([(
            "org.freedesktop.Secret.Collection.Label",
            Variant::from("Login"),
        )]);
        let (collection, prompt): (OwnedObjectPath, OwnedObjectPath) = self.call(
            SERVICE_PATH,
            SERVICE_INTERFACE,
            "CreateCollection",
            &(properties, "default"),
        )?;
        match object(collection) {
            Some(collection) => Some(collection),
            None => created_object(self.prompt(&prompt)?),
        }
    }

    /// Saves `secret` under `id` for `scope`, replacing what was saved before.
    pub fn save(&self, id: &str, scope: &str, secret: &str) -> bool {
        self.try_save(id, scope, secret).is_some()
    }

    fn try_save(&self, id: &str, scope: &str, secret: &str) -> Option<()> {
        // Note the items saved so far, to replace them once the new one is saved.
        let before = self.items(id)?;
        let collection = self.default_collection()?;
        if !self.unlock(std::slice::from_ref(&collection)) {
            return None;
        }
        let mut attributes = self.search_attributes(id);
        attributes.insert("scope", scope);
        let label = format!("{}/{id}", self.folder);
        let properties = HashMap::from([
            (
                "org.freedesktop.Secret.Item.Label",
                Variant::from(Str::from(label.as_str())),
            ),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Variant::from(attributes),
            ),
        ]);
        let value = Zeroizing::new(secret.as_bytes().to_vec());
        let secret = (
            ObjectPath::from(&self.session),
            &[][..] as &[u8],
            value.as_slice(),
            "text/plain",
        );
        let (item, prompt): (OwnedObjectPath, OwnedObjectPath) = self.call(
            collection.as_str(),
            COLLECTION_INTERFACE,
            "CreateItem",
            &(properties, secret, true),
        )?;
        let item = match object(item) {
            Some(item) => item,
            None => created_object(self.prompt(&prompt)?)?,
        };
        let mut cleaned = true;
        for old in before.iter().filter(|old| **old != item) {
            cleaned &= self.delete(old);
        }
        cleaned.then_some(())
    }

    fn delete(&self, item: &OwnedObjectPath) -> bool {
        let Some(prompt) =
            self.call::<_, OwnedObjectPath>(item.as_str(), ITEM_INTERFACE, "Delete", &())
        else {
            return false;
        };
        prompt.as_str() == NONE || self.prompt(&prompt).is_some()
    }

    /// Removes what is saved under `id`. Succeeds when nothing was saved.
    pub fn remove(&self, id: &str) -> bool {
        self.items(id)
            .is_some_and(|items| items.iter().all(|item| self.delete(item)))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _: Option<()> = self.call(self.session.as_str(), SESSION_INTERFACE, "Close", &());
    }
}

/// Opens a session and runs `task`, or returns `unavailable` without one.
pub fn with_store<T>(window: &str, unavailable: T, task: impl FnOnce(&Store) -> T) -> T {
    match Store::open(window) {
        Some(store) => task(&store),
        None => unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attributes(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn duplicate_items_require_one_unambiguous_scope() {
        for items in [[1, 2], [2, 1]] {
            assert_eq!(unique_item(&items, |x| Some(*x == 2)).ok(), Some(&2));
        }
        assert!(matches!(
            unique_item(&[1, 1], |_| Some(true)),
            Err(Lookup::Unavailable)
        ));
        assert!(matches!(
            unique_item(&[1, 2], |_| None),
            Err(Lookup::Unavailable)
        ));
    }
    #[test]
    fn scope_must_match_exactly() {
        let saved = attributes(&[("scope", "host:22 user SHA256:abc")]);
        assert!(same_scope(&saved, "host:22 user SHA256:abc"));
        assert!(!same_scope(&saved, "host:22 user SHA256:abd"));
    }

    #[test]
    fn an_item_without_a_scope_matches_none() {
        assert!(!same_scope(&attributes(&[]), ""));
        assert!(!same_scope(&attributes(&[("scope", "")]), ""));
    }

    #[test]
    fn the_root_path_means_no_object() {
        let none = OwnedObjectPath::try_from("/").unwrap();
        let item =
            OwnedObjectPath::try_from("/org/freedesktop/secrets/collection/login/1").unwrap();
        assert_eq!(object(none), None);
        assert_eq!(object(item.clone()), Some(item));
    }

    #[test]
    fn prompt_results_name_the_created_object() {
        let item =
            OwnedObjectPath::try_from("/org/freedesktop/secrets/collection/login/2").unwrap();
        let value = OwnedVariant::try_from(Variant::from(ObjectPath::from(&item))).unwrap();
        assert_eq!(created_object(value), Some(item));
        let none =
            OwnedVariant::try_from(Variant::from(ObjectPath::try_from("/").unwrap())).unwrap();
        assert_eq!(created_object(none), None);
        let text = OwnedVariant::try_from(Variant::from("not a path")).unwrap();
        assert_eq!(created_object(text), None);
    }

    #[test]
    fn statuses_match_what_qml_expects() {
        let found = Lookup::Found(Zeroizing::new("x".to_owned()));
        assert_eq!(found.status(), "found");
        assert_eq!(Lookup::Missing.status(), "missing");
        assert_eq!(Lookup::Different.status(), "different");
        assert_eq!(Lookup::Unavailable.status(), "unavailable");
    }
}
