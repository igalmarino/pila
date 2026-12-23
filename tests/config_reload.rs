//! Config reloads: each section applied while running, invalid files kept
//! out, autostart not run again, systemd told once that the session is ready.

mod common;

use common::{
    client::{Client, Decorations},
    *,
};

#[test]
fn a_new_binding_works_after_a_reload() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    pila.write_config("[bindings]\n\"Mod+x\" = \"close\"\n");
    pila.wait_log("config reloaded");
    pila.combo("Super+x");
    client.wait("close request", |s| s.windows[a.0].close_requested);
}

/// `reload-config` reads the file at once, for a script that changed it
/// and goes on with the new config, without the watch's wait for the file
/// to settle; `pila msg config` then says whether it's in use.
#[test]
fn reload_config_reads_the_file_at_once() {
    let mut pila = TestPila::with_config("workspaces = 2\n");
    pila.wait_log("watching the config for changes");
    pila.write_config("workspaces = 3\n");
    let out = pila.msg(&["action", "reload-config"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(pila.state()["workspaces"], 3);
}

/// A symlinked config (dotfiles managers keep the file elsewhere) is
/// reloaded when the file it points to is edited.
#[test]
fn a_symlinked_config_reloads_when_its_file_changes() {
    let mut pila = TestPila::start_with(Options {
        config_symlink: true,
        ..Options::default()
    });
    pila.wait_log("watching the config for changes");
    pila.write_config("[bindings]\n\"Mod+n\" = \"spawn echo ran > $XDG_RUNTIME_DIR/ran\"\n");
    pila.wait_log("config reloaded");
    pila.combo("Super+n");
    pila.wait_file("ran");
}

/// How many times "config reloaded" is in `pila`'s log.
fn reloads(pila: &TestPila) -> usize {
    pila.log().matches("config reloaded").count()
}

/// Wait for a reload past the `before`th.
fn wait_reload(pila: &TestPila, before: usize) {
    let started = std::time::Instant::now();
    while reloads(pila) <= before {
        assert!(
            started.elapsed() < TIMEOUT,
            "no reload:\n{}",
            pila.log_tail()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// A symlinked config pointed to another file, in another directory (stow,
/// home-manager): reloaded then, and when that file is edited afterwards.
#[test]
fn a_symlinked_config_follows_its_new_target() {
    let mut pila = TestPila::start_with(Options {
        config_symlink: true,
        ..Options::default()
    });
    pila.wait_log("watching the config for changes");
    let text = std::fs::read_to_string(&pila.config_path).unwrap();
    let elsewhere = pila.dir.join("generation-2");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let target = elsewhere.join("pila.toml");
    std::fs::write(&target, &text).unwrap();
    // As stow and home-manager do: a new link put in place of the old one.
    let link = pila.dir.join("config/config.toml");
    let tmp = pila.dir.join("config/config.toml.new");
    std::os::unix::fs::symlink(&target, &tmp).unwrap();
    std::fs::rename(&tmp, &link).unwrap();
    wait_reload(&pila, 0);
    let before = reloads(&pila);
    let tmp = elsewhere.join("pila.toml.tmp");
    std::fs::write(
        &tmp,
        format!("{text}\n[bindings]\n\"Mod+n\" = \"spawn echo ran > $XDG_RUNTIME_DIR/ran\"\n"),
    )
    .unwrap();
    std::fs::rename(&tmp, &target).unwrap();
    wait_reload(&pila, before);
    pila.combo("Super+n");
    pila.wait_file("ran");
}

/// The config's directory replaced (a backup put back, a dotfiles manager's
/// link to one pointed elsewhere): that reloads, and so does each edit after
/// it.
#[test]
fn a_replaced_config_directory_is_still_watched() {
    for linked in [false, true] {
        let mut pila = TestPila::start();
        pila.wait_log("watching the config for changes");
        let dir = pila.dir.join("config");
        let text = std::fs::read_to_string(dir.join("config.toml")).unwrap();
        let wait_workspaces = |pila: &mut TestPila, n: u64| {
            pila.wait("the config applied", |s| s["workspaces"] == n);
        };
        let edit = |n: u64| {
            std::fs::write(dir.join("config.toml"), format!("workspaces = {n}\n{text}")).unwrap()
        };
        if linked {
            for (name, n) in [("first", 5), ("second", 6)] {
                let to = pila.dir.join(name);
                std::fs::create_dir(&to).unwrap();
                std::fs::write(to.join("config.toml"), format!("workspaces = {n}\n{text}"))
                    .unwrap();
                let link = pila.dir.join("link");
                std::os::unix::fs::symlink(&to, &link).unwrap();
                if n == 5 {
                    std::fs::rename(&dir, pila.dir.join("old")).unwrap();
                }
                std::fs::rename(&link, &dir).unwrap();
                wait_workspaces(&mut pila, n);
            }
        } else {
            std::fs::remove_dir_all(&dir).unwrap();
            pila.settle();
            std::fs::create_dir(&dir).unwrap();
            edit(5);
            wait_workspaces(&mut pila, 5);
        }
        for n in [3, 2] {
            edit(n);
            wait_workspaces(&mut pila, n);
        }
    }
}

/// More changes in the config's directory than inotify keeps while Pila
/// isn't reading: the queue overflows, the config's own change is lost
/// with the rest, and Pila reloads anyway.
#[test]
fn a_config_change_lost_to_an_overflow_still_reloads() {
    let mut pila = TestPila::start();
    pila.wait_log("watching the config for changes");
    let max: usize = std::fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
        .ok()
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(16384);
    let pid = pila.pid() as i32;
    // SAFETY: only a signal, to this test's own child.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    let junk = pila.dir.join("config/junk");
    for _ in 0..max / 2 + 1 {
        std::fs::write(&junk, "").unwrap();
        std::fs::remove_file(&junk).unwrap();
    }
    pila.write_config("[bindings]\n\"Mod+n\" = \"spawn echo ran > $XDG_RUNTIME_DIR/ran\"\n");
    // SAFETY: as above.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
    wait_reload(&pila, 0);
    pila.combo("Super+n");
    pila.wait_file("ran");
}

#[test]
fn an_invalid_file_keeps_the_running_config() {
    let mut pila = TestPila::with_config("[bindings]\n\"Mod+x\" = \"close\"\n");
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    pila.write_config("[bindings]\n\"Mod+x\" = \"no-such-action\"\n");
    pila.wait_log("config not reloaded; keeping the running one");
    pila.combo("Super+x");
    client.wait("close request", |s| s.windows[a.0].close_requested);
}

#[test]
fn an_invalid_file_at_startup_is_notified() {
    // pila still starts, on the defaults, and says so on screen as well as in
    // the log: `workspaces` would be 2 if the file had been used.
    let mut pila = TestPila::with_config("workspaces = 2\n[[window-rule]]\nno-such-field = 1\n");
    assert_ne!(pila.state()["workspaces"], 2);
    pila.wait_log("summary=\"Invalid config, using the defaults\"");
    assert!(pila.log().contains("no-such-field"));
}

/// A file that's valid but has a mistake Pila can tell (an `[[output]]`
/// named twice) is used and the mistake shown, at startup and on reload.
#[test]
fn a_config_warning_is_notified() {
    let twice = "[[output]]\nname = \"DP-1\"\nscale = 2\n[[output]]\nname = \"DP-1\"\nscale = 1\n";
    let mut pila = TestPila::with_config(&format!("workspaces = 2\n{twice}"));
    assert_eq!(pila.state()["workspaces"], 2);
    pila.wait_log("summary=\"Config warning\"");
    assert!(pila.log().contains("only the first is used"));
    pila.wait_log("watching the config for changes");
    pila.write_config(&format!("workspaces = 3\n{twice}"));
    pila.wait_log("summary=\"Config reloaded with a warning\"");
    assert_eq!(pila.state()["workspaces"], 3);
}

/// Without a session bus, notifications only go to the log, which says
/// why once.
#[test]
fn no_session_bus_is_logged_once() {
    // The harness gives Pila no D-Bus variables.
    let mut pila = TestPila::start();
    // Whatever level the log is at: a session's has no debug lines.
    let warning = "WARN pila::notifications: no desktop notifications";
    pila.write_config("workspaces = = 6\n");
    pila.wait_log(warning);
    pila.write_config("workspaces = = 7\n");
    let reloads = |log: &str| log.matches("config not reloaded").count();
    let started = std::time::Instant::now();
    while reloads(&pila.log()) < 2 {
        assert!(started.elapsed() < common::TIMEOUT, "{}", pila.log_tail());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        pila.log().matches(warning).count(),
        1,
        "{}",
        pila.log_tail()
    );
}

/// A bus with no notification daemon on it yet is logged; one started
/// later (by `autostart`, say) gets the next notification.
#[test]
fn a_notification_daemon_started_later_gets_the_next_one() {
    let bus = notifications::Bus::start();
    let mut pila = TestPila::start_with(Options {
        env: vec![bus.env()],
        ..Default::default()
    });
    pila.write_config("workspaces = = 6\n");
    pila.wait_log("WARN pila::notifications: no desktop notifications");
    let daemon = bus.notification_daemon();
    pila.write_config("workspaces = = 7\n");
    let shown = daemon.wait_for(1);
    assert_eq!(shown[0].summary, "Config not reloaded", "{shown:#?}");
}

/// Notifications go to the daemon on the session bus, from `pila`; an error
/// stays on screen longer than a success.
#[test]
fn an_error_stays_on_screen_longer_than_a_success() {
    let bus = notifications::Bus::start();
    let daemon = bus.notification_daemon();
    let mut pila = TestPila::start_with(Options {
        env: vec![bus.env()],
        ..Default::default()
    });
    pila.write_config("workspaces = 3\n");
    let shown = daemon.wait_for(1);
    assert_eq!(
        (shown[0].app_name.as_str(), shown[0].summary.as_str()),
        ("pila", "Config reloaded")
    );
    assert_eq!(shown[0].expire_timeout, 3000, "{shown:#?}");
    pila.write_config("workspaces = = 6\n");
    let shown = daemon.wait_for(2);
    assert_eq!(shown[1].summary, "Config not reloaded");
    assert!(shown[1].body.contains("extra `=`"), "{shown:#?}");
    assert_eq!(shown[1].expire_timeout, 10000, "{shown:#?}");
}

/// Each reload's notification replaces the one before (a settings app saves
/// at each change: one notification on screen, not a pile), an error's too,
/// so a fixed config's error goes away; other notifications don't.
#[test]
fn a_reload_notification_replaces_the_one_before() {
    let bindings = "[bindings]\n\"Mod+F9\" = \"spawn surely-not-installed-xyz\"\n";
    let bus = notifications::Bus::start();
    let daemon = bus.notification_daemon();
    let mut pila = TestPila::start_with(Options {
        config: bindings.into(),
        env: vec![bus.env()],
        ..Default::default()
    });
    pila.wait_log("watching the config for changes");
    pila.write_config(&format!("workspaces = 3\n{bindings}"));
    let shown = daemon.wait_for(1);
    assert_eq!(shown[0].replaces_id, 0, "{shown:#?}");
    pila.write_config(&format!("workspaces = = 6\n{bindings}"));
    let shown = daemon.wait_for(2);
    assert_eq!(shown[1].summary, "Config not reloaded");
    assert_eq!(shown[1].replaces_id, shown[0].id, "{shown:#?}");
    pila.write_config(&format!("workspaces = 5\n{bindings}"));
    let shown = daemon.wait_for(3);
    assert_eq!(shown[2].summary, "Config reloaded");
    assert_eq!(shown[2].replaces_id, shown[1].id, "{shown:#?}");
    pila.combo("Super+F9");
    let shown = daemon.wait_for(4);
    assert!(
        shown[3]
            .summary
            .contains("surely-not-installed-xyz isn't installed"),
        "{shown:#?}"
    );
    assert_eq!(shown[3].replaces_id, 0, "{shown:#?}");
}

#[test]
fn a_syntax_error_keeps_the_running_config() {
    let mut pila = TestPila::with_config("workspaces = 2\n");
    pila.write_config("workspaces = = 6\n");
    pila.wait_log("config not reloaded");
    assert_eq!(pila.state()["workspaces"], 2);
}

#[test]
fn the_keyboard_layout_changes_on_reload() {
    // The key that types y on a US keyboard types z on a German one.
    let mut pila = TestPila::with_config("[bindings]\n\"Mod+z\" = \"close\"\n");
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    // evdev KEY_Y (21) is xkb keycode 29.
    pila.request(json!({ "cmd": "key", "key": "Super", "state": "press" }));
    pila.request(json!({ "cmd": "key", "key": "code:29", "state": "tap" }));
    pila.request(json!({ "cmd": "key", "key": "Super", "state": "release" }));
    client.roundtrip();
    assert!(!client.with_window(a, |w| w.close_requested));
    pila.write_config("[bindings]\n\"Mod+z\" = \"close\"\n\n[keyboard]\nlayout = \"de\"\n");
    pila.wait_log("config reloaded");
    pila.request(json!({ "cmd": "key", "key": "Super", "state": "press" }));
    pila.request(json!({ "cmd": "key", "key": "code:29", "state": "tap" }));
    pila.request(json!({ "cmd": "key", "key": "Super", "state": "release" }));
    client.wait("close request", |s| s.windows[a.0].close_requested);
}

#[test]
fn an_invalid_keymap_keeps_the_current_one() {
    let mut pila = TestPila::start();
    pila.write_config("[keyboard]\nlayout = \"no-such-layout\"\n");
    pila.wait_log("invalid keyboard config; keeping the current keymap");
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+q");
    client.wait("close request", |s| s.windows[a.0].close_requested);
}

/// A layout xkbcommon can't build at startup (a typo) leaves Pila with the
/// default keymap rather than no keyboard, and says so on screen.
#[test]
fn an_invalid_keymap_at_startup_falls_back_to_the_default_one() {
    let mut pila = TestPila::with_config("[keyboard]\nlayout = \"no-such-layout\"\n");
    pila.wait_log("invalid keyboard config; using the default keymap");
    pila.wait_log("summary=\"Keyboard layout not found\"");
    assert!(pila.log().contains("no-such-layout"), "{}", pila.log_tail());
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+q");
    client.wait("close request", |s| s.windows[a.0].close_requested);
}

/// A keymap the environment breaks (`XKB_DEFAULT_*`, e.g. from a profile
/// script) with no layout in the config: the fallback ignores the
/// environment, so Pila still starts with a keyboard.
#[test]
fn a_bad_xkb_environment_at_startup_falls_back_to_the_default_keymap() {
    for (var, config) in [
        ("XKB_DEFAULT_LAYOUT", "[keyboard]\nrepeat-rate = 25\n"),
        ("XKB_DEFAULT_RULES", "[keyboard]\nlayout = \"us\"\n"),
    ] {
        let mut pila = TestPila::start_with(Options {
            config: config.into(),
            env: vec![(var.into(), "no-such-thing".into())],
            ..Default::default()
        });
        pila.wait_log("invalid keyboard config; using the default keymap");
        let client = pila.client();
        let a = client.window("a").create();
        pila.wait_focus("a");
        pila.combo("Super+Shift+q");
        client.wait("close request", |s| s.windows[a.0].close_requested);
    }
}

#[test]
fn the_mod_key_changes_on_reload() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    pila.write_config("mod = \"alt\"\n");
    pila.wait_log("config reloaded");
    pila.combo("Alt+Shift+q");
    client.wait("close request", |s| s.windows[a.0].close_requested);
}

#[test]
fn output_scale_position_and_transform_apply_on_reload() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    pila.write_config(
        "[[output]]\nname = \"A\"\nscale = 2\n\n\
         [[output]]\nname = \"B\"\nposition = [0, 400]\ntransform = \"90\"\n",
    );
    let state = pila.wait("the new layout", |s| s["outputs"][0]["scale"] == 2.0);
    let outputs = state["outputs"].as_array().unwrap();
    assert_eq!(rect(&outputs[0]["geometry"]), (0, 0, 640, 400));
    // Rotated a quarter turn: logical width and height swap.
    assert_eq!(rect(&outputs[1]["geometry"]), (0, 400, 800, 1280));
    assert_eq!(outputs[1]["transform"], "_90");
}

#[test]
fn an_output_disabled_by_the_config_moves_its_windows() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    pila.move_to(1900.0, 400.0);
    let client = pila.client();
    client.window("a").create();
    let w = pila.wait_window("a");
    assert_eq!(w["output"], "B");
    pila.write_config("[[output]]\nname = \"B\"\nenabled = false\n");
    let state = pila.wait("B off", |s| s["outputs"][1]["enabled"] == false);
    assert!(state["outputs"][1]["geometry"].is_null());
    let state = pila.wait("a moved onto A", |s| {
        window_in(s, "a").unwrap()["output"] == "A"
    });
    let (x, y, w, h) = geometry_in(&state, "a");
    assert!(
        x >= 0 && y >= BAR && x + w <= 1280 && y + h <= 800,
        "{x},{y} {w}x{h}"
    );
    // And back.
    pila.write_config("");
    pila.wait("B on", |s| s["outputs"][1]["enabled"] == true);
}

#[test]
fn every_output_off_leaves_one_on() {
    let mut pila = TestPila::start();
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\nenabled = false\n");
    pila.wait_log("config reloaded");
    let state = pila.settle();
    assert_eq!(state["outputs"][0]["enabled"], true);
}

#[test]
fn autostart_runs_once_not_on_reload() {
    let mut pila =
        TestPila::with_config("autostart = [\"echo started >> $XDG_RUNTIME_DIR/autostart\"]\n");
    assert_eq!(pila.wait_file("autostart"), "started\n");
    pila.write_config("autostart = [\"echo again >> $XDG_RUNTIME_DIR/autostart\"]\n");
    pila.wait_log("config reloaded");
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(pila.wait_file("autostart"), "started\n");
}

#[test]
fn pila_tells_systemd_once_it_is_ready_and_keeps_its_socket_from_children() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram};
    // An abstract name, as systemd's own is.
    let name = format!("pila-test-notify-{}", std::process::id());
    let systemd = UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
    systemd.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut pila = TestPila::start_with(Options {
        config: "autostart = [\"env > $XDG_RUNTIME_DIR/env\"]\n".into(),
        env: vec![("NOTIFY_SOCKET".into(), format!("@{name}"))],
        ..Options::default()
    });
    let mut message = [0; 64];
    let len = systemd.recv(&mut message).expect("READY=1 from pila");
    assert_eq!(&message[..len], b"READY=1");
    let env = pila.wait_file("env");
    assert!(
        !env.lines().any(|l| l.starts_with("NOTIFY_SOCKET=")),
        "NOTIFY_SOCKET reached the startup program:\n{env}"
    );
    // Only once, also after a reload.
    pila.write_config("autostart = []\n");
    pila.wait_log("config reloaded");
    pila.settle();
    systemd.set_nonblocking(true).unwrap();
    assert!(systemd.recv(&mut message).is_err(), "a second message");
}

/// dinit's readiness (`ready-notification = pipevar:NOTIFY_FD`), s6's alike:
/// a line written to an inherited descriptor once ready, which what Pila
/// starts gets neither the variable nor the descriptor of.
#[test]
fn pila_tells_a_notify_fd_once_it_is_ready_and_keeps_it_from_children() {
    use std::os::fd::{FromRawFd, OwnedFd};
    let mut fds = [0; 2];
    // The writing end inherited by pila (no close-on-exec), as from dinit;
    // the reading end the test's alone.
    // SAFETY: `fds` is room for the two fds pipe makes.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    assert_eq!(
        // SAFETY: a flag set on a fd pipe just made.
        unsafe { libc::fcntl(fds[0], libc::F_SETFD, libc::FD_CLOEXEC) },
        0
    );
    // SAFETY: pipe just made both, and nothing else owns them.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    // SAFETY: zero is a valid value of this plain C struct.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `stat` is room for fstat's answer, about a fd `read` keeps open.
    assert_eq!(unsafe { libc::fstat(fds[0], &mut stat) }, 0);
    let inode = stat.st_ino;
    let pila = TestPila::start_with(Options {
        config: "autostart = [\"env > $XDG_RUNTIME_DIR/env; ls -l /proc/self/fd > $XDG_RUNTIME_DIR/fds\"]\n"
            .into(),
        env: vec![("NOTIFY_FD".into(), fds[1].to_string())],
        ..Options::default()
    });
    drop(write);
    let mut poll = libc::pollfd {
        fd: fds[0],
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = TIMEOUT.as_millis() as i32;
    assert_eq!(
        // SAFETY: one valid pollfd, on a fd `read` keeps open.
        unsafe { libc::poll(&mut poll, 1, ms) },
        1,
        "nothing on NOTIFY_FD"
    );
    let mut message = [0u8; 64];
    // SAFETY: `message` is room for `message.len()` bytes, read from a fd
    // `read` keeps open.
    let len = unsafe { libc::read(fds[0], message.as_mut_ptr().cast(), message.len()) };
    assert_eq!(&message[..len.max(0) as usize], b"READY=1\n");
    drop(read);
    let env = pila.wait_file("env");
    assert!(
        !env.lines().any(|l| l.starts_with("NOTIFY_FD=")),
        "NOTIFY_FD reached the startup program:\n{env}"
    );
    let fds_listing = pila.wait_file("fds");
    assert!(
        !fds_listing.contains(&format!("pipe:[{inode}]")),
        "the startup program has the descriptor:\n{fds_listing}"
    );
}

/// `-c`'s command runs after the file's `autostart` (a greeter's idle daemon
/// next to the greeter), not instead of it.
#[test]
fn a_command_line_command_runs_after_autostart() {
    let pila = TestPila::start_with(Options {
        config: "autostart = [\"echo autostart > $XDG_RUNTIME_DIR/autostart\"]\n".into(),
        command: Some("echo command > $XDG_RUNTIME_DIR/command".into()),
        ..Options::default()
    });
    assert_eq!(pila.wait_file("autostart"), "autostart\n");
    assert_eq!(pila.wait_file("command"), "command\n");
    let log = pila.log();
    let spawned: Vec<&str> = log.lines().filter(|l| l.contains("spawning")).collect();
    assert_eq!(spawned.len(), 2, "{spawned:#?}");
    assert!(spawned[0].contains("echo autostart"), "{spawned:#?}");
    assert!(spawned[1].contains("echo command"), "{spawned:#?}");
}

/// With `-c`, a file that leaves `autostart` out gets none of the example's
/// (a greeter's or a kiosk's few lines get no bar or idle daemon): the
/// command runs alone, and the example's commands aren't even looked for.
/// Neither does a file with the example's list as Pila writes it: on the
/// run that writes it, and on every later one; nor one an earlier release
/// wrote from its own example (v0.8's idle timeouts, v0.7's pila-bar).
#[test]
fn a_command_line_command_runs_alone_without_autostart_in_the_file() {
    let example = include_str!("../config.example.toml");
    let v0_8 = "autostart = [\"swaybg\", \"waybar\", \"mako\", \"swayidle -w timeout 300 'swaylock -f' timeout 600 'pila msg action power-off-monitors' before-sleep 'swaylock -f'\"]\n";
    let v0_7 = "autostart = [\"pila-bar\"]\n";
    for config in ["workspaces = 4\n", "", example, v0_8, v0_7] {
        let pila = TestPila::start_with(Options {
            // "": no file; pila writes the example's there (its first run).
            // The example's text: a file it wrote on an earlier run; the
            // others, files earlier releases wrote.
            config: config.into(),
            default_config_path: true,
            command: Some("echo command > $XDG_RUNTIME_DIR/command".into()),
            ..Options::default()
        });
        assert_eq!(pila.wait_file("command"), "command\n");
        if config.is_empty() {
            assert!(
                pila.log().contains("created the config from the example"),
                "{}",
                pila.log_tail()
            );
        }
        let log = pila.log();
        let spawned: Vec<&str> = log.lines().filter(|l| l.contains("spawning")).collect();
        assert_eq!(spawned.len(), 1, "{spawned:#?}");
        assert!(spawned[0].contains("echo command"), "{spawned:#?}");
        assert!(!log.contains("not starting the example's autostart command"));
    }
}

/// The example's own `autostart` commands (waybar, mako, swayidle), also in a
/// file made from it, are left out without a word where their program isn't
/// installed: the user didn't choose them. A command of the user's own still
/// runs, and says so in a notification when its program is missing.
#[test]
fn the_examples_autostart_skips_what_isnt_installed_silently() {
    let defaults = pila::config::Config::from_toml("", &|_| None)
        .unwrap()
        .autostart;
    assert!(!defaults.is_empty());
    let mut autostart: Vec<String> = defaults.iter().map(|c| format!("{c:?}")).collect();
    autostart.push("\"surely-not-installed-xyz\"".into());
    autostart.push("\"echo mine > $XDG_RUNTIME_DIR/ran\"".into());
    // A PATH with nothing on it: none of the defaults' programs are there
    // (echo is the shell's).
    let empty = std::env::temp_dir().join(format!("pila-empty-path-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let bus = notifications::Bus::start();
    let daemon = bus.notification_daemon();
    let mut pila = TestPila::start_with(Options {
        config: format!("autostart = [{}]\n", autostart.join(", ")),
        env: vec![("PATH".into(), empty.display().to_string()), bus.env()],
        ..Options::default()
    });
    assert_eq!(pila.wait_file("ran"), "mine\n");
    let shown = daemon.wait_for(1);
    assert!(
        shown[0]
            .summary
            .contains("surely-not-installed-xyz isn't installed"),
        "{shown:#?}"
    );
    pila.stays(
        "one notification",
        std::time::Duration::from_millis(300),
        |_| daemon.shown().len() == 1,
    );
    let log = pila.log();
    for command in &defaults {
        assert!(
            !log.contains(&format!("spawning command={command:?}")),
            "{command} was started:\n{log}"
        );
    }
    assert_eq!(
        log.matches("not starting the example's autostart command")
            .count(),
        defaults.len(),
        "{log}"
    );
    let _ = std::fs::remove_dir_all(&empty);
}

/// A file an earlier Pila wrote holds that example's `autostart`, whose
/// programs may be gone since (v0.7's `pila-bar`): they're the defaults too,
/// skipped without a notification, even next to a command of the user's.
#[test]
fn an_earlier_examples_autostart_skips_what_isnt_installed_silently() {
    let empty = std::env::temp_dir().join(format!("pila-empty-path-old-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let bus = notifications::Bus::start();
    let daemon = bus.notification_daemon();
    let mut pila = TestPila::start_with(Options {
        config: "autostart = [\"pila-bar\", \"echo mine > $XDG_RUNTIME_DIR/ran\"]\n".into(),
        env: vec![("PATH".into(), empty.display().to_string()), bus.env()],
        ..Options::default()
    });
    assert_eq!(pila.wait_file("ran"), "mine\n");
    pila.wait_log("not starting the example's autostart command");
    pila.stays(
        "no notification",
        std::time::Duration::from_millis(300),
        |_| daemon.shown().is_empty(),
    );
    assert!(!pila.log().contains("spawning command=\"pila-bar\""));
    let _ = std::fs::remove_dir_all(&empty);
}

#[test]
fn a_reload_with_an_unchanged_file_keeps_windows_as_they_are() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    let before = pila.window("a");
    pila.write_config("");
    pila.wait_log("config reloaded");
    let after = pila.settle();
    assert_eq!(
        window_in(&after, "a").unwrap()["geometry"],
        before["geometry"]
    );
    assert_eq!(after["focused"], "a");
}

/// With no config file at the default path, Pila writes the example there
/// and follows it from then on.
#[test]
fn a_missing_config_is_created_from_the_example_and_followed() {
    let mut pila = TestPila::start_with(Options {
        default_config_path: true,
        ..Options::default()
    });
    pila.wait_log("created the config from the example");
    assert_eq!(
        std::fs::read_to_string(&pila.config_path).unwrap(),
        include_str!("../config.example.toml")
    );
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    pila.write_config("[bindings]\n\"Mod+x\" = \"close\"\n");
    pila.wait_log("config reloaded");
    pila.combo("Super+x");
    client.wait("close request", |s| s.windows[a.0].close_requested);
}

#[test]
fn an_existing_config_is_left_as_it_is() {
    let mut pila = TestPila::start_with(Options {
        default_config_path: true,
        config: "# mine\n".into(),
        ..Options::default()
    });
    pila.wait_log("watching the config for changes");
    assert_eq!(
        std::fs::read_to_string(&pila.config_path).unwrap(),
        "# mine\n"
    );
    assert!(!pila.log().contains("created the config from the example"));
}

/// Mod2, Num Lock in the keymaps Pila makes.
const NUM_LOCK: u32 = 16;

/// Whether the client's last modifiers event has Num Lock on.
fn num_lock_on(s: &common::client::Shared) -> Option<bool> {
    s.events.iter().rev().find_map(|e| match e {
        common::client::Ev::Modifiers { locked, .. } => Some(locked & NUM_LOCK != 0),
        _ => None,
    })
}

/// `[keyboard] numlock = true` starts Pila with Num Lock on; without it,
/// it starts off.
#[test]
fn num_lock_starts_on_when_asked() {
    let mut pila = TestPila::with_config("[keyboard]\nnumlock = true\n");
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client.wait("Num Lock on", |s| num_lock_on(s) == Some(true));

    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client.wait("Num Lock off", |s| num_lock_on(s) == Some(false));
}

/// A new keymap (another layout on reload) starts with every lock off:
/// with `numlock = true`, Num Lock comes back on with it.
#[test]
fn num_lock_stays_on_when_the_keymap_changes() {
    let mut pila = TestPila::with_config("[keyboard]\nnumlock = true\n");
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client.wait("Num Lock on", |s| num_lock_on(s) == Some(true));
    pila.write_config("[keyboard]\nlayout = \"de\"\nnumlock = true\n");
    pila.wait_log("config reloaded");
    // A window taking the focus is told the modifiers as they are now.
    client.clear_events();
    client.window("b").create();
    pila.wait_focus("b");
    client.wait("Num Lock on with the new keymap", |s| {
        num_lock_on(s) == Some(true)
    });
}

/// A reload that changes only key repeat keeps the keymap, and with it
/// the locks on (Caps Lock), which a new keymap would turn off.
#[test]
fn a_repeat_change_keeps_the_keymap_and_its_locks() {
    let mut pila = TestPila::with_config("[keyboard]\nlayout = \"us\"\n");
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.key("Caps_Lock");
    client.wait("Caps Lock on", |s| caps_lock_on(s) == Some(true));
    pila.write_config("[keyboard]\nlayout = \"us\"\nrepeat-rate = 40\n");
    pila.wait_log("config reloaded");
    client.clear_events();
    client.window("b").create();
    pila.wait_focus("b");
    client.wait("told the modifiers", |s| caps_lock_on(s).is_some());
    client.roundtrip();
    assert_eq!(
        caps_lock_on(&client.lock()),
        Some(true),
        "Caps Lock turned off"
    );
}

/// Lock, Caps Lock in the keymaps Pila makes.
const CAPS_LOCK: u32 = 2;

/// Whether the client's last modifiers event has Caps Lock on.
fn caps_lock_on(s: &common::client::Shared) -> Option<bool> {
    s.events.iter().rev().find_map(|e| match e {
        common::client::Ev::Modifiers { locked, .. } => Some(locked & CAPS_LOCK != 0),
        _ => None,
    })
}

/// How many "Config reloaded" notifications `pila` has sent.
fn reload_notices(pila: &TestPila) -> usize {
    pila.log().matches("summary=\"Config reloaded\"").count()
}

/// Pila with a config that includes `colors.toml`, watching it, and a
/// window with a title bar: the window's client, and a point of its bar.
fn window_including_colors() -> (TestPila, Client, (f64, f64)) {
    let mut pila = TestPila::with_config("include = [\"colors.toml\"]\n");
    pila.wait_log("watching the config for changes");
    let client = pila.client();
    client
        .window("a")
        .size(400, 300)
        .decorations(Decorations::Server)
        .create();
    pila.wait_focus("a");
    pila.settle();
    let (x, y, _, _) = pila.geometry("a");
    (pila, client, ((x + 4) as f64, (y - BAR / 2) as f64))
}

/// Wait for the title bar at `(x, y)` to be drawn `rgb`.
fn bar_is(pila: &mut TestPila, (x, y): (f64, f64), rgb: [u8; 3], what: &str) {
    pila.wait_pixel_is(x, y, what, |px| {
        px[..3].iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 1)
    });
}

/// An included file that's a link (to a theme tool's output elsewhere)
/// applies as the file it points to is written: that file's directory is
/// watched too.
#[test]
fn a_symlinked_included_file_applies_as_its_target_is_written() {
    let (mut pila, _client, bar) = window_including_colors();
    let theme = pila.dir.join("theme");
    std::fs::create_dir_all(&theme).unwrap();
    let target = theme.join("pila.toml");
    std::fs::write(&target, "[colors]\nbar = \"#102030\"\n").unwrap();
    let config_dir = pila.config_path.parent().unwrap().to_path_buf();
    std::os::unix::fs::symlink(&target, config_dir.join("colors.toml")).unwrap();
    bar_is(&mut pila, bar, [16, 32, 48], "the linked file's bar color");
    // Rewritten where it is, as the tool does.
    let tmp = theme.join("pila.toml.tmp");
    std::fs::write(&tmp, "[colors]\nbar = \"#304050\"\n").unwrap();
    std::fs::rename(&tmp, &target).unwrap();
    bar_is(
        &mut pila,
        bar,
        [48, 64, 80],
        "the rewritten target's bar color",
    );
}

/// A file the config includes (a theme tool's colors, Noctalia's): written
/// after Pila started, rewritten, then another one named instead, in a
/// directory of its own. Each is applied and drawn as it's written, without a
/// "Config reloaded" notification: the tool rewrites it on its own.
#[test]
fn an_included_file_applies_as_it_is_written_quietly() {
    let (mut pila, _client, bar) = window_including_colors();
    let config_dir = pila.config_path.parent().unwrap().to_path_buf();
    let notices = reload_notices(&pila);

    // Written for the first time, as a tool writes it: in place.
    std::fs::write(
        config_dir.join("colors.toml"),
        "[colors]\nbar = \"#102030\"\n",
    )
    .unwrap();
    bar_is(&mut pila, bar, [16, 32, 48], "the included bar color");
    // Rewritten, as editors and tools that replace a file do.
    let tmp = config_dir.join("colors.toml.tmp");
    std::fs::write(&tmp, "[colors]\nbar = \"#304050\"\n").unwrap();
    std::fs::rename(&tmp, config_dir.join("colors.toml")).unwrap();
    bar_is(&mut pila, bar, [48, 64, 80], "the rewritten bar color");
    assert_eq!(reload_notices(&pila), notices, "{}", pila.log_tail());

    // Another file, in another directory: the config's change says so.
    let theme = pila.dir.join("theme");
    std::fs::create_dir_all(&theme).unwrap();
    let other = theme.join("colors.toml");
    pila.write_config(&format!("include = [{:?}]\n", other.display().to_string()));
    let started = std::time::Instant::now();
    while reload_notices(&pila) == notices {
        assert!(
            started.elapsed() < TIMEOUT,
            "no notice:\n{}",
            pila.log_tail()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::fs::write(&other, "[colors]\nbar = \"#506070\"\n").unwrap();
    bar_is(&mut pila, bar, [80, 96, 112], "the other file's bar color");
    // The first one isn't followed any more.
    let before = reloads(&pila);
    std::fs::write(
        config_dir.join("colors.toml"),
        "[colors]\nbar = \"#ffffff\"\n",
    )
    .unwrap();
    // Longer than a reload takes to settle (250 ms).
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(reloads(&pila), before, "{}", pila.log_tail());
}
