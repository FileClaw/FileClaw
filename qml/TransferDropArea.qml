pragma ComponentBehavior: Bound

import QtQuick
import org.kde.kirigami as Kirigami

// A viewport shared by file lists and directory trees. Only the drop queues work.
DropArea {
    id: area
    objectName: "transferDropArea"
    required property var receiver
    // Lists override this hit test to include ".." and the open directory.
    property var targetAt: (x, y) => {
        const view = area.parent;
        if (receiver.remote) {
            const item = view.itemAt(x + view.contentX, y + view.contentY);
            return item ? { key: "tree:" + item.modelData.nodeId, item } : null;
        }
        const pos = view.cellAtPosition(x + view.contentX, y + view.contentY, true);
        if (pos.y < 0) return null;
        const item = view.itemAtCell(pos);
        const key = view.model.pathForIndex(view.index(pos.y, 0));
        return item && key ? { key, item } : null;
    }
    anchors.fill: parent
    z: 100
    enabled: receiver.dragEnabled && receiver.canTransfer
    property string key: ""
    property string path: ""
    property Item rowItem: null
    readonly property bool showing: enabled && containsDrag && path.length > 0
    function allowed(event) {
        return enabled && (event.supportedActions & Qt.CopyAction)
            && (event.source ? event.source.remote === !receiver.remote && event.source.dragIds?.length
                             : receiver.remote && event.hasUrls);
    }
    function track(x, y) {
        const hit = targetAt(x, y);
        key = hit?.key ?? "";
        rowItem = hit?.item ?? null;
        path = hit && receiver.dropPath ? receiver.dropPath(key) : "";
    }
    onEntered: event => {
        if (!allowed(event)) {
            event.accepted = false;
            return;
        }
        track(event.x, event.y);
        event.accept(Qt.CopyAction);
    }
    onPositionChanged: event => track(event.x, event.y)
    Connections {
        target: area.parent
        function onContentYChanged() {
            if (area.containsDrag) area.track(area.drag.x, area.drag.y);
        }
    }
    onDropped: drop => {
        drop.accepted = false;
        if (!allowed(drop) || !path) return;
        // A refresh or tree expansion can replace a row under a stationary pointer.
        const hit = targetAt(drop.x, drop.y);
        if (!hit || hit.key !== key || receiver.dropPath(key) !== path) return;
        if (drop.source) {
            receiver.droppedEntries(drop.source.dragIds, receiver.remote ? "local" : "remote", key);
        } else {
            // Prefer the source's original URI list. A portal URL may expire before dispatch.
            const raw = drop.getDataAsString("text/uri-list");
            const urls = raw ? raw.split(/\r?\n/).filter(url => url && !url.startsWith("#"))
                             : Array.from(drop.urls, url => url.toString());
            const paths = [];
            for (const text of urls) {
                if (!text.startsWith("file:///") || /[?#]/.test(text)) {
                    receiver.dropFailed(qsTr("Drop local files or folders only."));
                    return;
                }
                try { paths.push(decodeURIComponent(text.slice(7))); }
                catch (_) { receiver.dropFailed(qsTr("Unsupported local filename.")); return; }
            }
            if (!paths.length) {
                receiver.dropFailed(qsTr("Could not read the dropped paths."));
                return;
            }
            receiver.droppedEntries(paths, "external", key);
        }
        drop.accept(Qt.CopyAction);
    }

    Rectangle {
        visible: area.showing
        width: area.width
        y: area.rowItem ? area.rowItem.y - area.parent.contentY : 0
        height: area.rowItem ? area.rowItem.height : area.height
        color: area.rowItem ? Qt.alpha(Kirigami.Theme.highlightColor, 0.22) : "transparent"
        border.width: 2
        border.color: Kirigami.Theme.focusColor
    }
}
