#pragma once

// Colors the message log's errors and warnings. The text stays plain, so
// copying and searching see exactly what was logged.

#include <QtCore/QRegularExpression>
#include <QtGui/QColor>
#include <QtGui/QSyntaxHighlighter>
#include <QtGui/QTextDocument>
#include <QtQuick/QQuickTextDocument>

namespace fileclaw {

class LogColors : public QSyntaxHighlighter {
public:
    using QSyntaxHighlighter::QSyntaxHighlighter;

    QColor error;
    QColor warning;

protected:
    void highlightBlock(const QString& text) override
    {
        // As in MessageLog.qml.
        static const QRegularExpression labels(QStringLiteral("^(?:\\[[0-9:]+\\] )?(Error|Warning):"));
        const auto match = labels.match(text);
        if (match.hasMatch()) {
            setFormat(0, int(text.size()), match.capturedView(1) == QLatin1String("Error") ? error : warning);
        }
    }
};

// Safe to call again when the theme changes. The colors go with the document.
inline void
color_log(QObject* object, const QColor& error, const QColor& warning)
{
    auto* quick = qobject_cast<QQuickTextDocument*>(object);
    auto* document = quick ? quick->textDocument() : nullptr;
    if (!document) {
        return;
    }
    // A log that grows for days must not remember how to undo it.
    document->setUndoRedoEnabled(false);
    LogColors* colors = nullptr;
    for (auto* child : document->children()) {
        if ((colors = dynamic_cast<LogColors*>(child))) {
            break;
        }
    }
    if (!colors) {
        colors = new LogColors(document);
    }
    if (colors->error != error || colors->warning != warning) {
        colors->error = error;
        colors->warning = warning;
        colors->rehighlight();
    }
}

}
