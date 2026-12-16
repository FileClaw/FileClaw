//! File-list ordering shared by the local and remote panes.
//!
//! This module knows nothing about Qt or locales. The caller supplies a [`Collation`] that turns
//! text into locale sort keys. Keys are computed once per listing and kept in [`SortKeys`], so
//! changing the column or direction only reorders an index vector.
use std::cmp::Ordering;
use std::sync::OnceLock;

/// Locale-aware text ordering, supplied by the UI layer.
pub trait Collation: Send + Sync {
    /// A key whose byte order is the locale's order for `text`, at the locale's default
    /// strength. Equal keys mean the locale considers the texts equal.
    fn key(&self, text: &str) -> Vec<u8>;
    /// `text` lowercased by the locale's rules.
    fn lowercase(&self, text: &str) -> String;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Size,
    Type,
    Modified,
    Permissions,
    /// Owner and group as numeric IDs.
    Owner,
    /// Owner and group names when the listing has them, otherwise the numeric IDs.
    OwnerNames,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameOrder {
    /// The locale's collation, exact text as the tie-breaker.
    CaseInsensitive,
    /// Exact UTF-16 code units, so "B" sorts before "a".
    CaseSensitive,
    /// Digit runs by value, other text by the locale's collation of its lowercase form.
    Natural,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folders {
    /// Folders before files, after them when the order is descending.
    First,
    /// Folders before files in either direction.
    AlwaysFirst,
    /// Folders sorted among files.
    Mixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub column: Column,
    pub ascending: bool,
    pub names: NameOrder,
    pub folders: Folders,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            column: Column::Name,
            ascending: true,
            names: NameOrder::CaseInsensitive,
            folders: Folders::First,
        }
    }
}

/// The fields of one entry that ordering can depend on.
#[derive(Clone, Debug, Default)]
pub struct SortRow {
    pub name: String,
    /// True for folders and links to folders.
    pub folder: bool,
    pub size: Option<u64>,
    /// The number of entries in a folder, when known. Folders sort by it in the size column.
    pub items: Option<u64>,
    /// Seconds since the epoch. A missing time sorts as zero.
    pub modified: Option<i64>,
    pub permissions: String,
    pub owner: String,
    pub owner_names: String,
}

/// A run of a name: either ASCII digits or everything between them.
#[derive(Debug)]
struct Part {
    /// For a digit run, the digits without leading zeros (at least one digit).
    digits: Option<Box<str>>,
    /// The length of the run in UTF-16 code units, so more leading zeros sort later.
    units: usize,
    /// The collation key of the run's lowercase form, used when it meets text.
    key: Vec<u8>,
}

/// Collation keys for one listing, built on first use and then reused.
pub struct SortKeys {
    names: OnceLock<Vec<Vec<u8>>>,
    natural: OnceLock<Vec<Vec<Part>>>,
    permissions: OnceLock<Vec<Vec<u8>>>,
    owner: OnceLock<Vec<Vec<u8>>>,
    owner_names: OnceLock<Vec<Vec<u8>>>,
    types: OnceLock<Vec<Vec<u8>>>,
}

impl Default for SortKeys {
    fn default() -> Self {
        Self::new()
    }
}

impl SortKeys {
    pub fn new() -> Self {
        Self {
            names: OnceLock::new(),
            natural: OnceLock::new(),
            permissions: OnceLock::new(),
            owner: OnceLock::new(),
            owner_names: OnceLock::new(),
            types: OnceLock::new(),
        }
    }

    /// Whether ordering by `spec` still needs the type descriptions of the rows.
    pub fn needs_types(&self, spec: &SortSpec) -> bool {
        spec.column == Column::Type && self.types.get().is_none()
    }

    /// Supply the Filetype column's text, one per row. Only the first call has an effect.
    pub fn set_types(&self, collation: &dyn Collation, types: &[String]) {
        if self.types.get().is_none() {
            let keys = parallel_map(types, |text| collation.key(text));
            let _ = self.types.set(keys);
        }
    }
}

/// Row indices of `rows` in display order. `keys` must belong to the same rows and the same
/// collation. Sorting by type without [`SortKeys::set_types`] orders by name instead.
pub fn sort<'a>(
    rows: &[SortRow],
    keys: &'a SortKeys,
    collation: &dyn Collation,
    spec: &SortSpec,
) -> Vec<u32> {
    let names = keys
        .names
        .get_or_init(|| parallel_map(rows, |row| collation.key(&row.name)));
    let natural = (spec.names == NameOrder::Natural).then(|| {
        keys.natural
            .get_or_init(|| parallel_map(rows, |row| parts(&row.name, collation)))
    });
    let text = |lock: &'a OnceLock<Vec<Vec<u8>>>, field: fn(&SortRow) -> &str| {
        Some(lock.get_or_init(|| parallel_map(rows, |row| collation.key(field(row)))))
    };
    let column_keys = match spec.column {
        Column::Permissions => text(&keys.permissions, |row| &row.permissions),
        Column::Owner => text(&keys.owner, |row| &row.owner),
        Column::OwnerNames => text(&keys.owner_names, |row| &row.owner_names),
        Column::Type => keys.types.get().filter(|types| types.len() == rows.len()),
        _ => None,
    };

    let by_name = |a: usize, b: usize| -> Ordering {
        let collate = || {
            names[a]
                .cmp(&names[b])
                .then_with(|| exact(&rows[a].name, &rows[b].name))
        };
        match spec.names {
            NameOrder::CaseSensitive => exact(&rows[a].name, &rows[b].name),
            NameOrder::CaseInsensitive => collate(),
            NameOrder::Natural => {
                let natural = natural.expect("natural keys");
                compare_parts(&natural[a], &natural[b]).then_with(collate)
            }
        }
    };
    let by_column = |a: usize, b: usize| -> Ordering {
        match spec.column {
            Column::Size => rows[a]
                .size
                .cmp(&rows[b].size)
                .then(rows[a].items.cmp(&rows[b].items)),
            Column::Modified => rows[a]
                .modified
                .unwrap_or(0)
                .cmp(&rows[b].modified.unwrap_or(0)),
            Column::Name => by_name(a, b),
            _ => match column_keys {
                Some(keys) => keys[a].cmp(&keys[b]),
                None => by_name(a, b),
            },
        }
    };

    let mut order: Vec<u32> = (0..rows.len() as u32).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (a as usize, b as usize);
        if spec.folders != Folders::Mixed && rows[a].folder != rows[b].folder {
            let first = if rows[a].folder {
                Ordering::Less
            } else {
                Ordering::Greater
            };
            return if spec.folders == Folders::First && !spec.ascending {
                first.reverse()
            } else {
                first
            };
        }
        let order = by_column(a, b);
        let order = if spec.ascending {
            order
        } else {
            order.reverse()
        };
        // Ties fall back to ascending names, whatever the direction.
        order.then_with(|| by_name(a, b))
    });
    order
}

/// Exact order of UTF-16 code units, as JavaScript and QString compare text.
fn exact(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a.cmp(b);
    }
    a.encode_utf16().cmp(b.encode_utf16())
}

fn parts(name: &str, collation: &dyn Collation) -> Vec<Part> {
    let mut result = Vec::new();
    let mut rest = name;
    while let Some(first) = rest.chars().next() {
        let numeric = first.is_ascii_digit();
        let end = rest
            .find(|c: char| c.is_ascii_digit() != numeric)
            .unwrap_or(rest.len());
        let run = &rest[..end];
        let units = if run.is_ascii() {
            run.len()
        } else {
            run.encode_utf16().count()
        };
        let digits = numeric.then(|| {
            let start = run.find(|c| c != '0').unwrap_or(run.len() - 1);
            run[start..].into()
        });
        result.push(Part {
            digits,
            units,
            key: collation.key(&collation.lowercase(run)),
        });
        rest = &rest[end..];
    }
    result
}

fn compare_parts(a: &[Part], b: &[Part]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        let order = match (&x.digits, &y.digits) {
            (Some(p), Some(q)) => p
                .len()
                .cmp(&q.len())
                .then_with(|| p.cmp(q))
                .then_with(|| x.units.cmp(&y.units)),
            _ => x.key.cmp(&y.key),
        };
        if order.is_ne() {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// `f` over `items`, split across threads for large inputs.
pub fn parallel_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    const CHUNK: usize = 4096;
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(16);
    if items.len() < 2 * CHUNK || threads < 2 {
        return items.iter().map(&f).collect();
    }
    let size = items.len().div_ceil(threads).max(CHUNK);
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(size)
            .map(|chunk| scope.spawn(|| chunk.iter().map(&f).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("sort key worker"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Case-insensitive first, then lowercase before uppercase, like a tertiary collation.
    struct Simple;
    impl Collation for Simple {
        fn key(&self, text: &str) -> Vec<u8> {
            let mut key = text.to_lowercase().into_bytes();
            key.push(0);
            key.extend(text.chars().map(|c| u8::from(c.is_uppercase())));
            key
        }
        fn lowercase(&self, text: &str) -> String {
            text.to_lowercase()
        }
    }

    fn row(name: &str, folder: bool, size: Option<u64>) -> SortRow {
        SortRow {
            name: name.into(),
            folder,
            size,
            ..Default::default()
        }
    }

    fn names(rows: &[SortRow], spec: SortSpec) -> Vec<&str> {
        let keys = SortKeys::new();
        sort(rows, &keys, &Simple, &spec)
            .into_iter()
            .map(|i| rows[i as usize].name.as_str())
            .collect()
    }

    fn sample() -> Vec<SortRow> {
        vec![
            row("file10", false, Some(5)),
            row("File2", false, Some(2048)),
            row("file2", false, Some(7)),
            row("docs", true, None),
            row("Archive", true, None),
        ]
    }

    #[test]
    fn folders_lead_and_follow_the_direction_by_default() {
        let rows = sample();
        let mut spec = SortSpec::default();
        assert_eq!(
            names(&rows, spec),
            ["Archive", "docs", "file10", "file2", "File2"]
        );
        spec.ascending = false;
        assert_eq!(
            names(&rows, spec),
            ["File2", "file2", "file10", "docs", "Archive"]
        );
        spec.folders = Folders::AlwaysFirst;
        assert_eq!(
            names(&rows, spec),
            ["docs", "Archive", "File2", "file2", "file10"]
        );
        spec.folders = Folders::Mixed;
        spec.ascending = true;
        assert_eq!(
            names(&rows, spec),
            ["Archive", "docs", "file10", "file2", "File2"]
        );
    }

    #[test]
    fn name_orders() {
        let rows = sample();
        let mut spec = SortSpec {
            names: NameOrder::CaseSensitive,
            ..Default::default()
        };
        assert_eq!(
            names(&rows, spec),
            ["Archive", "docs", "File2", "file10", "file2"]
        );
        spec.names = NameOrder::Natural;
        assert_eq!(
            names(&rows, spec),
            ["Archive", "docs", "file2", "File2", "file10"]
        );
    }

    #[test]
    fn natural_order_handles_zeros_and_long_digit_runs() {
        let rows: Vec<_> = [
            "a99999999999999999999999",
            "a100000000000000000000000",
            "a007",
            "a7",
            "a07",
            "a8",
            "a",
            "a-1",
            "a1b",
        ]
        .iter()
        .map(|name| row(name, false, None))
        .collect();
        let spec = SortSpec {
            names: NameOrder::Natural,
            ..Default::default()
        };
        assert_eq!(
            names(&rows, spec),
            [
                "a",
                "a1b",
                "a7",
                "a07",
                "a007",
                "a8",
                "a99999999999999999999999",
                "a100000000000000000000000",
                // "a-" against "a": the longer text run sorts after its prefix.
                "a-1"
            ]
        );
    }

    #[test]
    fn sizes_compare_exactly_and_ties_use_ascending_names() {
        let rows = vec![
            row("b", false, Some(u64::MAX)),
            row("a", false, Some(u64::MAX)),
            row("c", false, Some(1)),
            row("d", false, None),
        ];
        let mut spec = SortSpec {
            column: Column::Size,
            ..Default::default()
        };
        assert_eq!(names(&rows, spec), ["d", "c", "a", "b"]);
        spec.ascending = false;
        assert_eq!(names(&rows, spec), ["a", "b", "c", "d"]);
    }

    #[test]
    fn missing_times_sort_as_zero() {
        let mut rows = vec![
            row("new", false, None),
            row("none", false, None),
            row("old", false, None),
        ];
        rows[0].modified = Some(10);
        rows[2].modified = Some(-5);
        let spec = SortSpec {
            column: Column::Modified,
            ..Default::default()
        };
        assert_eq!(names(&rows, spec), ["old", "none", "new"]);
    }

    #[test]
    fn types_come_from_the_caller() {
        let rows = vec![
            row("b.txt", false, None),
            row("a.zip", false, None),
            row("c.txt", false, None),
        ];
        let spec = SortSpec {
            column: Column::Type,
            ..Default::default()
        };
        let keys = SortKeys::new();
        assert!(keys.needs_types(&spec));
        // Without descriptions the order falls back to names.
        assert_eq!(sort(&rows, &keys, &Simple, &spec), [1, 0, 2]);
        keys.set_types(
            &Simple,
            &["Text".into(), "Zip archive".into(), "Text".into()],
        );
        assert!(!keys.needs_types(&spec));
        assert_eq!(sort(&rows, &keys, &Simple, &spec), [0, 2, 1]);
    }

    #[test]
    fn case_sensitive_order_uses_utf16_code_units() {
        // U+FF21 is a single UTF-16 unit above the surrogate range; U+1F600 needs a surrogate pair.
        let rows = vec![row("\u{1F600}", false, None), row("\u{FF21}", false, None)];
        let spec = SortSpec {
            names: NameOrder::CaseSensitive,
            ..Default::default()
        };
        assert_eq!(names(&rows, spec), ["\u{1F600}", "\u{FF21}"]);
    }

    #[test]
    fn large_listings_keep_their_keys_in_row_order() {
        let rows: Vec<_> = (0..50_000)
            .rev()
            .map(|i| row(&format!("f{i}"), false, None))
            .collect();
        let spec = SortSpec {
            names: NameOrder::Natural,
            ..Default::default()
        };
        let order = names(&rows, spec);
        assert_eq!(order[0], "f0");
        assert_eq!(order[49_999], "f49999");
        assert!(
            order
                .windows(2)
                .all(|w| { w[0][1..].parse::<u32>().unwrap() < w[1][1..].parse::<u32>().unwrap() })
        );
    }
}
