import QtQuick

// A busy state as the window shows it. A short directory read, such as a refresh, ends before
// `interval`, so the toolbar and status line don't flash disabled and back on every refresh.
// `shown` is only for what the window looks like: anything that must not run while the bridge
// works still checks the bridge's own busy state.
Timer {
    id: delay
    required property bool busy
    // Show the busy state at once, for work the user waits on, such as connecting.
    property bool immediate: false
    readonly property bool shown: busy && (immediate || elapsed)
    // Set only by the timer, so `shown` never turns true for a moment before the timer starts.
    property bool elapsed: false

    interval: 180
    running: busy && !immediate
    onBusyChanged: elapsed = false
    // Work that was shown at once stays shown until it ends, such as the first listing
    // after connecting.
    onImmediateChanged: if (busy && !immediate) elapsed = true
    onTriggered: elapsed = busy
}
