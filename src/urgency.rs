//! Urgency: a window asking for the user's attention without taking the
//! focus, until it gets it.
//!
//! A window turns urgent when its client activates it (xdg-activation) with a
//! token that carries no serial: no user input asked for it, so it's a "look
//! at me" (a chat message, a finished download), the convention niri follows
//! too (wayland-protocols issue 150). An X11 window turns urgent when its
//! `WM_HINTS` urgency hint is set, and stops when it's unset
//! (`Pila::x11_urgency_hint`: hints rewritten with it still unset leave
//! urgency from elsewhere alone). A window that has the keyboard focus is
//! never urgent: focusing one clears it (`SeatHandler::focus_changed`).
//!
//! It shows in an unfocused window's title bar (`[colors] bar-urgent`), as
//! ext-workspace's `urgent` state on the workspaces holding urgent windows
//! (`ext_workspace.rs`, which panels show), and in `pila msg windows`.

use std::cell::Cell;

use smithay::desktop::Window;

use crate::Pila;

/// The mark in a window's user data.
#[derive(Default)]
struct Urgent(Cell<bool>);

/// An X11 window's `WM_HINTS` urgency hint as last read, so that only its
/// changes act (`Pila::x11_urgency_hint`).
#[derive(Default)]
struct UrgencyHint(Cell<bool>);

/// Marks a token made without a serial: it can only make its window urgent.
pub struct UrgentOnlyToken;

pub fn is_urgent(window: &Window) -> bool {
    window
        .user_data()
        .get::<Urgent>()
        .is_some_and(|urgent| urgent.0.get())
}

impl Pila {
    /// Mark `window` urgent or not; the focused window never is. An X11
    /// window's `_NET_WM_STATE_DEMANDS_ATTENTION` follows (written only when
    /// it changes), so the focus clears it in X too.
    pub fn set_urgent(&mut self, window: &Window, urgent: bool) {
        let urgent = urgent && self.focused_window().as_ref() != Some(window);
        if let Some(x11) = window.x11_surface() {
            let _ = x11.set_demands_attention(urgent);
        }
        let mark = window.user_data().get_or_insert(Urgent::default);
        if mark.0.replace(urgent) != urgent {
            tracing::debug!(
                app_id = crate::foreign_toplevel::app_id(window),
                urgent,
                "urgency"
            );
            self.refresh_workspaces();
            self.queue_redraw_window(window);
        }
    }

    /// An X11 window's `WM_HINTS` read, with the urgency hint `hint`: the
    /// hint turning on makes the window urgent, turning off clears it. The
    /// same hint again (its app rewrote the hints for another field) leaves
    /// urgency from elsewhere (opened behind the focused window, an
    /// activation refused, `_NET_WM_STATE_DEMANDS_ATTENTION`) as it is.
    pub(crate) fn x11_urgency_hint(&mut self, window: &Window, hint: bool) {
        let mark = window.user_data().get_or_insert(UrgencyHint::default);
        if mark.0.replace(hint) != hint {
            self.set_urgent(window, hint);
        }
    }

    /// The windows on any workspace that are urgent.
    pub fn urgent_windows(&self) -> impl Iterator<Item = &Window> {
        self.space
            .elements()
            .chain(self.off_space_windows())
            .filter(|window| is_urgent(window))
    }
}
