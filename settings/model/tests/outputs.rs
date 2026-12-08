//! The monitors against a headless Pila (`$PILA_BIN`, else the compositor's
//! debug build): what `outputs::watch` reads of them, and a section
//! `outputs::set` writes being the one Pila applies to that monitor.

// A failed test is meant to panic, its helpers too.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use pila_settings_model::{
    document::Config,
    outputs::{self, Head},
    save,
};
use toml_edit::Value;

const TIMEOUT: Duration = Duration::from_secs(20);

fn pila() -> PathBuf {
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
struct Headless {
    child: Child,
    dir: PathBuf,
    socket: PathBuf,
    config: PathBuf,
}

impl Drop for Headless {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Headless {
    fn start(outputs: &str, config: &str) -> Headless {
        let dir =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("outputs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("pila.log")).unwrap_or_default()
    }

    /// Every snapshot of the monitors, as they come.
    fn watch(&self) -> mpsc::Receiver<Vec<Head>> {
        let (send, receive) = mpsc::channel();
        let socket = self.socket.clone();
        std::thread::spawn(move || {
            let _ = outputs::watch(Some(&socket), |heads| send.send(heads).is_ok());
        });
        receive
    }

    /// Change the config with `edit`, save it as the app does, and wait for
    /// a snapshot `done` accepts.
    fn change(
        &self,
        heads: &mpsc::Receiver<Vec<Head>>,
        edit: impl FnOnce(&mut Config),
        done: impl Fn(&[Head]) -> bool,
    ) -> Vec<Head> {
        let mut config = Config::open(&self.config).unwrap();
        edit(&mut config);
        save::save(&self.config, &config.text(), &pila()).unwrap();
        until(heads, done, || self.log())
    }
}

fn until(
    heads: &mpsc::Receiver<Vec<Head>>,
    done: impl Fn(&[Head]) -> bool,
    log: impl Fn() -> String,
) -> Vec<Head> {
    let started = Instant::now();
    let mut last = Vec::new();
    while let Some(left) = TIMEOUT.checked_sub(started.elapsed()) {
        match heads.recv_timeout(left) {
            Ok(now) if done(&now) => return now,
            Ok(now) => last = now,
            Err(_) => break,
        }
    }
    panic!(
        "the monitors never got there; last seen:\n{last:#?}\npila's log:\n{}",
        log()
    );
}

fn head<'a>(heads: &'a [Head], connector: &str) -> &'a Head {
    heads
        .iter()
        .find(|h| h.monitor.connector == connector)
        .unwrap_or_else(|| panic!("no {connector} in {heads:#?}"))
}

#[test]
fn the_section_the_app_writes_is_the_one_pila_applies_to_that_monitor() {
    let pila = Headless::start(
        "HEADLESS-1:1280x800@60=GSM/27GL850/A1,HEADLESS-2:1920x1080@60",
        "# Mine.\n",
    );
    let heads = pila.watch();
    let first = until(&heads, |h| h.len() == 2, || pila.log());
    let desk = head(&first, "HEADLESS-1").clone();
    let laptop = head(&first, "HEADLESS-2").clone();
    assert_eq!(
        (desk.monitor.make.as_str(), desk.monitor.model.as_str()),
        ("GSM", "27GL850")
    );
    assert_eq!(desk.monitor.serial.as_deref(), Some("A1"));
    assert_eq!(desk.monitor.section_name(), "GSM 27GL850 A1");
    assert_eq!(laptop.monitor.section_name(), "HEADLESS-2");
    assert!(desk.enabled && laptop.enabled);
    assert_eq!(desk.scale, 1.0);
    let current = desk.current.expect("a current mode");
    assert_eq!(
        (desk.modes[current].width, desk.modes[current].height),
        (1280, 800)
    );
    assert!(laptop.modes.len() > 1, "{laptop:#?}");
    // A mode that isn't the current one, as the app writes it.
    let other = laptop
        .modes
        .iter()
        .position(|m| (m.width, m.height) != (1920, 1080))
        .unwrap();
    assert_eq!(laptop.pick(Some(&laptop.modes[other].spec())), Some(other));

    let now = pila.change(
        &heads,
        |config| {
            outputs::set(config, &desk.monitor, "scale", Some(Value::from(1.5)));
            outputs::set(config, &desk.monitor, "transform", Some(Value::from("90")));
            let mode = laptop.modes[other].spec();
            outputs::set(config, &laptop.monitor, "mode", Some(Value::from(mode)));
            let place = Value::Array([Value::from(0), Value::from(-400)].into_iter().collect());
            outputs::set(config, &laptop.monitor, "position", Some(place));
        },
        |h| head(h, "HEADLESS-1").scale == 1.5 && head(h, "HEADLESS-2").current == Some(other),
    );
    let (desk_now, laptop_now) = (head(&now, "HEADLESS-1"), head(&now, "HEADLESS-2"));
    assert_eq!(desk_now.transform, "90");
    // The layout moved so that its top-left corner is 0,0: the laptop's
    // screen 400 above the other.
    assert_eq!(laptop_now.position, (0, 0));
    assert_eq!(desk_now.position, (0, 400));
    let text = std::fs::read_to_string(&pila.config).unwrap();
    assert!(text.starts_with("# Mine.\n"), "{text}");
    assert!(text.contains("name = \"GSM 27GL850 A1\""), "{text}");
    assert!(text.contains("name = \"HEADLESS-2\""), "{text}");

    pila.change(
        &heads,
        |config| outputs::set(config, &laptop.monitor, "enabled", Some(Value::from(false))),
        |h| !head(h, "HEADLESS-2").enabled,
    );

    // Back to the defaults: the sections go, and the monitors are as they
    // started.
    let back = pila.change(
        &heads,
        |config| {
            for key in ["scale", "transform"] {
                outputs::set(config, &desk.monitor, key, None);
            }
            for key in ["mode", "position", "enabled"] {
                outputs::set(config, &laptop.monitor, key, None);
            }
        },
        |h| head(h, "HEADLESS-2").enabled && head(h, "HEADLESS-1").scale == 1.0,
    );
    assert_eq!(head(&back, "HEADLESS-1").transform, "normal");
    assert_eq!(std::fs::read_to_string(&pila.config).unwrap(), "# Mine.\n");
}
