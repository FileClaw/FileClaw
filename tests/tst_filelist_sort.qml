import QtQuick
import QtTest
import "../qml"

// The Rust sorter must order rows exactly as the QML sorter it replaced. Run under several
// locales: LC_ALL=da_DK.UTF-8 target/debug/qml_tests -input tests/tst_filelist_sort.qml
Item {
    width: 600
    height: 400

    FileList {
        id: list
        anchors.fill: parent
        revision: "0"; available: true; working: false; remote: true; canTransfer: false
        atRoot: false
    }

    // The QML ordering before the move to Rust, unchanged apart from taking its settings as
    // arguments.
    function previousOrder(rows, sortColumn, ascending, nameSort, folderSort, ownerNames) {
        const fields = ["name", "bytes", "typeName", "modified", "permissions", ownerNames ? "ownerNames" : "owner"];
        const key = fields[sortColumn] || "name";
        const result = Array.from(rows, row => Object.assign({ typeName: list.typeName(row) }, row));
        const compareNames = nameComparer(nameSort);
        result.sort((left, right) => {
            if (folderSort !== 2 && list.displaysAsFolder(left) !== list.displaysAsFolder(right)) {
                const first = list.displaysAsFolder(left) ? -1 : 1;
                return folderSort === 0 && !ascending ? -first : first;
            }
            let order;
            if (key === "bytes") {
                order = left.bytes.length - right.bytes.length || left.bytes.localeCompare(right.bytes);
            } else if (key === "modified") {
                order = Number(left.modified) - Number(right.modified);
            } else if (key === "name") {
                order = compareNames(left.name, right.name);
            } else {
                order = left[key].localeCompare(right[key]);
            }
            return (ascending ? order : -order) || compareNames(left.name, right.name);
        });
        return result.map(row => row.entryId);
    }
    function nameComparer(mode) {
        const exact = (a, b) => a < b ? -1 : a > b ? 1 : 0;
        if (mode === 1) return exact;
        const collate = (a, b) => a.localeCompare(b) || exact(a, b);
        if (mode !== 2) return collate;
        return (a, b) => {
            const left = a.match(/\d+|\D+/g) || [];
            const right = b.match(/\d+|\D+/g) || [];
            for (let i = 0; i < Math.min(left.length, right.length); ++i) {
                const x = left[i], y = right[i];
                let order;
                if (/^\d/.test(x) && /^\d/.test(y)) {
                    const p = x.replace(/^0+(?=\d)/, ""), q = y.replace(/^0+(?=\d)/, "");
                    order = p.length - q.length || exact(p, q) || x.length - y.length;
                } else {
                    order = x.toLocaleLowerCase().localeCompare(y.toLocaleLowerCase());
                }
                if (order) return order;
            }
            return left.length - right.length || collate(a, b);
        };
    }

    // Deterministic rows with mixed case, accents, Danish letters, CJK, leading zeros, digit runs
    // longer than a machine integer, punctuation, folders, links to folders, repeated sizes and
    // sizes up to the unsigned 64-bit maximum.
    function makeRows(count, seed) {
        let state = seed;
        const random = limit => {
            state = (state * 1103515245 + 12345) % 2147483648;
            return state % limit;
        };
        const stems = ["report", "Report", "café", "Cafe", "notes", "photo", "Åben", "Æble", "øl", "Zebra",
                       "日本語", "file", "File", "FILE", "ıi", "İstanbul", "naïve", "a-b", "a_b", "a b", "", "~tmp"];
        const extensions = ["txt", "jpg", "md", "zip", "csv", "TXT", ""];
        const rows = [];
        for (let i = 0; i < count; ++i) {
            const folder = random(10) === 0;
            const link = !folder && random(23) === 0;
            const digits = random(3) === 0 ? "0".repeat(random(4)) + String(random(130))
                         : random(40) === 0 ? "123456789012345678901234567890" : "";
            const extension = extensions[random(extensions.length)];
            const name = stems[random(stems.length)] + digits + (random(2) ? "-" : "") + i
                       + (folder || !extension ? "" : "." + extension);
            const sizes = ["0", "1", "5", "1024", "18446744073709551615", "4096", ""];
            rows.push({
                entryId: "e" + i,
                name: name,
                kind: folder ? "Folder" : link ? "Link" : "File",
                linkToDirectory: link && random(2) === 0,
                bytes: folder ? "" : sizes[random(sizes.length)],
                modified: random(9) === 0 ? "" : String(1700000000 + random(5) * 3600),
                permissions: ["0644", "0755", "0600", ""][random(4)],
                owner: ["1000 1000", "0 0", "33 33"][random(3)],
                ownerNames: ["alice staff", "root root", "Bob staff", "www-data www-data"][random(4)]
            });
        }
        return rows;
    }

    TestCase {
        name: "FileListSort"
        when: windowShown

        function shownIds() {
            // Row 0 is "..".
            return list.orderedEntries().slice(1).map(row => row.entryId);
        }

        function checkEveryOrdering(rows, waitForBackground) {
            list.rows = rows;
            let checked = 0;
            for (let column = 0; column < 6; ++column) {
                for (const ascending of [true, false]) {
                    for (let nameSort = 0; nameSort < 3; ++nameSort) {
                        for (let folderSort = 0; folderSort < 3; ++folderSort) {
                            for (const ownerNames of column === 5 ? [true, false] : [true]) {
                                list.ownerNames = ownerNames;
                                list.nameSort = nameSort;
                                list.folderSort = folderSort;
                                list.ascending = ascending;
                                list.sortKey = list.translateColumn(column);
                                if (waitForBackground) tryVerify(() => !list.sorting, 10000);
                                const expected = previousOrder(rows, column, ascending, nameSort, folderSort, ownerNames);
                                const actual = shownIds();
                                if (JSON.stringify(actual) !== JSON.stringify(expected)) {
                                    const at = actual.findIndex((id, i) => id !== expected[i]);
                                    const name = id => rows.find(row => row.entryId === id)?.name;
                                    fail(`column ${column} ascending ${ascending} names ${nameSort} folders ${folderSort} `
                                         + `owner names ${ownerNames} in ${Qt.locale().name}: row ${at} is `
                                         + `"${name(actual[at])}", expected "${name(expected[at])}"`);
                                }
                                ++checked;
                            }
                        }
                    }
                }
            }
            return checked;
        }

        function test_matchesThePreviousSorter() {
            compare(checkEveryOrdering(makeRows(500, 7), false), 126);
        }

        function test_largeListsSortInTheBackground() {
            const rows = makeRows(12000, 11);
            list.nameSort = 2;
            list.sortKey = 0;
            list.ascending = true;
            list.rows = rows;
            // 12,000 rows are past the synchronous limit.
            verify(list.sorting);
            tryVerify(() => !list.sorting, 10000);
            compare(JSON.stringify(shownIds()), JSON.stringify(previousOrder(rows, 0, true, 2, 0, true)));
            const original = shownIds();
            for (let i = 0; i < original.length; ++i)
                compare(list.model.rowOf(original[i]), i + 1);
            list.openSearch();
            const field = findChild(list, "quickSearchField");
            // Queue many filtering and ordering changes in one event loop turn.
            for (let i = 0; i < 80; ++i) {
                field.text = "missing-" + i;
                if (i % 10 === 0) list.ascending = !list.ascending;
            }
            field.text = "no-such-entry-123456";
            tryVerify(() => !list.sorting, 10000);
            compare(shownIds().length, 0);
            for (let i = 0; i < 80; ++i) field.text = "filter-" + i;
            verify(list.sorting);
            findChild(list, "quickSearchField").text = "*";
            tryVerify(() => !list.sorting, 10000);
            compare(JSON.stringify(shownIds()), JSON.stringify(original));
            findChild(list, "quickSearchField").text = "";
            list.ascending = false;
            list.sortKey = 2; // size
            tryVerify(() => !list.sorting, 10000);
            compare(JSON.stringify(shownIds()), JSON.stringify(previousOrder(rows, 1, false, 2, 0, true)));
        }

        function cleanup() {
            list.rows = [];
            list.sortKey = 0;
            list.ascending = true;
            list.nameSort = 0;
            list.folderSort = 0;
            list.ownerNames = true;
        }
    }
}
