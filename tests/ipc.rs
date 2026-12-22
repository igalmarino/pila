//! `pila msg` and the IPC socket: through the real command, and by hand for
//! clients that misbehave.

mod common;

use common::client::Ev;
use common::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// `pila msg <args>` as a program in this session would run it.
fn msg(pila: &TestPila, args: &[&str]) -> Output {
    pila.msg(args)
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn error(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The JSON answer to `pila msg --json <args>`, which must succeed.
#[track_caller]
fn query(pila: &TestPila, args: &[&str]) -> Value {
    let mut all = vec!["--json"];
    all.extend_from_slice(args);
    let out = msg(pila, &all);
    assert!(out.status.success(), "{args:?}: {}", error(&out));
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(answer["ok"], true);
    answer
}

/// `pila msg action <action...>`, which must succeed.
#[track_caller]
fn action(pila: &TestPila, words: &[&str]) {
    let mut all = vec!["action"];
    all.extend_from_slice(words);
    let out = msg(pila, &all);
    assert!(out.status.success(), "{words:?}: {}", error(&out));
}

fn named<'a>(answer: &'a Value, app_id: &str) -> &'a Value {
    answer["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["app_id"] == app_id)
        .unwrap_or_else(|| panic!("no {app_id} in {answer:#}"))
}

/// A connection by hand.
struct Raw {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Raw {
    fn connect(pila: &TestPila) -> Self {
        let (writer, reader) = pila.ipc_connect();
        Self { writer, reader }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
    }

    fn answer(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("bad answer: {line:?}"))
    }

    /// Whether pila hung up.
    fn closed(&mut self) -> bool {
        let mut rest = Vec::new();
        match self.reader.read_to_end(&mut rest) {
            Ok(_) => true,
            // What it hadn't read yet makes it a reset rather than an end.
            Err(err) => err.kind() == std::io::ErrorKind::ConnectionReset,
        }
    }
}

#[test]
fn windows_are_listed_wherever_they_are() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    client.window("gone").create();
    pila.wait_focus("gone");
    pila.combo("Super+Shift+2");
    pila.wait("moved", |s| window_in(s, "gone").unwrap()["workspace"] == 2);
    client.window("small").create();
    pila.wait_focus("small");
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "small").unwrap()["minimized"] == true
    });
    client
        .window("shown")
        .title("A title")
        .size(400, 300)
        .create();
    pila.wait_focus("shown");
    pila.combo("Super+t");
    pila.wait("marked", |s| {
        window_in(s, "shown").unwrap()["always_on_top"] == true
    });
    let state = pila.settle();
    let real = window_in(&state, "shown").unwrap();
    let (x, y, w, h) = rect(&real["geometry"]);

    let answer = query(&pila, &["windows"]);
    assert_eq!(answer["protocol"], 3);
    assert_eq!(answer["windows"].as_array().unwrap().len(), 3);
    let shown = named(&answer, "shown");
    assert_eq!(shown["title"], "A title");
    assert_eq!(shown["workspace"], 1);
    assert_eq!(shown["output"], "A");
    assert_eq!(shown["focused"], true);
    assert_eq!(shown["always_on_top"], true);
    assert_eq!(shown["x11"], false);
    assert_eq!(
        (&shown["x"], &shown["y"], &shown["width"], &shown["height"]),
        (&x.into(), &y.into(), &w.into(), &h.into())
    );
    assert!(!shown["id"].as_str().unwrap().is_empty());
    assert_eq!(named(&answer, "gone")["workspace"], 2);
    assert_eq!(named(&answer, "gone")["focused"], false);
    assert_eq!(named(&answer, "small")["minimized"], true);

    let listed = text(&msg(&pila, &["windows"]));
    assert!(listed.contains("shown: A title"), "{listed}");
    assert!(listed.contains("focused"), "{listed}");
    assert!(listed.contains("on-top"), "{listed}");
    assert_eq!(listed.lines().count(), 3, "{listed}");
}

#[test]
fn outputs_and_workspaces_are_listed() {
    let pila = TestPila::start_with(Options {
        config: "workspaces = 3\n[[output]]\nname = \"B\"\nscale = 2\ntransform = \"90\"\n".into(),
        outputs: Some("A:1280x800@60=Acme/One,B:1000x600@60".into()),
        ..Options::default()
    });
    let answer = query(&pila, &["outputs"]);
    let outputs = answer["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), 2);
    let a = outputs.iter().find(|o| o["name"] == "A").unwrap();
    assert_eq!(a["make"], "Acme");
    assert_eq!(a["model"], "One");
    assert_eq!((&a["x"], &a["y"]), (&0.into(), &0.into()));
    assert_eq!((&a["width"], &a["height"]), (&1280.into(), &800.into()));
    assert_eq!(a["scale"], 1.0);
    assert_eq!(a["transform"], "normal");
    assert_eq!(a["refresh"], 60000);
    let b = outputs.iter().find(|o| o["name"] == "B").unwrap();
    assert_eq!(b["scale"], 2.0);
    assert_eq!(b["transform"], "90");
    let focused: Vec<_> = outputs.iter().filter(|o| o["focused"] == true).collect();
    assert_eq!(focused.len(), 1);
    assert!(text(&msg(&pila, &["outputs"])).contains("1280x800+0+0"));

    let answer = query(&pila, &["workspaces"]);
    let workspaces = answer["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 3);
    assert_eq!(workspaces[0]["index"], 1);
    assert_eq!(workspaces[0]["active"], true);
    assert_eq!(workspaces[1]["active"], false);
    assert!(text(&msg(&pila, &["workspaces"])).contains("1: 0 windows  [active]"));
}

#[test]
fn focused_says_which_window_or_none() {
    let mut pila = TestPila::start();
    assert!(query(&pila, &["focused"])["window"].is_null());
    assert!(text(&msg(&pila, &["focused"])).contains("no window"));
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    assert_eq!(query(&pila, &["focused"])["window"]["app_id"], "a");
    assert!(text(&msg(&pila, &["focused"])).contains("a: "));
}

#[test]
fn version_says_pilas() {
    let pila = TestPila::start();
    let answer = query(&pila, &["version"]);
    assert_eq!(answer["protocol"], 3);
    assert!(answer["version"]
        .as_str()
        .unwrap()
        .starts_with(env!("CARGO_PKG_VERSION")));
    assert!(text(&msg(&pila, &["version"])).starts_with("pila "));
}

#[test]
fn an_action_runs_as_a_binding_would() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    action(&pila, &["workspace", "2"]);
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    action(&pila, &["workspace-prev"]);
    pila.wait_focus("a");
    action(&pila, &["maximize"]);
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == true
    });
    action(&pila, &["toggle-always-on-top"]);
    pila.wait("marked", |s| {
        window_in(s, "a").unwrap()["always_on_top"] == true
    });
    let path = pila.dir.join("spawned");
    action(&pila, &["spawn", "echo done >", path.to_str().unwrap()]);
    pila.wait_file("spawned");
    // "none" does nothing, as in [bindings].
    action(&pila, &["none"]);
}

#[test]
fn switching_windows_takes_one_step_with_no_key_held() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client.window("b").create();
    pila.wait_focus("b");
    action(&pila, &["cycle-focus"]);
    let state = pila.wait_focus("a");
    assert!(state["switch"].is_null(), "{}", state["switch"]);
    action(&pila, &["cycle-focus"]);
    pila.wait_focus("b");
}

#[test]
fn a_bad_action_says_why_and_exits_1() {
    let pila = TestPila::start();
    let out = msg(&pila, &["action", "no-such-action"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(error(&out).contains("unknown action"), "{}", error(&out));
}

#[test]
fn focus_and_close_take_a_window_by_its_id() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    client.window("b").create();
    pila.wait_focus("b");
    pila.combo("Super+Shift+2");
    pila.wait("b moved", |s| window_in(s, "b").unwrap()["workspace"] == 2);
    let answer = query(&pila, &["windows"]);
    let a_id = named(&answer, "a")["id"].as_str().unwrap().to_string();
    let b_id = named(&answer, "b")["id"].as_str().unwrap().to_string();

    // On another workspace: it goes there.
    assert!(msg(&pila, &["focus", &b_id]).status.success());
    let state = pila.wait_focus("b");
    assert_eq!(state["workspace"], 2);

    assert!(msg(&pila, &["close", &a_id]).status.success());
    client.roundtrip();
    assert!(client.with_window(a, |w| w.close_requested));

    for args in [["focus", "no-such-id"], ["close", "no-such-id"]] {
        let out = msg(&pila, &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(error(&out).contains("no window"), "{}", error(&out));
    }
}

/// A dock's click: the window by its id goes, the focus moves on, and
/// `focus` brings it back.
#[test]
fn minimize_takes_a_window_by_its_id_and_focus_brings_it_back() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client.window("b").create();
    pila.wait_focus("b");
    let b_id = named(&query(&pila, &["windows"]), "b")["id"]
        .as_str()
        .unwrap()
        .to_string();

    let out = msg(&pila, &["minimize", &b_id]);
    assert!(out.status.success(), "{}", error(&out));
    pila.wait("b minimized", |s| {
        window_in(s, "b").unwrap()["minimized"] == true
    });
    pila.wait_focus("a");
    assert_eq!(named(&query(&pila, &["windows"]), "b")["minimized"], true);
    // Again: nothing more to do.
    assert!(msg(&pila, &["minimize", &b_id]).status.success());

    assert!(msg(&pila, &["focus", &b_id]).status.success());
    pila.wait_focus("b");
    assert_eq!(named(&query(&pila, &["windows"]), "b")["minimized"], false);

    let out = msg(&pila, &["minimize", "no-such-id"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(error(&out).contains("no window"), "{}", error(&out));
    let out = msg(&pila, &["minimize"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_locked_session_refuses_actions_and_still_answers_questions() {
    let mut pila = TestPila::start();
    let apps = pila.client();
    let a = apps.window("a").create();
    pila.wait_focus("a");
    let locker = pila.client();
    let _lock = locker.lock_session();
    locker.wait_logged("lock", "Locked");
    pila.wait("locked", |s| s["locked"] == true);
    let id = named(&query(&pila, &["windows"]), "a")["id"]
        .as_str()
        .unwrap()
        .to_string();
    for args in [
        vec!["action", "quit"],
        vec!["action", "spawn", "true"],
        vec!["action", "workspace", "2"],
        vec!["focus", &id],
        vec!["close", &id],
        vec!["minimize", &id],
    ] {
        let out = msg(&pila, &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(error(&out).contains("locked"), "{}", error(&out));
    }
    assert!(pila.alive());
    apps.roundtrip();
    assert!(!apps.with_window(a, |w| w.close_requested));
    assert_eq!(window_in(&pila.state(), "a").unwrap()["minimized"], false);
    assert_eq!(pila.state()["workspace"], 1);
    assert!(msg(&pila, &["outputs"]).status.success());
    // Turning the monitors off and on gets past nothing: idling locks, then
    // turns them off.
    action(&pila, &["power-off-monitors"]);
    pila.wait("off", |s| s["outputs"][0]["power"] == false);
    assert_eq!(query(&pila, &["outputs"])["outputs"][0]["power"], false);
    action(&pila, &["power-on-monitors"]);
    pila.wait("on", |s| s["outputs"][0]["power"] == true);
    assert_eq!(query(&pila, &["outputs"])["outputs"][0]["power"], true);
}

#[test]
fn a_bad_request_gets_an_error_and_the_connection_goes_on() {
    let pila = TestPila::start();
    let mut raw = Raw::connect(&pila);
    for bad in [
        &b"not json\n"[..],
        b"[]\n",
        b"{}\n",
        b"{\"request\": 3}\n",
        b"{\"request\": \"nothing\"}\n",
        b"{\"request\": \"action\"}\n",
        b"{\"request\": \"focus\"}\n",
        b"\xff\xfe\n",
        b"\n",
    ] {
        raw.send(bad);
        let answer = raw.answer();
        assert_eq!(answer["ok"], false, "{bad:?}");
        assert!(answer["error"].is_string(), "{bad:?}");
    }
    raw.send(b"{\"request\": \"version\"}\n");
    assert_eq!(raw.answer()["ok"], true);
}

#[test]
fn requests_can_come_together_or_in_pieces() {
    let pila = TestPila::start();
    let mut raw = Raw::connect(&pila);
    raw.send(b"{\"request\": \"version\"}\n{\"request\": \"outputs\"}\n{\"req");
    assert!(raw.answer()["version"].is_string());
    assert!(raw.answer()["outputs"].is_array());
    std::thread::sleep(Duration::from_millis(50));
    raw.send(b"uest\": \"workspaces\"}\n");
    assert!(raw.answer()["workspaces"].is_array());
}

#[test]
fn a_request_too_long_ends_that_connection_only() {
    let mut pila = TestPila::start();
    let mut long = Raw::connect(&pila);
    // More than the limit, with no end of line yet.
    let _ = long.writer.write_all(&vec![b'x'; 200 * 1024]);
    assert!(long.closed());
    // One that does end, past the limit.
    let mut ended = Raw::connect(&pila);
    let mut line = vec![b' '; 65 * 1024];
    line.push(b'\n');
    let _ = ended.writer.write_all(&line);
    assert!(ended.closed());
    assert!(pila.alive());
    assert!(msg(&pila, &["version"]).status.success());
}

#[test]
fn too_many_clients_are_turned_away_until_one_leaves() {
    let pila = TestPila::start();
    let mut clients: Vec<Raw> = (0..32).map(|_| Raw::connect(&pila)).collect();
    // All of them accepted by now.
    let last = clients.last_mut().unwrap();
    last.send(b"{\"request\": \"version\"}\n");
    assert_eq!(last.answer()["ok"], true);
    let out = msg(&pila, &["version"]);
    assert_eq!(out.status.code(), Some(3), "{}", error(&out));
    clients.pop();
    let started = Instant::now();
    while !msg(&pila, &["version"]).status.success() {
        assert!(started.elapsed() < TIMEOUT, "its place wasn't freed");
    }
}

/// Out of file descriptors, a connection to the IPC socket is turned away
/// without spinning on it; `pila msg` works again once descriptors are free.
#[test]
fn running_out_of_file_descriptors_turns_ipc_clients_away_without_spinning() {
    // A client takes two descriptors (its socket and the copy its source
    // reads): with an odd number left, `accept` takes the last one and the
    // copy fails, which must count as turning it away too.
    for room in [4, 5] {
        let mut pila = TestPila::start();
        pila.limit_open_files(room);
        let clients: Vec<Raw> = (0..12).map(|_| Raw::connect(&pila)).collect();
        pila.wait_log("out of file descriptors: an IPC client was turned away");
        std::thread::sleep(Duration::from_millis(500));
        assert!(pila.alive(), "{}", pila.log_tail());
        let warnings = pila.log().matches("out of file descriptors").count();
        assert!(warnings < 10, "{warnings} warnings: {}", pila.log_tail());
        drop(clients);
        let started = Instant::now();
        while !msg(&pila, &["version"]).status.success() {
            assert!(started.elapsed() < TIMEOUT, "pila msg never worked again");
        }
    }
}

#[test]
fn a_client_that_doesnt_read_doesnt_hold_pila_back() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").create();
    pila.wait_focus("a");
    let mut slow = Raw::connect(&pila);
    let request: Vec<u8> = b"{\"request\": \"windows\"}\n".repeat(30_000);
    let writer = slow.writer.try_clone().unwrap();
    let flood = std::thread::spawn(move || {
        let mut writer = writer;
        // Fails once pila hangs up, which is the point.
        let _ = writer.write_all(&request);
    });
    // Meanwhile pila answers others and draws.
    let started = Instant::now();
    let surface = client.surface(window);
    for i in 0..5 {
        assert!(msg(&pila, &["version"]).status.success());
        let tag = format!("frame{i}");
        let _frame = surface.frame(&client.qh, tag.clone());
        client.draw(window, None);
        client.wait_logged(&tag, "Done");
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "it was held back"
    );
    flood.join().unwrap();
    // It got cut off well before all its answers: they'd take over 3 MiB.
    let mut read = Vec::new();
    let _ = slow.reader.read_to_end(&mut read);
    let answers = read.iter().filter(|b| **b == b'\n').count();
    assert!(answers < 30_000, "it got all {answers} answers");
    assert!(pila.alive());
}

#[test]
fn a_client_that_reads_late_gets_all_its_answers() {
    let mut pila = TestPila::start();
    let client = pila.client();
    for name in ["a", "b", "c"] {
        client.window(name).create();
        pila.wait_focus(name);
    }
    let mut raw = Raw::connect(&pila);
    raw.send(b"{\"request\": \"windows\"}\n");
    let size = raw.answer().to_string().len() + 1;
    // More than the socket holds, less than the limit.
    let count = 700 * 1024 / size;
    raw.send(&b"{\"request\": \"windows\"}\n".repeat(count));
    std::thread::sleep(Duration::from_millis(300));
    for i in 0..count {
        let answer = raw.answer();
        assert_eq!(answer["windows"].as_array().unwrap().len(), 3, "answer {i}");
    }
    assert!(pila.alive());
}

#[test]
fn a_client_that_leaves_halfway_does_no_harm() {
    let mut pila = TestPila::start();
    {
        let mut raw = Raw::connect(&pila);
        raw.send(b"{\"request\": \"win");
    }
    {
        // Gone with its answer on the way.
        let mut raw = Raw::connect(&pila);
        raw.send(b"{\"request\": \"windows\"}\n");
    }
    assert!(pila.alive());
    assert!(msg(&pila, &["version"]).status.success());
}

#[test]
fn an_answer_is_written_before_a_quit_ends_pila() {
    let mut pila = TestPila::start();
    let out = msg(&pila, &["action", "quit"]);
    assert!(out.status.success(), "{}", error(&out));
    assert!(pila.wait_exit().success());
}

#[test]
fn a_hangup_or_a_termination_quits_cleanly() {
    // A login session that ends without systemd hangs up its processes.
    for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGINT] {
        let mut pila = TestPila::start();
        let path = pila.ipc_socket();
        // SAFETY: a signal to our own child.
        unsafe { libc::kill(pila.pid() as i32, signal) };
        assert!(pila.wait_exit().success(), "signal {signal}");
        // The cleanup after the event loop ran.
        assert!(!path.exists(), "signal {signal}");
    }
}

/// The headless backend's control socket drives input and reads state: it's
/// the user's alone too.
#[test]
fn the_test_control_socket_is_private() {
    let pila = TestPila::start();
    let path = pila.dir.join(format!("{}.control", pila.display));
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn the_socket_is_private_given_to_programs_and_gone_at_the_end() {
    let mut pila = TestPila::start_with(Options {
        command: Some("printf %s \"$PILA_SOCKET\" > \"$XDG_RUNTIME_DIR/its-socket\"".into()),
        ..Options::default()
    });
    let path = pila.ipc_socket();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(pila.wait_file("its-socket"), path.to_str().unwrap());

    // PILA_SOCKET is enough, wherever it's run from.
    let out = Command::new(env!("CARGO_BIN_EXE_pila"))
        .args(["msg", "version"])
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("XDG_RUNTIME_DIR")
        .env("PILA_SOCKET", &path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", error(&out));

    action(&pila, &["quit"]);
    assert!(pila.wait_exit().success());
    assert!(!path.exists());
}

#[test]
fn a_socket_left_by_a_crash_is_replaced() {
    // The Wayland socket's names go in order, so the first pila in a new
    // directory gets wayland-1 (wayland-0 if that's free).
    let dir = std::env::temp_dir().join(format!("pila-ipc-stale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    for n in 0..4 {
        std::fs::write(dir.join(format!("pila-wayland-{n}.sock")), "left behind").unwrap();
    }
    let mut pila = Command::new(env!("CARGO_BIN_EXE_pila"))
        .args(["--backend", "headless", "--config", "/nonexistent"])
        .args(["-c", "pila msg action quit"])
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env("XDG_RUNTIME_DIR", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .env("XDG_STATE_HOME", &dir)
        .env(
            "PATH",
            format!(
                "{}:{}",
                std::path::Path::new(env!("CARGO_BIN_EXE_pila"))
                    .parent()
                    .unwrap()
                    .display(),
                std::env::var("PATH").unwrap()
            ),
        )
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // It quits through the new socket, or not at all.
    let started = Instant::now();
    let status = loop {
        if let Some(status) = pila.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > TIMEOUT {
            let _ = pila.kill();
            let _ = pila.wait();
            panic!("the socket wasn't replaced");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success());
}

#[test]
fn without_a_pila_it_exits_3_and_says_so() {
    let dir = std::env::temp_dir().join(format!("pila-msg-none-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |envs: &[(&str, &std::ffi::OsStr)]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pila"));
        cmd.args(["msg", "windows"])
            .env_remove("PILA_SOCKET")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("XDG_RUNTIME_DIR");
        for (name, value) in envs {
            cmd.env(name, value);
        }
        cmd.output().unwrap()
    };
    let out = run(&[]);
    assert_eq!(out.status.code(), Some(3));
    assert!(error(&out).contains("PILA_SOCKET"), "{}", error(&out));
    let out = run(&[
        ("WAYLAND_DISPLAY", "wayland-99".as_ref()),
        ("XDG_RUNTIME_DIR", dir.as_os_str()),
    ]);
    assert_eq!(out.status.code(), Some(3));
    assert!(
        error(&out).contains("can't talk to pila"),
        "{}",
        error(&out)
    );
}

#[test]
fn a_pila_that_doesnt_answer_times_out() {
    let dir = std::env::temp_dir().join(format!("pila-msg-silent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("silent.sock");
    let _ = std::fs::remove_file(&path);
    let _listener = UnixListener::bind(&path).unwrap();
    let started = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_pila"))
        .args(["msg", "windows"])
        .env("PILA_SOCKET", &path)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", error(&out));
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn bad_arguments_exit_2_and_show_the_usage() {
    let pila = TestPila::start();
    for args in [
        &[][..],
        &["nothing"],
        &["windows", "extra"],
        &["action"],
        &["focus"],
        &["close", "a", "b"],
    ] {
        let out = msg(&pila, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(error(&out).contains("Usage: pila msg"), "{args:?}");
    }
    let out = msg(&pila, &["--help"]);
    assert!(out.status.success());
    assert!(text(&out).contains("Usage: pila msg"));
}

#[test]
fn a_title_cant_reach_the_terminal_as_it_is() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").title("evil\u{1b}[2Jtitle").create();
    pila.wait_focus("a");
    let listed = text(&msg(&pila, &["windows"]));
    assert!(!listed.contains('\u{1b}'), "{listed:?}");
    assert!(listed.contains("evil?[2Jtitle"), "{listed:?}");
    // The JSON has it as it is, escaped.
    assert_eq!(
        named(&query(&pila, &["windows"]), "a")["title"],
        "evil\u{1b}[2Jtitle"
    );
}

/// The C1 controls (U+0080 to U+009F, CSI among them, which some terminals
/// take as ESC [) and DEL aren't escaped by JSON's rules: `--json` escapes
/// them too, so the JSON printed holds none, and says the same.
#[test]
fn a_title_cant_reach_the_terminal_through_json() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").title("evil\u{9b}2J\u{7f}title").create();
    pila.wait_focus("a");
    let out = msg(&pila, &["--json", "windows"]);
    let printed = text(&out);
    assert!(!printed.contains(['\u{9b}', '\u{7f}']), "{printed:?}");
    assert_eq!(
        named(&query(&pila, &["windows"]), "a")["title"],
        "evil\u{9b}2J\u{7f}title"
    );
}

// --- Events ------------------------------------------------------------------

/// A raw subscription: the answer, then events, one per line.
struct Subscription {
    reader: BufReader<UnixStream>,
}

impl Subscription {
    fn new(pila: &TestPila, events: Option<&[&str]>) -> (Subscription, Value) {
        let mut stream = UnixStream::connect(pila.ipc_socket()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let request = match events {
            Some(events) => serde_json::json!({ "request": "subscribe", "events": events }),
            None => serde_json::json!({ "request": "subscribe" }),
        };
        writeln!(stream, "{request}").unwrap();
        let mut subscription = Subscription {
            reader: BufReader::new(stream),
        };
        let answer = subscription.line().expect("an answer");
        (subscription, answer)
    }

    /// The next line, or `None` if none comes within the read timeout.
    fn line(&mut self) -> Option<Value> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(n) if n > 0 => Some(serde_json::from_str(&line).unwrap()),
            _ => None,
        }
    }

    /// The next `kind` event for which `f` holds, skipping others.
    #[track_caller]
    fn wait(&mut self, kind: &str, what: &str, f: impl Fn(&Value) -> bool) -> Value {
        loop {
            let event = self
                .line()
                .unwrap_or_else(|| panic!("no {kind} event: {what}"));
            if event["event"] == kind && f(&event) {
                return event;
            }
        }
    }

    /// The events that come within `time`.
    fn during(&mut self, time: Duration) -> Vec<Value> {
        self.reader.get_ref().set_read_timeout(Some(time)).unwrap();
        let mut events = Vec::new();
        while let Some(event) = self.line() {
            events.push(event);
        }
        events
    }
}

fn app_ids(event: &Value) -> Vec<String> {
    event["windows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["app_id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_subscriber_gets_the_state_then_each_change() {
    let pila = TestPila::start();
    let (mut events, answer) = Subscription::new(&pila, None);
    assert_eq!(answer["ok"], true);
    assert_eq!(answer["protocol"], 3);
    // First, each kind as it is.
    let first: Vec<Value> = (0..3).map(|_| events.line().unwrap()).collect();
    let kinds: Vec<&str> = first.iter().map(|e| e["event"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["windows", "workspaces", "outputs"]);
    assert_eq!(first[0]["windows"], serde_json::json!([]));
    assert_eq!(first[2]["outputs"][0]["name"], "HEADLESS-1");

    let client = pila.client();
    let a = client.window("a").create();
    let opened = events.wait("windows", "a opens", |e| app_ids(e) == ["a"]);
    let window = &opened["windows"][0];
    assert!(window["x"].is_i64() && window["width"] == 400, "{window}");
    assert_eq!(window["workspace"], 1);
    // Each change comes once, in the same order as the first events.
    events.wait("workspaces", "a counted", |e| {
        e["workspaces"][0]["windows"] == 1
    });
    client.request(a, |t| t.set_title("renamed".into()));
    events.wait("windows", "the new title", |e| {
        e["windows"][0]["title"] == "renamed"
    });
    action(&pila, &["workspace", "2"]);
    events.wait("workspaces", "workspace 2 active", |e| {
        e["workspaces"][1]["active"] == true
    });
    client.destroy(a);
    events.wait("windows", "a gone", |e| app_ids(e).is_empty());
}

/// A kind named twice (or a thousand times) is one subscription: its state
/// comes once, and each change once.
#[test]
fn a_kind_named_again_in_a_subscription_comes_once() {
    let pila = TestPila::start();
    let names = vec!["workspaces"; 1000];
    let (mut events, answer) = Subscription::new(&pila, Some(&names));
    assert_eq!(answer["ok"], true);
    let first = events.during(Duration::from_millis(300));
    assert_eq!(first.len(), 1, "{} events", first.len());
    assert_eq!(first[0]["event"], "workspaces");
}

#[test]
fn a_subscriber_gets_only_what_it_asked_for_and_a_drag_once_done() {
    let mut pila = TestPila::start();
    let (mut workspaces, _) = Subscription::new(&pila, Some(&["workspaces"]));
    assert_eq!(workspaces.line().unwrap()["event"], "workspaces");
    let client = pila.client();
    client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    workspaces.wait("workspaces", "a counted", |e| {
        e["workspaces"][0]["windows"] == 1
    });

    // A drag changes where the window is in every frame; events say so once,
    // when it's let go.
    let (mut windows, first) = Subscription::new(&pila, Some(&["windows"]));
    assert_eq!(first["ok"], true);
    let before = windows.line().unwrap();
    let start = named(&before, "a")["x"].as_i64().expect("x in events");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    pila.key_press("Super");
    pila.press("left");
    for _ in 0..5 {
        pila.move_by(20.0, 10.0);
    }
    pila.wait("moved", |s| geometry_in(s, "a").0 == x + 100);
    let moving = windows.during(Duration::from_millis(300));
    assert!(moving.is_empty(), "{moving:?}");
    pila.release("left");
    pila.key_release("Super");
    let done = windows.during(Duration::from_millis(500));
    assert_eq!(done.len(), 1, "{done:?}");
    let now = &query(&pila, &["windows"]);
    for field in ["x", "y", "width", "height"] {
        assert_eq!(
            named(&done[0], "a")[field],
            named(now, "a")[field],
            "{field}"
        );
    }
    assert_eq!(named(&done[0], "a")["x"], start + 100);
    let other = workspaces.during(Duration::from_millis(100));
    assert!(
        other.iter().all(|e| e["event"] == "workspaces"),
        "{other:?}"
    );
}

/// A window moved by an action has its new place in the next event.
#[test]
fn a_subscriber_hears_where_a_window_went() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    let (mut windows, _) = Subscription::new(&pila, Some(&["windows"]));
    let before = windows.line().unwrap();
    let start = named(&before, "a")["x"].clone();
    action(&pila, &["snap-right"]);
    let event = windows.wait("windows", "a snapped", |e| {
        named(e, "a")["x"] != start && named(e, "a")["snapped"] == "right"
    });
    let event = if named(&event, "a")["width"] == 300 {
        // The client's new size comes with its next commit.
        windows.wait("windows", "a resized", |e| named(e, "a")["width"] != 300)
    } else {
        event
    };
    let now = &query(&pila, &["windows"]);
    for field in ["x", "y", "width", "height"] {
        assert_eq!(named(&event, "a")[field], named(now, "a")[field], "{field}");
    }
}

/// The pointer moving onto another monitor changes which is focused: a
/// subscriber hears it, though moving within one does nothing else of the
/// sort (`process_input_event` leaves the housekeeping out then).
#[test]
fn a_subscriber_hears_the_pointer_move_to_another_monitor() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    pila.move_to(600.0, 400.0);
    pila.settle();
    let (mut events, _) = Subscription::new(&pila, Some(&["outputs"]));
    let focused = |e: &Value, name: &str| {
        e["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == name && o["focused"] == true)
    };
    let first = events.line().unwrap();
    assert!(focused(&first, "A"), "{first}");
    for i in 0..20 {
        pila.move_by(if i % 2 == 0 { 5.0 } else { -5.0 }, 0.0);
    }
    pila.move_to(1280.0 + 500.0, 400.0);
    events.wait("outputs", "B focused", |e| focused(e, "B"));
}

#[test]
fn subscribing_to_something_unknown_says_so() {
    let pila = TestPila::start();
    let (_, answer) = Subscription::new(&pila, Some(&["weather"]));
    assert_eq!(answer["ok"], false);
    assert!(
        answer["error"].as_str().unwrap().contains("weather"),
        "{answer}"
    );
}

#[test]
fn pila_msg_subscribe_prints_events_as_they_come_until_pila_quits() {
    let mut pila = TestPila::start();
    let mut child = pila
        .msg_command(&["subscribe", "workspaces"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    assert_eq!(line, "== workspaces\n");
    line.clear();
    out.read_line(&mut line).unwrap();
    assert!(line.starts_with("1: 0 windows  [active]"), "{line:?}");
    action(&pila, &["workspace", "2"]);
    let mut seen = String::new();
    while !seen.contains("2: 0 windows  [active]") {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0, "{seen}");
        seen.push_str(&line);
    }
    // Pila quitting ends it, cleanly.
    action(&pila, &["quit"]);
    assert!(pila.wait_exit().success());
    let status = child.wait().unwrap();
    assert!(status.success(), "{status}");
}

fn layout_names(layouts: &Value) -> Vec<String> {
    layouts
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap().to_string())
        .collect()
}

/// `keyboard` lists the layouts; `switch-layout` changes the one in use
/// (next and prev wrap around), the focused app gets it, and subscribers
/// hear about it, also when an xkb option switches it.
#[test]
fn keyboard_layouts_are_listed_switched_and_followed() {
    let mut pila = TestPila::start_with(Options {
        config: "[keyboard]\nlayout = \"us,de\"\noptions = \"grp:caps_toggle\"\n".into(),
        ..Options::default()
    });
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let (mut events, _) = Subscription::new(&pila, Some(&["keyboard"]));
    let first = events.line().unwrap();
    assert_eq!(first["event"], "keyboard");
    assert_eq!(layout_names(&first["layouts"]), ["English (US)", "German"]);
    assert_eq!(first["layouts"][0]["active"], true);

    action(&pila, &["switch-layout", "next"]);
    events.wait("keyboard", "German", |e| e["layouts"][1]["active"] == true);
    app.wait("the app types in German", |s| {
        s.events
            .iter()
            .rfind(|e| matches!(e, Ev::Modifiers { .. }))
            .is_some_and(|e| matches!(e, Ev::Modifiers { group: 1, .. }))
    });
    action(&pila, &["switch-layout", "1"]);
    events.wait("keyboard", "English again", |e| {
        e["layouts"][0]["active"] == true
    });
    action(&pila, &["switch-layout", "prev"]);
    events.wait("keyboard", "around to German", |e| {
        e["layouts"][1]["active"] == true
    });
    pila.key("code:66"); // Caps Lock switches layouts with this option
    events.wait("keyboard", "back to English", |e| {
        e["layouts"][0]["active"] == true
    });

    let answer = query(&pila, &["keyboard"]);
    assert_eq!(layout_names(&answer["layouts"]), ["English (US)", "German"]);
    assert!(
        text(&msg(&pila, &["keyboard"])).contains("1: English (US)  [active]"),
        "{}",
        text(&msg(&pila, &["keyboard"]))
    );
    let out = msg(&pila, &["action", "switch-layout", "0"]);
    assert_eq!(out.status.code(), Some(1), "{}", error(&out));
}

/// `colors` gives `[colors]` as the config writes them, for clients that
/// look like Pila (a bar's or launcher's theme); subscribers hear of a change
/// when the config is saved, and of nothing else.
#[test]
fn colors_are_listed_and_followed() {
    let mut pila = TestPila::start_with(Options {
        config: "[colors]\nbar = \"#102030\"\n".into(),
        ..Options::default()
    });
    let answer = query(&pila, &["colors"]);
    assert_eq!(answer["colors"]["bar"], "#102030", "{answer}");
    // The rest are the example's.
    assert_eq!(answer["colors"]["bar_inactive"], "#26272b", "{answer}");
    assert_eq!(answer["colors"]["snap_preview"], "#6b9be64d", "{answer}");
    // Every color of [colors], and only those.
    let example = include_str!("../config.example.toml");
    let section = example.split("\n[colors]\n").nth(1).unwrap();
    let section = section.split("\n\n").next().unwrap();
    let keys = section.lines().filter(|l| !l.starts_with('#')).count();
    assert_eq!(
        answer["colors"].as_object().unwrap().len(),
        keys,
        "{answer}"
    );
    let shown = text(&msg(&pila, &["colors"]));
    assert!(shown.contains("bar  #102030\n"), "{shown}");

    let (mut events, _) = Subscription::new(&pila, Some(&["colors"]));
    let first = events.line().unwrap();
    assert_eq!(first["event"], "colors");
    assert_eq!(first["colors"], answer["colors"]);

    // Another setting changes: no colors event.
    pila.write_config("[colors]\nbar = \"#102030\"\n[cursor]\nshake-to-find = false\n");
    let quiet = events.during(Duration::from_millis(1500));
    assert!(quiet.is_empty(), "{quiet:?}");
    pila.write_config("[colors]\nbar = \"#102030\"\nhover = \"#abcdef\"\n");
    let changed = events.wait("colors", "the new hover", |e| {
        e["colors"]["hover"] == "#abcdef"
    });
    assert_eq!(changed["colors"]["bar"], "#102030");
}

/// A lock screen may offer to switch the keyboard layout (to type the
/// password in another): `switch-layout` runs while locked, as the
/// monitors' power actions do; that gets past nothing.
#[test]
fn the_layout_can_be_switched_while_locked() {
    let mut pila = TestPila::start_with(Options {
        config: "[keyboard]\nlayout = \"us,de\"\n".into(),
        ..Options::default()
    });
    let locker = pila.client();
    let _lock = locker.lock_session();
    locker.wait_logged("lock", "Locked");
    pila.wait("locked", |s| s["locked"] == true);
    action(&pila, &["switch-layout", "next"]);
    assert_eq!(query(&pila, &["keyboard"])["layouts"][1]["active"], true);
}

/// Whether the config file is in use, and why not: for a bar to show with
/// no notification daemon to tell it.
#[test]
fn a_subscriber_hears_the_config_fail_and_come_back() {
    let mut pila = TestPila::with_config("workspaces = 2\n");
    let config = query(&pila, &["config"]);
    assert_eq!(config["config"]["error"], Value::Null, "{config}");
    assert_eq!(
        config["config"]["warnings"],
        serde_json::json!([]),
        "{config}"
    );
    assert!(text(&msg(&pila, &["config"])).contains("in use"));
    let (mut events, _) = Subscription::new(&pila, Some(&["config"]));
    let first = events.line().unwrap();
    assert_eq!(first["config"]["error"], Value::Null, "{first}");
    pila.wait_log("watching the config for changes");
    pila.write_config("workspaces = \"two\"\n");
    let failed = events.wait("config", "the error", |e| e["config"]["error"].is_string());
    let error = failed["config"]["error"].as_str().unwrap();
    assert!(error.contains("invalid type"), "{failed}");
    assert!(text(&msg(&pila, &["config"])).contains("invalid type"));
    pila.write_config("workspaces = 3\n");
    events.wait("config", "fixed", |e| e["config"]["error"].is_null());
}

/// A subscriber that's done sending (`shutdown(SHUT_WR)`, as `socat -u` or a
/// script's here-document does) keeps getting events.
#[test]
fn a_subscriber_done_sending_keeps_getting_events() {
    let mut pila = TestPila::with_config("workspaces = 2\n");
    let (mut events, _) = Subscription::new(&pila, Some(&["workspaces"]));
    events.line().unwrap();
    events
        .reader
        .get_ref()
        .shutdown(std::net::Shutdown::Write)
        .unwrap();
    pila.settle();
    pila.combo("Super+2");
    events.wait("workspaces", "the second shown", |e| {
        e["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["index"] == 2 && w["active"] == true)
    });
}

/// A half-closed subscriber (`shutdown(SHUT_WR)`) that closes its socket
/// frees its client slot even if no subscribed event ever fires.
#[test]
fn a_half_closed_subscriber_that_exits_frees_its_slot() {
    let mut pila = TestPila::start();
    // More than IPC's MAX_CLIENTS (32): leaked slots would turn away new
    // clients once all 32 are taken.
    for _ in 0..35 {
        let (mut events, _) = Subscription::new(&pila, Some(&["colors"]));
        events.line().unwrap();
        events
            .reader
            .get_ref()
            .shutdown(std::net::Shutdown::Write)
            .unwrap();
        pila.settle();
        drop(events);
        pila.settle();
    }
    let reply = query(&pila, &["version"]);
    assert_eq!(reply["ok"], true, "{reply}");
}

/// A subscriber that pipelines more than `REQUESTS_PER_WAKE` (64) requests
/// before `subscribe` and immediately calls `shutdown(SHUT_WR)` still keeps
/// its subscription alive for subsequent events.
#[test]
fn a_pipelined_subscribe_done_sending_keeps_getting_events() {
    let mut pila = TestPila::with_config("workspaces = 2\n");
    let mut stream = std::os::unix::net::UnixStream::connect(pila.ipc_socket()).unwrap();
    let mut batch = String::new();
    for _ in 0..64 {
        batch.push_str("{\"request\":\"version\"}\n");
    }
    batch.push_str("{\"request\":\"subscribe\",\"events\":[\"workspaces\"]}\n");
    std::io::Write::write_all(&mut stream, batch.as_bytes()).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut reader = std::io::BufReader::new(stream);
    let mut line = String::new();
    for _ in 0..64 {
        line.clear();
        assert!(std::io::BufRead::read_line(&mut reader, &mut line).unwrap() > 0);
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["ok"], true, "{v}");
    }
    // Subscribe reply and initial workspaces snapshot.
    line.clear();
    assert!(std::io::BufRead::read_line(&mut reader, &mut line).unwrap() > 0);
    let sub: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(sub["ok"], true, "{sub}");
    line.clear();
    assert!(std::io::BufRead::read_line(&mut reader, &mut line).unwrap() > 0);
    let first: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(first["event"], "workspaces", "{first}");
    pila.settle();
    pila.combo("Super+2");
    line.clear();
    let n = std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
    assert!(n > 0, "subscriber disconnected before the next event");
    let next: Value = serde_json::from_str(&line).unwrap();
    assert!(
        next["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["index"] == 2 && w["active"] == true),
        "{next}"
    );
}

/// `config` names the file Pila reads (`--config` here), so a settings app
/// edits the one in use.
#[test]
fn the_config_reply_names_the_file_in_use() {
    let pila = TestPila::with_config("workspaces = 2\n");
    let config = query(&pila, &["config"]);
    assert_eq!(
        config["config"]["path"],
        pila.config_path.to_str().unwrap(),
        "{config}"
    );
}

/// A config that can't be read at startup is told the same way: Pila runs
/// on the defaults.
#[test]
fn an_invalid_config_at_startup_is_listed() {
    let pila = TestPila::with_config("workspaces = \"two\"\n");
    let config = query(&pila, &["config"]);
    assert!(config["config"]["error"].is_string(), "{config}");
}

/// With every monitor off nothing is drawn, and events go out after frames:
/// a shell must still hear that they went off, and back on.
#[test]
fn a_subscriber_hears_the_monitors_go_off_and_on() {
    let mut pila = TestPila::start();
    let (mut outputs, _) = Subscription::new(&pila, Some(&["outputs"]));
    assert_eq!(outputs.line().unwrap()["outputs"][0]["power"], true);
    action(&pila, &["power-off-monitors"]);
    outputs.wait("outputs", "off", |e| e["outputs"][0]["power"] == false);
    pila.key("a");
    outputs.wait("outputs", "on again", |e| e["outputs"][0]["power"] == true);
}

/// Without `--json` too, `outputs` says which monitors are off.
#[test]
fn the_outputs_listing_says_which_monitors_are_off() {
    let mut pila = TestPila::start();
    assert!(!text(&msg(&pila, &["outputs"])).contains("off]"));
    action(&pila, &["power-off-monitors"]);
    pila.wait("off", |s| s["outputs"][0]["power"] == false);
    let listing = text(&msg(&pila, &["outputs"]));
    assert!(
        listing.contains("HEADLESS-1") && listing.contains("[focused, off]"),
        "{listing}"
    );
}

// --- The window switch -------------------------------------------------------

/// The ids of the windows `app_ids` (as `windows` lists them), in that order.
fn ids_of(pila: &TestPila, app_ids: &[&str]) -> Vec<Value> {
    let windows = query(pila, &["windows"]);
    app_ids
        .iter()
        .map(|app_id| named(&windows, app_id)["id"].clone())
        .collect()
}

/// The switch's windows (most recent first) and the one selected, as ids,
/// reach `switch` subscribers at each step; its end comes as null, also when
/// it ends where it started with nothing new to draw.
#[test]
fn a_subscriber_follows_the_window_switch() {
    let mut pila = TestPila::start();
    let client = pila.client();
    for name in ["a", "b", "c"] {
        client.window(name).create();
        pila.wait_focus(name);
    }
    let [c, b, a]: [Value; 3] = ids_of(&pila, &["c", "b", "a"]).try_into().unwrap();
    let (mut events, _) = Subscription::new(&pila, Some(&["switch"]));
    assert_eq!(
        events.line().unwrap(),
        serde_json::json!({ "event": "switch", "switch": null })
    );
    assert!(query(&pila, &["switch"])["switch"].is_null());

    pila.key_press("Alt");
    pila.key("Tab");
    let event = events.wait("switch", "the switch starts", |e| e["switch"].is_object());
    let switch = &event["switch"];
    assert_eq!(switch["windows"], serde_json::json!([c, b, a]));
    assert_eq!(switch["selected"], b);
    assert_eq!(switch["output"], "HEADLESS-1");
    assert_eq!(query(&pila, &["switch"])["switch"], *switch);
    pila.key("Tab");
    events.wait("switch", "a step on", |e| e["switch"]["selected"] == a);
    pila.key_press("Shift");
    pila.key("Tab");
    pila.key_release("Shift");
    events.wait("switch", "a step back", |e| e["switch"]["selected"] == b);
    pila.key("Tab");
    pila.key("Tab");
    // Back on c, which was in front all along: the end draws nothing new.
    events.wait("switch", "around to c", |e| e["switch"]["selected"] == c);
    pila.key_release("Alt");
    events.wait("switch", "the switch ends", |e| e["switch"].is_null());
    pila.wait_focus("c");
}

/// A window that closes mid-switch leaves its list; a minimized one is in it.
#[test]
fn the_switch_event_lists_minimized_windows_and_drops_closed_ones() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let mut handles = Vec::new();
    for name in ["a", "b", "c"] {
        handles.push(client.window(name).create());
        pila.wait_focus(name);
    }
    let [c, b, a]: [Value; 3] = ids_of(&pila, &["c", "b", "a"]).try_into().unwrap();
    msg(&pila, &["minimize", a.as_str().unwrap()]);
    pila.wait("a minimized", |s| {
        window_in(s, "a").is_some_and(|w| w["minimized"] == true)
    });
    let (mut events, _) = Subscription::new(&pila, Some(&["switch"]));
    events.line();
    pila.key_press("Alt");
    pila.key("Tab");
    events.wait("switch", "a among them", |e| {
        e["switch"]["windows"] == serde_json::json!([c, b, a])
    });
    client.destroy(handles[1]);
    events.wait("switch", "b gone from it", |e| {
        e["switch"]["windows"] == serde_json::json!([c, a])
    });
    pila.key_release("Alt");
    events.wait("switch", "the switch ends", |e| e["switch"].is_null());
}

/// Whatever ends a switch besides the keys ends it for subscribers too.
#[test]
fn a_switch_ended_by_a_workspace_switch_a_click_or_focus_says_so() {
    let mut pila = TestPila::start();
    let client = pila.client();
    for name in ["a", "b"] {
        client.window(name).create();
        pila.wait_focus(name);
    }
    let (mut events, _) = Subscription::new(&pila, Some(&["switch"]));
    events.line();
    pila.key_press("Alt");
    pila.key("Tab");
    events.wait("switch", "started", |e| e["switch"].is_object());
    action(&pila, &["workspace", "2"]);
    events.wait("switch", "ended by the workspace", |e| {
        e["switch"].is_null()
    });
    pila.key_release("Alt");
    action(&pila, &["workspace", "1"]);

    pila.key_press("Alt");
    pila.key("Tab");
    events.wait("switch", "started again", |e| e["switch"].is_object());
    pila.click("left");
    events.wait("switch", "ended by the click", |e| e["switch"].is_null());
    pila.key_release("Alt");

    // A switcher's click: `focus` ends it on that window, Alt still held.
    let [b, a]: [Value; 2] = ids_of(&pila, &["b", "a"]).try_into().unwrap();
    msg(&pila, &["focus", a.as_str().unwrap()]);
    pila.wait_focus("a");
    pila.key_press("Alt");
    pila.key("Tab");
    pila.key("Tab");
    events.wait("switch", "back on a", |e| e["switch"]["selected"] == a);
    msg(&pila, &["focus", b.as_str().unwrap()]);
    events.wait("switch", "ended by focus", |e| e["switch"].is_null());
    pila.wait_focus("b");
    pila.key_release("Alt");
}

#[test]
fn pila_msg_switch_says_when_there_is_none() {
    let pila = TestPila::start();
    assert_eq!(text(&msg(&pila, &["switch"])), "no window switch\n");
}

/// A client sending requests nonstop (one write of thousands) doesn't hold
/// the loop: Pila answers a few at a time, every one in order, and another
/// client is answered meanwhile, soon. The worst wait of each of three
/// floods, the shortest of them: a slow runner's hiccup in one isn't Pila's
/// (debug build: 0.7 ms alone, 5 under the whole suite; 15 and 40 when all
/// of a write was answered at once).
#[test]
fn a_client_flooding_requests_doesnt_hold_the_loop() {
    let pila = TestPila::start();
    let best = (0..3)
        .map(|_| worst_wait_during_a_flood(&pila))
        .min()
        .unwrap();
    assert!(best < Duration::from_millis(12), "waited {best:?}");
}

/// The longest another client waits for an answer while one sends 20,000
/// requests in one write, each answered, in order.
fn worst_wait_during_a_flood(pila: &TestPila) -> Duration {
    const REQUESTS: usize = 20_000;
    let mut flood = UnixStream::connect(pila.ipc_socket()).unwrap();
    flood
        .set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    let reader = BufReader::new(flood.try_clone().unwrap());
    let answers = std::thread::spawn(move || {
        let mut lines = reader.lines();
        for n in 0..REQUESTS {
            let line = lines.next().expect("an answer").unwrap();
            let answer: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(answer["ok"], true, "answer {n}: {line}");
        }
    });
    let mut other = UnixStream::connect(pila.ipc_socket()).unwrap();
    other
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut other_reader = BufReader::new(other.try_clone().unwrap());
    let requests = "{\"request\":\"windows\"}\n".repeat(REQUESTS);
    let writer = std::thread::spawn(move || flood.write_all(requests.as_bytes()).unwrap());
    let mut worst = Duration::ZERO;
    while !answers.is_finished() {
        let asked = Instant::now();
        writeln!(other, "{{\"request\":\"version\"}}").unwrap();
        let mut line = String::new();
        other_reader.read_line(&mut line).unwrap();
        worst = worst.max(asked.elapsed());
    }
    writer.join().unwrap();
    answers.join().unwrap();
    worst
}

/// `pila msg layers`: the layer surfaces shown, monitor by monitor, front to
/// back, by namespace (what `[[layer-rule]]` matches), with where they are
/// and how they take the keyboard.
#[test]
fn layers_are_listed_front_to_back_by_namespace() {
    use common::protocols::LayerSpec;
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
        zwlr_layer_surface_v1::KeyboardInteractivity,
    };
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    assert_eq!(query(&pila, &["layers"])["layers"], serde_json::json!([]));
    assert_eq!(
        text(&msg(&pila, &["layers"])),
        "no layer surface is shown\n"
    );
    let client = pila.client();
    let on = |output: &str, spec: LayerSpec| LayerSpec {
        output: Some(output.into()),
        ..spec
    };
    let specs = [
        (
            "wallpaper",
            on(
                "A",
                LayerSpec {
                    layer: Layer::Background,
                    anchor: Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
                    size: (0, 0),
                    // Under the bar too.
                    exclusive_zone: -1,
                    ..LayerSpec::default()
                },
            ),
        ),
        (
            "bar",
            on(
                "A",
                LayerSpec {
                    layer: Layer::Top,
                    anchor: Anchor::Top | Anchor::Left | Anchor::Right,
                    size: (0, 30),
                    exclusive_zone: 30,
                    ..LayerSpec::default()
                },
            ),
        ),
        (
            "launcher",
            on(
                "B",
                LayerSpec {
                    layer: Layer::Overlay,
                    size: (400, 300),
                    keyboard: KeyboardInteractivity::Exclusive,
                    ..LayerSpec::default()
                },
            ),
        ),
        // Opened after the launcher on the same layer: drawn in front of it.
        (
            "osd",
            on(
                "B",
                LayerSpec {
                    layer: Layer::Overlay,
                    size: (200, 100),
                    ..LayerSpec::default()
                },
            ),
        ),
    ];
    for (namespace, spec) in &specs {
        let (surf, _) = client.layer_surface(namespace, spec, [255, 0, 0, 255]);
        client.wait_surface_configured(surf);
    }
    pila.settle();
    let answer = query(&pila, &["layers"]);
    assert_eq!(answer["protocol"], 3);
    let layers = answer["layers"].as_array().unwrap();
    let names: Vec<&str> = layers
        .iter()
        .map(|l| l["namespace"].as_str().unwrap())
        .collect();
    // A's, front to back, then B's: the newest in front within a layer.
    assert_eq!(names, ["bar", "wallpaper", "osd", "launcher"], "{answer:#}");
    let bar = &layers[0];
    assert_eq!(bar["layer"], "top");
    assert_eq!(bar["output"], "A");
    assert_eq!(
        [&bar["x"], &bar["y"], &bar["width"], &bar["height"]],
        [0, 0, 1280, 30]
    );
    assert_eq!(bar["exclusive_zone"], 30);
    assert_eq!(bar["keyboard_interactivity"], "none");
    assert_eq!(bar["focused"], false);
    let wallpaper = &layers[1];
    assert_eq!(wallpaper["layer"], "background");
    assert_eq!(wallpaper["exclusive_zone"], -1);
    assert_eq!(wallpaper["height"], 800);
    // Globally placed: B is right of A, and the launcher in its middle.
    let launcher = &layers[3];
    assert_eq!(launcher["layer"], "overlay");
    assert_eq!(launcher["output"], "B");
    assert_eq!(
        [
            &launcher["x"],
            &launcher["y"],
            &launcher["width"],
            &launcher["height"]
        ],
        [1280 + 440, 250, 400, 300]
    );
    assert_eq!(launcher["keyboard_interactivity"], "exclusive");
    assert_eq!(launcher["focused"], true);
    assert_eq!(
        text(&msg(&pila, &["layers"])),
        "bar  top on A  1280x30+0+0  [reserves 30]\n\
         wallpaper  background on A  1280x800+0+0\n\
         osd  overlay on B  200x100+1820+350\n\
         launcher  overlay on B  400x300+1720+250  [focused, keyboard]\n"
    );
}

/// A bar whose menu holds the keyboard is listed as focused: the focus is
/// on the popup, which is the bar's.
#[test]
fn a_layer_surface_whose_menu_has_the_keyboard_is_focused() {
    use common::protocols::{LayerSpec, Placement};
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
        zwlr_layer_surface_v1::KeyboardInteractivity,
    };
    let mut pila = TestPila::start();
    let client = pila.client();
    let spec = LayerSpec {
        layer: Layer::Top,
        anchor: Anchor::Top | Anchor::Left | Anchor::Right,
        size: (0, 30),
        exclusive_zone: 30,
        keyboard: KeyboardInteractivity::OnDemand,
        ..LayerSpec::default()
    };
    let (bar, _layer) = client.layer_surface("bar", &spec, [0, 0, 255, 255]);
    client.wait_surface_configured(bar);
    pila.settle();
    // A press on the bar opens its menu, which grabs.
    pila.move_to(640.0, 15.0);
    pila.press("left");
    client.wait_pressed();
    let placement = Placement {
        size: (100, 200),
        anchor_rect: (0, 30, 1, 1),
        ..Placement::default()
    };
    let (menu, _) = client.popup("menu", Err(bar), &placement, true, [0, 0, 255, 255]);
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the grab", |s| s["keyboard_grabbed"] == true);
    let answer = query(&pila, &["layers"]);
    assert_eq!(answer["layers"][0]["namespace"], "bar", "{answer:#}");
    assert_eq!(answer["layers"][0]["focused"], true, "{answer:#}");
}

/// A layers subscriber hears a layer surface come and go.
#[test]
fn a_subscriber_hears_layer_surfaces_come_and_go() {
    let pila = TestPila::start();
    let (mut events, answer) = Subscription::new(&pila, Some(&["layers"]));
    assert_eq!(answer["ok"], true);
    let first = events.line().unwrap();
    assert_eq!(first["event"], "layers");
    assert_eq!(first["layers"], serde_json::json!([]));
    let client = pila.client();
    let (surf, layer) = client.layer_surface(
        "notice",
        &common::protocols::LayerSpec::default(),
        [0, 0, 255, 255],
    );
    client.wait_surface_configured(surf);
    let shown = events.wait("layers", "notice shown", |e| {
        e["layers"].as_array().is_some_and(|l| l.len() == 1)
    });
    assert_eq!(shown["layers"][0]["namespace"], "notice");
    layer.destroy();
    client.wl_surface_of(surf).destroy();
    client.flush();
    events.wait("layers", "notice gone", |e| {
        e["layers"] == serde_json::json!([])
    });
}

/// Out of file descriptors, a subscriber done sending can't be watched for
/// its end: it's let go, and Pila goes on.
#[test]
fn a_subscriber_done_sending_out_of_file_descriptors_is_let_go() {
    let mut pila = TestPila::start();
    let mut events = Raw::connect(&pila);
    events.send(b"{\"request\":\"subscribe\",\"events\":[\"colors\"]}\n");
    assert_eq!(events.answer()["ok"], true);
    assert_eq!(events.answer()["event"], "colors");
    pila.limit_open_files(0);
    events.writer.shutdown(std::net::Shutdown::Write).unwrap();
    pila.wait_log("can't watch subscriber hangup");
    assert!(events.closed());
    assert!(pila.alive(), "{}", pila.log_tail());
}

/// Out of file descriptors, a client slow to read its answers can't be
/// waited for: it's let go, and Pila goes on.
#[test]
fn a_client_slow_to_read_out_of_file_descriptors_is_let_go() {
    let mut pila = TestPila::start();
    let mut slow = Raw::connect(&pila);
    slow.send(b"{\"request\":\"version\"}\n");
    slow.answer();
    pila.limit_open_files(0);
    // More answers than the socket holds.
    let writer = slow.writer.try_clone().unwrap();
    let flood = std::thread::spawn(move || {
        let _ = (&writer).write_all(&b"{\"request\": \"outputs\"}\n".repeat(10_000));
    });
    pila.wait_log("can't wait to write");
    flood.join().unwrap();
    assert!(slow.closed());
    assert!(pila.alive(), "{}", pila.log_tail());
}

/// A subscriber gone by the time its own request sends it an event (a
/// script that reloads new colors and exits) is let go, and Pila goes on.
#[test]
fn a_subscriber_gone_during_its_own_reload_is_let_go() {
    let mut pila = TestPila::with_config("workspaces = 2\n");
    pila.wait_log("watching the config for changes");
    let mut script = Raw::connect(&pila);
    pila.write_config("[colors]\nbackground = \"#123456\"\n");
    script.send(
        b"{\"request\":\"subscribe\",\"events\":[\"colors\"]}\n\
          {\"request\":\"action\",\"action\":\"reload-config\"}\n",
    );
    drop(script);
    pila.wait_log("config reloaded");
    pila.settle();
    assert!(pila.alive(), "{}", pila.log_tail());
    assert_eq!(query(&pila, &["version"])["ok"], true);
}
