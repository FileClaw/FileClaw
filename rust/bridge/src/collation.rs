//! The locale adapter for `fileclaw_core::sorting`: ICU4X collation and case mapping.
//!
//! QML compared names with `String.localeCompare` and `toLocaleLowerCase`, which use ICU with the
//! application's default locale. This reproduces them without a call into Qt per comparison.
//! Qt compares exact UTF-16 code units for the C locale, and so does this.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fileclaw_core::sorting::Collation;
use icu_casemap::CaseMapper;
use icu_collator::{Collator, CollatorBorrowed, options::CollatorOptions};
use icu_locale_core::{LanguageIdentifier, Locale};

pub struct LocaleCollation {
    /// None for the C locale.
    collator: Option<CollatorBorrowed<'static>>,
    language: LanguageIdentifier,
}

impl LocaleCollation {
    /// The collation for a Qt locale name such as "da_DK", "C" or "sr_Latn_RS". Shared per name.
    pub fn for_locale(name: &str) -> Arc<Self> {
        static CACHE: Mutex<Option<HashMap<String, Arc<LocaleCollation>>>> = Mutex::new(None);
        let mut cache = CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache
            .get_or_insert_with(HashMap::new)
            .entry(name.to_owned())
            .or_insert_with(|| Arc::new(Self::new(name)))
            .clone()
    }

    fn new(name: &str) -> Self {
        let c_locale = matches!(name, "" | "C" | "POSIX") || name.starts_with("C.");
        let locale = (!c_locale)
            .then(|| {
                // "en_US.UTF-8@euro" → "en-US"
                let tag = name
                    .split(['.', '@'])
                    .next()
                    .unwrap_or_default()
                    .replace('_', "-");
                Locale::try_from_str(&tag).ok()
            })
            .flatten();
        let collator = locale
            .as_ref()
            .and_then(|locale| Collator::try_new(locale.into(), CollatorOptions::default()).ok());
        let language = locale.map_or(LanguageIdentifier::UNKNOWN, |locale| locale.id);
        Self {
            collator: if c_locale {
                None
            } else {
                collator.or_else(root_collator)
            },
            language,
        }
    }
}

fn root_collator() -> Option<CollatorBorrowed<'static>> {
    Collator::try_new(Default::default(), CollatorOptions::default()).ok()
}

impl Collation for LocaleCollation {
    fn key(&self, text: &str) -> Vec<u8> {
        match &self.collator {
            Some(collator) => {
                let mut key = Vec::with_capacity(text.len() * 3 + 8);
                let Ok(()) = collator.write_sort_key_to(text, &mut key);
                key
            }
            // Big-endian UTF-16 bytes order like the code units themselves.
            None => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        }
    }

    fn lowercase(&self, text: &str) -> String {
        // Turkish and Azerbaijani lowercase "I" to dotless "ı".
        let dotless = matches!(self.language.language.as_str(), "tr" | "az");
        if text.is_ascii() && !dotless {
            return text.to_ascii_lowercase();
        }
        CaseMapper::new()
            .lowercase_to_string(text, &self.language)
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    fn compare(locale: &str, a: &str, b: &str) -> Ordering {
        let collation = LocaleCollation::for_locale(locale);
        collation.key(a).cmp(&collation.key(b))
    }

    #[test]
    fn locales_change_the_order() {
        // Danish sorts Å after Z; English sorts it with A.
        assert_eq!(compare("da_DK", "Åben", "Zebra"), Ordering::Greater);
        assert_eq!(compare("en_US", "Åben", "Zebra"), Ordering::Less);
        // Lowercase before uppercase at the tertiary level; case is secondary to letters.
        assert_eq!(compare("en_US", "file2", "File2"), Ordering::Less);
        assert_eq!(compare("en_US", "File2", "file3"), Ordering::Less);
    }

    #[test]
    fn the_c_locale_compares_code_units() {
        assert_eq!(compare("C", "B", "a"), Ordering::Less);
        assert_eq!(compare("C.UTF-8", "\u{1F600}", "\u{FF21}"), Ordering::Less);
        assert_eq!(compare("en_US.UTF-8", "B", "a"), Ordering::Greater);
    }

    #[test]
    fn lowercase_follows_the_locale() {
        assert_eq!(LocaleCollation::for_locale("tr_TR").lowercase("I"), "ı");
        assert_eq!(LocaleCollation::for_locale("tr_TR").lowercase("Iİ"), "ıi");
        assert_eq!(
            LocaleCollation::for_locale("en_US").lowercase("Iİ"),
            "ii\u{307}"
        );
    }
}
