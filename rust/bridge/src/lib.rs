use std::collections::VecDeque;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{
    QDateTime, QList, QMap, QMapPair_QString_QVariant, QString, QStringList, QUrl, QVariant,
};
use fileclaw_sftp::RemoteEntry;
use fileclaw_sftp::browser::{
    Authentication, BrowserSession, DialOptions, KeyPreferences, LinkTarget, Prompt, RemotePath,
    Secret, TrustDecision,
};
use fileclaw_sftp::files::{Entry, EntryKind, FileChange, is_basename};
use fileclaw_sftp::proxy::{Proxy, ProxyKind};
use fileclaw_sftp::trace::{Level, Trace};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::JoinHandle;

mod authentication;
mod collation;
mod completion;
mod deletion;
mod desktop;
mod desktop_services;
mod desktop_session;
// The `launchFailed` signal is emitted from kio.h, where Rust cannot see it.
#[allow(dead_code)]
mod file_editor;
mod file_list;
mod file_list_model;
mod file_mode;
mod local;
mod local_filesystem;
mod messages;
mod navigation;
mod qt;
mod quickconnect;
mod recovery;
mod remote_tree;
mod search;
mod secret_store;
mod sites;
mod transfers;
// The tray menu emits its signals from tray.h, where Rust cannot see it.
#[allow(dead_code)]
mod tray_icon;
mod visited;

use file_list::Snapshot;
use local::LocalBrowserRust;
use remote_tree::RemoteTree;
use search::RemoteSearchRust;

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
        include!("cxx-qt-lib/qlist.h");
        type QList_i32 = cxx_qt_lib::QList<i32>;
        include!(<QtCore/QAbstractTableModel>);
        type QAbstractTableModel;
        include!("cxx-qt-lib/qmodelindex.h");
        type QModelIndex = cxx_qt_lib::QModelIndex;
        include!("cxx-qt-lib/qhash.h");
        type QHash_i32_QByteArray = cxx_qt_lib::QHash<cxx_qt_lib::QHashPair_i32_QByteArray>;
        include!(<QtCore/QItemSelectionModel>);
        type QItemSelectionModel = crate::file_list_model::qobject::QItemSelectionModel;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(QString, status)]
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
        /// The folder shown is as it was on an earlier visit, while the server lists it again.
        #[qproperty(bool, checking)]
        #[qproperty(bool, mutating)]
        /// A change is running that `cancel` can end early.
        #[qproperty(bool, stoppable)]
        /// Changes when a running delete took entries off `listing`.
        #[qproperty(i32, deletions)]
        #[qproperty(bool, connected)]
        #[qproperty(bool, can_reconnect, cxx_name = "canReconnect")]
        /// Seconds until a lost connection is tried again, or 0 if none is to be restored.
        #[qproperty(i32, reconnect_delay, cxx_name = "reconnectDelay")]
        #[qproperty(QString, listing)]
        #[qproperty(QVariant, tree_rows, cxx_name = "treeRows")]
        #[qproperty(QString, revision)]
        #[qproperty(QVariant, progress_rows, cxx_name = "progressRows")]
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
        #[qproperty(bool, verify_downloads, cxx_name = "verifyDownloads")]
        #[qproperty(i32, download_workers, cxx_name = "downloadWorkers")]
        #[qproperty(i32, download_threshold, cxx_name = "downloadThreshold")]
        #[qproperty(bool, preallocate)]
        #[qproperty(bool, queue_saving, cxx_name = "queueSaving")]
        #[qproperty(bool, transfers_working, cxx_name = "transfersWorking")]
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
            fingerprint: &QString,
        ) -> QString;
        #[qinvokable]
        fn proxy_error(
            self: &ConnectionBrowser,
            kind: i32,
            host: &QString,
            port: i32,
            user: &QString,
            password: &QString,
        ) -> QString;
        #[qinvokable]
        fn valid_replacement(self: &ConnectionBrowser, text: &QString) -> bool;
        #[qinvokable]
        fn max_transfers(self: &ConnectionBrowser) -> i32;
        #[qinvokable]
        fn max_speed_kib(self: &ConnectionBrowser) -> i32;
        #[qinvokable]
        fn conflict_keys(self: &ConnectionBrowser) -> QStringList;
        #[qinvokable]
        fn windows_reserved(self: &ConnectionBrowser) -> QString;
        #[qinvokable]
        fn proxy_password_host(self: &ConnectionBrowser) -> QString;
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
        fn export_sites(self: Pin<&mut ConnectionBrowser>, file: &QUrl) -> bool;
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
        fn move_site(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            parent: &QString,
            index: i32,
        ) -> QString;
        #[qinvokable]
        fn sort_site_folder(self: Pin<&mut ConnectionBrowser>, parent: &QString) -> bool;
        #[qinvokable]
        fn duplicate_site(self: Pin<&mut ConnectionBrowser>, id: &QString) -> QString;
        #[qinvokable]
        fn delete_site(self: Pin<&mut ConnectionBrowser>, id: &QString) -> bool;
        #[qinvokable]
        fn clear_recent_sites(self: Pin<&mut ConnectionBrowser>) -> bool;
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
        #[cxx_name = "destinationChanged"]
        fn destination_changed(
            self: Pin<&mut ConnectionBrowser>,
            remote: bool,
            serial: i32,
            folder: &QString,
        );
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
        /// The file is gone from the server, so changes to its local copy are no longer offered.
        #[qsignal]
        #[cxx_name = "editEnded"]
        fn edit_ended(
            self: Pin<&mut ConnectionBrowser>,
            edit: &QString,
            path: &QString,
            name: &QString,
        );
        /// A remote folder was read successfully.
        #[qsignal]
        #[cxx_name = "remoteListed"]
        fn remote_listed(self: Pin<&mut ConnectionBrowser>);
        /// Ends the edits of files that the folder `tab` has just read no longer contains.
        #[qinvokable]
        unsafe fn end_deleted_edits(self: Pin<&mut ConnectionBrowser>, tab: *mut ConnectionBrowser);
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
        /// Leaves a change on the local copy, or with `finish` ends the edit and deletes the copy.
        #[qinvokable]
        fn decline_edit(self: Pin<&mut ConnectionBrowser>, edit: &QString, finish: bool);
        /// The edit that a remote file already has, or nothing.
        #[qinvokable]
        unsafe fn existing_edit(
            self: &ConnectionBrowser,
            tab: *mut ConnectionBrowser,
            id: &QString,
        ) -> QVariant;
        /// Discards an edit's local copy and downloads the file into `directory` to edit it anew.
        #[qinvokable]
        fn edit_again(
            self: Pin<&mut ConnectionBrowser>,
            edit: &QString,
            directory: &QString,
        ) -> bool;
        #[qinvokable]
        fn current_site(self: &ConnectionBrowser) -> QVariant;
        #[qinvokable]
        fn connect_site(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            trust_directory: &QString,
        ) -> bool;

        /// Splits a Quickconnect address, such as `sftp://user@host:port/folder`, into `host`
        /// with any folder after it, and `user`, `password` and `port` where given. `url` is
        /// set for a URL. Empty when it cannot be split.
        #[qinvokable]
        fn split_address(self: &ConnectionBrowser, text: &QString) -> QVariant;
        /// What stops a Quickconnect, under `host`, `user` and `port`. Empty when nothing does.
        #[qinvokable]
        fn quickconnect_errors(
            self: &ConnectionBrowser,
            address: &QString,
            user: &QString,
            port: &QString,
        ) -> QVariant;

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
        /// Looks up folder names that complete a typed path. `pathCompleted` answers with the
        /// same request number; a newer request replaces one still waiting for the server.
        #[qinvokable]
        fn complete_path(self: Pin<&mut ConnectionBrowser>, request: i32, text: &QString);
        /// `common` is the text extended as far as every match agrees. No matches also stands
        /// for a folder that could not be read.
        #[qsignal]
        #[cxx_name = "pathCompleted"]
        fn path_completed(
            self: Pin<&mut ConnectionBrowser>,
            request: i32,
            common: &QString,
            matches: &QStringList,
        );
        #[qinvokable]
        fn enter_directory(self: Pin<&mut ConnectionBrowser>, entry_id: &QString);
        #[qinvokable]
        fn resolve_link(self: Pin<&mut ConnectionBrowser>, id: &QString, preview: bool);
        #[qinvokable]
        fn log_local_message(self: Pin<&mut ConnectionBrowser>, message: &QString, debug: bool);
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
        fn create_file(self: Pin<&mut ConnectionBrowser>, revision: &QString, name: &QString);
        #[qinvokable]
        fn rename_entry(self: Pin<&mut ConnectionBrowser>, entry_id: &QString, name: &QString);
        #[qinvokable]
        fn delete_entries(self: Pin<&mut ConnectionBrowser>, entry_ids: &QStringList);
        /// The chmod text for what the entries' permissions have in common, empty when that
        /// is nothing. Keeps the entries for `change_permissions`, so the folder can refresh
        /// while the user decides.
        #[qinvokable]
        fn choose_permissions(
            self: Pin<&mut ConnectionBrowser>,
            entry_ids: &QStringList,
        ) -> QString;
        /// Applies chmod text to the entries given to `choose_permissions`. With `recurse`,
        /// folders' contents change too, and `files` and `folders` say which kinds do.
        #[qinvokable]
        fn change_permissions(
            self: Pin<&mut ConnectionBrowser>,
            mode: &QString,
            recurse: bool,
            files: bool,
            folders: bool,
        );
        /// The folder shown is about to be replaced by a newer listing of itself. The answer
        /// is `keep_selection`.
        #[qsignal]
        #[cxx_name = "listingOutdated"]
        fn listing_outdated(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn keep_selection(self: Pin<&mut ConnectionBrowser>, ids: &QStringList);
        /// The entries whose permissions were to change, that were to be deleted or that were
        /// selected, as far as the new listing has them.
        #[qsignal]
        #[cxx_name = "selectionKept"]
        fn selection_kept(self: Pin<&mut ConnectionBrowser>, ids: &QStringList);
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
        /// Transfers wait for the tab `id`, whose connection is gone.
        #[qsignal]
        #[cxx_name = "sessionLost"]
        fn session_lost(self: Pin<&mut ConnectionBrowser>, id: i32);
        /// Whether transfers still wait for the connection that `tab` lost.
        #[qinvokable]
        unsafe fn awaits_session(self: &ConnectionBrowser, tab: *mut ConnectionBrowser) -> bool;
        #[qinvokable]
        fn connection_lost(self: Pin<&mut ConnectionBrowser>);
        /// Tries once to log in again after `connection_lost`.
        #[qinvokable]
        fn restore_connection(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn drop_path(self: &ConnectionBrowser, target: &QString) -> QString;
        #[qinvokable]
        unsafe fn queue_selection(
            self: Pin<&mut ConnectionBrowser>,
            tab: *mut ConnectionBrowser,
            local: *mut LocalBrowser,
            ids: &QStringList,
            source: &QString,
            start: bool,
            target: &QString,
        );
        /// Downloads the search results in `rows` into the folder `local` shows.
        #[qinvokable]
        unsafe fn queue_found(
            self: Pin<&mut ConnectionBrowser>,
            search: *mut RemoteSearch,
            tab: *mut ConnectionBrowser,
            local: *mut LocalBrowser,
            rows: &QList_i32,
            start: bool,
        );
        /// Opens the folder that holds the search result in `row`. False if this tab is not
        /// connected to the site searched, or is busy changing something.
        #[qinvokable]
        unsafe fn show_found(
            self: Pin<&mut ConnectionBrowser>,
            search: *mut RemoteSearch,
            row: i32,
        ) -> bool;
        #[qinvokable]
        fn stop_transfers(self: Pin<&mut ConnectionBrowser>);
        #[qinvokable]
        fn process_queue(self: Pin<&mut ConnectionBrowser>, processing: bool);
        /// Update the rows of running transfers. This takes about as long for any queue.
        #[qinvokable]
        fn sample_transfer_progress(self: Pin<&mut ConnectionBrowser>);
        /// Rebuild the lists if transfers started or ended. This takes longer the longer the
        /// queue is.
        #[qinvokable]
        fn refresh_transfer_lists(self: Pin<&mut ConnectionBrowser>);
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
        ) -> bool;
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
        #[cxx_name = "workSubmitted"]
        fn work_submitted(self: Pin<&mut ConnectionBrowser>);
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
        fn resolve_transfer_with_rule(
            self: Pin<&mut ConnectionBrowser>,
            id: &QString,
            action: &QString,
            scope: &QString,
        );

        #[qobject]
        #[qml_element]
        #[qproperty(QString, path)]
        #[qproperty(QString, tree_path, cxx_name = "treePath")]
        #[qproperty(bool, keep_link_paths, cxx_name = "keepLinkPaths")]
        #[qproperty(QString, status)]
        #[qproperty(bool, busy)]
        /// A delete is running that `cancel` can end early.
        #[qproperty(bool, stoppable)]
        /// Changes when a running delete took entries off `listing`.
        #[qproperty(i32, deletions)]
        #[qproperty(QString, listing)]
        #[qproperty(QString, revision)]
        type LocalBrowser = super::LocalBrowserRust;

        /// The entries that were to be deleted and are still there.
        #[qsignal]
        #[cxx_name = "selectionKept"]
        fn local_selection_kept(self: Pin<&mut LocalBrowser>, ids: &QStringList);
        #[qinvokable]
        fn cancel(self: Pin<&mut LocalBrowser>);

        #[qsignal]
        #[cxx_name = "entryChanged"]
        fn local_entry_changed(self: Pin<&mut LocalBrowser>, id: &QString);
        #[qsignal]
        #[cxx_name = "linkResolved"]
        fn local_link_resolved(self: Pin<&mut LocalBrowser>, id: &QString, folder: bool);
        #[qsignal]
        #[cxx_name = "logMessage"]
        fn local_log_message(self: Pin<&mut LocalBrowser>, message: &QString, debug: bool);
        #[qinvokable]
        fn resolve_link(self: Pin<&mut LocalBrowser>, id: &QString, preview: bool);

        #[qinvokable]
        fn shows_directory(self: &LocalBrowser, folder: &QString) -> bool;
        #[qinvokable]
        fn navigate(self: Pin<&mut LocalBrowser>, path: &QString);
        /// As `ConnectionBrowser.complete_path`, for local folders.
        #[qinvokable]
        fn complete_path(self: Pin<&mut LocalBrowser>, request: i32, text: &QString);
        #[qsignal]
        #[cxx_name = "pathCompleted"]
        fn local_path_completed(
            self: Pin<&mut LocalBrowser>,
            request: i32,
            common: &QString,
            matches: &QStringList,
        );
        #[qinvokable]
        fn enter_directory(self: Pin<&mut LocalBrowser>, entry_id: &QString);
        #[qinvokable]
        fn refresh(self: Pin<&mut LocalBrowser>);
        #[qinvokable]
        fn set_show_hidden(self: Pin<&mut LocalBrowser>, show: bool);
        #[qinvokable]
        fn create_directory(self: Pin<&mut LocalBrowser>, revision: &QString, name: &QString);
        #[qinvokable]
        fn create_file(self: Pin<&mut LocalBrowser>, revision: &QString, name: &QString);
        #[qinvokable]
        fn rename_entry(self: Pin<&mut LocalBrowser>, entry_id: &QString, name: &QString);
        #[qinvokable]
        fn delete_entries(self: Pin<&mut LocalBrowser>, entry_ids: &QStringList);
        #[qinvokable]
        fn drop_path(self: &LocalBrowser, target: &QString) -> QString;
        /// The full path of a regular file in the listing, for View/Edit; empty otherwise.
        #[qinvokable]
        fn file_path(self: &LocalBrowser, entry_id: &QString) -> QString;
    }

    extern "RustQt" {
        /// A search of a server for entries by name, and the table of what it found.
        #[qobject]
        #[qml_element]
        #[base = QAbstractTableModel]
        #[qproperty(bool, running)]
        #[qproperty(i32, count)]
        /// Folders read so far. Stays 0 when the server searches by itself.
        #[qproperty(i32, folders)]
        /// How the last search ended: "complete", "stopped", "limit" for too many matches,
        /// "interrupted" by the server, or "failed" with `error`. Empty before and during one.
        #[qproperty(QString, ending)]
        #[qproperty(QString, error)]
        /// Folders the server would not list.
        #[qproperty(i32, unreadable)]
        /// The kernel's folders were left out of a search from the root.
        #[qproperty(bool, skipped_system, cxx_name = "skippedSystem")]
        /// The most matches a search gives.
        #[qproperty(i32, limit)]
        /// Qt's locale name for collation, such as "da_DK" or "C".
        #[qproperty(QString, locale_name, cxx_name = "localeName")]
        /// 0 name, 1 folder, 2 size, 3 modified.
        #[qproperty(i32, sort_column, cxx_name = "sortColumn")]
        #[qproperty(bool, descending)]
        type RemoteSearch = super::RemoteSearchRust;

        /// Searches `folder`, a path as typed into the tab's path field, for entries whose name
        /// matches as in Quick Search. `kinds` is 0 for all, 1 for files and 2 for folders.
        /// Replaces the results of the last search.
        #[qinvokable]
        #[cxx_name = "start"]
        unsafe fn start_search(
            self: Pin<&mut RemoteSearch>,
            tab: *mut ConnectionBrowser,
            folder: &QString,
            name: &QString,
            kinds: i32,
            hidden: bool,
            use_find: bool,
        );
        /// Ends the search and keeps what it found.
        #[qinvokable]
        #[cxx_name = "stop"]
        fn stop_search(self: Pin<&mut RemoteSearch>);
        /// Ends the search and forgets what it found.
        #[qinvokable]
        #[cxx_name = "clear"]
        fn clear_search(self: Pin<&mut RemoteSearch>);
        /// The result in `row` as a JavaScript object, or undefined.
        #[qinvokable]
        #[cxx_name = "entry"]
        fn search_entry(self: &RemoteSearch, row: i32) -> QVariant;
        /// Whether `tab` is connected to the site the results are from.
        #[qinvokable]
        #[cxx_name = "belongsTo"]
        unsafe fn belongs_to(self: &RemoteSearch, tab: *mut ConnectionBrowser) -> bool;
        /// As in FileListModel.
        #[qinvokable]
        #[cxx_name = "selectRows"]
        unsafe fn select_found_rows(
            self: &RemoteSearch,
            selection: *mut QItemSelectionModel,
            rows: &QList_i32,
            clear: bool,
        );
    }

    unsafe extern "RustQt" {
        #[cxx_override]
        #[cxx_name = "data"]
        fn search_data(self: &RemoteSearch, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn search_row_count(self: &RemoteSearch, parent: &QModelIndex) -> i32;
        #[cxx_override]
        #[cxx_name = "columnCount"]
        fn search_column_count(self: &RemoteSearch, parent: &QModelIndex) -> i32;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn search_role_names(self: &RemoteSearch) -> QHash_i32_QByteArray;
        #[inherit]
        #[cxx_name = "beginResetModel"]
        fn begin_reset_search(self: Pin<&mut RemoteSearch>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        fn end_reset_search(self: Pin<&mut RemoteSearch>);
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        fn begin_insert_search_rows(
            self: Pin<&mut RemoteSearch>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        fn end_insert_search_rows(self: Pin<&mut RemoteSearch>);
    }

    impl cxx_qt::Threading for ConnectionBrowser {}
    impl cxx_qt::Threading for LocalBrowser {}
    impl cxx_qt::Threading for RemoteSearch {}
    impl cxx_qt::Initialize for RemoteSearch {}
}

use fileclaw_core::sites::ConnectionOptions;
/// Server passwords kept in memory until the app closes, shared by every tab. Each is
/// keyed by the server's address, the user and the verified host key, so a password is
/// never sent to a server whose key changed.
mod remembered {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use zeroize::Zeroizing;

    use fileclaw_sftp::browser::Endpoint;

    fn passwords() -> &'static Mutex<HashMap<String, Zeroizing<String>>> {
        static PASSWORDS: OnceLock<Mutex<HashMap<String, Zeroizing<String>>>> = OnceLock::new();
        PASSWORDS.get_or_init(Default::default)
    }

    pub fn key(endpoint: &Endpoint, fingerprint: &str) -> String {
        format!("{}\n{}\n{fingerprint}", endpoint.user(), endpoint.address())
    }

    pub fn get(endpoint: &Endpoint, fingerprint: &str) -> Option<super::Secret> {
        passwords()
            .lock()
            .ok()?
            .get(&key(endpoint, fingerprint))
            .map(|value| super::Secret {
                value: value.as_str().to_owned(),
                from_wallet: true,
            })
    }

    pub fn store(key: String, password: Zeroizing<String>) {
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
    active_upload_workers: i32,
    active_parallel: fileclaw_core::sites::SiteParallel,
    status: QString,
    message_log: QString,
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
    checking: bool,
    mutating: bool,
    stoppable: bool,
    deletions: i32,
    /// Ends the running change early.
    stop: Arc<AtomicBool>,
    connected: bool,
    can_reconnect: bool,
    reconnect_delay: i32,
    /// The connection to restore for the transfers that need it.
    lost: Option<recovery::Lost>,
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
    /// The path completion waiting for the server.
    completion: Option<JoinHandle<()>>,
    session: Option<Arc<BrowserSession>>,
    last_connection: Option<ConnectionOptions>,
    host_answer: Option<oneshot::Sender<TrustDecision>>,
    secret_answer: Option<oneshot::Sender<Option<Secret>>>,
    /// The verified host key of the server asking for a password, for remembering it.
    secret_fingerprint: Option<String>,
    /// A password to remember once this connection logs in: its key and value.
    pending_remember: Option<(u64, String, zeroize::Zeroizing<String>)>,
    /// The server rejected the remembered password it was sent.
    remembered_rejected: bool,
    current_path: RemotePath,
    /// When the listing on its way, or the last one, was requested.
    listing_requested: std::time::Instant,
    entries: Snapshot<RemotePath>,
    visited: visited::Visited,
    unconfirmed: Option<visited::Unconfirmed>,
    /// The names of the entries to select again in a newer listing of the same folder.
    kept_selection: Vec<RemotePath>,
    /// The folder and entries the permissions dialog is open for.
    permission_targets: Option<(RemotePath, Vec<RemotePath>)>,
    // Available only while dispatching the explicit activation, never for rename/delete.
    active_link: Option<(QString, LinkTarget)>,
    tree: RemoteTree,
    tree_reads: Arc<Semaphore>,
    show_hidden: bool,
    /// Enter links to folders under their own name, not at their target.
    keep_link_paths: bool,
    transfers: transfers::Queue,
    progress_rows: QVariant,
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
    verify_downloads: bool,
    download_workers: i32,
    download_threshold: i32,
    queue_saving: bool,
    transfers_working: bool,
    transfers_running: bool,
    processing: bool,
    edited_names: QStringList,
}

impl ConnectionBrowserRust {
    fn stop_completion(&mut self) {
        if let Some(task) = self.completion.take() {
            task.abort();
        }
    }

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

impl ConnectionBrowserRust {
    fn take_remembered(
        &mut self,
        request: u64,
        success: bool,
    ) -> Option<(u64, String, zeroize::Zeroizing<String>)> {
        self.pending_remember
            .take()
            .filter(|(owner, ..)| *owner == request && success)
    }
}
#[test]
fn failed_or_superseded_request_cannot_remember_password() {
    let mut state = ConnectionBrowserRust::default();
    for (request, success) in [(2, true), (1, false)] {
        state.pending_remember = Some((1, "scope".into(), zeroize::Zeroizing::new("test".into())));
        assert!(state.take_remembered(request, success).is_none());
        assert!(state.take_remembered(1, true).is_none());
    }
}
fn proxy_kind(kind: i32) -> anyhow::Result<Option<ProxyKind>> {
    match kind {
        -1 => Err(anyhow::anyhow!("The proxy password is still loading")),
        0 => Ok(None),
        1 => Ok(Some(ProxyKind::Http)),
        2 => Ok(Some(ProxyKind::Socks4)),
        3 => Ok(Some(ProxyKind::Socks5)),
        4 => Ok(Some(ProxyKind::Ssh)),
        _ => Err(anyhow::anyhow!("Unknown proxy type")),
    }
}
impl Default for ConnectionBrowserRust {
    fn default() -> Self {
        let limits = fileclaw_core::store::Limits::default();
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
            active_upload_workers: 1,
            active_parallel: Default::default(),
            status: QString::from("Disconnected"),
            message_log: QString::default(),
            last_saved_site: QString::default(),
            log_timestamps: false,
            dial_options: DialOptions::default(),
            key_preferences: KeyPreferences::default(),
            listing_requested: std::time::Instant::now(),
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
            checking: false,
            mutating: false,
            stoppable: false,
            deletions: 0,
            stop: Arc::default(),
            connected: false,
            can_reconnect: false,
            reconnect_delay: 0,
            lost: None,
            listing: QString::default(),
            tree_rows: tree.rows(&current_path),
            revision: entries.revision(),
            messages: VecDeque::new(),
            trace: None,
            debug_level: 0,
            raw_listing: false,
            request: 0,
            task: None,
            completion: None,
            session: None,
            last_connection: None,
            host_answer: None,
            secret_answer: None,
            secret_fingerprint: None,
            pending_remember: None,
            remembered_rejected: false,
            current_path,
            entries,
            permission_targets: None,
            active_link: None,
            tree,
            visited: Default::default(),
            unconfirmed: None,
            kept_selection: Vec::new(),
            tree_reads: Arc::new(Semaphore::new(2)),
            show_hidden: false,
            keep_link_paths: false,
            transfers: transfers::Queue::default(),
            progress_rows: Default::default(),
            transfer_rows: QVariant::default(),
            queued_transfers: QVariant::default(),
            failed_transfers: QVariant::default(),
            successful_transfers: QVariant::default(),
            queue_ready: false,
            transfer_error: QString::default(),
            transfer_limit: limits.transfers,
            upload_limit: limits.uploads,
            download_limit: limits.downloads,
            upload_conflict_action: QString::from("ask"),
            download_conflict_action: QString::from("ask"),
            speed_limits: false,
            download_speed_limit: 1000,
            upload_speed_limit: 100,
            burst_tolerance: 0,
            invalid_replacement: QString::from("_"),
            verify_downloads: false,
            download_workers: 1,
            download_threshold: 256,
            preallocate: false,
            queue_saving: false,
            transfers_working: false,
            transfers_running: false,
            processing: false,
            edited_names: QStringList::default(),
        }
    }
}

impl Drop for ConnectionBrowserRust {
    fn drop(&mut self) {
        self.transfers.cancel_active();
        self.stop_completion();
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
        let (endpoint, remote_start) = match quickconnect::Address::parse(&address.to_string())
            .and_then(|address| address.endpoint(&user.to_string(), &port.to_string()))
        {
            Ok(target) => target,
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
            remote_start,
            local_start: String::new(),
            site_limit: None,
            upload_workers: 1,
            parallel: Default::default(),
            remember_recent: true,
            profile_id: None,
            wallet_id: None,
        };
        // Keep the one-shot password out of reconnect options and recent sites.
        let password = (!use_key && !password.is_empty()).then(|| Secret {
            value: password.to_string(),
            from_wallet: false,
        });
        self.begin_connection(options, password);
    }

    fn begin_connection(
        mut self: Pin<&mut Self>,
        options: ConnectionOptions,
        password: Option<Secret>,
    ) {
        self.as_mut().stop_reconnecting();
        self.as_mut().rust_mut().last_connection = Some(options.clone());
        self.as_mut().set_can_reconnect(true);
        self.start_connection(options, password);
    }

    fn forget_reconnect(mut self: Pin<&mut Self>) {
        // Passwords remembered until the app closes go too, for every tab.
        remembered::clear();
        self.as_mut().rust_mut().pending_remember = None;
        self.as_mut().set_last_saved_site(QString::default());
        self.as_mut().stop_reconnecting();
        if !*self.connected() && !*self.busy() {
            self.as_mut().rust_mut().last_connection = None;
        }
        self.set_can_reconnect(false);
    }

    fn reconnect(self: Pin<&mut Self>) {
        if *self.can_reconnect()
            && let Some(options) = self.rust().last_connection.clone()
        {
            self.start_connection(options, None);
        }
    }

    fn start_connection(
        mut self: Pin<&mut Self>,
        options: ConnectionOptions,
        mut password: Option<Secret>,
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
        let history = options
            .remember_recent
            .then(|| self.recent_generation())
            .flatten();
        self.as_mut().disconnect_session();
        self.as_mut().set_busy(true);
        let via = match self.rust().dial_options.proxy() {
            Some(proxy) => format!(" through the proxy at {}", proxy.address()),
            None => String::new(),
        };
        self.as_mut()
            .report_attempt(format!("Connecting to {}{via}", options.endpoint.address()));
        let request = self.rust().request;
        let lost = self.lost_site();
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
                        // The user may have trusted this key for the lost connection only.
                        let prompt = match prompt {
                            Prompt::HostKey { proxy: false, saved_fingerprint: None, fingerprint, answer, .. }
                                if lost.as_ref().is_some_and(|site| site.has_key(&fingerprint)) =>
                            {
                                let _ = answer.send(TrustDecision::Once);
                                continue;
                            }
                            prompt => prompt,
                        };
                        // Only the verified session can request its first password.
                        let cached = match &prompt {
                            Prompt::Secret { is_passphrase: false, retry: false, verified_fingerprint: Some(fingerprint), .. }
                                if password.is_none() && options.wallet_id.is_none() => remembered::get(&options.endpoint, fingerprint),
                            _ => None,
                        };
                        let prompt = match (prompt, cached) {
                            (Prompt::Secret { is_passphrase: false, retry: false, answer, .. }, _) if password.is_some() => {
                                let _ = answer.send(password.take());
                                continue;
                            }
                            (Prompt::Secret { verified_fingerprint, answer, .. }, Some(secret)) => {
                                used_remembered = verified_fingerprint;
                                let _ = answer.send(Some(secret));
                                continue;
                            }
                            (other, _) => other,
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
                if let Some((_, key, value)) = object.as_mut().rust_mut().take_remembered(request, result.is_ok())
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
                        object.as_mut().stop_reconnecting();
                        object.as_mut().rust_mut().session = Some(Arc::new(session));
                        object.as_mut().rust_mut().active_site_limit = options.site_limit;
                        object.as_mut().rust_mut().active_upload_workers = options.upload_workers;
                        object.as_mut().rust_mut().active_parallel = options.parallel;

                        object.as_mut().report("Connected");
                        if *object.can_reconnect() && let Some(id) = options.profile_id {
                            object
                                .as_mut()
                                .set_last_saved_site(QString::from(id.to_string()));
                        } else {
                            object.as_mut().set_last_saved_site(QString::default());
                        }
                        object.as_mut().set_connected(true);
                        if let Some(generation) = history {
                            object.as_mut().remember_quickconnect(&options, generation);
                        }
                        if !options.local_start.is_empty() {
                            object
                                .as_mut()
                                .open_profile_local_folder(&QString::from(options.local_start));
                        }

                        object.load(options.remote_start);
                    }
                    Err(error) => object.connection_failed(&error),
                }
            });
        });
        self.rust_mut().task = Some(task);
    }

    fn cancel(mut self: Pin<&mut Self>) {
        if *self.mutating() {
            if *self.stoppable() {
                self.stop.store(true, Ordering::Relaxed);
                self.as_mut().set_stoppable(false);
                self.set_status(QString::from("Stopping…"));
            }
            return;
        }
        self.as_mut().stop_reconnecting();
        let checking = *self.checking();
        self.as_mut().abort_request();
        self.as_mut().report("Cancelled");
        self.settle_unconfirmed(checking);
    }

    fn disconnect(mut self: Pin<&mut Self>) {
        if *self.mutating() {
            return;
        }
        self.as_mut().stop_reconnecting();
        self.as_mut().disconnect_session();
        self.report("Disconnected");
    }

    fn disconnect_session(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().active_site_limit = None;
        self.as_mut().rust_mut().active_upload_workers = 1;
        self.as_mut().rust_mut().active_parallel = Default::default();
        self.as_mut().abort_request();
        self.as_mut().rust_mut().stop_completion();
        // The global queue retains the session until its workers finish cancellation.
        if !*self.can_reconnect() {
            self.as_mut().rust_mut().last_connection = None;
        }
        self.as_mut().rust_mut().session = None;
        self.as_mut().rust_mut().current_path = RemotePath::from(".");
        self.as_mut().rust_mut().entries.replace(Vec::new());
        {
            let mut state = self.as_mut().rust_mut();
            state.visited.clear();
            state.unconfirmed = None;
            state.tree.clear();
            state.tree_reads = Arc::new(Semaphore::new(2));
        }
        self.as_mut().set_remote_path(QString::default());
        self.as_mut().publish_rows();
        self.as_mut().publish_tree();
        self.set_connected(false);
    }

    fn abort_request(mut self: Pin<&mut Self>) {
        self.as_mut().stop_request();
        self.as_mut().set_checking(false);
        self.set_busy(false);
    }

    /// Ends the request, but not the busy state, for another request to take its place.
    fn stop_request(mut self: Pin<&mut Self>) {
        let ticket = self.secret_ticket().clone();
        if !ticket.is_empty() {
            self.as_mut().authentication_finished(&ticket, false);
        }
        let mut state = self.as_mut().rust_mut();
        state.pending_remember = None;
        state.request += 1;
        if let Some(task) = state.task.take() {
            task.abort();
        }
        self.clear_request();
    }

    fn finish_request(mut self: Pin<&mut Self>) {
        self.as_mut().clear_request();
        self.as_mut().set_checking(false);
        self.set_busy(false);
    }

    fn clear_request(mut self: Pin<&mut Self>) {
        let mut state = self.as_mut().rust_mut();
        state.pending_remember = None;
        state.secret_fingerprint = None;
        state.remembered_rejected = false;
        state.task = None;
        state.host_answer = None;
        state.secret_answer = None;
        self.as_mut().set_host_prompt(QString::default());
        self.as_mut().set_saved_host_fingerprint(QString::default());
        self.as_mut().set_secret_prompt(QString::default());
        self.as_mut().set_secret_ticket(QString::default());
        self.as_mut().set_wallet_id(QString::default());
        self.as_mut().set_wallet_scope(QString::default());
        self.set_wallet_retry(false);
    }

    fn log_local_message(mut self: Pin<&mut Self>, message: &QString, debug: bool) {
        if debug {
            self.as_mut()
                .trace()
                .log(Level::Debug, "Debug:", || format!("Local · {message}"));
            return;
        }
        let message = message.to_string();
        let (_, text) = messages::split(&message);
        let prefix = &message[..message.len() - text.len()];
        self.append_message(format!("{prefix}Local · {text}"));
    }

    fn report(mut self: Pin<&mut Self>, message: impl Into<String>) {
        let message = self.as_mut().append_message(message);
        self.set_status(QString::from(message));
    }

    fn append_message(mut self: Pin<&mut Self>, message: impl Into<String>) -> String {
        let message = messages::plain(&message.into());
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
            if lines.len() >= 1000 {
                return;
            }
            lines.push((label, messages::plain(&text)));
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

    fn proxy_error(
        &self,
        kind: i32,
        host: &QString,
        port: i32,
        user: &QString,
        password: &QString,
    ) -> QString {
        let result = proxy_kind(kind).and_then(|kind| {
            kind.map(|kind| {
                Proxy::new(
                    kind,
                    &host.to_string(),
                    port,
                    &user.to_string(),
                    &zeroize::Zeroizing::new(password.to_string()),
                )
            })
            .transpose()
        });
        result
            .err()
            .map(|error| QString::from(format!("{error:#}")))
            .unwrap_or_default()
    }
    fn valid_replacement(&self, text: &QString) -> bool {
        let text = text.to_string();
        let mut chars = text.chars();
        chars
            .next()
            .is_some_and(fileclaw_sftp::local_names::valid_replacement)
            && chars.next().is_none()
    }
    fn max_transfers(&self) -> i32 {
        fileclaw_core::store::Limits::MAX
    }
    fn max_speed_kib(&self) -> i32 {
        fileclaw_core::store::MAX_SPEED_KIB as i32
    }
    fn conflict_keys(&self) -> QStringList {
        use fileclaw_core::store::ConflictAction::*;
        let mut keys = QStringList::default();
        for action in [
            Ask,
            Overwrite,
            OverwriteIfNewer,
            OverwriteIfSizeDiffers,
            OverwriteIfSizeDiffersOrNewer,
            Rename,
            Skip,
        ] {
            keys.append(QString::from(action.key()));
        }
        keys
    }
    fn windows_reserved(&self) -> QString {
        QString::from(fileclaw_sftp::local_names::WINDOWS_RESERVED)
    }
    fn proxy_password_host(&self) -> QString {
        self.rust()
            .dial_options
            .proxy()
            .and_then(Proxy::password_host)
            .map(QString::from)
            .unwrap_or_default()
    }

    fn set_proxy(
        mut self: Pin<&mut Self>,
        kind: i32,
        host: &QString,
        port: i32,
        user: &QString,
        password: &QString,
        fingerprint: &QString,
    ) -> QString {
        let kind = proxy_kind(kind);
        let proxy = kind.and_then(|kind| {
            kind.map(|kind| {
                let proxy = Proxy::new(
                    kind,
                    &host.to_string(),
                    port,
                    &user.to_string(),
                    &password.to_string(),
                )?;
                if kind == ProxyKind::Ssh && !fingerprint.is_empty() {
                    proxy.bind_password(&fingerprint.to_string())?;
                }
                Ok(proxy)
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

    fn publish_log(self: Pin<&mut Self>) {
        let state = self.rust();
        let format = |time: &str, message: &str| {
            if state.log_timestamps {
                format!("[{time}] {message}")
            } else {
                message.to_owned()
            }
        };
        let mut log = Vec::new();
        for (time, label, message) in &state.messages {
            if let Some(label) = label {
                log.push(format(time, &format!("{label:<10}{message}")));
                continue;
            }
            let (category, text) = messages::split(message);
            let line = format!("{category:<10}{text}");
            log.push(format(time, &line));
        }
        self.set_message_log(QString::from(log.join("\n")));
    }
}
