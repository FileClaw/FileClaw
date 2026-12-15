#pragma once

// Thin calls into KDE Frameworks, so FileClaw chooses what Dolphin chooses.

#include <KApplicationTrader>
#include <QtCore/QMimeDatabase>
#include <QtCore/QString>

namespace fileclaw {

// The icon of the app the desktop opens `type` with, such as VLC's for
// video/x-matroska; empty without one.
inline QString
preferred_application_icon(const QString& type)
{
    const auto app = KApplicationTrader::preferredService(type);
    return app ? app->icon() : QString();
}

}

namespace fileclaw {

// The desktop entry that opens `type`, such as org.kde.kate.desktop; empty
// without one.
inline QString
preferred_application_id(const QString& type)
{
    const auto app = KApplicationTrader::preferredService(type);
    return app ? app->storageId() : QString();
}

// The name of the desktop's editor for text files, such as "Kate".
inline QString
text_editor_name()
{
    const auto app = KApplicationTrader::preferredService(QStringLiteral("text/plain"));
    return app ? app->name() : QString();
}

// A local file's type, from its name and contents, as Dolphin sees it.
inline QString
mime_type_for_path(const QString& path)
{
    return QMimeDatabase().mimeTypeForFile(path).name();
}

}
