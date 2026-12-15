import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing

// Saved passwords against the desktop's real secret service, through the
// calls Main.qml makes: saving after sign-in, lookups, "Do not save
// passwords" and Edit → Clear private data. The test runner keeps them in a
// folder of their own, and the test removes what it creates. The storage may
// ask to be unlocked, so this runs only with FILECLAW_SECRET_TESTS=1.
TestCase {
    name: "SecretStore"

    TestFiles { id: files }
    SecretStore { id: store }
    ConnectionBrowser { id: browser }
    SignalSpy { id: lookups; target: store; signalName: "lookupFinished" }
    SignalSpy { id: cleanups; target: store; signalName: "cleanupFinished" }
    SignalSpy { id: loaded; target: store; signalName: "valueLoaded" }
    SignalSpy { id: saved; target: store; signalName: "valueSaved" }
    SignalSpy { id: removed; target: store; signalName: "valueRemoved" }

    function init() {
        if (files.env("FILECLAW_SECRET_TESTS") !== "1")
            skip("set FILECLAW_SECRET_TESTS=1 to use the desktop's secret service");
    }

    function uuid() {
        return "xxxxxxxx-xxxx-4xxx-8xxx-xxxxxxxxxxxx".replace(/x/g, () => Math.floor(Math.random() * 16).toString(16));
    }

    // [status, password]
    function lookup(id, scope) {
        lookups.clear();
        store.lookup(null, "ticket", id, scope);
        lookups.wait(30000);
        return [lookups.signalArguments[0][1], lookups.signalArguments[0][2]];
    }

    function save(id, scope, password) {
        store.stagePassword("ticket", id, scope, password);
        store.authenticationFinished("ticket", true);
        // Saving reports only failures. Give the service time to finish and replace old items.
        wait(1500);
    }

    function remove(ids) {
        cleanups.clear();
        store.removePasswords(null, ids);
        cleanups.wait(30000);
        return cleanups.signalArguments[0][0].slice().sort();
    }

    function test_passwords() {
        const id = "site-1";
        const scope = "host:22 user SHA256:abc";
        remove([id]);
        compare(lookup(id, scope)[0], "missing", "nothing saved yet");
        save(id, scope, "first påsswörd");
        compare(lookup(id, scope), ["found", "first påsswörd"]);
        compare(lookup(id, "other")[0], "different", "a password saved for another server key is not used");
        save(id, scope, "second");
        compare(lookup(id, scope)[1], "second", "saving replaces a password");
        store.stagePassword("other ticket", id, scope, "wrong");
        store.authenticationFinished("other ticket", false);
        wait(1500);
        compare(lookup(id, scope)[1], "second", "a failed sign-in saves nothing");
        compare(remove([id]), [id]);
        compare(lookup(id, scope)[0], "missing", "nothing left after removal");
        compare(remove(["never-saved"]), ["never-saved"], "removing a missing entry succeeds");
    }

    function test_values() {
        const key = "generic-proxy";
        store.removeValue(key);
        removed.wait(30000);
        loaded.clear();
        store.loadValue(null, key);
        loaded.wait(30000);
        compare(loaded.signalArguments[0][1], "missing", "no proxy password yet");
        store.saveValue(key, "pröxy");
        saved.wait(30000);
        verify(saved.signalArguments[0][1], "saves a value");
        loaded.clear();
        store.loadValue(null, key);
        loaded.wait(30000);
        compare([loaded.signalArguments[0][1], loaded.signalArguments[0][2]], ["found", "pröxy"]);
        removed.clear();
        store.removeValue(key);
        removed.wait(30000);
        verify(removed.signalArguments[0][1], "removes a value");
    }

    function site(name, wallet, key) {
        return JSON.stringify({ id: uuid(), parent: null, name: name, connection: Object.assign(
            { endpoint: { host: "test.invalid", port: 22, user: "user" }, key: key, local: "", remote: "", limit: 0 },
            wallet ? { wallet: wallet } : {}) });
    }

    function savedSites() {
        return browser.siteRows.filter(row => row.useWallet).length;
    }

    function test_forgetAndClearPasswords() {
        const sitesFile = files.scratch() + "/sites.json";
        const first = uuid(), second = uuid();
        verify(files.write(sitesFile, '{"version":1,"entries":[' + [site("Saved one", first, null),
            site("Saved two", second, null), site("Key", "", "/keys/id")].join(",") + "]}"));
        for (const id of [first, second])
            save(id, "scope", "secret");
        compare(lookup(first, "scope")[0], "found");
        compare(lookup(second, "scope")[0], "found");

        // DesktopPreferences.forgetPasswords → browser.forget_saved_passwords() → wallet.removePasswords(walletCleanup).
        browser.initialize_sites(sitesFile);
        compare(savedSites(), 2);
        compare(browser.forget_saved_passwords(), 2, "both sites switch to asking for the password");
        compare(savedSites(), 0);
        const cleanup = browser.walletCleanup;
        compare(cleanup.slice().sort(), [first, second].sort(), "both passwords are queued for removal");
        const gone = remove(cleanup);
        compare(gone, [first, second].sort());
        browser.acknowledge_wallet_cleanup(gone);
        compare(browser.walletCleanup, []);
        compare(lookup(first, "scope")[0], "missing");
        compare(lookup(second, "scope")[0], "missing");
        const text = files.read(sitesFile);
        verify(!text.includes('"wallet"') && text.includes("/keys/id"),
               "the sites file keeps the sites and key, without password references");

        // Edit → Clear private data → Site Manager entries: sites, folders, bookmarks and passwords go.
        const third = uuid();
        verify(files.write(sitesFile, '{"version":1,"entries":[' + [site("Saved three", third, null),
            site("Key", "", "/keys/id")].join(",") + '],"bookmarks":[{"id":"' + uuid()
            + '","site":null,"name":"B","local":"/","remote":"/"}]}'));
        save(third, "scope", "secret");
        compare(lookup(third, "scope")[0], "found");
        browser.initialize_sites(sitesFile);
        compare(browser.clear_sites(), 2, "both sites are removed");
        compare(browser.siteRows.length, 0);
        compare(browser.bookmarkRows.length, 0);
        const cleared = remove(browser.walletCleanup);
        browser.acknowledge_wallet_cleanup(cleared);
        compare(lookup(third, "scope")[0], "missing", "the cleared site's password is gone");
        compare(browser.walletCleanup, []);
    }
}
