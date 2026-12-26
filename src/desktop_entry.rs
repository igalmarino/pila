//! Desktop entries (`<app id>.desktop`): the name and the icon an app goes by.
//! They're files: read on a thread, never on the event loop.

use std::{
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// The most read of a desktop entry.
const MAX_ENTRY: u64 = 64 * 1024;

/// Where shared data is looked for: `$XDG_DATA_HOME` (or `~/.local/share`),
/// then `$XDG_DATA_DIRS` (or `/usr/local/share` and `/usr/share`). Desktop
/// entries are in each's `applications`, icon themes in each's `icons`.
pub(crate) fn data_dirs() -> Vec<PathBuf> {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env("HOME").map(|home| Path::new(&home).join(".local/share")));
    let system = env("XDG_DATA_DIRS")
        .map(|dirs| std::env::split_paths(&dirs).collect::<Vec<_>>())
        .unwrap_or_else(|| vec!["/usr/local/share".into(), "/usr/share".into()]);
    home.into_iter().chain(system).collect()
}

/// The name an app goes by: its desktop entry's `Name` (the first
/// `<app_id>.desktop` in `data_dirs`), else the app id itself; `None` for no
/// app id (apps outside a sandbox often have none).
pub fn app_name(app_id: &str, data_dirs: &[PathBuf]) -> Option<String> {
    let app_id = app_id.trim();
    if app_id.is_empty() {
        return None;
    }
    let name = entry(app_id, data_dirs).and_then(|text| value(&text, "Name"));
    Some(name.unwrap_or_else(|| app_id.to_string()))
}

/// The icon (`Icon`: a name in the icon theme, or a file's path) of a window's
/// app: its desktop entry's, or that of the entry naming its app id otherwise,
/// in another case (`code` for `Code`) or as its `StartupWMClass` (an X11
/// window's class).
pub(crate) fn app_icon(app_id: &str, data_dirs: &[PathBuf]) -> Option<String> {
    if app_id.is_empty() {
        return None;
    }
    let text = entry(app_id, data_dirs).or_else(|| {
        let files = data_dirs
            .iter()
            .filter_map(|dir| std::fs::read_dir(dir.join("applications")).ok())
            .flatten()
            .flatten();
        files.map(|file| file.path()).find_map(|path| {
            if path.extension()? != "desktop" {
                return None;
            }
            let text = read_text(&path, MAX_ENTRY)?;
            let named = path.file_stem()?.to_str()?.eq_ignore_ascii_case(app_id)
                || value(&text, "StartupWMClass")
                    .is_some_and(|class| class.eq_ignore_ascii_case(app_id));
            named.then_some(text)
        })
    })?;
    value(&text, "Icon")
}

/// The first `<app_id>.desktop` in `data_dirs`, its text.
fn entry(app_id: &str, data_dirs: &[PathBuf]) -> Option<String> {
    if !is_file_name(app_id) {
        return None;
    }
    let file = format!("applications/{app_id}.desktop");
    data_dirs
        .iter()
        .find_map(|dir| read_text(&dir.join(&file), MAX_ENTRY))
}

/// Whether a name an app gave (its app id, its icon's) can be a file's: never
/// a path, nor a hidden file.
pub(crate) fn is_file_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\0'])
}

/// `key`'s value in the `[Desktop Entry]` of `text`, if it isn't empty.
fn value(text: &str, key: &str) -> Option<String> {
    let (_, _, value) = lines(text).find(|(group, k, _)| *group == "Desktop Entry" && *k == key)?;
    Some(value.to_string()).filter(|v| !v.is_empty())
}

/// Each `key=value` of `text` (a desktop entry, an icon theme's index) with
/// the `[group]` it's in: group, key, value.
pub(crate) fn lines(text: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut group = "";
    text.lines().filter_map(move |line| {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[') {
            group = name.strip_suffix(']').unwrap_or(name);
            return None;
        }
        let (key, value) = line.split_once('=')?;
        Some((group, key.trim_end(), value.trim_start()))
    })
}

/// A plain file's text, its first `limit` bytes.
pub(crate) fn read_text(path: &Path, limit: u64) -> Option<String> {
    let mut text = String::new();
    open_plain(path)?
        .take(limit)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// A plain file (never a FIFO, which would block), open to read.
pub(crate) fn open_plain(path: &Path) -> Option<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_is_named_by_its_desktop_entry_else_its_id() {
        let dir = std::env::temp_dir().join(format!("pila-app-name-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("applications")).unwrap();
        std::fs::write(
            dir.join("applications/org.example.Browser.desktop"),
            "[Desktop Action new]\nName=New Window\n\n[Desktop Entry]\nName[es]=Navegador\nName=Web Browser\n",
        )
        .unwrap();
        let dirs = [dir.join("missing"), dir.clone()];
        assert_eq!(
            app_name("org.example.Browser", &dirs).as_deref(),
            Some("Web Browser")
        );
        assert_eq!(
            app_name("org.example.Other", &dirs).as_deref(),
            Some("org.example.Other")
        );
        assert_eq!(app_name("", &dirs), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The app id may come from the window an app names (`share_picker.rs`):
    /// it's no path, and a desktop entry that's no plain file isn't read.
    #[test]
    fn an_app_id_reads_no_file_but_its_desktop_entry() {
        let dir = std::env::temp_dir().join(format!("pila-app-path-{}", std::process::id()));
        let apps = dir.join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(dir.join("secret.desktop"), "[Desktop Entry]\nName=Secret\n").unwrap();
        std::fs::write(
            apps.join(".hidden.desktop"),
            "[Desktop Entry]\nName=Hidden\n",
        )
        .unwrap();
        use std::os::unix::ffi::OsStringExt;
        let fifo =
            std::ffi::CString::new(apps.join("fifo.desktop").into_os_string().into_vec()).unwrap();
        // SAFETY: a plain syscall with a valid path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let dirs = vec![dir.clone()];
        for id in ["../secret", "a/../../secret", ".hidden"] {
            assert_eq!(app_name(id, &dirs).as_deref(), Some(id));
        }
        // A FIFO would block the reader until someone writes into it.
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(app_name("fifo", &dirs)));
        let name = receive.recv_timeout(std::time::Duration::from_secs(2));
        assert_eq!(name, Ok(Some("fifo".to_string())), "blocked on the FIFO");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The icon's name comes from the app's own entry, or the one naming its
    /// app id otherwise.
    #[test]
    fn an_apps_icon_is_its_desktop_entrys() {
        let dir = std::env::temp_dir().join(format!("pila-app-icon-{}", std::process::id()));
        let apps = dir.join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        for (file, text) in [
            ("org.example.App", "[Desktop Entry]\nIcon = example-app\n"),
            (
                "code",
                "[Desktop Entry]\nIcon=vscode\n[Desktop Action a]\nIcon=other\n",
            ),
            (
                "gimp",
                "[Desktop Entry]\nIcon=gimp\nStartupWMClass=Gimp-3.0\n",
            ),
            ("plain", "[Desktop Entry]\nName=Plain\nIcon=\n"),
        ] {
            std::fs::write(apps.join(format!("{file}.desktop")), text).unwrap();
        }
        let dirs = [dir.join("missing"), dir.clone()];
        for (app_id, icon) in [
            ("org.example.App", Some("example-app")),
            ("Code", Some("vscode")),
            ("gimp-3.0", Some("gimp")),
            ("plain", None),
            ("other", None),
            ("../applications/code", None),
            ("", None),
        ] {
            assert_eq!(app_icon(app_id, &dirs).as_deref(), icon, "{app_id:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
