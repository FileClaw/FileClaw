import QtQuick
import QtTest
import FileClaw.Bridge
import FileClaw.Testing

// QML arrays and JavaScript objects through the generated CXX-Qt API.
TestCase {
    name: "DesktopBridge"

    TestFiles { id: files }
    ConnectionBrowser { id: browser }

    function test_tabsSitesAndQueueExport() {
        const scratch = files.scratch();
        browser.initialize_sites(scratch + "/sites.json");

        const tabs = browser.save_tabs(["/tmp", "/"].map((path, i) =>
            ({site: "", local: path, active: i === 1, recent: "deleted", password: "secret"})));
        verify(!tabs.includes("secret") && !tabs.includes("deleted"), "saved tabs keep no passwords or deleted sites");
        const restored = browser.restore_tabs("[null," + tabs.slice(1), "", true, true, false);
        compare(restored.length, 2);
        compare(restored[0].local, "/tmp");
        verify(restored[1].active);
        verify(!restored[0].connect);

        const site = browser.save_site("", "", ["Lab", "localhost", "user", "22", "", "", "", "4", "true", "512", "false"], "", 0, 0);
        verify(site);
        const profile = Array.from(browser.siteRows).find(row => row.id === site);
        compare(profile.uploadWorkers, 4);
        compare(profile.uploadThreshold, 512);
        verify(profile.automaticUpload);
        verify(!profile.parallelDisabled);
        verify(browser.save_site(site, "", ["Lab", "localhost", "user", "22", "", "", "", "4", "true", "512", "true"], "", 0, 0));
        verify(Array.from(browser.siteRows).find(row => row.id === site).parallelDisabled);
        verify(browser.restore_tabs("[]", site, true, true, false)[0].connect);
        verify(!browser.restore_tabs("[]", site, true, true, true)[0].connect);
        verify(browser.delete_site(site));
        verify(!browser.restore_tabs("[]", site, true, true, false)[0].connect);

        const row = {site: "server", direction: "Upload", source: "-filename", destination: "/file",
                     total: "18446744073709551615", bytes: "1", priority: "normal", status: "Waiting"};
        const snapshot = [row, Object.assign({}, row, {source: "second", priority: "highest"})].slice();
        compare(browser.export_queue(Qt.resolvedUrl("file://" + scratch + "/queue.csv"), snapshot), "");
        compare(files.read(scratch + "/queue.csv"),
                "Site,Direction,Source,Destination,Total bytes,Transferred bytes,Priority,Status\r\n"
                + "\"server\",\"Upload\",\"'-filename\",\"/file\",\"18446744073709551615\",\"1\",\"Normal\",\"Waiting\"\r\n"
                + "\"server\",\"Upload\",\"second\",\"/file\",\"18446744073709551615\",\"1\",\"Highest\",\"Waiting\"\r\n");
        verify(browser.export_queue("sftp://server/export", []).length > 0, "only local files can be exported to");
    }
}
