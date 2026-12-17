//! The app's text in the user's language, as Pila's own (`src/i18n.rs` in
//! the compositor): the English text is the key (gettext's msgid), catalogs
//! are gettext's `settings/po/<language>.po`, embedded, and the language is
//! the one the locale variables ask for.
//!
//! A text is marked where it's written, as a literal: `tr` for one shown as
//! it is, `tr_with` for one with `{name}` placeholders, `tr_later` in a
//! constant. The model's texts (the config's keys and words, `schema`; what
//! actions do, `actions`) go through `tr` too, and the template lists them
//! with the marked ones: `PILA_UPDATE_POT=1 cargo test --manifest-path settings/Cargo.toml -p pila-settings i18n`
//! writes `settings/po/pila-settings.pot`.

use std::{collections::HashMap, sync::OnceLock};

/// The embedded catalogs, by the language name locales use (`es`, `pt_BR`).
const CATALOGS: &[(&str, &str)] = &[
    ("es", include_str!("../../po/es.po")),
    ("zh_CN", include_str!("../../po/zh_CN.po")),
];

/// The catalog in use, if a language other than English is.
static ACTIVE: OnceLock<Option<HashMap<String, String>>> = OnceLock::new();

fn active() -> Option<&'static HashMap<String, String>> {
    ACTIVE
        .get_or_init(|| {
            let var = |name: &str| std::env::var(name).ok();
            let wanted = wanted(&var);
            let available: Vec<&str> = CATALOGS.iter().map(|(name, _)| *name).collect();
            choose(&wanted, &available)
                .map(|index| locale::translations(CATALOGS[index].1).unwrap_or_default())
        })
        .as_ref()
}

/// `text` in the user's language.
pub fn tr(text: &str) -> String {
    active()
        .and_then(|catalog| catalog.get(text))
        .cloned()
        .unwrap_or_else(|| text.to_string())
}

/// Marks `text` for translation where it can't be translated yet, in a
/// constant table: where it's shown, it goes through `tr`.
pub const fn tr_later(text: &'static str) -> &'static str {
    text
}

/// `text` in the user's language, its `{name}` placeholders filled in
/// (`locale::fill`).
pub fn tr_with(text: &str, values: &[(&str, &str)]) -> String {
    fill(&tr(text), values)
}

/// Which language and catalog to use, how a `.po` file is read and
/// placeholders filled: Pila's own (`src/i18n/locale.rs`).
#[path = "../../../src/i18n/locale.rs"]
mod locale;
use locale::{choose, fill, wanted};

/// What finds the marked texts, Pila's own.
#[cfg(test)]
#[path = "../../../src/i18n/extract.rs"]
mod extract;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
    };

    use pila_settings_model::{actions, schema};

    /// `settings/`.
    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    /// Every text the app shows, by the files it's in: those marked in the
    /// app's code, and the model's.
    fn texts() -> BTreeMap<String, extract::Found> {
        let mut texts = extract::marked_under(&root(), &root().join("app/src"));
        let mut add = |text: String, file: &str| extract::add(&mut texts, text, file, None);
        for table in schema::TABLES {
            for key in table.keys {
                add(key.label.to_string(), "model/src/schema.rs");
                if let schema::Kind::Choice(words) = key.kind {
                    for word in words {
                        add(crate::rows::word_text(word), "model/src/schema.rs");
                    }
                }
            }
        }
        for (_, text) in actions::CHOICES {
            add(text.to_string(), "model/src/actions.rs");
        }
        for text in actions::TEMPLATES {
            add(text.to_string(), "model/src/actions.rs");
        }
        texts
    }

    fn catalogs(dir: &Path) -> extract::Catalogs<'_> {
        extract::Catalogs {
            dir,
            shown: "settings/po",
            template: "pila-settings.pot",
            update: "PILA_UPDATE_POT=1 cargo test --manifest-path settings/Cargo.toml -p pila-settings i18n",
            embedded: CATALOGS,
        }
    }

    fn template(texts: &BTreeMap<String, extract::Found>) -> String {
        extract::template(
            "# The texts pila-settings shows, to translate into settings/po/<language>.po.\n\
             # Written by the tests: PILA_UPDATE_POT=1 cargo test --manifest-path settings/Cargo.toml -p pila-settings i18n\n\
             # A {name} in braces is filled in by the app: keep it as it is.\n",
            "pila-settings",
            texts,
        )
    }

    #[test]
    fn the_template_has_every_text_the_app_shows() {
        let texts = texts();
        for marked in [
            "Shortcuts",
            "Window rules",
            "Open a terminal",
            "Run {command}",
        ] {
            assert!(texts.contains_key(marked), "{marked}");
        }
        assert!(
            texts[", "]
                .notes
                .iter()
                .any(|note| note.starts_with("Translators:")),
            "the list separator says to translators what it is"
        );
        catalogs(&root().join("po")).check_template(&texts, &template(&texts));
    }

    #[test]
    fn every_catalog_is_embedded_and_parses() {
        catalogs(&root().join("po")).check_embedded();
    }

    /// A catalog's texts are the app's, each translated (here, unlike
    /// Pila's: the app is small enough to keep whole), with its text's
    /// placeholders.
    #[test]
    fn every_catalog_translates_the_apps_texts_with_their_placeholders() {
        let code = texts();
        for (language, catalog) in catalogs(&root().join("po")).check_translations(&code) {
            let untranslated: Vec<&String> = code
                .keys()
                .filter(|id| {
                    !catalog
                        .messages()
                        .any(|m| m.msgid() == id.as_str() && m.is_translated() && !m.is_fuzzy())
                })
                .collect();
            assert!(
                untranslated.is_empty(),
                "settings/po/{language}.po leaves texts in English: {untranslated:?}"
            );
        }
    }

    /// A value that holds braces stays as it is: a file or command named
    /// `{name}` isn't filled in again by the next placeholder.
    #[test]
    fn placeholders_are_filled_once() {
        assert_eq!(
            tr_with(
                "Run {command} from {file}",
                &[("command", "{file}"), ("file", "a.toml")]
            ),
            "Run {file} from a.toml"
        );
    }

    #[test]
    fn placeholders_are_filled_in() {
        assert_eq!(
            tr_with("Set in {file}", &[("file", "a.toml")]),
            "Set in a.toml"
        );
    }
}
