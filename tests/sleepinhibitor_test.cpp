// Opt-in check against the desktop's real power management:
//   cmake --build build --target sleepinhibitor_test && build/sleepinhibitor_test
// On Plasma it reads PowerDevil's inhibition list, which shows an inhibition about five
// seconds after it is taken; elsewhere it only checks that one was held.
#include <QCoreApplication>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusReply>
#include <QElapsedTimer>
#include <QApplication>
#include <QDBusArgument>
#include <functional>
#include <optional>

#include "../cpp/desktopsession.h"

static int failures = 0;
static void check(bool ok, const char *what)
{
    std::printf("%s: %s\n", ok ? "PASS" : "FAIL", what);
    if (!ok) ++failures;
}

static bool waitFor(const std::function<bool()> &condition)
{
    QElapsedTimer timer;
    timer.start();
    while (!condition() && timer.elapsed() < 10000) QCoreApplication::processEvents(QEventLoop::AllEvents, 50);
    return condition();
}

// Whether Plasma lists an inhibition with this reason, or nullopt if it cannot be asked.
static std::optional<bool> plasmaLists(const QString &reason)
{
    auto message = QDBusMessage::createMethodCall(QStringLiteral("org.kde.Solid.PowerManagement"),
        QStringLiteral("/org/kde/Solid/PowerManagement/PolicyAgent"),
        QStringLiteral("org.kde.Solid.PowerManagement.PolicyAgent"), QStringLiteral("ListInhibitions"));
    const auto reply = QDBusConnection::sessionBus().call(message);
    if (reply.type() != QDBusMessage::ReplyMessage) return std::nullopt;
    // aas: each entry is [application, reason].
    const auto entries = qdbus_cast<QList<QStringList>>(reply.arguments().value(0));
    for (const auto &entry : entries) {
        if (entry.value(1) == reason) return true;
    }
    return false;
}

int main(int argc, char **argv)
{
    QApplication app(argc, argv);
    QCoreApplication::setApplicationName(QStringLiteral("FileClaw test"));
    const auto reason = QStringLiteral("FileClaw inhibitor test %1").arg(QCoreApplication::applicationPid());
    SleepInhibitor inhibitor;
    inhibitor.setReason(reason);

    inhibitor.setActive(true);
    check(waitFor([&] { return inhibitor.held(); }), "inhibition registered");
    if (const auto listed = plasmaLists(reason)) {
        check(waitFor([&] { return plasmaLists(reason).value_or(false); }), "Plasma lists the inhibition");
    }

    inhibitor.setActive(false);
    check(waitFor([&] { return !inhibitor.held(); }), "inhibition released");
    if (plasmaLists(reason)) {
        check(waitFor([&] { return !plasmaLists(reason).value_or(true); }), "Plasma no longer lists it");
    }

    // Short work never takes an inhibition.
    inhibitor.setActive(true);
    QElapsedTimer brief;
    brief.start();
    while (brief.elapsed() < 1500) QCoreApplication::processEvents(QEventLoop::AllEvents, 50);
    inhibitor.setActive(false);
    waitFor([] { return false; });
    check(!inhibitor.held(), "work under two seconds is not inhibited");

    // Work that stops just after the inhibition is taken still ends released.
    inhibitor.setActive(true);
    check(waitFor([&] { return inhibitor.held(); }), "inhibition registered again");
    inhibitor.setActive(false);
    waitFor([] { return false; });
    check(!inhibitor.held(), "released right after it was taken");
    if (plasmaLists(reason)) check(!plasmaLists(reason).value_or(true), "Plasma has nothing left after a short hold");

    // Toggling faster than the desktop answers must still end released.
    inhibitor.setActive(true);
    inhibitor.setActive(false);
    inhibitor.setActive(true);
    inhibitor.setActive(false);
    waitFor([] { return false; });
    check(!inhibitor.held(), "quick toggles end released");
    if (plasmaLists(reason)) check(!plasmaLists(reason).value_or(true), "Plasma has nothing left after quick toggles");
    return failures ? 1 : 0;
}
