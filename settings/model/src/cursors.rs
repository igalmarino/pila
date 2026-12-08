//! The cursor themes installed: directories with a `cursors` directory in
//! the icon theme paths (`$XDG_DATA_HOME/icons`, `~/.icons`,
//! `$XDG_DATA_DIRS/*/icons`), as libXcursor and Pila look them up.

use std::path::{Path, PathBuf};

/// The icon directories, in lookup order.
pub fn icon_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    data_home
        .map(|d| d.join("icons"))
        .into_iter()
        .chain(home.map(|h| h.join(".icons")))
        .chain(
            data_dirs
                .split(':')
                .filter(|d| !d.is_empty())
                .map(|d| Path::new(d).join("icons")),
        )
        .collect()
}

/// The names of the cursor themes in `dirs`, sorted, each once.
pub fn themes_in(dirs: &[PathBuf]) -> Vec<String> {
    let mut themes: Vec<String> = dirs
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .filter(|entry| entry.path().join("cursors").is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    themes.sort_by_key(|t| t.to_lowercase());
    themes.dedup();
    themes
}

/// The cursor themes installed.
pub fn themes() -> Vec<String> {
    themes_in(&icon_dirs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_is_a_directory_with_cursors_listed_once() {
        let root =
            std::env::temp_dir().join(format!("pila-settings-cursors-{}", std::process::id()));
        for dir in [
            "a/Bibata/cursors",
            "a/hicolor/scalable",
            "b/Bibata/cursors",
            "b/Adwaita/cursors",
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let themes = themes_in(&[root.join("a"), root.join("b"), root.join("missing")]);
        assert_eq!(themes, ["Adwaita", "Bibata"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
