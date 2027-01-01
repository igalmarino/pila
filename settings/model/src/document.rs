//! The user's config file, edited in place: a change touches only its key,
//! and comments, order and spacing stay as the user left them.
//!
//! A value is looked up as Pila merges the files (`with_includes` in the
//! compositor's `src/config/mod.rs`): the config file's own, else the last
//! included file's that sets it, else `config.example.toml`'s, the defaults.
//! Tables merge key by key; any other value, an array of tables too, comes
//! whole from one file.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use toml_edit::{ArrayOfTables, DocumentMut, Item, Key, Table, TableLike, Value};

/// Where Pila finds a config's files: its own code, so the two can't differ.
#[path = "../../../src/config/paths.rs"]
mod paths;

/// Pila's defaults: the example config, as Pila embeds it.
pub const EXAMPLE: &str = include_str!("../../../config.example.toml");

static EXAMPLE_DOCUMENT: LazyLock<Option<DocumentMut>> = LazyLock::new(|| EXAMPLE.parse().ok());

#[path = "../../../src/config/renamed.rs"]
mod renamed;

/// A file may hold a key by its old name (Pila's `renamed.rs`): it's read,
/// and a change or a reset takes it out, so the file never has both, which
/// Pila refuses.
pub use renamed::{renamed_action, spaced_action, RENAMED};

/// The old name of the file's own table `name`, if it was renamed.
fn old_table(name: &str) -> Option<&'static str> {
    RENAMED
        .iter()
        .find(|(at, new, _)| at.is_empty() && *new == name)
        .map(|(_, _, old)| *old)
}

/// `path` as `table`, a file, has it: through the old name of a renamed
/// table it still uses.
fn path_in<'a>(table: &Table, path: &[&'a str]) -> Vec<&'a str> {
    let mut path = path.to_vec();
    if let Some(first) = path.first_mut() {
        if let Some(old) = old_table(first).filter(|old| table.contains_key(old)) {
            *first = old;
        }
    }
    path
}

/// The old name of the key at `path`, if it was renamed.
fn old_name(path: &[&str]) -> Option<&'static str> {
    let (first, last) = (path.first()?, path.last()?);
    RENAMED
        .iter()
        .find(|(table, name, _)| table == first && name == last)
        .map(|(_, _, old)| *old)
}

/// `path` with its last key named `name`.
fn with_last<'a>(path: &[&'a str], name: &'a str) -> Vec<&'a str> {
    let mut path = path.to_vec();
    if let Some(last) = path.last_mut() {
        *last = name;
    }
    path
}

/// The item at `path` in `table`, or at its key's old name: `full` is the
/// whole path, whose first part names the table a key was renamed in.
fn lookup_renamed<'a>(table: &'a Table, path: &[&str], full: &[&str]) -> Option<&'a Item> {
    lookup(table, path)
        .or_else(|| lookup(table, &path_in(table, path)))
        .or_else(|| lookup(table, &with_last(path, old_name(full)?)))
}

/// Where a value comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The config file sets it.
    File,
    /// An included file sets it and the config file doesn't.
    Include(PathBuf),
    /// Neither does: the example's default.
    Default,
    /// Nothing sets it: Pila's own choice (the keymap's, the backend's).
    Unset,
}

/// A file that couldn't be read as TOML: what to fix, where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub path: PathBuf,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

/// Why a config couldn't be opened.
#[derive(Debug)]
pub enum OpenError {
    Io(PathBuf, io::Error),
    Parse(ParseError),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Io(path, err) => write!(f, "{}: {err}", path.display()),
            OpenError::Parse(err) => err.fmt(f),
        }
    }
}

/// The config file, the files it includes and the defaults.
#[derive(Debug, Clone)]
pub struct Config {
    path: PathBuf,
    doc: DocumentMut,
    /// A file of comments alone: its text, kept above whatever is added
    /// (`toml_edit` would write it after, as the text past the last table).
    header: String,
    /// The included files that are there, in `include`'s order.
    includes: Vec<(PathBuf, DocumentMut)>,
    /// The file's arrays of tables written inline (`window-rule = [{ ... }]`),
    /// as tables: what `array` gives. The file keeps them as written until one
    /// changes (`array_mut`).
    inline: HashMap<String, ArrayOfTables>,
}

/// The text of the file at `path`, as Pila reads a config: opened without
/// blocking, and refused if it isn't a regular file (a FIFO or a device
/// would block the app for good, or never end).
pub fn read_file(path: &Path) -> io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

impl Config {
    /// The config at `path` and what it includes; a file not there yet is
    /// an empty one (Pila's defaults).
    pub fn open(path: &Path) -> Result<Config, OpenError> {
        let text = match read_file(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(OpenError::Io(path.to_path_buf(), err)),
        };
        Config::from_text(path, &text)
    }

    /// The config `text`, as if read from `path` (whose directory relative
    /// includes are in).
    pub fn from_text(path: &Path, text: &str) -> Result<Config, OpenError> {
        let mut doc = parse(path, text).map_err(OpenError::Parse)?;
        let header = match doc.is_empty() {
            false => String::new(),
            true => {
                let header = doc.trailing().as_str().unwrap_or_default().to_string();
                doc.set_trailing("");
                header
            }
        };
        let mut config = Config {
            path: path.to_path_buf(),
            inline: inline_arrays(&doc),
            doc,
            header,
            includes: Vec::new(),
        };
        config.read_includes()?;
        Ok(config)
    }

    /// Read again the files `include` names.
    pub fn read_includes(&mut self) -> Result<(), OpenError> {
        let mut includes = Vec::new();
        for path in self.include_paths() {
            let text = match read_file(&path) {
                Ok(text) => text,
                // Pila skips one that isn't there (yet) too.
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(OpenError::Io(path, err)),
            };
            let mut doc = parse(&path, &text).map_err(OpenError::Parse)?;
            // Never written: its inline arrays as tables from the start.
            for (name, tables) in inline_arrays(&doc) {
                doc.insert(&name, Item::ArrayOfTables(tables));
            }
            includes.push((path, doc));
        }
        self.includes = includes;
        Ok(())
    }

    /// The config file's text, as it would be written.
    pub fn text(&self) -> String {
        let body = self.doc.to_string();
        let gap = if self.header.is_empty() || body.is_empty() || self.header.ends_with("\n\n") {
            ""
        } else if self.header.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        format!("{}{gap}{body}", self.header)
    }

    /// The files `include` names, as Pila finds them (`paths.rs`, Pila's
    /// own): `~/` is the home directory, a relative path is in the
    /// config's directory.
    pub fn include_paths(&self) -> Vec<PathBuf> {
        let dir = paths::config_dir(Some(&self.path));
        let Some(names) = self.doc.get("include").and_then(Item::as_array) else {
            return Vec::new();
        };
        names
            .iter()
            .filter_map(Value::as_str)
            .map(|name| paths::resolve_include(&dir, name))
            .collect()
    }

    /// The value at `path` (`["colors", "bar"]`) and where it comes from.
    /// A path through a table of an array names it by its place:
    /// `["window-rule", "[2]", "app-id"]` (`at`); an array comes whole
    /// from one file.
    pub fn get(&self, path: &[&str]) -> (Option<&Item>, Source) {
        if let Some((name, index, rest)) = indexed(path) {
            let (tables, source) = self.array(name);
            let found = tables
                .get(index)
                .and_then(|t| lookup_renamed(t, rest, path));
            return match found {
                Some(item) => (Some(item), source),
                None => (None, Source::Unset),
            };
        }
        if let Some(item) = lookup_renamed(self.doc.as_table(), path, path) {
            return (Some(item), Source::File);
        }
        for (file, doc) in self.includes.iter().rev() {
            if let Some(item) = lookup_renamed(doc.as_table(), path, path) {
                return (Some(item), Source::Include(file.clone()));
            }
        }
        match EXAMPLE_DOCUMENT
            .as_ref()
            .and_then(|example| lookup(example.as_table(), path))
        {
            Some(item) => (Some(item), Source::Default),
            None => (None, Source::Unset),
        }
    }

    /// The value at `path` as a `Value` (an inline one, not a table).
    pub fn value(&self, path: &[&str]) -> (Option<&Value>, Source) {
        let (item, source) = self.get(path);
        (item.and_then(Item::as_value), source)
    }

    /// The default at `path`, the example's.
    pub fn default_value(path: &[&str]) -> Option<&'static Value> {
        EXAMPLE_DOCUMENT
            .as_ref()
            .and_then(|example| lookup(example.as_table(), path))
            .and_then(Item::as_value)
    }

    /// Set the value at `path` in the config file, keeping the comment
    /// beside an old value; the tables on the way are made as needed.
    /// A path through an array's table (`at`) sets it in the file's array
    /// (made from where it comes from now, if the file has none), one past
    /// its last table adding one.
    pub fn set(&mut self, path: &[&str], value: impl Into<Value>) {
        self.rename_table(path);
        let Some((name, tables)) = path.split_last() else {
            return;
        };
        let table = match indexed(tables) {
            Some((array, index, rest)) => {
                if index == 0 {
                    self.to_add_to(array);
                }
                let Some(array) = self.array_mut(array) else {
                    return;
                };
                if index == array.len() {
                    array.push(Table::new());
                }
                let Some(inner) = array.get_mut(index) else {
                    return;
                };
                table_mut(inner, rest)
            }
            None => table_mut(self.doc.as_table_mut(), tables),
        };
        let Some(table) = table else {
            return;
        };
        // The key by its old name goes, its comments kept for the new one.
        let old =
            old_name(path).and_then(|old| Some((table.key(old)?.clone(), table.remove(old)?)));
        if let Some((key, item)) = old {
            if !table.contains_key(name) {
                let key = Key::new(*name).with_leaf_decor(key.leaf_decor().clone());
                table.entry_format(&key).or_insert(item);
            }
        }
        let mut value = value.into();
        match table.get_mut(name) {
            Some(Item::Value(old)) => {
                *value.decor_mut() = old.decor().clone();
                *old = value;
            }
            Some(item) => *item = Item::Value(value),
            None => {
                table.insert(name, Item::Value(value));
            }
        }
    }

    /// Before a change at `path`: the table it's in by its new name in the
    /// config file, in the old one's place, if the file has it by its old.
    fn rename_table(&mut self, path: &[&str]) {
        let Some((name, old)) = path.first().and_then(|n| Some((*n, old_table(n)?))) else {
            return;
        };
        if let Some(tables) = self.inline.remove(old) {
            self.inline.insert(name.to_string(), tables);
        }
        let Some((key, item)) = self.doc.remove_entry(old) else {
            return;
        };
        let key = Key::new(name)
            .with_leaf_decor(key.leaf_decor().clone())
            .with_dotted_decor(key.dotted_decor().clone());
        self.doc.entry_format(&key).or_insert(item);
    }

    /// Take the value at `path` out of the config file, so the included
    /// file's or the default applies again; a table left empty goes too,
    /// unless it has a comment of its own (`own_comment`). The comments
    /// above a table that goes stay, above what came next.
    pub fn reset(&mut self, path: &[&str]) {
        self.rename_table(path);
        if let Some(old) = old_name(path) {
            self.reset_key(&with_last(path, old));
        }
        self.reset_key(path);
    }

    /// `reset` for the key at `path` by this name alone.
    fn reset_key(&mut self, path: &[&str]) {
        let mut gone = Vec::new();
        let mut comments = Vec::new();
        if let Some((name, index, rest)) = indexed(path) {
            // Nothing to take out: no copy of an included array made.
            let has = self
                .array(name)
                .0
                .get(index)
                .is_some_and(|table| holds(*table, rest));
            if !has {
                return;
            }
            let Some(table) = self.array_mut(name).and_then(|a| a.get_mut(index)) else {
                return;
            };
            let at = table.position().unwrap_or(0);
            remove(
                table as &mut dyn TableLike,
                rest,
                at,
                &mut gone,
                &mut comments,
            );
        } else {
            remove(
                self.doc.as_table_mut() as &mut dyn TableLike,
                path,
                0,
                &mut gone,
                &mut comments,
            );
        }
        // Each table's comments, then those of its keys that went with
        // nothing after them in it, above what comes after it.
        let mut moved: Vec<(String, isize)> = Vec::new();
        for table in gone {
            let Some(after) = table.position() else {
                continue;
            };
            let text = table
                .decor()
                .prefix()
                .and_then(|p| p.as_str())
                .filter(|p| p.contains('#'))
                .map(str::to_string)
                .unwrap_or_default();
            moved.push((text, after));
        }
        for (text, after) in comments {
            match moved.iter_mut().find(|(_, a)| *a == after) {
                Some((above, _)) => above.push_str(&text),
                None => moved.push((text, after)),
            }
        }
        for (text, after) in moved {
            self.keep_comments(&text, after);
        }
    }

    /// Take the table at `index` out of the array `name` (the array too if
    /// it's left empty), keeping the comments above it.
    pub fn remove_from_array(&mut self, name: &str, index: usize) {
        let Some(array) = self.array_mut(name) else {
            return;
        };
        if index >= array.len() {
            return;
        }
        let gone = array.get(index).cloned();
        array.remove(index);
        if array.is_empty() {
            self.doc.remove(name);
            // An included file's would apply again: none, said so.
            if !self.array(name).0.is_empty() {
                self.doc
                    .insert(name, Item::Value(Value::Array(toml_edit::Array::new())));
            }
        }
        if let Some(gone) = gone {
            let text = gone
                .decor()
                .prefix()
                .and_then(|p| p.as_str())
                .filter(|p| p.contains('#'))
                .map(str::to_string);
            if let (Some(text), Some(after)) = (text, gone.position()) {
                self.keep_comments(&text, after);
            }
        }
    }

    /// Comment lines (`text`) above what was taken out at `after` (a table's
    /// position, 0 for the top keys) put above the table that comes after
    /// it, else at the end (above all, in a file left with nothing else).
    fn keep_comments(&mut self, text: &str, after: isize) {
        if !text.contains('#') {
            return;
        }
        let mut next = None;
        visit_tables(self.doc.as_table_mut(), &mut |table| {
            if let Some(p) = table.position().filter(|p| *p > after) {
                if next.is_none_or(|n| p < n) {
                    next = Some(p);
                }
            }
        });
        if let Some(next) = next {
            let mut done = false;
            visit_tables(self.doc.as_table_mut(), &mut |table| {
                if !done && table.position() == Some(next) {
                    let old = table
                        .decor()
                        .prefix()
                        .and_then(|p| p.as_str())
                        .unwrap_or("");
                    // One blank line between, whichever has it.
                    let old = if text.ends_with("\n\n") {
                        old.trim_start_matches('\n')
                    } else {
                        old
                    };
                    let joined = format!("{text}{old}");
                    table.decor_mut().set_prefix(joined);
                    done = true;
                }
            });
            return;
        }
        if self.doc.is_empty() {
            self.header.push_str(text.trim_end_matches('\n'));
            self.header.push('\n');
        } else {
            let old = self.doc.trailing().as_str().unwrap_or("").to_string();
            self.doc.set_trailing(format!("{old}{text}"));
        }
    }

    /// The tables of the array `name` (`output`, `window-rule`) and where
    /// they come from: one file's, whole.
    pub fn array(&self, name: &str) -> (Vec<&Table>, Source) {
        let (item, source) = self.get(&[name]);
        let array = match item {
            Some(Item::ArrayOfTables(array)) => Some(array),
            Some(_) if source == Source::File => self
                .inline
                .get(name)
                .or_else(|| self.inline.get(old_table(name)?)),
            _ => None,
        };
        (array.into_iter().flatten().collect(), source)
    }

    /// The array `name` in the config file, to change: made from where it
    /// comes from now (an included file, the example) when the file has
    /// none, as setting it there replaces that one whole. One written inline
    /// becomes `[[name]]` tables, its comments above them. `None` only if
    /// the file has `name` as something else than an array of tables,
    /// which Pila wouldn't take either.
    pub fn array_mut(&mut self, name: &str) -> Option<&mut ArrayOfTables> {
        self.rename_table(&[name]);
        if self.doc.get(name).is_none() {
            let (current, _) = self.array(name);
            let mut array = ArrayOfTables::new();
            for table in current {
                let mut table = table.clone();
                table.decor_mut().clear();
                array.push(table);
            }
            self.doc.insert(name, Item::ArrayOfTables(array));
        } else if let Some(array) = self.inline.remove(name) {
            self.doc.insert(name, Item::ArrayOfTables(array));
        }
        self.doc
            .get_mut(name)
            .and_then(Item::as_array_of_tables_mut)
    }

    /// Before adding to the array `name`: the file's `name = []` (an
    /// included file's all taken out, `remove_from_array`) made an array of
    /// tables again, for `array_mut` to give.
    pub fn to_add_to(&mut self, name: &str) {
        let empty = matches!(
            self.doc.get(name),
            Some(Item::Value(Value::Array(array))) if array.is_empty()
        );
        if empty {
            self.doc
                .insert(name, Item::ArrayOfTables(ArrayOfTables::new()));
        }
    }

    /// The table at `path` in each file that has it, in the order Pila
    /// merges them: the defaults', the included files', the config file's.
    pub fn layers(&self, path: &[&str]) -> Vec<(Source, &dyn TableLike)> {
        let example = EXAMPLE_DOCUMENT
            .as_ref()
            .map(|doc| (Source::Default, doc.as_table()));
        let includes = self
            .includes
            .iter()
            .map(|(path, doc)| (Source::Include(path.clone()), doc.as_table()));
        example
            .into_iter()
            .chain(includes)
            .chain([(Source::File, self.doc.as_table())])
            .filter_map(|(source, file)| {
                lookup(file, &path_in(file, path))
                    .and_then(Item::as_table_like)
                    .map(|table| (source, table))
            })
            .collect()
    }
}

/// The path segment naming an array's table by its place: `"[2]"`.
pub fn at(index: usize) -> String {
    format!("[{index}]")
}

/// A path through an array's table: the array, the table's place, and
/// the path in it.
/// Whether `table` has something at `path` (in it, or in its tables).
fn holds(table: &dyn TableLike, path: &[&str]) -> bool {
    match path {
        [] => true,
        [key] => table.contains_key(key),
        [key, rest @ ..] => table
            .get(key)
            .and_then(Item::as_table_like)
            .is_some_and(|inner| holds(inner, rest)),
    }
}

fn indexed<'a, 'b>(path: &'a [&'b str]) -> Option<(&'b str, usize, &'a [&'b str])> {
    let [name, place, rest @ ..] = path else {
        return None;
    };
    let index = place.strip_prefix('[')?.strip_suffix(']')?.parse().ok()?;
    Some((name, index, rest))
}

fn parse(path: &Path, text: &str) -> Result<DocumentMut, ParseError> {
    text.parse()
        .map_err(|err: toml_edit::TomlError| ParseError {
            path: path.to_path_buf(),
            message: err.to_string(),
        })
}

/// `doc`'s arrays of tables written inline (`name = [{ ... }]`, which Pila
/// takes as `[[name]]`), as tables. The comments in and above one go above
/// its tables: those before a table above it, any after them all above the
/// last.
fn inline_arrays(doc: &DocumentMut) -> HashMap<String, ArrayOfTables> {
    let mut arrays = HashMap::new();
    for (name, item) in doc.iter() {
        let Some(array) = item.as_array().filter(|array| !array.is_empty()) else {
            continue;
        };
        let Some(inner) = array
            .iter()
            .map(Value::as_inline_table)
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let above = doc.key(name).and_then(|key| key.leaf_decor().prefix());
        let mut before = comment_lines(above);
        let mut tables = ArrayOfTables::new();
        for (i, table) in inner.iter().enumerate() {
            before += &comment_lines(table.decor().prefix());
            if i + 1 == inner.len() {
                before += &comment_lines(table.decor().suffix());
                before += &comment_lines(Some(array.trailing()));
                before += &comment_lines(array.decor().suffix());
            }
            let mut own = (*table).clone().into_table();
            own.decor_mut().clear();
            if !before.is_empty() {
                own.decor_mut().set_prefix(format!("\n{before}"));
            }
            before = match i + 1 < inner.len() {
                true => comment_lines(table.decor().suffix()),
                false => String::new(),
            };
            tables.push(own);
        }
        arrays.insert(name.to_string(), tables);
    }
    arrays
}

/// The comments in `raw`, a line each.
fn comment_lines(raw: Option<&toml_edit::RawString>) -> String {
    raw.and_then(|raw| raw.as_str())
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('#'))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// The item at `path` in `table`, through tables, inline ones and dotted
/// keys alike.
fn lookup<'a>(table: &'a Table, path: &[&str]) -> Option<&'a Item> {
    let (first, rest) = path.split_first()?;
    let mut item = table.get(first)?;
    for part in rest {
        item = item.as_table_like()?.get(part)?;
    }
    Some(item)
}

/// The table at `path` in `table`, made (implicit: no header of its own
/// until it has keys) where it's missing or isn't a table.
fn table_mut<'a>(table: &'a mut Table, path: &[&str]) -> Option<&'a mut dyn TableLike> {
    let mut current: &mut dyn TableLike = table;
    for part in path {
        let is_table = current.get(part).is_some_and(Item::is_table_like);
        if !is_table {
            let mut new = Table::new();
            new.set_implicit(true);
            current.insert(part, Item::Table(new));
        }
        current = current.get_mut(part).and_then(Item::as_table_like_mut)?;
    }
    Some(current)
}

/// Remove `path` from `table`, and the tables left empty on the way
/// (`gone` gets them); true if `table` is left empty.
/// Take the key at `path` out of `table` (at position `at`, 0 for the
/// top), and the tables it leaves empty, uncommented, into `gone`. The
/// comment lines above a key that goes move above the next key of its
/// table, else into `comments`, with its table's position.
fn remove(
    table: &mut dyn TableLike,
    path: &[&str],
    at: isize,
    gone: &mut Vec<Table>,
    comments: &mut Vec<(String, isize)>,
) -> bool {
    let Some((first, rest)) = path.split_first() else {
        return false;
    };
    if rest.is_empty() {
        let comment = table
            .key(first)
            .and_then(|k| k.leaf_decor().prefix())
            .and_then(|p| p.as_str())
            .filter(|p| p.contains('#'))
            .map(str::to_string);
        let keys: Vec<String> = table.iter().map(|(k, _)| k.to_string()).collect();
        let next = keys
            .iter()
            .position(|k| k == first)
            .and_then(|i| keys.get(i + 1));
        match table.remove(first) {
            Some(Item::Table(removed)) => gone.push(removed),
            Some(_) => {
                if let Some(comment) = comment {
                    match next.and_then(|next| table.key_mut(next)) {
                        Some(mut key) => {
                            let old = key
                                .leaf_decor()
                                .prefix()
                                .and_then(|p| p.as_str())
                                .unwrap_or("")
                                .to_string();
                            key.leaf_decor_mut().set_prefix(format!("{comment}{old}"));
                        }
                        None => comments.push((comment, at)),
                    }
                }
            }
            None => {}
        }
    } else {
        let inner_at = match table.get(first) {
            Some(Item::Table(inner)) => inner.position().unwrap_or(at),
            _ => at,
        };
        let emptied = match table.get_mut(first).and_then(Item::as_table_like_mut) {
            Some(inner) => remove(inner, rest, inner_at, gone, comments),
            None => false,
        };
        let commented = match table.get(first) {
            Some(Item::Table(inner)) => own_comment(inner.decor()),
            Some(Item::Value(Value::InlineTable(inner))) => own_comment(inner.decor()),
            _ => false,
        };
        if emptied && !commented {
            if let Some(Item::Table(removed)) = table.remove(first) {
                gone.push(removed);
            }
        }
    }
    table.is_empty()
}

/// Whether a table has a comment of its own: on its header's line, or
/// right above it. One set apart by a blank line is about the file, or
/// what's above.
pub fn own_comment(decor: &toml_edit::Decor) -> bool {
    let text =
        |raw: Option<&toml_edit::RawString>| raw.and_then(|r| r.as_str()).unwrap_or("").to_string();
    let above = text(decor.prefix());
    let last = above
        .trim_end_matches([' ', '\t'])
        .lines()
        .last()
        .unwrap_or("");
    last.trim_start().starts_with('#') || text(decor.suffix()).contains('#')
}

/// Call `f` on every table with a header in `table`, deep, and the
/// tables of its arrays.
fn visit_tables(table: &mut Table, f: &mut dyn FnMut(&mut Table)) {
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(inner) => {
                f(inner);
                visit_tables(inner, f);
            }
            Item::ArrayOfTables(array) => {
                for inner in array.iter_mut() {
                    f(inner);
                    visit_tables(inner, f);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        Config::from_text(Path::new("/nonexistent/config.toml"), text).unwrap()
    }

    #[test]
    fn a_tables_keys_are_reached_by_its_place_in_the_array() {
        let mut c = config(
            "[[window-rule]]\napp-id = \"foot\"\nopen-maximized = true # big\n\n\
             [[window-rule]]\napp-id = \"kitty\"\n",
        );
        let path = |i: usize, key: &'static str| (at(i), key);
        let (second, key) = path(1, "app-id");
        assert_eq!(
            c.value(&["window-rule", &second, key])
                .0
                .and_then(Value::as_str),
            Some("kitty")
        );
        assert_eq!(
            c.get(&["window-rule", &second, "open-maximized"]).1,
            Source::Unset
        );
        c.set(&["window-rule", &at(0), "open-maximized"], false);
        c.set(&["window-rule", &second, "open-always-on-top"], true);
        // One past the last: a new rule.
        c.set(&["window-rule", &at(2), "app-id"], "mpv");
        c.reset(&["window-rule", &at(1), "app-id"]);
        assert_eq!(
            c.text(),
            "[[window-rule]]\napp-id = \"foot\"\nopen-maximized = false # big\n\n\
             [[window-rule]]\nopen-always-on-top = true\n\n[[window-rule]]\napp-id = \"mpv\"\n"
        );
        // Past that: nothing.
        c.set(&["window-rule", &at(9), "app-id"], "x");
        assert_eq!(c.array("window-rule").0.len(), 3);
    }

    #[test]
    fn a_table_that_goes_leaves_the_comments_above_it() {
        // The file's own, set apart by a blank line.
        let mut c = config("# Mine.\n\n[colors]\nbar = \"#000000\"\n");
        c.reset(&["colors", "bar"]);
        assert_eq!(c.text(), "# Mine.\n");
        let mut c =
            config("# Mine.\n\n[colors]\nbar = \"#000000\"\n\n[keyboard]\nlayout = \"us\"\n");
        c.reset(&["colors", "bar"]);
        assert_eq!(c.text(), "# Mine.\n\n[keyboard]\nlayout = \"us\"\n");
        // The table's own, right above it: it stays, empty.
        let text = "gaps = 4\n\n# Dark.\n[colors]\nbar = \"#000000\"\n";
        let mut c = config(text);
        c.reset(&["colors", "bar"]);
        assert_eq!(c.text(), "gaps = 4\n\n# Dark.\n[colors]\n");
    }

    /// A key taken out leaves the comment lines above it too: above the next
    /// key of its table, else above what comes next (they were lost).
    #[test]
    fn a_key_by_its_old_name_is_read_and_changed_to_the_new_one() {
        let mut c = config("[animations]\n# Mine.\nspeed = 2.0 # slow\nenabled = true\n");
        let path = ["animations", "slowness"];
        assert_eq!(c.value(&path).0.and_then(Value::as_float), Some(2.0));
        assert_eq!(c.value(&path).1, Source::File);
        c.set(&path, 3.0);
        assert_eq!(
            c.text(),
            "[animations]\nenabled = true\n# Mine.\nslowness = 3.0 # slow\n"
        );
        let mut c = config("[animations]\nspeed = 2.0\nenabled = true\n");
        c.reset(&path);
        assert_eq!(c.text(), "[animations]\nenabled = true\n");
    }

    /// A renamed table keeps its place, its comments and its other keys; an
    /// array of them, and one written inline, too.
    #[test]
    fn a_table_by_its_old_name_is_read_and_changed_to_the_new_one() {
        let text = "gaps = 1\n\n# Mine.\n[permissions] # ask\nenforce = true\ntray = false\n\n\
                    # Grim.\n[[permission]]\nexecutable = \"/a\"\naccess = \"allow\"\n\n\
                    [[permission]]\nexecutable = \"/b\"\naccess = \"deny\"\n\n\
                    [colors]\nbar = \"#000000\"\n";
        let mut c = config(text);
        assert_eq!(c.value(&["capture", "enforce"]).1, Source::File);
        assert_eq!(c.array("capture-rule").0.len(), 2);
        assert_eq!(c.text(), text, "only read");
        c.set(&["capture", "enforce"], false);
        let text = text.replace("[permissions]", "[capture]");
        assert_eq!(c.text(), text.replace("enforce = true", "enforce = false"));
        c.reset(&["capture", "enforce"]);
        c.remove_from_array("capture-rule", 1);
        assert_eq!(
            c.text(),
            "gaps = 1\n\n# Mine.\n[capture] # ask\ntray = false\n\n\
             # Grim.\n[[capture-rule]]\nexecutable = \"/a\"\naccess = \"allow\"\n\n\
             [colors]\nbar = \"#000000\"\n"
        );
        let mut c = config("permission = [{ executable = \"/a\", access = \"allow\" }]\n");
        assert_eq!(c.array("capture-rule").0.len(), 1);
        c.set(&["capture-rule", &at(0), "access"], "deny");
        assert_eq!(
            c.text().trim_start(),
            "[[capture-rule]]\nexecutable = \"/a\"\naccess = \"deny\"\n"
        );
        // Dotted keys.
        let mut c = config("permissions.tray = false\n");
        c.set(&["capture", "tray"], true);
        assert_eq!(c.text(), "capture.tray = true\n");
    }

    #[test]
    fn a_key_taken_out_leaves_the_comments_above_it() {
        let mut c = config("# Mine.\ngaps = 5  # wide\nworkspaces = 3\n");
        c.reset(&["gaps"]);
        assert_eq!(c.text(), "# Mine.\nworkspaces = 3\n");
        // The last of the top keys: above the first table.
        let mut c = config("# Mine.\ngaps = 5\n\n[colors]\nbar = \"#000000\"\n");
        c.reset(&["gaps"]);
        assert_eq!(c.text(), "# Mine.\n\n[colors]\nbar = \"#000000\"\n");
        // Alone in the file: it stays.
        let mut c = config("# Mine.\ngaps = 5\n");
        c.reset(&["gaps"]);
        assert_eq!(c.text(), "# Mine.\n");
        // In a table: above its next key; its last, above the next table.
        let mut c = config("[colors]\n# Dark.\nbar = \"#000000\"\nborder = \"#111111\"\n");
        c.reset(&["colors", "bar"]);
        assert_eq!(c.text(), "[colors]\n# Dark.\nborder = \"#111111\"\n");
        let mut c = config(
            "[colors]\nborder = \"#111111\"\n# Dark.\nbar = \"#000000\"\n\n[shadow]\nsize = 3\n",
        );
        c.reset(&["colors", "bar"]);
        assert_eq!(
            c.text(),
            "[colors]\nborder = \"#111111\"\n# Dark.\n\n[shadow]\nsize = 3\n"
        );
    }

    #[test]
    fn a_file_of_comments_alone_stays_above_what_is_added() {
        let mut c = config("# Mine.\n# Really.\n");
        assert_eq!(c.text(), "# Mine.\n# Really.\n");
        c.set(&["gaps"], 4);
        assert_eq!(c.text(), "# Mine.\n# Really.\n\ngaps = 4\n");
        c.set(&["colors", "bar"], "#000000");
        assert_eq!(
            c.text(),
            "# Mine.\n# Really.\n\ngaps = 4\n\n[colors]\nbar = \"#000000\"\n"
        );
        c.reset(&["gaps"]);
        c.reset(&["colors", "bar"]);
        assert_eq!(c.text(), "# Mine.\n# Really.\n");
    }

    #[test]
    fn a_change_keeps_everything_else_as_it_was() {
        let text = "# My config.\n\
                    gaps = 12  # wide\n\
                    \n\
                    [colors]\n\
                    # Dark.\n\
                    bar = \"#000000\"\n";
        let mut config = config(text);
        config.set(&["gaps"], 16);
        config.set(&["colors", "bar"], "#102030");
        assert_eq!(
            config.text(),
            "# My config.\n\
             gaps = 16  # wide\n\
             \n\
             [colors]\n\
             # Dark.\n\
             bar = \"#102030\"\n"
        );
    }

    #[test]
    fn a_new_key_goes_in_its_table_made_as_needed() {
        let mut config = config("gaps = 4\n");
        config.set(&["input", "touchpad", "tap"], true);
        config.set(&["workspaces"], 6);
        assert_eq!(
            config.text(),
            "gaps = 4\nworkspaces = 6\n\n[input.touchpad]\ntap = true\n"
        );
    }

    #[test]
    fn a_reset_key_takes_its_table_along_unless_commented() {
        let mut config = config("[shadow]\nsize = 3\n\n# Mine.\n[colors]\nbar = \"#000000\"\n");
        config.reset(&["shadow", "size"]);
        config.reset(&["colors", "bar"]);
        assert_eq!(config.text(), "\n# Mine.\n[colors]\n");
        let mut config = config_nested();
        config.reset(&["input", "touchpad", "tap"]);
        assert_eq!(config.text(), "");
    }

    fn config_nested() -> Config {
        config("[input.touchpad]\ntap = true\n")
    }

    #[test]
    fn values_come_from_the_file_else_the_example() {
        let config = config("gaps = 7\n");
        let (gaps, source) = config.value(&["gaps"]);
        assert_eq!(
            (gaps.and_then(Value::as_integer), source),
            (Some(7), Source::File)
        );
        let (workspaces, source) = config.value(&["workspaces"]);
        assert!(workspaces.and_then(Value::as_integer).is_some());
        assert_eq!(source, Source::Default);
        let (_, source) = config.value(&["keyboard", "layout"]);
        assert_eq!(source, Source::Unset);
    }

    #[test]
    fn dotted_keys_and_inline_tables_are_read_and_changed() {
        let mut config = config("colors.bar = \"#000000\"\nshadow = { size = 3 }\n");
        let (size, _) = config.value(&["shadow", "size"]);
        assert_eq!(size.and_then(Value::as_integer), Some(3));
        config.set(&["colors", "bar"], "#111111");
        config.set(&["shadow", "size"], 4);
        assert_eq!(
            config.text(),
            "colors.bar = \"#111111\"\nshadow = { size = 4 }\n"
        );
    }

    #[test]
    fn included_files_come_between_the_file_and_the_defaults() {
        let dir = std::env::temp_dir().join(format!("pila-settings-doc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a.toml"),
            "gaps = 1\n[colors]\nbar = \"#010101\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("b.toml"), "gaps = 2\n").unwrap();
        let path = dir.join("config.toml");
        let config = Config::from_text(
            &path,
            "include = [\"a.toml\", \"b.toml\", \"missing.toml\"]\n[colors]\ntext = \"#020202\"\n",
        )
        .unwrap();
        let (gaps, source) = config.value(&["gaps"]);
        assert_eq!(gaps.and_then(Value::as_integer), Some(2));
        assert_eq!(source, Source::Include(dir.join("b.toml")));
        // Tables merge key by key.
        let (_, source) = config.value(&["colors", "bar"]);
        assert_eq!(source, Source::Include(dir.join("a.toml")));
        let (_, source) = config.value(&["colors", "text"]);
        assert_eq!(source, Source::File);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The rules an included file has, all taken out (`name = []`, so the
    /// included ones don't apply again): one can still be added after.
    #[test]
    fn a_rule_is_added_after_the_included_ones_are_all_taken_out() {
        let dir =
            std::env::temp_dir().join(format!("pila-settings-doc-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("rules.toml"),
            "[[window-rule]]\napp-id = \"foot\"\n",
        )
        .unwrap();
        let path = dir.join("config.toml");
        let mut config = Config::from_text(&path, "include = [\"rules.toml\"]\n").unwrap();
        config.remove_from_array("window-rule", 0);
        assert!(
            config.text().contains("window-rule = []"),
            "{}",
            config.text()
        );
        assert!(config.array("window-rule").0.is_empty());
        config.set(&["window-rule", "[0]", "app-id"], "kitty");
        let (rules, source) = config.array("window-rule");
        assert_eq!(
            (rules.len(), source),
            (1, Source::File),
            "{}",
            config.text()
        );
        assert_eq!(rules[0].get("app-id").and_then(Item::as_str), Some("kitty"));
        // Taken out again: none, still.
        config.remove_from_array("window-rule", 0);
        assert!(
            config.text().contains("window-rule = []"),
            "{}",
            config.text()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An array of tables written inline (`name = [{ ... }]`) is one like
    /// any other: read, left as written by a change elsewhere, and written
    /// as tables, its comments kept, once it changes itself.
    #[test]
    fn an_inline_array_of_tables_is_read_and_changed() {
        let text = "# Mine\nwindow-rule = [\n  # The terminal\n  { app-id = \"foot\", open-maximized = true },\n  \
                    { app-id = \"mpv\" }, # video\n]\nworkspaces = 2\n\n[keyboard]\nlayout = \"us\"\n";
        let mut c = config(text);
        let (rules, source) = c.array("window-rule");
        assert_eq!((rules.len(), source), (2, Source::File));
        let app_id = |c: &Config, i: usize| {
            c.get(&["window-rule", &at(i), "app-id"])
                .0
                .and_then(Item::as_str)
                .map(str::to_string)
        };
        assert_eq!(app_id(&c, 1).as_deref(), Some("mpv"));
        c.set(&["keyboard", "layout"], "de");
        assert_eq!(
            c.text(),
            text.replace("\"us\"", "\"de\""),
            "left as written"
        );

        c.set(&["window-rule", &at(0), "app-id"], "kitty");
        c.set(&["window-rule", &at(2), "app-id"], "new");
        assert_eq!(
            c.text(),
            "workspaces = 2\n\n# Mine\n# The terminal\n[[window-rule]]\napp-id = \"kitty\"\n\
             open-maximized = true\n\n# video\n[[window-rule]]\napp-id = \"mpv\"\n\n\
             [[window-rule]]\napp-id = \"new\"\n\n[keyboard]\nlayout = \"de\"\n"
        );
        let again = config(&c.text());
        assert_eq!(app_id(&again, 2).as_deref(), Some("new"));
    }

    /// An included file's inline array counts too: a rule added to it goes
    /// after its own, copied whole.
    #[test]
    fn an_included_inline_array_is_copied_whole() {
        let dir = std::env::temp_dir().join(format!("pila-settings-inline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("rules.toml"),
            "window-rule = [{ app-id = \"foot\" }]\n",
        )
        .unwrap();
        let mut c =
            Config::from_text(&dir.join("config.toml"), "include = [\"rules.toml\"]\n").unwrap();
        assert_eq!(c.array("window-rule").0.len(), 1);
        c.set(&["window-rule", &at(1), "app-id"], "mpv");
        assert_eq!(
            c.text(),
            "include = [\"rules.toml\"]\n\n[[window-rule]]\napp-id = \"foot\"\n\n\
             [[window-rule]]\napp-id = \"mpv\"\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Taking out what an included rule doesn't set changes nothing: the
    /// config gets no copy of the include's rules.
    #[test]
    fn a_reset_of_what_an_included_rule_lacks_writes_nothing() {
        let dir =
            std::env::temp_dir().join(format!("pila-settings-doc-noop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("rules.toml"),
            "[[window-rule]]\napp-id = \"foot\"\n",
        )
        .unwrap();
        let path = dir.join("config.toml");
        let text = "include = [\"rules.toml\"]\n";
        let mut config = Config::from_text(&path, text).unwrap();
        config.reset(&["window-rule", "[0]", "title"]);
        config.reset(&["window-rule", "[3]", "app-id"]);
        assert_eq!(config.text(), text);
        assert_eq!(
            config.array("window-rule").1,
            Source::Include(dir.join("rules.toml"))
        );
        // What it sets is taken out in the config's own copy.
        config.reset(&["window-rule", "[0]", "app-id"]);
        assert_eq!(config.array("window-rule").1, Source::File);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An include that isn't a file (a FIFO, a device) is refused at once,
    /// as Pila refuses it: reading it would block the app for good.
    #[test]
    fn an_include_that_isnt_a_file_is_refused_at_once() {
        let dir =
            std::env::temp_dir().join(format!("pila-settings-doc-fifo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("fifo.toml");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let path = dir.join("config.toml");
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let opened = Config::from_text(&path, "include = [\"fifo.toml\"]\n");
            let _ = sender.send(opened.is_err());
        });
        let refused = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the FIFO read without blocking");
        assert!(refused);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_array_changed_is_the_files_whole() {
        let mut config = config("");
        assert!(config.array("window-rule").0.is_empty());
        let mut rule = Table::new();
        rule.insert("app-id", toml_edit::value("kitty"));
        config.array_mut("window-rule").unwrap().push(rule);
        assert_eq!(config.text(), "[[window-rule]]\napp-id = \"kitty\"\n");
        let (rules, source) = config.array("window-rule");
        assert_eq!((rules.len(), source), (1, Source::File));
    }

    #[test]
    fn a_file_that_isnt_toml_says_where() {
        let err = Config::from_text(Path::new("/x/config.toml"), "gaps = = 1\n").unwrap_err();
        assert!(err.to_string().starts_with("/x/config.toml: "), "{err}");
    }
}
