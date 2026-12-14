import QtQuick
import org.kde.kirigami as Kirigami

WheelHandler {
    id: zoom
    required property Flickable view
    parent: view
    acceptedModifiers: Qt.ControlModifier
    acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad

    property int level: 0
    readonly property real factor: 1 + level / 10
    readonly property int iconSize: Math.round(Kirigami.Units.iconSizes.small * factor)
    readonly property font rowFont: {
        const base = Kirigami.Theme.defaultFont;
        let scaled = Qt.font({family: base.family, weight: base.weight, italic: base.italic});
        if (base.pointSize > 0) scaled.pointSize = base.pointSize * factor;
        else scaled.pixelSize = Math.round(base.pixelSize * factor);
        return scaled;
    }

    function step(delta) {
        level = Math.max(-3, Math.min(10, level + delta));
    }

    property real remainder: 0
    onActiveChanged: if (!active) remainder = 0
    onWheel: event => {
        remainder += event.angleDelta.y || event.pixelDelta.y;
        const steps = Math.trunc(remainder / 120);
        remainder -= steps * 120;
        step(steps);
        event.accepted = true;
    }

    readonly property HoverHandler pointer: HoverHandler { parent: zoom.view }
}
