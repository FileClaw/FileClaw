// Benchmark the production file list: FileList.qml with the Rust FileListModel, on synthetic
// rows with mixed case, Unicode, leading zeros and long digit runs.
//   cmake --build build --target sort_bench
//   LC_ALL=en_US.UTF-8 QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software build/sort_bench 100000
#include <QElapsedTimer>
#include <QGuiApplication>
#include <QHash>
#include <QJSValue>
#include <QMimeDatabase>
#include <QQmlContext>
#include <QQuickItem>
#include <QQuickView>
#include <QImage>
#include <algorithm>
#include <clocale>
#include <random>
#include <sys/resource.h>

struct Driver : QObject {
    Q_OBJECT
public:
    QMimeDatabase m_mimeTypes;
    QHash<QString, QString> m_fileTypes;
    QVariantList data;
    QList<QString> names;
    struct Input { const ushort *name; size_t len; quint64 size; bool folder; };
    QList<Input> input;

    // Same lookup as DesktopServices::fileType.
    Q_INVOKABLE QString fileType(const QString &name)
    {
        if (const auto cached = m_fileTypes.constFind(name); cached != m_fileTypes.cend()) return *cached;
        const auto type = m_mimeTypes.mimeTypeForFile(name, QMimeDatabase::MatchExtension);
        const auto text = type.isDefault() ? QString() : type.comment();
        if (m_fileTypes.size() > 8192) m_fileTypes.clear();
        m_fileTypes.insert(name, text);
        return text;
    }

    void generate(int n, int seed)
    {
        // The indices and row maps refer to the same shuffled snapshot. Keep
        // string storage alive until the next snapshot replaces both.
        data.clear();
        names.clear();
        input.clear();
        std::mt19937 gen(seed);
        QList<int> ids;
        for (int i = 0; i < n; ++i)
            ids.append(i);
        std::shuffle(ids.begin(), ids.end(), gen);
        const QStringList stems { "report", "Report", "café", "notes", "photo", "Åben", "Æble", "Zebra",
            "日本語", "file", "file", "file" };
        const QStringList ext { "txt", "jpg", "md", "zip", "csv" };
        for (int i : ids) {
            bool link = i % 23 == 0, folder = i % 10 == 0 || (link && i % 3 == 0);
            QString name = stems[i % stems.size()] + QString::number(i % 127).rightJustified(i % 4, '0') + "-"
                + QString::number(i) + "." + ext[i % ext.size()];
            if (i % 97 == 0)
                name = "data00000000000000000000000000000000000000" + QString::number(i);
            quint64 size = i % 41 == 0 ? UINT64_MAX - i : gen() % 100000;
            names.append(name);
            input.append({ names.last().utf16(), size_t(name.size()), size, folder });
            QVariantMap row { { "entryId", QString::number(i) }, { "name", name },
                { "kind",
                    link         ? "Link"
                        : folder ? "Folder"
                                 : "File" },
                { "bytes", QString::number(size) }, { "modified", "1726500000" }, { "permissions", "0644" },
                { "owner", "1000 1000" }, { "ownerNames", "user users" } };
            if (link && folder)
                row.insert("linkToDirectory", true);
            data.append(row);
        }
    }
};

int main(int argc, char **argv)
{
    QGuiApplication app(argc, argv);
    if (argc < 2) {
        fprintf(stderr, "usage: sort_bench ENTRIES...\n");
        return 2;
    }
    std::setlocale(LC_NUMERIC, "C");
    printf("variant,n,action,sync_ms,ready_ms,frame_ms,peak_mib,hash\n");
    for (int arg = 1; arg < argc; ++arg) {
        const int count = atoi(argv[arg]);
        if (count < 1) return 2;
        Driver driver;
        QQuickView view;
        view.rootContext()->setContextProperty("bench", &driver);
        view.setResizeMode(QQuickView::SizeRootObjectToView);
        view.resize(960, 640);
        view.setSource(QUrl::fromLocalFile(QStringLiteral(SORT_BENCH_DIR "/Production.qml")));
        auto *root = view.rootObject();
        if (!root) return 2;
        view.show();
        auto frame = [&] {
            QCoreApplication::processEvents();
            if (view.grabWindow().isNull()) qFatal("no frame");
        };
        driver.generate(80, 1);
        root->setProperty("rows", driver.data);
        frame();
        frame();
        int seed = 42;
        QElapsedTimer clock;
        auto run = [&](const char *op, const char *property, QVariant value) {
            clock.start();
            if (!root->setProperty(property, value)) qFatal("property");
            const double sync = clock.nsecsElapsed() / 1e6;
            // A large listing sorts in the background; the GUI thread stays free meanwhile.
            while (root->property("sorting").toBool())
                QCoreApplication::processEvents(QEventLoop::WaitForMoreEvents, 5);
            const double ready = clock.nsecsElapsed() / 1e6;
            frame();
            const double total = clock.nsecsElapsed() / 1e6;
            QVariant ok;
            if (!QMetaObject::invokeMethod(root, "benchmarkReady", Q_RETURN_ARG(QVariant, ok)) || !ok.toBool())
                qFatal("table not ready after frame");
            rusage usage {};
            getrusage(RUSAGE_SELF, &usage);
            QVariant ids;
            QMetaObject::invokeMethod(root, "shownIds", Q_RETURN_ARG(QVariant, ids));
            const auto list = ids.value<QJSValue>();
            if (list.property("length").toInt() != count + 1 || !list.property(0).toString().isEmpty())
                qFatal("rows");
            quint64 hash = 0;
            for (int i = 1; i <= count; ++i) hash = hash * 1000003 + list.property(i).toString().toUInt() + 1;
            printf("Production,%d,%s,%.2f,%.2f,%.2f,%ld,%llx\n", count, op, sync, ready, total,
                   usage.ru_maxrss / 1024, (unsigned long long)hash);
            fflush(stdout);
        };
        driver.generate(count, seed);
        run("refresh", "rows", driver.data);
        run("name", "ascending", false);
        run("natural", "nameSort", 2);
        run("naturalReverse", "ascending", true);
        driver.generate(count, ++seed);
        run("naturalRefresh", "rows", driver.data);
        run("size", "sortKey", 2);
    }
}
#include "production.moc"
