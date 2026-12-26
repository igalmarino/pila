//! The cursor and icon themes installed, in the icon theme paths
//! (`$XDG_DATA_HOME/icons`, `~/.icons`, `$XDG_DATA_DIRS/*/icons`), as
//! libXcursor and Pila look them up: directories with a `cursors` directory,
//! and with an `index.theme` that lists directories of icons.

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

/// The names of the themes in `dirs` whose directory `is_theme`, sorted, each
/// once.
fn themes_in(dirs: &[PathBuf], is_theme: impl Fn(&Path) -> bool) -> Vec<String> {
    let mut themes: Vec<String> = dirs
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .filter(|entry| is_theme(&entry.path()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    themes.sort_by_key(|t| t.to_lowercase());
    themes.dedup();
    themes
}

fn has_cursors(theme: &Path) -> bool {
    theme.join("cursors").is_dir()
}

fn has_icons(theme: &Path) -> bool {
    std::fs::read_to_string(theme.join("index.theme")).is_ok_and(|index| {
        index.lines().any(|line| {
            let (key, value) = line.split_once('=').unwrap_or_default();
            key.trim() == "Directories" && !value.trim().is_empty()
        })
    })
}

/// The cursor themes installed.
pub fn themes() -> Vec<String> {
    themes_in(&icon_dirs(), has_cursors)
}

/// The icon themes installed.
pub fn icon_themes() -> Vec<String> {
    themes_in(&icon_dirs(), has_icons)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_is_a_directory_with_cursors_or_icons_listed_once() {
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
        for (theme, index) in [
            ("a/hicolor", "[Icon Theme]\nDirectories=scalable/apps\n"),
            (
                "b/Adwaita",
                "[Icon Theme]\nName=Adwaita\nDirectories = 16x16/apps\n",
            ),
            ("b/Bibata", "[Icon Theme]\nInherits=hicolor\n"),
        ] {
            std::fs::write(root.join(theme).join("index.theme"), index).unwrap();
        }
        let dirs = [root.join("a"), root.join("b"), root.join("missing")];
        assert_eq!(themes_in(&dirs, has_cursors), ["Adwaita", "Bibata"]);
        assert_eq!(themes_in(&dirs, has_icons), ["Adwaita", "hicolor"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
