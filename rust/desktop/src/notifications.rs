//! Desktop notifications, over `org.freedesktop.Notifications`.

use crate::dbus::Bus;
use std::collections::HashMap;
use std::time::Duration;
use zbus::Variant;

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const TIMEOUT: Duration = Duration::from_secs(5);
/// How long the desktop shows the notification, in milliseconds.
const SHOWN_FOR: i32 = 5000;

/// The arguments of `Notify`: application, ID to replace, icon, summary,
/// body, actions, hints and how long to show it.
type Notify<'a> = (
    &'a str,
    u32,
    &'a str,
    &'a str,
    &'a str,
    Vec<&'a str>,
    HashMap<&'a str, Variant<'a>>,
    i32,
);

fn notify_arguments<'a>(application: &'a str, icon: &'a str, summary: &'a str) -> Notify<'a> {
    (
        application,
        0,
        icon,
        summary,
        "",
        Vec::new(),
        HashMap::new(),
        SHOWN_FOR,
    )
}

/// Shows `summary` as a notification from `application`, without waiting for
/// the desktop. Reports nothing: a missing notification is not worth an error.
pub fn notify(application: &str, icon: &str, summary: &str) {
    let (application, icon, summary) =
        (application.to_owned(), icon.to_owned(), summary.to_owned());
    let _ = std::thread::Builder::new()
        .name("notification".into())
        .spawn(move || {
            if let Some(bus) = Bus::session() {
                bus.call(
                    SERVICE,
                    PATH,
                    SERVICE,
                    "Notify",
                    &notify_arguments(&application, &icon, &summary),
                    TIMEOUT,
                );
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::DynamicType;

    #[test]
    fn notify_sends_the_signature_the_spec_names() {
        let arguments = notify_arguments("FileClaw", "folder-sync", "Transfer queue finished");
        assert_eq!(arguments.signature().to_string(), "(susssasa{sv}i)");
        assert_eq!(arguments.0, "FileClaw");
        assert_eq!(arguments.7, 5000);
    }
}
