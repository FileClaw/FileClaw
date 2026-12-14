import QtQuick
import "../../qml"

// The real file list with its Rust model, as the production benchmark drives it.
FileList {
    rows: []
    revision: "1"
    available: true
    remote: true
    working: false
    canTransfer: true
    atRoot: false
    typeForFile: name => bench.fileType(name)
    function benchmarkReady() {
        const cell = tableView.itemAtCell(Qt.point(0, 1));
        return tableView.rows === model.count && !!cell && cell.entry.entryId === model.entry(1).entryId;
    }
    function shownIds() {
        return Array.from({ length: model.count }, (_, row) => model.entry(row).entryId);
    }
}
