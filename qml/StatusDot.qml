import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

Item {
    id: dot
    required property string text
    required property string message
    required property string location
    required property bool available
    required property bool busy
    readonly property bool warning: !busy && message.startsWith("Warning · ")
    readonly property bool failed: !busy && message.startsWith("Error")
    readonly property string detail: message || (available ? qsTr("Ready") : qsTr("Disconnected"))
    readonly property color accent: busy || warning ? Kirigami.Theme.neutralTextColor
        : failed ? Kirigami.Theme.negativeTextColor
        : available ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.disabledTextColor

    implicitHeight: Kirigami.Units.iconSizes.smallMedium + Kirigami.Units.smallSpacing
    implicitWidth: Kirigami.Units.iconSizes.small + Kirigami.Units.smallSpacing
    readonly property string description: detail + (location ? "\n" + location : "")
    Accessible.role: Accessible.StaticText
    Accessible.name: text
    Accessible.description: description

    HoverHandler { id: hover }
    Rectangle {
        id: light
        objectName: "statusLight"
        anchors.centerIn: parent
        width: Math.round(Kirigami.Units.iconSizes.small * 0.75)
        height: width
        radius: width / 2
        color: dot.accent
        border.width: hover.hovered ? 1 : 0
        border.color: Kirigami.Theme.textColor
        // Blink while waiting for the computer or server, unless the desktop turns animations off.
        opacity: 1
        SequentialAnimation on opacity {
            id: blink
            running: dot.busy && dot.visible && Kirigami.Units.longDuration > 0
            loops: Animation.Infinite
            NumberAnimation { to: 0.2; duration: 500; easing.type: Easing.InOutSine }
            NumberAnimation { to: 1; duration: 500; easing.type: Easing.InOutSine }
            onRunningChanged: if (!running) light.opacity = 1
        }
    }

    Controls.ToolTip {
        objectName: "statusTooltip"
        visible: hover.hovered
        delay: Kirigami.Units.toolTipDelay
        timeout: -1
        width: Math.min(implicitWidth, 420)
        contentItem: Controls.Label {
            text: dot.text + "\n" + dot.detail
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            color: palette.toolTipText
        }
    }
}
