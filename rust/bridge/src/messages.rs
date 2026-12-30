//! Shared wording for the local and remote panes.
use std::fmt::Debug;

pub(super) fn listed(path: impl Debug, count: usize) -> String {
    let noun = if count == 1 { "entry" } else { "entries" };
    format!("Listed {path:?} · {count} {noun}")
}

pub(super) fn refresh_failed(changed: bool, reason: &str) -> String {
    if changed {
        format!("Error · The change succeeded, but the folder could not be refreshed. {reason}")
    } else {
        format!("Error · Refresh failed. {reason}")
    }
}

pub(super) fn link_message(path: impl Debug, target: impl Debug, preview: bool) -> String {
    let action = if preview { "Previewing" } else { "Following" };
    format!("{action} symbolic link {path:?} → {target:?}")
}

/// `message` as a line of the message log.
pub(super) fn plain(message: &str) -> String {
    message
        .chars()
        .filter(|c| !c.is_control())
        .take(640)
        .collect()
}

pub(super) fn split(message: &str) -> (&'static str, &str) {
    if let Some(reason) = message.strip_prefix("Error · ") {
        ("Error:", reason)
    } else if let Some(reason) = message.strip_prefix("Warning · ") {
        ("Warning:", reason)
    } else {
        ("Status:", message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_warnings_and_failed_refreshes_from_failed_changes() {
        assert_eq!(
            split("Warning · Unexpected type"),
            ("Warning:", "Unexpected type")
        );
        let reason = "Could not read folder";
        assert_eq!(
            split(&refresh_failed(true, reason)),
            (
                "Error:",
                "The change succeeded, but the folder could not be refreshed. Could not read folder"
            )
        );
        assert_eq!(
            split(&refresh_failed(false, reason)),
            ("Error:", "Refresh failed. Could not read folder")
        );
        assert_eq!(split("Created folder \"Error · x\"").0, "Status:");
    }
}
