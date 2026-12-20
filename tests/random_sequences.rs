//! Random sequences of window management (`proptest`): windows opened,
//! closed, unmapped and mapped again by their clients, minimized and focused
//! through IPC, every action a binding can run, apps asking to be maximized,
//! fullscreen or minimized, clients dying, outputs plugged and unplugged, the
//! session locked and unlocked, the pointer moved and its buttons pressed
//! and released (with Mod or not), menus opened with a grab, in any order;
//! and, in a second test, the same with an X11 app's windows and menus among
//! them (through Xwayland, when it's installed). After every step Pila must hold
//! its invariants (`headless::broken_invariant`, asked through the control
//! socket's `invariants`), know exactly the windows the clients have mapped,
//! stack X11 windows as X does (`x11::wait_x_stacking_agrees`), and not have
//! panicked (its debug assertions, the redraw and invariant checks of
//! `PILA_HEADLESS_CHECK_*`, which the harness turns on).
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
    client::Window,
    geometry_in, json,
    protocols::Placement,
    window_in,
    x11::{wait_x_stacking_agrees, X11},
    Client, Options, TestPila, Value,
};
use proptest::{prelude::*, strategy::BoxedStrategy, test_runner::FileFailurePersistence};
use wayland_protocols::{
    ext::session_lock::v1::client::ext_session_lock_v1::ExtSessionLockV1,
    xdg::shell::client::xdg_popup::XdgPopup,
};
use x11rb::{
    connection::Connection,
    protocol::{xproto::ConnectionExt, Event},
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
    /// isn't the first's child is a protocol error). An X11 app's menu is an
    /// override-redirect window over it, which the app closes with the
    /// window.
    Popup(Pick),
    /// A new window from the X11 app (connected, and Xwayland started, if
    /// it isn't).
    OpenX11 {
        start: Start,
        size: (u16, u16),
    },
    /// The X11 app dies with all its windows.
    DisconnectX11,
}

const BUTTONS: [&str; 3] = ["left", "right", "middle"];

/// The `_NET_WM_STATE` an X11 app sets or asks for to be maximized.
const MAXIMIZED: [&str; 2] = [
    "_NET_WM_STATE_MAXIMIZED_VERT",
    "_NET_WM_STATE_MAXIMIZED_HORZ",
];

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

fn start() -> impl Strategy<Value = Start> {
    prop_oneof![
        6 => Just(Start::Normal),
        1 => Just(Start::Maximized),
        1 => Just(Start::Fullscreen),
    ]
}

/// A step, with an X11 app's among them if `x11`. Without, the steps are
/// generated as before X11 apps took part, so the seeds kept in
/// `random_sequences.regressions` still give the sequences they were saved
/// for.
fn step(x11: bool) -> BoxedStrategy<Step> {
    let open = (0..CLIENTS, start(), 100..900i32, 100..700i32).prop_map(|(client, start, w, h)| {
        Step::Open {
            client,
            start,
            size: (w, h),
        }
    });
    let wayland = prop_oneof![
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
    ];
    if !x11 {
        return wayland.boxed();
    }
    let x11 = prop_oneof![
        8 => (start(), 100..900u16, 100..700u16)
            .prop_map(|(start, w, h)| Step::OpenX11 { start, size: (w, h) }),
        1 => Just(Step::DisconnectX11),
    ];
    prop_oneof![6 => wayland, 1 => x11].boxed()
}

/// Whose window it is.
#[derive(Clone, Copy)]
enum Kind {
    /// One of the Wayland app clients'.
    Wayland { client: usize, window: Window },
    /// The X11 app's, by its X id.
    X11(u32),
}

/// A window a client opened and hasn't destroyed.
struct Tracked {
    kind: Kind,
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
    /// The X11 app, once a step opened one of its windows.
    x11: Option<X11>,
    /// The X11 app's menu (`Popup`), and the app id of the window it's on.
    x11_menu: Option<(u32, String)>,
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
            x11: None,
            x11_menu: None,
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
                    kind: Kind::Wayland { client, window },
                    app_id,
                    mapped: true,
                });
            }
            Step::OpenX11 { start, size } => {
                if self.x11.is_none() {
                    self.x11 = X11::connect(&mut self.pila);
                }
                let Some(x) = &self.x11 else {
                    return; // Xwayland isn't installed.
                };
                let app_id = format!("x{}", self.opened);
                self.opened += 1;
                let id = x.unmapped_window(&app_id, size, 0x3366cc, false);
                match start {
                    Start::Normal => {}
                    Start::Maximized => x.set_net_wm_state(id, &MAXIMIZED),
                    Start::Fullscreen => x.set_net_wm_state(id, &["_NET_WM_STATE_FULLSCREEN"]),
                }
                x.conn.map_window(id).unwrap();
                x.conn.flush().unwrap();
                self.wait_shown(&app_id, true);
                self.windows.push(Tracked {
                    kind: Kind::X11(id),
                    app_id,
                    mapped: true,
                });
            }
            Step::Close(pick) => {
                if let Some(i) = self.pick(pick) {
                    let tracked = self.windows.remove(i);
                    match tracked.kind {
                        Kind::Wayland { client, window } => self.client(client).destroy(window),
                        Kind::X11(id) => {
                            self.close_x11_menu_of(&tracked.app_id);
                            let x = self.x();
                            x.conn.destroy_window(id).unwrap();
                            x.conn.flush().unwrap();
                            self.wait_shown(&tracked.app_id, false);
                        }
                    }
                }
            }
            Step::Unmap(pick) => {
                if let Some(i) = self.pick(pick).filter(|&i| self.windows[i].mapped) {
                    self.windows[i].mapped = false;
                    match self.windows[i].kind {
                        Kind::Wayland { client, window } => self.client(client).unmap(window),
                        // Withdrawn, as ICCCM has it.
                        Kind::X11(id) => {
                            let app_id = self.windows[i].app_id.clone();
                            self.close_x11_menu_of(&app_id);
                            let x = self.x();
                            x.conn.unmap_window(id).unwrap();
                            x.conn.flush().unwrap();
                            self.wait_shown(&app_id, false);
                        }
                    }
                }
            }
            Step::Remap(pick) => {
                if let Some(i) = self.pick(pick).filter(|&i| !self.windows[i].mapped) {
                    match self.windows[i].kind {
                        Kind::Wayland { client, window } => self.client(client).remap(window),
                        Kind::X11(id) => {
                            let x = self.x();
                            x.conn.map_window(id).unwrap();
                            x.conn.flush().unwrap();
                        }
                    }
                    self.windows[i].mapped = true;
                    let app_id = self.windows[i].app_id.clone();
                    self.wait_shown(&app_id, true);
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
                let Some(i) = self.pick(pick).filter(|&i| self.windows[i].mapped) else {
                    return;
                };
                match self.windows[i].kind {
                    Kind::Wayland { client, window } => {
                        self.client(client)
                            .request(window, |toplevel| match request {
                                AppRequest::SetMaximized => toplevel.set_maximized(),
                                AppRequest::UnsetMaximized => toplevel.unset_maximized(),
                                AppRequest::SetFullscreen => toplevel.set_fullscreen(None),
                                AppRequest::UnsetFullscreen => toplevel.unset_fullscreen(),
                                AppRequest::SetMinimized => toplevel.set_minimized(),
                            });
                    }
                    // As EWMH and ICCCM have apps ask.
                    Kind::X11(id) => {
                        let x = self.x();
                        match request {
                            AppRequest::SetMaximized => x.net_wm_state(id, true, &MAXIMIZED),
                            AppRequest::UnsetMaximized => x.net_wm_state(id, false, &MAXIMIZED),
                            AppRequest::SetFullscreen => {
                                x.net_wm_state(id, true, &["_NET_WM_STATE_FULLSCREEN"]);
                            }
                            AppRequest::UnsetFullscreen => {
                                x.net_wm_state(id, false, &["_NET_WM_STATE_FULLSCREEN"]);
                            }
                            // WM_CHANGE_STATE IconicState.
                            AppRequest::SetMinimized => {
                                x.root_message(id, "WM_CHANGE_STATE", [3, 0, 0, 0, 0]);
                            }
                        }
                    }
                }
            }
            Step::Action(action) => {
                self.ipc_ok(json!({ "request": "action", "action": action }));
            }
            Step::Disconnect(client) => {
                if let Some(mut gone) = self.clients[client].take() {
                    self.menus[client] = None;
                    gone.disconnect();
                    self.windows.retain(
                        |w| !matches!(w.kind, Kind::Wayland { client: c, .. } if c == client),
                    );
                }
            }
            Step::DisconnectX11 => {
                if let Some(gone) = self.x11.take() {
                    drop(gone);
                    self.x11_menu = None;
                    self.windows.retain(|w| !matches!(w.kind, Kind::X11(_)));
                    self.pila.wait("the X11 app's windows to go", |s| {
                        !s["windows"]
                            .as_array()
                            .expect("the windows")
                            .iter()
                            .any(|w| w["x11"] == true)
                    });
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
                let Some(i) = self.pick(pick).filter(|&i| self.windows[i].mapped) else {
                    return;
                };
                let (client, window) = match self.windows[i].kind {
                    Kind::Wayland { client, window } => (client, window),
                    Kind::X11(_) => {
                        let app_id = self.windows[i].app_id.clone();
                        self.x11_popup(&app_id);
                        return;
                    }
                };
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

    /// The X11 app, which a step that tracks one of its windows has.
    fn x(&self) -> &X11 {
        self.x11.as_ref().expect("the X11 app")
    }

    /// Wait for Pila to manage the window `app_id` names (`shown`) or not.
    fn wait_shown(&mut self, app_id: &str, shown: bool) {
        let what = if shown { "be managed" } else { "go" };
        self.pila.wait(&format!("{app_id} to {what}"), |s| {
            window_in(s, app_id).is_some() == shown
        });
    }

    /// The X11 app opens a menu over its window `app_id` (an
    /// override-redirect window, as toolkits make one), closing the one it
    /// had open first.
    fn x11_popup(&mut self, app_id: &str) {
        let state = self.pila.state();
        if window_in(&state, app_id).is_none() {
            return;
        }
        let (x, y, _, _) = geometry_in(&state, app_id);
        let at = |v: i64| i16::try_from(v + 20).expect("a position X takes");
        let at = (at(x), at(y));
        self.close_x11_menu();
        let menu = self.x().menu(at, (120, 80));
        self.x11_menu = Some((menu, app_id.to_string()));
    }

    fn close_x11_menu(&mut self) {
        if let Some((menu, _)) = self.x11_menu.take() {
            let x = self.x();
            x.conn.destroy_window(menu).unwrap();
            x.conn.flush().unwrap();
        }
    }

    /// The X11 app closes its menu if it's on the window `app_id` names,
    /// as that window goes.
    fn close_x11_menu_of(&mut self, app_id: &str) {
        if self.x11_menu.as_ref().is_some_and(|(_, on)| on == app_id) {
            self.close_x11_menu();
        }
    }

    /// The X11 app closes the windows Pila asked it to (`WM_DELETE_WINDOW`).
    fn close_x11_windows_asked(&mut self) {
        let Some(x) = &self.x11 else {
            return;
        };
        // A round trip: X has sent all it had for the app.
        x.conn.get_input_focus().unwrap().reply().unwrap();
        x.pump();
        let delete = x.atom("WM_DELETE_WINDOW");
        let asked: Vec<u32> = std::mem::take(&mut *x.events.borrow_mut())
            .iter()
            .filter_map(|event| match event {
                Event::ClientMessage(m) if m.data.as_data32()[0] == delete => Some(m.window),
                _ => None,
            })
            .collect();
        for id in asked {
            let Some(i) = self
                .windows
                .iter()
                .position(|w| matches!(w.kind, Kind::X11(x) if x == id))
            else {
                continue; // Closed already.
            };
            let tracked = self.windows.remove(i);
            self.close_x11_menu_of(&tracked.app_id);
            let x = self.x();
            x.conn.destroy_window(id).unwrap();
            x.conn.flush().unwrap();
            self.wait_shown(&tracked.app_id, false);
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
                let Kind::Wayland { client, window } = self.windows[i].kind else {
                    i += 1;
                    continue;
                };
                let client = self.client(client);
                if client.with_window(window, |w| w.close_requested) {
                    client.destroy(window);
                    self.windows.remove(i);
                } else {
                    i += 1;
                }
            }
            self.close_x11_windows_asked();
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

        // Pila manages exactly the windows the clients have mapped, once each
        // (an X11 menu it shows, but doesn't manage).
        let state = self.pila.state();
        let mut managed: Vec<&str> = state["windows"]
            .as_array()
            .expect("the windows")
            .iter()
            .filter(|w| w["override_redirect"] != true)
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

        // X stacks the X11 windows as Pila does.
        if let Some(x) = &self.x11 {
            wait_x_stacking_agrees(&mut self.pila, x);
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
        steps in proptest::collection::vec(step(false), 1..=MAX_STEPS)
    ) {
        run_sequence(&steps);
    }

    /// The same, with an X11 app's windows among the Wayland apps'.
    #[test]
    fn random_window_management_with_x11_apps_keeps_the_invariants(
        steps in proptest::collection::vec(step(true), 1..=MAX_STEPS)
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
