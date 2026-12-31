//! The harness of the integration tests: a headless pila per test (its own
//! runtime directory, so tests run in parallel), driven through its control
//! socket (`src/test_control.rs`), with synthetic clients (`client.rs`).
//!
//! Conditions are waited for (`TestPila::wait`), never slept on: every
//! check polls pila's state until it holds or a timeout fails the test with
//! the state and the end of pila's log.

#![allow(dead_code)]

pub mod client;
pub mod notifications;
pub mod pipewire;
pub mod protocols;
pub mod session_protocol;
pub mod tray;
pub mod x11;

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

pub use serde_json::{json, Value};

pub use client::Client;

/// How long a condition may take before the test fails.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The title bar's height (`decoration::TITLE_BAR_HEIGHT`).
pub const BAR: i64 = 28;
/// A title bar button's width (`decoration::BUTTON_WIDTH`).
pub const BUTTON: i64 = 36;
/// Where nothing is drawn: `[colors] background`'s default ("#1f2126").
pub const BACKGROUND: [u8; 4] = [31, 33, 38, 255];
/// The accent, opaque: `[colors] snap-preview`'s default ("#6b9be64d"),
/// as the switcher's selected tile and Pila's panels have it.
pub const ACCENT: [u8; 4] = [0x6b, 0x9b, 0xe6, 255];

/// What a test starts pila with.
#[derive(Default)]
pub struct Options {
    /// The config file (TOML). `[animations]` defaults to off, so results
    /// don't depend on timing; `[shadow]` to off and `corner-radius` to 0, so
    /// pixels near a window are its own; `[cursor]` to no shake to find, so a
    /// test's moves never grow the cursor; `[keyboard]` to the US layout;
    /// `autostart` to nothing, so the example's `waybar` is never one of the
    /// children a test counts.
    pub config: String,
    /// `--headless-outputs`.
    pub outputs: Option<String>,
    /// `-c`.
    pub command: Option<String>,
    /// More arguments, after the others.
    pub args: Vec<String>,
    /// Extra environment.
    pub env: Vec<(String, String)>,
    /// The config path pila gets is a symlink to the file, kept elsewhere
    /// (`dotfiles/`), as dotfiles managers set it up; `config_path` and
    /// `write_config` are the file itself.
    pub config_symlink: bool,
    /// The soft limit of open files pila starts with (its hard one stays).
    pub soft_file_limit: Option<u64>,
    /// No `--config`: pila reads `$XDG_CONFIG_HOME/pila/config.toml`
    /// (`config_path`), which holds `config` as it is if that isn't empty
    /// and nothing at all otherwise (none of the defaults above).
    pub default_config_path: bool,
    /// The fonts load but aren't put in place until `release_fonts`
    /// (`PILA_HEADLESS_HOLD_FONTS=1`), to open panels before they're in;
    /// `start_with` doesn't wait for them.
    pub hold_fonts: bool,
}

pub struct TestPila {
    child: Child,
    /// The test makes it crash on purpose (`expect_crash`).
    crash_expected: bool,
    pub dir: PathBuf,
    pub config_path: PathBuf,
    pub log_path: PathBuf,
    /// `WAYLAND_DISPLAY` of this pila.
    pub display: String,
    control: BufReader<UnixStream>,
}

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// An empty directory of the test's own, removed when dropped (a failed
/// test's too). Made before the `TestPila` that uses it, it goes after it.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        // The process too: nextest runs each test in one of its own.
        let dir = std::env::temp_dir().join(format!(
            "pila-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create a temporary directory");
        TempDir(dir)
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

/// So `&dir` goes where a path does, or a variable's value.
impl<T: ?Sized> AsRef<T> for TempDir
where
    Path: AsRef<T>,
{
    fn as_ref(&self) -> &T {
        self.0.as_path().as_ref()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The config as written: the test's, plus the defaults it doesn't set.
fn full_config(config: &str) -> String {
    // Top-level keys, so before the test's sections.
    let mut text = if config.contains("autostart") {
        config.to_string()
    } else {
        format!("autostart = []\n{config}")
    };
    // Square windows, so pixels at a window's corners are its own, unless
    // the test sets the radius itself (a window rule's doesn't count).
    let config_lines = format!("\n{config}");
    let top_level = config_lines.split("\n[").next().unwrap_or_default();
    if !top_level
        .lines()
        .any(|line| line.trim_start().starts_with("corner-radius"))
    {
        text = format!("corner-radius = 0\n{text}");
    }
    if !config.contains("[animations]") {
        text.push_str("\n[animations]\nenabled = false\n");
    }
    if !config.contains("[shadow]") {
        text.push_str("\n[shadow]\nenabled = false\n");
    }
    if !config.contains("[cursor]") {
        text.push_str("\n[cursor]\nshake-to-find = false\n");
    }
    if !config.contains("[keyboard]") {
        text.push_str("\n[keyboard]\nlayout = \"us\"\n");
    }
    text
}

impl TestPila {
    /// `pila msg <args>` as a program in this session would run it, to
    /// spawn (`subscribe`) or run (`msg`).
    pub fn msg_command(&self, args: &[&str]) -> std::process::Command {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_pila"));
        command
            .arg("msg")
            .args(args)
            .env_remove("PILA_SOCKET")
            .env("WAYLAND_DISPLAY", &self.display)
            .env("XDG_RUNTIME_DIR", &self.dir);
        command
    }

    /// `pila msg <args>` run to the end.
    pub fn msg(&self, args: &[&str]) -> std::process::Output {
        self.msg_command(args).output().expect("run pila msg")
    }

    pub fn start() -> Self {
        Self::start_with(Options::default())
    }

    pub fn with_config(config: &str) -> Self {
        Self::start_with(Options {
            config: config.to_string(),
            ..Options::default()
        })
    }

    pub fn start_with(options: Options) -> Self {
        // Short: a socket path must fit in 108 bytes.
        let dir = std::env::temp_dir().join(format!(
            "pila-t{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the runtime dir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let config_dir = if options.default_config_path {
            dir.join("xdg-config/pila")
        } else {
            dir.join("config")
        };
        let config_path = config_dir.join("config.toml");
        let config_file = if options.default_config_path {
            if !options.config.is_empty() {
                std::fs::create_dir_all(&config_dir).unwrap();
                std::fs::write(&config_path, &options.config).unwrap();
            }
            config_path.clone()
        } else if options.config_symlink {
            let dotfiles = dir.join("dotfiles");
            std::fs::create_dir_all(&dotfiles).unwrap();
            dotfiles.join("pila.toml")
        } else {
            config_path.clone()
        };
        if !options.default_config_path {
            std::fs::create_dir_all(&config_dir).unwrap();
            std::fs::write(&config_file, full_config(&options.config)).unwrap();
        }
        if options.config_symlink {
            std::os::unix::fs::symlink(&config_file, &config_path).unwrap();
        }
        let log_path = dir.join("pila.log");
        let log = std::fs::File::create(&log_path).unwrap();

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pila"));
        cmd.arg("--backend").arg("headless");
        if !options.default_config_path {
            cmd.arg("--config").arg(&config_path);
        }
        if let Some(outputs) = &options.outputs {
            cmd.arg("--headless-outputs").arg(outputs);
        }
        if let Some(command) = &options.command {
            cmd.arg("-c").arg(command);
        }
        cmd.args(&options.args);
        for var in [
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
            "DISPLAY",
            "XKB_DEFAULT_LAYOUT",
            "XKB_DEFAULT_VARIANT",
            "XKB_DEFAULT_OPTIONS",
            "XKB_DEFAULT_MODEL",
            "XKB_DEFAULT_RULES",
            "PILA_MOD",
            "PILA_TERMINAL",
            "PILA_LAUNCHER",
            "DBUS_SESSION_BUS_ADDRESS",
            // A test run from a systemd service would answer for it.
            "NOTIFY_SOCKET",
            "XCURSOR_THEME",
            "XCURSOR_SIZE",
            // Crashes are logged with their backtrace without it.
            "RUST_BACKTRACE",
            "RUST_LIB_BACKTRACE",
            // Pila's own text in English (`i18n.rs`); a test sets LANG.
            "LANGUAGE",
            "LC_ALL",
            "LC_MESSAGES",
        ] {
            cmd.env_remove(var);
        }
        // Pila panics if anything changes on an output without a redraw
        // asked for it (`headless.rs`, `check_redraws`).
        cmd.env("PILA_HEADLESS_CHECK_REDRAWS", "1")
            .env("PILA_HEADLESS_CHECK_INVARIANTS", "1")
            .env("XDG_RUNTIME_DIR", &dir)
            .env("LANG", "C.UTF-8")
            .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            // No cursor theme: named cursors are the built-in arrow.
            .env("XCURSOR_PATH", dir.join("no-cursors"))
            .env(
                "RUST_LOG",
                std::env::var("PILA_TEST_LOG").unwrap_or_else(|_| "debug,smithay=info".into()),
            )
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        for (k, v) in &options.env {
            cmd.env(k, v);
        }
        if options.hold_fonts {
            cmd.env("PILA_HEADLESS_HOLD_FONTS", "1");
        }
        if let Some(soft) = options.soft_file_limit {
            use std::os::unix::process::CommandExt;
            // SAFETY: getrlimit and setrlimit are async-signal-safe.
            unsafe {
                cmd.pre_exec(move || {
                    let mut limit = libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    };
                    if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    limit.rlim_cur = soft.min(limit.rlim_max);
                    if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let child = cmd.spawn().expect("start pila");

        // The control socket appears once pila is set up.
        let started = Instant::now();
        let (control, display) = loop {
            let found = std::fs::read_dir(&dir).ok().and_then(|entries| {
                entries.flatten().find_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    let display = name.strip_suffix(".control")?.to_string();
                    Some((e.path(), display))
                })
            });
            if let Some((path, display)) = found {
                if let Ok(stream) = UnixStream::connect(&path) {
                    break (stream, display);
                }
            }
            if started.elapsed() > TIMEOUT {
                let log = std::fs::read_to_string(&log_path).unwrap_or_default();
                panic!("pila didn't start; its log:\n{}", tail(&log, 60));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        control
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut pila = TestPila {
            child,
            crash_expected: false,
            dir,
            config_path: config_file,
            log_path,
            display,
            control: BufReader::new(control),
        };
        // The fonts load in the background and end with a redraw of every
        // output: under load it came in the middle of tests counting them.
        if !options.hold_fonts {
            pila.wait_fonts();
        }
        pila
    }

    /// Put the fonts held back (`Options::hold_fonts`) in place, and wait
    /// until their redraw is asked for.
    #[track_caller]
    pub fn release_fonts(&mut self) {
        self.request(json!({"cmd": "fonts_release"}));
        self.wait_fonts();
    }

    /// Send a request; panics if pila refuses it.
    pub fn request(&mut self, request: Value) -> Value {
        let response = self.try_request(request.clone());
        assert_eq!(
            response["ok"], true,
            "request {request} failed: {}",
            response["error"]
        );
        response
    }

    pub fn try_request(&mut self, request: Value) -> Value {
        self.send_requests(std::slice::from_ref(&request));
        self.read_response(&request)
    }

    /// Answers to `requests` as Pila is once it was stopped for `time`:
    /// they're all waiting for it as it goes on, and answered before any
    /// timer due meanwhile fires.
    pub fn requests_after_a_stop<const N: usize>(
        &mut self,
        time: Duration,
        requests: [Value; N],
    ) -> [Value; N] {
        let pid = self.pid() as i32;
        // SAFETY: signals to the Pila this test started.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
        self.send_requests(&requests);
        std::thread::sleep(time);
        // SAFETY: as above.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
        requests.map(|request| self.read_response(&request))
    }

    fn send_requests(&mut self, requests: &[Value]) {
        let lines: String = requests.iter().map(|r| format!("{r}\n")).collect();
        if let Err(err) = self.control.get_mut().write_all(lines.as_bytes()) {
            panic!("control socket: {err}\n{}", self.log_tail());
        }
    }

    fn read_response(&mut self, request: &Value) -> Value {
        let mut response = String::new();
        match self.control.read_line(&mut response) {
            Ok(n) if n > 0 => serde_json::from_str(&response).expect("a JSON response"),
            other => panic!(
                "no response to {request} ({other:?}); pila died?\n{}",
                self.log_tail()
            ),
        }
    }

    pub fn state(&mut self) -> Value {
        self.request(json!({ "cmd": "state" }))
    }

    /// Stop the process `pid`, one Pila may wait for (its Xwayland), at a
    /// moment it doesn't: Pila goes on answering without it. Stopped with
    /// Pila waiting, it's let go on, to be stopped a moment later.
    #[track_caller]
    pub fn stop_not_waited_for(&mut self, pid: i32) {
        // SAFETY: only signals, to a process of the caller's test.
        let signal = |signal| assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        let started = Instant::now();
        while started.elapsed() < TIMEOUT {
            signal(libc::SIGSTOP);
            // What it sent before is Pila's to read yet, and to ask about.
            let stopped = Instant::now();
            while self.answers_within(Duration::from_secs(1)) {
                if stopped.elapsed() > Duration::from_millis(500) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            signal(libc::SIGCONT);
            self.read_response(&json!({ "cmd": "state" }));
        }
        panic!("Pila always waits for process {pid}\n{}", self.log_tail());
    }

    /// Whether Pila answers a `state` request within `time`; if not, its
    /// answer is still to be read.
    fn answers_within(&mut self, time: Duration) -> bool {
        let request = json!({ "cmd": "state" });
        self.send_requests(std::slice::from_ref(&request));
        let timeout = self.control.get_ref().read_timeout().unwrap();
        self.control.get_ref().set_read_timeout(Some(time)).unwrap();
        let answers = self.control.fill_buf().is_ok();
        self.control.get_ref().set_read_timeout(timeout).unwrap();
        if answers {
            self.read_response(&request);
        }
        answers
    }

    /// Wait until `cond` holds for the state; returns that state. Fails the
    /// test after `TIMEOUT`, showing the state and the log.
    #[track_caller]
    pub fn wait(&mut self, what: &str, cond: impl Fn(&Value) -> bool) -> Value {
        let started = Instant::now();
        loop {
            let state = self.state();
            if cond(&state) {
                return state;
            }
            if started.elapsed() > TIMEOUT {
                panic!(
                    "timed out waiting for: {what}\nstate: {}\n--- log ---\n{}",
                    serde_json::to_string_pretty(&state).unwrap(),
                    self.log_tail()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Check that `cond` keeps holding for `duration` (for "nothing
    /// happens" checks).
    #[track_caller]
    pub fn stays(&mut self, what: &str, duration: Duration, cond: impl Fn(&Value) -> bool) {
        let started = Instant::now();
        while started.elapsed() < duration {
            let state = self.state();
            assert!(
                cond(&state),
                "expected to stay true: {what}\nstate: {}\n--- log ---\n{}",
                serde_json::to_string_pretty(&state).unwrap(),
                self.log_tail()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Wait until nothing is drawing or animating.
    pub fn settle(&mut self) -> Value {
        self.wait("pila to settle", |s| {
            s["redraw_pending"] == false && s["animations"]["running"] == false
        })
    }

    /// The window with `app_id`; panics if there's none or several.
    #[track_caller]
    pub fn window(&mut self, app_id: &str) -> Value {
        let state = self.state();
        window_in(&state, app_id)
            .unwrap_or_else(|| panic!("no window {app_id:?}; state: {state:#}"))
            .clone()
    }

    /// The geometry (x, y, w, h) of the window with `app_id`.
    #[track_caller]
    pub fn geometry(&mut self, app_id: &str) -> (i64, i64, i64, i64) {
        rect(&self.window(app_id)["geometry"])
    }

    /// Pila's IPC socket, `pila msg`'s.
    pub fn ipc_socket(&self) -> PathBuf {
        self.dir.join(format!("pila-{}.sock", self.display))
    }

    /// A connection to the IPC socket by hand, its reads timing out after
    /// 10 s: (writer, reader).
    pub fn ipc_connect(&self) -> (UnixStream, BufReader<UnixStream>) {
        let writer = UnixStream::connect(self.ipc_socket()).unwrap();
        writer
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let reader = BufReader::new(writer.try_clone().unwrap());
        (writer, reader)
    }

    /// Wait for a mapped window with `app_id`; returns it.
    #[track_caller]
    pub fn wait_window(&mut self, app_id: &str) -> Value {
        let state = self.wait(&format!("window {app_id:?} to map"), |s| {
            window_in(s, app_id).is_some_and(|w| w["mapped"] == true)
        });
        window_in(&state, app_id).unwrap().clone()
    }

    /// Wait for `app_id` to have keyboard focus.
    #[track_caller]
    pub fn wait_focus(&mut self, app_id: &str) -> Value {
        self.wait(&format!("{app_id:?} to have focus"), |s| {
            s["focused"] == app_id
        })
    }

    // --- Input ---------------------------------------------------------

    pub fn key(&mut self, key: &str) {
        self.request(json!({ "cmd": "key", "key": key, "state": "tap" }));
    }

    pub fn key_press(&mut self, key: &str) {
        self.request(json!({ "cmd": "key", "key": key, "state": "press" }));
    }

    pub fn key_release(&mut self, key: &str) {
        self.request(json!({ "cmd": "key", "key": key, "state": "release" }));
    }

    /// `Super+Shift+q`: pressed in order, released in reverse.
    pub fn combo(&mut self, keys: &str) {
        self.request(json!({ "cmd": "combo", "keys": keys }));
    }

    pub fn move_to(&mut self, x: f64, y: f64) {
        self.request(json!({ "cmd": "move", "x": x, "y": y }));
    }

    /// Shake the pointer: twelve times back and forth, 200 px wide, ending
    /// at (x, y), as fast as requests go (shake to find, `shake_cursor.rs`).
    pub fn shake_pointer(&mut self, x: f64, y: f64) {
        for leg in 0..12 {
            for i in 0..=10 {
                let dx = 20.0 * i as f64;
                let dx = if leg % 2 == 0 { -dx } else { dx - 200.0 };
                self.move_to(x + dx, y);
            }
        }
    }

    pub fn move_by(&mut self, dx: f64, dy: f64) {
        self.request(json!({ "cmd": "rel", "dx": dx, "dy": dy }));
    }

    pub fn click(&mut self, button: &str) {
        self.request(json!({ "cmd": "button", "button": button, "state": "click" }));
    }

    pub fn press(&mut self, button: &str) {
        self.request(json!({ "cmd": "button", "button": button, "state": "press" }));
    }

    pub fn release(&mut self, button: &str) {
        self.request(json!({ "cmd": "button", "button": button, "state": "release" }));
    }

    /// Press the left button at `at` from the top left of `app_id`'s
    /// window, and wait until `app` has the press.
    pub fn press_in(&mut self, app: &Client, app_id: &str, at: (i64, i64)) {
        let (x, y, ..) = rect(&self.window(app_id)["geometry"]);
        self.move_to((x + at.0) as f64, (y + at.1) as f64);
        self.press("left");
        app.wait_pressed();
    }

    /// Move to (x, y) and click there with the left button.
    pub fn click_at(&mut self, x: f64, y: f64) {
        self.move_to(x, y);
        self.click("left");
    }

    pub fn scroll(&mut self, source: &str, h: f64, v: f64) {
        self.request(json!({ "cmd": "axis", "source": source, "h": h, "v": v }));
    }

    pub fn gesture(&mut self, request: Value) {
        let mut request = request;
        request["cmd"] = "gesture".into();
        self.request(request);
    }

    /// The color at a global logical point: [r, g, b, a].
    pub fn pixel(&mut self, x: f64, y: f64) -> [u8; 4] {
        let r = self.request(json!({ "cmd": "pixels", "x": x, "y": y, "w": 1, "h": 1 }));
        let px: Vec<u8> = r["rgba"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u8)
            .collect();
        [px[0], px[1], px[2], px[3]]
    }

    /// Wait until the pixel at (x, y) is `color` (for content a client
    /// draws on its own schedule, e.g. through Xwayland).
    #[track_caller]
    pub fn wait_pixel(&mut self, x: f64, y: f64, color: [u8; 4]) {
        self.wait_pixel_is(x, y, &format!("{color:?}"), |px| px == color);
    }

    /// Wait until the pixel at (x, y) is `what`, as `is` tells.
    #[track_caller]
    pub fn wait_pixel_is(&mut self, x: f64, y: f64, what: &str, is: impl Fn([u8; 4]) -> bool) {
        let started = Instant::now();
        loop {
            let px = self.pixel(x, y);
            if is(px) {
                return;
            }
            if started.elapsed() > TIMEOUT {
                panic!("the pixel at {x},{y} is {px:?}, not {what}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Replace the config file (pila reloads it).
    pub fn write_config(&mut self, config: &str) {
        // Atomically, as editors do: the reload never sees half a file.
        let tmp = self.config_path.with_extension("tmp");
        std::fs::write(&tmp, full_config(config)).unwrap();
        std::fs::rename(&tmp, &self.config_path).unwrap();
    }

    /// The process id of this pila.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Lower this pila's limit of open files (soft and hard) so that only
    /// `room` more descriptors open: the next few it takes run out.
    ///
    /// The limit bounds a new descriptor's number, not how many are open,
    /// and a new one takes the lowest number free: one closed below others
    /// leaves a hole that opens whatever the count. So the limit is the
    /// number with `room` free ones below it.
    pub fn limit_open_files(&self, room: u64) {
        let open: std::collections::HashSet<u64> =
            std::fs::read_dir(format!("/proc/{}/fd", self.pid()))
                .unwrap()
                .map(|entry| {
                    entry
                        .unwrap()
                        .file_name()
                        .to_str()
                        .unwrap()
                        .parse()
                        .unwrap()
                })
                .collect();
        let mut free = 0;
        let mut number = 0;
        while open.contains(&number) || free < room {
            if !open.contains(&number) {
                free += 1;
            }
            number += 1;
        }
        let limit = libc::rlimit {
            rlim_cur: number,
            rlim_max: number,
        };
        // SAFETY: `limit` is a valid rlimit; pila is our own child.
        let set = unsafe {
            libc::prlimit(
                self.pid() as libc::pid_t,
                libc::RLIMIT_NOFILE,
                &limit,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(set, 0, "{}", std::io::Error::last_os_error());
    }

    /// Connect a synthetic client.
    pub fn client(&self) -> Client {
        Client::connect(&self.dir.join(&self.display))
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    pub fn log_tail(&self) -> String {
        tail(&self.log(), 80)
    }

    /// Wait until the fonts are loaded and the redraw of every output they
    /// end with is asked for (`main.rs`), or there are none (as in CI): a
    /// test counting redraws must not count that one. `start_with` does.
    #[track_caller]
    fn wait_fonts(&mut self) {
        // The loop runs first (its answer may take a while: Xwayland's
        // socket search under load), then the fonts' ping is handled at once.
        self.state();
        let started = Instant::now();
        while !["fonts in place: redrawing every output", "no fonts found"]
            .iter()
            .any(|line| self.log().contains(line))
        {
            assert!(started.elapsed() < TIMEOUT, "the fonts never loaded");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait until the log has a line containing `text`.
    #[track_caller]
    pub fn wait_log(&mut self, text: &str) {
        let started = Instant::now();
        while !self.log().contains(text) {
            if started.elapsed() > TIMEOUT {
                panic!("no {text:?} in the log:\n{}", self.log_tail());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Wait for a file in pila's runtime directory (`$XDG_RUNTIME_DIR`,
    /// which spawned commands inherit) to exist and be non-empty; its
    /// contents.
    #[track_caller]
    pub fn wait_file(&self, name: &str) -> String {
        let path = self.dir.join(name);
        let started = Instant::now();
        loop {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if !text.is_empty() {
                    return text;
                }
            }
            if started.elapsed() > TIMEOUT {
                panic!(
                    "no file {name} from a spawned command:\n{}",
                    self.log_tail()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// This Pila is made to crash: its panic doesn't fail the test.
    pub fn expect_crash(&mut self) {
        self.crash_expected = true;
    }

    /// Whether pila is still running.
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Wait for pila to exit by itself; its exit status.
    pub fn wait_exit(&mut self) -> std::process::ExitStatus {
        let started = Instant::now();
        loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                return status;
            }
            if started.elapsed() > TIMEOUT {
                panic!("pila didn't exit:\n{}", self.log_tail());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// SIGTERM quits pila cleanly (Xwayland stopped, its display's lock and socket
/// in /tmp removed, a coverage profile written); SIGKILL if it doesn't.
pub fn stop_pila(child: &mut Child) {
    // Only while it runs: one already reaped (`wait_exit`, `alive`) gave its
    // PID back, maybe to another test's process by now.
    if matches!(child.try_wait(), Ok(None)) {
        // SAFETY: a signal to our own child, not reaped yet.
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    }
    let started = Instant::now();
    while matches!(child.try_wait(), Ok(None)) && started.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for TestPila {
    fn drop(&mut self) {
        stop_pila(&mut self.child);
        let log = self.log();
        if std::thread::panicking() {
            eprintln!(
                "--- pila's log ({}) ---\n{}",
                self.log_path.display(),
                tail(&log, 120)
            );
        }
        // A crash fails the test even if its checks passed, and so does a
        // sanitizer's report (the weekly AddressSanitizer run, fuzz.yml).
        let panicked = (log.contains("panicked") && !self.crash_expected)
            || log.contains("ERROR: AddressSanitizer");
        if !std::thread::panicking() || std::env::var_os("PILA_TEST_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
        if panicked && !std::thread::panicking() {
            panic!("pila panicked:\n{}", tail(&log, 120));
        }
    }
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// The time an event of `tag` named `name` carries (ext's
/// `PresentationTime`, wlr-screencopy's `Ready`).
pub fn event_time(client: &client::Client, tag: &str, name: &str) -> Duration {
    let event = client
        .logged(tag)
        .into_iter()
        .find(|e| e.starts_with(name))
        .unwrap_or_else(|| panic!("no {name} for {tag}"));
    let field = |name: &str| -> u64 {
        let at = event.find(&format!("{name}: ")).unwrap() + name.len() + 2;
        event[at..]
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let secs = (field("tv_sec_hi") << 32) | field("tv_sec_lo");
    Duration::new(secs, field("tv_nsec") as u32)
}

/// CLOCK_MONOTONIC, the clock wp_presentation announces, as pila reads it.
pub fn monotonic_now() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    assert_eq!(
        // SAFETY: a valid pointer to a timespec.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) },
        0
    );
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// The window with `app_id` in a state; panics if several match.
pub fn window_in<'a>(state: &'a Value, app_id: &str) -> Option<&'a Value> {
    let mut found = state["windows"]
        .as_array()?
        .iter()
        .filter(|w| w["app_id"] == app_id);
    let first = found.next();
    assert!(found.next().is_none(), "several windows {app_id:?}");
    first
}

/// The geometry (x, y, w, h) of the window with `app_id` in a state; panics
/// if there's none.
#[track_caller]
pub fn geometry_in(state: &Value, app_id: &str) -> (i64, i64, i64, i64) {
    let Some(window) = window_in(state, app_id) else {
        panic!("no window {app_id:?}");
    };
    rect(&window["geometry"])
}

/// Whether two pixels' colors are within `tolerance` of each other in
/// every channel but alpha.
pub fn near(a: [u8; 4], b: [u8; 4], tolerance: i32) -> bool {
    (0..3).all(|i| (a[i] as i32 - b[i] as i32).abs() <= tolerance)
}

/// A client's ARGB color (`Client`'s buffers) in `TestPila::pixel`'s RGBA.
pub fn rgba([a, r, g, b]: [u8; 4]) -> [u8; 4] {
    [r, g, b, a]
}

/// Whether `veiled` is `lit` under a veil of `background` at `alpha` (a
/// control that takes no input yet: `panel::unarmed_veil`), within a step
/// or two of rounding.
pub fn is_veiled(veiled: [u8; 4], lit: [u8; 4], background: [u8; 4], alpha: f32) -> bool {
    (0..3).all(|i| {
        let expected = f32::from(background[i]) * alpha + f32::from(lit[i]) * (1.0 - alpha);
        (f32::from(veiled[i]) - expected).abs() <= 3.0
    })
}

/// A rectangle of the state as (x, y, w, h).
pub fn rect(value: &Value) -> (i64, i64, i64, i64) {
    (
        value["x"].as_i64().unwrap(),
        value["y"].as_i64().unwrap(),
        value["w"].as_i64().unwrap(),
        value["h"].as_i64().unwrap(),
    )
}

/// The app ids of the mapped windows, back to front.
pub fn stacking(state: &Value) -> Vec<String> {
    let mut windows: Vec<&Value> = state["windows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["stack"].is_number())
        .collect();
    windows.sort_by_key(|w| w["stack"].as_u64());
    windows
        .iter()
        .map(|w| w["app_id"].as_str().unwrap().to_string())
        .collect()
}
