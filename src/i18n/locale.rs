//! What Pila (`src/i18n.rs`) and pila-settings (`settings/app/src/i18n.rs`,
//! which includes this file) share of their text's language: the catalog the
//! locale variables ask for, chosen as gettext would, and a `.po` file's
//! translations. Only the standard library and polib: pila-settings doesn't
//! link Pila.

use std::collections::HashMap;

/// The languages the locale asks for, in order, as gettext reads them: the
/// locale for messages is the first of `LC_ALL`, `LC_MESSAGES` and `LANG`
/// set; `LANGUAGE`'s list comes before it unless that locale is C (or
/// POSIX), which is English whatever `LANGUAGE` says.
pub fn wanted(var: &impl Fn(&str) -> Option<String>) -> Vec<String> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    let Some(locale) = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(set) else {
        return Vec::new();
    };
    if is_c(&locale) {
        return Vec::new();
    }
    let mut wanted: Vec<String> = set("LANGUAGE")
        .map(|list| {
            list.split(':')
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    wanted.push(locale);
    wanted
}

fn is_c(locale: &str) -> bool {
    let name = locale.split(['.', '@']).next().unwrap_or(locale);
    name == "C" || name == "POSIX"
}

/// The catalog for the first language of `wanted` that has one: `es_AR`
/// takes `es_AR`'s, else `es`'s (its codeset and modifier left out, as in
/// `es_AR.UTF-8@euro`). English is built in: reaching it ends the search,
/// with `None`, as does a C locale.
pub fn choose(wanted: &[String], available: &[&str]) -> Option<usize> {
    for language in wanted {
        let name = language.split(['.', '@']).next().unwrap_or(language);
        let base = name.split('_').next().unwrap_or(name);
        if base == "en" || is_c(name) {
            return None;
        }
        let found = available
            .iter()
            .position(|a| *a == name)
            .or_else(|| available.iter().position(|a| *a == base));
        if found.is_some() {
            return found;
        }
    }
    None
}

/// The translated entries of a `.po` file, by their English text: not the
/// fuzzy ones (gettext leaves those out too), nor any left empty. What to do
/// with a file that doesn't parse is the caller's (a test checks the
/// embedded ones parse).
pub fn translations(text: &str) -> Result<HashMap<String, String>, polib::po_file::POParseError> {
    let catalog = polib::po_file::parse_from_reader(text.as_bytes())?;
    Ok(catalog
        .messages()
        .filter(|m| m.is_singular() && m.is_translated() && !m.is_fuzzy())
        .filter(|m| !m.msgid().is_empty())
        .filter_map(|m| Some((m.msgid().to_string(), m.msgstr().ok()?.to_string())))
        .filter(|(_, translation)| !translation.is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(pairs: &[(&str, &str)]) -> Option<&'static str> {
        const AVAILABLE: &[&str] = &["es", "pt_BR", "pt"];
        let var = |name: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.to_string())
        };
        choose(&wanted(&var), AVAILABLE).map(|i| AVAILABLE[i])
    }

    #[test]
    fn the_locale_picks_the_language() {
        assert_eq!(chosen(&[("LANG", "es_AR.UTF-8")]), Some("es"));
        assert_eq!(chosen(&[("LANG", "es_ES.UTF-8@euro")]), Some("es"));
        assert_eq!(chosen(&[("LANG", "pt_BR.UTF-8")]), Some("pt_BR"));
        assert_eq!(chosen(&[("LANG", "pt_PT.UTF-8")]), Some("pt"));
        assert_eq!(chosen(&[("LANG", "de_DE.UTF-8")]), None);
        assert_eq!(chosen(&[]), None);
    }

    #[test]
    fn lc_all_and_lc_messages_come_before_lang() {
        let lang = ("LANG", "de_DE.UTF-8");
        assert_eq!(chosen(&[lang, ("LC_MESSAGES", "es_MX.UTF-8")]), Some("es"));
        assert_eq!(
            chosen(&[lang, ("LC_MESSAGES", "es_MX.UTF-8"), ("LC_ALL", "C")]),
            None
        );
        assert_eq!(
            chosen(&[("LANG", "es_ES.UTF-8"), ("LC_ALL", "")]),
            Some("es")
        );
    }

    #[test]
    fn language_lists_fallbacks_unless_the_locale_is_c() {
        let list = ("LANGUAGE", "fr:pt_BR:es");
        assert_eq!(chosen(&[list, ("LANG", "de_DE.UTF-8")]), Some("pt_BR"));
        assert_eq!(chosen(&[list, ("LANG", "C.UTF-8")]), None);
        assert_eq!(chosen(&[list, ("LANG", "POSIX")]), None);
        assert_eq!(chosen(&[list]), None, "no locale at all is C");
        // English is built in: listed first, it wins over a catalog.
        let english_first = ("LANGUAGE", "en_GB:es");
        assert_eq!(chosen(&[english_first, ("LANG", "es_ES.UTF-8")]), None);
    }

    #[test]
    fn a_catalog_skips_fuzzy_and_empty_entries() {
        let translations = translations(
            "msgid \"\"\nmsgstr \"Content-Type: text/plain; charset=UTF-8\\n\"\n\n\
             msgid \"Quit\"\nmsgstr \"Salir\"\n\n\
             #, fuzzy\nmsgid \"Cancel\"\nmsgstr \"Cancelado\"\n\n\
             msgid \"Save\"\nmsgstr \"\"\n",
        )
        .unwrap();
        assert_eq!(
            translations,
            HashMap::from([("Quit".to_string(), "Salir".to_string())])
        );
    }
}
