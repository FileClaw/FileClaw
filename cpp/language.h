#pragma once

#include <QString>
#include <QVariantList>

class QCoreApplication;

namespace Language {
// The interface language as Settings → Language stores it: empty for the system language,
// otherwise a locale name such as "en_US".
QString saved();

// Installs the translation for `setting` before any QML loads, and returns the language in
// use. English is built in; other languages come from :/i18n/fileclaw_<code>.qm.
QString apply(QCoreApplication &app, const QString &setting);

// Languages the page offers, English first: [{ code, name }], with names such as "English (en_US)".
QVariantList available();
}
