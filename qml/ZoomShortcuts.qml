import QtQuick

Item {
    id: shortcuts
    required property list<ListZoom> views
    readonly property ListZoom target: views.find(z => z.view.visible && z.pointer.hovered)
        ?? views.find(z => z.view.visible && z.view.activeFocus) ?? null

    Shortcut {
        sequences: ["Ctrl++", "Ctrl+=", "Ctrl+Shift++", "Ctrl+Shift+="]
        enabled: shortcuts.enabled && !!shortcuts.target
        onActivated: shortcuts.target.step(1)
    }
    Shortcut {
        sequence: "Ctrl+-"
        enabled: shortcuts.enabled && !!shortcuts.target
        onActivated: shortcuts.target.step(-1)
    }
}
