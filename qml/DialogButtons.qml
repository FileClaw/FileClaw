import QtQuick
import QtQuick.Controls as Controls

// Every dialog's buttons, in one order whatever the desktop's default: Cancel or No on
// the left, the action that goes ahead on the right. A habit formed in one dialog, such
// as deleting files, must never confirm something else in another. Use it as the footer
// of any dialog with standard buttons; tst_dialog_buttons.qml checks that they all do.
//
// Enter presses the button that has focus, as Space does, so a dialog that focuses its
// action when it opens can be confirmed with Enter, as the file list's Delete can.
Controls.DialogButtonBox {
    buttonLayout: Controls.DialogButtonBox.GnomeLayout
    visible: count > 0

    function pressFocused(event) {
        for (let i = 0; i < count; ++i) {
            const button = itemAt(i);
            if (button && button.activeFocus && button.enabled && button.visible) {
                button.clicked();
                event.accepted = true;
                return;
            }
        }
        event.accepted = false;
    }
    Keys.onReturnPressed: event => pressFocused(event)
    Keys.onEnterPressed: event => pressFocused(event)
}
