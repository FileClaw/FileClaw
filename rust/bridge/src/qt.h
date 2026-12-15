#pragma once

// Thin calls into Qt that cxx-qt-lib has no Rust version of. The rules that
// use them live in Rust.

#include <algorithm>

#include <QtCore/QCoreApplication>
#include <QtCore/QDir>
#include <QtCore/QItemSelectionModel>
#include <QtCore/QLocale>
#include <QtCore/QMimeDatabase>
#include <QtCore/QSettings>
#include <QtCore/QString>
#include <QtCore/QStringList>
#include <QtCore/QTranslator>
#include <QtGui/QClipboard>
#include <QtGui/QGuiApplication>
#include <QtGui/QIcon>
#include <QtGui/QWindow>
#include <QtWidgets/QApplication>
#include <QtGui/QAbstractFileIconProvider>
#include <QtGui/QFileSystemModel>

namespace fileclaw {

// The ID that parents a Secret Service prompt on `window`. Prompts take a
// parent window ID only on X11; elsewhere the service shows them on its own.
inline QString
prompt_parent(const QWindow* window)
{
    return window && QGuiApplication::platformName() == QLatin1String("xcb")
        ? QString::number(window->winId())
        : QString();
}

inline QString
application_name()
{
    return QCoreApplication::applicationName();
}

// What the desktop knows about a file's type from its name alone (remote
// files cannot be read): [type, icon, generic icon, description]. The type
// and description are empty when the name says nothing about the type.
inline QStringList
file_type_details(const QString& name)
{
    static const QMimeDatabase types;
    const auto type = types.mimeTypeForFile(name, QMimeDatabase::MatchExtension);
    const bool known = !type.isDefault();
    return { known ? type.name() : QString(), type.iconName(), type.genericIconName(),
        known ? type.comment() : QString() };
}

inline bool
has_theme_icon(const QString& name)
{
    return QIcon::hasThemeIcon(name);
}

inline QString
icon_theme_name()
{
    return QIcon::themeName();
}

inline QStringList
icon_theme_search_paths()
{
    return QIcon::themeSearchPaths();
}

// Selects whole `rows` with one selection change, joining consecutive rows into one
// range. Selecting row by row from QML costs quadratic time in Qt's range merging:
// seconds for a few thousand rows.
inline void
select_rows(QItemSelectionModel& selection, const QList<int>& rows, bool clear)
{
    const QAbstractItemModel* model = selection.model();
    if (!model)
        return;
    QList<int> sorted = rows;
    std::sort(sorted.begin(), sorted.end());
    const int count = model->rowCount();
    const int last_column = std::max(0, model->columnCount() - 1);
    QItemSelection ranges;
    for (qsizetype i = 0; i < sorted.size();) {
        const int first = sorted[i];
        int last = first;
        while (++i < sorted.size() && sorted[i] <= last + 1)
            last = std::max(last, sorted[i]);
        if (first >= 0 && last < count)
            ranges.append(QItemSelectionRange(model->index(first, 0), model->index(last, last_column)));
    }
    selection.select(ranges, clear ? QItemSelectionModel::ClearAndSelect : QItemSelectionModel::Select);
}

inline void
copy_text(const QString& text)
{
    QGuiApplication::clipboard()->setText(text);
}

inline void
beep()
{
    QApplication::beep();
}

// The translations built into the app, as file names in :/i18n.
inline QStringList
translation_files()
{
    return QDir(QStringLiteral(":/i18n")).entryList({ QStringLiteral("fileclaw_*.qm") }, QDir::Files);
}

// A language's name for Settings → Language, such as "English".
inline QString
language_name(const QString& code)
{
    return QLocale::languageToString(QLocale(code).language());
}

inline QStringList
system_ui_languages()
{
    return QLocale::system().uiLanguages(QLocale::TagSeparator::Underscore);
}

// Settings → Language: empty for the system language, else a locale name.
inline QString
saved_language()
{
    return QSettings().value(QStringLiteral("Desktop/language")).toString();
}

inline bool
install_translation(const QString& code)
{
    auto* translator = new QTranslator(QCoreApplication::instance());
    if (translator->load(QStringLiteral("fileclaw_") + code, QStringLiteral(":/i18n"))) {
        QCoreApplication::installTranslator(translator);
        return true;
    }
    delete translator;
    return false;
}

// Icons and type descriptions for a file-system model whose view shows neither. Qt's
// default looks up the MIME type of every entry, on the GUI thread too: about 200 ms when
// a folder holds 20,000 files, though the folder tree shows only folders. The type must
// not be empty: Qt then leaves the entries out.
class NoFileDetails : public QAbstractFileIconProvider
{
public:
    QIcon icon(IconType) const override { return {}; }
    QIcon icon(const QFileInfo&) const override { return {}; }
    QString type(const QFileInfo& info) const override
    {
        return info.isDir() ? QStringLiteral("Folder") : QStringLiteral("File");
    }
};

// Folders only, with or without hidden ones, and without the icons and file types that
// the folder tree doesn't show.
template<typename Model>
void
show_hidden_folders(Model& model, bool show)
{
    static NoFileDetails provider;
    if (model.iconProvider() != &provider) {
        model.setIconProvider(&provider);
    }
    QDir::Filters filters = QDir::Dirs | QDir::AllDirs | QDir::NoDotAndDotDot;
    if (show) {
        filters |= QDir::Hidden;
    }
    model.setFilter(filters);
}

}
