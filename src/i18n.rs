//! Pila's own text in the user's language: its panels (the share picker, the
//! permission prompt, the quit dialog, the shortcuts cheatsheet, ...), the
//! window menu, its notifications and its tray icon. The log, `pila msg` and
//! the command line stay in English, and so do the details of a config error.
//!
//! The English text is the key (gettext's msgid), so English needs no
//! catalog and a text a catalog lacks shows in English. A text is marked
//! where it's written, as a literal: `tr` for one shown as it is, `tr_with`
//! for one with `{name}` placeholders, `tr_later` in a constant table whose
//! entries go through `tr` where they're shown. The tests extract those
//! literals into the template, `po/pila.pot`, and check each catalog against
//! it.
//!
//! Catalogs are gettext's `po/<language>.po`, embedded in the binary
//! (`CATALOGS`): a package installs nothing for them. Which one Pila uses is
//! what the locale variables ask for, read as the programs Pila starts get
//! them (`[environment]`'s first, `Config::variable`), at startup and again
//! on a reload that changes `[environment]`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// The embedded catalogs, by the language name locales use (`es`, `pt_BR`).
const CATALOGS: &[(&str, &str)] = &[
    ("es", include_str!("../po/es.po")),
    ("zh_CN", include_str!("../po/zh_CN.po")),
];

/// The catalogs parsed, in `CATALOGS`' order; parsed once, when a language
/// other than English is first chosen (`use_language`, at startup).
static PARSED: OnceLock<Vec<Catalog>> = OnceLock::new();

/// The catalog in use: its index in `CATALOGS` plus one; 0 is English.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

/// One language's translations, by their English text.
struct Catalog {
    messages: HashMap<String, String>,
}

impl Catalog {
    /// `language`'s `.po` file read (`locale::translations`). A file that
    /// doesn't parse is logged and translates nothing (a test checks the
    /// embedded ones parse).
    fn parse(language: &str, text: &str) -> Catalog {
        let messages = locale::translations(text).unwrap_or_else(|err| {
            tracing::warn!(language, %err, "can't read the translations");
            HashMap::new()
        });
        Catalog { messages }
    }

    fn get<'a>(&'a self, english: &'a str) -> &'a str {
        self.messages.get(english).map_or(english, String::as_str)
    }
}

fn parsed() -> &'static [Catalog] {
    PARSED.get_or_init(|| {
        CATALOGS
            .iter()
            .map(|(language, text)| Catalog::parse(language, text))
            .collect()
    })
}

/// `english` in the language in use.
pub fn tr(english: &'static str) -> &'static str {
    match ACTIVE.load(Ordering::Relaxed).checked_sub(1) {
        Some(index) => parsed().get(index).map_or(english, |c| c.get(english)),
        None => english,
    }
}

/// Every translation of the language in use (none in English): for the
/// panels to measure (`text::measure`).
pub fn translations() -> Vec<&'static str> {
    match ACTIVE.load(Ordering::Relaxed).checked_sub(1) {
        Some(index) => parsed().get(index).map_or_else(Vec::new, |c| {
            c.messages.values().map(String::as_str).collect()
        }),
        None => Vec::new(),
    }
}

/// `english` in the language in use, its `{name}` placeholders filled from
/// `args`. A translation keeps the placeholders, in the order its language
/// needs.
pub fn tr_with(english: &'static str, args: &[(&str, &str)]) -> String {
    fill(tr(english), args)
}

/// Marks `english` for translation where it can't be translated yet, in a
/// constant table: where it's shown, it goes through `tr`.
pub const fn tr_later(english: &'static str) -> &'static str {
    english
}

/// Uses the language the locale variables ask for, read through `var` (as
/// Pila's programs get them: `Config::variable`). Whether it changed.
pub fn use_language(var: impl Fn(&str) -> Option<String>) -> bool {
    let wanted = wanted(&var);
    let available: Vec<&str> = CATALOGS.iter().map(|(language, _)| *language).collect();
    let chosen = choose(&wanted, &available);
    if chosen.is_some() {
        parsed();
    }
    let active = chosen.map_or(0, |index| index + 1);
    let changed = ACTIVE.swap(active, Ordering::Relaxed) != active;
    if changed {
        let language = chosen.map_or("en", |index| available[index]);
        tracing::info!(language, ?wanted, "language of Pila's own text");
    }
    changed
}

/// Which language and catalog to use (`locale::wanted`, `locale::choose`),
/// how a `.po` file is read and placeholders filled: shared with
/// pila-settings.
mod locale;
use locale::{choose, fill, wanted};

#[cfg(test)]
mod extract;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    // The template and the catalogs against the code.

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    /// The texts marked in `src/`, each with the files it's in and its notes
    /// to translators.
    fn marked() -> BTreeMap<String, extract::Found> {
        extract::marked_under(&root(), &root().join("src"))
    }

    fn template(texts: &BTreeMap<String, extract::Found>) -> String {
        extract::template(
            "# The texts Pila shows, to translate into po/<language>.po.\n\
             # Written by the tests: PILA_UPDATE_POT=1 cargo test --lib i18n\n\
             # A {name} in braces is filled in by Pila: keep it as it is.\n",
            "pila",
            texts,
        )
    }

    fn catalogs(dir: &std::path::Path) -> extract::Catalogs<'_> {
        extract::Catalogs {
            dir,
            shown: "po",
            template: "pila.pot",
            update: "PILA_UPDATE_POT=1 cargo test --lib i18n",
            embedded: CATALOGS,
        }
    }

    #[test]
    fn the_template_has_every_text_the_code_marks() {
        let texts = marked();
        assert!(texts.contains_key("Quit Pila?"), "{texts:?}");
        catalogs(&root().join("po")).check_template(&texts, &template(&texts));
    }

    /// The desktop entries the packages install speak each language their
    /// program's catalogs do: their comment and keywords, which login screens
    /// and launchers show. A name stays as it is: Pila is Pila.
    #[test]
    fn the_desktop_entries_speak_the_catalogs_languages() {
        for (entry, po) in [
            ("resources/session/pila.desktop", "po"),
            (
                "resources/settings/io.github.igalmarino.pila.Settings.desktop",
                "settings/po",
            ),
        ] {
            let text = std::fs::read_to_string(root().join(entry)).unwrap();
            let languages: Vec<String> = std::fs::read_dir(root().join(po))
                .unwrap()
                .map(|file| file.unwrap().path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "po"))
                .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
                .collect();
            assert!(!languages.is_empty(), "{po}");
            let has = |key: &str| {
                text.lines()
                    .any(|line| line.starts_with(&format!("{key}=")))
            };
            for key in ["Comment", "Keywords"].into_iter().filter(|key| has(key)) {
                for language in &languages {
                    assert!(
                        has(&format!("{key}[{language}]")),
                        "{entry}: no {key}[{language}], as {po}/{language}.po has"
                    );
                }
            }
        }
    }

    #[test]
    fn every_catalog_is_embedded_and_parses() {
        catalogs(&root().join("po")).check_embedded();
    }

    /// A catalog's texts are the code's, and each translation keeps its
    /// text's placeholders.
    #[test]
    fn every_catalog_translates_only_the_codes_texts_with_their_placeholders() {
        catalogs(&root().join("po")).check_translations(&marked());
    }
}
