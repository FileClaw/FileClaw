pragma ComponentBehavior: Bound

import QtQuick
import org.kde.kirigami as Kirigami
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtQuick.Dialogs as Dialogs
import "SizeFormat.js" as SizeFormat
import "DateFormat.js" as DateFormat

EditorDialog {
    id: dialog

    required property var preferences
    required property var transfers
    signal preferencesCommitted()
    required property var keyBrowser
    property var keyFiles: []
    property string keyError: ""
    required property var hostKeys
    signal copyFingerprint(string fingerprint)
    required property bool diagnosticsAvailable
    // Settings → Language: [{ code, name }] for the built-in translations.
    property var languages: [{ code: "en_US", name: "English (en_US)" }]
    // Checks commands for the File editing pages: checkCommand(text), checkAssociations(text)
    // and textEditor, the desktop's editor for text files.
    property var fileEditor: null
    readonly property string editorError: !fileEditor ? ""
        : editorCustom.checked ? fileEditor.checkCommand(customEditorText.text) : ""
    readonly property string associationsError: fileEditor ? fileEditor.checkAssociations(associationsText.text) : ""
    readonly property string quotingRules: qsTr("Separate the program and its arguments with spaces. Put double quotes around a program or argument that contains spaces, for example \"/opt/My Editor/editor\" --new-window. Inside quotes, three double quotes (\"\"\") stand for one literal quote. %f stands for the file; without %f, the file is added at the end.")
    // False when the desktop has no system tray to put an icon in.
    property bool trayAvailable: true
    signal copyDiagnostics()
    // Applying "Do not save passwords" after saving them: the window converts the sites
    // and removes the stored passwords.
    signal forgetPasswords()
    readonly property int sizeMode: sizeBytes.checked ? 0 : sizeIec.checked ? 1 : sizeBinary.checked ? 2 : 3
    readonly property var sizePreview: ({ mode: sizeMode, thousandsSeparator: thousandsSeparator.checked, decimals: sizeDecimals.value })
    property string page: "connection"
    readonly property var pages: [
        { id: "connection", name: qsTr("Connection"), depth: 0 },
        { id: "sftp", name: qsTr("SFTP"), depth: 1 },
        { id: "proxy", name: qsTr("Generic proxy"), depth: 1 },
        { id: "transfers", name: qsTr("Transfers"), depth: 0 },
        { id: "conflicts", name: qsTr("File exists action"), depth: 1 },
        { id: "interface", name: qsTr("Interface"), depth: 0 },
        { id: "passwords", name: qsTr("Passwords"), depth: 1 },
        { id: "dates", name: qsTr("Date/time format"), depth: 1 },
        { id: "sizes", name: qsTr("Filesize format"), depth: 1 },
        { id: "files", name: qsTr("File lists"), depth: 1 },
        { id: "language", name: qsTr("Language"), depth: 0 },
        { id: "editing", name: qsTr("File editing"), depth: 0 },
        { id: "associations", name: qsTr("Filetype associations"), depth: 1 },
        { id: "logging", name: qsTr("Logging"), depth: 0 },
        { id: "debug", name: qsTr("Debug"), depth: 0 }
    ]
    readonly property var actionKeys: ["ask", "replace", "newer", "size", "size_or_newer", "rename", "skip"]
    // The page search: null when the field is empty, otherwise the IDs of the pages whose
    // name or settings contain every word typed, in tree order.
    // The desktop's editor for text files. Asking KDE can take about 50 ms after its list of
    // applications changes, so the dialog asks only once the Editing page or a search needs it.
    readonly property string textEditor: (page === "editing" || pageSearch.text.length > 0) && fileEditor
                                         ? fileEditor.textEditor : ""
    readonly property var matchingPages: {
        const words = searchable(pageSearch.text).split(/\s+/).filter(word => word.length > 0);
        if (!words.length) return null;
        return pages.filter(entry => {
            // The index was built before the editor's name was known.
            const editor = entry.id === "editing" ? "\n" + searchable(textEditor) : "";
            const text = searchable(entry.name) + "\n" + (pageIndex[entry.id] ?? "") + editor;
            return words.every(word => text.includes(word));
        }).map(entry => entry.id);
    }
    onMatchingPagesChanged: {
        if (matchingPages?.length && !matchingPages.includes(page)) page = matchingPages[0];
    }
    // Case and accents do not matter: "Proxy" finds "proxy", "desactive" finds "désactivé".
    function searchable(text) {
        return String(text).normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLocaleLowerCase();
    }
    // pageTexts() as of the dialog's opening. Reading control internals inside a binding
    // would make Qt warn about them.
    property var pageIndex: ({})
    // Lowercased text of each page's groups: titles, labels, options and placeholders. What
    // the user typed into a field is left out.
    function pageTexts() {
        const texts = {};
        const collect = (item, out) => {
            for (const key of ["title", "text", "placeholderText"]) {
                if (key === "text" && "readOnly" in item) continue;
                if (typeof item[key] === "string" && item[key]) out.push(item[key]);
            }
            if (Array.isArray(item.model))
                for (const choice of item.model)
                    out.push(typeof choice === "string" ? choice : choice?.[item.textRole] ?? choice?.text ?? "");
            for (const child of item.children) collect(child, out);
        };
        for (const group of settingsColumn.children) {
            if (!group.page) continue;
            const out = [];
            collect(group, out);
            texts[group.page] = (texts[group.page] ?? "") + "\n" + searchable(out.join("\n"));
        }
        return texts;
    }
    readonly property bool transferPage: page === "transfers" || page === "conflicts"
    // The proxy password lives in the desktop's password storage, not in the settings file.
    property string proxyPassword: ""
    signal proxyPasswordEdited(string password)
    // Proxy types as the bridge numbers them: none, HTTP CONNECT, SOCKS 4, SOCKS 5, SSH.
    readonly property int proxyType: proxyHttp.checked ? 1 : proxySocks4.checked ? 2 : proxySocks5.checked ? 3
                                     : proxySsh.checked ? 4 : 0
    readonly property string proxyError: {
        if (proxyType === 0) return "";
        if (!proxyHost.text.trim()) return qsTr("Enter the proxy host.");
        if (proxyType === 1 && proxyUser.text.includes(":")) return qsTr("HTTP proxy user names cannot contain a colon.");
        if (proxyType === 3 && (utf8Length(proxyUser.text) > 255 || utf8Length(proxyPasswordField.text) > 255))
            return qsTr("SOCKS 5 user names and passwords are limited to 255 bytes.");
        if (proxyType === 4 && !proxyUser.text.trim()) return qsTr("Enter the SSH proxy user name.");
        if (proxyType === 4 && !/^(\[[0-9A-Fa-f:.]+\]|[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*|[A-Za-z0-9.-]+)$/.test(proxyHost.text.trim()))
            return qsTr("Enter a valid SSH proxy host.");
        return "";
    }
    function utf8Length(text) {
        return encodeURIComponent(text).replace(/%[0-9A-F]{2}/g, "x").length;
    }
    // Characters Windows filesystems reject, as the transfer engine replaces them.
    readonly property string windowsReserved: "\\:*?\"<>|"
    readonly property string replacementError: {
        const text = replacement.text;
        if (Array.from(text).length !== 1) return qsTr("Enter one replacement character.");
        if (text === "/" || windowsReserved.includes(text) || text.charCodeAt(0) < 0x20)
            return qsTr("The replacement cannot itself be a character that gets replaced.");
        return "";
    }
    // A custom date or time format needs at least one strftime code.
    readonly property string dateError: (dateCustom.checked && !dateCustomText.text.includes("%"))
                                        || (timeCustom.checked && !timeCustomText.text.includes("%"))
                                        ? qsTr("A custom format needs at least one code, such as %Y or %H.") : ""
    readonly property var datePreview: ({ dateMode: dateIso.checked ? 1 : dateCustom.checked ? 2 : 0, dateCustom: dateCustomText.text,
                                          timeMode: timeIso.checked ? 1 : timeCustom.checked ? 2 : 0, timeCustom: timeCustomText.text })
    readonly property bool inputValid: !proxyError && !replacementError && !dateError && !editorError && !associationsError
    onInputValidChanged: updateButtons()
    function updateButtons() {
        for (const button of [Controls.DialogButtonBox.Ok, Controls.DialogButtonBox.Apply]) {
            const item = buttons.standardButton(button);
            if (item) item.enabled = inputValid;
        }
    }

    function showPage(key) {
        page = key;
        tree.reveal(key);
        open();
    }

    // "Quoting rules" link that shows or hides the explanation in `target`.
    component RulesLink: Controls.Label {
        property Item target
        text: qsTr("Quoting rules")
        color: Kirigami.Theme.linkColor
        font.underline: true
        Accessible.role: Accessible.Link
        Accessible.onPressAction: target.visible = !target.visible
        TapHandler { onTapped: parent.target.visible = !parent.target.visible }
        HoverHandler { cursorShape: Qt.PointingHandCursor }
    }
    component Hint: Controls.Label {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        color: Qt.alpha(palette.windowText, 0.76)
    }
    component KeyRow: Rectangle {
        id: keyRow
        required property string address
        required property string algorithm
        required property string fingerprint
        property bool heading: false
        property bool alternate: false
        color: heading || alternate ? Kirigami.Theme.alternateBackgroundColor : Kirigami.Theme.backgroundColor
        implicitHeight: cells.implicitHeight + 2 * Kirigami.Units.smallSpacing
        RowLayout {
            id: cells
            anchors.centerIn: parent
            width: parent.width - 2 * Kirigami.Units.largeSpacing
            spacing: Kirigami.Units.largeSpacing
            Repeater {
                model: [keyRow.address, keyRow.algorithm, keyRow.fingerprint]
                Controls.Label {
                    required property int index
                    required property string modelData
                    Layout.preferredWidth: index === 0 ? cells.width * 0.27 : cells.width * 0.21
                    Layout.fillWidth: index === 2
                    Layout.minimumWidth: 0
                    text: index === 2 ? modelData.replace(/^SHA256:/, "") : modelData
                    textFormat: Text.PlainText
                    font.weight: keyRow.heading ? Font.DemiBold : Font.Normal
                    wrapMode: index === 2 && !keyRow.heading ? Text.WrapAnywhere : Text.Wrap
                }
            }
            Controls.ToolButton {
                visible: !keyRow.heading
                icon.name: "edit-copy"
                text: qsTr("Copy fingerprint for %1").arg(keyRow.address)
                display: Controls.AbstractButton.IconOnly
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.text: text
                onClicked: dialog.copyFingerprint(keyRow.fingerprint)
            }
        }
    }

    component Limit: Controls.SpinBox {
        from: 1
        to: 10
        editable: true
        Layout.preferredWidth: 96
    }
    component Speed: Controls.SpinBox {
        from: 1
        to: 1048576
        stepSize: 10
        editable: true
        Layout.preferredWidth: 140
        textFromValue: value => String(value)
        valueFromText: text => Number(text)
    }
    component ConflictChoice: Controls.ComboBox {
        Layout.fillWidth: true
        model: [qsTr("Ask for action"), qsTr("Overwrite"), qsTr("Overwrite if source newer"),
                qsTr("Overwrite if different size"), qsTr("Overwrite if different size or source newer"),
                qsTr("Rename"), qsTr("Skip file")]
        Accessible.onPressAction: popup.open()
    }

    title: qsTr("Settings")
    width: Math.min(850, parent.width - 28)
    height: Math.min(565, parent.height - 28)

    function addKey(file) {
        const info = keyBrowser.inspect_key_file(file);
        if (info.error) {
            keyError = info.error;
            return;
        }
        const url = file.toString();
        const existing = keyFiles.indexOf(url);
        if (existing < 0) keyFiles = keyFiles.concat(url);
        keyError = existing < 0 ? "" : qsTr("This key file is already listed.");
        privateKeys.currentIndex = keyFiles.indexOf(url);
        privateKeys.positionViewAtIndex(privateKeys.currentIndex, ListView.Contain);
    }

    Dialogs.FileDialog {
        id: keyPicker
        title: qsTr("Add SSH private key")
        onAccepted: dialog.addKey(selectedFile)
    }
    Dialogs.FileDialog {
        id: editorPicker
        title: qsTr("Choose an editor")
        currentFolder: "file:///usr/bin"
        onAccepted: {
            const path = decodeURIComponent(selectedFile.toString().replace(/^file:\/\//, ""));
            customEditorText.text = /\s/.test(path) ? "\"" + path + "\"" : path;
        }
    }

    function apply() {
        if (!inputValid) return;
        preferences.proxyType = proxyType;
        preferences.proxyHost = proxyHost.text.trim();
        preferences.proxyPort = proxyPort.value;
        preferences.proxyUser = proxyType === 0 ? preferences.proxyUser : proxyUser.text;
        const password = proxyType === 2 ? "" : proxyPasswordField.text;
        if (proxyType !== 0 && password !== proxyPassword) proxyPasswordEdited(password);
        preferences.privateKeyFiles = keyFiles.slice();
        preferences.useSshAgent = useAgent.checked;
        if (transfers.queueReady && (totalLimit.value !== transfers.transferLimit ||
                uploadLimit.value !== transfers.uploadLimit || downloadLimit.value !== transfers.downloadLimit ||
                actionKeys[uploadAction.currentIndex] !== transfers.uploadConflictAction ||
                actionKeys[downloadAction.currentIndex] !== transfers.downloadConflictAction)) {
            transfers.apply_transfer_settings(totalLimit.value, uploadLimit.value, downloadLimit.value,
                actionKeys[uploadAction.currentIndex], actionKeys[downloadAction.currentIndex]);
        }
        if (transfers.queueReady && (speedLimits.checked !== transfers.speedLimits ||
                downloadSpeed.value !== transfers.downloadSpeedLimit || uploadSpeed.value !== transfers.uploadSpeedLimit ||
                burst.currentIndex !== transfers.burstTolerance || replacement.text !== transfers.invalidReplacement ||
                preallocate.checked !== transfers.preallocate)) {
            transfers.apply_transfer_options(speedLimits.checked, downloadSpeed.value, uploadSpeed.value,
                burst.currentIndex, replacement.text, preallocate.checked);
        }
        preferences.paneLayout = paneLayout.currentIndex;
        preferences.logPosition = logPosition.currentIndex;
        preferences.swapPanes = swapPanes.checked;
        preferences.compactRows = compactRows.checked;
        preferences.trayIcon = trayIcon.checked;
        preferences.preventSleep = preventSleep.checked;
        preferences.alreadyConnected = alreadyConnected.currentIndex;
        preferences.dragDisabled = dragDisabled.checked;
        preferences.momentarySpeed = momentarySpeed.checked;
        preferences.startupSiteManager = startupSiteManager.checked;
        preferences.localHidden = localHidden.checked;
        preferences.remoteHidden = remoteHidden.checked;
        // The list shows View/Edit before None; the stored values keep None at 2.
        preferences.fileActivation = [0, 1, 3, 2][fileActivation.currentIndex];
        preferences.folderActivation = folderActivation.currentIndex;
        preferences.folderSort = folderSort.currentIndex;
        preferences.nameSort = nameSort.currentIndex;
        preferences.ownerNames = ownerNamesChoice.checked;
        preferences.keepLinkPaths = keepLinkPaths.checked;
        preferences.editorMode = editorNone.checked ? 0 : editorCustom.checked ? 2 : 1;
        preferences.customEditor = customEditorText.text;
        preferences.useAssociations = useAssociations.checked;
        preferences.associations = associationsText.text;
        preferences.watchEdits = watchEdits.checked;
        preferences.language = languageList.currentIndex <= 0 ? "" : languages[languageList.currentIndex - 1].code;
        preferences.dateMode = datePreview.dateMode;
        preferences.dateCustom = dateCustomText.text;
        preferences.timeMode = datePreview.timeMode;
        preferences.timeCustom = timeCustomText.text;
        preferences.sizeFormat = sizeMode;
        preferences.thousandsSeparator = thousandsSeparator.checked;
        preferences.sizeDecimals = sizeDecimals.value;
        const forget = preferences.savePasswords && dontSavePasswords.checked;
        preferences.savePasswords = savePasswords.checked;
        if (forget) forgetPasswords();
        preferences.logTimestamps = timestamps.checked;
        preferences.debugMenu = debugMenu.checked;
        preferences.debugLevel = debugLevel.currentIndex;
        preferences.rawListing = rawListing.checked;
        preferences.dialTimeout = timeout.value;
        preferences.dialRetries = retries.value;
        preferences.restoreSite = restoreSite.checked;
        preferences.autoConnect = autoConnect.checked;
        preferences.sync();
        preferencesCommitted();
    }

    onAboutToShow: {
        pageSearch.clear();
        keyFiles = Array.from(preferences.privateKeyFiles);
        useAgent.checked = preferences.useSshAgent;
        keyError = "";
        privateKeys.currentIndex = keyFiles.length ? 0 : -1;
        totalLimit.value = transfers.transferLimit;
        uploadLimit.value = transfers.uploadLimit;
        downloadLimit.value = transfers.downloadLimit;
        uploadAction.currentIndex = Math.max(0, actionKeys.indexOf(transfers.uploadConflictAction));
        downloadAction.currentIndex = Math.max(0, actionKeys.indexOf(transfers.downloadConflictAction));
        speedLimits.checked = transfers.speedLimits;
        downloadSpeed.value = transfers.downloadSpeedLimit;
        uploadSpeed.value = transfers.uploadSpeedLimit;
        burst.currentIndex = transfers.burstTolerance;
        replacement.text = transfers.invalidReplacement;
        preallocate.checked = transfers.preallocate;
        paneLayout.currentIndex = preferences.paneLayout;
        logPosition.currentIndex = preferences.logPosition;
        swapPanes.checked = preferences.swapPanes;
        compactRows.checked = preferences.compactRows;
        trayIcon.checked = preferences.trayIcon;
        preventSleep.checked = preferences.preventSleep;
        alreadyConnected.currentIndex = preferences.alreadyConnected;
        dragDisabled.checked = preferences.dragDisabled;
        momentarySpeed.checked = preferences.momentarySpeed;
        startupSiteManager.checked = preferences.startupSiteManager;
        localHidden.checked = preferences.localHidden;
        remoteHidden.checked = preferences.remoteHidden;
        fileActivation.currentIndex = [0, 1, 3, 2][preferences.fileActivation] ?? 0;
        folderActivation.currentIndex = preferences.folderActivation;
        folderSort.currentIndex = preferences.folderSort;
        nameSort.currentIndex = preferences.nameSort;
        (preferences.ownerNames ? ownerNamesChoice : ownerIdsChoice).checked = true;
        keepLinkPaths.checked = preferences.keepLinkPaths;
        [dateSystem, dateIso, dateCustom][Math.max(0, Math.min(2, preferences.dateMode))].checked = true;
        [timeSystem, timeIso, timeCustom][Math.max(0, Math.min(2, preferences.timeMode))].checked = true;
        dateCustomText.text = preferences.dateCustom;
        [editorNone, editorSystem, editorCustom][Math.max(0, Math.min(2, preferences.editorMode))].checked = true;
        customEditorText.text = preferences.customEditor;
        (preferences.useAssociations ? useAssociations : alwaysDefault).checked = true;
        associationsText.text = preferences.associations;
        watchEdits.checked = preferences.watchEdits;
        editingRules.visible = false;
        associationRules.visible = false;
        languageList.currentIndex = preferences.language ? 1 + languages.findIndex(row => row.code === preferences.language) : 0;
        timeCustomText.text = preferences.timeCustom;
        dateHelp.visible = false;
        [sizeBytes, sizeIec, sizeBinary, sizeDecimal][Math.max(0, Math.min(3, preferences.sizeFormat))].checked = true;
        thousandsSeparator.checked = preferences.thousandsSeparator;
        sizeDecimals.value = preferences.sizeDecimals;
        (preferences.savePasswords ? savePasswords : dontSavePasswords).checked = true;
        timestamps.checked = preferences.logTimestamps;
        debugMenu.checked = preferences.debugMenu;
        debugLevel.currentIndex = Math.max(0, Math.min(4, preferences.debugLevel));
        rawListing.checked = preferences.rawListing;
        timeout.value = preferences.dialTimeout;
        retries.value = preferences.dialRetries;
        restoreSite.checked = preferences.restoreSite;
        autoConnect.checked = preferences.autoConnect;
        proxyNone.checked = true;
        [proxyNone, proxyHttp, proxySocks4, proxySocks5, proxySsh][preferences.proxyType]?.toggle();
        proxyHost.text = preferences.proxyHost;
        proxyPort.value = preferences.proxyPort;
        proxyUser.text = preferences.proxyUser;
        proxyPasswordField.text = proxyPassword;
        updateButtons();
        pageIndex = pageTexts();
    }
    onAccepted: apply()

    contentItem: RowLayout {
        spacing: 14
        ColumnLayout {
            Layout.preferredWidth: 218
            Layout.fillHeight: true
            Kirigami.SearchField {
                id: pageSearch
                Layout.fillWidth: true
                placeholderText: qsTr("Search settings…")
                Accessible.name: qsTr("Search settings")
                Keys.onDownPressed: tree.contentItem.forceActiveFocus()
                Keys.onReturnPressed: tree.contentItem.forceActiveFocus()
                Keys.onEnterPressed: tree.contentItem.forceActiveFocus()
                Keys.onEscapePressed: event => {
                    // The first Escape clears the search; the next one closes the dialog.
                    if (text) clear();
                    else event.accepted = false;
                }
            }
            Shortcut {
                sequences: [StandardKey.Find]
                enabled: dialog.opened
                onActivated: pageSearch.forceActiveFocus()
            }
            DialogTree {
                id: tree
                description: qsTr("Settings categories")
                showIcons: false
                rows: dialog.pages
                selectedId: dialog.page
                filterIds: dialog.matchingPages
                emptyText: qsTr("No settings match the search.")
                onChosen: key => dialog.page = key
            }
        }

        Controls.ScrollView {
            id: scroll
            Layout.fillWidth: true
            Layout.fillHeight: true
            contentWidth: availableWidth
            Controls.ScrollBar.horizontal.policy: Controls.ScrollBar.AlwaysOff
            ColumnLayout {
                id: settingsColumn
                width: scroll.availableWidth
                spacing: 14

                DialogGroup {
                    page: "connection"
                    visible: dialog.page === page
                    title: qsTr("Connection timeout")
                    ColumnLayout {
                        width: parent.width
                        RowLayout {
                            Controls.Label { text: qsTr("Timeout in seconds:") }
                            Limit { id: timeout; from: 3; to: 60; Accessible.name: qsTr("TCP connection timeout (seconds)") }
                            Hint { text: qsTr("3–60 seconds") }
                        }
                        Hint { text: qsTr("How long to wait for the server to accept a TCP connection. This limit applies to each attempt.") }
                    }
                }
                DialogGroup {
                    page: "connection"
                    visible: dialog.page === page
                    title: qsTr("Reconnection settings")
                    ColumnLayout {
                        width: parent.width
                        RowLayout {
                            Controls.Label { text: qsTr("Maximum number of retries:") }
                            Limit { id: retries; from: 0; to: 3; Accessible.name: qsTr("TCP connection retries") }
                            Hint { text: qsTr("0–3 retries") }
                        }
                        Hint { text: qsTr("If the server is unreachable, the client waits one second between attempts. Set this to 0 to try only once.") }
                    }
                }
                DialogGroup {
                    page: "proxy"
                    visible: dialog.page === page
                    title: qsTr("Generic proxy")
                    ColumnLayout {
                        width: parent.width
                        Controls.Label { text: qsTr("Type of generic proxy:") }
                        Controls.ButtonGroup { id: proxyTypes }
                        Controls.RadioButton { id: proxyNone; text: qsTr("None"); Controls.ButtonGroup.group: proxyTypes }
                        Controls.RadioButton { id: proxyHttp; text: qsTr("HTTP/1.1 using CONNECT method"); Controls.ButtonGroup.group: proxyTypes }
                        Controls.RadioButton { id: proxySocks4; text: qsTr("SOCKS 4"); Controls.ButtonGroup.group: proxyTypes }
                        Controls.RadioButton { id: proxySocks5; text: qsTr("SOCKS 5"); Controls.ButtonGroup.group: proxyTypes }
                        Controls.RadioButton { id: proxySsh; text: qsTr("SSH"); Controls.ButtonGroup.group: proxyTypes }
                        GridLayout {
                            Layout.fillWidth: true
                            Layout.topMargin: Kirigami.Units.smallSpacing
                            columns: 2
                            columnSpacing: 14
                            enabled: dialog.proxyType !== 0
                            Controls.Label { text: qsTr("Proxy host:") }
                            Controls.TextField {
                                id: proxyHost
                                Layout.fillWidth: true
                                Accessible.name: qsTr("Proxy host")
                                inputMethodHints: Qt.ImhNoAutoUppercase | Qt.ImhUrlCharactersOnly
                            }
                            Controls.Label { text: qsTr("Proxy port:") }
                            Controls.SpinBox {
                                id: proxyPort
                                from: 1
                                to: 65535
                                editable: true
                                Accessible.name: qsTr("Proxy port")
                                textFromValue: value => String(value)
                                valueFromText: text => Number(text)
                            }
                            Controls.Label { text: dialog.proxyType === 2 ? qsTr("User ID:") : qsTr("Proxy user:") }
                            Controls.TextField {
                                id: proxyUser
                                Layout.fillWidth: true
                                Accessible.name: qsTr("Proxy user")
                                placeholderText: dialog.proxyType === 4 ? qsTr("Required") : qsTr("Optional")
                            }
                            Controls.Label { text: qsTr("Proxy password:") }
                            Controls.TextField {
                                id: proxyPasswordField
                                Layout.fillWidth: true
                                enabled: dialog.proxyType !== 2
                                echoMode: TextInput.Password
                                Accessible.name: qsTr("Proxy password")
                                placeholderText: dialog.proxyType === 2 ? qsTr("SOCKS 4 has no password")
                                               : dialog.proxyType === 4 ? qsTr("Optional · empty uses the SSH agent and key files")
                                               : qsTr("Optional")
                            }
                        }
                        Hint {
                            visible: text.length > 0
                            text: dialog.proxyError
                            color: Kirigami.Theme.negativeTextColor
                        }
                        Hint {
                            text: qsTr("New SFTP connections go through this proxy, and the proxy looks up the server name. The server’s host key is still verified, so the proxy cannot read or change the session. The password is kept in the desktop’s password storage.")
                        }
                        Hint {
                            visible: dialog.proxyType === 4
                            text: qsTr("An SSH proxy is a jump host, as with ssh -J. You verify its own host key first, then the server’s. Without a proxy password it logs in with the SSH agent and key files from the SFTP page.")
                        }
                    }
                }
                DialogGroup {
                    page: "sftp"
                    visible: dialog.page === page
                    title: qsTr("Public key authentication")
                    ColumnLayout {
                        width: parent.width
                        Hint {
                            text: qsTr("Without a specific key, typed password or saved password, SFTP tries the enabled agent and these files before asking for a password.")
                        }
                        Controls.Frame {
                            Layout.fillWidth: true
                            padding: 1
                            Kirigami.Theme.colorSet: Kirigami.Theme.View
                            Kirigami.Theme.inherit: false
                            background: Rectangle {
                                color: Kirigami.Theme.backgroundColor
                                border.color: Qt.alpha(Kirigami.Theme.textColor, 0.25)
                            }
                            contentItem: ListView {
                                id: privateKeys
                                acceptedButtons: Qt.NoButton
                                implicitHeight: 116
                                clip: true
                                model: dialog.visible && dialog.page === "sftp" ? dialog.keyFiles : []
                                Accessible.name: qsTr("Private key files")
                                activeFocusOnTab: true
                                keyNavigationEnabled: true
                                Controls.ScrollBar.vertical: Controls.ScrollBar {}
                                delegate: Controls.ItemDelegate {
                                    id: keyItem
                                    required property int index
                                    required property string modelData
                                    readonly property var info: dialog.keyBrowser.inspect_key_file(modelData)
                                    width: privateKeys.width
                                    highlighted: ListView.isCurrentItem
                                    onClicked: privateKeys.currentIndex = index
                                    text: info.path || modelData
                                    contentItem: ColumnLayout {
                                        spacing: 2
                                        Controls.Label {
                                            Layout.fillWidth: true
                                            text: keyItem.text
                                            textFormat: Text.PlainText
                                            elide: Text.ElideMiddle
                                            font.weight: Font.DemiBold
                                        }
                                        Controls.Label {
                                            Layout.fillWidth: true
                                            text: keyItem.info.error || [keyItem.info.algorithm, keyItem.info.comment,
                                                keyItem.info.fingerprint].filter(Boolean).join(" · ")
                                            textFormat: Text.PlainText
                                            wrapMode: Text.Wrap
                                        }
                                    }
                                    Controls.ToolTip.visible: hovered
                                    Controls.ToolTip.text: text
                                }
                                Hint {
                                    anchors.centerIn: parent
                                    visible: privateKeys.count === 0
                                    text: qsTr("No private key files added")
                                }
                            }
                        }
                        RowLayout {
                            Controls.Button {
                                text: qsTr("Add key file…")
                                icon.name: "list-add"
                                onClicked: keyPicker.open()
                            }
                            Controls.Button {
                                text: qsTr("Remove key")
                                icon.name: "list-remove"
                                enabled: privateKeys.currentIndex >= 0 && privateKeys.currentIndex < privateKeys.count
                                Controls.ToolTip.visible: hovered
                                Controls.ToolTip.text: qsTr("Remove from this list and keep the file on disk")
                                onClicked: {
                                    const index = privateKeys.currentIndex;
                                    dialog.keyFiles = dialog.keyFiles.filter((file, i) => i !== index);
                                    privateKeys.currentIndex = Math.min(index, dialog.keyFiles.length - 1);
                                    dialog.keyError = "";
                                }
                            }
                            Item { Layout.fillWidth: true }
                            Controls.CheckBox {
                                id: useAgent
                                text: qsTr("Use SSH agent")
                            }
                        }
                        Hint {
                            visible: text.length > 0
                            textFormat: Text.PlainText
                            text: dialog.keyError
                            color: Kirigami.Theme.negativeTextColor
                        }
                        Hint {
                            visible: useAgent.checked && dialog.visible && !dialog.keyBrowser.agent_available()
                            text: qsTr("No SSH agent socket found. Set SSH_AUTH_SOCK before starting the app.")
                        }
                    }
                }
                DialogGroup {
                    page: "sftp"
                    visible: dialog.page === page
                    title: qsTr("Saved SFTP host keys")
                    ColumnLayout {
                        width: parent.width
                        Hint { text: qsTr("These fingerprints identify servers you have trusted. They are checked before you sign in.") }
                        Controls.Frame {
                            Layout.fillWidth: true
                            padding: 1
                            Kirigami.Theme.colorSet: Kirigami.Theme.View
                            Kirigami.Theme.inherit: false
                            background: Rectangle {
                                color: Kirigami.Theme.backgroundColor
                                border.color: Qt.alpha(Kirigami.Theme.textColor, 0.25)
                            }
                            contentItem: ColumnLayout {
                                spacing: 0
                                KeyRow {
                                    Layout.fillWidth: true
                                    heading: true
                                    address: qsTr("Host and port")
                                    algorithm: qsTr("Key type")
                                    fingerprint: qsTr("SHA-256 fingerprint")
                                }
                                ListView {
                                    id: keys
                                    acceptedButtons: Qt.NoButton
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: keys.count ? 112 : 48
                                    clip: true
                                    model: dialog.hostKeys?.rows ?? []
                                    Accessible.name: qsTr("Saved SFTP host keys")
                                    Controls.ScrollBar.vertical: Controls.ScrollBar {}
                                    delegate: KeyRow {
                                        required property var modelData
                                        required property int index
                                        width: keys.width
                                        alternate: index % 2 !== 0
                                        address: modelData.address
                                        algorithm: modelData.algorithm
                                        fingerprint: modelData.fingerprint
                                    }
                                    Hint {
                                        anchors.centerIn: parent
                                        width: parent.width - 24
                                        horizontalAlignment: Text.AlignHCenter
                                        visible: keys.count === 0
                                        textFormat: Text.PlainText
                                        text: dialog.hostKeys?.notice || qsTr("No saved host keys")
                                    }
                                }
                            }
                        }
                        Hint {
                            visible: keys.count > 0 && text.length > 0
                            textFormat: Text.PlainText
                            text: dialog.hostKeys?.notice ?? ""
                        }
                    }
                }
                Controls.Label {
                    visible: dialog.transferPage && !dialog.transfers.queueReady
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    text: qsTr("Transfer settings are unavailable while the queue is offline.")
                }
                DialogGroup {
                    page: "transfers"
                    visible: dialog.page === page
                    enabled: dialog.transfers.queueReady
                    title: qsTr("Simultaneous transfers")
                    GridLayout {
                        width: parent.width
                        columns: 3
                        columnSpacing: 14
                        Controls.Label { text: qsTr("Maximum simultaneous transfers:") }
                        Limit { id: totalLimit; Accessible.name: qsTr("Simultaneous transfers") }
                        Hint { text: qsTr("(1–10)") }
                        Controls.Label { text: qsTr("Limit for concurrent downloads:") }
                        Limit { id: downloadLimit; from: 0; Accessible.name: qsTr("Simultaneous downloads") }
                        Hint { text: qsTr("(0 for no limit)") }
                        Controls.Label { text: qsTr("Limit for concurrent uploads:") }
                        Limit { id: uploadLimit; from: 0; Accessible.name: qsTr("Simultaneous uploads") }
                        Hint { text: qsTr("(0 for no limit)") }
                        Hint {
                            Layout.columnSpan: 3
                            text: qsTr("The total limit applies across all tabs and both directions. Lower limits take effect as active transfers finish.")
                        }
                    }
                }
                DialogGroup {
                    page: "transfers"
                    visible: dialog.page === page
                    title: qsTr("Per-site limits")
                    Hint { width: parent.width; text: qsTr("To limit a single server, open its Transfer Settings tab in Site Manager. A site cannot exceed the global limits.") }
                }
                DialogGroup {
                    page: "transfers"
                    visible: dialog.page === page
                    enabled: dialog.transfers.queueReady
                    title: qsTr("Speed limits")
                    GridLayout {
                        width: parent.width
                        columns: 3
                        columnSpacing: 14
                        Controls.CheckBox { id: speedLimits; Layout.columnSpan: 3; text: qsTr("Enable speed limits") }
                        Controls.Label { text: qsTr("Download limit:"); enabled: speedLimits.checked }
                        Speed { id: downloadSpeed; enabled: speedLimits.checked; Accessible.name: qsTr("Download limit in KiB/s") }
                        Hint { text: qsTr("(in KiB/s)"); enabled: speedLimits.checked }
                        Controls.Label { text: qsTr("Upload limit:"); enabled: speedLimits.checked }
                        Speed { id: uploadSpeed; enabled: speedLimits.checked; Accessible.name: qsTr("Upload limit in KiB/s") }
                        Hint { text: qsTr("(in KiB/s)"); enabled: speedLimits.checked }
                        Controls.Label { text: qsTr("Burst tolerance:"); enabled: speedLimits.checked }
                        Controls.ComboBox {
                            id: burst
                            enabled: speedLimits.checked
                            Accessible.name: qsTr("Burst tolerance")
                            model: [qsTr("Normal"), qsTr("High"), qsTr("Very high")]
                        }
                        Item { Layout.fillWidth: true }
                        Hint {
                            Layout.columnSpan: 3
                            text: qsTr("Each limit is shared by all transfers in that direction, across all tabs, and also applies to transfers already running. After a pause, a higher burst tolerance lets a transfer briefly run faster, for up to 1, 2 or 5 seconds of the limit.")
                        }
                    }
                }
                DialogGroup {
                    page: "transfers"
                    visible: dialog.page === page
                    enabled: dialog.transfers.queueReady
                    title: qsTr("Filter invalid characters in filenames")
                    ColumnLayout {
                        width: parent.width
                        Hint { text: qsTr("Characters that the local filesystem does not support in filenames are replaced when downloading such a file.") }
                        RowLayout {
                            Controls.Label { text: qsTr("Replace invalid characters with:") }
                            Controls.TextField {
                                id: replacement
                                Layout.preferredWidth: 48
                                horizontalAlignment: TextInput.AlignHCenter
                                maximumLength: 2
                                Accessible.name: qsTr("Replacement character")
                            }
                        }
                        Hint {
                            visible: text.length > 0
                            text: dialog.replacementError
                            color: Kirigami.Theme.negativeTextColor
                        }
                        Hint {
                            textFormat: Text.PlainText
                            text: qsTr("Linux folders accept every character a remote name can hold. Downloads into a FAT, exFAT or NTFS drive or an SMB share replace these characters: %1, control characters, and spaces or periods at the end of a name.").arg(Array.from(dialog.windowsReserved).join(" "))
                        }
                    }
                }
                DialogGroup {
                    page: "transfers"
                    visible: dialog.page === page
                    enabled: dialog.transfers.queueReady
                    title: qsTr("Preallocation")
                    ColumnLayout {
                        width: parent.width
                        Controls.CheckBox { id: preallocate; text: qsTr("Preallocate space before downloading") }
                        Hint { text: qsTr("Reserves the file’s full size on disk when a download starts, which reduces fragmentation and fails early if the disk is too full. Filesystems without support skip this.") }
                    }
                }
                DialogGroup {
                    page: "conflicts"
                    visible: dialog.page === page
                    enabled: dialog.transfers.queueReady
                    title: qsTr("Default file exists action")
                    GridLayout {
                        width: parent.width
                        columns: 2
                        columnSpacing: 14
                        Controls.Label { text: qsTr("Downloads:") }
                        ConflictChoice { id: downloadAction; Accessible.name: qsTr("Download file exists action") }
                        Controls.Label { text: qsTr("Uploads:") }
                        ConflictChoice { id: uploadAction; Accessible.name: qsTr("Upload file exists action") }
                        Hint { Layout.columnSpan: 2; text: qsTr("These defaults apply to new jobs. Files already in the queue keep their original settings.") }
                    }
                }
                DialogGroup {
                    page: "conflicts"
                    visible: dialog.page === page
                    title: qsTr("Replacing files")
                    Hint { width: parent.width; text: qsTr("Rename keeps both files by adding a number to the new filename. If the server cannot safely replace a file, you will be asked to rename or skip it.") }
                }
                DialogGroup {
                    page: "interface"
                    visible: dialog.page === page
                    title: qsTr("Layout")
                    GridLayout {
                        width: parent.width
                        columns: 2
                        Controls.Label { text: qsTr("Layout of file and directory panes:") }
                        Controls.ComboBox {
                            id: paneLayout
                            Accessible.name: qsTr("Layout of file and directory panes")
                            Layout.fillWidth: true
                            model: [qsTr("Classic"), qsTr("Explorer"), qsTr("Widescreen"), qsTr("Blackboard")]
                        }
                        Controls.Label { text: qsTr("Message log position:") }
                        Controls.ComboBox {
                            id: logPosition
                            Accessible.name: qsTr("Message log position")
                            Layout.fillWidth: true
                            model: [qsTr("Above the file lists"), qsTr("Next to the transfer queue"), qsTr("As tab in the transfer queue pane")]
                        }
                        Controls.CheckBox { id: swapPanes; Layout.columnSpan: 2; text: qsTr("Swap local and remote panes") }
                        Controls.CheckBox {
                            id: compactRows
                            Layout.columnSpan: 2
                            text: qsTr("Compact file list rows")
                        }
                        Hint {
                            Layout.columnSpan: 2
                            text: [qsTr("Classic: local and remote side by side, each directory tree above its file list."),
                                   qsTr("Explorer: local above remote, each directory tree left of its file list."),
                                   qsTr("Widescreen: local and remote side by side, each directory tree left of its file list."),
                                   qsTr("Blackboard: like Widescreen, with both directory trees on the outer edges.")][Math.max(0, paneLayout.currentIndex)]
                                + " " + qsTr("Show or hide each part from the View menu.")
                        }
                    }
                }
                DialogGroup {
                    page: "interface"
                    visible: dialog.page === page
                    title: qsTr("Behaviour")
                    ColumnLayout {
                        width: parent.width
                        Controls.CheckBox {
                            id: trayIcon
                            enabled: dialog.trayAvailable || checked
                            text: qsTr("Keep running in the system tray when the window is closed")
                        }
                        Hint {
                            visible: !dialog.trayAvailable
                            text: qsTr("This desktop has no system tray. On GNOME, install the AppIndicator extension.")
                        }
                        Controls.CheckBox {
                            id: preventSleep
                            text: qsTr("Prevent idle sleep during transfers and other operations")
                        }
                        Controls.Label { text: qsTr("When starting a new connection while already connected:") }
                        Controls.ComboBox {
                            id: alreadyConnected
                            Accessible.name: qsTr("When starting a new connection while already connected")
                            model: [qsTr("Ask for action"), qsTr("Connect in new tab"), qsTr("Connect in current tab")]
                        }
                        Controls.CheckBox { id: dragDisabled; text: qsTr("Disable drag and drop of files and folders") }
                        Controls.Label { text: qsTr("On startup:"); Layout.topMargin: Kirigami.Units.smallSpacing }
                        Controls.CheckBox { id: restoreSite; text: qsTr("Restore tabs, saved sites and local folders") }
                        Controls.CheckBox { id: autoConnect; enabled: !startupSiteManager.checked; text: qsTr("Reconnect saved sites") }
                        Controls.CheckBox { id: startupSiteManager; text: qsTr("Show the Site Manager") }
                        Hint { text: qsTr("Restored tabs stay disconnected unless reconnection is on. Without restored tabs, only the last saved site reconnects. Showing the Site Manager turns reconnection off.") }
                    }
                }
                DialogGroup {
                    page: "interface"
                    visible: dialog.page === page
                    title: qsTr("Transfer queue")
                    ColumnLayout {
                        width: parent.width
                        Controls.CheckBox { id: momentarySpeed; text: qsTr("Display momentary transfer speed instead of average speed") }
                        Hint { text: qsTr("Momentary speed covers the last two seconds. Average speed covers the whole transfer, leaving out time spent paused.") }
                    }
                }
                DialogGroup {
                    page: "passwords"
                    visible: dialog.page === page
                    title: qsTr("Passwords")
                    ColumnLayout {
                        width: parent.width
                        Controls.RadioButton { id: savePasswords; text: qsTr("Save passwords in the desktop’s password storage") }
                        Controls.RadioButton { id: dontSavePasswords; text: qsTr("Do not save passwords") }
                        Hint {
                            text: qsTr("Saved passwords are kept by the desktop’s Secret Service, such as KDE Wallet or GNOME Keyring, which your login or its own password already protects. Sites choose “Saved password” as their logon type in Site Manager.")
                        }
                        Hint {
                            visible: dontSavePasswords.checked && dialog.preferences.savePasswords
                            color: Kirigami.Theme.neutralTextColor
                            text: qsTr("Applying this removes every saved server password from the password storage and switches those sites to “Ask for password”. The proxy password is still kept, because proxy connections need it.")
                        }
                    }
                }
                DialogGroup {
                    page: "editing"
                    visible: dialog.page === page
                    title: qsTr("Default editor")
                    ColumnLayout {
                        width: parent.width
                        Controls.ButtonGroup { id: editorChoice }
                        Controls.RadioButton { id: editorNone; Controls.ButtonGroup.group: editorChoice; text: qsTr("Do not use default editor") }
                        Controls.RadioButton {
                            id: editorSystem
                            Controls.ButtonGroup.group: editorChoice
                            text: dialog.textEditor
                                  ? qsTr("Use system's default editor for text files (%1)").arg(dialog.textEditor)
                                  : qsTr("Use system's default editor for text files")
                        }
                        Controls.RadioButton { id: editorCustom; Controls.ButtonGroup.group: editorChoice; text: qsTr("Use custom editor:") }
                        RowLayout {
                            Layout.leftMargin: Kirigami.Units.gridUnit * 1.5
                            Layout.fillWidth: true
                            Controls.TextField {
                                id: customEditorText
                                Layout.fillWidth: true
                                enabled: editorCustom.checked
                                placeholderText: "/usr/bin/kate"
                                Accessible.name: qsTr("Custom editor command")
                            }
                            Controls.Button {
                                text: qsTr("Browse…")
                                enabled: editorCustom.checked
                                onClicked: editorPicker.open()
                            }
                        }
                        Hint {
                            Layout.leftMargin: Kirigami.Units.gridUnit * 1.5
                            visible: dialog.editorError.length > 0
                            color: Kirigami.Theme.negativeTextColor
                            text: dialog.editorError
                        }
                        RowLayout {
                            Layout.leftMargin: Kirigami.Units.gridUnit * 1.5
                            Hint { text: qsTr("Command and its arguments need to be properly quoted.") }
                            RulesLink { target: editingRules }
                        }
                        Hint { id: editingRules; visible: false; Layout.leftMargin: Kirigami.Units.gridUnit * 1.5; text: dialog.quotingRules }
                    }
                }
                DialogGroup {
                    page: "editing"
                    visible: dialog.page === page
                    title: qsTr("Choosing the program")
                    ColumnLayout {
                        width: parent.width
                        enabled: !editorNone.checked
                        Controls.ButtonGroup { id: associationChoice }
                        Controls.RadioButton { id: useAssociations; Controls.ButtonGroup.group: associationChoice; text: qsTr("Use filetype associations if available") }
                        Controls.RadioButton { id: alwaysDefault; Controls.ButtonGroup.group: associationChoice; text: qsTr("Always use default editor") }
                        Hint { text: qsTr("Your own associations under Filetype associations always come first. Without a default editor, the desktop's program for the file type is used.") }
                    }
                }
                DialogGroup {
                    page: "editing"
                    visible: dialog.page === page
                    title: qsTr("Editing remote files")
                    ColumnLayout {
                        width: parent.width
                        Controls.CheckBox { id: watchEdits; text: qsTr("Watch locally edited files and prompt to upload modifications") }
                        Hint { text: qsTr("View/Edit downloads a remote file to a temporary folder and opens it. With watching on, saving it in the editor asks whether to upload it back.") }
                    }
                }
                DialogGroup {
                    page: "associations"
                    visible: dialog.page === page
                    title: qsTr("Custom filetype associations")
                    ColumnLayout {
                        width: parent.width
                        Controls.ScrollView {
                            Layout.fillWidth: true
                            Layout.preferredHeight: Kirigami.Units.gridUnit * 14
                            Controls.TextArea {
                                id: associationsText
                                objectName: "associationsText"
                                font.family: "monospace"
                                wrapMode: TextEdit.NoWrap
                                placeholderText: "ini /usr/bin/kwrite %f"
                                Accessible.name: qsTr("Custom filetype associations")
                            }
                        }
                        Hint {
                            visible: dialog.associationsError.length > 0
                            color: Kirigami.Theme.negativeTextColor
                            text: dialog.associationsError
                        }
                        Hint { text: qsTr("Format: Extension followed by properly quoted command and arguments.") }
                        Hint { text: qsTr("Example: png \"/opt/image viewer/viewer\" --open %f") }
                        RulesLink { target: associationRules }
                        Hint { id: associationRules; visible: false; text: dialog.quotingRules }
                    }
                }
                DialogGroup {
                    page: "language"
                    visible: dialog.page === page
                    title: qsTr("Select language")
                    ColumnLayout {
                        width: parent.width
                        Rectangle {
                            Layout.fillWidth: true
                            Layout.preferredHeight: Kirigami.Units.gridUnit * 14
                            Kirigami.Theme.colorSet: Kirigami.Theme.View
                            Kirigami.Theme.inherit: false
                            color: Kirigami.Theme.backgroundColor
                            border.color: Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.2)
                            ListView {
                                id: languageList
                                acceptedButtons: Qt.NoButton
                                objectName: "languageList"
                                anchors.fill: parent
                                anchors.margins: 1
                                clip: true
                                activeFocusOnTab: true
                                keyNavigationEnabled: true
                                Accessible.role: Accessible.List
                                Accessible.name: qsTr("Select language")
                                model: [{ code: "", name: qsTr("Default system language") }].concat(dialog.languages)
                                delegate: Controls.ItemDelegate {
                                    required property var modelData
                                    required property int index
                                    width: ListView.view.width
                                    text: modelData.name
                                    highlighted: ListView.isCurrentItem
                                    onClicked: languageList.currentIndex = index
                                }
                                Controls.ScrollBar.vertical: Controls.ScrollBar {}
                            }
                        }
                        Hint {
                            text: qsTr("FileClaw is only available in English so far. With the system language, English is used until a translation exists.")
                        }
                        Hint {
                            objectName: "languageRestart"
                            visible: languageList.currentIndex >= 0
                                     && (languageList.currentIndex === 0 ? "" : dialog.languages[languageList.currentIndex - 1].code) !== dialog.preferences.language
                            color: Kirigami.Theme.neutralTextColor
                            text: qsTr("If you change the language, you need to restart FileClaw.")
                        }
                    }
                }
                DialogGroup {
                    page: "dates"
                    visible: dialog.page === page
                    title: qsTr("Date formatting")
                    ColumnLayout {
                        width: parent.width
                        Controls.ButtonGroup { id: dateChoice }
                        Controls.RadioButton { id: dateSystem; Controls.ButtonGroup.group: dateChoice; text: qsTr("Use system defaults for current language") }
                        Controls.RadioButton { id: dateIso; Controls.ButtonGroup.group: dateChoice; text: qsTr("ISO 8601 (example: 2007-09-15)") }
                        Controls.RadioButton { id: dateCustom; Controls.ButtonGroup.group: dateChoice; text: qsTr("Custom") }
                        RowLayout {
                            Layout.leftMargin: Kirigami.Units.gridUnit * 1.5
                            Controls.TextField {
                                id: dateCustomText
                                enabled: dateCustom.checked
                                Accessible.name: qsTr("Custom date format")
                                Layout.preferredWidth: Kirigami.Units.gridUnit * 8
                            }
                            Controls.Label { text: qsTr("(example: %Y-%m-%d)") }
                        }
                    }
                }
                DialogGroup {
                    page: "dates"
                    visible: dialog.page === page
                    title: qsTr("Time formatting")
                    ColumnLayout {
                        width: parent.width
                        Controls.ButtonGroup { id: timeChoice }
                        Controls.RadioButton { id: timeSystem; Controls.ButtonGroup.group: timeChoice; text: qsTr("Use system defaults for current language") }
                        Controls.RadioButton { id: timeIso; Controls.ButtonGroup.group: timeChoice; text: qsTr("ISO 8601 (example: 15:47)") }
                        Controls.RadioButton { id: timeCustom; Controls.ButtonGroup.group: timeChoice; text: qsTr("Custom") }
                        RowLayout {
                            Layout.leftMargin: Kirigami.Units.gridUnit * 1.5
                            Controls.TextField {
                                id: timeCustomText
                                enabled: timeCustom.checked
                                Accessible.name: qsTr("Custom time format")
                                Layout.preferredWidth: Kirigami.Units.gridUnit * 8
                            }
                            Controls.Label { text: qsTr("(example: %H:%M:%S)") }
                        }
                    }
                }
                DialogGroup {
                    page: "dates"
                    visible: dialog.page === page
                    title: qsTr("Preview")
                    ColumnLayout {
                        width: parent.width
                        Controls.Label {
                            objectName: "datePreview"
                            // A fixed moment, so the preview shows every field clearly.
                            text: DateFormat.format(new Date(2007, 8, 15, 15, 47, 9).getTime() / 1000, dialog.datePreview, Qt.locale())
                        }
                        Hint { visible: dialog.dateError.length > 0; color: Kirigami.Theme.negativeTextColor; text: dialog.dateError }
                        Hint { text: qsTr("Used for the Last modified column in both file lists.") }
                        Controls.Label {
                            text: dateHelp.visible ? qsTr("Hide details about custom date and time formats")
                                                   : qsTr("Show details about custom date and time formats")
                            color: Kirigami.Theme.linkColor
                            font.underline: true
                            Accessible.role: Accessible.Link
                            Accessible.onPressAction: dateHelp.visible = !dateHelp.visible
                            TapHandler { onTapped: dateHelp.visible = !dateHelp.visible }
                            HoverHandler { cursorShape: Qt.PointingHandCursor }
                        }
                        GridLayout {
                            id: dateHelp
                            objectName: "dateHelp"
                            visible: false
                            columns: 2
                            columnSpacing: Kirigami.Units.largeSpacing
                            Repeater {
                                model: [
                                    "%Y", qsTr("Year, four digits (2007)"), "%y", qsTr("Year, two digits (07)"),
                                    "%m", qsTr("Month, 01–12"), "%b / %B", qsTr("Month name, short or full"),
                                    "%d", qsTr("Day of the month, 01–31"), "%e", qsTr("Day of the month, space-padded"),
                                    "%a / %A", qsTr("Weekday name, short or full"), "%j", qsTr("Day of the year, 001–366"),
                                    "%H", qsTr("Hour, 00–23"), "%I", qsTr("Hour, 01–12"), "%p", qsTr("AM or PM"),
                                    "%M", qsTr("Minute, 00–59"), "%S", qsTr("Second, 00–59"),
                                    "%F / %T / %R", qsTr("Shortcuts for %Y-%m-%d, %H:%M:%S and %H:%M"), "%%", qsTr("A literal %")
                                ]
                                Controls.Label {
                                    required property string modelData
                                    required property int index
                                    text: modelData
                                    font.family: index % 2 === 0 ? "monospace" : Qt.application.font.family
                                    Layout.fillWidth: index % 2 === 1
                                    wrapMode: Text.Wrap
                                }
                            }
                        }
                    }
                }
                DialogGroup {
                    page: "sizes"
                    visible: dialog.page === page
                    title: qsTr("Size formatting")
                    ColumnLayout {
                        width: parent.width
                        Controls.RadioButton { id: sizeBytes; text: qsTr("Display size in bytes") }
                        Controls.RadioButton { id: sizeIec; text: qsTr("IEC binary prefixes (e.g. 1 KiB = 1024 bytes)") }
                        Controls.RadioButton { id: sizeBinary; text: qsTr("Binary prefixes using SI symbols (e.g. 1 KB = 1024 bytes)") }
                        Controls.RadioButton { id: sizeDecimal; text: qsTr("Decimal prefixes using SI symbols (e.g. 1 KB = 1000 bytes)") }
                        Controls.CheckBox { id: thousandsSeparator; text: qsTr("Use thousands separator") }
                        RowLayout {
                            Controls.Label { text: qsTr("Number of decimal places:") }
                            Controls.SpinBox {
                                id: sizeDecimals
                                from: 0
                                to: 3
                                enabled: !sizeBytes.checked
                                Accessible.name: qsTr("Number of decimal places")
                            }
                        }
                    }
                }
                DialogGroup {
                    page: "sizes"
                    visible: dialog.page === page
                    title: qsTr("Examples")
                    Column {
                        width: parent.width
                        Repeater {
                            model: ["12", "100", "1324", "1157627", "123534374", "63771674411008"]
                            Controls.Label {
                                required property string modelData
                                objectName: "sizeExample"
                                width: Kirigami.Units.gridUnit * 8
                                horizontalAlignment: Text.AlignRight
                                text: SizeFormat.format(modelData, dialog.sizePreview, Qt.locale(), true)
                            }
                        }
                    }
                }
                DialogGroup {
                    page: "files"
                    visible: dialog.page === page
                    title: qsTr("Sorting")
                    GridLayout {
                        width: parent.width
                        columns: 2
                        Controls.Label { text: qsTr("Sorting mode:") }
                        Controls.ComboBox {
                            id: folderSort
                            Layout.fillWidth: true
                            Accessible.name: qsTr("Sorting mode")
                            model: [qsTr("Prioritize directories (default)"), qsTr("Keep directories on top"), qsTr("Sort directories inline")]
                        }
                        Controls.Label { text: qsTr("Name sorting mode:") }
                        Controls.ComboBox {
                            id: nameSort
                            Layout.fillWidth: true
                            Accessible.name: qsTr("Name sorting mode")
                            model: [qsTr("Case insensitive (default)"), qsTr("Case sensitive"), qsTr("Natural sort")]
                        }
                        Hint {
                            Layout.columnSpan: 2
                            text: qsTr("Prioritize puts directories first, and last when sorting in descending order. Natural sort orders numbers by value, so “file2” comes before “file10”.")
                        }
                    }
                }
                DialogGroup {
                    page: "files"
                    visible: dialog.page === page
                    title: qsTr("Owner/Group column")
                    ColumnLayout {
                        width: parent.width
                        Controls.ButtonGroup { id: ownerChoice }
                        Controls.RadioButton {
                            id: ownerNamesChoice
                            Controls.ButtonGroup.group: ownerChoice
                            text: qsTr("User and group names (default)")
                        }
                        Controls.RadioButton {
                            id: ownerIdsChoice
                            Controls.ButtonGroup.group: ownerChoice
                            text: qsTr("Numeric user and group IDs")
                        }
                        Hint {
                            text: qsTr("Names come from the server's directory listing. When a server does not send them, the IDs are shown.")
                        }
                    }
                }
                DialogGroup {
                    page: "files"
                    visible: dialog.page === page
                    title: qsTr("Symbolic links")
                    ColumnLayout {
                        width: parent.width
                        Controls.CheckBox {
                            id: keepLinkPaths
                            text: qsTr("Keep the link's path when opening a linked folder")
                        }
                        Hint {
                            text: qsTr("When on, a linked folder opens under the link's own path, and going up returns to the folder that holds the link. When off, the folder opens at the path it links to.")
                        }
                    }
                }
                DialogGroup {
                    page: "files"
                    visible: dialog.page === page
                    title: qsTr("Double-click action")
                    GridLayout {
                        width: parent.width
                        columns: 2
                        Controls.Label { text: qsTr("Double-click action on files:") }
                        Controls.ComboBox {
                            id: fileActivation
                            Layout.fillWidth: true
                            Accessible.name: qsTr("Double-click action on files")
                            model: [qsTr("Transfer"), qsTr("Add to queue"), qsTr("View/Edit"), qsTr("None")]
                        }
                        Controls.Label { text: qsTr("Double-click action on directories:") }
                        Controls.ComboBox {
                            id: folderActivation
                            Layout.fillWidth: true
                            Accessible.name: qsTr("Double-click action on directories")
                            model: [qsTr("Enter directory"), qsTr("Transfer"), qsTr("Add to queue"), qsTr("None")]
                        }
                    }
                }
                DialogGroup {
                    page: "files"
                    visible: dialog.page === page
                    title: qsTr("Hidden files")
                    ColumnLayout {
                        width: parent.width
                        Controls.CheckBox { id: localHidden; text: qsTr("Show hidden local files") }
                        Controls.CheckBox { id: remoteHidden; text: qsTr("Show hidden remote files") }
                    }
                }
                DialogGroup {
                    page: "debug"
                    visible: dialog.page === page
                    title: qsTr("Debugging settings")
                    ColumnLayout {
                        width: parent.width
                        Controls.CheckBox {
                            id: debugMenu
                            text: qsTr("Show debug menu")
                        }
                        Hint { text: qsTr("Adds a Debug menu with the settings below and commands to copy or clear the message log and open the settings and transfer queue folders.") }
                        RowLayout {
                            Layout.topMargin: Kirigami.Units.largeSpacing
                            Controls.Label { text: qsTr("Debug information in message log:") }
                            Controls.ComboBox {
                                id: debugLevel
                                Accessible.name: qsTr("Debug information in message log")
                                model: [qsTr("0 - None"), qsTr("1 - Warning"), qsTr("2 - Info"), qsTr("3 - Verbose"), qsTr("4 - Debug")]
                            }
                        }
                        Hint {
                            text: [qsTr("Shows nothing beyond the usual status and error messages."),
                                   qsTr("Adds failed connection attempts, failed listings and transfers, and warnings from the SSH library."),
                                   qsTr("Adds each step of connecting and the commands sent: listings, transfers, folders created, renamed and deleted, with how long they took."),
                                   qsTr("Adds details such as the TCP addresses, resolved paths and transfer channels."),
                                   qsTr("Adds the SSH and SFTP libraries' own messages. They are not tied to a tab, so each tab with a connection at this level shows them.")][debugLevel.currentIndex] ?? ""
                        }
                        Hint {
                            text: qsTr("The higher the debug level, the more information will be displayed in the message log. Displaying debug information has a negative impact on performance.")
                        }
                        Hint { text: qsTr("If reporting bugs, please provide logs with \"Verbose\" logging level. Debug lines name servers and paths; review them before sharing.") }
                        Controls.CheckBox {
                            id: rawListing
                            Layout.topMargin: Kirigami.Units.largeSpacing
                            text: qsTr("Show raw directory listing")
                        }
                        Hint { text: qsTr("Logs each line of the server's own directory listing (ls -l style). Reading them takes one extra request per listing.") }
                    }
                }
                DialogGroup {
                    page: "logging"
                    visible: dialog.page === page
                    title: qsTr("Message log")
                    ColumnLayout {
                        width: parent.width
                        Controls.CheckBox { id: timestamps; text: qsTr("Timestamp connection messages") }
                        Hint { text: qsTr("Each tab retains the last 80 messages, or the last 1000 while debug information or raw listings are shown.") }
                    }
                }
                DialogGroup {
                    page: "logging"
                    visible: dialog.page === page
                    title: qsTr("Diagnostics")
                    ColumnLayout {
                        width: parent.width
                        Hint { text: qsTr("Copy a summary of the current connection log without server addresses, usernames or file paths.") }
                        Controls.Button {
                            text: qsTr("Copy redacted diagnostics")
                            icon.name: "edit-copy"
                            enabled: dialog.diagnosticsAvailable
                            onClicked: dialog.copyDiagnostics()
                        }
                    }
                }
            }
        }
    }

    footer: Controls.DialogButtonBox {
        id: buttons
        standardButtons: Controls.DialogButtonBox.Ok | Controls.DialogButtonBox.Cancel | Controls.DialogButtonBox.Apply
        onApplied: dialog.apply()
        padding: 12
        background: Kirigami.Separator { height: 1 }
    }
}
