//! `SleepInhibitor`, which holds off idle sleep while QML says work runs.

use std::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use fileclaw_desktop::inhibit::{Desktop, Inhibitor};

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        /// Only automatic suspend is inhibited: the user can still suspend by
        /// hand. `held` is whether the desktop currently holds an inhibition.
        #[qobject]
        #[qml_element]
        #[qproperty(bool, active, READ, WRITE = set_active, NOTIFY)]
        #[qproperty(bool, held, READ, NOTIFY)]
        #[qproperty(QString, reason, READ, WRITE = set_reason, NOTIFY)]
        type SleepInhibitor = super::SleepInhibitorRust;

        #[cxx_name = "setActive"]
        fn set_active(self: Pin<&mut SleepInhibitor>, active: bool);
        #[cxx_name = "setReason"]
        fn set_reason(self: Pin<&mut SleepInhibitor>, reason: QString);
    }

    impl cxx_qt::Threading for SleepInhibitor {}
}

pub struct SleepInhibitorRust {
    active: bool,
    held: bool,
    reason: QString,
    /// Started on first use, since it reports back through the object.
    inhibitor: Option<Inhibitor>,
}

impl Default for SleepInhibitorRust {
    fn default() -> Self {
        Self {
            active: false,
            held: false,
            reason: QString::from("Transferring files"),
            inhibitor: None,
        }
    }
}

impl ffi::SleepInhibitor {
    fn set_active(mut self: Pin<&mut Self>, active: bool) {
        if self.active == active {
            return;
        }
        let thread = self.qt_thread();
        let rust = self.as_mut().rust_mut().get_mut();
        rust.active = active;
        let inhibitor = rust.inhibitor.get_or_insert_with(|| {
            let application = crate::qt::ffi::application_name().to_string();
            Inhibitor::new(Desktop::new(&application), move |held| {
                let _ = thread.queue(move |mut object| {
                    if object.held != held {
                        object.as_mut().rust_mut().get_mut().held = held;
                        object.held_changed();
                    }
                });
            })
        });
        inhibitor.set_active(active, &rust.reason.to_string());
        self.active_changed();
    }

    /// The desktop reads the reason when it takes the inhibition, so a change
    /// before then still counts.
    fn set_reason(mut self: Pin<&mut Self>, reason: QString) {
        if self.reason == reason {
            return;
        }
        let rust = self.as_mut().rust_mut().get_mut();
        if let Some(inhibitor) = &rust.inhibitor {
            inhibitor.set_active(rust.active, &reason.to_string());
        }
        rust.reason = reason;
        self.reason_changed();
    }
}
