//! Which interface language to use. English is built in; others come with a
//! translation file named `fileclaw_<code>.qm`.

pub const ENGLISH: &str = "en_US";

/// The language code in a translation file name, such as "de" in
/// "fileclaw_de.qm".
pub fn code_of(file: &str) -> Option<&str> {
    file.strip_prefix("fileclaw_")?
        .strip_suffix(".qm")
        .filter(|code| !code.is_empty())
}

/// The translation to install for `setting`, as Settings → Language stores
/// it: empty for the system language, else a locale name such as "de_DE".
/// `None` means English. With the system language, the first of the system's
/// languages that has a translation wins, unless English comes first.
pub fn choose(setting: &str, codes: &[String], system: &[String]) -> Option<String> {
    if !setting.is_empty() {
        return codes.iter().find(|code| *code == setting).cloned();
    }
    for wanted in system {
        let language = wanted.split('_').next().unwrap_or_default();
        if let Some(code) = codes
            .iter()
            .find(|code| *code == wanted || *code == language)
        {
            return Some(code.clone());
        }
        if wanted.starts_with("en") {
            return None;
        }
    }
    None
}

/// The codes Settings → Language offers, English first.
pub fn offered(codes: &[String]) -> Vec<String> {
    std::iter::once(ENGLISH.to_owned())
        .chain(codes.iter().filter(|code| *code != ENGLISH).cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn reads_codes_from_file_names() {
        assert_eq!(code_of("fileclaw_de.qm"), Some("de"));
        assert_eq!(code_of("fileclaw_pt_BR.qm"), Some("pt_BR"));
        assert_eq!(code_of("fileclaw_.qm"), None);
        assert_eq!(code_of("other_de.qm"), None);
    }

    #[test]
    fn a_saved_language_needs_a_translation() {
        let codes = list(&["de", "fr"]);
        assert_eq!(choose("fr", &codes, &[]), Some("fr".into()));
        assert_eq!(choose("it", &codes, &list(&["de_DE"])), None);
    }

    #[test]
    fn the_system_language_matches_by_language_too() {
        let codes = list(&["de", "pt_BR"]);
        assert_eq!(
            choose("", &codes, &list(&["de_AT", "en_US"])),
            Some("de".into())
        );
        assert_eq!(choose("", &codes, &list(&["pt_BR"])), Some("pt_BR".into()));
        assert_eq!(
            choose("", &codes, &list(&["it_IT", "de_DE"])),
            Some("de".into())
        );
    }

    #[test]
    fn english_first_in_the_system_list_wins() {
        let codes = list(&["de"]);
        assert_eq!(choose("", &codes, &list(&["en_GB", "de_DE"])), None);
    }

    #[test]
    fn english_is_offered_first_and_once() {
        assert_eq!(offered(&list(&["de", "en_US"])), list(&["en_US", "de"]));
    }
}
