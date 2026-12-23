pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import FileClaw.Bridge

// Changes the permissions of the selected entries, laid out and worded as FileZilla's
// "Change file attributes". The boxes and the Chmod field show the same change.
Controls.Dialog {
    id: dialog
    objectName: "permissionsDialog"
    // False while a change cannot start, such as during a refresh.
    property bool ready: true
    // `files` and `folders` say which entries inside folders change along with `recurse`.
    signal chosen(string mode, bool recurse, bool files, bool folders)

    property int fileCount: 0
    property int folderCount: 0
    property string name: ""
    // The permission bits to turn on or off, and those of them to turn on. Boxes for the
    // other bits are partially checked: those permissions stay as they are.
    property int mask: 0
    property int bits: 0
    readonly property bool valid: fileMode.mask(modeField.text) !== 0
    readonly property bool acceptable: valid && ready

    // Opens for the selection: how many files and folders, the name if it is a single entry,
    // and the chmod text for the permissions they share.
    function choose(files, folders, entryName, mode) {
        fileCount = files;
        folderCount = folders;
        name = entryName;
        mask = 0;
        bits = 0;
        modeField.text = mode;
        readField();
        recurse.checked = false;
        applyAll.checked = true;
        open();
    }

    // Text that is not a valid change, as while typing one, leaves the boxes alone.
    function readField() {
        const changed = fileMode.mask(modeField.text);
        if (!changed) return;
        mask = changed;
        bits = fileMode.bits(modeField.text);
    }

    function setBit(bit, state) {
        mask = state === Qt.PartiallyChecked ? mask & ~bit : mask | bit;
        bits = state === Qt.Checked ? bits | bit : bits & ~bit;
        modeField.text = fileMode.text(mask, bits);
    }

    readonly property string request: {
        if (!folderCount)
            return fileCount === 1 ? qsTr("Please select the new attributes for the file \"%1\".").arg(name)
                                   : qsTr("Please select the new attributes for the selected files.");
        if (!fileCount)
            return folderCount === 1 ? qsTr("Please select the new attributes for the directory \"%1\".").arg(name)
                                     : qsTr("Please select the new attributes for the selected directories.");
        return qsTr("Please select the new attributes for the selected files and directories.");
    }

    parent: Controls.Overlay.overlay
    anchors.centerIn: parent
    width: Math.min(440, parent ? parent.width - 32 : 440)
    modal: true
    focus: true
    // A stray click outside must not discard what was set.
    closePolicy: Controls.Popup.CloseOnEscape
    title: qsTr("Change file attributes")
    footer: DialogButtons { standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel }
    onAcceptableChanged: standardButton(Controls.Dialog.Ok).enabled = acceptable
    Component.onCompleted: standardButton(Controls.Dialog.Ok).enabled = acceptable
    onOpened: {
        modeField.forceActiveFocus();
        modeField.selectAll();
    }
    onAccepted: chosen(modeField.text, recurse.checked, !recurse.checked || !applyFolders.checked,
                       !recurse.checked || !applyFiles.checked)

    FileMode { id: fileMode }

    component ModeBox: Controls.CheckBox {
        required property int bit
        tristate: true
        checkState: !(dialog.mask & bit) ? Qt.PartiallyChecked : dialog.bits & bit ? Qt.Checked : Qt.Unchecked
        // FileZilla's order: on, leave as it is, off.
        nextCheckState: () => checkState === Qt.Checked ? Qt.PartiallyChecked
                            : checkState === Qt.PartiallyChecked ? Qt.Unchecked : Qt.Checked
        // Not onToggled, which leaves out moves to and from "leave as it is".
        onClicked: dialog.setBit(bit, checkState)
    }
    component ModeGroup: DialogGroup {
        id: group
        required property var boxes
        RowLayout {
            spacing: Kirigami.Units.largeSpacing * 2
            Repeater {
                model: group.boxes
                ModeBox {
                    required property var modelData
                    objectName: "mode" + modelData.bit.toString(8)
                    bit: modelData.bit
                    text: modelData.text
                    Accessible.name: group.title + ": " + text
                }
            }
        }
    }
    function accessBoxes(shift) {
        return [{ text: qsTr("Read"), bit: 4 << shift }, { text: qsTr("Write"), bit: 2 << shift },
                { text: qsTr("Execute"), bit: 1 << shift }];
    }

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.smallSpacing
        // Enter goes ahead from the field and the boxes alike.
        function goAhead() { if (dialog.acceptable) dialog.accept(); }
        Keys.onReturnPressed: goAhead()
        Keys.onEnterPressed: goAhead()

        Controls.Label {
            objectName: "permissionsRequest"
            Layout.fillWidth: true
            text: dialog.request
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            // The smallest window has no room for more.
            maximumLineCount: 2
            elide: Text.ElideRight
        }
        ModeGroup { title: qsTr("Owner permissions"); boxes: dialog.accessBoxes(6) }
        ModeGroup { title: qsTr("Group permissions"); boxes: dialog.accessBoxes(3) }
        ModeGroup { title: qsTr("Public permissions"); boxes: dialog.accessBoxes(0) }
        ModeGroup {
            title: qsTr("Special permissions")
            boxes: [{ text: qsTr("Set-user-ID"), bit: 0o4000 }, { text: qsTr("Set group-ID"), bit: 0o2000 },
                    { text: qsTr("Sticky bit"), bit: 0o1000 }]
        }
        RowLayout {
            Layout.topMargin: Kirigami.Units.smallSpacing
            Controls.Label { text: qsTr("Chmod:") }
            Controls.TextField {
                id: modeField
                objectName: "modeField"
                Layout.fillWidth: true
                Accessible.name: qsTr("Chmod")
                onTextEdited: dialog.readField()
            }
        }
        // Both texts keep their room, so the dialog does not jump while a change is typed.
        StackLayout {
            Layout.fillHeight: false
            currentIndex: modeField.text && !dialog.valid ? 1 : 0
            Controls.Label {
                text: qsTr("You can enter a textual mode change (chmod), or the new mode bits in octal.")
                wrapMode: Text.Wrap
            }
            Controls.Label {
                objectName: "modeError"
                text: qsTr("The entered chmod is invalid")
                color: Kirigami.Theme.negativeTextColor
                wrapMode: Text.Wrap
            }
        }
        ColumnLayout {
            visible: dialog.folderCount > 0
            spacing: 0
            Controls.CheckBox {
                id: recurse
                objectName: "recurse"
                text: qsTr("Recurse into subdirectories")
            }
            ColumnLayout {
                Layout.leftMargin: Kirigami.Units.gridUnit
                spacing: 0
                enabled: recurse.checked
                Controls.RadioButton {
                    id: applyAll
                    objectName: "applyAll"
                    text: qsTr("Apply to all files and directories")
                }
                Controls.RadioButton {
                    id: applyFiles
                    objectName: "applyFiles"
                    text: qsTr("Apply to files only")
                }
                Controls.RadioButton {
                    id: applyFolders
                    objectName: "applyFolders"
                    text: qsTr("Apply to directories only")
                }
            }
        }
    }
}
