#include "language.h"

#include <QCoreApplication>
#include <QDir>
#include <QLocale>
#include <QSettings>
#include <QTranslator>

namespace {
const auto english = QStringLiteral("en_US");
const auto prefix = QStringLiteral("fileclaw_");
const auto directory = QStringLiteral(":/i18n");

QStringList translated()
{
    QStringList codes;
    for (const auto &file : QDir(directory).entryList({prefix + QStringLiteral("*.qm")}, QDir::Files))
        codes << file.mid(prefix.size()).chopped(3);
    return codes;
}

QString label(const QString &code)
{
    const QLocale locale(code);
    return QStringLiteral("%1 (%2)").arg(QLocale::languageToString(locale.language()), code);
}
}

QString Language::saved()
{
    QSettings settings;
    return settings.value(QStringLiteral("Desktop/language")).toString();
}

QString Language::apply(QCoreApplication &app, const QString &setting)
{
    const auto codes = translated();
    QString chosen;
    if (setting.isEmpty()) {
        // The first system language with a translation, else English.
        for (const auto &wanted : QLocale::system().uiLanguages(QLocale::TagSeparator::Underscore)) {
            for (const auto &code : codes) {
                if (code == wanted || code == wanted.section(QLatin1Char('_'), 0, 0)) {
                    chosen = code;
                    break;
                }
            }
            if (!chosen.isEmpty() || wanted.startsWith(QLatin1String("en"))) break;
        }
    } else if (codes.contains(setting)) {
        chosen = setting;
    }
    if (chosen.isEmpty()) return english;
    auto *translator = new QTranslator(&app);
    if (translator->load(prefix + chosen, directory)) {
        QCoreApplication::installTranslator(translator);
        return chosen;
    }
    delete translator;
    return english;
}

QVariantList Language::available()
{
    QVariantList languages{QVariantMap{{QStringLiteral("code"), english}, {QStringLiteral("name"), label(english)}}};
    for (const auto &code : translated()) {
        if (code != english)
            languages << QVariantMap{{QStringLiteral("code"), code}, {QStringLiteral("name"), label(code)}};
    }
    return languages;
}
