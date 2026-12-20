import QtQuick
import QtTest
import "../qml"

TestCase {
    name: "ProxyCredentials"
    QtObject {
        id: prefs
        property int proxyType: 4
        property string proxyHost: "jump.example"
        property int proxyPort: 22
        property string proxyUser: "alice"
        property string proxyFingerprint: ""
    }
    QtObject {
        id: secrets
        property string requested: ""
        property string keep: ""
        property var saved: []
        signal valueLoaded(string key, string status, string value)
        signal valueSaved(string key, bool saved)
        signal valueRemoved(string key, bool removed)
        signal oldProxiesRemoved(bool success)
        function saveValue(key, value) { saved.push([key, value]); }
        function loadValue(parent, key) { requested = key; }
        function removeOldProxies(key) { keep = key; }
    }
    ProxyCredentials {
        id: credentials
        settings: prefs
        wallet: secrets
        appWindow: null
    }
    SignalSpy { id: ready; target: credentials; signalName: "loaded" }

    function test_verifiedProxyAndStaleResults() {
        credentials.loadProxyPassword();
        compare(secrets.requested, "");
        credentials.storeProxyPassword("first", true);
        const first = credentials.proxyGeneration;
        prefs.proxyHost = "other.example";
        credentials.storeProxyPassword("second", true);
        credentials.authenticated(first, "old");
        compare(secrets.saved.length, 0);
        credentials.authenticated(credentials.proxyGeneration, "verified");
        const key = 'proxy-v2-[4,"other.example",22,"alice","verified"]';
        compare(secrets.saved, [[key, "second"]]);
        credentials.loadProxyPassword();
        compare(secrets.requested, key);
        secrets.valueLoaded("wrong", "found", "stale");
        verify(credentials.proxyPasswordPending);
        compare(ready.count, 0);
        secrets.valueLoaded(key, "found", "current");
        compare(ready.count, 1);
        compare(credentials.proxyPassword, "current");
        credentials.forgetPrevious();
        compare(secrets.keep, key);
        prefs.proxyType = 0;
        credentials.forgetPrevious();
        compare(secrets.keep, "");
    }
}
