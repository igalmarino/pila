//! Random sequences of window management (`proptest`): windows opened,
//! closed, unmapped and mapped again by their clients, minimized and focused
//! through IPC, every action a binding can run, apps asking to be maximized,
//! fullscreen or minimized, clients dying, outputs plugged and unplugged, the
//! session locked and unlocked, the pointer moved and its buttons pressed
//! and released (with Mod or not), menus opened with a grab, in any order. After every step Pila must hold
//! its invariants (`headless::broken_invariant`, asked through the control
//! socket's `invariants`), know exactly the windows the clients have mapped,
//! and not have panicked (its debug assertions, the redraw and invariant
//! checks of `PILA_HEADLESS_CHECK_*`, which the harness turns on).
//!
//! What it catches is what nobody thought to write a test for: a sequence
//! that fails is shrunk to the shortest one that still does, printed, and
//! kept in `random_sequences.regressions` (replayed first on every run). A
//! bug found that way also gets a test of its own, written from that
//! sequence, in the file of its subsystem.
//!
//! Each case starts a Pila, so there are few of them on a normal run:
//! `PROPTEST_CASES=500 cargo test --test random_sequences` for a long hunt.

mod common;

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use common::{
    client::Window, json, protocols::Placement, window_in, Client, Options, TestPila, Value,
};
use proptest::{prelude::*, test_runner::FileFailurePersistence};
use wayland_protocols::{
    ext::session_lock::v1::client::ext_session_lock_v1::ExtSessionLockV1,
    xdg::shell::client::xdg_popup::XdgPopup,
};

/// The cases of a normal run (`PROPTEST_CASES` overrides it).
const CASES: u32 = 6;

/// The longest sequence.
const MAX_STEPS: usize = 40;

/// The app clients a sequence can have at once.
const CLIENTS: usize = 2;

/// Sizes of the outputs a sequence plugs in.
const OUTPUT_SIZES: [&str; 3] = ["1024x768", "1920x1080", "800x600@75"];

/// What a step does to a window: one of those open, by its index modulo
/// their number when the step runs (so a sequence stays meaningful while
/// it's shrunk).
type Pick = usize;

/// Picks stay small, so a shrunk sequence reads well.
const PICKS: std::ops::Range<Pick> = 0..8;

/// A request an app makes on its own toplevel.
#[derive(Debug, Clone, Copy)]
enum AppRequest {
    SetMaximized,
    UnsetMaximized,
    SetFullscreen,
    UnsetFullscreen,
    SetMinimized,
}

/// How a window asks to start.
#[derive(Debug, Clone, Copy)]
enum Start {
    Normal,
    Maximized,
    Fullscreen,
}

#[derive(Debug, Clone)]
enum Step {
    /// A new window from one of the app clients (connected if it isn't).
    Open {
        client: usize,
        start: Start,
        size: (i32, i32),
    },
    /// The app destroys its toplevel.
    Close(Pick),
    /// The app unmaps the window (a null buffer), keeping its objects.
    Unmap(Pick),
    /// The app maps it again (`Unmap` first, or nothing happens).
    Remap(Pick),
    /// `pila msg` minimize, by id.
    Minimize(Pick),
    /// `pila msg` focus, by id (which brings a minimized window back).
    Focus(Pick),
    /// The app asks for a state itself.
    Request(Pick, AppRequest),
    /// A binding's action, through IPC.
    Action(&'static str),
    /// An app client dies with all its windows.
    Disconnect(usize),
    /// A new output.
    AddOutput(usize),
    /// An output goes away (the last one too).
    RemoveOutput(Pick),
    /// A locker locks the session, with a lock surface on every output.
    Lock,
    /// It unlocks.
    Unlock,
    /// The pointer goes there (anywhere: over windows, title bars, borders,
    /// panels, off the outputs).
    MoveTo(i32, i32),
    /// A button goes down, with Mod held (a move or resize) or not; it
    /// stays down until a `Release`.
    Press {
        button: &'static str,
        with_mod: bool,
    },
    Release(&'static str),
    /// The app opens a menu on the window, with a grab (Pila takes it if
    /// the app's last serial was a press, else dismisses it), closing the
    /// menu it had open first, as apps do (a second grabbing menu that
    /// isn't the first's child is a protocol error).
    Popup(Pick),
}

const BUTTONS: [&str; 3] = ["left", "right", "middle"];

/// Every action a sequence may run: all that bindings can, but those that
/// end the session, switch VTs, start programs or end an app (`NOT_RUN`;
/// `force-close`: which app the focus is on, the model doesn't follow).
/// `sequences_run_every_action_of_the_manual` checks none is forgotten.
const ACTIONS: &[&str] = &[
    "close",
    "window-menu",
    "cycle-focus",
    "cycle-focus-back",
    "minimize",
    "maximize",
    "fullscreen",
    "snap-left",
    "snap-right",
    "snap-top",
    "snap-bottom",
    "snap-top-left",
    "snap-top-right",
    "snap-bottom-left",
    "snap-bottom-right",
    "snap-toward left",
    "snap-toward right",
    "snap-toward up",
    "snap-toward down",
    "restore",
    "move-left",
    "move-right",
    "move-up",
    "move-down",
    "grow-width",
    "shrink-width",
    "grow-height",
    "shrink-height",
    "center",
    "toggle-always-on-top",
    "toggle-all-workspaces",
    "show-desktop",
    "show-shortcuts",
    "reload-config",
    "toggle-shortcuts-inhibit",
    "overview",
    "overview open",
    "overview close",
    "power-off-monitors",
    "power-on-monitors",
    "workspace 1",
    "workspace 2",
    "workspace 4",
    "workspace next",
    "workspace prev",
    "workspace back",
    "move-to-workspace 1",
    "move-to-workspace 2",
    "move-to-workspace 4",
    "move-to-workspace next",
    "move-to-workspace prev",
    "move-to-workspace back",
    "move-to-workspace 1 follow",
    "move-to-workspace 2 follow",
    "move-to-workspace next follow",
    "move-to-workspace prev follow",
    "move-to-workspace back follow",
    "focus-output next",
    "focus-output prev",
    "move-to-output next",
    "move-to-output prev",
    "switch-layout 1",
    "switch-layout next",
    "switch-layout prev",
];

fn app_request() -> impl Strategy<Value = AppRequest> {
    prop_oneof![
        Just(AppRequest::SetMaximized),
        Just(AppRequest::UnsetMaximized),
        Just(AppRequest::SetFullscreen),
        Just(AppRequest::UnsetFullscreen),
        Just(AppRequest::SetMinimized),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    let start = prop_oneof![
        6 => Just(Start::Normal),
        1 => Just(Start::Maximized),
        1 => Just(Start::Fullscreen),
    ];
    let open = (0..CLIENTS, start, 100..900i32, 100..700i32).prop_map(|(client, start, w, h)| {
        Step::Open {
            client,
            start,
            size: (w, h),
        }
    });
    prop_oneof![
        8 => open,
        3 => PICKS.prop_map(Step::Close),
        1 => PICKS.prop_map(Step::Unmap),
        1 => PICKS.prop_map(Step::Remap),
        2 => PICKS.prop_map(Step::Minimize),
        3 => PICKS.prop_map(Step::Focus),
        3 => (PICKS, app_request()).prop_map(|(w, r)| Step::Request(w, r)),
        20 => proptest::sample::select(ACTIONS).prop_map(Step::Action),
        1 => (0..CLIENTS).prop_map(Step::Disconnect),
        1 => (0..OUTPUT_SIZES.len()).prop_map(Step::AddOutput),
        1 => PICKS.prop_map(Step::RemoveOutput),
        1 => Just(Step::Lock),
        1 => Just(Step::Unlock),
        4 => (-50..2400i32, -50..900i32).prop_map(|(x, y)| Step::MoveTo(x, y)),
        3 => (proptest::sample::select(&BUTTONS[..]), any::<bool>())
            .prop_map(|(button, with_mod)| Step::Press { button, with_mod }),
        3 => proptest::sample::select(&BUTTONS[..]).prop_map(Step::Release),
        2 => PICKS.prop_map(Step::Popup),
    ]
}

/// A window a client opened and hasn't destroyed.
struct Tracked {
    client: usize,
    window: Window,
    app_id: String,
    /// The client has it mapped (it hasn't unmapped it since).
    mapped: bool,
}

struct Locker {
    client: Client,
    lock: ExtSessionLockV1,
}

/// One sequence running on its own Pila.
struct Run {
    pila: TestPila,
    ipc: (UnixStream, BufReader<UnixStream>),
    clients: Vec<Option<Client>>,
    windows: Vec<Tracked>,
    outputs: Vec<String>,
    opened: usize,
    plugged: usize,
    locker: Option<Locker>,
    /// The buttons held down.
    pressed: Vec<&'static str>,
    /// The menu each client has open (`Popup`).
    menus: Vec<Option<XdgPopup>>,
}

impl Run {
    fn start() -> Self {
        let pila = TestPila::start_with(Options {
            outputs: Some("A:1280x800,B:1024x768".into()),
            ..Options::default()
        });
        let ipc = pila.ipc_connect();
        Run {
            pila,
            ipc,
            clients: (0..CLIENTS).map(|_| None).collect(),
            windows: Vec::new(),
            outputs: vec!["A".into(), "B".into()],
            opened: 0,
            plugged: 0,
            locker: None,
            pressed: Vec::new(),
            menus: (0..CLIENTS).map(|_| None).collect(),
        }
    }

    fn ipc(&mut self, request: Value) -> Value {
        let (writer, reader) = &mut self.ipc;
        writeln!(writer, "{request}").expect("write to the IPC socket");
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .expect("an answer on the IPC socket");
        serde_json::from_str(&line).expect("a JSON answer")
    }

    /// A request Pila must accept, unless the session is locked.
    fn ipc_ok(&mut self, request: Value) {
        let answer = self.ipc(request.clone());
        let locked = self.locker.is_some();
        assert!(
            answer["ok"] == true || locked && answer["error"] == "the session is locked",
            "IPC {request} failed: {answer}"
        );
    }

    fn pick(&self, pick: Pick) -> Option<usize> {
        (!self.windows.is_empty()).then(|| pick % self.windows.len())
    }

    fn client(&self, index: usize) -> &Client {
        self.clients[index].as_ref().expect("a connected client")
    }

    /// Pila's id of a tracked window (`pila msg windows`).
    fn id(&mut self, index: usize) -> Option<String> {
        let app_id = self.windows[index].app_id.clone();
        let state = self.pila.state();
        window_in(&state, &app_id).and_then(|w| w["id"].as_str().map(str::to_string))
    }

    fn run(&mut self, step: &Step) {
        match *step {
            Step::Open {
                client,
                start,
                size,
            } => {
                if self.clients[client].is_none() {
                    self.clients[client] = Some(self.pila.client());
                }
                let app_id = format!("w{}", self.opened);
                self.opened += 1;
                let builder = self.client(client).window(&app_id).size(size.0, size.1);
                let builder = match start {
                    Start::Normal => builder,
                    Start::Maximized => builder.maximized(),
                    Start::Fullscreen => builder.fullscreen(),
                };
                let window = builder.create();
                self.pila.wait(&format!("{app_id} to be managed"), |s| {
                    window_in(s, &app_id).is_some()
                });
                self.windows.push(Tracked {
                    client,
                    window,
                    app_id,
                    mapped: true,
                });
            }
            Step::Close(pick) => {
                if let Some(i) = self.pick(pick) {
                    let tracked = self.windows.remove(i);
                    self.client(tracked.client).destroy(tracked.window);
                }
            }
            Step::Unmap(pick) => {
                if let Some(i) = self.pick(pick).filter(|&i| self.windows[i].mapped) {
                    let Tracked { client, window, .. } = self.windows[i];
                    self.client(client).unmap(window);
                    self.windows[i].mapped = false;
                }
            }
            Step::Remap(pick) => {
                if let Some(i) = self.pick(pick).filter(|&i| !self.windows[i].mapped) {
                    let Tracked { client, window, .. } = self.windows[i];
                    self.client(client).remap(window);
                    self.windows[i].mapped = true;
                    let app_id = self.windows[i].app_id.clone();
                    self.pila.wait(&format!("{app_id} to map again"), |s| {
                        window_in(s, &app_id).is_some()
                    });
                }
            }
            Step::Minimize(pick) | Step::Focus(pick) => {
                let Some(i) = self.pick(pick).filter(|&i| self.windows[i].mapped) else {
                    return;
                };
                let Some(id) = self.id(i) else {
                    return;
                };
                let request = if matches!(step, Step::Minimize(_)) {
                    "minimize"
                } else {
                    "focus"
                };
                self.ipc_ok(json!({ "request": request, "id": id }));
            }
            Step::Request(pick, request) => {
                if let Some(i) = self.pick(pick).filter(|&i| self.windows[i].mapped) {
                    let Tracked { client, window, .. } = self.windows[i];
                    self.client(client)
                        .request(window, |toplevel| match request {
                            AppRequest::SetMaximized => toplevel.set_maximized(),
                            AppRequest::UnsetMaximized => toplevel.unset_maximized(),
                            AppRequest::SetFullscreen => toplevel.set_fullscreen(None),
                            AppRequest::UnsetFullscreen => toplevel.unset_fullscreen(),
                            AppRequest::SetMinimized => toplevel.set_minimized(),
                        });
                }
            }
            Step::Action(action) => {
                self.ipc_ok(json!({ "request": "action", "action": action }));
            }
            Step::Disconnect(client) => {
                if let Some(mut gone) = self.clients[client].take() {
                    self.menus[client] = None;
                    gone.disconnect();
                    self.windows.retain(|w| w.client != client);
                }
            }
            Step::AddOutput(size) => {
                let name = format!("P{}", self.plugged);
                self.plugged += 1;
                let spec = format!("{name}:{}", OUTPUT_SIZES[size]);
                let outputs = |s: &common::client::Shared| {
                    s.globals
                        .iter()
                        .filter(|(_, i, _)| i == "wl_output")
                        .count()
                };
                let before = self.locker.as_ref().map(|l| outputs(&l.client.lock()));
                self.pila
                    .request(json!({ "cmd": "output_add", "spec": spec }));
                self.outputs.push(name.clone());
                // A locker covers the new output too, as lockers do.
                if let (Some(locker), Some(before)) = (&self.locker, before) {
                    let client = &locker.client;
                    client.wait("the new output's global", |s| outputs(s) > before);
                    client.bind_output_global(before);
                    client.wait(&format!("output {name}'s name"), |s| {
                        s.outputs.iter().any(|(_, n)| *n == name)
                    });
                    client.lock_surface(&locker.lock, &name, [255, 0, 0, 0]);
                }
            }
            Step::RemoveOutput(pick) => {
                // The last one too: windows open, fill and close with none.
                if !self.outputs.is_empty() {
                    let name = self.outputs.remove(pick % self.outputs.len());
                    self.pila
                        .request(json!({ "cmd": "output_remove", "name": name }));
                }
            }
            Step::Lock => {
                if self.locker.is_some() {
                    return;
                }
                let client = self.pila.client();
                let lock = client.lock_session();
                client.roundtrip();
                for output in &self.outputs {
                    client.lock_surface(&lock, output, [255, 0, 0, 0]);
                }
                client.wait_logged("lock", "Locked");
                self.pila.wait("the session to lock", |s| {
                    s["locked"] == true && s["lock_pending"] == false
                });
                self.locker = Some(Locker { client, lock });
            }
            Step::Unlock => {
                if let Some(locker) = self.locker.take() {
                    locker.lock.unlock_and_destroy();
                    locker.client.roundtrip();
                    self.pila
                        .wait("the session to unlock", |s| s["locked"] == false);
                }
            }
            Step::MoveTo(x, y) => self.pila.move_to(f64::from(x), f64::from(y)),
            Step::Press { button, with_mod } => {
                if self.pressed.contains(&button) {
                    return;
                }
                if with_mod {
                    self.pila.key_press("Super");
                }
                self.pila.press(button);
                if with_mod {
                    self.pila.key_release("Super");
                }
                self.pressed.push(button);
            }
            Step::Release(button) => {
                if let Some(i) = self.pressed.iter().position(|b| *b == button) {
                    self.pressed.remove(i);
                    self.pila.release(button);
                }
            }
            Step::Popup(pick) => {
                if let Some(i) = self.pick(pick).filter(|&i| self.windows[i].mapped) {
                    let Tracked { client, window, .. } = self.windows[i];
                    if let Some(menu) = self.menus[client].take() {
                        menu.destroy();
                    }
                    let name = format!("menu{}", self.opened);
                    self.opened += 1;
                    let (_, menu) = self.client(client).popup(
                        &name,
                        Ok(window),
                        &Placement::default(),
                        true,
                        [255, 0, 200, 0],
                    );
                    self.menus[client] = Some(menu);
                }
            }
        }
    }

    /// Wait for every client and Pila to have dealt with the step, as apps
    /// would: a window Pila asked to close is closed.
    fn sync(&mut self) {
        for _ in 0..2 {
            for client in self.clients.iter().flatten() {
                client.roundtrip();
            }
            let mut i = 0;
            while i < self.windows.len() {
                let Tracked { client, window, .. } = self.windows[i];
                let client = self.client(client);
                if client.with_window(window, |w| w.close_requested) {
                    client.destroy(window);
                    self.windows.remove(i);
                } else {
                    i += 1;
                }
            }
            if let Some(locker) = &self.locker {
                locker.client.roundtrip();
            }
            self.pila.settle();
        }
    }

    /// What must hold after every step.
    fn check(&mut self) {
        // The invariants, which a menu closing may take a moment to restore.
        let started = Instant::now();
        loop {
            let answer = self.pila.request(json!({ "cmd": "invariants" }));
            let Some(broken) = answer["broken"].as_str() else {
                break;
            };
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "invariant broken: {broken}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // Pila manages exactly the windows the clients have mapped, once each.
        let state = self.pila.state();
        let mut managed: Vec<&str> = state["windows"]
            .as_array()
            .expect("the windows")
            .iter()
            .filter_map(|w| w["app_id"].as_str())
            .collect();
        managed.sort_unstable();
        let mut expected: Vec<&str> = self
            .windows
            .iter()
            .filter(|w| w.mapped)
            .map(|w| w.app_id.as_str())
            .collect();
        expected.sort_unstable();
        assert_eq!(managed, expected, "the windows Pila manages");

        // The keyboard is on a window that's on screen, or on none.
        if let Some(focused) = state["focused"].as_str() {
            if let Some(window) = window_in(&state, focused) {
                assert_eq!(
                    window["mapped"], true,
                    "the focused window {focused} isn't on screen: {window}"
                );
            }
        }
    }
}

fn run_sequence(steps: &[Step]) {
    let mut run = Run::start();
    for (n, step) in steps.iter().enumerate() {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run.run(step);
            run.sync();
            run.check();
        }));
        if let Err(panic) = outcome {
            eprintln!("failed at step {n}: {step:?}");
            std::panic::resume_unwind(panic);
        }
    }
}

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(CASES),
        // Each try starts a Pila: a few hundred are minutes.
        max_shrink_iters: 300,
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn random_window_management_keeps_the_invariants(
        steps in proptest::collection::vec(step(), 1..=MAX_STEPS)
    ) {
        run_sequence(&steps);
    }
}

/// The actions sequences leave out, as `ACTIONS` says why: they end the
/// session, start programs or end an app.
const NOT_RUN: &[&str] = &[
    "spawn <command>",
    "terminal",
    "launcher",
    "force-close",
    "quit",
    "confirm-quit",
];

/// Each form the manual gives an action (`snap-toward <left|right|up|down>`: four)
/// is in `ACTIONS` or `NOT_RUN`, so a new action, or a new argument of one,
/// gets run too.
#[test]
fn sequences_run_every_action_of_the_manual() {
    let manual = include_str!("../docs/MANUAL.md");
    let section = manual.split("\n### Actions\n").nth(1).unwrap();
    let section = section.split("\n## ").next().unwrap();
    let mut missing = Vec::new();
    for line in section.lines().filter_map(|l| l.strip_prefix("- ")) {
        // The names before the description: "`minimize`, `maximize` (toggles), ...:".
        let names = line.split(": ").next().unwrap();
        for name in names.split('`').skip(1).step_by(2) {
            if NOT_RUN.contains(&name) {
                continue;
            }
            let forms = forms(name).into_iter();
            missing.extend(forms.filter(|form| !ACTIONS.contains(&form.as_str())));
        }
    }
    assert!(
        missing.is_empty(),
        "in docs/MANUAL.md's actions, not in ACTIONS nor NOT_RUN: {missing:?}"
    );
}

/// Every way to write `name`: each choice of a `<a|b>`, `n` as 1, with and
/// without an optional `[word]`.
fn forms(name: &str) -> Vec<String> {
    let mut forms = vec![String::new()];
    for word in name.split(' ') {
        let choices: Vec<String> = if let Some(inner) = word.strip_prefix('<') {
            let inner = inner.strip_suffix('>').unwrap();
            let one = |c: &str| if c == "n" { "1" } else { c }.to_string();
            inner.split('|').map(|c| format!(" {}", one(c))).collect()
        } else if let Some(inner) = word.strip_prefix('[') {
            vec![
                String::new(),
                format!(" {}", inner.strip_suffix(']').unwrap()),
            ]
        } else {
            vec![format!(" {word}")]
        };
        forms = forms
            .iter()
            .flat_map(|form| choices.iter().map(move |c| format!("{form}{c}")))
            .collect();
    }
    forms
        .into_iter()
        .map(|f| f.trim_start().to_string())
        .collect()
}
