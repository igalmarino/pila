//! Where a config's files are: the home directory, and the files an
//! `include` names. The settings app takes this file too (`#[path]` in
//! `settings/model/src/document.rs`), so that both read the same files: it
//! uses the standard library alone.

use std::path::{Path, PathBuf};

/// The home directory, `$HOME`; `None` if it's unset, empty or relative,
/// which would make `~` wherever Pila started.
pub fn home() -> Option<PathBuf> {
    absolute_dir(std::env::var_os("HOME"))
}

/// A directory a variable names, if it's an absolute path (the XDG base
/// directory rules: a relative one is ignored).
pub fn absolute_dir(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|path| path.is_absolute())
}

/// The directory a config's relative `include` paths start from: the config
/// file's (`--config foo.toml`: the current one).
pub fn config_dir(path: Option<&Path>) -> PathBuf {
    path.and_then(Path::parent)
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

/// An `include` entry as a path: `~/` is the home directory, and a relative
/// path is in `dir`, the config's directory.
pub fn resolve_include(dir: &Path, name: &str) -> PathBuf {
    if let Some(rest) = name.strip_prefix("~/") {
        if let Some(home) = home() {
            return home.join(rest);
        }
    }
    dir.join(name)
}
