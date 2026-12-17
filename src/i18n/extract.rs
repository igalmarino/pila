//! The texts marked for translation in a Rust file, for the template tests of
//! Pila (`src/i18n.rs`) and of pila-settings (`settings/app/src/i18n.rs`,
//! which includes this file): `tr`, `tr_with` and `tr_later` on a literal, in
//! the code before its tests, comments left out. With what both tests make
//! of them: the texts of a tree of files (`marked_under`), the template they
//! write (`template`) and the checks of the template and the catalogs
//! against those texts (`Catalogs`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// A marked text, with what a `// Translators:` comment above its statement
/// says, as xgettext's `--add-comments=Translators:` takes it: for a text
/// that says little on its own, like a list's separator.
#[derive(Debug, PartialEq, Eq)]
pub struct Marked {
    pub text: String,
    pub note: Option<String>,
}

/// The texts marked in `source`, in their order. A note goes to the first
/// marked text from the end of its comment to the end of that statement (its
/// `;`); one that reaches none panics, rather than leave the template without
/// it. The note is the comment's lines from the one starting `Translators:`,
/// those alone on their lines and together (a doc comment or an empty line
/// ends them).
pub fn marked_in(source: &str) -> Vec<Marked> {
    let body: String = source
        .lines()
        .take_while(|line| line.trim() != "#[cfg(test)]")
        .map(|line| format!("{line}\n"))
        .collect();
    let (code, notes) = without_comments(&body);
    let marked = literals_marked(&code);
    let mut noted = vec![None; marked.len()];
    for (anchor, note) in notes {
        let end = code[anchor..]
            .find(';')
            .map_or(code.len(), |end| anchor + end);
        let Some(index) = marked.iter().position(|(at, _)| (anchor..end).contains(at)) else {
            panic!(
                "a `// Translators:` comment with no marked text in the statement after it: {note}"
            );
        };
        noted[index] = Some(note);
    }
    marked
        .into_iter()
        .zip(noted)
        .map(|((_, text), note)| Marked { text, note })
        .collect()
}

/// The code with its comments blanked out (line breaks kept), and the notes
/// to translators, each with where in it the code after the note starts.
fn without_comments(source: &str) -> (String, Vec<(usize, String)>) {
    let chars: Vec<char> = source.chars().collect();
    let mut code = String::with_capacity(source.len());
    let mut notes = Vec::new();
    // The lines of the comment above, those alone on their lines.
    let mut comment: Vec<String> = Vec::new();
    let mut line_is_empty = true;
    let mut line_has_code = false;
    let mut i = 0;
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '\n' {
            if line_is_empty {
                comment.clear();
            }
            line_is_empty = true;
            line_has_code = false;
            code.push('\n');
            i += 1;
        } else if c == '/' && next == Some('/') {
            let end = chars[i..]
                .iter()
                .position(|c| *c == '\n')
                .map_or(chars.len(), |end| i + end);
            let said: String = chars[i + 2..end].iter().collect();
            let doc = (said.starts_with('/') && !said.starts_with("//")) || said.starts_with('!');
            if !line_has_code {
                if doc {
                    comment.clear();
                } else {
                    comment.push(said.trim().to_string());
                }
            }
            line_is_empty = false;
            code.extend(std::iter::repeat_n(' ', end - i));
            i = end;
        } else if c == '/' && next == Some('*') {
            let mut depth = 0;
            while i < chars.len() {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    code.push_str("  ");
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    code.push_str("  ");
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    code.push(if chars[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
            line_is_empty = false;
            comment.clear();
        } else if c.is_whitespace() {
            code.push(c);
            i += 1;
        } else {
            if !line_has_code {
                if let Some(start) = comment
                    .iter()
                    .position(|said| said.starts_with("Translators:"))
                {
                    notes.push((code.len(), comment[start..].join(" ")));
                }
                comment.clear();
            }
            line_is_empty = false;
            line_has_code = true;
            // r"…", or br"…" and cr"…": the r starts a word or follows its b or c.
            let starts_word = |at: usize| !at.checked_sub(1).is_some_and(|b| is_ident(chars[b]));
            let raw = c == 'r'
                && (starts_word(i)
                    || (i > 0 && matches!(chars[i - 1], 'b' | 'c') && starts_word(i - 1)));
            let raw_hashes = raw
                .then(|| chars[i + 1..].iter().take_while(|c| **c == '#').count())
                .filter(|hashes| chars.get(i + 1 + hashes) == Some(&'"'));
            let end = if let Some(hashes) = raw_hashes {
                // r#"…"#: to the quote and as many hashes.
                let close: String = std::iter::once('"')
                    .chain(std::iter::repeat_n('#', hashes))
                    .collect();
                let start = i + 2 + hashes;
                let rest: String = chars[start..].iter().collect();
                rest.find(&close).map_or(chars.len(), |at| {
                    start + rest[..at].chars().count() + close.len()
                })
            } else if c == '"' {
                let mut j = i + 1;
                while j < chars.len() && chars[j] != '"' {
                    j += if chars[j] == '\\' { 2 } else { 1 };
                }
                j + 1
            } else if c == '\'' && next == Some('\\') {
                // A char like '\n' or '\u{2014}'.
                chars[i + 2..]
                    .iter()
                    .skip(1)
                    .position(|c| *c == '\'')
                    .map_or(chars.len(), |at| i + 4 + at)
            } else if c == '\'' && chars.get(i + 2) == Some(&'\'') {
                i + 3
            } else {
                // A lifetime's quote, or any other character.
                i + 1
            };
            let end = end.min(chars.len());
            if raw_hashes.is_some() {
                // Blanked: no marker in one is code, and no marked text is one.
                code.extend(
                    chars[i..end]
                        .iter()
                        .map(|c| if *c == '\n' { '\n' } else { ' ' }),
                );
            } else {
                code.extend(&chars[i..end]);
            }
            for c in &chars[i..end] {
                if *c == '\n' {
                    line_has_code = true;
                }
            }
            i = end;
        }
    }
    (code, notes)
}

/// The marked literals, with where their marker is in the code.
fn literals_marked(code: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    // Written without their parenthesis, or this file would mark ", ".
    for name in ["tr", "tr_with", "tr_later"] {
        let marker = format!("{name}(");
        for (at, _) in code.match_indices(&marker) {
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
                Some('t') => text.push('\t'),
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

/// Where a text is, and what a comment says of it to translators.
#[derive(Debug, Default)]
pub struct Found {
    pub files: BTreeSet<String>,
    pub notes: BTreeSet<String>,
}

/// `text`, found in `file` with `note`, added to `texts`.
pub fn add(texts: &mut BTreeMap<String, Found>, text: String, file: &str, note: Option<String>) {
    let found = texts.entry(text).or_default();
    found.files.insert(file.to_string());
    found.notes.extend(note);
}

/// The texts marked in the Rust files under `dir` (`marked_in`), each with
/// the files it's in, named from `root`, and its notes to translators.
pub fn marked_under(root: &Path, dir: &Path) -> BTreeMap<String, Found> {
    let mut files = Vec::new();
    rust_files(dir, &mut files);
    files.sort();
    let mut texts = BTreeMap::new();
    for file in files {
        let source = std::fs::read_to_string(&file).unwrap();
        let name = file.strip_prefix(root).unwrap().display().to_string();
        for marked in marked_in(&source) {
            add(&mut texts, marked.text, &name, marked.note);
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

/// The template (`.pot`) of `texts`: `comments` (its `#` lines), the header
/// of `project`, then each text with its notes and files.
pub fn template(comments: &str, project: &str, texts: &BTreeMap<String, Found>) -> String {
    let mut pot = format!(
        "{comments}\
         msgid \"\"\n\
         msgstr \"\"\n\
         \"Project-Id-Version: {project}\\n\"\n\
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

/// The texts a catalog or template lists (its header left out).
pub fn msgids(catalog: &polib::catalog::Catalog) -> BTreeSet<String> {
    catalog
        .messages()
        .map(|m| m.msgid().to_string())
        .filter(|id| !id.is_empty())
        .collect()
}

/// The `{name}` placeholders of `text`, which a translation keeps.
pub fn placeholders(text: &str) -> BTreeSet<&str> {
    text.split('{')
        .skip(1)
        .filter_map(|after| after.split_once('}').map(|(name, _)| name))
        .filter(|name| name.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .collect()
}

/// Where a project's translations are, for the checks both tests make:
/// `po/<language>.po` beside a template, named in messages as from the
/// repository's root.
pub struct Catalogs<'a> {
    /// The `po` directory.
    pub dir: &'a Path,
    /// `dir` as messages name it (`po`, `settings/po`).
    pub shown: &'a str,
    /// The template's file name in `dir`.
    pub template: &'a str,
    /// The command that writes the template again.
    pub update: &'a str,
    /// The catalogs embedded, by language.
    pub embedded: &'a [(&'a str, &'a str)],
}

impl Catalogs<'_> {
    /// The template is `expected`: else it's written with `PILA_UPDATE_POT`
    /// set, or the test fails with what differs.
    pub fn check_template(&self, texts: &BTreeMap<String, Found>, expected: &str) {
        let path = self.dir.join(self.template);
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
            "{}/{} isn't the texts marked in the code: write it again with `{}`.\n\
             In the code only: {:?}\nIn the template only: {:?}",
            self.shown,
            self.template,
            self.update,
            code.difference(&listed).collect::<Vec<_>>(),
            listed.difference(&code).collect::<Vec<_>>(),
        );
    }

    /// Every catalog in the directory is embedded, and each parses.
    pub fn check_embedded(&self) {
        let mut files: Vec<String> = std::fs::read_dir(self.dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "po"))
            .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        files.sort();
        let mut embedded: Vec<String> = self.embedded.iter().map(|(l, _)| l.to_string()).collect();
        embedded.sort();
        assert_eq!(files, embedded, "{}/*.po and `CATALOGS`", self.shown);
        for (language, text) in self.embedded {
            let catalog = polib::po_file::parse_from_reader(text.as_bytes());
            assert!(catalog.is_ok(), "{language}: {:?}", catalog.err());
        }
    }

    /// Each catalog translates only `texts` (one the code dropped or changed
    /// fails here, not silently), each translation with its text's
    /// placeholders. The catalogs, parsed, for checks of a project's own.
    pub fn check_translations(
        &self,
        texts: &BTreeMap<String, Found>,
    ) -> Vec<(&str, polib::catalog::Catalog)> {
        let mut catalogs = Vec::new();
        for (language, text) in self.embedded {
            let catalog = polib::po_file::parse_from_reader(text.as_bytes()).unwrap();
            let stale: Vec<String> = msgids(&catalog)
                .into_iter()
                .filter(|id| !texts.contains_key(id))
                .collect();
            let po = format!("{}/{language}.po", self.shown);
            assert!(
                stale.is_empty(),
                "{po} has texts the code no longer shows (merge the template into it: \
                 msgmerge -U {po} {}/{}): {stale:?}",
                self.shown,
                self.template,
            );
            for message in catalog.messages().filter(|m| m.is_translated()) {
                let Ok(translation) = message.msgstr() else {
                    continue;
                };
                assert_eq!(
                    placeholders(message.msgid()),
                    placeholders(translation),
                    "{po}: {:?} → {translation:?}",
                    message.msgid()
                );
            }
            catalogs.push((*language, catalog));
        }
        catalogs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_translators_comment_goes_with_the_statement_after_it() {
        let source = "// Translators: between two items\n\
                      // of a list.\n\
                      const A: &str = tr_later(\", \");\n\
                      // Translators: the unit,\n\
                      // wrapped.\n\
                      #[allow(dead_code)]\n\
                      const B: &str =\n    tr_later(\"px\");\n\
                      // Only for rustdoc.\n\
                      /// Translators: rustdoc's, not translators'.\n\
                      let c = tr_with(\n    \"C {n}\",\n    &[]);\n\
                      // Translators: not this one.\n\
                      \n\
                      /// A doc comment ends a note too.\n\
                      let d = tr(\"D\");\n";
        let note = |text: &str, note: Option<&str>| Marked {
            text: text.to_string(),
            note: note.map(str::to_string),
        };
        assert_eq!(
            marked_in(source),
            [
                note(", ", Some("Translators: between two items of a list.")),
                note("px", Some("Translators: the unit, wrapped.")),
                note("C {n}", None),
                note("D", None),
            ]
        );
    }

    #[test]
    #[should_panic(expected = "no marked text in the statement after it")]
    fn a_translators_comment_on_no_text_fails() {
        marked_in("// Translators: for B, but a statement comes between.\nlet x = 1;\nlet b = tr(\"B\");\n");
    }

    #[test]
    fn texts_in_comments_and_other_literals_are_left_out() {
        let source = "let a = tr(\"Real\"); // was tr(\"Old\")\n\
                      /* tr(\"Older\") /* nested tr(\"x\") */ tr(\"y\") */\n\
                      let url = \"http://example.org\"; let s = \"tr(\\\"no\\\")\";\n\
                      let r = r#\"// tr(\"raw\")\"#; let q = '\"'; let e = '\\'';\n\
                      let b = br\"\\\"; let c = cr#\"a\"# ; // tr(\"byte\")\n\
                      fn f<'a>(x: &'a str) -> String { tr(\"After\") }\n\
                      #[cfg(test)]\nlet t = tr(\"Test\");\n";
        let texts: Vec<String> = marked_in(source).into_iter().map(|m| m.text).collect();
        assert_eq!(texts, ["Real", "After"]);
    }
}
