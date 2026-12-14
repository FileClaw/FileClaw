pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls

Controls.Menu {
    id: menu
    popupType: Controls.Popup.Item
    modal: true
    dim: false
    closePolicy: Controls.Popup.CloseOnPressOutside | Controls.Popup.CloseOnEscape
    Connections {
        target: menu.parent ? menu.parent.Window.window : null
        function onActiveChanged() {
            if (menu.visible && !target.active) menu.dismiss();
        }
    }
}
