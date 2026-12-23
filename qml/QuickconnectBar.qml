pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The Quickconnect fields. Return or the button checks them here first: `submitted` means a
// connection can be attempted, otherwise the invalid fields are marked and nothing is lost.
ColumnLayout {
    id: bar

    // Splits and checks addresses, and lists the recent connections.
    required property var browser
    property var privateKeyFiles: []

    property alias host: hostField.text
    property alias user: usernameField.text
    property alias port: portField.text
    property alias password: passwordField.text
    property url keyFile
    property bool useKey: false

    signal submitted()
    signal chooseKey()

    spacing: 0

    function focusHost() { hostField.forceActiveFocus(); }

    function clearPassword() {
        passwordField.clear();
        showPassword.checked = false;
        passwordHost = "";
    }

    // The fields of a tab, without the password.
    function form() { return [host, user, port, keyFile, useKey]; }
    function restoreForm(form) {
        attempted = false;
        host = form[0];
        user = form[1];
        port = form[2];
        keyFile = form[3];
        useKey = Boolean(form[4]);
        clearPassword();
    }

    function selectKey(file) {
        clearPassword();
        keyFile = file;
        useKey = true;
    }

    // Shown only after an attempt, then kept up to date while the fields are corrected.
    property bool attempted: false
    readonly property var errors: {
        if (!attempted) return {};
        const found = Object.assign({}, browser.quickconnect_errors(host, user, port));
        if (useKey && !keyFile.toString()) found.key = qsTr("Choose a private key file");
        return found;
    }
    readonly property string errorText: [errors.host, errors.user, errors.key, errors.port].filter(text => text).join(" · ")
    onErrorTextChanged: Qt.callLater(settle)
    function settle() { if (!errorText) attempted = false; }

    function submit() {
        spreadAddress();
        attempted = true;
        if (!errorText) {
            attempted = false;
            submitted();
            return;
        }
        const field = errors.host ? hostField : errors.user ? usernameField
            : errors.key ? (quickKey.visible ? quickKey : keyButton) : portField;
        field.forceActiveFocus();
        if (field.selectAll) field.selectAll();
    }

    // The server the typed password is for, so a pasted URL for another one does not get it.
    // Empty for an invalid host: correcting it is no reason to lose the password.
    property string passwordHost: ""
    function serverOf(address) {
        if (browser.quickconnect_errors(address, "user", "").host) return "";
        return (browser.split_address(address).host || "").split("/")[0].toLowerCase();
    }

    // Moves the user, port and password of an address such as sftp://user@host:port/folder to
    // their fields. The folder stays behind the host, where it can be seen and changed.
    property bool spreading: false
    function spreadAddress() {
        const parts = browser.split_address(host);
        if (spreading || !parts.host || !(parts.url || parts.user || parts.port)) return;
        spreading = true;
        if (passwordHost && passwordHost !== parts.host.split("/")[0].toLowerCase()) clearPassword();
        host = parts.host;
        if (parts.user) user = parts.user;
        // A URL without a port means the standard one.
        if (parts.port || parts.url) port = parts.port || "";
        if (parts.password) {
            useKey = false;
            password = parts.password;
            passwordHost = serverOf(host);
        }
        spreading = false;
    }

    component FieldError: Rectangle {
        property string error: ""
        anchors.fill: parent
        visible: error.length > 0
        color: Qt.alpha(Kirigami.Theme.negativeTextColor, 0.12)
        border.color: Kirigami.Theme.negativeTextColor
        border.width: 2
        radius: Kirigami.Units.cornerRadius
    }

    RowLayout {
        Layout.fillWidth: true
        Layout.margins: Kirigami.Units.smallSpacing

        Controls.Label { text: qsTr("Host:") }
        Controls.TextField {
            id: hostField
            objectName: "quickHost"
            Layout.fillWidth: true
            Layout.minimumWidth: 85
            Layout.maximumWidth: 260
            focus: true
            placeholderText: qsTr("Host or sftp:// address")
            Accessible.name: qsTr("SFTP host")
            Accessible.description: bar.errors.host || ""
            property int lastLength: 0
            onTextChanged: {
                // A pasted URL spreads at once, a typed one when the field is left.
                const pasted = text.length - lastLength > 1;
                lastLength = text.length;
                if (pasted && activeFocus && text.includes("://")) Qt.callLater(bar.spreadAddress);
            }
            onEditingFinished: bar.spreadAddress()
            onAccepted: bar.submit()
            FieldError { error: bar.errors.host || "" }
        }
        Controls.Label { text: qsTr("Username:") }
        Controls.TextField {
            id: usernameField
            objectName: "quickUser"
            Layout.fillWidth: true
            Layout.minimumWidth: 68
            Layout.maximumWidth: 130
            Accessible.name: qsTr("Username")
            Accessible.description: bar.errors.user || ""
            onAccepted: bar.submit()
            FieldError { error: bar.errors.user || "" }
        }
        Controls.ComboBox {
            objectName: "quickMethod"
            Layout.preferredWidth: 118
            model: [qsTr("Password"), qsTr("Private key")]
            currentIndex: bar.useKey ? 1 : 0
            wheelEnabled: false
            Accessible.name: qsTr("Log in with")
            Controls.ToolTip.text: qsTr("Log in with a password or a private key file")
            Controls.ToolTip.visible: hovered && !popup.visible
            Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
            onActivated: index => {
                bar.useKey = index === 1;
                currentIndex = Qt.binding(() => bar.useKey ? 1 : 0);
                if (!bar.useKey) passwordField.forceActiveFocus();
                else if (!bar.keyFile.toString() && !bar.privateKeyFiles.length) bar.chooseKey();
            }
        }
        Controls.TextField {
            id: passwordField
            objectName: "quickPassword"
            visible: !bar.useKey
            Layout.fillWidth: true
            Layout.minimumWidth: 80
            Layout.maximumWidth: 150
            rightPadding: showPassword.width
            echoMode: showPassword.checked ? TextInput.Normal : TextInput.Password
            // Shown as text, it must still stay out of the keyboard's suggestions.
            inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
            Accessible.name: qsTr("Password")
            onTextEdited: bar.passwordHost = text ? bar.serverOf(bar.host) : ""
            onAccepted: bar.submit()
            Controls.ToolButton {
                id: showPassword
                objectName: "showPassword"
                anchors.right: parent.right
                height: parent.height
                width: height
                checkable: true
                focusPolicy: Qt.TabFocus
                display: Controls.AbstractButton.IconOnly
                icon.name: checked ? "password-show-off" : "password-show-on"
                text: checked ? qsTr("Hide password") : qsTr("Show password")
                Accessible.name: text
                Controls.ToolTip.text: text
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
            }
        }
        PrivateKeySelector {
            id: quickKey
            objectName: "quickKey"
            visible: bar.useKey && files.length > 0
            Layout.fillWidth: true
            Layout.minimumWidth: 80
            Layout.preferredWidth: 130
            Layout.maximumWidth: 165
            compact: true
            Accessible.name: qsTr("Quickconnect private key")
            Accessible.description: bar.errors.key || ""
            files: bar.privateKeyFiles
            selectedFile: bar.keyFile
            onSelected: file => bar.selectKey(file)
            FieldError { error: bar.errors.key || "" }
        }
        Controls.Button {
            id: keyButton
            objectName: "quickKeyButton"
            visible: bar.useKey && !quickKey.visible
            Layout.fillWidth: true
            Layout.minimumWidth: 80
            Layout.maximumWidth: 150
            text: quickKey.currentPath.split("/").pop().replace(/&/g, "&&") || qsTr("Choose file…")
            Accessible.description: bar.errors.key || ""
            onClicked: bar.chooseKey()
            FieldError { error: bar.errors.key || "" }
        }
        Controls.Label { text: qsTr("Port:") }
        Controls.TextField {
            id: portField
            objectName: "quickPort"
            Layout.preferredWidth: 65
            placeholderText: "22"
            Accessible.name: qsTr("Port")
            Accessible.description: bar.errors.port || ""
            inputMethodHints: Qt.ImhDigitsOnly
            onAccepted: bar.submit()
            FieldError { error: bar.errors.port || "" }
        }
        Controls.Button {
            objectName: "quickconnectButton"
            text: qsTr("Quickconnect")
            onClicked: bar.submit()
        }
        Controls.ToolButton {
            icon.name: "arrow-down"
            Accessible.name: qsTr("Quickconnect options and history")
            onClicked: recentMenu.popup(width - recentMenu.width, height)

            Controls.Menu {
                id: recentMenu

                Instantiator {
                    model: Array.from(bar.browser.recentSites || [])
                    onObjectAdded: (index, object) => recentMenu.insertItem(index, object)
                    onObjectRemoved: (index, object) => recentMenu.removeItem(object)
                    delegate: Controls.MenuItem {
                        required property var modelData
                        text: modelData.label
                        onTriggered: {
                            bar.restoreForm([modelData.host, modelData.user, modelData.port, modelData.key, modelData.useKey]);
                            bar.focusHost();
                        }
                    }
                }
                Controls.MenuSeparator { visible: bar.privateKeyFiles.length > 0 && bar.browser.recentSites?.length > 0 }
                Repeater {
                    model: bar.privateKeyFiles
                    Controls.MenuItem {
                        required property string modelData
                        readonly property string path: quickKey.pathFor(modelData)
                        text: path.replace(/&/g, "&&")
                        icon.name: "dialog-password"
                        checkable: true
                        checked: bar.useKey && quickKey.currentPath === path
                        onTriggered: bar.selectKey(modelData)
                    }
                }
                Controls.MenuItem {
                    text: qsTr("Choose key file…")
                    onTriggered: bar.chooseKey()
                }
                Controls.MenuItem {
                    text: qsTr("Use password")
                    enabled: bar.useKey
                    onTriggered: { bar.useKey = false; passwordField.forceActiveFocus(); }
                }
                Controls.MenuSeparator {}
                Controls.MenuItem {
                    enabled: bar.browser.recentSites?.length > 0
                    text: qsTr("Clear Quickconnect history")
                    onTriggered: bar.browser.clear_recent_sites()
                }
            }
        }
    }

    Controls.Label {
        objectName: "quickError"
        visible: bar.errorText.length > 0
        Layout.fillWidth: true
        Layout.leftMargin: Kirigami.Units.smallSpacing
        Layout.rightMargin: Kirigami.Units.smallSpacing
        Layout.bottomMargin: Kirigami.Units.smallSpacing
        text: bar.errorText
        textFormat: Text.PlainText
        color: Kirigami.Theme.negativeTextColor
        wrapMode: Text.Wrap
        Accessible.role: Accessible.AlertMessage
    }
}
