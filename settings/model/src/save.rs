//! Writing the config: checked by Pila itself first, then put in place at
//! once, so Pila's reload never sees half a file nor one it would refuse.
//!
//! The text goes to a file beside the config (so relative includes resolve
//! as they will), `pila --check-config` reads it as Pila would, and only a
//! file it passes replaces the config: renamed over it, or over the file a
//! symlinked config points to, keeping the link.

use std::{
    ffi::OsString,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

/// What Pila said of a config it takes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Checked {
    /// Mistakes Pila can tell that don't stop it reading the file.
    pub warnings: Vec<String>,
}

/// Why the config wasn't written.
#[derive(Debug)]
pub enum SaveError {
    /// Pila refuses it: why, as `pila --check-config` says it.
    Invalid(String),
    /// `pila` couldn't be run.
    NoPila(PathBuf, io::Error),
    /// Reading or writing a file failed.
    Io(PathBuf, io::Error),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Invalid(why) => f.write_str(why),
            SaveError::NoPila(pila, err) => write!(f, "can't run {}: {err}", pila.display()),
            SaveError::Io(path, err) => write!(f, "{}: {err}", path.display()),
        }
    }
}

/// The `pila` to check configs with: `$PILA_BIN`, else the one installed
/// beside this program, else the first on `PATH`.
pub fn pila_command() -> PathBuf {
    if let Some(bin) = std::env::var_os("PILA_BIN").filter(|b| !b.is_empty()) {
        return PathBuf::from(bin);
    }
    if let Some(beside) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("pila")))
        .filter(|p| p.is_file())
    {
        return beside;
    }
    PathBuf::from("pila")
}

/// Check `text` as the config at `path`, without writing it there.
pub fn check(path: &Path, text: &str, pila: &Path) -> Result<Checked, SaveError> {
    let tmp = write_beside(path, text)?;
    let checked = run_check(&tmp, path, pila);
    let _ = std::fs::remove_file(&tmp);
    checked
}

/// Write `text` as the config at `path` if Pila takes it.
pub fn save(path: &Path, text: &str, pila: &Path) -> Result<Checked, SaveError> {
    let tmp = write_beside(path, text)?;
    let checked = match run_check(&tmp, path, pila) {
        Ok(checked) => checked,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
    };
    let placed = place(&tmp, path, text);
    if placed.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    placed.map(|()| checked)
}

/// Put the rename that placed `path` on disk too: the directory's entry, as
/// the file's own data already is (`write_beside`). A filesystem that can't
/// sync a directory leaves it to the next sync.
fn sync_dir(path: &Path) {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let _ = std::fs::File::open(dir).and_then(|dir| dir.sync_all());
}

/// Put the checked file `tmp` where `path` is: renamed over it, or over the
/// file a symlinked `path` points to (through a copy beside that one, as a
/// rename can't cross filesystems).
fn place(tmp: &Path, path: &Path, text: &str) -> Result<(), SaveError> {
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    if !is_link {
        std::fs::rename(tmp, path).map_err(|err| SaveError::Io(path.to_path_buf(), err))?;
        sync_dir(path);
        return Ok(());
    }
    let target =
        std::fs::canonicalize(path).map_err(|err| SaveError::Io(path.to_path_buf(), err))?;
    let _ = std::fs::remove_file(tmp);
    let beside = write_beside(&target, text)?;
    std::fs::rename(&beside, &target).map_err(|err| {
        let _ = std::fs::remove_file(&beside);
        SaveError::Io(target.clone(), err)
    })?;
    sync_dir(&target);
    Ok(())
}

/// `text` in a new hidden file beside `path`, with `path`'s permissions
/// (0644 for a new config), on disk before it's renamed.
fn write_beside(path: &Path, text: &str) -> Result<PathBuf, SaveError> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let io = |err| SaveError::Io(path.to_path_buf(), err);
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(io)?;
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(
        ".pila-settings-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = dir.join(name);
    let mode = std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o7777)
        .unwrap_or(0o644);
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    })();
    if let Err(err) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(SaveError::Io(tmp, err));
    }
    Ok(tmp)
}

/// `pila --check-config` on `tmp`, its messages naming `path`.
fn run_check(tmp: &Path, path: &Path, pila: &Path) -> Result<Checked, SaveError> {
    let out = Command::new(pila)
        .arg("--check-config")
        .arg("--config")
        .arg(tmp)
        .env_remove("RUST_LOG")
        .output()
        .map_err(|err| SaveError::NoPila(pila.to_path_buf(), err))?;
    let said = String::from_utf8_lossy(&out.stdout).replace(
        tmp.to_string_lossy().as_ref(),
        path.to_string_lossy().as_ref(),
    );
    let mut lines = said.lines();
    // "<path>: OK", or "<path>: invalid" and why.
    let first = lines.next().unwrap_or_default();
    match out.status.code() {
        Some(0) => Ok(Checked {
            warnings: lines
                .filter_map(|line| line.strip_prefix("warning: "))
                .map(str::to_string)
                .collect(),
        }),
        Some(1) => {
            let why: Vec<&str> = lines.collect();
            Err(SaveError::Invalid(if why.is_empty() {
                first.to_string()
            } else {
                why.join("\n")
            }))
        }
        _ => Err(SaveError::NoPila(
            pila.to_path_buf(),
            io::Error::other(format!(
                "{} {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            )),
        )),
    }
}
