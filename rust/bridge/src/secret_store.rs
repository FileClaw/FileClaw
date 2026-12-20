//! `SecretStore`, the QML face of the desktop's secret storage: saved SFTP
//! passwords and other secrets such as the proxy password.
//!
//! Requests go to one worker thread in the order QML makes them, so a save
//! always lands before a later lookup. The worker may wait minutes for the
//! user to unlock the storage; the GUI thread never does. Results come back as
//! signals on the GUI thread.

use std::pin::Pin;
use std::sync::mpsc;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QList, QString, QStringList};
use fileclaw_desktop::secrets::{Lookup, VALUE_SCOPE, with_store};
use zeroize::Zeroizing;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        type QStringList = cxx_qt_lib::QStringList;

        include!(<QtGui/QWindow>);
        type QWindow;

        include!("fileclaw_bridge/src/qt.h");
        #[namespace = "fileclaw"]
        unsafe fn prompt_parent(window: *const QWindow) -> QString;
    }

    unsafe extern "RustQt" {
        #[qobject]
        #[qml_element]
        type SecretStore = super::SecretStoreRust;

        #[qinvokable]
        unsafe fn lookup(
            self: Pin<&mut SecretStore>,
            window: *mut QWindow,
            ticket: &QString,
            id: &QString,
            scope: &QString,
        );
        /// Holds a typed password until the connection it was typed for
        /// signs in, so a wrong password is never saved.
        #[qinvokable]
        #[cxx_name = "stagePassword"]
        fn stage_password(
            self: Pin<&mut SecretStore>,
            ticket: &QString,
            id: &QString,
            scope: &QString,
            password: &QString,
        );
        #[qinvokable]
        #[cxx_name = "authenticationFinished"]
        fn authentication_finished(self: Pin<&mut SecretStore>, ticket: &QString, may_store: bool);
        #[qinvokable]
        #[cxx_name = "removePasswords"]
        unsafe fn remove_passwords(
            self: Pin<&mut SecretStore>,
            window: *mut QWindow,
            ids: &QStringList,
        );

        /// Other secrets the app keeps, such as the proxy password, under a
        /// fixed key. `valueLoaded` reports found, missing or unavailable.
        #[qinvokable]
        #[cxx_name = "loadValue"]
        unsafe fn load_value(self: Pin<&mut SecretStore>, window: *mut QWindow, key: &QString);
        #[qinvokable]
        #[cxx_name = "saveValue"]
        fn save_value(self: Pin<&mut SecretStore>, key: &QString, value: &QString);
        #[qinvokable]
        #[cxx_name = "removeOldProxies"]
        fn remove_old_proxies(self: Pin<&mut SecretStore>, keep: &QString);
        #[qsignal]
        #[cxx_name = "oldProxiesRemoved"]
        fn old_proxies_removed(self: Pin<&mut SecretStore>, success: bool);
        #[qinvokable]
        #[cxx_name = "removeValue"]
        fn remove_value(self: Pin<&mut SecretStore>, key: &QString);

        #[qsignal]
        #[cxx_name = "lookupFinished"]
        fn lookup_finished(
            self: Pin<&mut SecretStore>,
            ticket: &QString,
            status: &QString,
            password: &QString,
        );
        #[qsignal]
        #[cxx_name = "cleanupFinished"]
        fn cleanup_finished(self: Pin<&mut SecretStore>, ids: &QStringList);
        #[qsignal]
        fn notice(self: Pin<&mut SecretStore>, message: &QString);
        #[qsignal]
        #[cxx_name = "valueLoaded"]
        fn value_loaded(
            self: Pin<&mut SecretStore>,
            key: &QString,
            status: &QString,
            value: &QString,
        );
        #[qsignal]
        #[cxx_name = "valueSaved"]
        fn value_saved(self: Pin<&mut SecretStore>, key: &QString, saved: bool);
        #[qsignal]
        #[cxx_name = "valueRemoved"]
        fn value_removed(self: Pin<&mut SecretStore>, key: &QString, removed: bool);
    }

    impl cxx_qt::Threading for SecretStore {}
}

type Job = Box<dyn FnOnce() + Send>;

/// A password typed in the dialog, waiting for its connection to sign in.
struct Pending {
    ticket: String,
    id: String,
    scope: String,
    password: Zeroizing<String>,
}

#[derive(Default)]
pub struct SecretStoreRust {
    worker: Option<mpsc::Sender<Job>>,
    pending: Option<Pending>,
}

// Wait for earlier writes in FIFO order, bounded in case a prompt is unanswered.
fn drain(worker: &mpsc::Sender<Job>, timeout: std::time::Duration) -> bool {
    let (done, wait) = mpsc::channel();
    worker
        .send(Box::new(move || {
            let _ = done.send(());
        }))
        .is_ok()
        && wait.recv_timeout(timeout).is_ok()
}
impl Drop for SecretStoreRust {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take()
            && !drain(&worker, std::time::Duration::from_secs(2))
        {
            eprintln!("Password storage did not finish before shutdown");
        }
    }
}
#[test]
fn shutdown_drains_fifo_and_bounds_stalled_worker() {
    use std::time::Duration;
    let (sender, receiver) = mpsc::channel::<Job>();
    assert!(!drain(&sender, Duration::ZERO));
    let (done, results) = mpsc::channel();
    sender
        .send(Box::new(move || done.send(1).unwrap()))
        .unwrap();
    let thread = std::thread::spawn(move || receiver.into_iter().for_each(|job| job()));
    drop(SecretStoreRust {
        worker: Some(sender),
        pending: None,
    });
    assert_eq!(results.try_recv(), Ok(1));
    thread.join().unwrap();
}

/// The window ID that parents prompts, read on the GUI thread.
fn parent(window: *mut ffi::QWindow) -> String {
    // SAFETY: QML passes its own window, or null, for the length of the call.
    unsafe { ffi::prompt_parent(window) }.to_string()
}

fn text(value: &str) -> QString {
    QString::from(value)
}

impl ffi::SecretStore {
    /// Runs `job` on the worker thread, after the requests before it.
    fn run(mut self: Pin<&mut Self>, job: impl FnOnce() + Send + 'static) {
        let mut job: Job = Box::new(job);
        loop {
            let worker = self
                .as_mut()
                .rust_mut()
                .get_mut()
                .worker
                .get_or_insert_with(|| {
                    let (sender, jobs) = mpsc::channel::<Job>();
                    std::thread::Builder::new()
                        .name("secret-store".into())
                        .spawn(move || jobs.into_iter().for_each(|job| job()))
                        .expect("start the secret storage thread");
                    sender
                });
            match worker.send(job) {
                Ok(()) => return,
                // The thread is gone; start another.
                Err(mpsc::SendError(returned)) => {
                    job = returned;
                    self.as_mut().rust_mut().get_mut().worker = None;
                }
            }
        }
    }

    unsafe fn lookup(
        self: Pin<&mut Self>,
        window: *mut ffi::QWindow,
        ticket: &QString,
        id: &QString,
        scope: &QString,
    ) {
        let window = parent(window);
        let (ticket, id, scope) = (ticket.to_string(), id.to_string(), scope.to_string());
        let thread = self.qt_thread();
        self.run(move || {
            let found = with_store(&window, Lookup::Unavailable, |store| {
                store.lookup(&id, &scope)
            });
            let password = match &found {
                Lookup::Found(password) => Zeroizing::new(password.to_string()),
                _ => Zeroizing::default(),
            };
            let status = found.status();
            let _ = thread.queue(move |object| {
                object.lookup_finished(&text(&ticket), &text(status), &text(&password));
            });
        });
    }

    fn stage_password(
        self: Pin<&mut Self>,
        ticket: &QString,
        id: &QString,
        scope: &QString,
        password: &QString,
    ) {
        self.rust_mut().get_mut().pending = Some(Pending {
            ticket: ticket.to_string(),
            id: id.to_string(),
            scope: scope.to_string(),
            password: Zeroizing::new(password.to_string()),
        });
    }

    fn authentication_finished(mut self: Pin<&mut Self>, ticket: &QString, may_store: bool) {
        let pending = &mut self.as_mut().rust_mut().get_mut().pending;
        if pending
            .as_ref()
            .is_none_or(|pending| pending.ticket != ticket.to_string())
        {
            return;
        }
        let Some(pending) = pending.take() else {
            return;
        };
        if !may_store {
            return;
        }
        let thread = self.qt_thread();
        self.run(move || {
            let saved = with_store("", false, |store| {
                store.save(&pending.id, &pending.scope, &pending.password)
            });
            if !saved {
                let _ = thread.queue(|object| {
                    object.notice(&text(
                        "Connected, but the password could not be saved in the desktop's password storage.",
                    ));
                });
            }
        });
    }

    unsafe fn remove_passwords(self: Pin<&mut Self>, window: *mut ffi::QWindow, ids: &QStringList) {
        let ids: Vec<String> = QList::<QString>::from(ids)
            .iter()
            .map(QString::to_string)
            .collect();
        if ids.is_empty() {
            return;
        }
        let window = parent(window);
        let thread = self.qt_thread();
        self.run(move || {
            let removed: Vec<String> = with_store(&window, Vec::new(), |store| {
                ids.iter().filter(|id| store.remove(id)).cloned().collect()
            });
            let complete = removed.len() == ids.len();
            let _ = thread.queue(move |mut object| {
                if !complete {
                    object.as_mut().notice(&text(
                        "Some passwords still need to be removed from the desktop's password storage.",
                    ));
                }
                if !removed.is_empty() {
                    let mut list = QList::<QString>::default();
                    for id in &removed {
                        list.append(text(id));
                    }
                    object.cleanup_finished(&QStringList::from(&list));
                }
            });
        });
    }

    unsafe fn load_value(self: Pin<&mut Self>, window: *mut ffi::QWindow, key: &QString) {
        let window = parent(window);
        let key = key.to_string();
        let thread = self.qt_thread();
        self.run(move || {
            let found = with_store(&window, Lookup::Unavailable, |store| {
                store.lookup(&key, VALUE_SCOPE)
            });
            let (status, value) = match found {
                Lookup::Found(value) => ("found", value),
                // A site password under the same key is no value of ours.
                Lookup::Missing | Lookup::Different => ("missing", Zeroizing::default()),
                Lookup::Unavailable => ("unavailable", Zeroizing::default()),
            };
            let _ = thread.queue(move |object| {
                object.value_loaded(&text(&key), &text(status), &text(&value));
            });
        });
    }

    fn save_value(self: Pin<&mut Self>, key: &QString, value: &QString) {
        let key = key.to_string();
        let value = Zeroizing::new(value.to_string());
        let thread = self.qt_thread();
        self.run(move || {
            let saved = with_store("", false, |store| store.save(&key, VALUE_SCOPE, &value));
            let _ = thread.queue(move |object| object.value_saved(&text(&key), saved));
        });
    }

    fn remove_old_proxies(self: Pin<&mut Self>, keep: &QString) {
        let keep = keep.to_string();
        let thread = self.qt_thread();
        self.run(move || {
            let success = with_store("", false, |store| store.remove_old_proxies(&keep));
            let _ = thread.queue(move |object| object.old_proxies_removed(success));
        });
    }

    fn remove_value(self: Pin<&mut Self>, key: &QString) {
        let key = key.to_string();
        let thread = self.qt_thread();
        self.run(move || {
            let removed = with_store("", false, |store| store.remove(&key));
            let _ = thread.queue(move |object| object.value_removed(&text(&key), removed));
        });
    }
}
