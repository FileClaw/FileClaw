import QtQuick
import QtCore
import QtQuick.Controls as Controls
import QtQuick.Templates as T
import QtQuick.Dialogs
import QtQuick.Layouts
import QtQml.Models
import org.kde.kirigami as Kirigami
import FileClaw.Bridge

Kirigami.ApplicationWindow {
    id: window

    required property var desktopServices
    required property var fileEditor
    required property var wallet
    required property var sleepInhibitor
    required property var trayIcon
    required property var filesystem
    required property string initialLocalPath
    required property string trustDirectory
    required property string siteFile
    required property string queueDirectory
    required property string initialHost
    required property string initialUser
    required property string initialPort
    required property url initialKey

    title: qsTr("FileClaw")
    width: Math.max(minimumWidth, desktopSettings.windowWidth)
    height: Math.max(minimumHeight, desktopSettings.windowHeight)
    // Give a fast local read time to populate the first frame without waiting on slow mounts.
    visible: false
    Timer {
        id: startupDelay
        interval: localBusy.interval
        running: true
        onTriggered: window.showInitialWindow()
    }
    function showInitialWindow() {
        startupDelay.stop();
        desktopSettings.maximized ? showMaximized() : showNormal();
    }
    minimumWidth: 840
    minimumHeight: 620
    property int normalWidth: 1040
    property int normalHeight: 760
    onWidthChanged: if (visibility === Window.Windowed) normalWidth = width
    onHeightChanged: if (visibility === Window.Windowed) normalHeight = height
    // Hide and minimize lose the current visibility before a later launch
    // or tray click asks us to restore the window.
    onVisibilityChanged: visibility => {
        if (visibility === Window.Windowed || visibility === Window.Maximized)
            desktopSettings.maximized = visibility === Window.Maximized;
    }
    onClosing: close => {
        if (!lifecycle.mayClose(window.exiting)) {
            close.accepted = false;
            return;
        }
        if (!exiting && siteManager.visible && siteManagerLoader.item.dirty) {
            close.accepted = false;
            siteManagerLoader.item.beforeLeaving(() => {
                siteManagerLoader.item.close();
                Qt.callLater(window.quit);
            });
            return;
        }
        // Local copies of edited files are deleted without asking.
        if (queueOwner.transfersRunning) {
            close.accepted = false;
            if (!exiting) exitDialog.open();
            return;
        }
        // Closing again while the question is open quits without an answer.
        if (!exiting && !unattendedQuit && sessions.length > 1 && startupUndecided && !startupDialog.visible) {
            close.accepted = false;
            startupDialog.tabs = sessions.length;
            startupDialog.open();
            return;
        }
        // Quitting before the saved tabs are back must not replace them.
        if (panesRestored) desktopSettings.tabs = !desktopSettings.restoreSite ? "" : browser.save_tabs(sessions.map(tab => ({
            site: tab.profile, local: tab.disk.treePath, active: tab === currentTab, recent: tab.forgetSession ? "" : tab.label
        })));
        desktopSettings.windowWidth = normalWidth;
        desktopSettings.windowHeight = normalHeight;
        desktopSettings.sync();
    }

    Settings {
        id: desktopSettings
        objectName: "desktopSettings"
        category: "Desktop"
        property int windowWidth: 1040
        property int windowHeight: 760
        property bool maximized: false
        property bool showLog: true
        property bool showTrees: true // Legacy default for both panes.
        property bool showLocalTree: showTrees
        property bool showRemoteTree: showTrees
        property bool showToolbar: true
        property bool showQuick: true
        property var verticalState
        property bool showQueue: true
        property alias autoRemoveSuccessful: queue.autoRemoveSuccessful
        property int queueCompletion: 1
        property bool localHidden: false
        property bool remoteHidden: false
        property int fileActivation: 0
        property int folderActivation: 0
        // Filesize format: 0 bytes, 1 IEC, 2 binary with SI symbols, 3 decimal.
        property int sizeFormat: 0
        property bool thousandsSeparator: true
        property int sizeDecimals: 1
        // Date/time format: 0 system default, 1 ISO 8601, 2 custom strftime pattern.
        // Settings → File editing: 0 no default editor, 1 the desktop's text editor, 2 customEditor.
        property int editorMode: 1
        property string customEditor: ""
        // True: the desktop's program for the file type comes before the default editor.
        property bool useAssociations: true
        // Lines of "extension command arguments", checked before anything else.
        property string associations: ""
        property bool watchEdits: true
        // Settings → Language: empty for the system language. Read by main.cpp at startup.
        property string language: ""
        property int dateMode: 0
        property string dateCustom: "%Y-%m-%d"
        property int timeMode: 0
        property string timeCustom: "%H:%M"
        property int folderSort: 0
        property int nameSort: 0
        // Owner/Group column: true for the names from the server's listing, false for numeric IDs.
        property bool ownerNames: true
        // Passwords: false keeps every server password out of the desktop's password storage.
        property bool savePasswords: true
        property bool logTimestamps: false
        // Settings → Debug.
        property bool debugMenu: false
        property int debugLevel: 0
        property bool rawListing: false
        property var privateKeyFiles: []
        property bool useSshAgent: false
        property int dialTimeout: 12
        property int dialRetries: 0
        property int proxyType: 0
        property string proxyHost: ""
        property int proxyPort: 1080
        property string proxyUser: ""
        property string proxyFingerprint: ""
        property bool restoreSite: true
        property bool autoConnect: false
        property bool startupSiteManager: false
        property bool startupAsked: false
        // Interface: 0 Classic, 1 Explorer, 2 Widescreen, 3 Blackboard.
        property int paneLayout: 0
        property bool breadcrumbs: false
        // 0 above the file lists, 1 next to the transfer queue, 2 as a tab in the queue pane.
        property int logPosition: 0
        property bool swapPanes: false
        property bool trayIcon: false
        property bool preventSleep: true
        // 0 ask, 1 connect in a new tab, 2 connect in the current tab.
        property int alreadyConnected: 1
        property bool dragDisabled: false
        property bool compactRows: false
        property bool keepLinkPaths: false
        // Remote file search: use the server's find command where the account has a shell.
        property bool searchWithFind: true
        property string searchColumnLayout: ""
        property int searchHiddenColumns: 0
        property bool verifyDownloads: false
        property int downloadWorkers: 1
        property int downloadThreshold: 256
        property bool momentarySpeed: false
        onPaneLayoutChanged: window.resetPaneSizes()
        onSwapPanesChanged: window.resetPaneSizes()
        onMomentarySpeedChanged: queueOwner.set_momentary_speed(momentarySpeed)
        property string tabs: ""
        property string lastSite: ""
        property var panesState
        property var localPanesState
        property var remotePanesState
        property var bottomState
        property alias localFileZoom: localFiles.zoomLevel
        property alias remoteFileZoom: remoteFiles.zoomLevel
        property alias localTreeZoom: localZoom.level
        property alias remoteTreeZoom: remoteZoom.level
        property alias queueZoom: queue.zoomLevel
        property alias localColumnLayout: localFiles.columnLayout
        property alias remoteColumnLayout: remoteFiles.columnLayout
        property alias queueColumnLayout: queue.columnLayout
        property alias localHiddenColumns: localFiles.hiddenColumns
        property alias remoteHiddenColumns: remoteFiles.hiddenColumns
        property alias queueHiddenColumns: queue.hiddenColumns
        property alias localSort: localFiles.sortKey
        property alias remoteSort: remoteFiles.sortKey
        property alias localAscending: localFiles.ascending
        property alias remoteAscending: remoteFiles.ascending
        property alias localTypeWidth: localFiles.typeWidth
        property alias localSizeWidth: localFiles.sizeWidth
        property alias remoteTypeWidth: remoteFiles.typeWidth
        property alias remoteSizeWidth: remoteFiles.sizeWidth
        onLocalHiddenChanged: Qt.callLater(window.syncHidden)
        onRemoteHiddenChanged: Qt.callLater(window.syncHidden)
    }

    // Settings is built when first opened: creating it takes about a third of startup.
    QtObject {
        id: desktopPreferences
        readonly property bool visible: preferencesLoader.item?.visible ?? false
        function showPage(key) {
            preferencesLoader.active = true;
            preferencesLoader.item.showPage(key);
        }
    }
    Loader {
        id: preferencesLoader
        active: false
        sourceComponent: preferencesComponent
    }
    Component {
        id: preferencesComponent
        DesktopPreferences {
            parent: Controls.Overlay.overlay
            preferences: desktopSettings
            transfers: queueOwner
            keyBrowser: window.browser
            hostKeys: visible && page === "sftp" ? window.browser.review_host_keys(window.trustDirectory) : null
            onCopyFingerprint: fingerprint => window.desktopServices.copyText(fingerprint)
            trayAvailable: window.trayIcon.available
            fileEditor: window.fileEditor
            languages: window.desktopServices.languages()
            onForgetOldProxies: proxyCredentials.forgetPrevious()
            onForgetPasswords: {
                if (window.browser.forget_saved_passwords() > 0) window.removeSavedPasswords();
            }
            onPreferencesCommitted: window.applyConnectionPreferences()
            proxyPassword: proxyCredentials.proxyPassword
            onProxyPasswordEdited: (password, changedProxy) => proxyCredentials.storeProxyPassword(password, changedProxy)
        }
    }

    ProxyCredentials {
        id: proxyCredentials
        settings: desktopSettings
        wallet: window.wallet
        appWindow: window
        onLoaded: {
            window.applyConnectionPreferences();
            window.continueStartup();
        }
        onNotice: message => window.logError(message)
    }

    function syncHidden() {
        if (!local.busy && currentTab.appliedLocalHidden !== desktopSettings.localHidden) {
            currentTab.appliedLocalHidden = desktopSettings.localHidden;
            filesystem.setShowHidden(currentTab.appliedLocalHidden);
            local.set_show_hidden(currentTab.appliedLocalHidden);
        }
        if (!browser.busy && currentTab.appliedRemoteHidden !== desktopSettings.remoteHidden) {
            currentTab.appliedRemoteHidden = desktopSettings.remoteHidden;
            browser.set_show_hidden(currentTab.appliedRemoteHidden);
        }
    }

    readonly property var privateKeyFiles: Array.from(desktopSettings.privateKeyFiles || [])

    function applyConnectionPreferences(tab = currentTab) {
        const net = tab.net;
        net.set_key_preferences(privateKeyFiles, desktopSettings.useSshAgent);
        net.set_connection_preferences(desktopSettings.dialTimeout, desktopSettings.dialRetries);
        tab.proxyGeneration = proxyCredentials.proxyGeneration;
        net.set_proxy(proxyCredentials.proxyPasswordPending ? -1 : desktopSettings.proxyType, desktopSettings.proxyHost,
                      desktopSettings.proxyPort, desktopSettings.proxyUser,
                      desktopSettings.proxyType === 2 ? "" : proxyCredentials.proxyPassword, desktopSettings.proxyFingerprint);
        net.set_log_timestamps(desktopSettings.logTimestamps);
        applyDebugOptions();
    }
    // Every tab, so a connected tab in the background follows a change too.
    function applyDebugOptions() {
        for (const tab of sessions) tab.net.set_debug_options(desktopSettings.debugLevel, desktopSettings.rawListing);
    }
    readonly property var debugLevels: [qsTr("0 - None"), qsTr("1 - Warning"), qsTr("2 - Info"), qsTr("3 - Verbose"), qsTr("4 - Debug")]
    // Settings → Debug → Show debug menu: the menu goes in before Help, or comes out again.
    function syncDebugMenu() {
        const bar = window.menuBar;
        let index = -1;
        for (let i = 0; i < bar.count; ++i) if (debugMenu && bar.menuAt(i) === debugMenu) index = i;
        // Built the first time it is shown, since most people never turn it on.
        if (desktopSettings.debugMenu && !debugMenu) debugMenu = debugMenuComponent.createObject(window);
        if (desktopSettings.debugMenu && index < 0) bar.insertMenu(bar.count - 1, debugMenu);
        else if (!desktopSettings.debugMenu && index >= 0) bar.takeMenu(index);
    }
    Connections {
        target: desktopSettings
        function onDebugMenuChanged() { window.syncDebugMenu(); }
    }
    function folderOf(path) {
        return "file://" + path.replace(/\/[^/]*$/, "");
    }
    property Controls.Menu debugMenu: null
    Component {
        id: debugMenuComponent
        Controls.Menu {
            objectName: "debugMenu"
            title: qsTr("Debug")
            Controls.Menu {
                title: qsTr("Debug information in message log")
                Repeater {
                    model: window.debugLevels
                    Controls.MenuItem {
                        required property string modelData
                        required property int index
                        text: modelData
                        checkable: true
                        checked: desktopSettings.debugLevel === index
                        onTriggered: {
                            desktopSettings.debugLevel = index;
                            window.applyDebugOptions();
                        }
                    }
                }
            }
            Controls.MenuItem {
                text: qsTr("Show raw directory listing")
                checkable: true
                checked: desktopSettings.rawListing
                onTriggered: {
                    desktopSettings.rawListing = checked;
                    window.applyDebugOptions();
                }
            }
            Controls.MenuSeparator {}
            Controls.MenuItem {
                text: qsTr("Copy message log")
                icon.name: "edit-copy"
                enabled: browser.messageLog.length > 0
                onTriggered: desktopServices.copyText(browser.messageLog)
            }
            Controls.MenuItem {
                text: qsTr("Clear message log")
                icon.name: "edit-clear-history"
                enabled: browser.messageLog.length > 0
                onTriggered: browser.clear_message_log()
            }
            Controls.MenuSeparator {}
            Controls.MenuItem {
                text: qsTr("Open settings folder")
                icon.name: "folder-open"
                enabled: siteFile.length > 0
                onTriggered: Qt.openUrlExternally(window.folderOf(siteFile))
            }
            Controls.MenuItem {
                text: qsTr("Open transfer queue folder")
                icon.name: "folder-open"
                enabled: queueDirectory.length > 0
                onTriggered: Qt.openUrlExternally(window.folderOf(queueDirectory + "/"))
            }
        }
    }

    readonly property var dateFormat: ({ dateMode: desktopSettings.dateMode, dateCustom: desktopSettings.dateCustom,
                                         timeMode: desktopSettings.timeMode, timeCustom: desktopSettings.timeCustom })
    readonly property var sizeFormat: ({ mode: desktopSettings.sizeFormat, thousandsSeparator: desktopSettings.thousandsSeparator,
                                         decimals: desktopSettings.sizeDecimals })

    WindowLifecycle {
        id: lifecycle
        appWindow: window
        tray: window.trayIcon
        trayEnabled: desktopSettings.trayIcon
        maximized: desktopSettings.maximized
        saving: queueOwner.queueSaving
    }
    function restoreWindow() {
        startupDelay.stop();
        lifecycle.restoreWindow();
    }
    // Nobody may be there to answer a question when the finished queue quits the app.
    property bool unattendedQuit: false
    function quit(unattended = false) {
        unattendedQuit = unattended;
        lifecycle.quit();
        unattendedQuit = false;
    }

    // Ctrl+C in a terminal, or the system ending the app: quit as usual, but ask nothing.
    function terminate() {
        exiting = true;
        if (queueOwner.transfersRunning) stopWork();
        lifecycle.quit();
    }
    function stopWork() {
        queueOwner.stop_transfers();
        for (const tab of sessions) tab.net.disconnect();
    }

    // Hold off idle sleep while anything is transferring or a server operation runs.
    Binding {
        target: window.sleepInhibitor
        property: "active"
        value: desktopSettings.preventSleep
            && (queueOwner.transfersWorking || window.sessions.some(tab => window.workingOnServer(tab)
                || (tab.net.reconnectDelay > 0 && tab.net.reconnectDelay < 60)))
    }
    Binding {
        target: window.sleepInhibitor
        property: "reason"
        value: queueOwner.transfersRunning ? qsTr("Transferring files") : qsTr("Working on a server")
    }

    Component.onCompleted: {
        normalWidth = Math.max(minimumWidth, desktopSettings.windowWidth);
        normalHeight = Math.max(minimumHeight, desktopSettings.windowHeight);
        Qt.callLater(window.restoreDesktop);
    }

    property bool panesRestored: false
    function resetPaneSizes() {
        // Settings emit change signals while loading; only a real change resets sizes.
        if (!panesRestored) return;
        desktopSettings.panesState = undefined;
        desktopSettings.localPanesState = undefined;
        desktopSettings.remotePanesState = undefined;
        arrangePanes();
        restorePaneSizes();
    }
    // Swap puts the remote side first. Blackboard keeps the trees on the outer edges.
    function arrangePanes() {
        const swap = desktopSettings.swapPanes;
        const outer = desktopSettings.paneLayout === 3;
        const order = (view, first) => { if (view.itemAt(0) !== first) view.moveItem(1, 0); };
        order(panes, swap ? remotePane : localPane);
        order(localPanes, outer && swap ? localFiles : localTreePane);
        order(remotePanes, outer && !swap ? remoteFiles : remoteTreePane);
    }

    // SplitView restores preferred sizes without removing existing QML bindings.
    // Install responsive defaults only for splits without a saved position.
    function restorePaneSizes() {
        if (!desktopSettings.panesState || !panes.restoreState(desktopSettings.panesState)) {
            localPane.Controls.SplitView.preferredWidth = Qt.binding(() => (panes.width - 6) / 2);
            localPane.Controls.SplitView.preferredHeight = Qt.binding(() => (panes.height - 6) / 2);
        }
        const restoreTree = (split, tree, state) => {
            if (state && split.restoreState(state)) return;
            tree.Controls.SplitView.preferredHeight = Qt.binding(() => split.height * 0.48);
            tree.Controls.SplitView.preferredWidth = Qt.binding(() => split.width * 0.35);
        };
        restoreTree(localPanes, localTreePane, desktopSettings.localPanesState);
        restoreTree(remotePanes, remoteTreePane, desktopSettings.remotePanesState);
    }

    function restoreDesktop() {
        arrangePanes();
        if (!desktopSettings.verticalState || !vertical.restoreState(desktopSettings.verticalState)) {
            topLog.Controls.SplitView.preferredHeight = Qt.binding(() => Math.min(96, vertical.height * 0.15));
            bottomPanes.Controls.SplitView.preferredHeight = Qt.binding(() => Math.min(132, vertical.height * 0.22));
        }
        restorePaneSizes();
        if (!desktopSettings.bottomState || !bottomPanes.restoreState(desktopSettings.bottomState))
            sideLog.Controls.SplitView.preferredWidth = Qt.binding(() => bottomPanes.width * 0.4);
        panesRestored = true;
        proxyCredentials.loadProxyPassword();
        window.applyConnectionPreferences();
        window.syncDebugMenu();
        queueOwner.set_momentary_speed(desktopSettings.momentarySpeed);
        const saved = browser.restore_tabs(desktopSettings.tabs, desktopSettings.lastSite,
                                            desktopSettings.restoreSite, desktopSettings.autoConnect,
                                            desktopSettings.startupSiteManager);
        const sites = Array.from(browser.siteRows || []);
        const restored = [firstTab];
        let front = firstTab;
        for (let i = 0; i < saved.length; ++i) {
            const tab = i ? tabFactory.createObject(window, { serial: ++nextSerial }) : firstTab;
            if (i) restored.push(tab);
            if (saved[i].active) front = tab;
            tab.openInitialFolder(saved[i].local);
            const recent = saved[i].recent;
            if (recent) {
                tab.label = recent.label;
                tab.form = [recent.host, recent.user, recent.port, recent.key, recent.useKey ? 1 : 0];
                if (tab === firstTab) quickBar.restoreForm(tab.form);
            }
            if (desktopSettings.restoreSite) {
                tab.profile = saved[i].site;
                tab.waiting = !!saved[i].site && !saved[i].connect;
            }
            if (saved[i].connect) {
                tab.profile = saved[i].site;
                // What the tab is called once it is connected, so that the tabs don't move then.
                tab.label = sites.find(row => row.id === tab.profile)?.label || "";
                if (tab === front) startup.unshift(tab);
                else startup.push(tab);
            }
        }
        sessions = restored;
        filesystem.setShowHidden(desktopSettings.localHidden);
        activate(front);
        openSitesAtStartup = desktopSettings.startupSiteManager;
        continueStartup();
    }

    // Tabs that log in at startup and haven't begun to. All of them do so where they are, without
    // coming to the front, but one at a time for each server: a host key accepted or a password
    // entered for the first then counts for the rest.
    property var startup: []
    property bool openSitesAtStartup: false
    function continueStartup() {
        if (exiting || proxyCredentials.proxyPasswordPending) return;
        if (openSitesAtStartup) {
            openSitesAtStartup = false;
            siteManager.open();
        }
        for (const tab of Array.from(startup)) {
            if (sessions.some(other => other.starting && serverOf(other) === serverOf(tab))) continue;
            startup = startup.filter(other => other !== tab);
            logIn(tab, true);
        }
        showQuestion();
    }
    // Every login first meets the same SSH proxy, if there is one.
    function serverOf(tab) {
        const site = Array.from(browser.siteRows || []).find(row => row.id === tab.profile);
        return site && desktopSettings.proxyType !== 4 ? site.host + " " + site.port : "";
    }
    function logIn(tab, starting) {
        applyConnectionPreferences(tab);
        tab.unattended = true;
        tab.starting = starting;
        if (!tab.net.connect_site(tab.profile, trustDirectory)) tab.unattended = tab.starting = false;
    }

    // A login at startup that needs an answer waits until the tab in front is done and nothing
    // else is open. Then its tab comes to the front to ask, and the previous one returns.
    property var askingTab: null
    property var previousTab: null
    function showQuestion() {
        if (askingTab !== currentTab) askingTab = previousTab = null;
        if (exiting || !tabsReady || currentTab.starting) return;
        const next = sessions.find(tab => tab.asking);
        if (next) {
            const previous = askingTab ? previousTab : currentTab;
            activate(next);
            askingTab = next;
            previousTab = previous;
        } else if (askingTab) {
            // The next tab for the same server may be about to ask as well.
            const server = serverOf(askingTab);
            if (startup.concat(sessions.filter(tab => tab.starting)).some(tab => serverOf(tab) === server)) return;
            const previous = previousTab;
            askingTab = previousTab = null;
            if (sessions.includes(previous)) activate(previous);
        }
    }
    onTabsReadyChanged: if (tabsReady) Qt.callLater(showQuestion)

    // After a login, restored tabs for the same server log in too, without being opened first.
    function connectWaiting(session) {
        if (!session?.net?.connected) return;
        const site = session.net.current_site();
        const sites = Array.from(session.net.siteRows || []);
        for (const tab of sessions) {
            if (!tab.waiting || tab.net.busy || tab.net.connected) continue;
            const saved = sites.find(row => row.id === tab.profile);
            if (!saved || ["host", "user", "port"].some(key => saved[key] !== site[key])) continue;
            logIn(tab, false);
        }
    }

    FileDialog {
        id: queueExport
        property var rows: []
        title: qsTr("Export transfers")
        fileMode: FileDialog.SaveFile
        defaultSuffix: "csv"
        nameFilters: [qsTr("CSV files (*.csv)")]
        onAccepted: {
            const error = queueOwner.export_queue(selectedFile, rows);
            if (error) window.logError(error);
            rows = [];
        }
        onRejected: rows = []
    }

    QueueCompletion {
        id: completionActions
        appWindow: window
        pane: queue
        owner: queueOwner
    }

    ConnectionBrowser {
        id: queueOwner
        verifyDownloads: desktopSettings.verifyDownloads
        downloadWorkers: desktopSettings.downloadWorkers
        downloadThreshold: desktopSettings.downloadThreshold
        onWorkSubmitted: lifecycle.completion = null
        onQueueFinished: lifecycle.scheduleCompletion(completionActions.queueFinished)
        Component.onCompleted: initialize_queue(window.queueDirectory)
        onTransferErrorChanged: if (transferError.length) window.logError(transferError)
        onTransfersRunningChanged: if (!transfersRunning && window.exiting) Qt.callLater(window.close)
        onSessionLost: serial => {
            if (!window.exiting) window.sessions.find(tab => tab.serial === serial)?.net.connection_lost();
        }
        onEditReady: path => {
            if (desktopSettings.watchEdits && !window.fileEditor.watch(path)) {
                window.logError(qsTr("Could not monitor changes. Reopen the remote file to try again."));
                return;
            }
            const error = window.fileEditor.open(path, window.editSettings);
            if (error) window.logError(error);
        }
        onDiscardEdit: path => window.fileEditor.discard(path)
        onEditPromptReady: Qt.callLater(window.showNextChange)
        onEditEnded: (edit, path, name) => {
            window.fileEditor.unwatch(path);
            if (editChangedDialog.visible && editChangedDialog.entry.edit === edit) editChangedDialog.close();
            browser.log_local_message(qsTr("%1 is no longer on the server, so changes to it can no longer be uploaded. The local copy stays at %2 until you quit.")
                                      .arg(name).arg(path), false);
        }
        onDestinationChanged: (remote, serial, folder) => {
            for (const tab of window.sessions) {
                if (remote && tab.serial === serial && tab.net.connected && tab.net.remotePath === folder)
                    tab.refreshRemote.restart();
                if (!remote && tab.disk.shows_directory(folder)) tab.refreshLocal.restart();
            }
        }
    }

    component Session: QtObject {
        id: session
        property int serial: 0
        property string profile: ""
        property int proxyGeneration: -1
        // Restored from the last run with a saved site, and not connected since.
        property bool waiting: false
        // Logging in because another tab did, or again after losing the connection. A background
        // tab never opens a dialog.
        property bool unattended: false
        // One of those logins, at startup: it waits for an answer instead of stopping.
        property bool starting: false
        property bool asking: false
        property string unattendedTicket: ""
        // What the password storage said about that ticket, if it had no password for it.
        property string unattendedStatus: ""
        function answerUnattended() {
            if (!net.hostPrompt && !net.secretPrompt) return;
            if (window.currentTab === session) {
                if (net.hostPrompt) hostDialog.open();
                else window.requestCredentials(net.secretTicket, unattendedTicket === net.secretTicket ? unattendedStatus : "");
            } else if (net.secretPrompt && net.walletId && !net.walletRetry) {
                unattendedTicket = net.secretTicket;
                unattendedStatus = "";
                window.wallet.lookup(window, net.secretTicket, net.walletId, net.walletScope);
            } else {
                stopUnattended();
            }
        }
        function stopUnattended() {
            if (starting) {
                asking = true;
                Qt.callLater(window.showQuestion);
                return;
            }
            net.cancel();
            net.log_local_message(qsTr("Not logged in automatically because the server needs an answer from you. Use Reconnect to log in."), false);
        }
        property Timer reconnect: Timer {
            interval: session.net.reconnectDelay * 1000
            repeat: true
            running: session.net.reconnectDelay > 0 && !session.net.busy
            onTriggered: {
                if (!queueOwner.awaits_session(session.net)) {
                    session.net.disconnect();
                    return;
                }
                window.applyConnectionPreferences(session);
                session.net.restore_connection();
                session.unattended = session.net.busy;
            }
        }
        property Connections walletEvents: Connections {
            target: window.wallet
            enabled: session.unattended
            function onLookupFinished(ticket, status, password) {
                if (session.unattendedTicket !== ticket || session.unattendedStatus) return;
                if (session.net.secretTicket !== ticket || !session.net.secretPrompt) return;
                if (status === "found" && session.net.submit_wallet_secret(ticket, password)) return;
                session.unattendedStatus = status;
                // Opened meanwhile: ask as usual.
                if (window.currentTab === session) session.answerUnattended();
                else session.stopUnattended();
            }
        }
        property bool forgetSession: false
        property string label: ""
        property string initialFolder: ""
        property int linkFileAction: 0
        property int linkFolderAction: 0
        property string pendingProfileFolder: ""
        property bool appliedLocalHidden: false
        property bool appliedRemoteHidden: false
        property var form
        property FolderHistory localVisits: FolderHistory { browser: session.disk }
        property FolderHistory remoteVisits: FolderHistory { browser: session.net }
        property var localHistory: []
        property var remoteHistory: []
        function remember(history, path) {
            return path ? [path].concat(history.filter(item => item !== path)).slice(0, 20) : history;
        }
        property var localSelection: []
        property var remoteSelection: []
        // Built when this tab first searches below a folder.
        property var searchPane: null
        // The search result to select once its folder is listed.
        property string wantedEntry: ""
        function forgetWanted() { if (!net.busy) wantedEntry = ""; }
        property string lastLocalPath: ""
        property string lastRemotePath: ""
        // Name of the child of `path` that leads to `previous`, when moving up toward an ancestor.
        function childToward(path, previous) {
            if (!path || !previous) return "";
            const prefix = path.endsWith("/") ? path : path + "/";
            return previous.startsWith(prefix) ? previous.slice(prefix.length).split("/")[0] : "";
        }
        property ConnectionBrowser net: ConnectionBrowser {
            keepLinkPaths: desktopSettings.keepLinkPaths
            Component.onCompleted: initialize_sites(window.siteFile)
            // The window answers the prompts of the current tab.
            onHostPromptChanged: if (hostPrompt && session.unattended && window.currentTab !== session)
                Qt.callLater(session.answerUnattended)
            onSecretPromptChanged: if (secretPrompt && session.unattended && window.currentTab !== session)
                Qt.callLater(session.answerUnattended)
            onEntryChanged: entryId => {
                session.remoteSelection = [entryId];
                if (window.currentTab === session) remoteFiles.revealEntry(entryId);
            }
            onListingOutdated: {
                const current = window.currentTab === session;
                if (current) remoteFiles.holdPlace();
                keep_selection(current ? remoteFiles.selected.map(row => row.entryId) : session.remoteSelection);
            }
            onSelectionKept: ids => {
                session.remoteSelection = ids;
                Qt.callLater(() => {
                    if (window.currentTab === session) remoteFiles.restoreSelection(ids);
                });
            }
            onRemotePathChanged: {
                const child = session.childToward(remotePath, session.lastRemotePath);
                session.lastRemotePath = remotePath;
                if (child && window.currentTab === session) remoteFiles.revealFolder(child);
                session.searchPane?.folderOpened(remotePath);
                session.remoteVisits.visit(remotePath);
                session.remoteHistory = session.remember(session.remoteHistory, remotePath);
            }
            onAuthenticationFinished: (ticket, success) => window.wallet.authenticationFinished(ticket, success)
            onBusyChanged: if (busy) {
                session.waiting = false;
                window.startup = window.startup.filter(tab => tab !== session);
            } else {
                session.unattended = session.starting = session.asking = false;
                Qt.callLater(window.continueStartup);
                session.remoteVisits.pending = -1;
                // After remoteListed, or without one if the folder could not be read.
                Qt.callLater(session.forgetWanted);
            }
            onRemoteListed: {
                queueOwner.end_deleted_edits(session.net);
                if (!session.wantedEntry) return;
                session.searchPane.leave();
                if (window.currentTab === session) remoteFiles.revealFolder(session.wantedEntry);
            }
            onConnectedChanged: {
                if (connected) {
                    queueOwner.attach_session(session.net, session.serial);
                    session.forgetSession = !canReconnect;
                    session.label = current_site().label;
                    session.profile = canReconnect ? lastSavedSite : "";
                    proxyCredentials.authenticated(session.proxyGeneration, proxy_password_host());
                    Qt.callLater(window.connectWaiting, session);
                } else {
                    queueOwner.detach_session(session.serial);
                    session.pendingProfileFolder = "";
                }
            }
            onLinkResolved: (id, folder) => {
                if (window.currentTab === session)
                    remoteFiles.activateLink(id, folder, session.linkFileAction, session.linkFolderAction);
            }
            onOpenProfileLocalFolder: path => {
                session.pendingProfileFolder = path;
                session.openFolder();
            }
        }
        property LocalBrowser disk: LocalBrowser {
            keepLinkPaths: desktopSettings.keepLinkPaths
            property int fileAction: 0
            property int folderAction: 0
            onLogMessage: (message, debug) => session.net.log_local_message(message, debug)
            onLinkResolved: (id, folder) => {
                if (window.currentTab === session)
                    localFiles.activateLink(id, folder, fileAction, folderAction);
            }
            onEntryChanged: entryId => {
                session.localSelection = [entryId];
                if (window.currentTab === session) localFiles.revealEntry(entryId);
            }
            onSelectionKept: ids => {
                session.localSelection = ids;
                Qt.callLater(() => {
                    if (window.currentTab === session) localFiles.restoreSelection(ids);
                });
            }
            onPathChanged: {
                const child = session.childToward(path, session.lastLocalPath);
                session.lastLocalPath = path;
                if (child && window.currentTab === session) localFiles.revealFolder(child);
                session.localVisits.visit(path);
                session.localHistory = session.remember(session.localHistory, path);
            }
            onBusyChanged: if (!busy) {
                session.localVisits.pending = -1;
                Qt.callLater(session.openFolder);
            }
        }
        function openInitialFolder(path) {
            // Before anything is read, so that no list is read twice.
            if (!disk.busy && !net.busy) {
                appliedLocalHidden = desktopSettings.localHidden;
                disk.set_show_hidden(appliedLocalHidden);
                appliedRemoteHidden = desktopSettings.remoteHidden;
                net.set_show_hidden(appliedRemoteHidden);
            }
            initialFolder = path || window.initialLocalPath;
            disk.navigate(initialFolder);
        }
        function openFolder() {
            if (disk.busy) return;
            if (initialFolder) {
                const fallback = !disk.path && initialFolder !== window.initialLocalPath;
                initialFolder = "";
                if (fallback) {
                    disk.navigate(window.initialLocalPath);
                    return;
                }
            }
            if (net.connected && pendingProfileFolder.length) {
                const path = pendingProfileFolder;
                pendingProfileFolder = "";
                disk.navigate(path);
            }
        }
        property Timer refreshRemote: Timer {
            interval: 150
            onTriggered: {
                if (!session.net.connected) return;
                if (session.net.busy) restart();
                else session.net.refresh();
            }
        }
        property Timer refreshLocal: Timer {
            interval: 150
            onTriggered: {
                if (session.disk.busy) restart();
                else session.disk.refresh();
            }
        }
    }
    Session { id: firstTab }
    Component { id: tabFactory; Session {} }
    property int nextSerial: 0
    property var sessions: [firstTab]
    property var currentTab: firstTab
    readonly property var browser: currentTab.net
    readonly property var local: currentTab.disk

    // Not while a tab waits for a password or for the user to check a host key.
    function workingOnServer(tab) {
        return tab.searchPane?.search.running || (tab.net.busy && !tab.net.hostPrompt && !tab.net.secretPrompt);
    }
    // For the activity lights. Every request to a server, in any tab, both sends and receives.
    readonly property bool serverBusy: sessions.some(workingOnServer)
    readonly property string activityDetails: [
        qsTr("Download: %1").arg(queue.speedText(queue.speeds.download)),
        qsTr("Upload: %1").arg(queue.speedText(queue.speeds.upload)),
        qsTr("Local computer: %1").arg(local.status || qsTr("Ready")),
        qsTr("Remote server: %1").arg(browser.status || (browser.connected ? qsTr("Ready") : qsTr("Disconnected")))
    ].join("\n")

    // The busy states the window shows. A quick directory read, such as a refresh, ends before
    // they turn on, so the toolbar doesn't flash. Connecting and changes to the server show at
    // once.
    BusyDelay {
        id: localBusy
        busy: window.local.busy
    }
    BusyDelay {
        id: remoteBusy
        busy: browser.busy
        immediate: !browser.connected || browser.mutating
    }

    Connections {
        target: window.local
        function onBusyChanged() {
            if (!local.busy) {
                if (startupDelay.running && local.path) window.showInitialWindow();
                Qt.callLater(window.syncHidden);
            }
        }
        function onTreePathChanged() { if (local.treePath) window.filesystem.navigate(local.treePath); }
    }

    function activate(tab) {
        if (currentTab !== tab) {
            currentTab.form = quickBar.form();
            currentTab.localSelection = localFiles.selected.map(row => row.entryId);
            currentTab.remoteSelection = remoteFiles.selected.map(row => row.entryId);
            currentTab = tab;
            quickBar.restoreForm(tab.form || [initialHost, initialUser, initialPort, initialKey, initialKey.toString() ? 1 : 0]);
            if (local.treePath) filesystem.navigate(local.treePath);
            filesystem.setShowHidden(desktopSettings.localHidden);
            browser.initialize_sites(siteFile);
            applyConnectionPreferences();
            syncHidden();
            Qt.callLater(function() {
                if (window.currentTab !== tab) return;
                localFiles.restoreSelection(tab.localSelection);
                remoteFiles.restoreSelection(tab.remoteSelection);
            });
        }
        if (tab.asking) {
            tab.asking = false;
            Qt.callLater(tab.answerUnattended);
        }
        siteManager.select(tab.profile);
    }

    // Work that can take long, such as deleting folders, goes on in its tab meanwhile.
    readonly property bool tabsReady: actionsReady && (!browser.busy || browser.connected || currentTab.unattended)
        && (!browser.mutating || browser.stoppable) && !localFiles.dragging && !remoteFiles.dragging
    Controls.Action {
        id: newTab
        text: qsTr("New tab")
        shortcut: "Ctrl+T"
        enabled: window.tabsReady
        onTriggered: {
            const tab = tabFactory.createObject(window, { serial: ++window.nextSerial });
            tab.openInitialFolder(window.initialLocalPath);
            window.sessions = window.sessions.concat([tab]);
            window.activate(tab);
            quickBar.focusHost();
        }
    }
    Controls.Action {
        id: closeTab
        text: qsTr("Close tab")
        shortcut: "Ctrl+W"
        enabled: window.canClose(window.currentTab)
        onTriggered: window.closeSession(window.currentTab)
    }
    // Not while the tab changes something on its server.
    function canClose(tab) {
        return tabsReady && sessions.length > 1 && !tab.net.mutating;
    }
    function closeSession(tab) {
        const index = sessions.indexOf(tab);
        if (!canClose(tab) || index < 0) return;
        tab.disk.cancel();
        const wasCurrent = currentTab === tab;
        startup = startup.filter(item => item !== tab);
        tab.net.disconnect();
        sessions = sessions.filter(item => item !== tab);
        if (wasCurrent) activate(sessions[Math.min(index, sessions.length - 1)]);
        tab.searchPane?.destroy();
        tab.searchPane = null;
        if (tab !== firstTab) tab.destroy();
    }
    Shortcut {
        sequence: "Ctrl+Tab"
        enabled: window.tabsReady
        onActivated: window.activate(window.sessions[(window.sessions.indexOf(window.currentTab) + 1) % window.sessions.length])
    }

    ZoomShortcuts {
        enabled: window.actionsReady
        views: [localFiles.listZoom, remoteFiles.listZoom, localZoom, remoteZoom, queue.listZoom]
            .concat(window.currentTab.searchPane ? [window.currentTab.searchPane.listZoom] : [])
    }

    // Some mouse drivers send browser keys or Alt+arrows instead of mouse buttons.
    readonly property var navigationPane: localPane.hovered ? localPane : remotePane.hovered ? remotePane
        : localPane.activeFocus ? localPane : remotePane.activeFocus ? remotePane : null
    Shortcut {
        sequences: ["Back", "Alt+Left"]
        enabled: window.actionsReady && !!window.navigationPane
        onActivated: window.navigationPane.history.move(Qt.BackButton)
    }
    Shortcut {
        sequences: ["Forward", "Alt+Right"]
        enabled: window.actionsReady && !!window.navigationPane
        onActivated: window.navigationPane.history.move(Qt.ForwardButton)
    }

    Shortcut {
        sequence: "F6"
        enabled: window.actionsReady
        onActivated: {
            if (localFiles.listFocused && browser.connected) window.remoteView.focusList();
            else localFiles.focusList();
        }
    }
    Controls.Action {
        id: showFailures
        text: qsTr("Show failed transfers")
        shortcut: "Ctrl+Shift+F"
        enabled: window.actionsReady
        onTriggered: {
            desktopSettings.showQueue = true;
            queue.focusFailures();
        }
    }

    // Startup settings changed from their defaults are an answer already.
    readonly property bool startupUndecided: !desktopSettings.startupAsked && desktopSettings.restoreSite
        && !desktopSettings.autoConnect && !desktopSettings.startupSiteManager
    StartupDialog {
        id: startupDialog
        parent: Controls.Overlay.overlay
        onChosen: (restoreTabs, connect) => {
            desktopSettings.restoreSite = restoreTabs;
            desktopSettings.autoConnect = connect;
            desktopSettings.startupAsked = true;
            Qt.callLater(window.quit);
        }
    }

    property bool exiting: false
    QuitDialog {
        id: exitDialog
        parent: Controls.Overlay.overlay
        onAccepted: {
            window.exiting = true;
            window.stopWork();
            if (!queueOwner.transfersRunning) window.close();
        }
    }
    readonly property bool canTransfer: queueOwner.queueReady && browser.connected && browser.remotePath.length > 0
        && !browser.busy && !local.busy && !localFiles.sorting && !remoteFiles.sorting && local.path.length > 0

    function connectNow() {
        connectWhere({ quick: quickBar.form().concat(quickBar.password) });
    }

    // Saved-site and Quickconnect connections follow the "already connected" setting
    // when the current tab is busy or connected. Returns false if a site connect failed at once.
    function connectSite(id) {
        return connectWhere({ site: id });
    }
    function connectWhere(request) {
        if (!browser.connected && !browser.busy) return startConnection(request);
        const choice = desktopSettings.alreadyConnected;
        if (choice === 1 || choice === 2) return startConnection(request, choice === 1);
        alreadyConnectedDialog.request = request;
        alreadyConnectedDialog.open();
        return true;
    }
    function startConnection(request, newTabFirst) {
        if (newTabFirst) {
            const tab = tabFactory.createObject(window, { serial: ++window.nextSerial });
            tab.openInitialFolder(local.treePath);
            window.sessions = window.sessions.concat([tab]);
            window.activate(tab);
        }
        if (request.site !== undefined) return browser.connect_site(request.site, window.trustDirectory);
        const q = request.quick;
        // Only now: a cancelled "Already connected" dialog leaves the password in its field.
        quickBar.clearPassword();
        if (newTabFirst) quickBar.restoreForm([q[0], q[1], q[2], q[3], q[4] ? 1 : 0]);
        browser.connect_to(q[0], q[1], q[2], q[3], q[4], q[5], window.trustDirectory);
        return true;
    }

    Controls.Dialog {
        id: alreadyConnectedDialog
        objectName: "alreadyConnectedDialog"
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(480, parent.width - 32)
        modal: true
        title: qsTr("Already connected")
        property var request: ({})
        footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
        onAboutToShow: {
            inNewTab.checked = desktopSettings.alreadyConnected !== 2;
            inCurrentTab.checked = !inNewTab.checked;
            alwaysDoThis.checked = false;
        }
        onAccepted: {
            if (alwaysDoThis.checked) desktopSettings.alreadyConnected = inNewTab.checked ? 1 : 2;
            if (!window.startConnection(request, inNewTab.checked) && request.site !== undefined) siteManager.open();
            request = {};
        }
        onRejected: request = {}
        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("This tab is already connected to a server.")
            }
            Controls.RadioButton { id: inNewTab; objectName: "connectInNewTab"; text: qsTr("Connect in a new tab") }
            Controls.RadioButton { id: inCurrentTab; objectName: "connectInCurrentTab"; text: qsTr("Disconnect and connect in the current tab") }
            Controls.CheckBox { id: alwaysDoThis; objectName: "alwaysDoThis"; text: qsTr("Always do this") }
        }
    }

    FileDialog {
        id: keyPicker
        title: qsTr("Choose an SSH private key")
        onAccepted: quickBar.selectKey(selectedFile)
    }

    // Site Manager is built when first used; the window needs only its site list before then.
    QtObject {
        id: siteManager
        readonly property var entries: Array.from(browser.siteRows || [])
        readonly property bool visible: siteManagerLoader.item?.visible ?? false
        // The site to select when Site Manager is next built.
        property string pendingEntry: ""
        function load() {
            siteManagerLoader.active = true;
            return siteManagerLoader.item;
        }
        function select(id) {
            if (siteManagerLoader.item) siteManagerLoader.item.entryId = id;
            else pendingEntry = id;
        }
        function open() { load().open(); }
        function copyConnection() { load().copyConnection(); }
        function importSites() { load().importSites(); }
        function exportSites() { load().exportSites(); }
    }
    Loader {
        id: siteManagerLoader
        active: false
        sourceComponent: siteManagerComponent
        onLoaded: item.entryId = siteManager.pendingEntry
    }
    Component {
        id: siteManagerComponent
        SiteManager {
            privateKeyFiles: window.privateKeyFiles
            transfers: queueOwner
            currentLocalPath: local.treePath
            parent: Controls.Overlay.overlay
            bridge: browser
            trustDirectory: window.trustDirectory
            connectSite: id => window.connectSite(id)
            savePasswords: desktopSettings.savePasswords
        }
    }

    readonly property bool actionsReady: !exiting && !exitDialog.visible && !alreadyConnectedDialog.visible && !clearPrivateData.visible && !hostDialog.visible && !secretDialog.visible
        && !siteManager.visible && !desktopPreferences.visible && !keyPicker.visible
        && !bookmarks.visible && !shortcutsDialog.visible && !aboutDialog.visible
        && !localFiles.dialogOpen && !remoteFiles.dialogOpen && !queue.dialogOpen

    Kirigami.Action {
        id: sitesAction
        text: qsTr("Site Manager")
        icon.name: "folder-remote"
        shortcut: "Ctrl+S"
        enabled: window.actionsReady
        onTriggered: siteManager.open()
    }
    Kirigami.Action {
        id: refreshAction
        text: qsTr("Refresh")
        icon.name: "view-refresh"
        shortcut: "F5"
        enabled: window.actionsReady
        onTriggered: {
            if (!local.busy) local.refresh();
            if (browser.connected && !browser.busy) browser.refresh();
        }
    }
    Kirigami.Action {
        id: reconnectAction
        text: qsTr("Reconnect")
        icon.name: "network-connect"
        shortcut: "Ctrl+R"
        enabled: window.actionsReady && !remoteBusy.shown && (browser.canReconnect || window.currentTab.profile.length > 0)
        onTriggered: {
            if (browser.busy) return;
            if (browser.canReconnect) browser.reconnect();
            else if (!browser.connect_site(window.currentTab.profile, window.trustDirectory)) siteManager.open();
        }
    }
    Kirigami.Action {
        id: disconnectAction
        text: qsTr("Disconnect")
        icon.name: "network-disconnect"
        shortcut: "Ctrl+D"
        // Also ends the attempts to restore a lost connection.
        enabled: window.actionsReady && (browser.connected || browser.reconnectDelay > 0) && !browser.mutating
        onTriggered: browser.disconnect()
    }
    Kirigami.Action {
        id: queueProcessAction
        icon.name: queueOwner.processing ? "media-playback-pause" : "media-playback-start"
        text: queueOwner.processing ? qsTr("Pause Queue") : qsTr("Process Queue")
        shortcut: "Ctrl+P"
        enabled: window.actionsReady && queueOwner.queueReady
        onTriggered: queueOwner.process_queue(!queueOwner.processing)
    }

    Kirigami.Action {
        id: cancelAction
        text: qsTr("Cancel")
        icon.name: "process-stop"
        enabled: local.stoppable || (remoteBusy.shown && (!browser.mutating || browser.stoppable))
        onTriggered: {
            local.cancel();
            if (browser.busy) browser.cancel();
        }
    }

    Controls.Action {
        id: showLogAction
        text: qsTr("Message log")
        icon.name: "view-list-text"
        checkable: true
        checked: desktopSettings.showLog
        onTriggered: desktopSettings.showLog = checked
    }
    Controls.Action {
        id: showLocalTreeAction
        text: qsTr("Local directory tree")
        icon.name: "sidebar-expand-left"
        checkable: true
        checked: desktopSettings.showLocalTree
        onTriggered: desktopSettings.showLocalTree = checked
    }
    Controls.Action {
        id: showRemoteTreeAction
        text: qsTr("Remote directory tree")
        icon.name: "sidebar-expand-right"
        checkable: true
        checked: desktopSettings.showRemoteTree
        onTriggered: desktopSettings.showRemoteTree = checked
    }
    Controls.Action {
        id: showQueueAction
        text: qsTr("Transfer queue")
        icon.name: "view-list-details"
        checkable: true
        checked: desktopSettings.showQueue
        onTriggered: desktopSettings.showQueue = checked
    }
    Controls.Action {
        id: showToolbarAction
        text: qsTr("Toolbar")
        icon.name: ""
        checkable: true
        checked: desktopSettings.showToolbar
        onTriggered: desktopSettings.showToolbar = checked
    }
    Controls.Action {
        id: showQuickAction
        text: qsTr("Quickconnect bar")
        icon.name: ""
        checkable: true
        checked: desktopSettings.showQuick
        onTriggered: desktopSettings.showQuick = checked
    }
    // The file list of the pane the user worked in last: its list, path, tree or Quick Search.
    // Ctrl+F, Ctrl+L and Ctrl+Shift+N act on that pane.
    property Item lastFileList: localFiles
    onActiveFocusItemChanged: {
        if (localPane.activeFocus) lastFileList = localFiles;
        else if (remotePane.activeFocus) lastFileList = remoteFiles;
    }
    // What the remote pane shows: its file list, or the search in its place.
    readonly property Item remoteView: currentTab.searchPane?.expanded ? currentTab.searchPane : remoteFiles
    readonly property Item currentPathBar: lastFileList === remoteFiles ? remotePathBar : localPathBar
    Controls.Action {
        id: editPathAction
        text: qsTr("Edit path")
        shortcut: "Ctrl+L"
        enabled: window.actionsReady && window.currentPathBar.enabled
        onTriggered: window.currentPathBar.edit()
    }
    Controls.Action {
        id: newFolderAction
        text: qsTr("New folder")
        shortcut: "Ctrl+Shift+N"
        enabled: window.actionsReady && window.lastFileList.canCreate && window.lastFileList.visible
        onTriggered: window.lastFileList.startNewFolder()
    }
    Controls.Action {
        id: breadcrumbsAction
        text: qsTr("Show paths as breadcrumbs")
        icon.name: ""
        checkable: true
        checked: desktopSettings.breadcrumbs
        onTriggered: desktopSettings.breadcrumbs = checked
    }
    // The message log with the focus, if one has it. Ctrl+F searches it then.
    readonly property Item focusedLog: [topLog, sideLog, queue.log].find(log => log.activeFocus) ?? null
    // Ctrl+F opens that list's Quick Search bar, or moves to it. Pressed in the bar, it closes it.
    Controls.Action {
        id: quickSearchAction
        text: qsTr("Quick Search")
        icon.name: ""
        shortcut: StandardKey.Find
        enabled: window.actionsReady
        onTriggered: {
            const list = window.focusedLog ?? (window.lastFileList === remoteFiles ? window.remoteView : localFiles);
            if (list.searchFocused) list.closeSearch();
            else list.openSearch();
        }
    }
    // Quick Search expanded to the folders below, with the name typed there.
    Controls.Action {
        id: searchAction
        text: qsTr("Search remote files…")
        icon.name: "system-search"
        shortcut: "F3"
        enabled: window.actionsReady && browser.connected && browser.remotePath.length > 0
        onTriggered: {
            const tab = window.currentTab;
            if (!tab.searchPane) tab.searchPane = searchFactory.createObject(searchArea, { session: tab });
            const text = remoteFiles.filterText;
            remoteFiles.closeSearch();
            tab.searchPane.expand(text);
        }
    }
    Component {
        id: searchFactory
        SearchPane {
            id: searchPane
            required property var session
            visible: active && session === window.currentTab
            Layout.fillWidth: true
            Layout.fillHeight: true
            browser: session.net
            canDownload: queueOwner.queueReady && !session.disk.busy && session.disk.path.length > 0
            canShow: window.actionsReady && !session.net.mutating
            useFind: desktopSettings.searchWithFind
            showHidden: desktopSettings.remoteHidden
            compactRows: desktopSettings.compactRows
            // One size for the list and the results in its place, whichever is zoomed.
            Binding on zoomLevel { value: remoteFiles.zoomLevel }
            onZoomLevelChanged: remoteFiles.zoomLevel = zoomLevel
            sizeFormat: window.sizeFormat
            dateFormat: window.dateFormat
            iconForFile: name => window.desktopServices.fileIcon(name)
            onColumnLayoutChanged: desktopSettings.searchColumnLayout = columnLayout
            onHiddenColumnsChanged: desktopSettings.searchHiddenColumns = hiddenColumns
            Component.onCompleted: {
                columnLayout = desktopSettings.searchColumnLayout;
                hiddenColumns = desktopSettings.searchHiddenColumns;
            }
            onGaveWay: remoteFiles.focusList()
            onShrunk: text => remoteFiles.openSearch(text)
            // The pane stays until the folder is listed, and if it cannot be.
            onShowEntry: (row, name) => {
                session.wantedEntry = name;
                if (!session.net.show_found(search, row)) {
                    session.wantedEntry = "";
                    return;
                }
                if (name.startsWith(".") && !desktopSettings.remoteHidden)
                    session.net.log_local_message(qsTr("Hidden remote files are not shown, so \"%1\" is not in the list").arg(name), false);
            }
            onDownload: (rows, start) => {
                queueOwner.queue_found(search, session.net, session.disk, rows, start);
                const target = start ? qsTr("Download to: %1") : qsTr("Added to the queue. Download to: %1");
                notice = queueOwner.transferError || target.arg(session.disk.path);
            }
            onCopyText: text => window.desktopServices.copyText(text)
        }
    }
    Controls.Action {
        id: localHiddenAction
        text: qsTr("Show hidden local files")
        icon.name: ""
        checkable: true
        checked: desktopSettings.localHidden
        onTriggered: desktopSettings.localHidden = checked
    }
    Controls.Action {
        id: remoteHiddenAction
        text: qsTr("Show hidden remote files")
        icon.name: ""
        checkable: true
        checked: desktopSettings.remoteHidden
        onTriggered: desktopSettings.remoteHidden = checked
    }

    BookmarkManager {
        id: bookmarks
        parent: Controls.Overlay.overlay
        browser: window.browser
        disk: window.local
        sites: siteManager.entries
    }
    Controls.Action {
        id: addBookmark
        text: qsTr("Add bookmark…")
        icon.name: "bookmark-new"
        shortcut: "Ctrl+B"
        enabled: window.actionsReady && browser.sitesReady
        onTriggered: bookmarks.edit(null, true)
    }
    Controls.Action {
        id: manageBookmarks
        text: qsTr("Manage bookmarks…")
        icon.name: "bookmarks-organize"
        shortcut: "Ctrl+Shift+B"
        enabled: window.actionsReady && browser.sitesReady
        onTriggered: bookmarks.manage(bookmarks.activeId, "")
    }
    Controls.Action {
        id: settingsAction
        text: qsTr("Settings…")
        icon.name: "configure"
        shortcut: "Ctrl+,"
        enabled: window.actionsReady
        onTriggered: desktopPreferences.showPage("connection")
    }
    Controls.Action {
        id: shortcutsAction
        text: qsTr("Keyboard shortcuts")
        icon.name: "preferences-desktop-keyboard"
        shortcut: "F1"
        enabled: window.actionsReady
        onTriggered: shortcutsDialog.open()
    }

    EditorDialog {
        id: shortcutsDialog
        parent: Controls.Overlay.overlay
        title: shortcutsAction.text
        width: Math.min(420, window.width - 32)
        footer: DialogButtons { standardButtons: Controls.Dialog.Close }
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            Repeater {
                model: [sitesAction, newTab, closeTab, {text: qsTr("Next tab"), shortcut: "Ctrl+Tab"},
                        {text: qsTr("Switch file panes"), shortcut: "F6"}, editPathAction,
                        newFolderAction, searchAction, refreshAction,
                        reconnectAction, disconnectAction, queueProcessAction, showFailures,
                        addBookmark, manageBookmarks, settingsAction, shortcutsAction]
                RowLayout {
                    required property var modelData
                    Layout.fillWidth: true
                    Controls.Label { Layout.fillWidth: true; text: parent.modelData.text }
                    Controls.Label { text: parent.modelData.shortcut; font.weight: Font.DemiBold }
                }
            }
        }
    }

    EditorDialog {
        id: aboutDialog
        parent: Controls.Overlay.overlay
        title: qsTr("About %1").arg(Qt.application.name)
        width: Math.min(520, window.width - 32)
        footer: DialogButtons { standardButtons: Controls.Dialog.Close }
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.largeSpacing * 2
                Kirigami.Icon {
                    source: "qrc:/icons/fileclaw.svg"
                    Layout.preferredWidth: Kirigami.Units.iconSizes.huge
                    Layout.preferredHeight: Layout.preferredWidth
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    Kirigami.Heading { text: Qt.application.name; level: 1 }
                    Controls.Label { text: qsTr("Version %1").arg(Qt.application.version) }
                    Controls.Label {
                        Layout.fillWidth: true
                        Layout.topMargin: Kirigami.Units.smallSpacing
                        wrapMode: Text.Wrap
                        text: qsTr("An SFTP client for browsing folders and transferring files between your computer and remote servers.")
                    }
                }
            }

            Kirigami.Separator { Layout.fillWidth: true }
            Kirigami.Heading { text: qsTr("Credits"); level: 2 }
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("Thank you to the people who build and maintain these projects.")
            }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 0
                Repeater {
                    model: [
                        { name: "russh", url: "https://github.com/Eugeny/russh", role: qsTr("SSH connections and authentication") },
                        { name: "russh-sftp", url: "https://github.com/AspectUnk/russh-sftp", role: qsTr("Remote file browsing and SFTP transfers") },
                        { name: "Tokio", url: "https://tokio.rs/", role: qsTr("Asynchronous networking and background tasks") },
                        { name: "CXX-Qt", url: "https://github.com/KDAB/cxx-qt", role: qsTr("Integration between Rust and Qt") },
                        { name: "Qt", url: "https://www.qt.io/", role: qsTr("Application framework and user interface") },
                        { name: "KDE Kirigami", url: "https://develop.kde.org/frameworks/kirigami/", role: qsTr("Desktop interface components") }
                    ]
                    RowLayout {
                        id: credit
                        required property var modelData
                        Layout.fillWidth: true
                        spacing: Kirigami.Units.largeSpacing
                        T.AbstractButton {
                            id: project
                            Layout.preferredWidth: projectWidth.advanceWidth + leftPadding + rightPadding
                            implicitHeight: contentItem.implicitHeight + 2 * Kirigami.Units.smallSpacing
                            hoverEnabled: true
                            text: credit.modelData.name
                            Accessible.description: credit.modelData.role
                            Controls.ToolTip.visible: hovered
                            Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
                            Controls.ToolTip.text: credit.modelData.url
                            HoverHandler { cursorShape: Qt.PointingHandCursor }
                            onClicked: Qt.openUrlExternally(credit.modelData.url)
                            contentItem: Controls.Label {
                                text: project.text
                                color: Kirigami.Theme.linkColor
                                font.underline: project.hovered || project.visualFocus
                                verticalAlignment: Text.AlignVCenter
                            }
                        }
                        Controls.Label {
                            Layout.fillWidth: true
                            wrapMode: Text.Wrap
                            text: credit.modelData.role
                        }
                    }
                }
                TextMetrics { id: projectWidth; text: "KDE Kirigami"; font: Kirigami.Theme.defaultFont }
            }
        }
    }

    menuBar: Controls.MenuBar {
        delegate: Controls.MenuBarItem {
            Accessible.role: Accessible.Button
            Accessible.onPressAction: {
                if (menu.visible) menu.dismiss();
                else menu.open();
            }
        }

        Controls.Menu {
            title: qsTr("File")
            Controls.MenuItem { action: sitesAction }
            Controls.MenuItem {
                text: qsTr("Copy current connection to Site Manager…")
                enabled: browser.connected && browser.sitesReady
                onTriggered: siteManager.copyConnection()
            }
            Controls.MenuSeparator {}
            Controls.MenuItem { action: newTab }
            Controls.MenuItem { action: closeTab }
            Controls.MenuSeparator {}
            Controls.MenuItem { text: qsTr("Import…"); onTriggered: siteManager.importSites() }
            Controls.MenuItem {
                text: qsTr("Export sites…")
                enabled: browser.sitesReady && (siteManager.entries.length > 0 || browser.bookmarkRows.length > 0)
                onTriggered: siteManager.exportSites()
            }
            Controls.MenuSeparator {}
            Controls.MenuItem { text: qsTr("Quit"); onTriggered: window.quit() }
        }
        Controls.Menu {
            title: qsTr("Edit")
            Controls.MenuItem {
                text: qsTr("Clear private data…")
                enabled: window.actionsReady
                onTriggered: clearPrivateData.open()
            }
            Controls.MenuItem {
                text: qsTr("Finish removing saved passwords")
                visible: browser.walletCleanup.length > 0
                onTriggered: window.removeSavedPasswords()
            }
            Controls.MenuSeparator {}
            Controls.MenuItem { action: settingsAction }
        }
        Controls.Menu {
            title: qsTr("View")
            Controls.MenuItem { action: showToolbarAction }
            Controls.MenuItem { action: showQuickAction }
            Controls.MenuItem { action: showLogAction }
            Controls.MenuItem { action: showLocalTreeAction }
            Controls.MenuItem { action: showRemoteTreeAction }
            Controls.MenuItem { action: showQueueAction }
            Controls.MenuItem { action: breadcrumbsAction }
            Controls.MenuSeparator {}
            Controls.MenuItem { action: quickSearchAction }
            Controls.MenuItem { action: localHiddenAction }
            Controls.MenuItem { action: remoteHiddenAction }
            Controls.MenuItem { action: refreshAction }
        }
        Controls.Menu {
            title: qsTr("Transfer")
            Controls.MenuItem { action: queueProcessAction }
            Controls.MenuItem { action: showFailures }
            Controls.MenuItem {
                text: qsTr("Transfer Settings…")
                enabled: queueOwner.queueReady
                onTriggered: desktopPreferences.showPage("transfers")
            }
            Controls.MenuItem {
                text: qsTr("Default file exists action…")
                enabled: queueOwner.queueReady
                onTriggered: desktopPreferences.showPage("conflicts")
            }
        }
        Controls.Menu {
            title: qsTr("Server")
            Controls.MenuItem { action: searchAction }
            Controls.MenuSeparator {}
            Controls.MenuItem { action: cancelAction }
            Controls.MenuItem { action: disconnectAction }
            Controls.MenuItem { action: reconnectAction }
        }
        Controls.Menu {
            id: bookmarksMenu
            title: qsTr("Bookmarks")
            Controls.MenuItem { action: addBookmark }
            Controls.MenuItem { action: manageBookmarks }
            Controls.MenuSeparator { visible: bookmarkItems.count > 0 }
            Instantiator {
                id: bookmarkItems
                model: {
                    const rows = [];
                    if (bookmarks.globals.length)
                        rows.push({name: qsTr("Global bookmarks")}, ...bookmarks.globals);
                    if (bookmarks.current.length)
                        rows.push({name: qsTr("Site: %1").arg(bookmarks.activeSite.name)}, ...bookmarks.current);
                    return rows;
                }
                onObjectAdded: (index, item) => bookmarksMenu.insertItem(3 + index, item)
                onObjectRemoved: (index, item) => bookmarksMenu.removeItem(item)
                delegate: Controls.MenuItem {
                    required property var modelData
                    text: modelData.name.replace(/&/g, "&&")
                    icon.name: !modelData.id ? "" : modelData.site ? "folder-remote" : "folder"
                    enabled: !!modelData.id && bookmarks.canVisit(modelData)
                    onTriggered: bookmarks.visit(modelData)
                }
            }
        }
        Controls.Menu {
            title: qsTr("Help")
            Controls.MenuItem { action: shortcutsAction }
            Controls.MenuSeparator {}
            Controls.MenuItem {
                text: qsTr("About %1").arg(Qt.application.name)
                icon.name: "help-about"
                onTriggered: aboutDialog.open()
            }
        }
    }

    readonly property var editSettings: ({ editorMode: desktopSettings.editorMode, customEditor: desktopSettings.customEditor,
                                           useAssociations: desktopSettings.useAssociations, associations: desktopSettings.associations })

    // Failures go to the message log. Nothing may pop up over the window.
    function logError(message) {
        browser.log_local_message("Error · " + message, false);
    }

    function editLocal(paths) {
        for (const path of paths) {
            if (!path) continue;
            const error = fileEditor.open(path, editSettings);
            if (error) logError(error);
        }
    }
    function editRemote(entryIds) {
        const open = [];
        for (const id of entryIds) {
            const existing = queueOwner.existing_edit(browser, id);
            if (existing?.downloaded) open.push(existing);
            // One still downloading opens by itself.
            else if (!existing && !downloadEdit(directory => queueOwner.edit_remote_file(browser, id, directory))) break;
        }
        alreadyEditingDialog.ask(open);
    }
    // Returns false when there is no folder to download into.
    function downloadEdit(start) {
        const directory = fileEditor.newDirectory();
        if (!directory) {
            logError(qsTr("Could not make a folder for the edited file."));
            return false;
        }
        if (!start(directory)) fileEditor.discard(directory + "/-");
        return true;
    }
    function showNextChange() {
        if (editChangedDialog.visible || alreadyEditingDialog.visible) return;
        const entry = queueOwner.edit_prompt();
        if (!entry) return;
        editChangedDialog.entry = entry;
        editChangedDialog.open();
    }
    Connections {
        target: window.fileEditor
        function onModified(path) {
            queueOwner.edited_file_changed(path);
        }
        function onLaunchFailed(path, message) {
            window.logError(qsTr("Could not open %1: %2").arg(path.split("/").pop()).arg(message));
        }
    }
    EditChangedDialog {
        id: editChangedDialog
        owner: queueOwner
        onClosed: Qt.callLater(window.showNextChange)
    }
    AlreadyEditingDialog {
        id: alreadyEditingDialog
        onReopen: entry => window.editLocal([entry.local])
        onEditAnew: entry => window.downloadEdit(directory => queueOwner.edit_again(entry.edit, directory))
        onFinished: Qt.callLater(window.showNextChange)
    }
    ClearPrivateData {
        id: clearPrivateData
        parent: Controls.Overlay.overlay
        onCleared: (quickconnect, reconnect, sites, queue) => window.clearData(quickconnect, reconnect, sites, queue)
    }

    function clearData(quickconnect, reconnect, sites, queue) {
        const failures = [];
        if (quickconnect && !browser.clear_recent_sites()) failures.push(qsTr("Quickconnect history"));
        if (reconnect || sites) {
            // Saved tabs and the last site are what startup restores and reconnects.
            desktopSettings.tabs = "";
            desktopSettings.lastSite = "";
            for (const tab of sessions) {
                tab.net.forget_reconnect();
                tab.profile = "";
                tab.forgetSession = true;
            }
            siteManager.select("");
        }
        if (sites) {
            if (browser.clear_sites() < 0) failures.push(qsTr("saved sites"));
            else if (browser.walletCleanup.length) window.removeSavedPasswords();
        }
        if (queue && queueOwner.clear_queue() < 0) failures.push(qsTr("transfer queue"));
        desktopSettings.sync();
        if (failures.length) logError(qsTr("Could not clear %1.").arg(failures.join(", ")));
    }

    function removeSavedPasswords() {
        wallet.removePasswords(window, browser.walletCleanup);
    }

    property string walletLookupTicket: ""

    // `status` is what the password storage said, if it was asked already.
    function requestCredentials(ticket, status = "") {
        if (browser.secretTicket !== ticket || browser.secretPrompt.length === 0) return;
        if (browser.walletId.length === 0) {
            openSecret(browser.secretDetails?.rememberedRejected
                       ? qsTr("The server rejected the remembered password. Enter the current password.") : "", false);
        } else if (browser.walletRetry) {
            openSecret(qsTr("The server rejected the saved password. Enter the current password."), true);
        } else if (status) {
            openSecretAfterLookup(status);
        } else {
            walletLookupTicket = ticket;
            wallet.lookup(window, ticket, browser.walletId, browser.walletScope);
        }
    }

    function openSecretAfterLookup(status) {
        if (status === "missing") {
            openSecret(qsTr("No password is saved for this site."), true);
        } else if (status === "different") {
            openSecret(qsTr("The saved password is linked to a different verified server key."), true);
        } else {
            openSecret(qsTr("The password storage is unavailable or access was declined. Enter the password for this connection."), false);
        }
    }

    function openSecret(message, offerSave) {
        secretDialog.walletMessage = message;
        secretDialog.offerSave = offerSave && desktopSettings.savePasswords;
        savePassword.checked = secretDialog.offerSave;
        rememberPassword.checked = true;
        secretDialog.open();
    }

    Connections {
        target: window.wallet
        function onLookupFinished(ticket, status, password) {
            if (window.walletLookupTicket !== ticket || browser.secretTicket !== ticket
                || browser.secretPrompt.length === 0) return;
            window.walletLookupTicket = "";
            if (status === "found" && browser.submit_wallet_secret(ticket, password)) return;
            window.openSecretAfterLookup(status);
        }
        function onNotice(message) { window.logError(message); }
        function onCleanupFinished(ids) {
            Qt.callLater(function() { browser.acknowledge_wallet_cleanup(ids); });
        }
    }

    Connections {
        target: browser
        function onLastSavedSiteChanged() { desktopSettings.lastSite = browser.lastSavedSite; }
        function onBusyChanged() { if (!browser.busy) Qt.callLater(window.syncHidden); }
        function onHostPromptChanged() {
            if (browser.hostPrompt.length > 0) hostDialog.open();
            else hostDialog.close();
        }
        function onSecretPromptChanged() {
            if (browser.secretPrompt.length > 0) Qt.callLater(window.requestCredentials, browser.secretTicket);
            else {
                window.walletLookupTicket = "";
                secretDialog.close();
            }
        }
        function onWalletCleanupChanged() {
            if (siteManager.visible && browser.walletCleanup.length > 0)
                Qt.callLater(window.removeSavedPasswords);
        }
    }

    Controls.Dialog {
        id: hostDialog
        objectName: "hostDialog"
        anchors.centerIn: parent
        width: Math.min(window.width - 32, 490)
        readonly property bool changed: browser.savedHostFingerprint.length > 0
        readonly property bool proxy: browser.hostPromptProxy
        title: proxy ? (changed ? qsTr("SSH proxy host key changed") : qsTr("Verify the SSH proxy host key"))
                     : (changed ? qsTr("Server host key changed") : qsTr("Verify the server host key"))
        modal: true
        closePolicy: Controls.Popup.CloseOnEscape
        onRejected: browser.accept_host(false, false)
        onClosed: {
            if (browser.hostPrompt.length > 0) browser.accept_host(false, false);
        }

        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                text: (hostDialog.proxy
                       ? qsTr("This key belongs to the SSH proxy (jump host) from Settings, not to the SFTP server. The server’s own key is checked next.") + "\n\n"
                       : "")
                    + (hostDialog.changed
                       ? qsTr("Authentication is paused. Verify the new fingerprint with the server administrator before replacing the saved key.")
                       : qsTr("Compare this fingerprint with the one supplied by the server administrator."))
                wrapMode: Text.Wrap
            }
            Controls.TextArea {
                Layout.fillWidth: true
                text: hostDialog.changed
                    ? qsTr("Saved fingerprint\n%1\n\nPresented host key\n%2").arg(browser.savedHostFingerprint).arg(browser.hostPrompt)
                    : browser.hostPrompt
                textFormat: Text.PlainText
                readOnly: true
                selectByMouse: true
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                Controls.Button { text: qsTr("Reject"); onClicked: browser.accept_host(false, false) }
                Controls.Button {
                    text: qsTr("Trust Once")
                    visible: !hostDialog.changed
                    onClicked: browser.accept_host(true, false)
                }
                Controls.Button {
                    text: qsTr("Trust and Save")
                    visible: !hostDialog.changed
                    onClicked: browser.accept_host(true, true)
                }
                Controls.Button {
                    text: qsTr("Replace saved key")
                    visible: hostDialog.changed
                    onClicked: browser.replace_host()
                }
            }
        }
    }

    Controls.Dialog {
        id: secretDialog
        anchors.centerIn: parent
        width: Math.min(460, window.width - 32)
        // { host, port, user, siteId, keyName } for the connection that asks.
        readonly property var details: browser.secretDetails || ({})
        readonly property bool passphrase: (details.keyName || "").length > 0
        // Sites with a saved password offer to save it instead.
        readonly property bool offerRemember: !offerSave && !!details.canRemember
        readonly property string siteName: {
            const id = details.siteId || "";
            const row = id ? Array.from(browser.siteRows || []).find(entry => entry.id === id) : null;
            return row ? row.name : "";
        }
        readonly property string host: !details.host ? ""
            : details.port && details.port !== 22
                ? (details.host.includes(":") ? "[%1]:%2" : "%1:%2").arg(details.host).arg(details.port)
                : details.host
        title: passphrase ? qsTr("Enter key passphrase") : qsTr("Enter password")
        modal: true
        closePolicy: Controls.Popup.NoAutoClose
        footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
        property string walletMessage
        property bool offerSave
        onOpened: secretField.forceActiveFocus()
        onAccepted: {
            if (offerSave && savePassword.checked)
                window.wallet.stagePassword(browser.secretTicket, browser.walletId, browser.walletScope, secretField.text);
            browser.submit_secret(secretField.text, offerRemember && rememberPassword.checked);
        }
        onRejected: browser.cancel()
        onClosed: secretField.clear()

        contentItem: ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            Controls.Label {
                Layout.fillWidth: true
                text: secretDialog.passphrase ? qsTr("Please enter the passphrase for this private key:")
                                              : qsTr("Please enter a password for this server:")
                wrapMode: Text.Wrap
            }
            GridLayout {
                Layout.fillWidth: true
                columns: 2
                columnSpacing: Kirigami.Units.largeSpacing * 2
                rowSpacing: Kirigami.Units.smallSpacing
                Controls.Label { text: qsTr("Name:"); visible: secretDialog.siteName.length > 0 }
                Controls.Label {
                    Layout.fillWidth: true
                    visible: secretDialog.siteName.length > 0
                    text: secretDialog.siteName
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                }
                Controls.Label { text: qsTr("Host:"); visible: secretDialog.host.length > 0 }
                Controls.Label {
                    Layout.fillWidth: true
                    visible: secretDialog.host.length > 0
                    text: secretDialog.host
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                }
                Controls.Label { text: qsTr("User:"); visible: (secretDialog.details.user || "").length > 0 }
                Controls.Label {
                    Layout.fillWidth: true
                    visible: (secretDialog.details.user || "").length > 0
                    text: secretDialog.details.user || ""
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                }
                Controls.Label { text: qsTr("Key file:"); visible: secretDialog.passphrase }
                Controls.Label {
                    Layout.fillWidth: true
                    visible: secretDialog.passphrase
                    text: secretDialog.details.keyName || ""
                    textFormat: Text.PlainText
                    elide: Text.ElideMiddle
                }
            }
            Controls.Label {
                visible: text.length > 0
                Layout.fillWidth: true
                text: secretDialog.walletMessage
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.largeSpacing
                Controls.Label {
                    text: secretDialog.passphrase ? qsTr("Passphrase:") : qsTr("Password:")
                }
                Controls.TextField {
                    id: secretField
                    Layout.fillWidth: true
                    Accessible.name: secretDialog.passphrase ? qsTr("Passphrase") : qsTr("Password")
                    echoMode: TextInput.Password
                    onAccepted: secretDialog.accept()
                    Keys.onEscapePressed: secretDialog.reject()
                }
            }
            Controls.CheckBox {
                id: savePassword
                visible: secretDialog.offerSave
                text: qsTr("Save the password after connecting")
            }
            Controls.CheckBox {
                id: rememberPassword
                visible: secretDialog.offerRemember
                text: qsTr("Remember password until FileClaw is closed")
            }
        }
    }

    component SessionButton: Controls.TabButton {
        id: sessionButton
        leftPadding: Kirigami.Units.largeSpacing
        rightPadding: Kirigami.Units.smallSpacing
        required property int position
        readonly property var session: window.sessions[position] || window.currentTab
        width: Math.min(280, contentItem.implicitWidth + 2 * Kirigami.Units.largeSpacing)
        Accessible.name: caption
        readonly property string caption: session.label || siteManager.entries.find(row => row.id === session.profile)?.name
              || qsTr("Tab %1").arg(position + 1)
        contentItem: RowLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                Layout.fillWidth: true
                text: sessionButton.caption
                font: sessionButton.font
                elide: Text.ElideRight
                textFormat: Text.PlainText
            }
            ToolbarButton {
                objectName: "closeSession" + sessionButton.position
                text: qsTr("Close tab")
                Accessible.name: qsTr("Close %1").arg(sessionButton.caption)
                icon.name: "window-close-symbolic"
                icon.width: Kirigami.Units.iconSizes.small
                icon.height: Kirigami.Units.iconSizes.small
                implicitWidth: icon.width + Kirigami.Units.smallSpacing * 2
                implicitHeight: implicitWidth
                enabled: window.canClose(sessionButton.session)
                onClicked: window.closeSession(sessionButton.session)
            }
        }
        onClicked: window.activate(session)
        onToggled: if (checked && window.tabsReady) window.activate(session)
        // Middle click closes the tab, as in browsers. The last tab stays.
        TapHandler {
            acceptedButtons: Qt.MiddleButton
            onTapped: window.closeSession(sessionButton.session)
        }
    }

    component PaneDivider: Rectangle {
        implicitWidth: 5
        implicitHeight: 5
        color: Controls.SplitHandle.hovered || Controls.SplitHandle.pressed
            ? Kirigami.Theme.highlightColor : Kirigami.Theme.alternateBackgroundColor
        border.color: Qt.alpha(Kirigami.Theme.textColor, 0.12)
    }

    component ToolbarButton: Controls.ToolButton {
        display: Controls.AbstractButton.IconOnly
        Controls.ToolTip.text: text
        Controls.ToolTip.visible: hovered
        Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
    }

    pageStack.globalToolBar.style: Kirigami.ApplicationHeaderStyle.None
    pageStack.initialPage: Kirigami.Page {
        padding: 0

        ColumnLayout {
            anchors.fill: parent
            spacing: 0
            enabled: !window.exiting

            Controls.ToolBar {
                Layout.fillWidth: true
                visible: desktopSettings.showToolbar
                contentItem: RowLayout {
                    spacing: 1
                    ToolbarButton { action: sitesAction }
                    Controls.ToolButton {
                        icon.name: "arrow-down"
                        Accessible.name: qsTr("Connect to a saved site")
                        enabled: window.actionsReady && !remoteBusy.shown && savedSites.hasSites
                        onClicked: savedSites.popup(0, height)
                        SavedSitesMenu {
                            id: savedSites
                            rows: siteManager.entries
                            onChosen: id => window.connectSite(id)
                        }
                    }
                    Controls.ToolSeparator {}
                    ToolbarButton { action: showLogAction }
                    ToolbarButton { action: showLocalTreeAction }
                    ToolbarButton { action: showRemoteTreeAction }
                    ToolbarButton { action: showQueueAction }
                    Controls.ToolSeparator {}
                    ToolbarButton { action: refreshAction }
                    ToolbarButton { action: queueProcessAction }
                    ToolbarButton { objectName: "cancelButton"; action: cancelAction }
                    ToolbarButton { action: disconnectAction }
                    ToolbarButton { action: reconnectAction }
                    Item { Layout.fillWidth: true }
                }
            }

            QuickconnectBar {
                id: quickBar
                objectName: "quickBar"
                Layout.fillWidth: true
                visible: desktopSettings.showQuick
                enabled: !browser.mutating && (!browser.busy || browser.connected)
                browser: window.browser
                privateKeyFiles: window.privateKeyFiles
                host: window.initialHost
                user: window.initialUser
                port: window.initialPort
                keyFile: window.initialKey
                useKey: window.initialKey.toString().length > 0
                onSubmitted: window.connectNow()
                onChooseKey: keyPicker.open()
            }

            Controls.SplitView {
                handle: PaneDivider {}
                id: vertical
                orientation: Qt.Vertical
                Layout.fillWidth: true
                Layout.fillHeight: true
                onResizingChanged: if (!resizing) desktopSettings.verticalState = saveState()

                MessageLog {
                    id: topLog
                    objectName: "topLog"
                    visible: desktopSettings.showLog && desktopSettings.logPosition === 0
                    Controls.SplitView.minimumHeight: leastHeight
                    source: window.currentTab
                    text: browser.messageLog
                }

                ColumnLayout {
                    Controls.SplitView.fillHeight: true
                    Controls.SplitView.minimumHeight: 238
                    spacing: 0
                    RowLayout {
                        visible: window.sessions.length > 1
                        Layout.fillWidth: true
                        Controls.TabBar {
                            Layout.fillWidth: true
                            enabled: window.tabsReady
                            currentIndex: window.sessions.indexOf(window.currentTab)
                            SessionButton { position: 0 }
                            Repeater {
                                model: Math.max(0, window.sessions.length - 1)
                                SessionButton {
                                    required property int index
                                    position: index + 1
                                }
                            }
                        }
                    }

                    Controls.SplitView {
                        handle: PaneDivider {}
                        id: panes
                        objectName: "panes"
                        // Explorer stacks the local side above the remote side.
                        orientation: desktopSettings.paneLayout === 1 ? Qt.Vertical : Qt.Horizontal
                        onResizingChanged: if (!resizing) desktopSettings.panesState = saveState()
                        Layout.fillWidth: true
                        Layout.fillHeight: true

                        FolderPane {
                            id: localPane
                            history: window.currentTab.localVisits
                            onPressed: window.lastFileList = localFiles
                            Controls.SplitView.minimumWidth: localPanes.orientation === Qt.Horizontal && localTreePane.visible
                                ? localTreePane.Controls.SplitView.minimumWidth + localFiles.Controls.SplitView.minimumWidth + 5
                                : 140
                            Controls.SplitView.minimumHeight: 160

                            RowLayout {
                                Layout.fillWidth: true
                                Layout.margins: Kirigami.Units.smallSpacing

                                Controls.Label { text: qsTr("Local site:"); visible: localPane.width >= 220 }
                                PathBar {
                                    id: localPathBar
                                    objectName: "localPathBar"
                                    Layout.fillWidth: true
                                    browser: window.local
                                    path: window.local.path || window.currentTab.initialFolder
                                    busy: window.local.busy
                                    readOnly: localBusy.shown
                                    history: window.currentTab.localHistory
                                    breadcrumbs: desktopSettings.breadcrumbs
                                    name: qsTr("Local path")
                                    onNavigate: path => { if (!local.busy) local.navigate(path); }
                                    onCopyPath: window.desktopServices.copyText(path)
                                    onBreadcrumbsToggled: shown => desktopSettings.breadcrumbs = shown
                                    onLeave: localFiles.focusList()
                                }
                            }

                            Controls.SplitView {
                                handle: PaneDivider {}
                                id: localPanes
                                objectName: "localPanes"
                                onResizingChanged: if (!resizing) desktopSettings.localPanesState = saveState()
                                // Classic puts the tree above the list; the other layouts beside it.
                                orientation: desktopSettings.paneLayout === 0 ? Qt.Vertical : Qt.Horizontal
                                Layout.fillWidth: true
                                Layout.fillHeight: true

                                Rectangle {
                                    id: localTreePane
                                    objectName: "localTreePane"
                                    Kirigami.Theme.colorSet: Kirigami.Theme.View
                                    Kirigami.Theme.inherit: false
                                    color: Kirigami.Theme.backgroundColor
                                    visible: desktopSettings.showLocalTree
                                    Controls.SplitView.minimumHeight: 40
                                    Controls.SplitView.minimumWidth: 60
                                    TreeView {
                                        id: localTree
                                        acceptedButtons: Qt.NoButton
                                        WheelScroll { target: localTree }
                                        ListZoom { id: localZoom; view: localTree; onLevelChanged: Qt.callLater(localTree.forceLayout) }
                                        boundsBehavior: Flickable.StopAtBounds
                                        anchors.fill: parent
                                        Accessible.name: qsTr("Local directory tree")
                                        clip: true
                                        model: window.filesystem
                                        function revealPath() {
                                            const target = window.filesystem.browseIndex;
                                            if (!target.valid) return;
                                            expandToIndex(target);
                                            selectionModel.setCurrentIndex(target, ItemSelectionModel.ClearAndSelect);
                                            const row = rowAtIndex(target);
                                            if (row >= 0) {
                                                expand(row);
                                                positionViewAtRow(row, TableView.Contain);
                                            }
                                        }
                                        Component.onCompleted: Qt.callLater(revealPath)
                                        onVisibleChanged: if (visible) Qt.callLater(revealPath)
                                        Connections {
                                            target: window.filesystem
                                            function onBrowseChanged() { Qt.callLater(localTree.revealPath); }
                                        }
                                        selectionModel: ItemSelectionModel { model: localTree.model }
                                        columnWidthProvider: column => column === 0 ? localTree.width : 0
                                        onWidthChanged: forceLayout()
                                        delegate: Controls.TreeViewDelegate {
                                            width: localTree.width
                                            font: localZoom.rowFont
                                            icon.width: localZoom.iconSize
                                            icon.height: localZoom.iconSize
                                            icon.name: "folder"
                                            onClicked: {
                                                const index = localTree.index(row, 0);
                                                const selectedPath = window.filesystem.pathForIndex(index);
                                                if (selectedPath.length > 0) local.navigate(selectedPath);
                                            }
                                        }
                                        TransferDropArea {
                                            parent: localTree
                                            receiver: localFiles
                                        }
                                        Controls.ScrollBar.vertical: Controls.ScrollBar {}
                                    }
                                }

                                FileList {
                                    id: localFiles
                                    objectName: "localFiles"
                                    Controls.SplitView.minimumHeight: 128
                                    Controls.SplitView.minimumWidth: 120
                                    Controls.SplitView.fillWidth: true
                                    dragEnabled: !desktopSettings.dragDisabled
                                    compactRows: desktopSettings.compactRows
                                    onParentRequested: local.navigate("..")
                                    atRoot: local.path === "/"
                                    fileActivation: desktopSettings.fileActivation
                                    folderActivation: desktopSettings.folderActivation
                                    sizeFormat: window.sizeFormat
                                    dateFormat: window.dateFormat
                                    iconForFile: name => window.desktopServices.fileIcon(name)
                                    typeForFile: name => window.desktopServices.fileType(name)
                                    desktopTypes: true
                                    folderSort: desktopSettings.folderSort
                                    nameSort: desktopSettings.nameSort
                                    Controls.SplitView.fillHeight: true
                                    listing: local.listing
                                    deletions: local.deletions
                                    revision: local.revision
                                    available: local.path.length > 0
                                    working: local.busy
                                    remote: false
                                    canTransfer: window.canTransfer
                                    onOpenEntry: entryId => local.enter_directory(entryId)
                                    onLinkEditBlocked: window.logError(qsTr("To edit a linked file, open the target file directly."))
                                    onPreviewLink: id => local.resolve_link(id, true)
                                    onOpenLink: (id, fileAction, folderAction) => {
                                        local.fileAction = fileAction;
                                        local.folderAction = folderAction;
                                        local.resolve_link(id, false);
                                    }
                                    onCreateDirectory: (revision, name) => local.create_directory(revision, name)
                                    onCreateFile: (revision, name) => local.create_file(revision, name)
                                    onRenameEntry: (entryId, name) => local.rename_entry(entryId, name)
                                    onDeleteEntries: entryIds => local.delete_entries(entryIds)
                                    onRefreshRequested: refreshAction.trigger()
                                    onDropFailed: message => window.logError(message)
                                    dropPath: key => local.drop_path(key)
                                    onDroppedEntries: (ids, source, target) => queueOwner.queue_selection(browser, local, ids, source, true, target)
                                    onTransferEntries: (entryIds, start) => queueOwner.queue_selection(browser, local, entryIds, "local", start, "")
                                    onEditEntries: entryIds => window.editLocal(entryIds.map(id => local.file_path(id)))
                                }
                            }

                        }

                        FolderPane {
                            id: remotePane
                            history: window.currentTab.remoteVisits
                            onPressed: window.lastFileList = remoteFiles
                            Controls.SplitView.fillWidth: true
                            Controls.SplitView.fillHeight: true
                            Controls.SplitView.minimumWidth: remotePanes.orientation === Qt.Horizontal && remoteTreePane.visible
                                ? remoteTreePane.Controls.SplitView.minimumWidth + remoteFiles.Controls.SplitView.minimumWidth + 5
                                : 140
                            Controls.SplitView.minimumHeight: 160

                            RowLayout {
                                Layout.fillWidth: true
                                Layout.margins: Kirigami.Units.smallSpacing
                                enabled: browser.connected && !browser.mutating

                                Controls.Label { text: qsTr("Remote site:"); visible: remotePane.width >= 220 }
                                PathBar {
                                    id: remotePathBar
                                    objectName: "remotePathBar"
                                    Layout.fillWidth: true
                                    browser: window.browser
                                    path: window.browser.remotePath
                                    busy: window.browser.busy
                                    history: window.currentTab.remoteHistory
                                    breadcrumbs: desktopSettings.breadcrumbs
                                    name: qsTr("Remote path")
                                    onNavigate: path => window.browser.navigate(path)
                                    onCopyPath: window.desktopServices.copyText(path)
                                    onBreadcrumbsToggled: shown => desktopSettings.breadcrumbs = shown
                                    onLeave: window.remoteView.focusList()
                                }
                            }

                            Controls.SplitView {
                                handle: PaneDivider {}
                                id: remotePanes
                                objectName: "remotePanes"
                                onResizingChanged: if (!resizing) desktopSettings.remotePanesState = saveState()
                                // Classic puts the tree above the list; the other layouts beside it.
                                orientation: desktopSettings.paneLayout === 0 ? Qt.Vertical : Qt.Horizontal
                                visible: window.remoteView === remoteFiles
                                Layout.fillWidth: true
                                Layout.fillHeight: true

                                Rectangle {
                                    id: remoteTreePane
                                    objectName: "remoteTreePane"
                                    Kirigami.Theme.colorSet: Kirigami.Theme.View
                                    Kirigami.Theme.inherit: false
                                    color: Kirigami.Theme.backgroundColor
                                    visible: desktopSettings.showRemoteTree
                                    Controls.SplitView.minimumHeight: 40
                                    Controls.SplitView.minimumWidth: 60
                                    ListView {
                                        id: remoteTree
                                        acceptedButtons: Qt.NoButton
                                        WheelScroll { target: remoteTree }
                                        ListZoom { id: remoteZoom; view: remoteTree }
                                        boundsBehavior: Flickable.StopAtBounds
                                        anchors.fill: parent
                                        clip: true
                                        // Qt builds rows outside the view in steps. If a new folder list arrives in
                                        // between, it drops the unfinished row but warns about it when the app exits.
                                        cacheBuffer: 0
                                        model: Array.from(browser.treeRows || [])
                                        onModelChanged: Qt.callLater(function() {
                                            const index = remoteTree.model.findIndex(row => row.current);
                                            if (index >= 0) remoteTree.positionViewAtIndex(index, ListView.Contain);
                                        })
                                        Accessible.name: qsTr("Remote directory tree")
                                        TransferDropArea {
                                            parent: remoteTree
                                            receiver: remoteFiles
                                        }
                                        Controls.ScrollBar.vertical: Controls.ScrollBar {}

                                        delegate: RowLayout {
                                            id: treeRow
                                            required property var modelData
                                            width: remoteTree.width
                                            height: Math.max(Math.round(26 * remoteZoom.factor), folderButton.implicitHeight)
                                            spacing: 0

                                            Item { Layout.preferredWidth: Math.min(remoteTree.width / 2, treeRow.modelData.depth * 20) }
                                            Controls.ToolButton {
                                                Layout.preferredWidth: 24
                                                Layout.preferredHeight: 24
                                                icon.name: treeRow.modelData.expanded ? "arrow-down" : "arrow-right"
                                                opacity: treeRow.modelData.expandable ? 1 : 0
                                                enabled: treeRow.modelData.expandable && !browser.mutating
                                                Accessible.ignored: !treeRow.modelData.expandable
                                                Accessible.name: (treeRow.modelData.expanded ? qsTr("Collapse %1") : qsTr("Expand %1")).arg(treeRow.modelData.name)
                                                onClicked: browser.toggle_tree_folder(treeRow.modelData.nodeId)
                                            }
                                            Kirigami.Icon { source: "folder"; implicitWidth: remoteZoom.iconSize; implicitHeight: implicitWidth }
                                            Controls.ItemDelegate {
                                                Layout.fillWidth: true
                                                id: folderButton
                                                topPadding: 3
                                                bottomPadding: 3
                                                highlighted: treeRow.modelData.current
                                                enabled: !browser.mutating
                                                Accessible.name: qsTr("Open remote folder %1").arg(treeRow.modelData.name)
                                                Accessible.onPressAction: browser.open_tree_folder(treeRow.modelData.nodeId)
                                                onClicked: browser.open_tree_folder(treeRow.modelData.nodeId)
                                                contentItem: Controls.Label {
                                                    font: remoteZoom.rowFont
                                                    text: treeRow.modelData.name
                                                    textFormat: Text.PlainText
                                                    elide: Text.ElideRight
                                                    verticalAlignment: Text.AlignVCenter
                                                    color: treeRow.modelData.current ? Kirigami.Theme.highlightedTextColor : Kirigami.Theme.textColor
                                                }
                                            }
                                            Timer {
                                                id: treeStatusDelay
                                                interval: localBusy.interval
                                                running: treeRow.modelData.loading
                                            }
                                            Controls.BusyIndicator {
                                                visible: treeRow.modelData.loading && !treeStatusDelay.running
                                                running: visible
                                                Layout.preferredWidth: Kirigami.Units.iconSizes.smallMedium
                                                Layout.preferredHeight: width
                                            }
                                        }
                                    }
                                }

                                FileList {
                                    id: remoteFiles
                                    objectName: "remoteFiles"
                                    fullSearch: searchAction
                                    Controls.SplitView.minimumHeight: 128
                                    Controls.SplitView.minimumWidth: 120
                                    Controls.SplitView.fillWidth: true
                                    dragEnabled: !desktopSettings.dragDisabled
                                    compactRows: desktopSettings.compactRows
                                    onParentRequested: browser.navigate("..")
                                    atRoot: browser.remotePath === "/"
                                    fileActivation: desktopSettings.fileActivation
                                    folderActivation: desktopSettings.folderActivation
                                    sizeFormat: window.sizeFormat
                                    dateFormat: window.dateFormat
                                    iconForFile: name => window.desktopServices.fileIcon(name)
                                    typeForFile: name => window.desktopServices.fileType(name)
                                    desktopTypes: true
                                    folderSort: desktopSettings.folderSort
                                    nameSort: desktopSettings.nameSort
                                    ownerNames: desktopSettings.ownerNames
                                    Controls.SplitView.fillHeight: true
                                    listing: browser.listing
                                    deletions: browser.deletions
                                    revision: browser.revision
                                    available: browser.connected && browser.remotePath.length > 0
                                    working: browser.busy
                                    remote: true
                                    canTransfer: window.canTransfer
                                    onOpenEntry: entryId => browser.enter_directory(entryId)
                                    onLinkEditBlocked: window.logError(qsTr("To edit a linked file, open the target file directly."))
                                    onPreviewLink: id => browser.resolve_link(id, true)
                                    onOpenLink: (id, fileAction, folderAction) => {
                                        window.currentTab.linkFileAction = fileAction;
                                        window.currentTab.linkFolderAction = folderAction;
                                        browser.resolve_link(id, false);
                                    }
                                    onCreateDirectory: (revision, name) => browser.create_directory(revision, name)
                                    onCreateFile: (revision, name) => browser.create_file(revision, name)
                                    onRenameEntry: (entryId, name) => browser.rename_entry(entryId, name)
                                    onDeleteEntries: entryIds => browser.delete_entries(entryIds)
                                    choosePermissions: entryIds => browser.choose_permissions(entryIds)
                                    onChangePermissions: (mode, recurse, files, folders) => browser.change_permissions(mode, recurse, files, folders)
                                    onRefreshRequested: refreshAction.trigger()
                                    onDropFailed: message => window.logError(message)
                                    dropPath: key => browser.drop_path(key)
                                    onDroppedEntries: (ids, source, target) => queueOwner.queue_selection(browser, local, ids, source, true, target)
                                    onTransferEntries: (entryIds, start) => queueOwner.queue_selection(browser, local, entryIds, "remote", start, "")
                                    onEditEntries: entryIds => window.editRemote(entryIds)
                                }
                            }
                            // The search panes of the tabs. Below the list unless expanded.
                            ColumnLayout {
                                id: searchArea
                                visible: !!window.currentTab.searchPane?.active
                                Layout.fillWidth: true
                                Layout.fillHeight: window.remoteView !== remoteFiles
                            }
                        }
                    }
                }

                Controls.SplitView {
                    id: bottomPanes
                    objectName: "bottomPanes"
                    handle: PaneDivider {}
                    visible: desktopSettings.showQueue || (desktopSettings.showLog && desktopSettings.logPosition > 0)
                    Controls.SplitView.minimumHeight: 90
                    onResizingChanged: if (!resizing) desktopSettings.bottomState = saveState()

                    TransferQueue {
                        id: queue
                        processAction: queueProcessAction
                        Component.onCompleted: {
                            completionAction = desktopSettings.queueCompletion;
                            queueOwner.set_auto_remove_successful(autoRemoveSuccessful);
                        }
                        onAutoRemoveSuccessfulChanged: queueOwner.set_auto_remove_successful(autoRemoveSuccessful)
                        onCompletionActionChanged: {
                            // A command and a one-time close apply only in this session.
                            desktopSettings.queueCompletion = [4, 6].includes(completionAction) ? 0 : completionAction;
                        }
                        onExportRequested: rows => {
                            queueExport.rows = rows;
                            queueExport.open();
                        }
                        visible: desktopSettings.showQueue || (desktopSettings.showLog && desktopSettings.logPosition === 2)
                        Controls.SplitView.fillWidth: true
                        Controls.SplitView.minimumWidth: 300
                        bridge: queueOwner
                        canPrompt: window.actionsReady
                        showLogTab: desktopSettings.showLog && desktopSettings.logPosition === 2
                        sizeFormat: window.sizeFormat
                        logSource: window.currentTab
                        logText: browser.messageLog
                    }
                    MessageLog {
                        id: sideLog
                        objectName: "sideLog"
                        visible: desktopSettings.showLog && desktopSettings.logPosition === 1
                        Controls.SplitView.minimumWidth: 160
                        source: window.currentTab
                        text: browser.messageLog
                    }
                }
            }

            RowLayout {
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.smallSpacing

                Controls.Button {
                    visible: window.walletLookupTicket.length > 0
                    text: qsTr("Enter password manually")
                    onClicked: {
                        window.walletLookupTicket = "";
                        window.openSecret(qsTr("Enter the password for this connection."), false);
                    }
                }
                Item { Layout.fillWidth: true }
                // Speed limits, as in Settings → Transfers. Highlighted while they are on.
                ToolbarButton {
                    id: speedLimitButton
                    objectName: "speedLimitButton"
                    text: queueOwner.speedLimits
                        ? qsTr("Speed limits: download %1 KiB/s, upload %2 KiB/s")
                            .arg(queueOwner.downloadSpeedLimit).arg(queueOwner.uploadSpeedLimit)
                        : qsTr("Speed limits: off")
                    icon.name: "kt-speed-limits"
                    icon.width: Kirigami.Units.iconSizes.small
                    icon.height: Kirigami.Units.iconSizes.small
                    implicitWidth: icon.width + Kirigami.Units.smallSpacing * 2
                    implicitHeight: implicitWidth
                    checked: queueOwner.speedLimits
                    enabled: queueOwner.queueReady
                    onClicked: speedLimitPopup.open()

                    Controls.Popup {
                        id: speedLimitPopup
                        objectName: "speedLimitPopup"
                        // Above the button, opening leftwards; margins keep it inside the window.
                        y: -height - Kirigami.Units.smallSpacing
                        x: speedLimitButton.width - width
                        margins: Kirigami.Units.smallSpacing
                        padding: Kirigami.Units.largeSpacing
                        onAboutToShow: {
                            speedLimitsEnabled.checked = queueOwner.speedLimits;
                            downloadLimitBox.value = queueOwner.downloadSpeedLimit;
                            uploadLimitBox.value = queueOwner.uploadSpeedLimit;
                        }
                        // Kirigami's passive-notification area lies over the bottom of the window, above
                        // popups, and keeps presses there from closing this one. Close it from a layer
                        // above everything, and pass the press on to whatever is under it.
                        property MouseArea outside: MouseArea {
                            parent: speedLimitPopup.visible ? speedLimitPopup.Controls.Overlay.overlay : null
                            anchors.fill: parent
                            visible: speedLimitPopup.visible
                            z: 1000000
                            acceptedButtons: Qt.AllButtons
                            onPressed: mouse => {
                                const pos = mapToItem(speedLimitPopup.background, mouse.x, mouse.y);
                                const inside = pos.x >= 0 && pos.y >= 0
                                    && pos.x < speedLimitPopup.background.width && pos.y < speedLimitPopup.background.height;
                                if (!inside) speedLimitPopup.close();
                                mouse.accepted = false;
                            }
                        }
                        function apply() {
                            queueOwner.apply_transfer_options(speedLimitsEnabled.checked, downloadLimitBox.value,
                                uploadLimitBox.value, queueOwner.burstTolerance, queueOwner.invalidReplacement,
                                queueOwner.preallocate);
                        }
                        contentItem: GridLayout {
                            columns: 3
                            columnSpacing: Kirigami.Units.largeSpacing
                            Controls.CheckBox {
                                id: speedLimitsEnabled
                                Layout.columnSpan: 3
                                text: qsTr("Enable speed limits")
                                onToggled: speedLimitPopup.apply()
                            }
                            Controls.Label { text: qsTr("Download limit:"); enabled: speedLimitsEnabled.checked }
                            Controls.SpinBox {
                                id: downloadLimitBox
                                enabled: speedLimitsEnabled.checked
                                from: 1; to: queueOwner.max_speed_kib(); stepSize: 10; editable: true
                                Layout.preferredWidth: 140
                                Accessible.name: qsTr("Download limit in KiB/s")
                                onValueModified: speedLimitPopup.apply()
                            }
                            Controls.Label { text: qsTr("KiB/s"); enabled: speedLimitsEnabled.checked }
                            Controls.Label { text: qsTr("Upload limit:"); enabled: speedLimitsEnabled.checked }
                            Controls.SpinBox {
                                id: uploadLimitBox
                                enabled: speedLimitsEnabled.checked
                                from: 1; to: queueOwner.max_speed_kib(); stepSize: 10; editable: true
                                Layout.preferredWidth: 140
                                Accessible.name: qsTr("Upload limit in KiB/s")
                                onValueModified: speedLimitPopup.apply()
                            }
                            Controls.Label { text: qsTr("KiB/s"); enabled: speedLimitsEnabled.checked }
                            Controls.Button {
                                Layout.columnSpan: 3
                                Layout.alignment: Qt.AlignRight
                                flat: true
                                text: qsTr("More transfer settings…")
                                icon.name: "configure"
                                onClicked: {
                                    speedLimitPopup.close();
                                    desktopPreferences.showPage("transfers");
                                }
                            }
                        }
                    }
                }
                Controls.Label {
                    objectName: "transferSpeed"
                    visible: text.length > 0
                    text: queue.speedSummary
                    Accessible.name: qsTr("Transfer speed")
                }
                Controls.Label { text: queue.summary }
                Kirigami.Separator {
                    Layout.leftMargin: Kirigami.Units.smallSpacing
                    Layout.rightMargin: Kirigami.Units.smallSpacing
                    Layout.preferredHeight: Kirigami.Units.iconSizes.small
                    Layout.preferredWidth: 1
                }
                Row {
                    spacing: 0
                    ActivityLight {
                        objectName: "receiveLight"
                        text: qsTr("Receiving")
                        accent: Kirigami.Theme.positiveTextColor
                        active: window.serverBusy || queue.downloading
                        details: window.activityDetails
                    }
                    ActivityLight {
                        objectName: "sendLight"
                        text: qsTr("Sending")
                        accent: Kirigami.Theme.negativeTextColor
                        active: window.serverBusy || queue.uploading
                        details: window.activityDetails
                    }
                }
            }
        }
    }
}
