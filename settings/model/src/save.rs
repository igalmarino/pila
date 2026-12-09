//! Writing the config: checked by Pila itself first, then put in place at
//! once, so Pila's reload never sees half a file nor one it would refuse.
//!
//! The text goes to a file beside the config (so relative includes resolve
//! as they will), `pila --check-config` reads it as Pila would, and only a
//! file it passes replaces the config: renamed over it, or over the file a
//! symlinked config points to, keeping the link.

use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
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
    pila_from(std::env::var_os("PILA_BIN"), std::env::current_exe().ok())
}

/// `pila_command` for `PILA_BIN`'s value and this program's path.
fn pila_from(bin: Option<OsString>, exe: Option<PathBuf>) -> PathBuf {
    if let Some(bin) = bin.filter(|b| !b.is_empty()) {
        return PathBuf::from(bin);
    }
    if let Some(beside) = exe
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

/// `text` in a new hidden file beside `path`, with `path`'s read and write
/// permissions (0644 for a new config; no set-id, sticky or executable
/// bits), on disk before it's renamed. Made the user's alone, and given
/// those once it's theirs: a private config is never readable meanwhile.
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
        .map(|m| m.permissions().mode() & 0o666)
        .unwrap_or(0o644);
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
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

/// How long `pila --check-config` may take: it reads a few files and
/// makes a keymap, in well under a second.
const CHECK_WITHIN: Duration = Duration::from_secs(10);

/// The environment variables Pila reads as overrides of the config's
/// values (`USAGE` in its `main.rs`): left out of the check, which is of
/// the file alone.
const OVERRIDES: [&str; 3] = ["PILA_MOD", "PILA_TERMINAL", "PILA_LAUNCHER"];

/// `pila --check-config --config tmp`, with none of the environment's
/// overrides (any `PILA_` variable) or logging.
fn check_command(pila: &Path, tmp: &Path) -> Command {
    let mut command = Command::new(pila);
    command
        .arg("--check-config")
        .arg("--config")
        .arg(tmp)
        .env_remove("RUST_LOG");
    for name in OVERRIDES {
        command.env_remove(name);
    }
    for (name, _) in std::env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"PILA_") {
            command.env_remove(name);
        }
    }
    command
}

/// `pila --check-config` on `tmp`, its messages naming `path`.
fn run_check(tmp: &Path, path: &Path, pila: &Path) -> Result<Checked, SaveError> {
    run_check_within(tmp, path, pila, CHECK_WITHIN)
}

/// `run_check`, giving up after `within` (`pila` killed).
fn run_check_within(
    tmp: &Path,
    path: &Path,
    pila: &Path,
    within: Duration,
) -> Result<Checked, SaveError> {
    let no_pila = |err| SaveError::NoPila(pila.to_path_buf(), err);
    let mut child = check_command(pila, tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(no_pila)?;
    // Read as it writes: a full pipe would stop it.
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let stderr = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(no_pila)? {
            break status;
        }
        if started.elapsed() >= within {
            let _ = child.kill();
            let _ = child.wait();
            return Err(no_pila(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("no answer in {} s", within.as_secs_f32()),
            )));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let out = std::process::Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    };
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// A directory of its own for a test.
    fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pila-settings-save-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The files in `dir` but `keep`: what a save left behind.
    fn left_in(dir: &Path, keep: &[&str]) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !keep.contains(&n.as_str()))
            .collect()
    }

    /// A `pila` that answers `--check-config --config FILE` with the shell
    /// `body` (`$3` the file it checks).
    fn fake_pila(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// The check is of the file alone: the environment's overrides of it
    /// (`PILA_MOD`, ...) aren't given to `pila`, or a file Pila refuses
    /// at the next login would pass.
    #[test]
    fn the_check_leaves_out_the_environments_overrides() {
        let command = check_command(Path::new("pila"), Path::new("/tmp/x.toml"));
        let removed: Vec<_> = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        for name in ["PILA_MOD", "PILA_TERMINAL", "PILA_LAUNCHER", "RUST_LOG"] {
            assert!(removed.iter().any(|r| r == name), "{name}: {removed:?}");
        }
    }

    /// A `pila` that never answers ends the check, after a while: a save
    /// can't wait for it for good.
    #[test]
    fn a_check_that_hangs_gives_up() {
        let dir = dir("hang");
        let pila = fake_pila(&dir, "pila", "sleep 30");
        let path = dir.join("config.toml");
        let tmp = write_beside(&path, "").unwrap();
        let started = std::time::Instant::now();
        let checked = run_check_within(&tmp, &path, &pila, Duration::from_millis(300));
        assert!(matches!(checked, Err(SaveError::NoPila(..))), "{checked:?}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A save keeps the file's read and write bits alone: never set-id,
    /// sticky or executable bits a config has no use for.
    #[test]
    fn a_save_keeps_only_the_read_and_write_bits() {
        let dir = dir("mode");
        let path = dir.join("config.toml");
        std::fs::write(&path, "old = true\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o6755)).unwrap();
        let tmp = write_beside(&path, "new = true\n").unwrap();
        let mode = std::fs::metadata(&tmp).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o644, "{mode:o}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What each answer of `pila --check-config` comes to. The fake pilas
    /// run one after another, in one test: a script written while another
    /// thread starts a process may be busy for it (ETXTBSY).
    #[test]
    fn what_pila_says_decides_the_save() {
        let dir = dir("answers");
        let path = dir.join("config.toml");
        std::fs::write(&path, "old = true\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();

        // Taken, with warnings naming the config, not the file checked.
        let ok = fake_pila(
            &bin,
            "ok",
            r#"echo "$3: OK"; echo "warning: $3 has an odd key"; echo "not a warning""#,
        );
        let checked = save(&path, "new = true\n", &ok).unwrap();
        assert_eq!(
            checked.warnings,
            [format!("{} has an odd key", path.display())]
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new = true\n");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "its permissions kept");
        assert!(left_in(&dir, &["config.toml", "bin"]).is_empty());

        // Refused: why, the file untouched.
        let refused = fake_pila(
            &bin,
            "refused",
            r#"echo "$3: invalid"; echo "line 1: no such key"; echo "in $3"; exit 1"#,
        );
        match save(&path, "bad = true\n", &refused) {
            Err(SaveError::Invalid(why)) => {
                assert_eq!(why, format!("line 1: no such key\nin {}", path.display()))
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new = true\n");
        assert!(left_in(&dir, &["config.toml", "bin"]).is_empty());

        // Refused with no reasons: its first line.
        let terse = fake_pila(&bin, "terse", r#"echo "$3: invalid"; exit 1"#);
        match check(&path, "bad = true\n", &terse) {
            Err(SaveError::Invalid(why)) => assert_eq!(why, format!("{}: invalid", path.display())),
            other => panic!("{other:?}"),
        }

        // Crashed (not a refusal), or not there: Pila couldn't say.
        let crashed = fake_pila(&bin, "crashed", r#"echo "oops" >&2; exit 3"#);
        match save(&path, "x = 1\n", &crashed) {
            Err(err @ SaveError::NoPila(..)) => {
                let text = err.to_string();
                assert!(text.contains("oops") && text.contains("crashed"), "{text}");
            }
            other => panic!("{other:?}"),
        }
        match save(&path, "x = 1\n", &bin.join("missing")) {
            Err(SaveError::NoPila(pila, _)) => assert_eq!(pila, bin.join("missing")),
            other => panic!("{other:?}"),
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new = true\n");
        assert!(left_in(&dir, &["config.toml", "bin"]).is_empty());

        // A symlinked config: the file it points to is replaced, the link
        // stays.
        let real = dir.join("dotfiles");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("pila.toml"), "old = true\n").unwrap();
        let link = dir.join("linked.toml");
        std::os::unix::fs::symlink(real.join("pila.toml"), &link).unwrap();
        save(&link, "linked = true\n", &ok).unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read_to_string(real.join("pila.toml")).unwrap(),
            "linked = true\n"
        );
        assert!(left_in(&real, &["pila.toml"]).is_empty());

        // A config that is a directory, or under a file: an error, and
        // nothing left.
        let directory = dir.join("a-directory");
        std::fs::create_dir_all(directory.join("inside")).unwrap();
        assert!(matches!(
            save(&directory, "x = 1\n", &ok),
            Err(SaveError::Io(..))
        ));
        assert!(left_in(
            &dir,
            &[
                "config.toml",
                "bin",
                "dotfiles",
                "linked.toml",
                "a-directory"
            ]
        )
        .is_empty());
        let under_a_file = path.join("config.toml");
        assert!(matches!(
            save(&under_a_file, "x = 1\n", &ok),
            Err(SaveError::Io(..))
        ));
        // A new config, in a directory not made yet: made, 0644.
        let new = dir.join("new/pila/config.toml");
        save(&new, "x = 1\n", &ok).unwrap();
        let mode = std::fs::metadata(&new).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_pila_to_run_is_pila_bin_then_the_one_beside_then_paths() {
        let dir = dir("which");
        std::fs::write(dir.join("pila"), "").unwrap();
        let exe = Some(dir.join("pila-settings"));
        assert_eq!(
            pila_from(Some("/opt/pila".into()), exe.clone()),
            PathBuf::from("/opt/pila")
        );
        assert_eq!(pila_from(Some("".into()), exe.clone()), dir.join("pila"));
        assert_eq!(pila_from(None, exe), dir.join("pila"));
        assert_eq!(
            pila_from(None, Some(dir.join("elsewhere/pila-settings"))),
            PathBuf::from("pila")
        );
        assert_eq!(pila_from(None, None), PathBuf::from("pila"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
