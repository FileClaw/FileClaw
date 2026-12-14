#pragma once

#include <QDateTime>
#include <functional>
#include <memory>
#include <QHash>
#include <QObject>
#include <QStringList>
#include <QTemporaryDir>
#include <QTimer>
#include <QVariantMap>

// View/Edit: chooses the program for a file as Settings → File editing describes, starts it,
// and watches downloaded copies so changes can be offered for upload.
//
// The settings map holds editorMode (0 no default editor, 1 the system's text editor,
// 2 customEditor), customEditor (a command line), useAssociations (true: the program the
// desktop associates with the file type comes before the default editor) and associations
// (lines of "extension command arguments" that always come first).
class FileEditor : public QObject
{
    Q_OBJECT
    Q_PROPERTY(QString textEditor READ textEditor CONSTANT)

public:
    explicit FileEditor(QObject *parent = nullptr);

    // The program and arguments for `path`, or an error. Pure apart from the desktop lookups,
    // which tests replace.
    struct Choice {
        enum Kind { None, Command, Desktop } kind = None;
        QStringList command;     // Command: program first.
        QString service;         // Desktop: a desktop entry id such as org.kde.kate.desktop.
        QString error;
    };
    Choice choose(const QString &path, const QVariantMap &settings) const;

    // A command line split as the settings pages describe, with %f replaced by `path` (or
    // `path` appended when there is no %f). Empty with `error` set when it cannot be used.
    static QStringList commandFor(const QString &commandLine, const QString &path, QString *error);
    // Parses the associations text; `error` names the first bad line.
    static QList<QPair<QString, QString>> associations(const QString &text, QString *error);

    // Desktop lookups, replaceable in tests.
    std::function<QString(const QString &mimeType)> preferredApplication;
    std::function<bool(const QString &program)> programExists;

    QString textEditor() const;

    Q_INVOKABLE QString newDirectory();
    // Opens `path`; returns an error to show, or an empty string. A desktop program that fails
    // to start later is reported through launchFailed.
    Q_INVOKABLE QString open(const QString &path, const QVariantMap &settings);
    // Checks a settings page: an empty string, or what is wrong.
    Q_INVOKABLE QString checkCommand(const QString &commandLine) const;
    Q_INVOKABLE QString checkAssociations(const QString &text) const;
    Q_INVOKABLE void watch(const QString &path);
    Q_INVOKABLE void unwatch(const QString &path);
    // Stops watching and deletes a downloaded copy and the folder made for it.
    Q_INVOKABLE void discard(const QString &path);

signals:
    void modified(const QString &path);
    void launchFailed(const QString &path, const QString &message);

private:
    struct Stamp {
        QDateTime modified;
        qint64 size = -1;
        bool operator==(const Stamp &other) const { return modified == other.modified && size == other.size; }
    };
    static Stamp stamp(const QString &path);
    void poll();

    // Made on the first View/Edit of a remote file, removed when the app quits.
    std::unique_ptr<QTemporaryDir> m_root;
    QHash<QString, Stamp> m_watched;
    QTimer m_poll;
};
