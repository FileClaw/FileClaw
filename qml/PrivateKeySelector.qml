pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls

Controls.ComboBox {
    id: selector

    required property var files
    required property url selectedFile
    property bool compact: false
    signal selected(url file)

    // A site or recent connection may point to a key outside Preferences.
    readonly property string currentPath: pathFor(selectedFile)
    function pathFor(file) {
        const path = file.toString().replace(/^file:\/\//, "");
        try { return decodeURIComponent(path); }
        catch (_) { return path; }
    }

    model: {
        const choices = files.map(file => ({file, path: pathFor(file)}));
        if (currentPath && !choices.some(item => item.path === currentPath))
            choices.push({file: selectedFile, path: currentPath});
        return choices;
    }
    textRole: "path"
    valueRole: "file"
    currentIndex: model.findIndex(item => item.path === currentPath)
    displayText: !currentPath ? qsTr("Select a private key")
                             : compact ? currentPath.split("/").pop() : currentPath
    wheelEnabled: false
    Accessible.onPressAction: popup.open()
    Controls.ToolTip.visible: hovered && !popup.visible && currentPath.length > 0
    Controls.ToolTip.text: currentPath
    FontMetrics { id: metrics; font: selector.font }
    readonly property real listWidth: model.reduce((w, item) => Math.max(w, metrics.advanceWidth(item.path) + 48), 0)
    popup.width: Math.max(selector.width, Math.min(selector.listWidth, selector.Window.width - 32))
    onActivated: index => selected(model[index].file)
}
