//! The harness itself: a headless pila starts, reports its state, maps a
//! client's window, takes injected input and quits.

mod common;

use common::*;

#[test]
fn headless_pila_starts_with_one_output() {
    let mut pila = TestPila::start();
    let state = pila.state();
    let outputs = state["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0]["name"], "HEADLESS-1");
    assert_eq!(rect(&outputs[0]["geometry"]), (0, 0, 1280, 800));
    assert!(state["windows"].as_array().unwrap().is_empty());
    assert_eq!(state["workspace"], 1);
}

/// Reading pixels of a screen that doesn't change (`wait_pixel`) keeps
/// nothing: each read's copy of the screen was freed only with the next frame,
/// and a wait of 10 s took gigabytes.
#[test]
fn reading_pixels_of_a_still_screen_doesnt_grow_pila() {
    let mut pila = TestPila::start();
    let own_mb = |pila: &TestPila| -> u64 {
        let status = std::fs::read_to_string(format!("/proc/{}/status", pila.pid())).unwrap();
        let line = status.lines().find(|l| l.starts_with("RssAnon:")).unwrap();
        line.split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u64>()
            .unwrap()
            / 1024
    };
    pila.settle();
    pila.pixel(10.0, 10.0);
    let before = own_mb(&pila);
    // 4 MB each at 1280x800.
    for _ in 0..50 {
        pila.pixel(10.0, 10.0);
    }
    let after = own_mb(&pila);
    assert!(after < before + 50, "{before} MB before, {after} MB after");
}

#[test]
fn a_window_maps_focused_and_is_drawn() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client
        .window("smoke")
        .size(400, 300)
        .color([255, 0, 0, 255])
        .create();
    let w = pila.wait_window("smoke");
    pila.wait_focus("smoke");
    let (x, y, width, height) = rect(&w["geometry"]);
    assert_eq!((width, height), (400, 300));
    let configure =
        client.wait_configure(window, "activated", |c| c.has(client::states::ACTIVATED));
    assert!(configure.has(client::states::ACTIVATED));
    pila.settle();
    assert_eq!(
        pila.pixel((x + width / 2) as f64, (y + height / 2) as f64),
        [0, 0, 255, 255]
    );
}

#[test]
fn bindings_run_from_injected_keys() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("smoke").create();
    pila.wait_focus("smoke");
    pila.combo("Super+Shift+q");
    client.wait("the window to be asked to close", |s| {
        s.windows[window.0].close_requested
    });
}

#[test]
fn quit_binding_exits() {
    let mut pila = TestPila::start();
    // It asks first (`tests/quit_dialog.rs`).
    pila.combo("Super+Shift+e");
    pila.wait("the quit dialog", |s| {
        s["quit_dialog"]["shown"]["text"] == true
    });
    pila.key("Return");
    assert!(pila.wait_exit().success());
}

/// A crash leaves where it happened in the log, without `RUST_BACKTRACE`
/// (a login session doesn't set it): a tester's first report has it.
#[test]
fn a_crash_is_logged_with_its_backtrace() {
    let mut pila = TestPila::start();
    pila.expect_crash();
    pila.request(json!({"cmd": "panic"}));
    assert!(!pila.wait_exit().success());
    let log = pila.log();
    // Pila's own line, up to its fields: the default hook's report follows
    // it, with a backtrace only if `RUST_BACKTRACE` is set (the harness
    // unsets it).
    let crash = log
        .split_once("pila crashed: a test asked for it")
        .and_then(|(_, rest)| rest.split_once(" location="))
        .map(|(message, _)| message)
        .unwrap_or_else(|| panic!("no crash in the log:\n{log}"));
    // The frames, with the function that panicked among them.
    assert!(crash.contains("pila::test_control"), "{log}");
}

/// A client that pila disconnects for a protocol error is named in pila's
/// log, with its process id: often the only trace of why a shell went away.
#[test]
fn a_client_killed_by_a_protocol_error_is_logged() {
    use std::os::fd::AsFd;
    use wayland_protocols_wlr::gamma_control::v1::client::zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1;

    let mut pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrGammaControlManagerV1 = client.bind("zwlr_gamma_control_manager_v1", 1);
    let control =
        manager.get_gamma_control(&client.output("HEADLESS-1"), &client.qh, "gamma".into());
    client.flush();
    client.wait_logged("gamma", "GammaSize");
    // A ramp of the wrong size is a protocol error (invalid_gamma).
    let short = tempfile_with(&[0u8; 10]);
    client.expect_error();
    control.set_gamma(short.as_fd());
    client.flush();
    client.wait_error();
    pila.wait_log(&format!(
        "client disconnected by a protocol error pid={}",
        std::process::id()
    ));
}

/// A file holding `data`, already unlinked.
fn tempfile_with(data: &[u8]) -> std::fs::File {
    use std::io::{Seek, Write};
    let path = std::env::temp_dir().join(format!("pila-ramp-{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    file.write_all(data).unwrap();
    file.rewind().unwrap();
    file
}

/// A file the test creates to let a command go on, made before pila starts:
/// the command waits for it, so pila is up when it ends.
fn go_file(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("pila-go-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

/// `pila -c` waiting for `go`, then running `then`; with
/// `--quit-with-command` if `quits`.
fn started_with_command(go: &std::path::Path, then: &str, quits: bool) -> TestPila {
    TestPila::start_with(Options {
        command: Some(format!(
            "while [ ! -e '{}' ]; do sleep 0.02; done; {then}",
            go.display()
        )),
        args: if quits {
            vec!["--quit-with-command".into()]
        } else {
            vec![]
        },
        ..Options::default()
    })
}

/// `--quit-with-command`: pila quits when `-c`'s command exits, with its
/// exit status (a kiosk, a greeter); not when another program it started
/// does.
#[test]
fn quit_with_command_quits_with_the_commands_exit_status() {
    let go = go_file("status");
    let mut pila = started_with_command(&go, "exit 3", true);
    // Another program pila starts, ending first, isn't the command.
    assert!(pila.msg(&["action", "spawn", "true"]).status.success());
    pila.stays("running", std::time::Duration::from_millis(300), |_| true);
    assert!(pila.alive());
    std::fs::write(&go, "").unwrap();
    assert_eq!(pila.wait_exit().code(), Some(3));
    pila.wait_log("the startup command exited; quitting");
    let _ = std::fs::remove_file(&go);
}

/// The file's `autostart` runs too, before the command, and isn't what
/// pila quits with: a program of it running on (a greeter's idle daemon), or
/// one ending first, leaves pila to the command's own exit.
#[test]
fn quit_with_command_quits_with_the_command_not_autostart() {
    let go = go_file("autostart");
    let mut pila = TestPila::start_with(Options {
        config: "autostart = [\"true\", \"echo up > $XDG_RUNTIME_DIR/up; exec sleep 30\"]\n".into(),
        command: Some(format!(
            "while [ ! -e '{}' ]; do sleep 0.02; done; exit 4",
            go.display()
        )),
        args: vec!["--quit-with-command".into()],
        ..Options::default()
    });
    pila.wait_file("up");
    pila.stays("running", std::time::Duration::from_millis(300), |_| true);
    assert!(pila.alive());
    std::fs::write(&go, "").unwrap();
    assert_eq!(pila.wait_exit().code(), Some(4));
    let _ = std::fs::remove_file(&go);
}

/// A command killed by a signal: pila's status is 128 and the signal's
/// number, as a shell's is.
#[test]
fn quit_with_command_of_a_command_killed_by_a_signal() {
    let go = go_file("signal");
    let mut pila = started_with_command(&go, "kill -TERM $$", true);
    std::fs::write(&go, "").unwrap();
    assert_eq!(pila.wait_exit().code(), Some(128 + libc::SIGTERM));
    let _ = std::fs::remove_file(&go);
}

/// Without `--quit-with-command`, pila goes on after `-c`'s command ends.
#[test]
fn without_quit_with_command_pila_outlives_its_command() {
    let go = go_file("outlives");
    let mut pila = started_with_command(&go, "exit 0", false);
    std::fs::write(&go, "").unwrap();
    pila.wait_log("spawning");
    pila.stays("running", std::time::Duration::from_millis(500), |_| true);
    assert!(pila.alive());
    let _ = std::fs::remove_file(&go);
}

/// A headless pila run to its end with `args`, with no wait for it to be up:
/// its exit status, or a failure if it's still running after `TIMEOUT`
/// (killed then), with its log. `TestPila` waits for the control socket,
/// which a pila that quits at once may never get to.
fn run_to_exit(args: &[&str], env: &[(&str, &str)]) -> std::process::ExitStatus {
    use std::os::unix::fs::PermissionsExt;
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "pila-exit{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let log_path = dir.join("pila.log");
    let log = std::fs::File::create(&log_path).unwrap();
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_pila"));
    cmd.args(["--backend", "headless"]).args(args);
    for var in [
        "WAYLAND_DISPLAY",
        "WAYLAND_SOCKET",
        "DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "NOTIFY_SOCKET",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("XDG_RUNTIME_DIR", &dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("RUST_LOG", "debug,smithay=info")
        .envs(env.iter().copied())
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    let mut child = cmd.spawn().expect("start pila");
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            let log = std::fs::read_to_string(&log_path).unwrap_or_default();
            panic!("pila didn't exit; its log:\n{log}");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let _ = std::fs::remove_dir_all(&dir);
    status
}

/// A command that ends before pila's event loop runs (started at once, with
/// no session bus to wait for) still quits pila: its exit isn't lost.
#[test]
fn quit_with_command_that_ends_at_once() {
    let status = run_to_exit(&["-c", "exit 5", "--quit-with-command"], &[]);
    assert_eq!(status.code(), Some(5));
}

/// A command that can't start at all quits pila at once, as a shell's 127,
/// rather than leaving it running with nothing to wait for. The tests'
/// `PILA_HEADLESS_SHELL` is a shell that isn't there.
#[test]
fn quit_with_command_that_cannot_start() {
    let status = run_to_exit(
        &["-c", "true", "--quit-with-command"],
        &[("PILA_HEADLESS_SHELL", "/nonexistent/sh")],
    );
    assert_eq!(status.code(), Some(127));
}

/// At startup, pila removes the temporary state files a Pila killed between
/// a save and its rename left (its process gone, a minute old), and leaves a
/// fresh one (another Pila's save under way) and the files themselves.
#[test]
fn startup_removes_the_temporary_state_files_a_pila_gone_left() {
    let state = std::env::temp_dir().join(format!("pila-orphans-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    std::fs::create_dir_all(state.join("pila")).unwrap();
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let gone = gone.id();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    let file = |name: &str, modified: Option<std::time::SystemTime>| {
        let file = std::fs::File::create(state.join("pila").join(name)).unwrap();
        if let Some(modified) = modified {
            file.set_modified(modified).unwrap();
        }
    };
    let orphan = format!("grants.json.{gone}.0.tmp");
    file(&orphan, Some(old));
    file("outputs.json.tmp", Some(old));
    file(&format!("sessions.json.{gone}.1.tmp"), None);
    file("shortcuts.json", Some(old));
    let _pila = TestPila::start_with(Options {
        env: vec![("XDG_STATE_HOME".into(), state.display().to_string())],
        ..Options::default()
    });
    let started = std::time::Instant::now();
    let left = || {
        let mut names: Vec<String> = std::fs::read_dir(state.join("pila"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.ends_with(".lock"))
            .collect();
        names.sort();
        names
    };
    let swept = |left: Vec<String>| {
        !left.contains(&orphan) && !left.iter().any(|n| n == "outputs.json.tmp")
    };
    while !swept(left()) && started.elapsed() < TIMEOUT {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let left = left();
    let _ = std::fs::remove_dir_all(&state);
    assert_eq!(
        left,
        [
            format!("sessions.json.{gone}.1.tmp"),
            "shortcuts.json".into()
        ]
    );
}
