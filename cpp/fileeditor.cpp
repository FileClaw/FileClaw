#include "fileeditor.h"

#include <KApplicationTrader>
#include <KIO/ApplicationLauncherJob>
#include <KService>
#include <QDir>
#include <QFileInfo>
#include <QMimeDatabase>
#include <QProcess>
#include <QRegularExpression>
#include <QStandardPaths>
#include <QUrl>
#include <QUuid>

FileEditor::FileEditor(QObject *parent)
    : QObject(parent)
{
    preferredApplication = [](const QString &mimeType) {
        const auto service = KApplicationTrader::preferredService(mimeType);
        return service ? service->storageId() : QString();
    };
    programExists = [](const QString &program) {
        const QFileInfo file(program);
        if (file.isAbsolute()) return file.isFile() && file.isExecutable();
        return !QStandardPaths::findExecutable(program).isEmpty();
    };
    m_poll.setInterval(1000);
    connect(&m_poll, &QTimer::timeout, this, &FileEditor::poll);
}

QStringList FileEditor::commandFor(const QString &commandLine, const QString &path, QString *error)
{
    auto arguments = QProcess::splitCommand(commandLine);
    if (arguments.isEmpty()) {
        if (error) *error = tr("No command is given.");
        return {};
    }
    bool placed = false;
    for (qsizetype i = 1; i < arguments.size(); ++i) {
        if (arguments[i].contains(QLatin1String("%f"))) {
            arguments[i].replace(QLatin1String("%f"), path);
            placed = true;
        }
    }
    if (!placed) arguments << path;
    return arguments;
}

QList<QPair<QString, QString>> FileEditor::associations(const QString &text, QString *error)
{
    QList<QPair<QString, QString>> found;
    const auto lines = text.split(QLatin1Char('\n'));
    for (qsizetype i = 0; i < lines.size(); ++i) {
        const auto line = lines[i].trimmed();
        if (line.isEmpty()) continue;
        const auto space = line.indexOf(QRegularExpression(QStringLiteral("\\s")));
        auto extension = space < 0 ? line : line.left(space);
        if (extension.startsWith(QLatin1Char('.'))) extension.remove(0, 1);
        const auto command = space < 0 ? QString() : line.mid(space).trimmed();
        if (extension.isEmpty() || command.isEmpty() || QProcess::splitCommand(command).isEmpty()) {
            if (error && error->isEmpty())
                *error = tr("Line %1 needs an extension followed by a command.").arg(i + 1);
            continue;
        }
        found.append({extension.toLower(), command});
    }
    return found;
}

FileEditor::Choice FileEditor::choose(const QString &path, const QVariantMap &settings) const
{
    Choice choice;
    const QFileInfo file(path);
    const auto suffix = file.suffix().toLower();
    const auto fromCommand = [&](const QString &commandLine) {
        Choice command;
        command.command = commandFor(commandLine, path, &command.error);
        if (command.error.isEmpty() && !programExists(command.command.first()))
            command.error = tr("The program %1 could not be found.").arg(command.command.first());
        command.kind = command.error.isEmpty() ? Choice::Command : Choice::None;
        return command;
    };

    // Settings → File editing → Filetype associations come first.
    for (const auto &[extension, command] : associations(settings.value(QStringLiteral("associations")).toString(), nullptr)) {
        if (!suffix.isEmpty() && extension == suffix) return fromCommand(command);
    }

    const auto mode = settings.value(QStringLiteral("editorMode")).toInt();
    const auto useAssociations = settings.value(QStringLiteral("useAssociations"), true).toBool() || mode == 0;
    if (useAssociations) {
        const auto mimeType = QMimeDatabase().mimeTypeForFile(file).name();
        const auto service = preferredApplication(mimeType);
        if (!service.isEmpty()) {
            choice.kind = Choice::Desktop;
            choice.service = service;
            return choice;
        }
    }
    if (mode == 2) return fromCommand(settings.value(QStringLiteral("customEditor")).toString());
    if (mode == 1) {
        const auto service = preferredApplication(QStringLiteral("text/plain"));
        if (!service.isEmpty()) {
            choice.kind = Choice::Desktop;
            choice.service = service;
            return choice;
        }
        choice.error = tr("The desktop has no default editor for text files.");
        return choice;
    }
    choice.error = tr("No program is set up to open this type of file. Choose one in Settings → File editing.");
    return choice;
}

QString FileEditor::textEditor() const
{
    const auto service = KApplicationTrader::preferredService(QStringLiteral("text/plain"));
    return service ? service->name() : QString();
}

QString FileEditor::newDirectory()
{
    if (!m_root) m_root = std::make_unique<QTemporaryDir>(QDir(QDir::tempPath()).filePath(QStringLiteral("fileclaw-edit-XXXXXX")));
    if (!m_root->isValid()) return {};
    QDir root(m_root->path());
    const auto name = QUuid::createUuid().toString(QUuid::WithoutBraces);
    return root.mkdir(name) ? root.filePath(name) : QString();
}

QString FileEditor::open(const QString &path, const QVariantMap &settings)
{
    if (QFileInfo(path).isSymLink())
        return tr("To edit a linked file, open the target file directly.");
    const auto choice = choose(path, settings);
    if (choice.kind == Choice::Command) {
        auto arguments = choice.command;
        const auto program = arguments.takeFirst();
        if (!QProcess::startDetached(program, arguments, QFileInfo(path).absolutePath()))
            return tr("%1 could not be started.").arg(program);
        return {};
    }
    if (choice.kind == Choice::Desktop) {
        const auto service = KService::serviceByStorageId(choice.service);
        if (!service) return tr("The program %1 could not be found.").arg(choice.service);
        auto *job = new KIO::ApplicationLauncherJob(service);
        job->setUrls({QUrl::fromLocalFile(path)});
        connect(job, &KJob::result, this, [this, path](KJob *finished) {
            if (finished->error()) emit launchFailed(path, finished->errorString());
        });
        job->start();
        return {};
    }
    return choice.error;
}

QString FileEditor::checkCommand(const QString &commandLine) const
{
    QString error;
    const auto command = commandFor(commandLine, QStringLiteral("file"), &error);
    if (!error.isEmpty()) return error;
    if (!programExists(command.first())) return tr("The program %1 could not be found.").arg(command.first());
    return {};
}

QString FileEditor::checkAssociations(const QString &text) const
{
    QString error;
    const auto found = associations(text, &error);
    if (!error.isEmpty()) return error;
    for (const auto &[extension, command] : found) {
        const auto program = QProcess::splitCommand(command).first();
        if (!programExists(program)) return tr("The program %1 for .%2 files could not be found.").arg(program, extension);
    }
    return {};
}

FileEditor::Stamp FileEditor::stamp(const QString &path)
{
    const QFileInfo file(path);
    if (!file.exists()) return {};
    return {file.lastModified(), file.size()};
}

void FileEditor::watch(const QString &path)
{
    m_watched.insert(path, stamp(path));
    m_poll.start();
}

void FileEditor::unwatch(const QString &path)
{
    m_watched.remove(path);
    if (m_watched.isEmpty()) m_poll.stop();
}

void FileEditor::discard(const QString &path)
{
    unwatch(path);
    // Only copies inside this run's edit folder are ever deleted.
    const QFileInfo file(path);
    const auto folder = file.absolutePath();
    if (!m_root || !m_root->isValid() || QFileInfo(folder).absolutePath() != QDir(m_root->path()).absolutePath()) return;
    QDir(folder).removeRecursively();
}

void FileEditor::poll()
{
    for (auto it = m_watched.begin(); it != m_watched.end(); ++it) {
        const auto now = stamp(it.key());
        // Editors that save by replacing the file leave it missing for a moment.
        if (now.size < 0 || now == it.value()) continue;
        it.value() = now;
        emit modified(it.key());
    }
}
