pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Templates as T
import org.kde.kirigami as Kirigami

// A pane's current directory: an editable path with the recent directories, or a breadcrumb view
// that turns into the editable path on a click or edit().
FocusScope {
    id: bar

    // Completes typed paths: complete_path(request, text) answers with pathCompleted().
    required property var browser
    required property string path
    required property var history
    property bool busy: false
    property bool readOnly: false
    property bool breadcrumbs: false
    property string name

    readonly property alias field: field
    // The breadcrumb view is out of the way while its path is edited.
    property bool editing: false
    readonly property bool fieldShown: !breadcrumbs || editing
    // Typed or completed text that was not opened yet. A refresh ending must not discard it.
    property bool edited: false

    signal navigate(string path)
    signal copyPath()
    signal breadcrumbsToggled(bool shown)
    // The breadcrumb view is back after Return or Escape: move on to the file list.
    signal leave()

    // Shows the editable path with everything selected.
    function edit() {
        if (!fieldShown) restore();
        editing = true;
        field.forceActiveFocus(Qt.ShortcutFocusReason);
        field.selectAll();
    }

    function restore() {
        forget();
        edited = false;
        field.text = path;
    }

    function finish() {
        if (!breadcrumbs) return;
        editing = false;
        leave();
    }

    // Keys must not go to a hidden field, for instance when a closing menu gives its focus back.
    function settle() {
        if (!fieldShown && field.activeFocus) leave();
    }

    function open(target) {
        forget();
        edited = false;
        navigate(target);
        finish();
    }

    onPathChanged: {
        restore();
        if (!field.activeFocus) editing = false;
    }
    onBrowserChanged: {
        restore();
        editing = false;
    }
    // A folder that could not be opened leaves the current path in the field.
    onBusyChanged: if (!busy && !edited) restore()
    onBreadcrumbsChanged: editing = false
    onFieldShownChanged: Qt.callLater(settle)
    Component.onCompleted: restore()

    // Tab completion. `request` numbers the lookups and `pending` is the one still wanted, so a
    // reply that arrives after the text or tab changed is ignored.
    property int request: 0
    property int pending: 0
    // Several matches that share no more text: Tab and Shift+Tab step through them.
    property var candidates: []
    property int candidate: -1
    property bool completing: false

    function forget() {
        pending = 0;
        candidates = [];
        candidate = -1;
    }

    function complete(text) {
        completing = true;
        field.text = text;
        field.cursorPosition = field.length;
        completing = false;
        edited = true;
    }

    function step(by) {
        candidate = (candidate + by + candidates.length) % candidates.length;
        complete(candidates[candidate]);
    }

    // Tab in the field. Returns false when it should move the focus as usual.
    function tab(repeated) {
        if (candidates.length) {
            step(1);
            return true;
        }
        // Tab again while the server is slow must not leave the field; Shift+Tab does.
        if (pending) return true;
        if (repeated || field.readOnly || !field.text || field.text === path) return false;
        pending = ++request;
        browser.complete_path(pending, field.text);
        return true;
    }

    Connections {
        target: bar.browser
        ignoreUnknownSignals: true
        function onPathCompleted(request, common, matches) {
            if (!bar.pending || request !== bar.pending) return;
            bar.pending = 0;
            if (!field.activeFocus || field.readOnly) return;
            const text = field.text;
            if (!matches.length) {
                const next = field.nextItemInFocusChain(true);
                if (next) next.forceActiveFocus(Qt.TabFocusReason);
            } else if (matches.length === 1) {
                bar.complete(matches[0] + "/");
            } else if (common !== text && common.length >= text.length) {
                bar.complete(common);
            } else {
                bar.candidates = Array.from(matches);
                // A folder that is itself the start of others is already in the field.
                bar.candidate = matches[0] === text ? 0 : -1;
                bar.step(1);
            }
        }
    }

    implicitWidth: field.implicitWidth
    implicitHeight: field.implicitHeight

    Controls.TextField {
        id: field
        objectName: "pathField"
        anchors.fill: parent
        focus: true
        visible: bar.fieldShown
        readOnly: bar.readOnly
        rightPadding: recent.width
        Accessible.name: bar.name

        onTextChanged: if (!bar.completing) bar.forget()
        onTextEdited: bar.edited = true
        onAccepted: bar.open(text)
        onActiveFocusChanged: {
            if (activeFocus) {
                Qt.callLater(bar.settle);
                return;
            }
            bar.forget();
            // A menu or another window takes the focus only for a while.
            if (text === bar.path && focusReason !== Qt.PopupFocusReason && focusReason !== Qt.ActiveWindowFocusReason)
                bar.editing = false;
        }
        Keys.onTabPressed: event => {
            event.accepted = !(event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier))
                && bar.tab(event.isAutoRepeat);
        }
        Keys.onBacktabPressed: event => {
            event.accepted = bar.candidates.length > 0;
            if (event.accepted) bar.step(-1);
        }
        Keys.onEscapePressed: {
            bar.restore();
            bar.finish();
        }
        Keys.onMenuPressed: bar.showMenu(field.cursorRectangle.x, field.height)

        // This menu takes the place of the style's own, which cannot be extended.
        Controls.ContextMenu.menu: null
    }

    Rectangle {
        id: crumbs
        objectName: "breadcrumbs"
        anchors.fill: parent
        visible: !bar.fieldShown
        Kirigami.Theme.colorSet: Kirigami.Theme.View
        Kirigami.Theme.inherit: false
        color: Kirigami.Theme.backgroundColor
        radius: Kirigami.Units.cornerRadius
        border.color: Qt.alpha(Kirigami.Theme.textColor, 0.2)
        Accessible.role: Accessible.Grouping
        Accessible.name: bar.name

        // Every folder from the root down, with the path that opens it.
        readonly property var folders: {
            const names = bar.path.split("/").filter(name => name.length > 0);
            const root = bar.path.startsWith("/") ? "/" : "";
            const rows = root ? [{ name: root, path: root }] : [];
            names.forEach((name, index) => rows.push({ name: name, path: root + names.slice(0, index + 1).join("/") }));
            return rows;
        }
        readonly property real sidePadding: Kirigami.Units.smallSpacing
        readonly property real separatorWidth: Math.ceil(metrics.advanceWidth("›"))
        readonly property real available: width - recent.width - 2 * Kirigami.Units.smallSpacing
        function crumbWidth(name) {
            return Math.ceil(metrics.advanceWidth(name)) + 2 * sidePadding;
        }
        // The first folder that fits with all those after it. The ones before it are in the "…" menu.
        readonly property int first: {
            // `font` is read here because advanceWidth() alone does not follow it.
            metrics.font;
            let used = 0;
            for (let i = folders.length - 1; i >= 0; --i) {
                used += crumbWidth(folders[i].name) + (i < folders.length - 1 ? separatorWidth : 0);
                const more = i > 0 ? crumbWidth("…") + separatorWidth : 0;
                if (used + more > available) return Math.min(i + 1, folders.length - 1);
            }
            return 0;
        }

        FontMetrics { id: metrics; font: field.font }

        // Behind the folders: a click on the empty part edits the path.
        MouseArea {
            anchors.fill: parent
            cursorShape: Qt.IBeamCursor
            onClicked: bar.edit()
        }

        component Crumb: T.AbstractButton {
            id: crumb
            height: crumbs.height
            leftPadding: crumbs.sidePadding
            rightPadding: crumbs.sidePadding
            topPadding: 0
            bottomPadding: 0
            font: field.font
            focusPolicy: Qt.TabFocus
            hoverEnabled: true
            Keys.onReturnPressed: click()
            Keys.onEnterPressed: click()
            contentItem: Text {
                text: crumb.text
                textFormat: Text.PlainText
                font: crumb.font
                color: Kirigami.Theme.textColor
                elide: Text.ElideMiddle
                verticalAlignment: Text.AlignVCenter
            }
            background: Item {
                Rectangle {
                    anchors.fill: parent
                    anchors.margins: 3
                    radius: Kirigami.Units.cornerRadius
                    visible: crumb.hovered || crumb.visualFocus || crumb.down
                    color: Qt.alpha(Kirigami.Theme.highlightColor, crumb.down ? 0.4 : 0.2)
                    border.width: crumb.visualFocus ? 1 : 0
                    border.color: Kirigami.Theme.focusColor
                }
            }
        }
        component Separator: Text {
            height: crumbs.height
            width: crumbs.separatorWidth
            text: "›"
            font: field.font
            color: Kirigami.Theme.disabledTextColor
            verticalAlignment: Text.AlignVCenter
            Accessible.ignored: true
        }

        Row {
            x: Kirigami.Units.smallSpacing
            Crumb {
                id: more
                objectName: "moreCrumbs"
                visible: crumbs.first > 0
                width: crumbs.crumbWidth(text)
                text: "…"
                Accessible.name: qsTr("Parent directories")
                onClicked: parents.popup(more, 0, more.height)
                Controls.Menu {
                    id: parents
                    Instantiator {
                        // The nearest parent comes first.
                        model: crumbs.folders.slice(0, crumbs.first).reverse()
                        onObjectAdded: (index, object) => parents.insertItem(index, object)
                        onObjectRemoved: (index, object) => parents.removeItem(object)
                        delegate: Controls.MenuItem {
                            required property var modelData
                            text: modelData.name.replace(/&/g, "&&")
                            onTriggered: bar.navigate(modelData.path)
                        }
                    }
                }
            }
            Repeater {
                model: crumbs.folders.slice(crumbs.first)
                Row {
                    id: part
                    required property var modelData
                    required property int index
                    Separator { visible: part.index > 0 || crumbs.first > 0 }
                    Crumb {
                        objectName: "crumb"
                        // Only a last folder too long for the whole bar is shortened.
                        width: Math.min(crumbs.crumbWidth(part.modelData.name),
                                        Math.max(0, crumbs.available - (crumbs.first > 0 ? more.width + crumbs.separatorWidth : 0)))
                        text: part.modelData.name
                        Accessible.name: qsTr("Open %1").arg(part.modelData.path)
                        onClicked: bar.navigate(part.modelData.path)
                    }
                }
            }
        }
    }

    MouseArea {
        anchors.fill: parent
        anchors.rightMargin: recent.width
        acceptedButtons: Qt.RightButton
        onPressed: mouse => bar.showMenu(mouse.x, mouse.y)
    }

    function showMenu(x, y) {
        if (fieldShown) {
            field.forceActiveFocus(Qt.MouseFocusReason);
            // The selection has to outlast the menu for Cut and Copy.
            field.persistentSelection = true;
        }
        menu.popup(bar, x, y);
    }

    Controls.Menu {
        id: menu
        objectName: "pathMenu"
        onClosed: field.persistentSelection = false
        Controls.MenuItem {
            objectName: "copyPath"
            text: qsTr("Copy current path")
            icon.name: "edit-copy-path"
            enabled: bar.path.length > 0
            onTriggered: bar.copyPath()
        }
        Controls.MenuSeparator {}
        Controls.MenuItem {
            text: qsTr("Cut")
            icon.name: "edit-cut"
            enabled: bar.fieldShown && !field.readOnly && field.selectedText.length > 0
            onTriggered: { field.cut(); bar.edited = true; }
        }
        Controls.MenuItem {
            text: qsTr("Copy")
            icon.name: "edit-copy"
            enabled: bar.fieldShown && field.selectedText.length > 0
            onTriggered: field.copy()
        }
        Controls.MenuItem {
            text: qsTr("Paste")
            icon.name: "edit-paste"
            enabled: bar.fieldShown && field.canPaste
            onTriggered: { field.paste(); bar.edited = true; }
        }
        Controls.MenuItem {
            text: qsTr("Select all")
            icon.name: "edit-select-all"
            enabled: bar.fieldShown && field.length > 0
            onTriggered: field.selectAll()
        }
        Controls.MenuSeparator {}
        Controls.MenuItem {
            objectName: "showBreadcrumbs"
            text: qsTr("Show paths as breadcrumbs")
            checkable: true
            checked: bar.breadcrumbs
            onTriggered: bar.breadcrumbsToggled(!bar.breadcrumbs)
        }
    }

    Controls.ToolButton {
        id: recent
        objectName: "recentDirectories"
        anchors.right: parent.right
        height: parent.height
        width: height
        icon.name: "arrow-down"
        Accessible.name: qsTr("Recent directories")
        onClicked: if (!bar.readOnly) paths.popup(recent, 0, height)
        Controls.Menu {
            id: paths
            Instantiator {
                model: bar.history
                onObjectAdded: (index, object) => paths.insertItem(index, object)
                onObjectRemoved: (index, object) => paths.removeItem(object)
                delegate: Controls.MenuItem {
                    required property string modelData
                    text: modelData
                    onTriggered: if (!bar.readOnly) bar.open(modelData)
                }
            }
        }
    }
}
