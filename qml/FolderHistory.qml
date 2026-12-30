import QtQuick

QtObject {
    required property var browser
    property var paths: []
    property int current: -1
    property int pending: -1

    function visit(path) {
        if (!path) {
            paths = [];
            current = -1;
        } else if (pending >= 0 && paths[pending] === path) {
            current = pending;
        } else if (paths[current] !== path) {
            paths = paths.slice(0, current + 1).concat(path).slice(-100);
            current = paths.length - 1;
        }
        pending = -1;
    }

    function move(button) {
        const target = current + (button === Qt.BackButton ? -1 : 1);
        // A remembered folder can be left before the server has confirmed it.
        if ((browser.busy && !browser.checking) || target < 0 || target >= paths.length) return;
        pending = target;
        browser.navigate(paths[target]);
        if (!browser.busy) pending = -1;
    }
}
