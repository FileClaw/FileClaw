use std::collections::VecDeque;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{
    QDateTime, QList, QMap, QMapPair_QString_QVariant, QString, QStringList, QUrl, QVariant,
};
use fileclaw_sftp::RemoteEntry;
use fileclaw_sftp::browser::{
    Authentication, BrowserSession, DialOptions, Endpoint, KeyPreferences, LinkTarget, Prompt,
    RemotePath, Secret, TrustDecision,
};
use fileclaw_sftp::files::{Entry, EntryKind, FileChange, is_basename};
use fileclaw_sftp::proxy::{Proxy, ProxyKind};
use fileclaw_sftp::trace::{Level, Trace};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::JoinHandle;

mod collation;
mod desktop;
mod desktop_services;
mod desktop_session;
// The `launchFailed` signal is emitted from kio.h, where Rust cannot see it.
#[allow(dead_code)]
mod file_editor;
mod file_list;
mod file_list_model;
mod local;
mod local_filesystem;
mod qt;
mod remote_tree;
mod secret_store;
mod sites;
mod transfers;
// The tray menu emits its signals from tray.h, where Rust cannot see it.
#[allow(dead_code)]
mod tray_icon;

use file_list::Snapshot;
use local::LocalBrowserRust;
use remote_tree::RemoteTree;

pub use desktop_services::apply_saved_language;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        type QStringList = cxx_qt_lib::QStringList;
        include!("cxx-qt-lib/qurl.h");
        type QUrl = cxx_qt_lib::QUrl;
        include!("cxx-qt-lib/qvariant.h");
        type QVariant = cxx_qt_lib::QVariant;
        include!("cxx-qt-lib/core/qlist/qlist_QVariant.h");
        type QList_QVariant = cxx_qt_lib::QList<QVariant>;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(QString, status)]
        #[qproperty(QString, diagnostic_log, cxx_name = "diagnosticLog")]
        #[qproperty(QString, last_saved_site, cxx_name = "lastSavedSite")]
        #[qproperty(QString, message_log, cxx_name = "messageLog")]
        #[qproperty(QString, remote_path, cxx_name = "remotePath")]
        #[qproperty(bool, keep_link_paths, cxx_name = "keepLinkPaths")]
        #[qproperty(QString, host_prompt, cxx_name = "hostPrompt")]
        #[qproperty(QString, saved_host_fingerprint, cxx_name = "savedHostFingerprint")]
        #[qproperty(bool, host_prompt_proxy, cxx_name = "hostPromptProxy")]
        #[qproperty(QString, secret_prompt, cxx_name = "secretPrompt")]
        #[qproperty(QVariant, secret_details, cxx_name = "secretDetails")]
        #[qproperty(QString, wallet_id, cxx_name = "walletId")]
        #[qproperty(QString, wallet_scope, cxx_name = "walletScope")]
        #[qproperty(QString, secret_ticket, cxx_name = "secretTicket")]
        #[qproperty(bool, wallet_retry, cxx_name = "walletRetry")]
        #[qproperty(QStringList, wallet_cleanup, cxx_name = "walletCleanup")]
        #[qproperty(bool, busy)]
        #[qproperty(bool, mutating)]
        #[qproperty(bool, connected)]
        #[qproperty(bool, can_reconnect, cxx_name = "canReconnect")]
        #[qproperty(QString, listing)]
        #[qproperty(QVariant, tree_rows, cxx_name = "treeRows")]
        #[qproperty(QString, revision)]
        #[qproperty(QVariant, transfer_rows, cxx_name = "transferRows")]
        /// `transferRows` split by category, so a view converts only the rows of the tab
        /// it shows. One list each: QML reads lists nested in a map slowly.
        #[qproperty(QVariant, queued_transfers, cxx_name = "queuedTransfers")]
        #[qproperty(QVariant, failed_transfers, cxx_name = "failedTransfers")]
        #[qproperty(QVariant, successful_transfers, cxx_name = "successfulTransfers")]
        #[qproperty(bool, queue_ready, cxx_name = "queueReady")]
        #[qproperty(QString, transfer_error, cxx_name = "transferError")]
        #[qproperty(i32, transfer_limit, cxx_name = "transferLimit")]
        #[qproperty(i32, upload_limit, cxx_name = "uploadLimit")]
        #[qproperty(i32, download_limit, cxx_name = "downloadLimit")]
        #[qproperty(QString, upload_conflict_action, cxx_name = "uploadConflictAction")]
        #[qproperty(QString, download_conflict_action, cxx_name = "downloadConflictAction")]
        #[qproperty(bool, speed_limits, cxx_name = "speedLimits")]
        #[qproperty(i32, download_speed_limit, cxx_name = "downloadSpeedLimit")]
        #[qproperty(i32, upload_speed_limit, cxx_name = "uploadSpeedLimit")]
        #[qproperty(i32, burst_tolerance, cxx_name = "burstTolerance")]
        #[qproperty(QString, invalid_replacement, cxx_name = "invalidReplacement")]
        #[qproperty(bool, preallocate)]
        #[qproperty(bool, transfers_running, cxx_name = "transfersRunning")]
        #[qproperty(bool, processing)]
        #[qproperty(QStringList, edited_names, cxx_name = "editedNames")]
        #[qproperty(QVariant, bookmark_rows, cxx_name = "bookmarkRows")]
        #[qproperty(QVariant, site_rows, cxx_name = "siteRows")]
        #[qproperty(QVariant, recent_sites, cxx_name = "recentSites")]
        #[qproperty(QString, site_error, cxx_name = "siteError")]
        #[qproperty(bool, sites_ready, cxx_name = "sitesReady")]
        type ConnectionBrowser = super::ConnectionBrowserRust;

        #[qsignal]
        #[cxx_name = "entryChanged"]
        fn connection_entry_changed(self: Pin<&mut ConnectionBrowser>, id: &QString);

        #[qsignal]
        #[cxx_name = "transferConflict"]
        fn transfer_conflict(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            destination: &QString,
            upload: bool,
            replace: bool,
            source: &QString,
            stamps: &QStringList,
        );

        #[qsignal]
        #[cxx_name = "authenticationFinished"]
        fn authentication_finished(
            self: Pin<&mut ConnectionBrowser>,
            ticket: &QString,
            success: bool,
        );

        /// Turns every saved-password site into one that asks; returns the count, or -1 on error.
        #[qinvokable]
        fn forget_saved_passwords(self: Pin<&mut ConnectionBrowser>) -> i32;
        #[qinvokable]
        fn acknowledge_wallet_cleanup(self: Pin<&mut ConnectionBrowser>, removed: &QStringList);

        #[qinvokable]
        fn wallet_reference_active(self: &ConnectionBrowser, reference: &QString) -> bool;

        #[qsignal]
        #[cxx_name = "openProfileLocalFolder"]
        fn open_profile_local_folder(self: Pin<&mut ConnectionBrowser>, path: &QString);

        #[qinvokable]
        fn set_connection_preferences(
            self: Pin<&mut ConnectionBrowser>,
            timeout: i32,
            retries: i32,
        );
        /// Sets the generic proxy for new connections. `kind` is 0 for none, 1 for HTTP,
        /// 2 for SOCKS 4, 3 for SOCKS 5 and 4 for SSH. Returns an error message, or an empty string.
        /// Invalid settings, and `kind` -1 while they load, make new connections fail.
        #[qinvokable]
        fn set_proxy(
            self: Pin<&mut ConnectionBrowser>,
            kind: i32,
            host: &QString,
            port: i32,
            user: &QString,
            password: &QString,
        ) -> QString;
        #[qinvokable]
        fn set_key_preferences(self: Pin<&mut ConnectionBrowser>, files: &QStringList, agent: bool);
        #[qinvokable]
        fn inspect_key_file(self: &ConnectionBrowser, file: &QUrl) -> QVariant;
        #[qinvokable]
        fn agent_available(self: &ConnectionBrowser) -> bool;
        #[qinvokable]
        fn set_log_timestamps(self: Pin<&mut ConnectionBrowser>, enabled: bool);
        /// Settings → Debug: 0 none to 4 debug, and the server's raw directory listings.
        #[qinvokable]
        fn set_debug_options(self: Pin<&mut ConnectionBrowser>, level: i32, raw_listing: bool);
        #[qinvokable]
        fn clear_message_log(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn review_host_keys(self: &ConnectionBrowser, directory: &QString) -> QVariant;
        #[qinvokable]
        fn preview_import(self: Pin<&mut ConnectionBrowser>, file: &QUrl) -> QStringList;
        #[qinvokable]
        fn commit_import(self: Pin<&mut ConnectionBrowser>, copies: bool) -> QString;
        #[qinvokable]
        fn initialize_sites(self: Pin<&mut ConnectionBrowser>, filename: &QString);
        #[qinvokable]
        fn save_bookmark(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            site: &QString,
            name: &QString,
            local: &QString,
            remote: &QString,
        ) -> QString;
        #[qinvokable]
        fn delete_bookmark(self: Pin<&mut ConnectionBrowser>, id: &QString) -> QString;
        #[qinvokable]
        fn save_site(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            parent: &QString,
            fields: &QStringList,
            key: &QUrl,
            auth_mode: i32,
            limit: i32,
        ) -> QString;
        #[qinvokable]
        fn save_site_folder(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            parent: &QString,
            name: &QString,
        ) -> QString;
        #[qinvokable]
        fn duplicate_site(self: Pin<&mut ConnectionBrowser>, id: &QString) -> QString;
        #[qinvokable]
        fn delete_site(self: Pin<&mut ConnectionBrowser>, id: &QString) -> bool;
        #[qinvokable]
        fn clear_recent_sites(self: Pin<&mut ConnectionBrowser>);
        /// Removes all sites, folders and bookmarks; returns the site count, or -1 on error.
        #[qinvokable]
        fn clear_sites(self: Pin<&mut ConnectionBrowser>) -> i32;
        /// Forgets the last connection used by Reconnect, unless it is still in use.
        #[qinvokable]
        fn forget_reconnect(self: Pin<&mut ConnectionBrowser>);
        /// Removes every queue entry that is not transferring; returns how many active ones remain.
        #[qinvokable]
        fn clear_queue(self: Pin<&mut ConnectionBrowser>) -> i32;
        #[qinvokable]
        fn export_queue(
            self: &ConnectionBrowser,
            destination: &QUrl,
            rows: &QList_QVariant,
        ) -> QString;
        #[qinvokable]
        fn save_tabs(self: &ConnectionBrowser, rows: &QList_QVariant) -> QString;
        #[qinvokable]
        fn restore_tabs(
            self: &ConnectionBrowser,
            saved: &QString,
            last: &QString,
            restore: bool,
            reconnect: bool,
            manager: bool,
        ) -> QVariant;
        #[qsignal]
        #[cxx_name = "transferCompleted"]
        fn transfer_completed(
            self: Pin<&mut ConnectionBrowser>,
            direction: &QString,
            serial: i32,
            job: &QString,
        );
        #[qsignal]
        #[cxx_name = "editReady"]
        fn edit_ready(self: Pin<&mut ConnectionBrowser>, path: &QString);
        #[qsignal]
        #[cxx_name = "editUploaded"]
        fn edit_uploaded(self: Pin<&mut ConnectionBrowser>, name: &QString);
        #[qsignal]
        #[cxx_name = "discardEdit"]
        fn discard_edit(self: Pin<&mut ConnectionBrowser>, path: &QString);
        #[qsignal]
        #[cxx_name = "editPromptReady"]
        fn edit_prompt_ready(self: Pin<&mut ConnectionBrowser>);
        /// Returns edit ID, download job ID and local path as separate fields.
        #[qinvokable]
        unsafe fn edit_remote_file(
            self: Pin<&mut ConnectionBrowser>,
            tab: *mut ConnectionBrowser,
            id: &QString,
            directory: &QString,
        ) -> QVariant;
        #[qinvokable]
        fn edited_file_changed(self: Pin<&mut ConnectionBrowser>, path: &QString);
        #[qinvokable]
        fn edit_prompt(self: &ConnectionBrowser) -> QVariant;
        #[qinvokable]
        fn upload_edited_file(
            self: Pin<&mut ConnectionBrowser>,
            edit: &QString,
            finish: bool,
        ) -> QString;
        #[qinvokable]
        fn decline_edit(self: Pin<&mut ConnectionBrowser>, edit: &QString, finish: bool);
        #[qinvokable]
        fn current_site(self: &ConnectionBrowser) -> QVariant;
        #[qinvokable]
        fn connect_site(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            trust_directory: &QString,
        ) -> bool;

        #[qinvokable]
        fn connect_to(
            self: Pin<&mut ConnectionBrowser>,
            address: &QString,
            user: &QString,
            port: &QString,
            key_file: &QUrl,
            use_key: bool,
            password: &QString,
            trust_directory: &QString,
        );
        #[qinvokable]
        fn reconnect(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn cancel(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn disconnect(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn accept_host(self: Pin<&mut ConnectionBrowser>, trust: bool, save: bool);
        #[qinvokable]
        fn replace_host(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn submit_secret(self: Pin<&mut ConnectionBrowser>, secret: &QString, remember: bool);
        #[qinvokable]
        fn submit_wallet_secret(
            self: Pin<&mut ConnectionBrowser>,
            ticket: &QString,
            secret: &QString,
        ) -> bool;
        #[qinvokable]
        fn navigate(self: Pin<&mut ConnectionBrowser>, path: &QString);
        #[qinvokable]
        fn enter_directory(self: Pin<&mut ConnectionBrowser>, entry_id: &QString);
        #[qinvokable]
        fn resolve_link(self: Pin<&mut ConnectionBrowser>, id: &QString, preview: bool);
        #[qinvokable]
        fn log_local_message(self: Pin<&mut ConnectionBrowser>, message: &QString);
        #[qsignal]
        #[cxx_name = "linkResolved"]
        fn link_resolved(self: Pin<&mut ConnectionBrowser>, id: &QString, folder: bool);
        #[qinvokable]
        fn toggle_tree_folder(self: Pin<&mut ConnectionBrowser>, node_id: &QString);
        #[qinvokable]
        fn open_tree_folder(self: Pin<&mut ConnectionBrowser>, node_id: &QString);
        #[qinvokable]
        fn create_directory(self: Pin<&mut ConnectionBrowser>, revision: &QString, name: &QString);
        #[qinvokable]
        fn rename_entry(self: Pin<&mut ConnectionBrowser>, entry_id: &QString, name: &QString);
        #[qinvokable]
        fn delete_entries(self: Pin<&mut ConnectionBrowser>, entry_ids: &QStringList);
        #[qinvokable]
        fn refresh(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn set_show_hidden(self: Pin<&mut ConnectionBrowser>, show: bool);

        #[qinvokable]
        fn initialize_queue(self: Pin<&mut ConnectionBrowser>, directory: &QString);
        #[qinvokable]
        unsafe fn attach_session(
            self: Pin<&mut ConnectionBrowser>,
            tab: *mut ConnectionBrowser,
            id: i32,
        );
        #[qinvokable]
        fn detach_session(self: Pin<&mut ConnectionBrowser>, id: i32);
        #[qinvokable]
        unsafe fn queue_selection(
            self: Pin<&mut ConnectionBrowser>,
            tab: *mut ConnectionBrowser,
            local: *mut LocalBrowser,
            ids: &QStringList,
            external: bool,
            upload: bool,
            start: bool,
        );
        #[qinvokable]
        fn stop_transfers(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn process_queue(self: Pin<&mut ConnectionBrowser>, processing: bool);
        #[qinvokable]
        fn sample_transfer_progress(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn apply_transfer_settings(
            self: Pin<&mut ConnectionBrowser>,
            transfers: i32,
            uploads: i32,
            downloads: i32,
            upload_action: &QString,
            download_action: &QString,
        );
        /// Speed limits in KiB/s, burst tolerance 0–2, the character that replaces invalid
        /// ones in downloaded names, and preallocation.
        #[qinvokable]
        fn apply_transfer_options(
            self: Pin<&mut ConnectionBrowser>,
            speed_limits: bool,
            download_kib: i32,
            upload_kib: i32,
            burst: i32,
            replacement: &QString,
            preallocate: bool,
        );
        /// Show each transfer's speed over the last two seconds instead of its average.
        #[qinvokable]
        fn set_momentary_speed(self: Pin<&mut ConnectionBrowser>, momentary: bool);
        #[qinvokable]
        fn cancel_transfer(self: Pin<&mut ConnectionBrowser>, id: &QString);
        #[qinvokable]
        fn retry_transfer(self: Pin<&mut ConnectionBrowser>, id: &QString);
        #[qinvokable]
        fn resume_transfer(self: Pin<&mut ConnectionBrowser>, id: &QString);
        #[qinvokable]
        fn set_transfer_conflict_action(
            self: Pin<&mut ConnectionBrowser>,
            ids: &QStringList,
            action: &QString,
        );
        #[qinvokable]
        fn set_transfer_priorities(
            self: Pin<&mut ConnectionBrowser>,
            ids: &QStringList,
            level: &QString,
        );
        #[qinvokable]
        fn remove_transfers(self: Pin<&mut ConnectionBrowser>, ids: &QStringList);
        #[qinvokable]
        fn stop_and_remove_all(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn requeue_transfers(self: Pin<&mut ConnectionBrowser>, ids: &QStringList);
        #[qinvokable]
        fn set_auto_remove_successful(self: Pin<&mut ConnectionBrowser>, enabled: bool);
        #[qsignal]
        #[cxx_name = "queueFinished"]
        fn queue_finished(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn resolve_transfer(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            action: &QString,
            name: &QString,
            apply_batch: bool,
        );
        #[qinvokable]
        fn resolve_transfer_always(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            action: &QString,
            name: &QString,
            queue_only: bool,
            direction_only: bool,
        );

        #[qobject]
        #[qml_element]
        #[qproperty(QString, path)]
        #[qproperty(QString, tree_path, cxx_name = "treePath")]
        #[qproperty(bool, keep_link_paths, cxx_name = "keepLinkPaths")]
        #[qproperty(QString, status)]
        #[qproperty(bool, busy)]
        #[qproperty(QString, listing)]
        #[qproperty(QString, revision)]
        type LocalBrowser = super::LocalBrowserRust;

        #[qsignal]
        #[cxx_name = "entryChanged"]
        fn local_entry_changed(self: Pin<&mut LocalBrowser>, id: &QString);
        #[qsignal]
        #[cxx_name = "linkResolved"]
        fn local_link_resolved(self: Pin<&mut LocalBrowser>, id: &QString, folder: bool);
        #[qsignal]
        #[cxx_name = "linkMessage"]
        fn local_link_message(self: Pin<&mut LocalBrowser>, message: &QString);
        #[qinvokable]
        fn resolve_link(self: Pin<&mut LocalBrowser>, id: &QString, preview: bool);

        #[qinvokable]
        fn navigate(self: Pin<&mut LocalBrowser>, path: &QString);
        #[qinvokable]
        fn enter_directory(self: Pin<&mut LocalBrowser>, entry_id: &QString);
        #[qinvokable]
        fn refresh(self: Pin<&mut LocalBrowser>);
        #[qinvokable]
        fn set_show_hidden(self: Pin<&mut LocalBrowser>, show: bool);
        #[qinvokable]
        fn create_directory(self: Pin<&mut LocalBrowser>, revision: &QString, name: &QString);
        #[qinvokable]
        fn rename_entry(self: Pin<&mut LocalBrowser>, entry_id: &QString, name: &QString);
        #[qinvokable]
        fn delete_entries(self: Pin<&mut LocalBrowser>, entry_ids: &QStringList);
        /// The full path of a regular file in the listing, for View/Edit; empty otherwise.
        #[qinvokable]
        fn file_path(self: &LocalBrowser, entry_id: &QString) -> QString;
    }

    impl cxx_qt::Threading for ConnectionBrowser {}
    impl cxx_qt::Threading for LocalBrowser {}
}

use fileclaw_core::sites::ConnectionOptions;
/// Server passwords kept in memory until the app closes, shared by every tab. Each is
/// keyed by the server's address, the user and the verified host key, so a password is
/// never sent to a server whose key changed.
mod remembered {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use fileclaw_sftp::browser::Endpoint;

    fn passwords() -> &'static Mutex<HashMap<String, String>> {
        static PASSWORDS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        PASSWORDS.get_or_init(Default::default)
    }

    pub fn key(endpoint: &Endpoint, fingerprint: &str) -> String {
        format!("{}\n{}\n{fingerprint}", endpoint.user(), endpoint.address())
    }

    pub fn get(endpoint: &Endpoint, fingerprint: &str) -> Option<String> {
        passwords()
            .lock()
            .ok()?
            .get(&key(endpoint, fingerprint))
            .cloned()
    }

    pub fn store(key: String, password: String) {
        if let Ok(mut passwords) = passwords().lock() {
            passwords.insert(key, password);
        }
    }

    pub fn forget(endpoint: &Endpoint, fingerprint: &str) {
        if let Ok(mut passwords) = passwords().lock() {
            passwords.remove(&key(endpoint, fingerprint));
        }
    }

    pub fn clear() {
        if let Ok(mut passwords) = passwords().lock() {
            passwords.clear();
        }
    }
}

pub struct ConnectionBrowserRust {
    bookmark_rows: QVariant,
    site_rows: QVariant,
    recent_sites: QVariant,
    site_error: QString,
    sites_ready: bool,
    site_file: Option<PathBuf>,
    import: Option<sites::Preview>,
    active_site_limit: Option<i32>,
    status: QString,
    message_log: QString,
    diagnostic_log: QString,
    last_saved_site: QString,
    log_timestamps: bool,
    dial_options: DialOptions,
    key_preferences: KeyPreferences,
    remote_path: QString,
    host_prompt: QString,
    saved_host_fingerprint: QString,
    host_prompt_proxy: bool,
    secret_prompt: QString,
    secret_details: QVariant,
    wallet_id: QString,
    wallet_scope: QString,
    secret_ticket: QString,
    wallet_retry: bool,
    wallet_cleanup: QStringList,
    busy: bool,
    mutating: bool,
    connected: bool,
    can_reconnect: bool,
    listing: QString,
    tree_rows: QVariant,
    revision: QString,
    /// Message log lines: time, the label of a debug line (none for status and errors), text.
    messages: VecDeque<(String, Option<&'static str>, String)>,
    /// Created on the first connection, with the thread its lines are delivered on.
    trace: Option<Trace>,
    debug_level: u8,
    raw_listing: bool,
    request: u64,
    task: Option<JoinHandle<()>>,
    session: Option<Arc<BrowserSession>>,
    last_connection: Option<ConnectionOptions>,
    host_answer: Option<oneshot::Sender<TrustDecision>>,
    secret_answer: Option<oneshot::Sender<Option<Secret>>>,
    /// The verified host key of the server asking for a password, for remembering it.
    secret_fingerprint: Option<String>,
    /// A password to remember once this connection logs in: its key and value.
    pending_remember: Option<(String, String)>,
    /// The server rejected the remembered password it was sent.
    remembered_rejected: bool,
    current_path: RemotePath,
    entries: Snapshot<RemotePath>,
    // Available only while dispatching the explicit activation, never for rename/delete.
    active_link: Option<(QString, LinkTarget)>,
    tree: RemoteTree,
    tree_reads: Arc<Semaphore>,
    show_hidden: bool,
    /// Enter links to folders under their own name, not at their target.
    keep_link_paths: bool,
    transfers: transfers::Queue,
    transfer_rows: QVariant,
    queued_transfers: QVariant,
    failed_transfers: QVariant,
    successful_transfers: QVariant,
    queue_ready: bool,
    transfer_error: QString,
    transfer_limit: i32,
    upload_limit: i32,
    download_limit: i32,
    upload_conflict_action: QString,
    download_conflict_action: QString,
    speed_limits: bool,
    download_speed_limit: i32,
    upload_speed_limit: i32,
    burst_tolerance: i32,
    invalid_replacement: QString,
    preallocate: bool,
    transfers_running: bool,
    processing: bool,
    edited_names: QStringList,
}

impl ConnectionBrowserRust {
    fn remote_source(&self, id: &QString) -> anyhow::Result<(RemotePath, EntryKind, Option<u64>)> {
        let entry = self.entries.entry(id)?;
        if entry.kind == EntryKind::Link {
            let Some((_, target)) = self.active_link.as_ref().filter(|(link, _)| link == id) else {
                anyhow::bail!("Open the symbolic link to resolve its target");
            };
            return Ok((target.path.clone(), target.kind, target.size));
        }
        Ok((self.current_path.join(&entry.name), entry.kind, entry.size))
    }
}

impl Default for ConnectionBrowserRust {
    fn default() -> Self {
        let entries = Snapshot::default();
        let current_path = RemotePath::from(".");
        let mut tree = RemoteTree::default();
        Self {
            bookmark_rows: QVariant::default(),
            site_rows: QVariant::default(),
            recent_sites: QVariant::default(),
            site_error: QString::default(),
            sites_ready: false,
            site_file: None,
            import: None,
            active_site_limit: None,
            status: QString::from("Disconnected"),
            message_log: QString::default(),
            diagnostic_log: QString::default(),
            last_saved_site: QString::default(),
            log_timestamps: false,
            dial_options: DialOptions::default(),
            key_preferences: KeyPreferences::default(),
            remote_path: QString::default(),
            host_prompt: QString::default(),
            saved_host_fingerprint: QString::default(),
            host_prompt_proxy: false,
            secret_prompt: QString::default(),
            secret_details: QVariant::default(),
            wallet_id: QString::default(),
            wallet_scope: QString::default(),
            secret_ticket: QString::default(),
            wallet_retry: false,
            wallet_cleanup: QStringList::default(),
            busy: false,
            mutating: false,
            connected: false,
            can_reconnect: false,
            listing: QString::default(),
            tree_rows: tree.rows(&current_path),
            revision: entries.revision(),
            messages: VecDeque::new(),
            trace: None,
            debug_level: 0,
            raw_listing: false,
            request: 0,
            task: None,
            session: None,
            last_connection: None,
            host_answer: None,
            secret_answer: None,
            secret_fingerprint: None,
            pending_remember: None,
            remembered_rejected: false,
            current_path,
            entries,
            active_link: None,
            tree,
            tree_reads: Arc::new(Semaphore::new(2)),
            show_hidden: false,
            keep_link_paths: false,
            transfers: transfers::Queue::default(),
            transfer_rows: QVariant::default(),
            queued_transfers: QVariant::default(),
            failed_transfers: QVariant::default(),
            successful_transfers: QVariant::default(),
            queue_ready: false,
            transfer_error: QString::default(),
            transfer_limit: 1,
            upload_limit: 1,
            download_limit: 1,
            upload_conflict_action: QString::from("ask"),
            download_conflict_action: QString::from("ask"),
            speed_limits: false,
            download_speed_limit: 1000,
            upload_speed_limit: 100,
            burst_tolerance: 0,
            invalid_replacement: QString::from("_"),
            preallocate: false,
            transfers_running: false,
            processing: false,
            edited_names: QStringList::default(),
        }
    }
}

impl Drop for ConnectionBrowserRust {
    fn drop(&mut self) {
        self.transfers.cancel_active();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

static RUNTIME: OnceLock<std::io::Result<Runtime>> = OnceLock::new();

fn runtime() -> std::io::Result<&'static Runtime> {
    RUNTIME
        .get_or_init(|| {
            Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|error| std::io::Error::other(error.to_string()))
}

impl ffi::ConnectionBrowser {
    fn connect_to(
        self: Pin<&mut Self>,
        address: &QString,
        user: &QString,
        port: &QString,
        key_file: &QUrl,
        use_key: bool,
        password: &QString,
        trust_directory: &QString,
    ) {
        if *self.mutating() {
            return;
        }
        let endpoint =
            match Endpoint::parse(&address.to_string(), &user.to_string(), &port.to_string()) {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    self.report(format!("Error · {error}"));
                    return;
                }
            };
        let authentication = if use_key {
            let Some(path) = key_file.to_local_file().filter(|path| !path.is_empty()) else {
                self.report("Error · Select a local private key file");
                return;
            };
            Authentication::KeyFile(PathBuf::from(path.to_string()))
        } else {
            Authentication::Password
        };
        let trust_directory = trust_directory.to_string();
        if trust_directory.is_empty() {
            self.report("Error · The application configuration directory is unavailable");
            return;
        }
        let options = ConnectionOptions {
            endpoint,
            authentication,
            trust_directory: PathBuf::from(trust_directory),
            remote_start: RemotePath::from("."),
            local_start: String::new(),
            site_limit: None,
            remember_recent: true,
            profile_id: None,
            wallet_id: None,
        };
        // Keep the one-shot password out of reconnect options and recent sites.
        let password = (!use_key && !password.is_empty()).then(|| password.to_string());
        self.begin_connection(options, password);
    }

    fn begin_connection(
        mut self: Pin<&mut Self>,
        options: ConnectionOptions,
        password: Option<String>,
    ) {
        self.as_mut().rust_mut().last_connection = Some(options.clone());
        self.as_mut().set_can_reconnect(true);
        self.start_connection(options, password);
    }

    fn forget_reconnect(mut self: Pin<&mut Self>) {
        // Passwords remembered until the app closes go too, for every tab.
        remembered::clear();
        // A live or starting connection still needs its options; forget it once it ends.
        if *self.connected() || *self.busy() {
            return;
        }
        self.as_mut().rust_mut().last_connection = None;
        self.set_can_reconnect(false);
    }

    fn reconnect(self: Pin<&mut Self>) {
        if let Some(options) = self.rust().last_connection.clone() {
            self.start_connection(options, None);
        }
    }

    fn start_connection(
        mut self: Pin<&mut Self>,
        options: ConnectionOptions,
        mut password: Option<String>,
    ) {
        if *self.mutating() {
            return;
        }
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(error) => {
                self.report(format!("Error · Could not start background work: {error}"));
                return;
            }
        };
        self.as_mut().disconnect_session();
        self.as_mut().set_busy(true);
        let via = match self.rust().dial_options.proxy() {
            Some(proxy) => format!(" through the proxy at {}", proxy.address()),
            None => String::new(),
        };
        self.as_mut()
            .report(format!("Connecting to {}{via}", options.endpoint.address()));
        let request = self.rust().request;
        // An SSH proxy without a password logs in with the agent and key files from Settings.
        let dial = self
            .rust()
            .dial_options
            .clone()
            .with_proxy_keys(self.rust().key_preferences.clone())
            .with_trace(self.as_mut().trace());
        let keys = if password.is_some() || options.wallet_id.is_some() {
            KeyPreferences::default()
        } else {
            self.rust().key_preferences.clone()
        };
        let qt_thread = self.qt_thread();
        let task = runtime.spawn(async move {
            let (prompt_tx, mut prompt_rx) = mpsc::unbounded_channel();
            let connection = BrowserSession::connect_with_keys(
                options.endpoint.clone(),
                options.authentication.clone(),
                options.trust_directory.clone(),
                prompt_tx,
                dial,
                keys,
            );
            tokio::pin!(connection);
            let mut used_remembered: Option<String> = None;
            let result = loop {
                tokio::select! {
                    result = &mut connection => break result,
                    Some(prompt) = prompt_rx.recv() => {
                        // Only the verified session can request its first password.
                        let prompt = match prompt {
                            Prompt::Secret { is_passphrase: false, retry: false, answer, .. }
                                if password.is_some() => {
                                let _ = answer.send(password.take().map(|value| Secret { value, from_wallet: false }));
                                continue;
                            }
                            // A password remembered until the app closes. Sent as if it came from
                            // the password storage, so a rejection asks again instead of failing.
                            Prompt::Secret { is_passphrase: false, retry: false, verified_fingerprint: Some(fingerprint), answer, .. }
                                if options.wallet_id.is_none()
                                    && remembered::get(&options.endpoint, &fingerprint).is_some() => {
                                let value = remembered::get(&options.endpoint, &fingerprint).unwrap_or_default();
                                used_remembered = Some(fingerprint);
                                let _ = answer.send(Some(Secret { value, from_wallet: true }));
                                continue;
                            }
                            other => other,
                        };
                        let rejected = matches!(prompt, Prompt::Secret { retry: true, .. })
                            && used_remembered.take().is_some_and(|fingerprint| {
                                remembered::forget(&options.endpoint, &fingerprint);
                                true
                            });
                        let _ = qt_thread.queue(move |mut object| {
                            if object.rust().request == request {
                                object.as_mut().rust_mut().remembered_rejected = rejected;
                                object.show_prompt(prompt);
                            }
                        });
                    }
                }
            };
            let _ = qt_thread.queue(move |mut object| {
                if object.rust().request != request {
                    return;
                }
                if let Some((key, value)) = object.as_mut().rust_mut().pending_remember.take()
                    && result.is_ok()
                {
                    remembered::store(key, value);
                }
                let ticket = object.secret_ticket().clone();
                if !ticket.is_empty() {
                    let may_store =
                        result.is_ok() && object.wallet_reference_active(object.wallet_id());
                    object.as_mut().authentication_finished(&ticket, may_store);
                }
                object.as_mut().finish_request();
                match result {
                    Ok(session) => {
                        object.as_mut().rust_mut().session = Some(Arc::new(session));
                        object.as_mut().rust_mut().active_site_limit = options.site_limit;

                        object.as_mut().report("Connected");
                        if let Some(id) = options.profile_id {
                            object
                                .as_mut()
                                .set_last_saved_site(QString::from(id.to_string()));
                        } else {
                            object.as_mut().set_last_saved_site(QString::default());
                        }
                        object.as_mut().set_connected(true);
                        if options.remember_recent {
                            object.as_mut().remember_quickconnect(&options);
                        }
                        if !options.local_start.is_empty() {
                            object
                                .as_mut()
                                .open_profile_local_folder(&QString::from(options.local_start));
                        }

                        object.load(options.remote_start);
                    }
                    Err(error) => object.report(format!("Error · {error:#}")),
                }
            });
        });
        self.rust_mut().task = Some(task);
    }

    fn show_prompt(mut self: Pin<&mut Self>, prompt: Prompt) {
        match prompt {
            Prompt::HostKey {
                address,
                algorithm,
                fingerprint,
                saved_fingerprint,
                proxy,
                answer,
            } => {
                self.as_mut().rust_mut().host_answer = Some(answer);
                self.as_mut().report(match (proxy, saved_fingerprint.is_some()) {
                    (false, true) => "Host key changed · Authentication blocked pending verification",
                    (false, false) => "Waiting for host verification",
                    (true, true) => "SSH proxy host key changed · Authentication blocked pending verification",
                    (true, false) => "Waiting for SSH proxy host verification",
                });
                self.as_mut().set_host_prompt_proxy(proxy);
                self.as_mut().set_saved_host_fingerprint(QString::from(
                    saved_fingerprint.unwrap_or_default(),
                ));
                self.set_host_prompt(QString::from(format!(
                    "{address}\n{algorithm}\n{fingerprint}"
                )));
            }
            Prompt::Secret {
                is_passphrase: _,
                key_name,
                verified_fingerprint,
                retry,
                answer,
            } => {
                let ticket = uuid::Uuid::new_v4().to_string();
                let wallet = self.rust().last_connection.as_ref().and_then(|options| {
                    let id = QString::from(options.wallet_id?.to_string());
                    let fingerprint = verified_fingerprint.as_ref()?;
                    if !self.wallet_reference_active(&id) {
                        return None;
                    }
                    let scope = serde_json::to_string(&(&options.endpoint, fingerprint)).ok()?;
                    Some((id, QString::from(scope)))
                });
                let (wallet_id, wallet_scope) = wallet.unwrap_or_default();
                self.as_mut().set_wallet_id(wallet_id);
                self.as_mut().set_wallet_scope(wallet_scope);
                self.as_mut().set_wallet_retry(retry);
                self.as_mut().set_secret_ticket(QString::from(ticket));
                self.as_mut().rust_mut().secret_answer = Some(answer);
                self.as_mut().report("Waiting for credentials");
                // What the dialog shows: the server, and the key file for a passphrase.
                let mut details = QMap::<QMapPair_QString_QVariant>::default();
                if let Some(options) = self.rust().last_connection.as_ref() {
                    let endpoint = &options.endpoint;
                    for (key, value) in [
                        ("host", endpoint.host().to_owned()),
                        ("user", endpoint.user().to_owned()),
                        (
                            "siteId",
                            options
                                .profile_id
                                .map(|id| id.to_string())
                                .unwrap_or_default(),
                        ),
                    ] {
                        details.insert(QString::from(key), QVariant::from(&QString::from(value)));
                    }
                    details.insert(
                        QString::from("port"),
                        QVariant::from(&i32::from(endpoint.port())),
                    );
                }
                let rejected = std::mem::take(&mut self.as_mut().rust_mut().remembered_rejected);
                details.insert(
                    QString::from("rememberedRejected"),
                    QVariant::from(&rejected),
                );
                // Only server passwords outside the password storage can be remembered.
                let rememberable = key_name.is_none()
                    && verified_fingerprint.is_some()
                    && self
                        .rust()
                        .last_connection
                        .as_ref()
                        .is_some_and(|options| options.wallet_id.is_none());
                details.insert(QString::from("canRemember"), QVariant::from(&rememberable));
                self.as_mut().rust_mut().secret_fingerprint = if rememberable {
                    verified_fingerprint.clone()
                } else {
                    None
                };
                details.insert(
                    QString::from("keyName"),
                    QVariant::from(&QString::from(key_name.clone().unwrap_or_default())),
                );
                self.as_mut().set_secret_details(QVariant::from(&details));
                self.set_secret_prompt(QString::from(match key_name {
                    Some(name) => format!("Passphrase for {name}"),
                    None => "SFTP password".to_owned(),
                }));
            }
            Prompt::Authenticating => self.report("Authenticating"),
        }
    }

    fn accept_host(self: Pin<&mut Self>, trust: bool, save: bool) {
        let decision = match (trust, save) {
            (false, _) => TrustDecision::Reject,
            (true, false) => TrustDecision::Once,
            (true, true) => TrustDecision::Save,
        };
        self.answer_host(decision);
    }

    fn replace_host(self: Pin<&mut Self>) {
        self.answer_host(TrustDecision::Replace);
    }

    fn answer_host(mut self: Pin<&mut Self>, decision: TrustDecision) {
        let answer = self.as_mut().rust_mut().host_answer.take();
        self.as_mut().set_host_prompt(QString::default());
        self.set_saved_host_fingerprint(QString::default());
        if let Some(answer) = answer {
            let _ = answer.send(decision);
        }
    }

    fn submit_secret(mut self: Pin<&mut Self>, secret: &QString, remember: bool) {
        let fingerprint = self.as_mut().rust_mut().secret_fingerprint.take();
        let pending = match (remember, fingerprint, self.rust().last_connection.as_ref()) {
            (true, Some(fingerprint), Some(options)) => Some((
                remembered::key(&options.endpoint, &fingerprint),
                secret.to_string(),
            )),
            _ => None,
        };
        self.as_mut().rust_mut().pending_remember = pending;
        self.answer_secret(secret, false);
    }

    fn submit_wallet_secret(self: Pin<&mut Self>, ticket: &QString, secret: &QString) -> bool {
        if self.secret_ticket() != ticket
            || self.rust().secret_answer.is_none()
            || *self.wallet_retry()
            || !self.wallet_reference_active(self.wallet_id())
        {
            return false;
        }
        self.answer_secret(secret, true);
        true
    }

    fn answer_secret(mut self: Pin<&mut Self>, secret: &QString, from_wallet: bool) {
        let answer = self.as_mut().rust_mut().secret_answer.take();
        if let Some(answer) = answer {
            let _ = answer.send(Some(Secret {
                value: secret.to_string(),
                from_wallet,
            }));
        }
        self.set_secret_prompt(QString::default());
    }

    fn cancel(mut self: Pin<&mut Self>) {
        if *self.mutating() {
            return;
        }
        self.as_mut().abort_request();
        self.report("Cancelled");
    }

    fn disconnect(mut self: Pin<&mut Self>) {
        if *self.mutating() {
            return;
        }
        self.as_mut().disconnect_session();
        self.report("Disconnected");
    }

    fn disconnect_session(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().active_site_limit = None;
        self.as_mut().abort_request();
        // The global queue retains the session until its workers finish cancellation.
        self.as_mut().rust_mut().session = None;
        self.as_mut().rust_mut().current_path = RemotePath::from(".");
        self.as_mut().rust_mut().entries.replace(Vec::new());
        {
            let mut state = self.as_mut().rust_mut();
            state.tree.clear();
            state.tree_reads = Arc::new(Semaphore::new(2));
        }
        self.as_mut().set_remote_path(QString::default());
        self.as_mut().publish_rows();
        self.as_mut().publish_tree();
        self.set_connected(false);
    }

    fn abort_request(mut self: Pin<&mut Self>) {
        let ticket = self.secret_ticket().clone();
        if !ticket.is_empty() {
            self.as_mut().authentication_finished(&ticket, false);
        }
        let mut state = self.as_mut().rust_mut();
        state.request += 1;
        if let Some(task) = state.task.take() {
            task.abort();
        }
        self.finish_request();
    }

    fn finish_request(mut self: Pin<&mut Self>) {
        let mut state = self.as_mut().rust_mut();
        state.task = None;
        state.host_answer = None;
        state.secret_answer = None;
        self.as_mut().set_host_prompt(QString::default());
        self.as_mut().set_saved_host_fingerprint(QString::default());
        self.as_mut().set_secret_prompt(QString::default());
        self.as_mut().set_secret_ticket(QString::default());
        self.as_mut().set_wallet_id(QString::default());
        self.as_mut().set_wallet_scope(QString::default());
        self.as_mut().set_wallet_retry(false);
        self.set_busy(false);
    }

    fn log_local_message(self: Pin<&mut Self>, message: &QString) {
        self.append_message(message.to_string());
    }

    fn report(mut self: Pin<&mut Self>, message: impl Into<String>) {
        let message = self.as_mut().append_message(message);
        self.set_status(QString::from(message));
    }

    fn append_message(mut self: Pin<&mut Self>, message: impl Into<String>) -> String {
        let message: String = message
            .into()
            .chars()
            .filter(|c| !c.is_control())
            .take(640)
            .collect();
        self.as_mut().push_message(None, message.clone());
        self.publish_log();
        message
    }

    fn review_host_keys(&self, directory: &QString) -> QVariant {
        let directory = PathBuf::from(directory.to_string());
        let mut result = QMap::<QMapPair_QString_QVariant>::default();
        let mut rows = QList::<QVariant>::default();
        let notice = if !directory.is_absolute() {
            "The host-key configuration directory is unavailable".to_owned()
        } else {
            match fileclaw_sftp::browser::saved_host_keys(&directory) {
                Ok((keys, unreadable)) => {
                    for key in keys {
                        let mut row = QMap::<QMapPair_QString_QVariant>::default();
                        for (name, value) in [
                            ("address", key.address),
                            ("algorithm", key.algorithm),
                            ("fingerprint", key.fingerprint),
                        ] {
                            row.insert(QString::from(name), QVariant::from(&QString::from(value)));
                        }
                        rows.append(QVariant::from(&row));
                    }
                    if unreadable > 0 {
                        format!("Unreadable host-key entries: {unreadable}")
                    } else {
                        String::new()
                    }
                }
                Err(error) => format!("{error:#}"),
            }
        };
        result.insert(QString::from("rows"), QVariant::from(&rows));
        result.insert(
            QString::from("notice"),
            QVariant::from(&QString::from(notice)),
        );
        QVariant::from(&result)
    }

    fn set_key_preferences(self: Pin<&mut Self>, files: &QStringList, agent: bool) {
        self.rust_mut().key_preferences = KeyPreferences {
            files: files
                .iter()
                .filter_map(|url| QUrl::from(url).to_local_file())
                .map(|path| PathBuf::from(path.to_string()))
                .filter(|path| path.is_absolute())
                .collect(),
            agent_socket: std::env::var_os("SSH_AUTH_SOCK")
                .filter(|value| agent && !value.is_empty())
                .map(PathBuf::from),
        };
    }

    fn agent_available(&self) -> bool {
        use std::os::unix::fs::FileTypeExt;
        std::env::var_os("SSH_AUTH_SOCK")
            .is_some_and(|path| std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket()))
    }

    fn inspect_key_file(&self, file: &QUrl) -> QVariant {
        let mut row = QMap::<QMapPair_QString_QVariant>::default();
        let mut put = |name: &str, value: String| {
            row.insert(QString::from(name), QVariant::from(&QString::from(value)));
        };
        let path = file.to_local_file().map(|p| PathBuf::from(p.to_string()));
        if let Some(path) = path.filter(|path| path.is_absolute()) {
            put("path", path.display().to_string());
            match fileclaw_sftp::browser::inspect_private_key(&path) {
                Ok(info) => {
                    put("algorithm", info.algorithm);
                    put("comment", info.comment);
                    put("fingerprint", info.fingerprint);
                }
                Err(error) => put("error", format!("{error:#}")),
            }
        } else {
            put("error", "Choose a local private key file".into());
        }
        QVariant::from(&row)
    }

    fn push_message(self: Pin<&mut Self>, label: Option<&'static str>, text: String) {
        let mut state = self.rust_mut();
        // Debug output needs room; normally the last 80 messages are enough.
        let limit = if state.debug_level > 0 || state.raw_listing {
            1000
        } else {
            80
        };
        while state.messages.len() >= limit {
            state.messages.pop_front();
        }
        let time = QDateTime::current_date_time().time();
        let timestamp = format!(
            "{:02}:{:02}:{:02}",
            time.hour(),
            time.minute(),
            time.second()
        );
        state.messages.push_back((timestamp, label, text));
    }

    fn clear_message_log(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().messages.clear();
        self.publish_log();
    }

    fn set_debug_options(mut self: Pin<&mut Self>, level: i32, raw_listing: bool) {
        let level = level.clamp(0, 4) as u8;
        self.as_mut().rust_mut().debug_level = level;
        self.as_mut().rust_mut().raw_listing = raw_listing;
        let trace = self.as_mut().trace();
        trace.set_level(level);
        trace.set_raw_listing(raw_listing);
    }

    /// This tab's trace. Lines from the engine are collected and added to the log together, so
    /// a burst of debug output updates the log once.
    fn trace(mut self: Pin<&mut Self>) -> Trace {
        if let Some(trace) = &self.rust().trace {
            return trace.clone();
        }
        let qt_thread = self.qt_thread();
        let pending: Arc<std::sync::Mutex<Vec<(&'static str, String)>>> = Arc::default();
        let trace = Trace::new(move |_level: Level, label, text| {
            let Ok(mut lines) = pending.lock() else {
                return;
            };
            lines.push((label, text));
            if lines.len() > 1 {
                return;
            }
            let pending = pending.clone();
            let _ = qt_thread.queue(move |mut object| {
                let lines = pending
                    .lock()
                    .map(|mut lines| std::mem::take(&mut *lines))
                    .unwrap_or_default();
                for (label, text) in lines {
                    let text: String = text.chars().filter(|c| !c.is_control()).take(640).collect();
                    object.as_mut().push_message(Some(label), text);
                }
                object.publish_log();
            });
        });
        trace.set_level(self.rust().debug_level);
        trace.set_raw_listing(self.rust().raw_listing);
        self.as_mut().rust_mut().trace = Some(trace.clone());
        trace
    }

    fn set_log_timestamps(mut self: Pin<&mut Self>, enabled: bool) {
        self.as_mut().rust_mut().log_timestamps = enabled;
        self.publish_log();
    }

    fn set_connection_preferences(self: Pin<&mut Self>, timeout: i32, retries: i32) {
        match DialOptions::new(timeout, retries) {
            Ok(options) => {
                let options = options.with_proxy_of(&self.rust().dial_options);
                self.rust_mut().dial_options = options;
            }
            Err(error) => self.report(format!("Error · {error:#}")),
        }
    }

    fn set_proxy(
        mut self: Pin<&mut Self>,
        kind: i32,
        host: &QString,
        port: i32,
        user: &QString,
        password: &QString,
    ) -> QString {
        let kind = match kind {
            -1 => Err(anyhow::anyhow!("The proxy password is still loading")),
            0 => Ok(None),
            1 => Ok(Some(ProxyKind::Http)),
            2 => Ok(Some(ProxyKind::Socks4)),
            3 => Ok(Some(ProxyKind::Socks5)),
            4 => Ok(Some(ProxyKind::Ssh)),
            _ => Err(anyhow::anyhow!("Unknown proxy type")),
        };
        let proxy = kind.and_then(|kind| {
            kind.map(|kind| {
                Proxy::new(
                    kind,
                    &host.to_string(),
                    port,
                    &user.to_string(),
                    &password.to_string(),
                )
            })
            .transpose()
        });
        let current = self.rust().dial_options.clone();
        let (options, message) = match proxy {
            Ok(proxy) => (current.with_proxy(proxy), QString::default()),
            Err(error) => {
                let message = format!("{error:#}");
                (
                    current.with_proxy_error(message.clone()),
                    QString::from(message),
                )
            }
        };
        self.as_mut().rust_mut().dial_options = options;
        message
    }

    fn publish_log(mut self: Pin<&mut Self>) {
        let state = self.rust();
        let format = |time: &str, message: &str| {
            if state.log_timestamps {
                format!("[{time}] {message}")
            } else {
                message.to_owned()
            }
        };
        let mut log = Vec::new();
        let mut diagnostic = Vec::new();
        for (time, label, message) in &state.messages {
            if let Some(label) = label {
                // Debug lines stay out of the redacted diagnostics.
                log.push(format(time, &format!("{label:<10}{message}")));
                continue;
            }
            let line = match message.strip_prefix("Error · ") {
                Some(reason) => format!("Error:    {reason}"),
                None => format!("Status:   {message}"),
            };
            log.push(format(time, &line));
            // Copy only fixed diagnostic messages. Raw logs can contain addresses, paths and filenames.
            let summary = match message.as_str() {
                "Connected"
                | "Disconnected"
                | "Cancelled"
                | "Authenticating"
                | "Waiting for credentials"
                | "Waiting for host verification"
                | "Waiting for SSH proxy host verification"
                | "SSH proxy host key changed · Authentication blocked pending verification"
                | "Host key changed · Authentication blocked pending verification" => {
                    message.as_str()
                }
                message
                    if message.starts_with("Connecting to ")
                        && message.contains(" through the proxy at ") =>
                {
                    "Connecting to an SFTP server through a proxy"
                }
                message if message.starts_with("Connecting to ") => "Connecting to an SFTP server",
                message if message.starts_with("Connected · ") => "Remote directory listed",
                message if message.starts_with("Error · ") => "An operation failed",
                _ => continue,
            };
            diagnostic.push(format(time, summary));
        }
        self.as_mut().set_message_log(QString::from(log.join("\n")));
        self.set_diagnostic_log(QString::from(diagnostic.join("\n")));
    }

    fn navigate(self: Pin<&mut Self>, path: &QString) {
        let path = path.to_string();
        let current = &self.rust().current_path;
        let target = if path == current.to_string_lossy() {
            current.clone()
        } else if path.starts_with('/') {
            RemotePath::from(path)
        } else {
            current.join(path)
        };
        self.load(target);
    }

    fn resolve_link(mut self: Pin<&mut Self>, id: &QString, preview: bool) {
        if *self.busy() {
            return;
        }
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        let Ok(entry) = self.rust().entries.entry(id) else {
            return;
        };
        if entry.kind != EntryKind::Link {
            return;
        }
        let path = self.rust().current_path.join(&entry.name);
        let id = id.to_string();
        let Ok(runtime) = runtime() else {
            self.report("Error · Cannot start symbolic link lookup");
            return;
        };
        if !preview {
            self.as_mut().abort_request();
            self.as_mut().set_busy(true);
            self.as_mut().report(format!("Resolving link · {path}"));
        }
        let request = self.rust().request;
        let qt_thread = self.qt_thread();
        let task = runtime.spawn(async move {
            let result = session.resolve_link(path.clone()).await;
            let _ = qt_thread.queue(move |mut object| {
                if object.rust().request != request {
                    return;
                }
                if !preview {
                    object.as_mut().finish_request();
                }
                let id = QString::from(id);
                if object.rust().request != request || object.rust().entries.entry(&id).is_err() {
                    return;
                }
                match result {
                    Ok(target) => {
                        object
                            .as_mut()
                            .report(format!("Symbolic link · {path} → {}", target.path));
                        if preview {
                            return;
                        }
                        let folder = target.kind == EntryKind::Directory;
                        object.as_mut().rust_mut().active_link = Some((id.clone(), target));
                        object.as_mut().link_resolved(&id, folder);
                        object.rust_mut().active_link = None;
                    }
                    Err(error) => object.report(format!("Error · Cannot follow {path}: {error:#}")),
                }
            });
        });
        if !preview {
            self.rust_mut().task = Some(task);
        }
    }

    fn enter_directory(self: Pin<&mut Self>, entry_id: &QString) {
        let Ok((path, EntryKind::Directory, _)) = self.rust().remote_source(entry_id) else {
            return;
        };
        // Enter a link to a folder under its own name, so the
        // path and history stay where the user went and ".." comes back here.
        let path = match self.rust().entries.entry(entry_id) {
            Ok(entry) if entry.kind == EntryKind::Link && self.rust().keep_link_paths => {
                self.rust().current_path.join(&entry.name)
            }
            _ => path,
        };
        self.load(path);
    }

    fn toggle_tree_folder(mut self: Pin<&mut Self>, node_id: &QString) {
        if *self.mutating() {
            return;
        }
        let Some(path) = self.rust().tree.path_for(node_id) else {
            return;
        };
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        let Ok(runtime) = runtime() else { return };
        let fetch = self.as_mut().rust_mut().tree.toggle(&path);
        self.as_mut().publish_tree();
        let Some(fetch) = fetch else { return };
        let show_hidden = self.rust().show_hidden;
        let keep_links = self.rust().keep_link_paths;
        let tree_reads = self.rust().tree_reads.clone();
        let qt_thread = self.qt_thread();
        runtime.spawn(async move {
            let Ok(_permit) = tree_reads.acquire_owned().await else { return };
            let result = session.directory(path.clone(), keep_links).await.and_then(|(actual, entries)| {
                anyhow::ensure!(actual == path, "The remote folder resolved to a different path. Refresh the parent directory.");
                Ok(entries.into_iter().filter(|entry| {
                    (entry.kind.is_dir() || (keep_links && entry.details.link_to_directory))
                        && visible_name(&entry.name, show_hidden)
                }).map(|entry| path.join(entry.name)).collect())
            });
            let _ = qt_thread.queue(move |mut object| {
                let (children, error) = match result {
                    Ok(children) => (Some(children), None),
                    Err(error) => (None, Some(error)),
                };
                if object.as_mut().rust_mut().tree.complete_fetch(&path, fetch, children) {
                    object.as_mut().publish_tree();
                    if let Some(error) = error {
                        object.report(format!("Error · Expanding {path}: {error:#}"));
                    }
                }
            });
        });
    }

    fn open_tree_folder(self: Pin<&mut Self>, node_id: &QString) {
        if let Some(path) = self.rust().tree.path_for(node_id) {
            self.load(path);
        }
    }

    fn create_directory(self: Pin<&mut Self>, revision: &QString, name: &QString) {
        let change = self.rust().entries.create_directory(revision, name);
        self.change(change);
    }

    fn rename_entry(self: Pin<&mut Self>, entry_id: &QString, name: &QString) {
        let change = self.rust().entries.rename(entry_id, name);
        self.change(change);
    }

    fn delete_entries(self: Pin<&mut Self>, entry_ids: &QStringList) {
        let change = self.rust().entries.delete(entry_ids);
        self.change(change);
    }

    fn change(mut self: Pin<&mut Self>, change: anyhow::Result<FileChange<RemotePath>>) {
        if *self.busy() {
            return;
        }
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        let Ok(runtime) = runtime() else { return };
        let change = match change {
            Ok(change) => change,
            Err(error) => {
                self.report(format!("Error · {error:#}"));
                return;
            }
        };
        let path = self.rust().current_path.clone();
        let keep_links = self.rust().keep_link_paths;
        let qt_thread = self.qt_thread();
        self.as_mut().set_mutating(true);
        self.as_mut().set_busy(true);
        self.as_mut()
            .set_status(QString::from("Updating remote directory…"));
        let task = runtime.spawn(async move {
            let result = session.change(&path, &change).await;
            let message = match &result {
                Ok(()) => change.success_message(),
                Err(error) => format!("Error · {error:#}"),
            };
            let listing = session.directory(path, keep_links).await;
            let _ = qt_thread.queue(move |mut object| {
                object.as_mut().set_mutating(false);
                let changed = result.is_ok() && listing.is_ok();
                object.as_mut().apply_listing(listing, Some(message));
                if changed && let Some(id) = object.rust().entries.changed_id(&change) {
                    object.connection_entry_changed(&id);
                }
            });
        });
        self.rust_mut().task = Some(task);
    }

    fn refresh(self: Pin<&mut Self>) {
        let path = self.rust().current_path.clone();
        self.load(path);
    }

    fn set_show_hidden(mut self: Pin<&mut Self>, show: bool) {
        if *self.mutating() {
            return;
        }
        self.as_mut().rust_mut().show_hidden = show;
        self.as_mut().rust_mut().tree.clear();
        self.as_mut().publish_tree();
        if *self.connected() {
            self.refresh();
        }
    }

    fn load(mut self: Pin<&mut Self>, target: RemotePath) {
        if *self.mutating() {
            return;
        }
        let Some(session) = self.rust().session.clone() else {
            return;
        };
        let Ok(runtime) = runtime() else { return };
        self.as_mut().abort_request();
        self.as_mut().set_busy(true);
        self.as_mut()
            .set_status(QString::from("Reading remote directory…"));
        let request = self.rust().request;
        let keep_links = self.rust().keep_link_paths;
        let qt_thread = self.qt_thread();
        let task = runtime.spawn(async move {
            let result = session.directory(target, keep_links).await;
            let _ = qt_thread.queue(move |object| {
                if object.rust().request == request {
                    object.apply_listing(result, None);
                }
            });
        });
        self.rust_mut().task = Some(task);
    }

    fn apply_listing(
        mut self: Pin<&mut Self>,
        listing: anyhow::Result<(RemotePath, Vec<RemoteEntry>)>,
        message: Option<String>,
    ) {
        let (path, entries) = match listing {
            Ok(listing) => listing,
            Err(error) => {
                if let Some(message) = message {
                    self.as_mut().rust_mut().entries.replace(Vec::new());
                    self.as_mut().publish_rows();
                    self.as_mut().report(message);
                }
                self.as_mut().finish_request();
                self.report(format!("Error · {error:#}"));
                return;
            }
        };
        let show_hidden = self.rust().show_hidden;
        let keep_links = self.rust().keep_link_paths;
        let entries: Vec<_> = entries
            .into_iter()
            .filter(|entry| visible_name(&entry.name, show_hidden))
            .map(|entry| {
                let kind = if entry.kind.is_dir() {
                    EntryKind::Directory
                } else if entry.kind.is_symlink() {
                    EntryKind::Link
                } else if entry.kind.is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Other
                };
                let size = entry.size.filter(|_| kind == EntryKind::File);
                Entry {
                    name: entry.name,
                    details: entry.details,
                    kind,
                    size,
                }
            })
            .collect();
        let count = entries.len();
        let directories = entries
            .iter()
            // With link paths kept, links to folders too, so a folder entered through one has
            // its place in the tree.
            .filter(|entry| {
                entry.kind == EntryKind::Directory
                    || (keep_links
                        && entry.kind == EntryKind::Link
                        && entry.details.link_to_directory)
            })
            .map(|entry| path.join(&entry.name))
            .collect();
        self.as_mut()
            .rust_mut()
            .tree
            .show_directory(&path, directories);
        self.as_mut().rust_mut().entries.replace(entries);
        self.as_mut().rust_mut().current_path = path.clone();
        self.as_mut()
            .set_remote_path(QString::from(path.to_string_lossy().as_ref()));
        self.as_mut().publish_rows();
        self.as_mut().publish_tree();
        self.as_mut().finish_request();
        self.report(message.unwrap_or_else(|| format!("Connected · {count} remote entries")));
    }

    fn publish_rows(mut self: Pin<&mut Self>) {
        let listing = self
            .as_mut()
            .rust_mut()
            .entries
            .publish(|name| name.to_string_lossy().into_owned());
        let revision = self.rust().entries.revision();
        self.as_mut().set_revision(revision);
        self.set_listing(listing);
    }

    fn publish_tree(mut self: Pin<&mut Self>) {
        let mut state = self.as_mut().rust_mut();
        let current = state.current_path.clone();
        let rows = state.tree.rows(&current);
        self.set_tree_rows(rows);
    }
}

fn visible_name(name: &RemotePath, show_hidden: bool) -> bool {
    let bytes = name.as_bytes();
    is_basename(bytes) && (show_hidden || !bytes.starts_with(b"."))
}
