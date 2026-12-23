import QtQuick
import QtTest
import "../qml"

TestCase {
    name: "WindowLifecycle"
    QtObject {
        id: tray
        property bool visible: false
        signal activated()
        signal quitRequested()
    }
    QtObject {
        id: app
        property bool visible: true
        property int visibility: Window.Windowed
        function showNormal() { visibility = Window.Windowed; }
        function showMaximized() { visibility = Window.Maximized; }
        property int closes: 0
        function close() { if (lifecycle.mayClose(false)) ++closes; }
        function hide() { visible = false; }
    }
    WindowLifecycle {
        id: lifecycle
        appWindow: app
        tray: tray
        trayEnabled: true
        maximized: false
        saving: true
    }
    QueueCompletion {
        id: completionActions
        property int quits: 0
        appWindow: ({exiting:false, quit:() => completionActions.quits++})
        pane: ({waiting:0, completionAction:6})
        owner: ({queueSaving:true, transfersRunning:false})
    }
    function test_oneTimeExitAfterDurableCompletion() {
        completionActions.queueFinished();
        compare(completionActions.quits, 0);
        completionActions.owner.queueSaving = false;
        completionActions.queueFinished();
        completionActions.queueFinished();
        compare(completionActions.quits, 1);
        compare(completionActions.pane.completionAction, 0);
    }
    function test_completionWaitsAndNewWorkInvalidatesIt() {
        let calls = 0;
        lifecycle.saving = true;
        lifecycle.scheduleCompletion(() => calls++);
        wait(10);
        compare(calls, 0);
        lifecycle.saving = false;
        lifecycle.completion = null;
        wait(10);
        compare(calls, 0);
        lifecycle.scheduleCompletion(() => calls++);
        tryCompare(lifecycle, "completion", null);
        compare(calls, 1);
    }
    function test_restoreWindow() {
        app.visibility = Window.Minimized;
        lifecycle.restoreWindow();
        compare(app.visibility, Window.Windowed);
        lifecycle.maximized = true;
        app.visibility = Window.Hidden;
        lifecycle.restoreWindow();
        compare(app.visibility, Window.Maximized);
        lifecycle.maximized = false;
        lifecycle.restoreWindow();
        compare(app.visibility, Window.Maximized);
    }
    function test_quitWaitsForDurableQueue() {
        lifecycle.saving = true;
        app.close();
        verify(!app.visible);
        app.visible = true;
        tray.quitRequested();
        compare(app.closes, 0);
        lifecycle.saving = false;
        tryCompare(app, "closes", 1);
    }
}
