#pragma once

// Thin calls into Qt that cxx-qt-lib has no Rust version of. The rules that
// use them live in Rust.

#include <QtCore/QCoreApplication>
#include <QtCore/QDir>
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

// Folders only, with or without hidden ones.
template<typename Model>
void
show_hidden_folders(Model& model, bool show)
{
    QDir::Filters filters = QDir::Dirs | QDir::AllDirs | QDir::NoDotAndDotDot;
    if (show) {
        filters |= QDir::Hidden;
    }
    model.setFilter(filters);
}

}
