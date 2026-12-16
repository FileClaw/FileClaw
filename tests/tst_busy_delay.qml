import QtQuick
import QtTest
import "../qml"

Item {
    BusyDelay { id: delay; busy: false }
    SignalSpy { id: shownChanges; target: delay; signalName: "shownChanged" }

    TestCase {
        name: "BusyDelay"

        function init() {
            delay.immediate = false;
            delay.busy = false;
            shownChanges.clear();
        }

        // A refresh that ends before the delay never shows as busy, so nothing bound to the
        // shown state, such as the toolbar, flashes.
        function test_shortWorkIsNotShown() {
            for (let i = 0; i < 5; ++i) {
                delay.busy = true;
                verify(!delay.shown);
                wait(delay.interval / 3);
                delay.busy = false;
            }
            wait(delay.interval * 2);
            compare(shownChanges.count, 0);
        }

        function test_longWorkIsShownUntilItEnds() {
            delay.busy = true;
            verify(!delay.shown);
            tryCompare(delay, "shown", true, delay.interval * 10);
            delay.busy = false;
            verify(!delay.shown);
            delay.busy = true;
            verify(!delay.shown, "each new piece of work waits again");
            delay.busy = false;
        }

        function test_immediateWork() {
            delay.immediate = true;
            delay.busy = true;
            verify(delay.shown);
            // Connecting ends with the first listing; it stays shown through it.
            delay.immediate = false;
            verify(delay.shown);
            wait(delay.interval / 3);
            verify(delay.shown);
            delay.busy = false;
            verify(!delay.shown);
            compare(shownChanges.count, 2);
        }
    }
}
