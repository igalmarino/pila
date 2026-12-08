//! The app's text in the user's language, as Pila's own (`src/i18n.rs` in
//! the compositor): the English text is the key (gettext's msgid), catalogs
//! are gettext's `settings/po/<language>.po`, embedded, and the language is
//! the one the locale variables ask for.
//!
//! A text is marked where it's written, as a literal: `tr` for one shown as
//! it is, `tr_with` for one with `{name}` placeholders. The labels of the
//! config's keys and words come from the model's `schema` and go through
//! `tr` too.

use std::{collections::HashMap, sync::OnceLock};

/// The embedded catalogs, by the language name locales use (`es`, `pt_BR`).
const CATALOGS: &[(&str, &str)] = &[];

/// The catalog in use, if a language other than English is.
static ACTIVE: OnceLock<Option<HashMap<String, String>>> = OnceLock::new();

fn active() -> Option<&'static HashMap<String, String>> {
    ACTIVE
        .get_or_init(|| {
            let var = |name: &str| std::env::var(name).ok();
            let wanted = wanted(&var);
            let available: Vec<&str> = CATALOGS.iter().map(|(name, _)| *name).collect();
            choose(&wanted, &available).map(|index| parse(CATALOGS[index].1))
        })
        .as_ref()
}

/// The translated entries of a `.po` file: not the fuzzy ones, nor any left
/// empty.
fn parse(text: &str) -> HashMap<String, String> {
    let Ok(catalog) = polib::po_file::parse_from_reader(text.as_bytes()) else {
        return HashMap::new();
    };
    catalog
        .messages()
        .filter(|m| m.is_singular() && m.is_translated() && !m.is_fuzzy())
        .filter(|m| !m.msgid().is_empty())
        .filter_map(|m| Some((m.msgid().to_string(), m.msgstr().ok()?.to_string())))
        .filter(|(_, translated)| !translated.is_empty())
        .collect()
}

/// `text` in the user's language.
pub fn tr(text: &str) -> String {
    active()
        .and_then(|catalog| catalog.get(text))
        .cloned()
        .unwrap_or_else(|| text.to_string())
}

/// `text` in the user's language, its `{name}` placeholders filled in.
pub fn tr_with(text: &str, values: &[(&str, &str)]) -> String {
    let mut text = tr(text);
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// The languages the locale asks for, in order, as gettext reads them.
fn wanted(var: &impl Fn(&str) -> Option<String>) -> Vec<String> {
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

/// The catalog for the first language of `wanted` that has one; English
/// ends the search.
fn choose(wanted: &[String], available: &[&str]) -> Option<usize> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_locale_chooses_the_catalog_as_gettext_would() {
        let available = ["es", "zh_CN"];
        let pick = |vars: &[(&str, &str)]| {
            let var = |name: &str| {
                vars.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| v.to_string())
            };
            choose(&wanted(&var), &available)
        };
        assert_eq!(pick(&[("LANG", "es_AR.UTF-8")]), Some(0));
        assert_eq!(pick(&[("LANG", "zh_CN.UTF-8")]), Some(1));
        assert_eq!(pick(&[("LANG", "de_DE.UTF-8")]), None);
        assert_eq!(pick(&[("LANG", "C"), ("LANGUAGE", "es")]), None);
        assert_eq!(pick(&[("LANG", "de_DE"), ("LANGUAGE", "en:es")]), None);
        assert_eq!(pick(&[("LC_ALL", "es_ES"), ("LANG", "zh_CN")]), Some(0));
    }

    #[test]
    fn placeholders_are_filled_in() {
        assert_eq!(
            tr_with("Set in {file}", &[("file", "a.toml")]),
            "Set in a.toml"
        );
    }
}
