import QtQuick

QtObject {
    required property var appWindow
    required property var pane
    required property var owner

    function queueFinished() {
        if (appWindow.exiting || owner.queueSaving || owner.transfersRunning || pane.waiting) return;
        switch (pane.completionAction) {
        case 1:
            if (!appWindow.active) appWindow.desktopServices.notifyCompletion(qsTr("Transfer queue finished"));
            break;
        case 2:
            appWindow.alert(0);
            break;
        case 3:
        case 6:
            if (pane.completionAction === 6) pane.completionAction = 0;
            appWindow.quit(true);
            break;
        case 4:
            if (!appWindow.desktopServices.runQueueCommand(pane.completionCommand))
                appWindow.logError(qsTr("Could not start the queue completion command."));
            break;
        case 5:
            appWindow.desktopServices.playCompletionSound();
            break;
        }
    }
}
