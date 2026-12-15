#pragma once

// Starts desktop programs through KIO, so they start as the desktop starts
// them: with startup feedback, activation tokens and the right environment.

#include <KIO/ApplicationLauncherJob>
#include <KService>
#include <QtCore/QString>
#include <QtCore/QUrl>

namespace fileclaw {

// Opens `path` with the desktop entry `id`. False when there is no such
// entry. A program that fails to start later is reported through the
// editor's launchFailed signal.
template<typename Editor>
bool
launch_desktop_entry(Editor& editor, const QString& id, const QString& path)
{
    const auto service = KService::serviceByStorageId(id);
    if (!service) {
        return false;
    }
    auto* job = new KIO::ApplicationLauncherJob(service);
    job->setUrls({ QUrl::fromLocalFile(path) });
    QObject::connect(job, &KJob::result, &editor, [&editor, path](KJob* finished) {
        if (finished->error()) {
            Q_EMIT editor.launchFailed(path, finished->errorString());
        }
    });
    job->start();
    return true;
}

}
