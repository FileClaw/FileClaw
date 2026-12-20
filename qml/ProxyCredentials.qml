import QtQuick

QtObject {
    id: credentials
    required property var settings
    required property var wallet
    required property var appWindow
    signal loaded()
    signal notice(string message)

    // The proxy password is read from the desktop's password storage once at startup.
    // Connections wait for it, so they never go out with a missing password by accident.
    readonly property string proxySecretKey: "proxy-v2-" + JSON.stringify([
        settings.proxyType, settings.proxyHost, settings.proxyPort,
        settings.proxyUser, settings.proxyFingerprint])
    property int proxyGeneration: 0
    property string proxyPassword: ""
    property bool proxyPasswordPending: false
    readonly property bool proxyUsesPassword: settings.proxyType !== 0 && settings.proxyType !== 2
                                              && settings.proxyUser.length > 0

    function loadProxyPassword() {
        // A legacy generic-proxy value has no trustworthy endpoint association.
        if (!proxyUsesPassword || (settings.proxyType === 4 && !settings.proxyFingerprint)) return;
        proxyPasswordPending = true;
        wallet.loadValue(appWindow, proxySecretKey);
    }

    function storeProxyPassword(password, changedProxy) {
        ++proxyGeneration;
        proxyPasswordPending = false;
        proxyPassword = password;
        if (!proxyUsesPassword) return;
        if (settings.proxyType === 4 && password) {
            // Save only after this password has authenticated to a verified jump host.
            settings.proxyFingerprint = "";
            return;
        }
        if (password) wallet.saveValue(proxySecretKey, password);
        else if (!changedProxy) wallet.removeValue(proxySecretKey);
    }

    function authenticated(generation, fingerprint) {
        if (!fingerprint || generation !== proxyGeneration || !proxyPassword
                || settings.proxyType !== 4 || settings.proxyFingerprint) return;
        settings.proxyFingerprint = fingerprint;
        wallet.saveValue(proxySecretKey, proxyPassword);
    }

    function forgetPrevious() {
        wallet.removeOldProxies(proxyUsesPassword ? proxySecretKey : "");
    }

    property Connections walletEvents: Connections {
        target: credentials.wallet
        function onValueLoaded(key, status, value) {
            if (key !== credentials.proxySecretKey || !credentials.proxyPasswordPending) return;
            credentials.proxyPasswordPending = false;
            if (status === "found") credentials.proxyPassword = value;
            else if (status === "unavailable")
                credentials.notice(qsTr("The proxy password could not be read from the desktop’s password storage."));
            credentials.loaded();
        }
        function onOldProxiesRemoved(success) {
            credentials.notice(success ? qsTr("Previous proxy passwords removed.")
                : qsTr("Could not remove all previous proxy passwords. Unlock the wallet and try again."))
        }
        function onValueRemoved(key, removed) {
            if (!removed && key === credentials.proxySecretKey)
                credentials.notice(qsTr("The saved proxy password could not be removed."));
        }
        function onValueSaved(key, saved) {
            if (key === credentials.proxySecretKey && !saved)
                credentials.notice(qsTr("The proxy password could not be saved in the desktop’s password storage. It is used until you close the app."));
        }
    }
}
