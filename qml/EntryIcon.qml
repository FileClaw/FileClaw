import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The icon beside a file or folder's name, sized for the rows of the zoomed list.
Item {
    id: entry
    required property ListZoom zoom
    property bool folder: false
    property bool link: false
    property string name: ""
    // name => the desktop theme's icon name for that file type; null for a generic file icon.
    property var iconForFile: null

    // A narrow column must not squeeze the icon out of shape.
    Layout.minimumWidth: zoom.fileIconSize
    Layout.preferredWidth: zoom.fileIconSize
    Layout.preferredHeight: zoom.fileIconSize
    Kirigami.Icon {
        anchors.centerIn: parent
        width: entry.zoom.fileIconSourceSize
        height: width
        scale: entry.zoom.fileIconSize / entry.zoom.fileIconSourceSize
        // Ask the theme for the exact size. Rounding 24 down to 22
        // picks a toolbar-sized icon, which some themes draw as a monochrome outline.
        roundToIconSize: false
        source: entry.folder ? "folder" : entry.iconForFile ? entry.iconForFile(entry.name) : "text-x-generic"
        // The theme's link emblem in the bottom-left corner, sized as
        // KIconLoader sizes overlays: a third of the icon, at least 8 px.
        Kirigami.Icon {
            visible: entry.link
            anchors.left: parent.left
            anchors.bottom: parent.bottom
            width: Math.max(8, Math.round(parent.width / 3))
            height: width
            roundToIconSize: false
            source: "emblem-symbolic-link"
        }
    }
}
