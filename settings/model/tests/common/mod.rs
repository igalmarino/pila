//! A headless Pila for the model's tests (`$PILA_BIN`, else the
//! compositor's debug build), stopped when dropped.

// A failed test is meant to panic, its helpers too.
#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub const TIMEOUT: Duration = Duration::from_secs(20);

pub fn pila() -> PathBuf {
    if let Some(bin) = std::env::var_os("PILA_BIN") {
        return bin.into();
    }
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/pila");
    assert!(
        built.is_file(),
        "no {}: run `cargo build` at the repository's root, or set PILA_BIN",
        built.display()
    );
    built
}

/// A headless Pila, stopped when dropped.
pub struct Headless {
    child: Child,
    pub dir: PathBuf,
    /// Its Wayland socket.
    pub socket: PathBuf,
    pub config: PathBuf,
}

impl Drop for Headless {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Headless {
    /// One named `name` (its directory's), with `outputs` and `config`.
    pub fn start(name: &str, outputs: &str, config: &str) -> Headless {
        Headless::start_with(name, outputs, config, &[], &[])
    }

    /// `start`, with `files` (a path in its directory, their text) written
    /// first and `env` set for it.
    pub fn start_with(
        name: &str,
        outputs: &str,
        config: &str,
        files: &[(&str, &str)],
        env: &[(&str, &str)],
    ) -> Headless {
        let dir =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            let file = dir.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let path = dir.join("config.toml");
        std::fs::write(&path, config).unwrap();
        let log = std::fs::File::create(dir.join("pila.log")).unwrap();
        let child = Command::new(pila())
            .args([
                "--backend",
                "headless",
                "--headless-outputs",
                outputs,
                "-c",
                "true",
                "--config",
            ])
            .arg(&path)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &dir)
            .env("XDG_RUNTIME_DIR", &dir)
            .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("LANG", "C.UTF-8")
            .env("RUST_LOG", "info")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("start pila");
        let mut pila = Headless {
            child,
            dir: dir.clone(),
            socket: PathBuf::new(),
            config: path,
        };
        // The control socket appears once Pila is set up.
        let started = Instant::now();
        pila.socket = loop {
            let display = std::fs::read_dir(&dir).unwrap().flatten().find_map(|e| {
                let name = e.file_name().into_string().ok()?;
                name.strip_suffix(".control").map(str::to_string)
            });
            if let Some(display) = display {
                break dir.join(display);
            }
            if started.elapsed() > TIMEOUT {
                panic!("pila didn't start:\n{}", pila.log());
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        pila
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("pila.log")).unwrap_or_default()
    }
}

/// A session bus of its own (`dbus-daemon`), stopped when dropped: given
/// one, a headless Pila serves the desktop portal on it.
pub struct Bus {
    daemon: Child,
    pub address: String,
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

impl Bus {
    pub fn start() -> Bus {
        use std::io::BufRead;
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon (package dbus)");
        let mut address = String::new();
        std::io::BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Bus {
            daemon,
            address: address.trim().to_string(),
        }
    }
}
