//! Logs in again after a tab lost its connection while transfers need it.
//!
//! The queue notices the loss and holds the transfers back. The tab then tries to connect
//! until it works, nothing waits for it any more, or the server needs an answer from the
//! user. A tab whose connection was lost without any transfer waiting stays as it is.
use super::*;
use fileclaw_sftp::browser::SiteIdentity;

/// How many seconds to wait before the next attempt. A server that restarts is back within
/// minutes, but it may also stay away for hours, for example while this computer is elsewhere.
fn delay(attempts: u32) -> i32 {
    match attempts {
        0 => 5,
        1 => 10,
        2 => 20,
        3..=12 => 30,
        _ => 60,
    }
}

pub(super) struct Lost {
    site: SiteIdentity,
    folder: RemotePath,
    attempts: u32,
    /// This attempt asked the user something.
    asked: bool,
}

impl Lost {
    /// Whether to log this attempt. In a long outage the log would hold nothing else.
    fn logged(&self) -> bool {
        self.attempts <= 1
    }
}

impl ffi::ConnectionBrowser {
    /// The queue found this tab's connection gone while transfers wait for it.
    pub(super) fn connection_lost(mut self: Pin<&mut Self>) {
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        if self.rust().lost.is_some() || !session.is_closed() {
            return;
        }
        if !*self.can_reconnect() {
            self.as_mut().disconnect_session();
            self.report("Error · Connection lost. Log in again to continue the transfers");
            return;
        }
        let folder = self.rust().current_path.clone();
        self.as_mut().rust_mut().lost = Some(Lost {
            site: session.identity().clone(),
            folder,
            attempts: 0,
            asked: false,
        });
        self.as_mut().set_reconnect_delay(delay(0));
        self.report(format!(
            "Warning · Connection lost. Reconnecting in {} seconds to continue the transfers",
            delay(0)
        ));
    }

    pub(super) fn restore_connection(mut self: Pin<&mut Self>) {
        if *self.mutating() {
            return;
        }
        let Some(mut options) = self.rust().last_connection.clone() else {
            return self.stop_reconnecting();
        };
        let mut state = self.as_mut().rust_mut();
        let Some(lost) = &mut state.lost else {
            return;
        };
        lost.attempts += 1;
        lost.asked = false;
        // Back to where the tab was. Its local folder stays as it is.
        options.remote_start = lost.folder.clone();
        options.local_start.clear();
        options.remember_recent = false;
        self.start_connection(options, None);
    }

    pub(super) fn stop_reconnecting(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().lost = None;
        self.set_reconnect_delay(0);
    }

    /// The server wants something that only the user can answer.
    pub(super) fn mark_asked(self: Pin<&mut Self>) {
        if let Some(lost) = &mut self.rust_mut().lost {
            lost.asked = true;
        }
    }

    /// The site a new attempt has to reach, to accept its host key as before.
    pub(super) fn lost_site(&self) -> Option<SiteIdentity> {
        self.rust().lost.as_ref().map(|lost| lost.site.clone())
    }

    /// Like `report`, but only the first attempts to reconnect go to the log.
    pub(super) fn report_attempt(self: Pin<&mut Self>, message: String) {
        if self.rust().lost.as_ref().is_none_or(Lost::logged) {
            self.report(message);
        } else {
            self.set_status(QString::from(message));
        }
    }

    pub(super) fn connection_failed(mut self: Pin<&mut Self>, error: &anyhow::Error) {
        let message = format!("Error · {}", fileclaw_sftp::error_message(error));
        let Some(lost) = &self.rust().lost else {
            return self.report(message);
        };
        if lost.asked || !fileclaw_sftp::may_connect_later(error) {
            self.as_mut().stop_reconnecting();
            self.as_mut().report(message);
            self.report(
                "Error · Not reconnected automatically. Use Reconnect to continue the transfers",
            );
            return;
        }
        let seconds = delay(lost.attempts);
        self.as_mut().set_reconnect_delay(seconds);
        self.report_attempt(format!("{message}. Trying again in {seconds} seconds"));
    }

    // QML supplies a distinct, live tab on the GUI thread. Never retain a QObject pointer.
    pub(super) unsafe fn awaits_session(&self, tab: *mut Self) -> bool {
        let Some(tab) = (unsafe { tab.as_ref() }) else {
            return false;
        };
        tab.lost_site()
            .is_some_and(|site| self.rust().transfers.awaits(&site))
    }
}

#[test]
fn attempts_become_less_frequent_and_stay_out_of_the_log() {
    let waits: Vec<_> = (0..16).map(delay).collect();
    assert!(waits.is_sorted() && waits[0] == 5 && waits[15] == 60);
    let mut lost = Lost {
        site: serde_json::from_value(serde_json::json!({
            "endpoint": { "host": "127.0.0.1", "port": 22, "user": "fixture" },
            "fingerprint": "SHA256:fixture"
        }))
        .unwrap(),
        folder: RemotePath::from("/"),
        attempts: 1,
        asked: false,
    };
    assert!(lost.logged());
    lost.attempts = 2;
    assert!(!lost.logged());
}
