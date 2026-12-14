// Exercise QML arrays and JavaScript objects through the generated CXX-Qt API.
#include <QCoreApplication>
#include <QFile>
#include <QQmlComponent>
#include <QQmlContext>
#include <QQmlEngine>
#include <QTemporaryDir>
#include "fileclaw_bridge/src/lib.cxxqt.h"

int main(int argc, char **argv)
{
    QCoreApplication app(argc, argv);
    QTemporaryDir scratch;
    if (!scratch.isValid()) return 2;
    ConnectionBrowser browser;
    browser.initialize_sites(scratch.filePath("sites.json"));
    QQmlEngine engine;
    auto *context = engine.rootContext();
    context->setContextProperty("browser", &browser);
    context->setContextProperty("destination", QUrl::fromLocalFile(scratch.filePath("queue.csv")));
    QQmlComponent component(&engine);
    component.setData(R"QML(
        import QtQml
        QtObject {
            property string result: "not run"
            Component.onCompleted: {
                const tabs = browser.save_tabs(["/tmp", "/"].map((path, i) =>
                    ({site: "", local: path, active: i === 1, recent: "deleted", password: "secret"})));
                if (tabs.includes("secret") || tabs.includes("deleted")) { result = "unexpected data"; return; }
                const restored = browser.restore_tabs("[null," + tabs.slice(1), "", true, true, false);
                if (restored.length !== 2 || restored[0].local !== "/tmp" || !restored[1].active
                    || restored[0].connect) { result = "tab round trip failed"; return; }
                const site = browser.save_site("", "", ["Lab", "localhost", "user", "22", "", "", ""], "", 0, 0);
                if (!site || !browser.restore_tabs("[]", site, true, true, false)[0].connect
                    || browser.restore_tabs("[]", site, true, true, true)[0].connect
                    || !browser.delete_site(site) || browser.restore_tabs("[]", site, true, true, false)[0].connect) {
                    result = "saved site validation failed"; return;
                }
                const row = {site:"server", direction:"Upload", source:"-filename", destination:"/file",
                             total:"18446744073709551615", bytes:"1", priority:false, status:"Waiting"};
                const snapshot = [row, Object.assign({},row,{source:"second", priority:true})].slice();
                result = browser.export_queue(destination, snapshot);
            }
        }
    )QML", QUrl());
    QScopedPointer<QObject> object(component.create());
    if (!object || !object->property("result").toString().isEmpty()) {
        qCritical() << component.errors() << (object ? object->property("result") : QVariant());
        return 1;
    }
    QFile file(scratch.filePath("queue.csv"));
    if (!file.open(QIODevice::ReadOnly)) return 1;
    const auto bytes = file.readAll();
    if (bytes != "Site,Direction,Source,Destination,Total bytes,Transferred bytes,Priority,Status\r\n"
                 "\"server\",\"Upload\",\"'-filename\",\"/file\",\"18446744073709551615\",\"1\",\"Normal\",\"Waiting\"\r\n"
                 "\"server\",\"Upload\",\"second\",\"/file\",\"18446744073709551615\",\"1\",\"High\",\"Waiting\"\r\n") {
        qCritical() << bytes;
        return 1;
    }
    if (browser.export_queue(QUrl("sftp://server/export"), {}).isEmpty()) return 1;
    qInfo() << "PASS QML tab restoration and queue CSV export";
}
