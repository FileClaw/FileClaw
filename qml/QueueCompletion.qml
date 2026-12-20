import QtQuick

QtObject {
    required property var appWindow
    required property var pane
    required property var owner

    function queueFinished() {
        if (appWindow.exiting || owner.queueSaving || owner.transfersRunning || pane.waiting) return;
        const message = qsTr("Transfer queue finished");
        switch (pane.completionAction) {
        case 1:
            appWindow.showPassiveNotification(message);
            if (!appWindow.active) appWindow.desktopServices.notifyCompletion(message);
            break;
        case 2:
            appWindow.alert(0);
            break;
        case 3:
        case 6:
            if (pane.completionAction === 6) pane.completionAction = 0;
            appWindow.quit();
            break;
        case 4:
            if (!appWindow.desktopServices.runQueueCommand(pane.completionCommand))
                appWindow.showPassiveNotification(qsTr("Could not start the queue completion command."));
            break;
        case 5:
            appWindow.desktopServices.playCompletionSound();
            break;
        }
    }
}
