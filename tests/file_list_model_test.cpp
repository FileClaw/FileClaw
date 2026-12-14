// The production path of the file list: LocalBrowser publishes a listing, FileList's Rust model
// picks it up by key and sorts it in the background, and a revealed entry waits for that sort.
// No server or desktop services required: cmake --build build --target file_list_model_test
#include <QDir>
#include <QFile>
#include <QGuiApplication>
#include <QQmlComponent>
#include <QQmlContext>
#include <QQmlEngine>
#include <QQuickItem>
#include <QQuickView>
#include <QSignalSpy>
#include <QTemporaryDir>
#include <QTest>

int main(int argc, char **argv)
{
    QGuiApplication app(argc, argv);
    QTemporaryDir scratch;
    if (!scratch.isValid()) return 2;
    // Past the model's synchronous limit, so the order arrives from the worker thread.
    constexpr int files = 9000, folders = 10;
    for (int i = 0; i < files; ++i) {
        QFile file(scratch.filePath(QStringLiteral("f%1.txt").arg(i)));
        if (!file.open(QIODevice::WriteOnly) || file.write(QByteArray(i % 7, 'x')) != i % 7) return 2;
    }
    for (int i = 0; i < folders; ++i)
        if (!QDir(scratch.path()).mkdir(QStringLiteral("d%1").arg(i))) return 2;

    QQuickView view;
    view.engine()->rootContext()->setContextProperty("directory", scratch.path());
    QQmlComponent component(view.engine());
    component.setData(QStringLiteral(R"QML(
        import QtQuick
        import FileClaw.Bridge
        import "file://%1"
        Item {
            width: 600; height: 400
            property alias local: local
            property alias files: files
            LocalBrowser { id: local; onEntryChanged: id => files.revealEntry(id) }
            FileList {
                id: files
                anchors.fill: parent
                listing: local.listing
                revision: local.revision
                available: local.path.length > 0
                working: local.busy
                remote: false
                canTransfer: false
                atRoot: local.path === "/"
                nameSort: 2
            }
        }
    )QML").arg(QStringLiteral(QML_DIR)).toUtf8(), QUrl::fromLocalFile(QStringLiteral(QML_DIR "/")));
    auto *root = qobject_cast<QQuickItem *>(component.create());
    if (!root) {
        qCritical() << component.errors();
        return 1;
    }
    view.setContent(QUrl(), &component, root);
    view.show();
    auto *local = root->property("local").value<QObject *>();
    auto *list = root->property("files").value<QObject *>();
    auto *model = list->property("model").value<QObject *>();
    auto fail = [&](const char *what) {
        qCritical() << what << "count" << model->property("count") << "sorting" << model->property("sorting");
        return 1;
    };

    QSignalSpy sorting(model, SIGNAL(sortingChanged()));
    QMetaObject::invokeMethod(local, "navigate", Q_ARG(QString, scratch.path()));
    if (!QTest::qWaitFor([&] {
            return !local->property("busy").toBool() && !model->property("sorting").toBool()
                && model->property("count").toInt() == files + folders + 1;
        }, 20000))
        return fail("the listing did not arrive");
    if (sorting.count() < 2) return fail("a 9,010 entry listing should sort in the background");

    auto name = [&](int row) {
        QVariant entry;
        QMetaObject::invokeMethod(model, "entry", Q_RETURN_ARG(QVariant, entry), Q_ARG(int, row));
        return entry.toMap().value("name").toString();
    };
    // "..", folders in natural order, then files in natural order.
    if (name(0) != ".." || name(1) != "d0" || name(10) != "d9" || name(11) != "f0.txt" || name(12) != "f1.txt"
        || name(21) != "f10.txt" || name(files + folders) != "f8999.txt")
        return fail("unexpected order");
    QVariant totals;
    QMetaObject::invokeMethod(model, "summary", Q_RETURN_ARG(QVariant, totals), Q_ARG(QList<int>, {}));
    const auto summary = totals.toMap();
    if (summary.value("files").toInt() != files || summary.value("folders").toInt() != folders)
        return fail("unexpected summary");
    bool found = false;
    QMetaObject::invokeMethod(model, "hasName", Q_RETURN_ARG(bool, found), Q_ARG(QString, QStringLiteral("f42.txt")));
    if (!found) return fail("hasName");

    // Creating a folder publishes a new listing; the reveal must wait for its background sort.
    const auto key = local->property("listing").toString();
    const int version = model->property("rowsVersion").toInt();
    QMetaObject::invokeMethod(local, "create_directory", Q_ARG(QString, local->property("revision").toString()),
                              Q_ARG(QString, QStringLiteral("d5a")));
    if (!QTest::qWaitFor([&] {
            const auto selected = list->property("selected").toList();
            return selected.size() == 1 && selected[0].toMap().value("name") == "d5a";
        }, 20000))
        return fail("the new folder was not revealed");
    if (local->property("listing").toString() == key || model->property("rowsVersion").toInt() == version)
        return fail("the new listing was not published");
    int row = -1;
    QMetaObject::invokeMethod(model, "rowNamed", Q_RETURN_ARG(int, row), Q_ARG(QString, QStringLiteral("d5a")));
    if (name(7) != "d5a" || row != 7)
        return fail("the new folder is out of order");

    // Reversing sorts the same rows again without changing rowsVersion.
    const int same = model->property("rowsVersion").toInt();
    list->setProperty("ascending", false);
    if (!QTest::qWaitFor([&] { return !model->property("sorting").toBool(); }, 20000) || name(1) != "f8999.txt"
        || model->property("rowsVersion").toInt() != same)
        return fail("descending order");
    return 0;
}
