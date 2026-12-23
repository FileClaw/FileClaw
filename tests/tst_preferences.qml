import QtQuick
import QtQuick.Controls as Controls
import QtTest
import FileClaw.Bridge
import "../qml"
import "../qml/DateFormat.js" as DateFormat
Item {
    width: 900; height: 620
    QtObject {
        id: prefs
        property var privateKeyFiles: []
        property bool useSshAgent: false
        property bool showToolbar: true; property bool showQuick: true; property bool showLog: true
        property bool showLocalTree: true; property bool showRemoteTree: true; property bool showQueue: true
        property bool localHidden: false; property bool remoteHidden: false; property int fileActivation: 0
        property bool logTimestamps: false; property int dialTimeout: 12; property int dialRetries: 0
        property bool restoreSite: true; property bool autoConnect: false
        property bool startupSiteManager: false; property int paneLayout: 0; property int logPosition: 0
        property bool swapPanes: false; property bool trayIcon: false; property bool preventSleep: true
        property int alreadyConnected: 0; property bool dragDisabled: false; property bool verifyDownloads: false; property int downloadWorkers: 1; property int downloadThreshold: 256; property bool momentarySpeed: false; property bool compactRows: false
        property int folderActivation: 0; property int folderSort: 0; property int nameSort: 0
        property bool ownerNames: true; property bool keepLinkPaths: false; property bool searchWithFind: true
        property int sizeFormat: 0; property bool thousandsSeparator: true; property int sizeDecimals: 1
        property bool savePasswords: true
        property string language: ""
        property bool debugMenu: false; property int debugLevel: 0; property bool rawListing: false
        property int editorMode: 1; property string customEditor: ""; property bool useAssociations: true
        property string associations: ""; property bool watchEdits: true
        property int dateMode: 0; property string dateCustom: "%Y-%m-%d"; property int timeMode: 0; property string timeCustom: "%H:%M"
        property int proxyType: 3; property string proxyHost: "proxy.example.org"; property int proxyPort: 1080
        property string proxyUser: "alice"
        property string proxyFingerprint: ""
        function sync() {}
    }
    QtObject {
        id: queue
        property bool queueReady: true; property int transferLimit: 2; property int uploadLimit: 2; property int downloadLimit: 2
        property string uploadConflictAction: "ask"; property string downloadConflictAction: "ask"
        property bool speedLimits: false; property int downloadSpeedLimit: 1000; property int uploadSpeedLimit: 100
        property int burstTolerance: 0; property string invalidReplacement: "_"; property bool preallocate: false
        property var lastSettings: []
        property var lastOptions: []
        function apply_transfer_settings(...args) { lastSettings = args; }
        function apply_transfer_options(...args) { lastOptions = args; }
    }
    QtObject { id: keys; function inspect_key_file(f) { return {}; } function agent_available() { return true; } }
    DesktopPreferences {
        id: dialog
        rules: ConnectionBrowser {}
        parent: Controls.Overlay.overlay
        preferences: prefs; transfers: queue; keyBrowser: keys; hostKeys: null
        proxyPassword: "secret"
        fileEditor: QtObject {
            property string textEditor: "Mousepad"
            function checkCommand(text) { return !text.trim() ? "No command is given." : text.includes("missing") ? "The program missing could not be found." : ""; }
            function checkAssociations(text) { return text.includes("broken") ? "Line 1 needs an extension followed by a command." : ""; }
        }
    }
    SignalSpy { id: proxyCleanup; target: dialog; signalName: "forgetOldProxies" }
    SignalSpy { id: edited; target: dialog; signalName: "proxyPasswordEdited" }
    TestCase {
        name: "ProxyPreferences"; when: windowShown
        function findNamed(item, name) {
            for (const child of item.children) {
                if (child.Accessible.name === name || (child instanceof Controls.CheckBox && child.text === name)) return child;
                const found = findNamed(child, name);
                if (found) return found;
            }
            return null;
        }
        function test_resetConflictDefaults() {
            queue.uploadConflictAction = "replace";
            queue.downloadConflictAction = "skip";
            dialog.showPage("conflicts");
            tryCompare(dialog, "opened", true);
            const reset = findChild(dialog, "resetConflictDefaults");
            verify(reset.enabled);
            mouseClick(reset);
            verify(!reset.enabled);
            mouseClick(dialog.footer.standardButton(Controls.DialogButtonBox.Ok));
            tryCompare(dialog, "visible", false);
            compare(queue.lastSettings.slice(-2), ["ask", "ask"]);
            queue.uploadConflictAction = queue.downloadConflictAction = "ask";
            queue.lastSettings = [];
        }
        function test_proxyPage() {
            dialog.showPage("proxy");
            tryCompare(dialog, "opened", true);
            compare(dialog.proxyType, 3);
            const host = findNamed(dialog.contentItem, "Proxy host");
            const user = findNamed(dialog.contentItem, "Proxy user");
            const password = findNamed(dialog.contentItem, "Proxy password");
            compare(host.text, "proxy.example.org");
            compare(password.text, "secret");
            const ok = dialog.footer.standardButton(Controls.DialogButtonBox.Ok);
            const apply = dialog.footer.standardButton(Controls.DialogButtonBox.Apply);
            verify(ok.enabled);
            // Cancel, Apply, OK from left to right, as every dialog keeps Cancel first.
            const cancel = findChild(dialog.footer, "cancelButton");
            const x = item => item.mapToItem(null, 0, 0).x;
            verify(x(cancel) < x(apply) && x(apply) < x(ok), [x(cancel), x(apply), x(ok)].join(" "));

            host.text = "other.example.org";
            compare(password.text, "");
            host.text = "proxy.example.org";
            compare(password.text, "secret");
            user.text = "different";
            compare(password.text, "");
            user.text = "alice";
            compare(password.text, "secret");

            const port = findNamed(dialog.contentItem, "Proxy port");
            port.value = 1081;
            compare(password.text, "");
            port.value = 1080;
            compare(password.text, "secret");
            findText(dialog.contentItem, "HTTP/1.1 using CONNECT method").checked = true;
            compare(password.text, "");
            findText(dialog.contentItem, "SOCKS 5").checked = true;
            compare(password.text, "secret");

            // Invalid settings cannot be saved.
            host.text = "  ";
            verify(!ok.enabled && !apply.enabled);
            host.text = "proxy.example.org";
            verify(ok.enabled);

            // An unchanged password is not written again; a new one is.
            apply.clicked();
            compare(edited.count, 0);
            password.text = "changed";
            apply.clicked();
            compare(edited.count, 1);
            compare(edited.signalArguments[0][0], "changed");

            // HTTP Basic credentials cannot carry a colon in the user name.
            findChild(dialog.footer, "cancelButton").clicked();
            prefs.proxyType = 1;
            prefs.proxyUser = "a:b";
            dialog.showPage("proxy");
            tryCompare(dialog, "opened", true);
            compare(dialog.proxyType, 1);
            verify(!ok.enabled);
            verify(dialog.proxyError.length > 0);
            user.text = "alice";
            verify(ok.enabled);
            ok.clicked();
            tryCompare(dialog, "visible", false);
            compare(prefs.proxyType, 1);
            compare(prefs.proxyUser, "alice");

            // SOCKS 4 has no password.
            prefs.proxyType = 2;
            dialog.showPage("proxy");
            tryCompare(dialog, "opened", true);
            verify(!password.enabled);
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);

            // An SSH proxy (jump host) needs a user name and a valid host; the password is optional.
            prefs.proxyType = 4;
            prefs.proxyHost = "jump.example.org";
            prefs.proxyPort = 22;
            prefs.proxyUser = "";
            dialog.showPage("proxy");
            tryCompare(dialog, "opened", true);
            compare(dialog.proxyType, 4);
            verify(password.enabled);
            verify(!ok.enabled);
            user.text = "jumper";
            verify(ok.enabled);
            host.text = "jump_host";
            verify(!ok.enabled);
            host.text = "[::1]";
            verify(ok.enabled);
            host.text = "jump.example.org";
            ok.clicked();
            tryCompare(dialog, "visible", false);
            compare(prefs.proxyType, 4);
            compare(prefs.proxyUser, "jumper");
            compare(prefs.proxyPort, 22);
        }

        function findText(item, text) {
            for (const child of item.children) {
                if (child.text === text) return child;
                const found = findText(child, text);
                if (found) return found;
            }
            return null;
        }
        function test_interfacePage() {
            dialog.showPage("interface");
            tryCompare(dialog, "opened", true);
            // The View menu already toggles these, so the page no longer repeats them.
            verify(!findText(dialog.contentItem, "Toolbar"));
            verify(!findText(dialog.contentItem, "Local directory tree"));
            const layout = findNamed(dialog.contentItem, "Layout of file and directory panes");
            const log = findNamed(dialog.contentItem, "Message log position");
            const already = findNamed(dialog.contentItem, "When starting a new connection while already connected");
            compare(layout.currentIndex, 0);
            compare(layout.count, 4);
            compare(log.count, 3);
            verify(findText(dialog.contentItem, "Prevent idle sleep during transfers and other operations").checked);
            layout.currentIndex = 3;
            log.currentIndex = 2;
            already.currentIndex = 1;
            findText(dialog.contentItem, "Swap local and remote panes").checked = true;
            findText(dialog.contentItem, "Disable drag and drop of files and folders").checked = true;
            verify(!findText(dialog.contentItem, "Compact file list rows").checked);
            findText(dialog.contentItem, "Compact file list rows").checked = true;
            findText(dialog.contentItem, "Verify downloads by reading the remote file again").checked = true;
            findText(dialog.contentItem, "Display momentary transfer speed instead of average speed").checked = true;
            dialog.footer.standardButton(Controls.DialogButtonBox.Apply).clicked();
            compare([prefs.paneLayout, prefs.logPosition, prefs.alreadyConnected], [3, 2, 1]);
            verify(prefs.swapPanes && prefs.dragDisabled && prefs.momentarySpeed && prefs.preventSleep && !prefs.trayIcon);
            verify(prefs.compactRows);
            verify(prefs.verifyDownloads);
            // The View menu's toggles are untouched by applying this page.
            verify(prefs.showToolbar && prefs.showQuick && prefs.showLog && prefs.showQueue);

            // Startup choices live in Behaviour; there is no separate Startup page.
            verify(!dialog.pages.some(page => page.id === "startup"));
            const siteManager = findText(dialog.contentItem, "Show the Site Manager");
            const reconnect = findText(dialog.contentItem, "Reconnect saved sites");
            verify(siteManager.visible && reconnect.visible);
            verify(reconnect.enabled);
            siteManager.checked = true;
            verify(!reconnect.enabled);
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
            verify(!prefs.startupSiteManager);
        }

        function test_parallelDownloads() {
            dialog.showPage("transfers");
            tryCompare(dialog, "opened", true);
            const workers = findNamed(dialog.contentItem, "Connections per large download");
            const threshold = findNamed(dialog.contentItem, "Minimum parallel download size in MiB");
            const parallel = findNamed(dialog.contentItem, "Download large files over several connections");
            verify(!parallel.checked);
            verify(!workers.enabled);
            verify(!threshold.enabled);
            parallel.checked = true;
            verify(workers.enabled);
            workers.value = 4;
            verify(threshold.enabled);
            threshold.value = 512;
            dialog.footer.standardButton(Controls.DialogButtonBox.Ok).clicked();
            tryCompare(dialog, "visible", false);
            compare(prefs.downloadWorkers, 4);
            compare(prefs.downloadThreshold, 512);

            dialog.showPage("transfers");
            tryCompare(dialog, "opened", true);
            verify(parallel.checked);
            compare(workers.value, 4);
            parallel.checked = false;
            dialog.footer.standardButton(Controls.DialogButtonBox.Ok).clicked();
            tryCompare(dialog, "visible", false);
            compare(prefs.downloadWorkers, 1);
        }

        function test_dateFormatter() {
            const locale = Qt.locale("en_US");
            const moment = new Date(2007, 8, 5, 15, 7, 9).getTime() / 1000;
            const custom = (date, time) => DateFormat.format(moment, { dateMode: 2, dateCustom: date, timeMode: 2, timeCustom: time }, locale);
            compare(DateFormat.format(moment, { dateMode: 1, dateCustom: "", timeMode: 1, timeCustom: "" }, locale), "2007-09-05 15:07");
            compare(custom("%d.%m.%y", "%I:%M:%S %p"), "05.09.07 03:07:09 PM");
            compare(custom("%A %e %B %Y", "%R"), "Wednesday  5 September 2007 15:07");
            compare(custom("%F (%j)", "%T"), "2007-09-05 (248) 15:07:09");
            compare(custom("100%% %Q", "%H"), "100% %Q 15");
            // System defaults follow the language.
            compare(DateFormat.format(moment, { dateMode: 0, dateCustom: "", timeMode: 0, timeCustom: "" }, locale),
                    new Date(moment * 1000).toLocaleString(locale, locale.dateFormat(Locale.ShortFormat)) + " "
                    + new Date(moment * 1000).toLocaleString(locale, locale.timeFormat(Locale.ShortFormat)));
        }

        function test_editingPages() {
            dialog.showPage("editing");
            tryCompare(dialog, "opened", true);
            const ok = dialog.footer.standardButton(Controls.DialogButtonBox.Ok);
            verify(findText(dialog.contentItem, "Use system's default editor for text files (Mousepad)").checked);
            verify(findText(dialog.contentItem, "Use filetype associations if available").checked);
            verify(findText(dialog.contentItem, "Watch locally edited files and prompt to upload modifications").checked);
            findText(dialog.contentItem, "Use custom editor:").checked = true;
            const command = findNamed(dialog.contentItem, "Custom editor command");
            command.text = "/usr/bin/missing";
            verify(!ok.enabled);
            verify(findText(dialog.contentItem, "The program missing could not be found.").visible);
            command.text = "\"/usr/bin/kate\" --new %f";
            verify(ok.enabled);
            findText(dialog.contentItem, "Always use default editor").checked = true;
            findText(dialog.contentItem, "Watch locally edited files and prompt to upload modifications").checked = false;
            const rules = findAllText(dialog.contentItem, "Quoting rules")[0];
            waitForRendering(dialog.contentItem);
            mouseClick(rules);
            verify(findAllText(dialog.contentItem, dialog.quotingRules).length === 1);

            dialog.showPage("associations");
            const associations = findNamed(dialog.contentItem, "Custom filetype associations");
            associations.text = "broken";
            verify(!ok.enabled);
            associations.text = "ini /usr/bin/kwrite %f";
            verify(ok.enabled);
            dialog.footer.standardButton(Controls.DialogButtonBox.Apply).clicked();
            compare([prefs.editorMode, prefs.customEditor, prefs.useAssociations, prefs.watchEdits, prefs.associations],
                    [2, "\"/usr/bin/kate\" --new %f", false, false, "ini /usr/bin/kwrite %f"]);

            // View/Edit as the double-click action is listed before None but stored as 3.
            dialog.showPage("files");
            const activation = findNamed(dialog.contentItem, "Double-click action on files");
            compare(activation.model[2], "View/Edit");
            activation.currentIndex = 2;
            dialog.footer.standardButton(Controls.DialogButtonBox.Ok).clicked();
            tryCompare(dialog, "visible", false);
            compare(prefs.fileActivation, 3);
            dialog.showPage("files");
            tryCompare(dialog, "opened", true);
            compare(activation.currentIndex, 2);
            prefs.fileActivation = 0; prefs.editorMode = 1; prefs.customEditor = ""; prefs.useAssociations = true;
            prefs.watchEdits = true; prefs.associations = "";
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
        }

        function test_debugPage() {
            dialog.showPage("debug");
            tryCompare(dialog, "opened", true);
            const menu = findText(dialog.contentItem, "Show debug menu");
            const level = findNamed(dialog.contentItem, "Debug information in message log");
            const raw = findText(dialog.contentItem, "Show raw directory listing");
            verify(!menu.checked && !raw.checked);
            compare(level.currentIndex, 0);
            compare(level.model, ["0 - None", "1 - Warning", "2 - Info", "3 - Verbose", "4 - Debug"]);
            verify(findText(dialog.contentItem, "Shows nothing beyond the usual status, warning and error messages.").visible);
            level.currentIndex = 3;
            verify(findText(dialog.contentItem, "Adds details such as the TCP addresses, resolved paths and transfer channels.").visible);
            menu.checked = true;
            raw.checked = true;
            dialog.footer.standardButton(Controls.DialogButtonBox.Ok).clicked();
            tryCompare(dialog, "visible", false);
            compare([prefs.debugMenu, prefs.debugLevel, prefs.rawListing], [true, 3, true]);
            dialog.showPage("debug");
            tryCompare(dialog, "opened", true);
            compare(level.currentIndex, 3);
            verify(menu.checked && raw.checked);
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
            prefs.debugMenu = false; prefs.debugLevel = 0; prefs.rawListing = false;
        }

        function test_languagePage() {
            dialog.showPage("language");
            tryCompare(dialog, "opened", true);
            const list = findNamed(dialog.contentItem, "Select language");
            const restart = () => { const walk = item => { for (const child of item.children) { if (child.objectName === "languageRestart") return child; const f = walk(child); if (f) return f; } return null; }; return walk(dialog.contentItem); };
            compare(list.count, 2);
            compare(list.model.map(row => row.name), ["Default system language", "English (en_US)"]);
            compare(list.currentIndex, 0);
            verify(!restart().visible);
            list.currentIndex = 1;
            verify(restart().visible);
            dialog.footer.standardButton(Controls.DialogButtonBox.Apply).clicked();
            compare(prefs.language, "en_US");
            verify(!restart().visible);
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
            dialog.showPage("language");
            tryCompare(dialog, "opened", true);
            compare(list.currentIndex, 1);
            list.currentIndex = 0;
            dialog.footer.standardButton(Controls.DialogButtonBox.Ok).clicked();
            tryCompare(dialog, "visible", false);
            compare(prefs.language, "");
        }

        function test_datesPage() {
            dialog.showPage("dates");
            tryCompare(dialog, "opened", true);
            const ok = dialog.footer.standardButton(Controls.DialogButtonBox.Ok);
            const preview = () => {
                const walk = item => { for (const child of item.children) { if (child.objectName === "datePreview") return child; const f = walk(child); if (f) return f; } return null; };
                return walk(dialog.contentItem).text;
            };
            const radios = findAllText(dialog.contentItem, "ISO 8601 (example: 2007-09-15)");
            radios[0].checked = true;
            findText(dialog.contentItem, "ISO 8601 (example: 15:47)").checked = true;
            compare(preview(), "2007-09-15 15:47");
            const customs = findAllText(dialog.contentItem, "Custom");
            compare(customs.length, 2);
            customs[1].checked = true;
            const timeField = findNamed(dialog.contentItem, "Custom time format");
            timeField.text = "no codes";
            verify(!ok.enabled);
            timeField.text = "%H.%M";
            verify(ok.enabled);
            compare(preview(), "2007-09-15 15.47");
            // The other date choice is not changed by picking a time choice.
            verify(radios[0].checked);
            const help = (() => { const walk = item => { for (const child of item.children) { if (child.objectName === "dateHelp") return child; const f = walk(child); if (f) return f; } return null; }; return walk(dialog.contentItem); })();
            verify(!help.visible);
            const link = findText(dialog.contentItem, "Show details about custom date and time formats");
            waitForRendering(dialog.contentItem);
            mouseClick(link);
            verify(help.visible);
            dialog.footer.standardButton(Controls.DialogButtonBox.Apply).clicked();
            compare([prefs.dateMode, prefs.timeMode, prefs.timeCustom], [1, 2, "%H.%M"]);
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
            prefs.dateMode = 0; prefs.timeMode = 0;
        }
        function findAllText(item, text, found) {
            found = found || [];
            for (const child of item.children) {
                if (!child.visible) continue;
                if (child.text === text) found.push(child);
                else findAllText(child, text, found);
            }
            return found;
        }

        function test_sizesPage() {
            dialog.showPage("sizes");
            tryCompare(dialog, "opened", true);
            const examples = () => {
                const found = [];
                const walk = item => { for (const child of item.children) { if (child.objectName === "sizeExample") found.push(child.text); walk(child); } };
                walk(dialog.contentItem);
                return found;
            };
            const locale = Qt.locale();
            const n = text => text.replace(/,/g, "\u0001").replace(/\./g, locale.decimalPoint).replace(/\u0001/g, locale.groupSeparator);
            compare(examples()[5], n("63,771,674,411,008 B"));
            findText(dialog.contentItem, "Binary prefixes using SI symbols (e.g. 1 KB = 1024 bytes)").checked = true;
            compare(examples(), ["12 B", "100 B", n("1.3 KB"), n("1.1 MB"), n("117.8 MB"), n("58.0 TB")]);
            findText(dialog.contentItem, "IEC binary prefixes (e.g. 1 KiB = 1024 bytes)").checked = true;
            findNamed(dialog.contentItem, "Number of decimal places").value = 2;
            compare(examples()[4], n("117.81 MiB"));
            findText(dialog.contentItem, "Decimal prefixes using SI symbols (e.g. 1 KB = 1000 bytes)").checked = true;
            compare(examples()[5], n("63.77 TB"));
            dialog.footer.standardButton(Controls.DialogButtonBox.Apply).clicked();
            compare([prefs.sizeFormat, prefs.sizeDecimals, prefs.thousandsSeparator], [3, 2, true]);
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
        }

        function test_filesAndPasswordsPages() {
            const forgets = [];
            const record = () => forgets.push(true);
            dialog.forgetPasswords.connect(record);
            dialog.showPage("files");
            tryCompare(dialog, "opened", true);
            findNamed(dialog.contentItem, "Sorting mode").currentIndex = 1;
            findNamed(dialog.contentItem, "Name sorting mode").currentIndex = 2;
            findNamed(dialog.contentItem, "Double-click action on directories").currentIndex = 2;
            const keepLinks = findText(dialog.contentItem, "Keep the link's path when opening a linked folder");
            verify(!keepLinks.checked, "links open at their target by default");
            keepLinks.checked = true;
            const withFind = findText(dialog.contentItem, "Search with the server's find command when possible");
            verify(withFind.checked);
            withFind.checked = false;
            dialog.page = "passwords";
            const dont = findText(dialog.contentItem, "Do not save passwords");
            verify(findText(dialog.contentItem, "Save passwords in the desktop’s password storage").checked);
            dont.checked = true;
            proxyCleanup.clear();
            findChild(dialog.contentItem, "forgetOldProxyPasswords").checked = true;
            dialog.footer.standardButton(Controls.DialogButtonBox.Apply).clicked();
            compare([prefs.folderSort, prefs.nameSort, prefs.folderActivation], [1, 2, 2]);
            verify(prefs.keepLinkPaths);
            verify(!prefs.searchWithFind);
            verify(!prefs.savePasswords);
            compare(forgets.length, 1);
            // Applying again does not remove anything twice.
            dialog.footer.standardButton(Controls.DialogButtonBox.Apply).clicked();
            compare(forgets.length, 1);
            compare(proxyCleanup.count, 1);
            dialog.forgetPasswords.disconnect(record);
            prefs.savePasswords = true;
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
        }

        function test_pageSearch() {
            failOnWarning(/Binding loop detected.*matchingPages/);
            dialog.showPage("connection");
            tryCompare(dialog, "opened", true);
            const search = findNamed(dialog.contentItem, "Search settings");
            const list = findNamed(dialog.contentItem, "Settings categories");
            const shown = () => list.model.map(item => item.row.id);
            compare(dialog.matchingPages, null);
            compare(shown().length, dialog.pages.length);
            list.forceActiveFocus();
            keyClick(Qt.Key_F, Qt.ControlModifier);
            verify(search.activeFocus, "Ctrl+F");

            // A page's own name matches, and its parent stays in view.
            search.text = "SFTP";
            verify(dialog.matchingPages.includes("sftp"));
            compare(shown()[0], "connection");
            verify(shown().includes("sftp"));
            verify(!shown().includes("language"));

            // So do the settings on a page, without regard to case, accents or word order.
            search.text = "seconds TIMEOUT";
            compare(dialog.matchingPages, ["connection"]);
            tryCompare(dialog, "page", "connection");
            search.text = "sócks";
            verify(dialog.matchingPages.includes("proxy"));
            tryCompare(dialog, "page", "proxy");
            compare(shown(), ["connection", "proxy"]);

            // The desktop's text editor is found by name, though the dialog opened elsewhere.
            search.text = "MOUSEPAD";
            compare(dialog.matchingPages, ["editing"]);
            tryCompare(dialog, "page", "editing");

            // What the user typed into a field is not searched.
            search.text = "example.org";
            compare(dialog.matchingPages, []);
            compare(list.count, 0);

            // Escape clears the search first and closes the dialog only after that.
            search.forceActiveFocus();
            keyClick(Qt.Key_Escape);
            compare(search.text, "");
            compare(shown().length, dialog.pages.length);
            verify(dialog.opened);
            search.text = "language";
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
            dialog.showPage("connection");
            tryCompare(dialog, "opened", true);
            compare(search.text, "");
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
        }

        function test_transfersPage() {
            dialog.showPage("transfers");
            tryCompare(dialog, "opened", true);
            waitForRendering(dialog.contentItem);
            const ok = dialog.footer.standardButton(Controls.DialogButtonBox.Ok);
            const download = findNamed(dialog.contentItem, "Simultaneous downloads");
            const replacement = findNamed(dialog.contentItem, "Replacement character");
            const enable = findNamed(dialog.contentItem, "Download limit in KiB/s");
            compare(download.from, 0);
            compare(download.to, 10);
            compare(dialog.actionKeys.join(","), "ask,replace,newer,size,size_or_newer,rename,skip");
            verify(!enable.enabled);
            compare(replacement.text, "_");

            // A replacement that would itself be replaced cannot be saved.
            for (const bad of [":", "/", "", "ab", "\u0085"]) {
                replacement.text = bad;
                verify(!ok.enabled, bad);
            }
            replacement.text = "-";
            verify(ok.enabled);

            download.value = 0;
            findNamed(dialog.contentItem, "Burst tolerance").currentIndex = 2;
            dialog.footer.standardButton(Controls.DialogButtonBox.Apply).clicked();
            compare(queue.lastSettings[2], 0);
            compare(queue.lastOptions, [false, 1000, 100, 2, "-", false]);
            findChild(dialog.footer, "cancelButton").clicked();
            tryCompare(dialog, "visible", false);
        }
    }
}
