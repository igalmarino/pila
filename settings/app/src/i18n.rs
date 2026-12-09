//! The app's text in the user's language, as Pila's own (`src/i18n.rs` in
//! the compositor): the English text is the key (gettext's msgid), catalogs
//! are gettext's `settings/po/<language>.po`, embedded, and the language is
//! the one the locale variables ask for.
//!
//! A text is marked where it's written, as a literal: `tr` for one shown as
//! it is, `tr_with` for one with `{name}` placeholders, `tr_later` in a
//! constant. The model's texts (the config's keys and words, `schema`; what
//! actions do, `actions`) go through `tr` too, and the template lists them
//! with the marked ones: `PILA_UPDATE_POT=1 cargo test -p pila-settings i18n`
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

/// Marks `text` for translation where it can't be translated yet, in a
/// constant table: where it's shown, it goes through `tr`.
pub const fn tr_later(text: &'static str) -> &'static str {
    text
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

    use std::{
        collections::{BTreeMap, BTreeSet},
        path::{Path, PathBuf},
    };

    use pila_settings_model::{actions, schema};

    /// `settings/`.
    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    /// Where a text is, and what a comment says of it to translators.
    #[derive(Default)]
    struct Found {
        files: BTreeSet<String>,
        notes: BTreeSet<String>,
    }

    /// Every text the app shows, by the files it's in: those marked in the
    /// app's code, and the model's.
    fn texts() -> BTreeMap<String, Found> {
        let mut texts: BTreeMap<String, Found> = BTreeMap::new();
        let mut add = |text: String, file: &str, note: Option<String>| {
            let found = texts.entry(text).or_default();
            found.files.insert(file.to_string());
            found.notes.extend(note);
        };
        let mut files = Vec::new();
        rust_files(&root().join("app/src"), &mut files);
        files.sort();
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            let name = file.strip_prefix(root()).unwrap().display().to_string();
            for (text, note) in marked_in(&source) {
                add(text, &name, note);
            }
        }
        for table in schema::TABLES {
            for key in table.keys {
                add(key.label.to_string(), "model/src/schema.rs", None);
                if let schema::Kind::Choice(words) = key.kind {
                    for word in words {
                        add(crate::rows::word_text(word), "model/src/schema.rs", None);
                    }
                }
            }
        }
        for (_, text) in actions::CHOICES {
            add(text.to_string(), "model/src/actions.rs", None);
        }
        for text in actions::TEMPLATES {
            add(text.to_string(), "model/src/actions.rs", None);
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

    /// The texts marked in a file's code (before its tests), each with what
    /// a comment starting `Translators:` just above its line says, as
    /// xgettext's `--add-comments=Translators:` takes: for a text that says
    /// little on its own, like a list's separator.
    fn marked_in(source: &str) -> Vec<(String, Option<String>)> {
        let mut code = String::new();
        let mut notes = BTreeMap::new();
        let mut comment: Vec<&str> = Vec::new();
        for (line, text) in source
            .lines()
            .take_while(|line| line.trim() != "#[cfg(test)]")
            .enumerate()
        {
            // Comments are left out of the code, but their lines kept, so a
            // text's line is the source's.
            if let Some(said) = text.trim_start().strip_prefix("//") {
                comment.push(said.trim_start_matches(['/', '!']).trim());
                code.push('\n');
                continue;
            }
            if let Some(start) = comment
                .iter()
                .position(|said| said.starts_with("Translators:"))
            {
                notes.insert(line, comment[start..].join(" "));
            }
            comment.clear();
            code.push_str(text);
            code.push('\n');
        }
        literals_marked(&code)
            .into_iter()
            .map(|(at, text)| {
                let line = code[..at].matches('\n').count();
                (text, notes.get(&line).cloned())
            })
            .collect()
    }

    /// The marked literals, with where their marker is in the code.
    fn literals_marked(code: &str) -> Vec<(usize, String)> {
        let mut found = Vec::new();
        for marker in ["tr(", "tr_with(", "tr_later("] {
            for (at, _) in code.match_indices(marker) {
                let before = code[..at].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let rest = code[at + marker.len()..].trim_start();
                if let Some(literal) = rest.strip_prefix('"') {
                    found.push((at, unescape(literal)));
                }
            }
        }
        found.sort();
        found
    }

    /// A Rust string literal's text, from after its opening quote.
    fn unescape(literal: &str) -> String {
        let mut text = String::new();
        let mut chars = literal.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '"' => return text,
                '\\' => match chars.next() {
                    Some('n') => text.push('\n'),
                    Some('"') => text.push('"'),
                    Some('\\') => text.push('\\'),
                    Some('\'') => text.push('\''),
                    Some('u') => {
                        let code: String = chars
                            .by_ref()
                            .skip_while(|c| *c == '{')
                            .take_while(|c| *c != '}')
                            .collect();
                        let code = u32::from_str_radix(&code, 16).unwrap();
                        text.push(char::from_u32(code).unwrap());
                    }
                    Some('\n') => {
                        while chars.peek().is_some_and(|c| c.is_whitespace()) {
                            chars.next();
                        }
                    }
                    other => panic!("an escape the extraction doesn't know: \\{other:?}"),
                },
                c => text.push(c),
            }
        }
        panic!("a marked literal that doesn't end: {literal}");
    }

    fn po_escape(text: &str) -> String {
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    }

    fn template(texts: &BTreeMap<String, Found>) -> String {
        let mut pot = String::from(
            "# The texts pila-settings shows, to translate into settings/po/<language>.po.\n\
             # Written by the tests: PILA_UPDATE_POT=1 cargo test -p pila-settings i18n\n\
             # A {name} in braces is filled in by the app: keep it as it is.\n\
             msgid \"\"\n\
             msgstr \"\"\n\
             \"Project-Id-Version: pila-settings\\n\"\n\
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
        let path = root().join("po/pila-settings.pot");
        let expected = template(&texts);
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        if current == expected {
            return;
        }
        if std::env::var_os("PILA_UPDATE_POT").is_some() {
            std::fs::write(&path, expected).unwrap();
            return;
        }
        let listed = polib::po_file::parse_from_reader(current.as_bytes())
            .map(|pot| msgids(&pot))
            .unwrap_or_default();
        let code: BTreeSet<String> = texts.keys().cloned().collect();
        panic!(
            "settings/po/pila-settings.pot isn't the app's texts: write it again with \
             `PILA_UPDATE_POT=1 cargo test -p pila-settings i18n`.\n\
             In the app only: {:?}\nIn the template only: {:?}",
            code.difference(&listed).collect::<Vec<_>>(),
            listed.difference(&code).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn a_translators_comment_goes_with_the_text_on_the_line_after_it() {
        let source = "// Translators: between two items\n\
                      // of a list.\n\
                      const A: &str = tr_later(\", \");\n\
                      // Translators: not for B, a line comes between.\n\
                      let x = 1;\n\
                      let b = tr(\"B\");\n\
                      /// A doc comment, not to translators.\n\
                      let c = tr_with(\n    \"C {n}\",\n    &[]);\n";
        assert_eq!(
            marked_in(source),
            [
                (
                    ", ".to_string(),
                    Some("Translators: between two items of a list.".to_string())
                ),
                ("B".to_string(), None),
                ("C {n}".to_string(), None),
            ]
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
        assert_eq!(files, embedded, "settings/po/*.po and `CATALOGS`");
        for (language, text) in CATALOGS {
            let catalog = polib::po_file::parse_from_reader(text.as_bytes());
            assert!(catalog.is_ok(), "{language}: {:?}", catalog.err());
        }
    }

    /// A catalog's texts are the app's (one the app dropped or changed fails
    /// here, not silently), each translated, with its text's placeholders.
    #[test]
    fn every_catalog_translates_the_apps_texts_with_their_placeholders() {
        let code = texts();
        for (language, text) in CATALOGS {
            let catalog = polib::po_file::parse_from_reader(text.as_bytes()).unwrap();
            let ids = msgids(&catalog);
            let stale: Vec<&String> = ids.iter().filter(|id| !code.contains_key(*id)).collect();
            assert!(
                stale.is_empty(),
                "settings/po/{language}.po has texts the app no longer shows (merge the \
                 template into it: msgmerge -U settings/po/{language}.po \
                 settings/po/pila-settings.pot): {stale:?}"
            );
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
            for message in catalog.messages().filter(|m| m.is_translated()) {
                let Ok(translation) = message.msgstr() else {
                    continue;
                };
                assert_eq!(
                    placeholders(message.msgid()),
                    placeholders(translation),
                    "settings/po/{language}.po: {:?} → {translation:?}",
                    message.msgid()
                );
            }
        }
    }

    #[test]
    fn placeholders_are_filled_in() {
        assert_eq!(
            tr_with("Set in {file}", &[("file", "a.toml")]),
            "Set in a.toml"
        );
    }
}
