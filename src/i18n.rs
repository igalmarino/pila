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

/// `template` with each `{name}` of `args` replaced by its value, in one
/// pass (a value holding braces stays as it is); any other brace is kept.
fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after.find('}').and_then(|close| {
            let name = &after[..close];
            let (_, value) = args.iter().find(|(n, _)| *n == name)?;
            Some((value, close))
        });
        match value {
            Some((value, close)) => {
                out.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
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

/// Which language and catalog to use (`locale::wanted`, `locale::choose`)
/// and how a `.po` file is read: shared with pila-settings.
mod locale;
use locale::{choose, wanted};

#[cfg(test)]
mod extract;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    #[test]
    fn placeholders_are_filled_once_and_other_braces_kept() {
        assert_eq!(
            fill("Share with {app}", &[("app", "Firefox")]),
            "Share with Firefox"
        );
        assert_eq!(fill("{b} then {a}", &[("a", "1"), ("b", "2")]), "2 then 1");
        assert_eq!(fill("{app}", &[("app", "{app}")]), "{app}");
        assert_eq!(fill("{x} {y", &[("y", "?")]), "{x} {y");
    }

    // The template and the catalogs against the code.

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    /// Where a text is, and what a comment says of it to translators.
    #[derive(Debug, Default)]
    struct Found {
        files: BTreeSet<String>,
        notes: BTreeSet<String>,
    }

    /// The texts marked in `src/` (`extract::marked_in`), each with the files
    /// it's in and its notes to translators.
    fn marked() -> BTreeMap<String, Found> {
        let mut files = Vec::new();
        rust_files(&root().join("src"), &mut files);
        files.sort();
        let mut texts: BTreeMap<String, Found> = BTreeMap::new();
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            let name = file.strip_prefix(root()).unwrap().display().to_string();
            for marked in extract::marked_in(&source) {
                let found = texts.entry(marked.text).or_default();
                found.files.insert(name.clone());
                found.notes.extend(marked.note);
            }
        }
        texts
    }

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    fn po_escape(text: &str) -> String {
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\t', "\\t")
    }

    fn template(texts: &BTreeMap<String, Found>) -> String {
        let mut pot = String::from(
            "# The texts Pila shows, to translate into po/<language>.po.\n\
             # Written by the tests: PILA_UPDATE_POT=1 cargo test --lib i18n\n\
             # A {name} in braces is filled in by Pila: keep it as it is.\n\
             msgid \"\"\n\
             msgstr \"\"\n\
             \"Project-Id-Version: pila\\n\"\n\
             \"MIME-Version: 1.0\\n\"\n\
             \"Content-Type: text/plain; charset=UTF-8\\n\"\n\
             \"Content-Transfer-Encoding: 8bit\\n\"\n",
        );
        for (text, found) in texts {
            pot.push('\n');
            for note in &found.notes {
                pot.push_str(&format!("#. {note}\n"));
            }
            let files: Vec<&str> = found.files.iter().map(String::as_str).collect();
            pot.push_str(&format!(
                "#: {}\nmsgid \"{}\"\nmsgstr \"\"\n",
                files.join(" "),
                po_escape(text)
            ));
        }
        pot
    }

    fn msgids(catalog: &polib::catalog::Catalog) -> BTreeSet<String> {
        catalog
            .messages()
            .map(|m| m.msgid().to_string())
            .filter(|id| !id.is_empty())
            .collect()
    }

    fn placeholders(text: &str) -> BTreeSet<&str> {
        text.split('{')
            .skip(1)
            .filter_map(|after| after.split_once('}').map(|(name, _)| name))
            .filter(|name| name.chars().all(|c| c.is_alphanumeric() || c == '_'))
            .collect()
    }

    #[test]
    fn the_template_has_every_text_the_code_marks() {
        let texts = marked();
        assert!(texts.contains_key("Quit Pila?"), "{texts:?}");
        let path = root().join("po/pila.pot");
        let expected = template(&texts);
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        if current == expected {
            return;
        }
        if std::env::var_os("PILA_UPDATE_POT").is_some() {
            std::fs::write(&path, expected).unwrap();
            return;
        }
        let pot = polib::po_file::parse_from_reader(current.as_bytes()).unwrap();
        let listed = msgids(&pot);
        let code: BTreeSet<String> = texts.keys().cloned().collect();
        panic!(
            "po/pila.pot isn't the code's texts: write it again with \
             `PILA_UPDATE_POT=1 cargo test --lib i18n`.\n\
             In the code only: {:?}\nIn the template only: {:?}",
            code.difference(&listed).collect::<Vec<_>>(),
            listed.difference(&code).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn every_catalog_is_embedded_and_parses() {
        let mut files: Vec<String> = std::fs::read_dir(root().join("po"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "po"))
            .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        files.sort();
        let mut embedded: Vec<String> = CATALOGS.iter().map(|(l, _)| l.to_string()).collect();
        embedded.sort();
        assert_eq!(files, embedded, "po/*.po and `CATALOGS`");
        for (language, text) in CATALOGS {
            let catalog = polib::po_file::parse_from_reader(text.as_bytes());
            assert!(catalog.is_ok(), "{language}: {:?}", catalog.err());
        }
    }

    /// A catalog's texts are the code's (one the code dropped or changed
    /// fails here, not silently), and each translation keeps its text's
    /// placeholders.
    #[test]
    fn every_catalog_translates_only_the_codes_texts_with_their_placeholders() {
        let code = marked();
        for (language, text) in CATALOGS {
            let catalog = polib::po_file::parse_from_reader(text.as_bytes()).unwrap();
            let stale: Vec<String> = msgids(&catalog)
                .into_iter()
                .filter(|id| !code.contains_key(id))
                .collect();
            assert!(
                stale.is_empty(),
                "po/{language}.po has texts the code no longer shows (merge the \
                 template into it: msgmerge -U po/{language}.po po/pila.pot): {stale:?}"
            );
            for message in catalog.messages().filter(|m| m.is_translated()) {
                let Ok(translation) = message.msgstr() else {
                    continue;
                };
                assert_eq!(
                    placeholders(message.msgid()),
                    placeholders(translation),
                    "po/{language}.po: {:?} → {translation:?}",
                    message.msgid()
                );
            }
        }
    }
}
