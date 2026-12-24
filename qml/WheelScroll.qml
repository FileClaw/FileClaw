import QtQuick
import org.kde.kirigami as Kirigami

// Scrolls a list as far per wheel notch as Dolphin does: the system's number of lines, each
// counted as twice the height of the default font, and never more than one page. Without it,
// a plain Flickable ignores the system's scroll speed.
Kirigami.WheelHandler {
    readonly property FontMetrics lineMetrics: FontMetrics { font: Kirigami.Theme.defaultFont }
    verticalStepSize: Math.min(Application.styleHints.wheelScrollLines * 2 * Math.round(lineMetrics.height),
                               target?.height ?? Infinity)
    // At its end, a list inside a scrolling page lets the page scroll on.
    blockTargetWheel: false
}
