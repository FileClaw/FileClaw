//! Permission changes as chmod text, read and written the way FileZilla's "Change file
//! attributes" does: octal bits such as `755`, or textual changes such as `u+x,go-w`.
use std::fmt;

const ALL: u32 = 0o7777;
const READ: u32 = 0o444;
const WRITE: u32 = 0o222;
const EXECUTE: u32 = 0o111;
const SET_ID: u32 = 0o6000;
const STICKY: u32 = 0o1000;
/// Each class with the special bit that belongs to it.
const CLASSES: [(char, u32); 3] = [('u', 0o4700), ('g', 0o2070), ('o', 0o1007)];
const LETTERS: [(char, u32); 5] = [
    ('r', READ),
    ('w', WRITE),
    ('x', EXECUTE),
    ('s', SET_ID),
    ('t', STICKY),
];

/// Which permission bits to turn on or off. Bits outside `mask` keep their value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModeChange {
    mask: u32,
    bits: u32,
}

impl ModeChange {
    /// `bits` outside `mask` are ignored.
    pub fn new(mask: u32, bits: u32) -> Self {
        let mask = mask & ALL;
        Self {
            mask,
            bits: bits & mask,
        }
    }

    pub fn mask(self) -> u32 {
        self.mask
    }

    pub fn bits(self) -> u32 {
        self.bits
    }

    /// Reads chmod text. `None` when it is invalid or changes nothing.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let change = if text.starts_with(|c: char| c.is_digit(8)) {
            Self::parse_octal(text)?
        } else {
            Self::parse_textual(text)?
        };
        (change.mask != 0).then_some(change)
    }

    /// Up to four digits leave the set-ID and sticky bits alone unless they turn one on, so
    /// `755` keeps them. A fifth digit, as in `00755`, sets all twelve bits.
    fn parse_octal(text: &str) -> Option<Self> {
        if !text.chars().all(|c| c.is_digit(8)) {
            return None;
        }
        // Too many digits for a mode are fine as long as the extra ones are zeros.
        let digits = text.trim_start_matches('0');
        if digits.len() > 4 {
            return None;
        }
        let bits = if digits.is_empty() {
            0
        } else {
            u32::from_str_radix(digits, 8).ok()?
        };
        let whole = text.len() > 4 || bits & !0o777 != 0;
        Some(Self::new(if whole { ALL } else { 0o777 }, bits))
    }

    fn parse_textual(text: &str) -> Option<Self> {
        let mut change = Self::default();
        for clause in text.split(',') {
            let operators = clause.find(['+', '-', '='])?;
            let (who, mut rest) = clause.split_at(operators);
            let mut class = 0;
            for letter in who.chars() {
                class |= match letter {
                    'a' => ALL,
                    _ => CLASSES.iter().find(|(name, _)| *name == letter)?.1,
                };
            }
            if class == 0 {
                class = ALL;
            }
            while let Some(operator) = rest.chars().next() {
                rest = &rest[1..];
                let end = rest.find(['+', '-', '=']).unwrap_or(rest.len());
                let mut bits = 0;
                for letter in rest[..end].chars() {
                    bits |= LETTERS.iter().find(|(name, _)| *name == letter)?.1;
                }
                bits &= class;
                rest = &rest[end..];
                match operator {
                    '+' => {
                        change.mask |= bits;
                        change.bits |= bits;
                    }
                    '-' => {
                        change.mask |= bits;
                        change.bits &= !bits;
                    }
                    _ => {
                        change.mask |= class;
                        change.bits = change.bits & !class | bits;
                    }
                }
            }
        }
        Some(change)
    }

    /// The permission bits every one of `modes` agrees on; the others are left alone.
    pub fn common(modes: impl IntoIterator<Item = u32>) -> Self {
        modes
            .into_iter()
            .map(|mode| Self::new(ALL, mode))
            .reduce(|common, mode| Self::new(common.mask & !(common.bits ^ mode.bits), common.bits))
            .unwrap_or_default()
    }

    /// `mode` with this change made. Its file type bits stay.
    pub fn apply(self, mode: u32) -> u32 {
        mode & !self.mask | self.bits
    }
}

fn letters(bits: u32) -> String {
    LETTERS
        .iter()
        .filter(|(_, mask)| bits & mask != 0)
        .map(|(letter, _)| letter)
        .collect()
}

/// Text that [`ModeChange::parse`] reads back: all twelve bits as `00755`, otherwise a
/// textual change such as `u+rw,go+r`. Empty when nothing changes.
impl fmt::Display for ModeChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mask == ALL {
            return write!(f, "{:05o}", self.bits);
        }
        let changes = CLASSES.map(|(_, class)| {
            let mask = self.mask & class;
            let (on, off) = (letters(self.bits & mask), letters(!self.bits & mask));
            match (mask == class, on.is_empty(), off.is_empty()) {
                (true, ..) => format!("={on}"),
                (_, true, true) => String::new(),
                (_, false, true) => format!("+{on}"),
                (_, true, false) => format!("-{off}"),
                _ => format!("+{on}-{off}"),
            }
        });
        if changes[0] == changes[1] && changes[1] == changes[2] {
            return f.write_str(&changes[0]);
        }
        let mut separator = "";
        for ((name, _), change) in CLASSES.iter().zip(&changes) {
            if !change.is_empty() {
                write!(f, "{separator}{name}{change}")?;
                separator = ",";
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Option<(u32, u32)> {
        ModeChange::parse(text).map(|change| (change.mask(), change.bits()))
    }

    #[test]
    fn octal_text_keeps_special_bits_unless_it_names_them() {
        for (text, mask, bits) in [
            ("755", 0o777, 0o755),
            ("0755", 0o777, 0o755),
            ("00755", 0o7777, 0o755),
            ("4755", 0o7777, 0o4755),
            ("000000644", 0o7777, 0o644),
            ("0", 0o777, 0),
            ("00000", 0o7777, 0),
            (" 644 ", 0o777, 0o644),
        ] {
            assert_eq!(parsed(text), Some((mask, bits)), "{text}");
        }
        for text in ["", "8", "758", "10755", "75x", "755,u+x", "7 5"] {
            assert_eq!(parsed(text), None, "{text}");
        }
    }

    #[test]
    fn textual_changes_follow_chmod() {
        for (text, mask, bits) in [
            ("u+x", 0o100, 0o100),
            ("+x", 0o111, 0o111),
            ("a-w", 0o222, 0),
            ("u=rw,go=r", 0o7777, 0o644),
            ("go=", 0o3077, 0),
            ("u+rw-x", 0o700, 0o600),
            ("ug+s", 0o6000, 0o6000),
            ("+t", 0o1000, 0o1000),
            ("u+x,u-x", 0o100, 0),
        ] {
            assert_eq!(parsed(text), Some((mask, bits)), "{text}");
        }
        for text in [
            "u", "u+", "x", "u+q", "z+x", "u+x,", ",u+x", "u+t", "ü+x", "u+ü",
        ] {
            assert_eq!(parsed(text), None, "{text}");
        }
    }

    #[test]
    fn text_reads_back_as_the_same_change() {
        for (mask, bits, text) in [
            (0o7777, 0o755, "00755"),
            (0o7777, 0o2775, "02775"),
            (0o777, 0o644, "u+rw-x,g+r-wx,o+r-wx"),
            (0o111, 0o111, "+x"),
            (0o4700, 0o600, "u=rw"),
            (0, 0, ""),
        ] {
            assert_eq!(ModeChange::new(mask, bits).to_string(), text);
        }
        for mask in 1..=ALL {
            for bits in [0, mask, mask & 0o5252, mask & 0o2525, mask & 0o644] {
                let change = ModeChange::new(mask, bits);
                let text = change.to_string();
                assert_eq!(ModeChange::parse(&text), Some(change), "{text}");
            }
        }
    }

    #[test]
    fn common_bits_are_those_every_entry_shares() {
        assert_eq!(ModeChange::common([]), ModeChange::default());
        assert_eq!(ModeChange::common([0o100_644]).to_string(), "00644");
        let mixed = ModeChange::common([0o100_644, 0o040_755]);
        assert_eq!((mixed.mask(), mixed.bits()), (0o7666, 0o644));
        // A bit that differed once stays out, whatever later entries have.
        let three = ModeChange::common([0o644, 0o755, 0o644]);
        assert_eq!(three, mixed);
        // Nothing shared is not the same as nothing seen.
        assert_eq!(ModeChange::common([0, ALL, 0o644]).mask(), 0);
    }

    #[test]
    fn applying_changes_only_the_named_bits() {
        let change = ModeChange::parse("u+x,go-r").unwrap();
        assert_eq!(change.apply(0o102_644), 0o102_700);
        assert_eq!(ModeChange::parse("755").unwrap().apply(0o4644), 0o4755);
        assert_eq!(ModeChange::parse("00755").unwrap().apply(0o4644), 0o755);
    }
}
