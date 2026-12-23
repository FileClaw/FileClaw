import QtQuick

QtObject {
    id: lifecycle
    required property var appWindow
    required property var tray
    required property bool trayEnabled
    required property bool maximized
    required property bool saving
    property bool quitting: false
    property bool closeAfterSave: false

    // A user can submit work between queueFinished and the next event loop turn.
    property var completion: null
    function scheduleCompletion(action) {
        completion = action;
        Qt.callLater(lifecycle.finishIfIdle);
    }
    function finishIfIdle() {
        if (saving || !completion) return;
        const action = completion;
        completion = null;
        action();
    }
    function mayClose(exiting) {
        if (trayEnabled && tray.visible && !quitting && !exiting) {
            appWindow.hide();
            return false;
        }
        if (saving) {
            closeAfterSave = true;
            return false;
        }
        quitting = false;
        return true;
    }
    onSavingChanged: {
        if (saving) return;
        if (completion) Qt.callLater(lifecycle.finishIfIdle);
        if (!closeAfterSave) return;
        closeAfterSave = false;
        Qt.callLater(appWindow.close);
    }
    function quit() {
        quitting = true;
        if (!appWindow.visible) showWindow();
        appWindow.close();
    }
    function restoreWindow() {
        if (appWindow.visibility === Window.Hidden || appWindow.visibility === Window.Minimized)
            maximized ? appWindow.showMaximized() : appWindow.showNormal();
    }
    function showWindow() {
        restoreWindow();
        appWindow.raise();
        appWindow.requestActivate();
    }
    property Binding trayBinding: Binding {
        target: lifecycle.tray
        property: "visible"
        value: lifecycle.trayEnabled
    }
    property Connections trayEvents: Connections {
        target: lifecycle.tray
        function onActivated() {
            if (lifecycle.appWindow.visible && lifecycle.appWindow.active) lifecycle.appWindow.close();
            else lifecycle.showWindow();
        }
        function onQuitRequested() { lifecycle.quit(); }
    }
}
