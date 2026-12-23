//! Focus-stealing prevention for X11 windows. X has no activation tokens:
//! what tells whether a new window comes from the input you're giving is
//! the time of its app's last input (`_NET_WM_USER_TIME`, set by GTK, Qt,
//! Wine and others from X's own event times, on the window or on the one
//! its `_NET_WM_USER_TIME_WINDOW` names), against the focused window's.
//!
//! - A window that opens with a time of 0 (its app asks not to be focused),
//!   or older than the focused X11 window's last input (a popup that took
//!   long to come, while you went on typing elsewhere), opens just below
//!   the focused window, urgent, without the keyboard (`OnMap::Behind`). A
//!   window that sets no time at all (xterm) is focused as any other, and so
//!   is a dialog of the focused window's family, whatever its time (but 0).
//!   A Wayland window focused has no X time to compare with: only 0 counts.
//! - A utility window or a toolbar (a palette) opens on top, unfocused
//!   (`OnMap::Unfocused`), and so does a window that never takes the
//!   keyboard (`xwayland::takes_no_input`: a dock, a desktop, a
//!   notification, a managed popup, xclock).
//! - `_NET_ACTIVE_WINDOW` with a time older than the focused X11 window's
//!   last input only marks the window urgent (`Pila::x11_input_since`).
//!
//! The times are read from an X client of Pila's own (`UserTimes`),
//! connected when Xwayland is ready. Those reads wait on X, as Smithay's
//! window manager does for a window's other properties while it handles the
//! map request this comes from; they happen only on a map or an activation.

use smithay::{desktop::Window, xwayland::xwm::WmWindowType, xwayland::X11Surface};
use tracing::{debug, warn};
use x11rb::{
    connection::Connection,
    protocol::xproto::{Atom, AtomEnum, ConnectionExt as _},
    rust_connection::RustConnection,
};

use crate::{focus::KeyboardFocus, state::Pila};

/// Pila's own connection to X, to read the user times of windows.
pub struct UserTimes {
    conn: RustConnection,
    user_time: Atom,
    user_time_window: Atom,
}

impl UserTimes {
    /// Connect to `display` with `cookie`. Waits on X: called when Xwayland
    /// is ready, as Smithay's window manager starts.
    pub fn connect(display: u32, cookie: &[u8]) -> Result<Self, String> {
        let error = |err: &dyn std::fmt::Display| err.to_string();
        let (conn, _) = crate::xauth::connect(display, cookie)?;
        let atom = |name: &str| -> Result<Atom, String> {
            Ok(conn
                .intern_atom(false, name.as_bytes())
                .map_err(|e| error(&e))?
                .reply()
                .map_err(|e| error(&e))?
                .atom)
        };
        let user_time = atom("_NET_WM_USER_TIME")?;
        let user_time_window = atom("_NET_WM_USER_TIME_WINDOW")?;
        Ok(Self {
            conn,
            user_time,
            user_time_window,
        })
    }

    /// The `_NET_WM_USER_TIME` of `window`, read on the window its
    /// `_NET_WM_USER_TIME_WINDOW` names if it names one; `None` if it sets
    /// none (which isn't 0: an app that never says).
    ///
    /// The reads block the event loop until X answers (a busy X server
    /// answers a client at a time, a slice each): both of `window`'s are
    /// asked for before waiting for the first, one wait for the two.
    pub fn of(&self, window: u32) -> Option<u32> {
        let holder = self.ask(window, self.user_time_window, AtomEnum::WINDOW);
        let own = self.ask(window, self.user_time, AtomEnum::CARDINAL);
        let holder = Self::answer(window, holder).filter(|holder| *holder != 0);
        let own = Self::answer(window, own);
        holder
            .and_then(|holder| {
                let asked = self.ask(holder, self.user_time, AtomEnum::CARDINAL);
                Self::answer(holder, asked)
            })
            .or(own)
    }

    /// Whether the same X client made both windows: it takes their ids from
    /// a range of its own.
    fn same_client(&self, a: u32, b: u32) -> bool {
        let client = !self.conn.setup().resource_id_mask;
        a & client == b & client
    }

    /// Ask X for the first 32-bit value of `property` on `window`.
    fn ask(
        &self,
        window: u32,
        property: Atom,
        kind: AtomEnum,
    ) -> Result<
        x11rb::cookie::Cookie<'_, RustConnection, x11rb::protocol::xproto::GetPropertyReply>,
        String,
    > {
        self.conn
            .get_property(false, window, property, kind, 0, 1)
            .map_err(|err| err.to_string())
    }

    /// The value `ask` asked for, if it's set (an error, a window gone,
    /// counts as unset).
    fn answer(
        window: u32,
        asked: Result<
            x11rb::cookie::Cookie<'_, RustConnection, x11rb::protocol::xproto::GetPropertyReply>,
            String,
        >,
    ) -> Option<u32> {
        let reply = asked.and_then(|cookie| cookie.reply().map_err(|err| err.to_string()));
        match reply {
            Ok(reply) => reply.value32().and_then(|mut values| values.next()),
            Err(err) => {
                debug!(%err, window, "can't read an X11 window's user time");
                None
            }
        }
    }
}

/// Whether X time `time` comes before `than`. X's times are milliseconds
/// that wrap around (every 49.7 days): one is older if it's less than half
/// the range behind.
pub fn older(time: u32, than: u32) -> bool {
    (time.wrapping_sub(than) as i32) < 0
}

/// How a new X11 window takes the focus as it opens (`x11_focus_on_map`).
pub enum OnMap {
    /// Focused, as any window.
    Focused,
    /// On top, unfocused (a utility window, a toolbar, a window that takes
    /// no input).
    Unfocused,
    /// Just below the focused window (given), urgent, unfocused.
    Behind(Window),
}

impl Pila {
    /// Xwayland is ready: connect the client that reads user times. Without
    /// it, X11 windows are focused as they open, as Wayland ones are.
    pub(crate) fn connect_x11_user_times(&mut self) {
        let Some(reservation) = &self.xwayland.reservation else {
            return;
        };
        let display = reservation.display.display_number();
        match UserTimes::connect(display, &reservation.authority.cookie()) {
            Ok(times) => self.xwayland.user_times = Some(times),
            Err(err) => {
                warn!(%err, "can't read X11 user times: X11 windows take the focus as they open")
            }
        }
    }

    /// Whether the X11 app (X client) that made `surface` has the keyboard
    /// in a window Pila manages: X gives it the keys, its grabs included.
    pub(crate) fn x11_app_focused(&self, surface: &X11Surface) -> bool {
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        let (Some(KeyboardFocus::X11(focused)), Some(times)) = (focus, &self.xwayland.user_times)
        else {
            return false;
        };
        !focused.is_override_redirect()
            && times.same_client(focused.window_id(), surface.window_id())
    }

    /// How the X11 window `window` (of `surface`) about to be placed takes
    /// the focus (see the module's documentation).
    pub(crate) fn x11_focus_on_map(&self, window: &Window, surface: &X11Surface) -> OnMap {
        // A window that takes no input (a managed popup, xclock, a dock)
        // opens on top without the focus: focusing it would only raise
        // its family over the focused window and make it the active one.
        if crate::xwayland::takes_no_input(window)
            || matches!(
                surface.window_type(),
                Some(WmWindowType::Utility | WmWindowType::Toolbar)
            )
        {
            return OnMap::Unfocused;
        }
        let Some(focused) = self.focused_window() else {
            return OnMap::Focused;
        };
        let Some(time) = self
            .xwayland
            .user_times
            .as_ref()
            .and_then(|times| times.of(surface.window_id()))
        else {
            return OnMap::Focused;
        };
        // A dialog of the focused window's (or of its family's) is its
        // app's own answer to what you do there.
        let dialog_of_focused = self
            .transient_parent(window)
            .is_some_and(|parent| self.transient_family(&focused).contains(&parent));
        if time == 0 || (!dialog_of_focused && self.x11_input_since(time)) {
            debug!(
                class = surface.class(),
                time, "X11 window opens behind the focused one"
            );
            OnMap::Behind(focused)
        } else {
            OnMap::Focused
        }
    }

    /// Whether the focused window is an X11 one whose app had input after X
    /// time `time` (its `_NET_WM_USER_TIME` is newer).
    pub(crate) fn x11_input_since(&self, time: u32) -> bool {
        let Some(times) = &self.xwayland.user_times else {
            return false;
        };
        self.focused_window()
            .and_then(|focused| focused.x11_surface().map(X11Surface::window_id))
            .and_then(|focused| times.of(focused))
            .is_some_and(|last| older(time, last))
    }

    /// A window that opened `OnMap::Behind` `focused`: below it (and its
    /// family), urgent.
    pub(crate) fn open_behind(&mut self, window: &Window, focused: &Window) {
        let on_space = |w: &Window| self.space.elements().any(|m| m == w);
        if on_space(window) && on_space(focused) {
            let family = self.transient_family(focused);
            self.raise_in_order(&family);
            self.keep_on_top();
        }
        self.set_urgent(window, true);
    }
}

#[cfg(test)]
mod tests {
    use super::older;

    #[test]
    fn x_times_compare_across_the_wrap() {
        assert!(older(1000, 5000));
        assert!(!older(5000, 1000));
        assert!(!older(5000, 5000));
        // Just past the wrap is newer than just before it.
        assert!(older(u32::MAX - 10, 10));
        assert!(!older(10, u32::MAX - 10));
    }
}
