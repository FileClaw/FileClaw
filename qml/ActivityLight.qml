import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

// A light in the status bar, as in FileZilla: dark in its own colour while nothing happens, and
// blinking brightly while `active`.
Item {
    id: lamp
    required property color accent
    required property bool active
    required property string text
    required property string details
    readonly property bool animated: Kirigami.Units.longDuration > 0

    implicitHeight: Kirigami.Units.iconSizes.smallMedium + Kirigami.Units.smallSpacing
    implicitWidth: Kirigami.Units.iconSizes.small + Kirigami.Units.smallSpacing
    Accessible.role: Accessible.StaticText
    Accessible.name: text
    Accessible.description: (active ? qsTr("Active") : qsTr("Idle")) + "\n" + details

    HoverHandler { id: hover }
    // The unlit lens: dark enough to look switched off, but still clearly its own colour.
    Rectangle {
        id: lens
        objectName: "lens"
        anchors.centerIn: parent
        width: Math.round(Kirigami.Units.iconSizes.small * 0.75)
        height: width
        radius: width / 2
        color: Qt.tint(Kirigami.Theme.backgroundColor, Qt.alpha(lamp.accent, 0.4))
        border.width: 1
        border.color: Qt.tint(Kirigami.Theme.backgroundColor, Qt.alpha(lamp.accent, 0.65))
    }
    Item {
        id: glow
        objectName: "glow"
        property real level: 0
        anchors.centerIn: parent
        width: lens.width
        height: width
        // Without animations the light stays on while active.
        opacity: lamp.animated ? level : lamp.active ? 1 : 0
        SequentialAnimation on level {
            running: lamp.active && lamp.visible && lamp.animated
            loops: Animation.Infinite
            // Work that ends at once still gives one whole blink instead of a flicker.
            alwaysRunToEnd: true
            NumberAnimation { to: 1; duration: 40 }
            PauseAnimation { duration: 130 }
            NumberAnimation { to: 0; duration: 80 }
            PauseAnimation { duration: 130 }
        }
        Rectangle {
            anchors.centerIn: parent
            width: parent.width + Kirigami.Units.smallSpacing * 1.5
            height: width
            radius: width / 2
            color: Qt.alpha(lamp.accent, 0.25)
        }
        Rectangle {
            anchors.fill: parent
            radius: width / 2
            color: Qt.hsva(lamp.accent.hsvHue, Math.max(lamp.accent.hsvSaturation, 0.8), 0.86, 1)
        }
    }

    Controls.ToolTip {
        objectName: "lightTooltip"
        visible: hover.hovered
        delay: Kirigami.Units.toolTipDelay
        timeout: -1
        width: Math.min(implicitWidth, 420)
        contentItem: Controls.Label {
            text: lamp.details
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            color: palette.toolTipText
        }
    }
}
