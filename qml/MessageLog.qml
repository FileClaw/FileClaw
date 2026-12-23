import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import FileClaw.Bridge

// The connection message log. The main window shows it above the file lists,
// next to the transfer queue or as a tab in the queue pane.
FocusScope {
    id: log
    property string text
    // What the messages belong to. Another one starts at its latest message.
    property var source: null
    // 0 all messages, 1 errors and warnings, 2 errors.
    property int level: 0
    readonly property var levelNames: [qsTr("All messages"), qsTr("Errors and warnings"), qsTr("Errors only")]
    property bool searching: false
    readonly property bool searchFocused: field.activeFocus
    readonly property real leastHeight: bar.visible ? 40 + bar.height : 40

    // New messages scroll into view only while the end of the log is in view.
    property bool following: true
    property bool updating: false
    readonly property Flickable flick: view.contentItem as Flickable
    // The lines in the text area.
    property var shown: []
    readonly property var matches: {
        const query = field.text;
        if (!searching || !query) return [];
        const pattern = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "gi");
        const all = shown.join("\n");
        const found = [];
        for (let match; (match = pattern.exec(all));) found.push([match.index, match.index + match[0].length]);
        return found;
    }

    implicitWidth: layout.implicitWidth
    implicitHeight: layout.implicitHeight

    onTextChanged: sync()
    onLevelChanged: {
        sync();
        jumpToLatest();
    }
    onVisibleChanged: sync()
    onSourceChanged: jumpToLatest()
    Component.onCompleted: {
        sync();
        jumpToLatest();
    }

    function atEnd() {
        return flick.contentY + flick.height >= flick.contentHeight - 8;
    }
    function toEnd() {
        if (following && flick) flick.contentY = Math.max(0, flick.contentHeight - flick.height);
    }
    // The text area keeps its cursor in view when the layout changes, so the cursor waits
    // at the end too, unless it holds a selection.
    function follow() {
        if (area.selectionStart === area.selectionEnd) area.cursorPosition = area.length;
        toEnd();
    }
    function jumpToLatest() {
        following = true;
        follow();
    }

    function passes(line) {
        // As in log_colors.h.
        const label = line.match(/^(?:\[[0-9:]+\] )?(Error|Warning):/)?.[1];
        return level === 0 || label === "Error" || (level === 1 && label === "Warning");
    }
    // Takes over only what changed, so reading and selecting go on undisturbed: the log
    // drops its oldest lines and gains new ones at the end.
    function sync() {
        if (!visible || !flick) return;
        const next = text ? text.split("\n").filter(passes) : [];
        let dropped = 0;
        while (dropped < shown.length && !shown.slice(dropped).every((line, index) => line === next[index])) ++dropped;
        const kept = shown.length - dropped;
        if (!dropped && kept === next.length) return;
        updating = true;
        const top = flick.contentY;
        if (!kept) {
            if (shown.length) following = true;
            area.deselect();
            area.text = next.join("\n");
        } else {
            const removed = shown.slice(0, dropped).reduce((sum, line) => sum + line.length + 1, 0);
            const height = area.positionToRectangle(removed).y - area.positionToRectangle(0).y;
            const start = Math.max(0, area.selectionStart - removed);
            const end = Math.max(0, area.selectionEnd - removed);
            if (removed) area.remove(0, removed);
            if (next.length > kept) area.insert(area.length, "\n" + next.slice(kept).join("\n"));
            // Text added at the end would otherwise join a selection that ends there.
            area.select(start, end);
            flick.contentY = Math.max(0, top - height);
        }
        shown = next;
        if (following) follow();
        updating = false;
    }

    function openSearch() {
        searching = true;
        field.forceActiveFocus();
        field.selectAll();
    }
    // Leaves nothing filtered out once the bar that says so is gone.
    function closeSearch() {
        const focused = bar.focused;
        searching = false;
        level = 0;
        field.clear();
        if (focused) area.forceActiveFocus();
    }
    function select(match) {
        area.select(match[0], match[1]);
        const place = area.positionToRectangle(match[0]);
        if (place.y < flick.contentY || place.y + place.height > flick.contentY + flick.height)
            flick.contentY = Math.max(0, Math.min(place.y - (flick.height - place.height) / 2, flick.contentHeight - flick.height));
    }
    // The match found so far stays while it still fits the text typed.
    function refine() {
        const match = matches.find(found => found[0] >= area.selectionStart) ?? matches[0];
        if (match) select(match);
        else area.deselect();
    }
    function find(step) {
        if (!matches.length) return;
        const start = area.selectionStart;
        const current = matches.findIndex(match => match[0] === start && match[1] === area.selectionEnd);
        // With no match selected, the first one from here on.
        let next = matches.findIndex(match => match[0] >= start);
        if (current >= 0) next = (current + step + matches.length) % matches.length;
        select(matches[Math.max(0, next)]);
    }

    function lineAt(position) {
        return shown[area.getText(0, position).split("\n").length - 1] ?? "";
    }
    function showMenu(position, x, y) {
        menu.line = lineAt(position);
        menu.popup(area, x, y);
    }

    DesktopServices { id: services }

    ColumnLayout {
        id: layout
        anchors.fill: parent
        spacing: 0

        Controls.ScrollView {
            id: view
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.minimumHeight: 0

            Controls.TextArea {
                id: area
                objectName: "logText"
                focus: true
                Accessible.name: qsTr("Connection messages")
                textFormat: TextEdit.PlainText
                placeholderText: log.level && log.text ? qsTr("No messages of this kind") : ""
                readOnly: true
                selectByMouse: true
                persistentSelection: true
                wrapMode: Text.Wrap

                readonly property color errorColor: Kirigami.Theme.negativeTextColor
                readonly property color warningColor: Kirigami.Theme.neutralTextColor
                function applyColors() { services.colorLog(textDocument, errorColor, warningColor); }
                onErrorColorChanged: applyColors()
                onWarningColorChanged: applyColors()
                Component.onCompleted: applyColors()

                Keys.onMenuPressed: log.showMenu(cursorPosition, cursorRectangle.x, cursorRectangle.y + cursorRectangle.height)
                // This menu takes the place of the style's own, which cannot be extended.
                Controls.ContextMenu.menu: null
                MouseArea {
                    anchors.fill: parent
                    acceptedButtons: Qt.RightButton
                    cursorShape: Qt.IBeamCursor
                    onPressed: mouse => {
                        area.forceActiveFocus();
                        log.showMenu(area.positionAt(mouse.x, mouse.y), mouse.x, mouse.y);
                    }
                }
            }

            // Only an arrow, so it covers as little of the messages as possible.
            Controls.AbstractButton {
                id: latest
                parent: view
                objectName: "jumpToLatest"
                z: 2
                visible: !log.following
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                anchors.rightMargin: view.Controls.ScrollBar.vertical.width + Kirigami.Units.smallSpacing
                anchors.bottomMargin: Kirigami.Units.smallSpacing
                width: Kirigami.Units.iconSizes.small + 2 * Kirigami.Units.smallSpacing
                height: width
                hoverEnabled: true
                focusPolicy: Qt.TabFocus
                text: qsTr("Jump to latest")
                Accessible.name: text
                Controls.ToolTip.text: text
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
                background: Rectangle {
                    radius: width / 2
                    color: Kirigami.Theme.backgroundColor
                    border.color: latest.hovered || latest.visualFocus ? Kirigami.Theme.highlightColor
                                                                       : Qt.alpha(Kirigami.Theme.textColor, 0.25)
                }
                contentItem: Item {
                    Kirigami.Icon {
                        anchors.centerIn: parent
                        width: Kirigami.Units.iconSizes.small
                        height: width
                        source: "go-down"
                    }
                }
                onClicked: {
                    log.jumpToLatest();
                    area.forceActiveFocus();
                }
            }
        }

        // Shown while searching, and while any messages are filtered out.
        GridLayout {
            id: bar
            objectName: "logBar"
            visible: log.searching || log.level > 0
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            columns: log.width < 480 ? 1 : 2
            columnSpacing: Kirigami.Units.smallSpacing
            rowSpacing: Kirigami.Units.smallSpacing
            readonly property bool focused: field.activeFocus || levels.activeFocus || previous.activeFocus
                || nextMatch.activeFocus || close.activeFocus

            component BarButton: Controls.ToolButton {
                display: Controls.AbstractButton.IconOnly
                Accessible.name: text
                Controls.ToolTip.text: text
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
            }

            RowLayout {
                spacing: Kirigami.Units.smallSpacing
                Controls.TextField {
                    id: field
                    objectName: "logSearchField"
                    Layout.fillWidth: true
                    Layout.minimumWidth: 60
                    Accessible.name: qsTr("Find in messages")
                    placeholderText: qsTr("Find in messages")
                    onTextEdited: {
                        log.searching = true;
                        Qt.callLater(log.refine);
                    }
                    Keys.onReturnPressed: event => log.find(event.modifiers & Qt.ShiftModifier ? -1 : 1)
                    Keys.onEnterPressed: event => log.find(event.modifiers & Qt.ShiftModifier ? -1 : 1)
                    Keys.onEscapePressed: log.closeSearch()
                }
                Controls.Label {
                    objectName: "logMatches"
                    visible: field.text.length > 0
                    text: {
                        if (!log.matches.length) return qsTr("No matches");
                        const current = log.matches.findIndex(match => match[0] === area.selectionStart && match[1] === area.selectionEnd);
                        return current < 0 ? qsTr("%n match(es)", "", log.matches.length)
                                           : qsTr("%1 of %2").arg(current + 1).arg(log.matches.length);
                    }
                }
                BarButton {
                    id: previous
                    objectName: "logPrevious"
                    enabled: log.matches.length > 0
                    icon.name: "go-up"
                    text: qsTr("Previous match (Shift+Enter)")
                    onClicked: log.find(-1)
                }
                BarButton {
                    id: nextMatch
                    objectName: "logNext"
                    enabled: log.matches.length > 0
                    icon.name: "go-down"
                    text: qsTr("Next match (Enter)")
                    onClicked: log.find(1)
                }
            }
            RowLayout {
                spacing: Kirigami.Units.smallSpacing
                Controls.ComboBox {
                    id: levels
                    objectName: "logLevel"
                    Layout.fillWidth: bar.columns === 1
                    Accessible.name: qsTr("Messages to show")
                    model: log.levelNames
                    currentIndex: log.level
                    onActivated: index => {
                        log.level = index;
                        // The bar was opened for this, so it stays for changing it back.
                        log.searching = true;
                    }
                    Keys.onEscapePressed: log.closeSearch()
                }
                BarButton {
                    id: close
                    objectName: "logBarClose"
                    icon.name: "dialog-close"
                    text: qsTr("Close and show all messages")
                    onClicked: log.closeSearch()
                }
            }
        }
    }

    Connections {
        target: log.flick
        function onContentYChanged() { if (!log.updating) log.following = log.atEnd(); }
        function onContentHeightChanged() { log.toEnd(); }
        function onHeightChanged() { log.toEnd(); }
    }

    Controls.Menu {
        id: menu
        objectName: "logMenu"
        property string line
        Controls.MenuItem {
            objectName: "copyLine"
            text: qsTr("Copy line")
            icon.name: "edit-copy"
            enabled: menu.line.length > 0
            onTriggered: services.copyText(menu.line)
        }
        Controls.MenuItem {
            objectName: "copySelection"
            text: qsTr("Copy selection")
            enabled: area.selectionStart !== area.selectionEnd
            onTriggered: services.copyText(area.getText(area.selectionStart, area.selectionEnd))
        }
        Controls.MenuItem {
            objectName: "copyLog"
            text: qsTr("Copy entire log")
            enabled: log.text.length > 0
            onTriggered: services.copyText(log.text)
        }
        Controls.MenuSeparator {}
        Controls.MenuItem {
            objectName: "findInLog"
            text: qsTr("Find…")
            icon.name: "edit-find"
            onTriggered: log.openSearch()
        }
        Controls.Menu {
            title: qsTr("Show")
            Repeater {
                model: log.levelNames
                Controls.MenuItem {
                    required property string modelData
                    required property int index
                    objectName: "showLevel" + index
                    text: modelData
                    checkable: true
                    autoExclusive: true
                    checked: log.level === index
                    onTriggered: {
                        log.level = index;
                        checked = Qt.binding(() => log.level === index);
                    }
                }
            }
        }
    }
}
