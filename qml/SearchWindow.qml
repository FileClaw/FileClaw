import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The window of an undocked search. It opens over the main window.
Controls.ApplicationWindow {
    id: window

    required property Window main
    // The search shown, or null for none. Its parent is `host`.
    required property SearchPane pane
    // The site it searches, for the title.
    property string site: ""
    property int normalWidth: 820
    property int normalHeight: 520
    readonly property alias host: host

    // The desktop places the window over its transient parent as it opens. Qt runs the shortcuts
    // of both in either one while they are tied, so release it once it is there.
    property bool placed: false
    transientParent: placed ? null : main
    onVisibleChanged: Qt.callLater(() => placed = visible)
    // Hiding the main window to the tray takes this one along.
    visible: !!pane && main.visible
    title: site ? qsTr("Search remote files – %1").arg(site) : qsTr("Search remote files")
    // As the main window's: the desktop's palette can differ from the theme.
    color: Kirigami.Theme.backgroundColor
    width: 820
    height: 520
    minimumWidth: 420
    minimumHeight: 280
    onWidthChanged: if (visibility === Window.Windowed) normalWidth = width
    onHeightChanged: if (visibility === Window.Windowed) normalHeight = height

    // Brings the window to the front, and over the main window when it has just opened. On
    // Wayland the desktop does the latter.
    function present() {
        if (!placed) {
            x = main.x + Math.round((main.width - width) / 2);
            y = main.y + Math.round((main.height - height) / 2);
        }
        raise();
        requestActivate();
    }
    onClosing: pane?.closeSearch()

    ColumnLayout {
        id: host
        anchors.fill: parent
        spacing: 0
    }

    Shortcut {
        sequences: ["F3", StandardKey.Find]
        enabled: window.visible
        onActivated: window.pane?.openSearch()
    }
    Shortcut {
        sequences: [StandardKey.Close]
        enabled: window.visible
        onActivated: window.close()
    }
    ZoomShortcuts { views: window.pane ? [window.pane.listZoom] : [] }
}
