//! The nested backend (winit), in a headless Pila as its host.

mod common;

use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use common::client::Client;
use common::TestPila;
use serde_json::Value;

/// How long the nested Pila may take to start, and to quit.
const TIMEOUT: Duration = Duration::from_secs(20);

/// A nested Pila running as a window on a headless one.
struct Nested {
    child: Child,
    dir: PathBuf,
    log_path: PathBuf,
}

impl Nested {
    /// Start one on `host` with `config`, once its output exists: a window
    /// on the host, drawn with EGL. `None` where it can't (no EGL for a
    /// window on the host here: no GPU, no software rendering through
    /// wl_shm): nothing to test.
    fn start(host: &TestPila, name: &str, config: &str) -> Option<Nested> {
        let socket = host.dir.join(&host.display);
        // Apart from the host's directory, which goes with it.
        let dir = std::env::temp_dir().join(format!("pila-nested-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, format!("autostart = []\n{config}")).unwrap();
        let log_path = dir.join("pila.log");
        let child = Command::new(env!("CARGO_BIN_EXE_pila"))
            .args(["--backend", "winit", "--config"])
            .arg(&config_path)
            .env("WAYLAND_DISPLAY", &socket)
            .env_remove("DISPLAY")
            .env("XDG_RUNTIME_DIR", &dir)
            .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("RUST_LOG", "info")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log_path).unwrap())
            .spawn()
            .expect("start the nested pila");
        let mut nested = Nested {
            child,
            dir,
            log_path,
        };
        let started = Instant::now();
        while !nested.log().contains("Creating new Output name=\"winit\"") {
            if let Ok(Some(status)) = nested.child.try_wait() {
                eprintln!(
                    "skipped: the nested pila couldn't start ({status}):\n{}",
                    nested.log()
                );
                return None;
            }
            assert!(
                started.elapsed() < TIMEOUT,
                "the nested pila didn't start:\n{}",
                nested.log()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(nested)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    /// Its Wayland socket, once it has made it.
    fn socket(&self) -> PathBuf {
        self.eventually("its socket", || {
            std::fs::read_dir(&self.dir)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("wayland-") && !n.ends_with(".lock"))
                })
        })
    }

    /// `pila msg <args>` to it, as JSON.
    fn msg(&self, args: &[&str]) -> Value {
        let socket = self.socket();
        let name = socket.file_name().unwrap().to_str().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_pila"))
            .arg("msg")
            .arg("--json")
            .args(args)
            .env("PILA_SOCKET", self.dir.join(format!("pila-{name}.sock")))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}\n{}", self.log());
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Wait for `found` to give something, failing with the log.
    fn eventually<T>(&self, what: &str, mut found: impl FnMut() -> Option<T>) -> T {
        let started = Instant::now();
        loop {
            if let Some(found) = found() {
                return found;
            }
            assert!(started.elapsed() < TIMEOUT, "no {what}:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait for it to quit.
    fn exit_status(&mut self) -> std::process::ExitStatus {
        let started = Instant::now();
        loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                return status;
            }
            if started.elapsed() > TIMEOUT {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("the nested pila runs on:\n{}", self.log());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Nested {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_nested_pila_quits_when_its_host_goes() {
    let host = TestPila::start();
    let Some(mut nested) = Nested::start(&host, "host-goes", "") else {
        return;
    };
    // The host goes (its session ended, it crashed): the nested Pila has no
    // window left and quits, with an error.
    drop(host);
    let status = nested.exit_status();
    let text = nested.log();
    assert!(
        !status.success(),
        "it quit as if asked to: {status}\n{text}"
    );
    assert!(text.contains("lost the host"), "{text}");
    assert!(!text.contains("panicked"), "{text}");
}

/// Its window closed on the host (its close button, `close`): it quits, as
/// if asked to.
#[test]
fn the_host_closing_a_nested_pila_quits_it() {
    let mut host = TestPila::start();
    let Some(mut nested) = Nested::start(&host, "closed", "") else {
        return;
    };
    host.wait_focus("pila");
    assert!(host.msg(&["action", "close"]).status.success());
    let status = nested.exit_status();
    let text = nested.log();
    assert!(status.success(), "{status}\n{text}");
    assert!(!text.contains("panicked"), "{text}");
}

/// Its output is the size of its window: resized by the host (snapped to
/// its left half), the output follows.
#[test]
fn a_nested_pila_follows_its_windows_size() {
    let mut host = TestPila::start();
    let Some(nested) = Nested::start(&host, "resized", "") else {
        return;
    };
    host.wait_focus("pila");
    let size = |nested: &Nested| {
        let outputs = nested.msg(&["outputs"]);
        let output = &outputs["outputs"][0];
        (
            output["width"].as_i64().unwrap(),
            output["height"].as_i64().unwrap(),
        )
    };
    let window_size = |state: &Value| {
        let window = state["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["app_id"] == "pila")
            .cloned()?;
        let (_, _, w, h) = common::rect(&window["geometry"]);
        Some((w, h))
    };
    let before = size(&nested);
    assert_eq!(Some(before), window_size(&host.state()), "its window's");
    assert!(host.msg(&["action", "snap-left"]).status.success());
    let state = host.wait("resized on the host", |s| {
        window_size(s).is_some_and(|size| size != before)
    });
    let after = window_size(&state).unwrap();
    nested.eventually("the output the window's new size", || {
        (size(&nested) == after).then_some(())
    });
}

/// A key held in a nested Pila's app when its window loses the host's
/// keyboard is let go there: the app doesn't see it stuck down.
#[test]
fn keys_held_when_a_nested_pila_loses_the_keyboard_are_let_go() {
    let mut host = TestPila::start();
    let Some(nested) = Nested::start(&host, "unfocused", "") else {
        return;
    };
    host.wait_focus("pila");
    let app = Client::connect(&nested.socket());
    app.window("app").create();
    nested.eventually("the app focused", || {
        let windows = nested.msg(&["windows"]);
        windows["windows"]
            .as_array()?
            .iter()
            .any(|w| w["app_id"] == "app" && w["focused"] == true)
            .then_some(())
    });
    // KEY_A, 30.
    host.key_press("a");
    app.wait("a pressed", |s| {
        s.events.contains(&common::client::Ev::Key {
            key: 30,
            pressed: true,
        })
    });
    let other = host.client();
    other.window("other").create();
    host.wait_focus("other");
    app.wait("a let go", |s| {
        s.events.contains(&common::client::Ev::Key {
            key: 30,
            pressed: false,
        })
    });
    host.key_release("a");
}

/// Output management on a nested Pila: only the scale can change (its
/// window sets the rest); a configuration that moves its output fails, and
/// one that scales it succeeds.
#[test]
fn a_nested_pila_changes_only_its_scale() {
    use wayland_protocols_wlr::output_management::v1::client::zwlr_output_manager_v1::ZwlrOutputManagerV1;
    let host = TestPila::start();
    let Some(nested) = Nested::start(&host, "scaled", "") else {
        return;
    };
    let client = Client::connect(&nested.socket());
    let manager: ZwlrOutputManagerV1 = client.bind("zwlr_output_manager_v1", 4);
    client.wait_logged("zwlr_output_manager_v1", "Done");
    let serial = || {
        client
            .logged("zwlr_output_manager_v1")
            .iter()
            .rev()
            .find_map(|e| {
                e.strip_prefix("Done { serial: ")
                    .and_then(|r| r.trim_end_matches(" }").parse().ok())
            })
            .unwrap()
    };
    let head: wayland_protocols_wlr::output_management::v1::client::zwlr_output_head_v1::ZwlrOutputHeadV1 = client.object("head", "Name { name: \"winit\" }");

    let moved = manager.create_configuration(serial(), &client.qh, "moved".into());
    moved
        .enable_head(&head, &client.qh, "head".into())
        .set_position(100, 0);
    moved.apply();
    client.flush();
    client.wait_logged("moved", "Failed");

    let scaled = manager.create_configuration(serial(), &client.qh, "scaled".into());
    scaled
        .enable_head(&head, &client.qh, "head".into())
        .set_scale(2.0);
    scaled.apply();
    client.flush();
    client.wait_logged("scaled", "Succeeded");
    nested.eventually("scale 2", || {
        (nested.msg(&["outputs"])["outputs"][0]["scale"] == 2.0).then_some(())
    });
}
