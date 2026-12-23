//! The name filter of Quick Search and remote file search. Text without wildcards matches any
//! name that contains it; with `*` (any run of characters) or `?` (one character) the pattern
//! must match the whole name, so `*.txt` finds names ending in ".txt".

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameFilter {
    pattern: Vec<char>,
    glob: bool,
    case_sensitive: bool,
}

impl NameFilter {
    /// None for an empty pattern, which shows every name.
    pub fn new(pattern: &str, case_sensitive: bool) -> Option<Self> {
        if pattern.is_empty() {
            return None;
        }
        let pattern = fold(pattern, case_sensitive);
        Some(Self {
            glob: pattern.iter().any(|&c| c == '*' || c == '?'),
            pattern,
            case_sensitive,
        })
    }

    /// A pattern for `find -name`, or `-iname` when case does not matter, for a `find` that
    /// compares bytes. It lets through every name this filter matches and some it does not, so
    /// check the names it finds with [`NameFilter::matches`].
    pub fn find_pattern(&self) -> String {
        let mut pattern = String::new();
        let any = |pattern: &mut String| {
            if !pattern.ends_with('*') {
                pattern.push('*');
            }
        };
        if !self.glob {
            any(&mut pattern);
        }
        for &c in &self.pattern {
            match c {
                '*' => any(&mut pattern),
                // One character can be several bytes.
                '?' => pattern.push_str("?*"),
                '[' | ']' | '\\' => pattern.extend(['\\', c]),
                c if c.is_ascii() && !c.is_control() => pattern.push(c),
                _ => any(&mut pattern),
            }
        }
        if !self.glob {
            any(&mut pattern);
        }
        pattern
    }

    pub fn matches(&self, name: &str) -> bool {
        self.matches_buffered(name, &mut Vec::new())
    }

    /// Reuse one scratch allocation across an entire directory.
    pub fn matches_buffered(&self, name: &str, buffer: &mut Vec<char>) -> bool {
        buffer.clear();
        if self.case_sensitive {
            buffer.extend(name.chars());
        } else {
            buffer.extend(name.chars().flat_map(char::to_lowercase));
        }
        if self.glob {
            glob_match(&self.pattern, buffer)
        } else {
            contains(buffer, &self.pattern)
        }
    }
}

fn fold(text: &str, case_sensitive: bool) -> Vec<char> {
    if case_sensitive {
        text.chars().collect()
    } else {
        text.chars().flat_map(char::to_lowercase).collect()
    }
}

fn contains(haystack: &[char], needle: &[char]) -> bool {
    needle.len() <= haystack.len()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// Matches `*` and `?` against the whole name, backtracking only to the last `*`.
fn glob_match(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    p = star_p + 1;
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::NameFilter;

    fn matches(pattern: &str, case_sensitive: bool, name: &str) -> bool {
        NameFilter::new(pattern, case_sensitive).is_none_or(|filter| filter.matches(name))
    }

    #[test]
    fn empty_pattern_shows_everything() {
        assert!(NameFilter::new("", false).is_none());
    }

    #[test]
    fn plain_text_matches_part_of_the_name() {
        assert!(matches("port", false, "Report.pdf"));
        assert!(matches("REPORT", false, "report.pdf"));
        assert!(!matches("REPORT", true, "report.pdf"));
        assert!(matches("Ä", false, "läuft.txt"));
        assert!(!matches("xyz", false, "report.pdf"));
    }

    #[test]
    fn wildcards_match_the_whole_name() {
        assert!(matches("*.txt", false, "notes.TXT"));
        assert!(!matches("*.txt", false, "notes.txt.bak"));
        assert!(matches("report-??.pdf", false, "report-07.pdf"));
        assert!(!matches("report-??.pdf", false, "report-7.pdf"));
        assert!(matches("a*b*c", true, "axxbyyc"));
        assert!(matches("a*b*c", true, "abcbc"));
        assert!(!matches("a*b*c", true, "acb"));
        assert!(matches("*", true, ""));
        assert!(matches("**x", true, "x"));
    }

    #[test]
    fn the_find_pattern_lets_every_match_through() {
        let find = |pattern: &str| NameFilter::new(pattern, false).unwrap().find_pattern();
        for (pattern, expected) in [
            ("report", "*report*"),
            ("*.TXT", "*.txt"),
            ("a?c", "a?*c"),
            ("**", "*"),
            // Letters beyond ASCII can differ in case and in bytes.
            ("Größe*", "gr*e*"),
            ("Ä", "*"),
            // Brackets and backslashes are ordinary here, but not to find.
            (r"[1]\", r"*\[1\]\\*"),
            ("a\nb", "*a*b*"),
        ] {
            assert_eq!(find(pattern), expected, "{pattern}");
        }
    }
}
