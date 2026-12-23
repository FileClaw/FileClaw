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
    // KDE's details views put 24 px icons beside 11 pt text. Scale that by the row font's
    // height, so icons keep that proportion at every zoom step and font size.
    readonly property int fileIconSize: Math.round(24 * rowMetrics.height / referenceMetrics.height)
    // Sizes from 19 to 23 px would load the 22 px toolbar icons, which many themes draw as
    // monochrome outlines, so those load the 24 px icon and draw it slightly smaller.
    readonly property int fileIconSourceSize: fileIconSize > 18 && fileIconSize < 24 ? 24 : fileIconSize
    readonly property FontMetrics rowMetrics: FontMetrics { font: zoom.rowFont }
    readonly property FontMetrics referenceMetrics: FontMetrics {
        font.family: Kirigami.Theme.defaultFont.family
        font.pointSize: 11
    }
    readonly property font rowFont: {
        const base = Kirigami.Theme.defaultFont;
        let scaled = Qt.font({family: base.family, weight: base.weight, italic: base.italic});
        if (base.pointSize > 0) scaled.pointSize = base.pointSize * factor;
        else scaled.pixelSize = Math.round(base.pixelSize * factor);
        return scaled;
    }

    // As in KDE's details views: the taller of icon and text line, with 2 px above and
    // below. Compact rows pad only the text, so a taller icon fills the row. Rows are
    // rounded to whole device pixels so they keep an even pitch on scaled screens.
    function rowHeight(compact, pixelRatio) {
        const ratio = pixelRatio || 1;
        const text = rowMetrics.height;
        const height = compact ? Math.max(fileIconSize, text + 4) : Math.max(fileIconSize, text) + 4;
        return Math.round(height * ratio) / ratio;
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
