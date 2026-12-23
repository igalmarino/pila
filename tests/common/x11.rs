//! An X11 client of a test Pila's Xwayland (`X11`), and what tests check of
//! X11 windows through Pila's state: `x11_window`, and X's stacking agreeing
//! with Pila's (`wait_x_stacking_agrees`).

use std::time::{Duration, Instant};

use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            AtomEnum, ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, PropMode,
            WindowClass,
        },
        Event,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::{window_in, TestPila, Value, TIMEOUT};

/// An X11 client connected to a test pila's Xwayland.
pub struct X11 {
    pub conn: RustConnection,
    pub root: u32,
    pub events: std::cell::RefCell<Vec<Event>>,
}

/// Whether Xwayland is installed (else the test is skipped).
pub fn xwayland_installed() -> bool {
    installed("Xwayland")
}

/// Whether `program` is in `PATH` (else the test is skipped).
pub fn installed(program: &str) -> bool {
    let installed = std::process::Command::new("sh")
        .args(["-c", &format!("command -v {program}")])
        .output()
        .is_ok_and(|o| o.status.success());
    if !installed {
        eprintln!("{program} not installed: skipped");
    }
    installed
}

impl X11 {
    /// Connect to the display pila reserved, which starts Xwayland; `None`
    /// if it isn't installed.
    pub fn connect(pila: &mut TestPila) -> Option<X11> {
        if !xwayland_installed() {
            return None;
        }
        let started = Instant::now();
        while !pila.state()["xwayland"].is_number() {
            assert!(
                !pila.log().contains("X11 apps won't run"),
                "Xwayland is installed but didn't start:\n{}",
                pila.log_tail()
            );
            assert!(started.elapsed() < TIMEOUT, "Xwayland never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        let state = pila.state();
        let display = state["xwayland"].as_u64().unwrap() as u32;
        let (conn, screen) =
            pila::xauth::connect(display, &cookie(&state)).expect("connect to Xwayland");
        let root = conn.setup().roots[screen].root;
        Some(X11 {
            conn,
            root,
            events: Default::default(),
        })
    }

    pub fn atom(&self, name: &str) -> u32 {
        self.conn
            .intern_atom(false, name.as_bytes())
            .unwrap()
            .reply()
            .unwrap()
            .atom
    }

    /// A mapped window of `size` with WM_CLASS `class`, in `color` (RGB).
    pub fn window(&self, class: &str, size: (u16, u16), color: u32) -> u32 {
        self.window_in_state(class, size, color, false)
    }

    /// A window that asks to start minimized (`WM_HINTS` IconicState) if
    /// `iconic`.
    pub fn window_in_state(&self, class: &str, size: (u16, u16), color: u32, iconic: bool) -> u32 {
        let id = self.unmapped_window(class, size, color, iconic);
        self.conn.map_window(id).unwrap();
        self.conn.flush().unwrap();
        id
    }

    /// `window_in_state`, not mapped yet: for properties set before.
    pub fn unmapped_window(&self, class: &str, size: (u16, u16), color: u32, iconic: bool) -> u32 {
        let id = self.conn.generate_id().unwrap();
        self.conn
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                id,
                self.root,
                0,
                0,
                size.0,
                size.1,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().background_pixel(color).event_mask(
                    EventMask::KEY_PRESS
                        | EventMask::KEY_RELEASE
                        | EventMask::BUTTON_PRESS
                        | EventMask::FOCUS_CHANGE
                        | EventMask::STRUCTURE_NOTIFY
                        | EventMask::PROPERTY_CHANGE,
                ),
            )
            .unwrap();
        let wm_class = format!("{}\0{class}\0", class.to_lowercase());
        self.conn
            .change_property8(
                PropMode::REPLACE,
                id,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                wm_class.as_bytes(),
            )
            .unwrap();
        self.conn
            .change_property8(
                PropMode::REPLACE,
                id,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                class.as_bytes(),
            )
            .unwrap();
        self.set_pid(id);
        let protocols = self.atom("WM_PROTOCOLS");
        let delete = self.atom("WM_DELETE_WINDOW");
        self.conn
            .change_property32(PropMode::REPLACE, id, protocols, AtomEnum::ATOM, &[delete])
            .unwrap();
        if iconic {
            // flags StateHint, input, initial_state IconicState, then unused fields.
            let hints = [2, 0, 3, 0, 0, 0, 0, 0, 0];
            self.set_wm_hints(id, &hints);
        }
        id
    }

    /// Whether the window manager says it supports `name` (`_NET_SUPPORTED`).
    pub fn supports(&self, name: &str) -> bool {
        let (supported, name) = (self.atom("_NET_SUPPORTED"), self.atom(name));
        let reply = self
            .conn
            .get_property(false, self.root, supported, AtomEnum::ATOM, 0, 1024)
            .unwrap()
            .reply()
            .unwrap();
        let named = reply.value32().into_iter().flatten().any(|a| a == name);
        named
    }

    /// An override-redirect window (a menu) at (x, y), typed as toolkits
    /// type their menus (`_NET_WM_WINDOW_TYPE_POPUP_MENU`).
    pub fn menu(&self, at: (i16, i16), size: (u16, u16)) -> u32 {
        self.override_redirect(at, size, Some("_NET_WM_WINDOW_TYPE_POPUP_MENU"))
    }

    /// An override-redirect window at (x, y) of window type `kind`, or of
    /// none (a launcher like dmenu), selecting key presses.
    pub fn override_redirect(&self, at: (i16, i16), size: (u16, u16), kind: Option<&str>) -> u32 {
        self.override_redirect_of(at, size, kind, Some(std::process::id()), None)
    }

    /// `override_redirect`, whose `_NET_WM_PID` is `pid` (none if `None`)
    /// and `WM_TRANSIENT_FOR` `transient_for`, both set before it maps.
    pub fn override_redirect_of(
        &self,
        at: (i16, i16),
        size: (u16, u16),
        kind: Option<&str>,
        pid: Option<u32>,
        transient_for: Option<u32>,
    ) -> u32 {
        let id = self.unmapped_override_redirect(at, size, kind, pid, transient_for);
        self.conn.map_window(id).unwrap();
        self.conn.flush().unwrap();
        id
    }

    /// `override_redirect_of`, not mapped yet: for other properties set
    /// before.
    pub fn unmapped_override_redirect(
        &self,
        at: (i16, i16),
        size: (u16, u16),
        kind: Option<&str>,
        pid: Option<u32>,
        transient_for: Option<u32>,
    ) -> u32 {
        let id = self.conn.generate_id().unwrap();
        self.conn
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                id,
                self.root,
                at.0,
                at.1,
                size.0,
                size.1,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .background_pixel(0x00ff00)
                    .override_redirect(1)
                    .event_mask(EventMask::KEY_PRESS | EventMask::FOCUS_CHANGE),
            )
            .unwrap();
        if let Some(pid) = pid {
            self.set_pid_to(id, pid);
        }
        if let Some(parent) = transient_for {
            self.set_transient_for(id, parent);
        }
        if let Some(kind) = kind {
            let (property, kind) = (self.atom("_NET_WM_WINDOW_TYPE"), self.atom(kind));
            self.conn
                .change_property32(PropMode::REPLACE, id, property, AtomEnum::ATOM, &[kind])
                .unwrap();
        }
        id
    }

    /// `_NET_WM_PID`: this process, as toolkits set it on their windows,
    /// menus included.
    pub fn set_pid(&self, window: u32) {
        self.set_pid_to(window, std::process::id());
    }

    /// `_NET_WM_PID` of `window`: `pid`, as another program would set it.
    pub fn set_pid_to(&self, window: u32, pid: u32) {
        let property = self.atom("_NET_WM_PID");
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                property,
                AtomEnum::CARDINAL,
                &[pid],
            )
            .unwrap();
    }

    /// A client message to the root window, as EWMH requests are sent.
    pub fn root_message(&self, window: u32, kind: &str, data: [u32; 5]) {
        let event = ClientMessageEvent::new(32, window, self.atom(kind), data);
        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .unwrap();
        self.conn.flush().unwrap();
    }

    /// _NET_WM_STATE add (1) or remove (0) of `states`.
    pub fn net_wm_state(&self, window: u32, add: bool, states: &[&str]) {
        let a = states.first().map(|s| self.atom(s)).unwrap_or(0);
        let b = states.get(1).map(|s| self.atom(s)).unwrap_or(0);
        self.root_message(window, "_NET_WM_STATE", [u32::from(add), a, b, 1, 0]);
    }

    /// `_NET_WM_USER_TIME` of `window`: the X server time of the last
    /// input its app had, as toolkits set it.
    pub fn set_user_time(&self, window: u32, time: u32) {
        let property = self.atom("_NET_WM_USER_TIME");
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                property,
                AtomEnum::CARDINAL,
                &[time],
            )
            .unwrap();
    }

    /// A window that isn't mapped, which `window` names as its
    /// `_NET_WM_USER_TIME_WINDOW` (as GTK does), with `time` on it.
    pub fn set_user_time_window(&self, window: u32, time: u32) {
        let holder = self.conn.generate_id().unwrap();
        self.conn
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                holder,
                self.root,
                -1,
                -1,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new(),
            )
            .unwrap();
        self.set_user_time(holder, time);
        let property = self.atom("_NET_WM_USER_TIME_WINDOW");
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                property,
                AtomEnum::WINDOW,
                &[holder],
            )
            .unwrap();
    }

    /// `WM_TRANSIENT_FOR` of `window`: `parent`.
    pub fn set_transient_for(&self, window: u32, parent: u32) {
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_TRANSIENT_FOR,
                AtomEnum::WINDOW,
                &[parent],
            )
            .unwrap();
    }

    /// `WM_HINTS` of `window`: its nine fields (flags, input, initial state,
    /// then what Pila doesn't read).
    pub fn set_wm_hints(&self, window: u32, hints: &[u32; 9]) {
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_HINTS,
                AtomEnum::WM_HINTS,
                hints,
            )
            .unwrap();
    }

    /// The `_NET_WM_STATE` property of `window`: `states`, as an app sets
    /// it before mapping (once mapped, it asks: `net_wm_state`).
    pub fn set_net_wm_state(&self, window: u32, states: &[&str]) {
        let property = self.atom("_NET_WM_STATE");
        let states: Vec<u32> = states.iter().map(|state| self.atom(state)).collect();
        self.conn
            .change_property32(PropMode::REPLACE, window, property, AtomEnum::ATOM, &states)
            .unwrap();
    }

    /// `_NET_WM_DESKTOP` of `window`: `desktop` (from 0; `u32::MAX` for
    /// all), as an app sets it before mapping (once mapped, it asks:
    /// `root_message`).
    pub fn set_desktop(&self, window: u32, desktop: u32) {
        let property = self.atom("_NET_WM_DESKTOP");
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                property,
                AtomEnum::CARDINAL,
                &[desktop],
            )
            .unwrap();
    }

    /// `_NET_WM_WINDOW_TYPE` of `window`: `kind`.
    pub fn set_window_type(&self, window: u32, kind: &str) {
        let (property, kind) = (self.atom("_NET_WM_WINDOW_TYPE"), self.atom(kind));
        self.conn
            .change_property32(PropMode::REPLACE, window, property, AtomEnum::ATOM, &[kind])
            .unwrap();
    }

    pub fn pump(&self) {
        while let Some(event) = self.conn.poll_for_event().unwrap() {
            self.events.borrow_mut().push(event);
        }
    }

    /// Wait until an event satisfies `f`.
    #[track_caller]
    pub fn wait_event(&self, what: &str, f: impl Fn(&Event) -> bool) {
        let started = Instant::now();
        loop {
            self.pump();
            if self.events.borrow().iter().any(&f) {
                return;
            }
            assert!(
                started.elapsed() < TIMEOUT,
                "X11: timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn net_wm_state_of(&self, window: u32) -> Vec<String> {
        let atom = self.atom("_NET_WM_STATE");
        let reply = self
            .conn
            .get_property(false, window, atom, AtomEnum::ATOM, 0, 32)
            .unwrap()
            .reply()
            .unwrap();
        reply
            .value32()
            .into_iter()
            .flatten()
            .map(|a| {
                String::from_utf8_lossy(&self.conn.get_atom_name(a).unwrap().reply().unwrap().name)
                    .to_string()
            })
            .collect()
    }
}

/// The cookie in the Xauthority file Pila gives X11 apps (`XAUTHORITY`).
pub fn cookie(state: &serde_json::Value) -> Vec<u8> {
    let path = state["xauthority"].as_str().expect("an Xauthority file");
    pila::xauth::read_cookie(std::path::Path::new(path)).expect("a cookie in it")
}

pub fn x11_window<'a>(state: &'a Value, class: &str) -> Option<&'a Value> {
    window_in(state, class).filter(|w| w["x11"] == true)
}

/// Wait until X stacks the X11 windows Pila has on screen (managed ones
/// and override-redirect ones) in Pila's order: else X hands clicks, drags
/// and the window under the pointer to one Pila doesn't show there.
#[track_caller]
pub fn wait_x_stacking_agrees(pila: &mut TestPila, x: &X11) {
    // Back to front, as Pila has them, and as X does.
    let orders = |pila: &mut TestPila| {
        let state = pila.state();
        let mut windows: Vec<(u64, u32, String)> = state["windows"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|w| {
                Some((
                    w["stack"].as_u64()?,
                    w["x11_window"].as_u64()? as u32,
                    w["app_id"].as_str().unwrap().to_string(),
                ))
            })
            .collect();
        windows.sort();
        let pila_order: Vec<(u32, String)> = windows
            .into_iter()
            .map(|(_, id, name)| (id, name))
            .collect();
        // A managed window is in a frame of Smithay's: its place in X's
        // stack is its frame's.
        let top_level = |mut id: u32| loop {
            let Ok(tree) = x.conn.query_tree(id).unwrap().reply() else {
                return None;
            };
            if tree.parent == x.root {
                return Some(id);
            }
            id = tree.parent;
        };
        let root = x.conn.query_tree(x.root).unwrap().reply().unwrap().children;
        let mut x_order: Vec<(usize, (u32, String))> = pila_order
            .iter()
            .filter_map(|(id, name)| {
                let top = top_level(*id)?;
                Some((root.iter().position(|w| *w == top)?, (*id, name.clone())))
            })
            .collect();
        x_order.sort();
        let x_order: Vec<(u32, String)> = x_order.into_iter().map(|(_, w)| w).collect();
        (pila_order, x_order)
    };
    let started = Instant::now();
    loop {
        let (pila_order, x_order) = orders(pila);
        if pila_order == x_order {
            return;
        }
        assert!(
            started.elapsed() < TIMEOUT,
            "X stacks the X11 windows (back to front) as {x_order:?}, Pila as {pila_order:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
