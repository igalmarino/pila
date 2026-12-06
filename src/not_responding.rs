//! Apps that stopped answering: Pila pings a window's app (xdg_wm_base's
//! ping, X11's `_NET_WM_PING`) when the window is asked to close and when it
//! gets the focus. Without an answer within `ANSWER_WITHIN` the window is
//! marked not responding: its title bar says so (`title`), and so do
//! `pila msg windows` and the state; the window menu's Force close
//! (`force_close.rs`) ends it. An answer, however late, clears the mark.
//! Pila never ends an app on its own.
//!
//! A Wayland app has one ping at a time for all its windows (Smithay's
//! `ShellClient`): a window that asks while one is out waits for the same
//! answer, which clears every window of the app. An X11 window that doesn't
//! take `_NET_WM_PING` isn't asked.

use std::{cell::RefCell, time::Duration};

use smithay::{
    desktop::Window,
    reexports::calloop::timer::{TimeoutAction, Timer},
    utils::{IsAlive, SERIAL_COUNTER},
    wayland::shell::{xdg::ShellClient, PingError},
    xwayland::xwm::PingError as X11PingError,
};
use tracing::info;

use crate::Pila;

/// How long an app has to answer a ping.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// A window's ping: the one it waits for an answer to, and whether it's
/// marked not responding.
#[derive(Default)]
struct PingState {
    waiting: Option<u64>,
    not_responding: bool,
}

#[derive(Default)]
struct Ping(RefCell<PingState>);

fn ping_state(window: &Window) -> &Ping {
    window.user_data().get_or_insert(Ping::default)
}

/// Whether `window` is marked not responding.
pub fn is_not_responding(window: &Window) -> bool {
    window
        .user_data()
        .get::<Ping>()
        .is_some_and(|ping| ping.0.borrow().not_responding)
}

/// The title Pila shows for `window` (its title bar): with a mark while
/// it's not responding.
pub fn title(window: &Window, title: String) -> String {
    if is_not_responding(window) && !title.is_empty() {
        crate::i18n::tr_with("{title} (not responding)", &[("title", &title)])
    } else if is_not_responding(window) {
        crate::i18n::tr("Not responding").to_string()
    } else {
        title
    }
}

impl Pila {
    /// Ask `window`'s app whether it's still there; without an answer
    /// within `ANSWER_WITHIN`, it's marked not responding.
    pub fn ping_window(&mut self, window: &Window) {
        if ping_state(window).0.borrow().waiting.is_some() {
            return;
        }
        let sent = if let Some(toplevel) = window.toplevel() {
            match toplevel.client().send_ping(SERIAL_COUNTER.next_serial()) {
                // Another window of the app asked: the same answer clears it.
                Ok(()) | Err(PingError::PingAlreadyPending(_)) => true,
                Err(_) => false,
            }
        } else if let Some(x11) = window.x11_surface() {
            // Unique and never 0 (`CurrentTime`): X11 apps answer with it.
            self.input.next_x11_ping = self.input.next_x11_ping.wrapping_add(1).max(1);
            match x11.send_ping(self.input.next_x11_ping) {
                Ok(()) | Err(X11PingError::PingAlreadyPending(_)) => true,
                // One that doesn't take `_NET_WM_PING` isn't asked.
                Err(_) => false,
            }
        } else {
            false
        };
        if !sent {
            return;
        }
        self.input.next_ping = self.input.next_ping.wrapping_add(1);
        let id = self.input.next_ping;
        ping_state(window).0.borrow_mut().waiting = Some(id);
        let pinged = window.clone();
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(ANSWER_WITHIN),
            move |_, _, state| {
                let window = &pinged;
                let late = {
                    let mut ping = ping_state(window).0.borrow_mut();
                    let late = ping.waiting == Some(id) && !ping.not_responding;
                    if late {
                        ping.not_responding = true;
                    }
                    late
                };
                if late && window.alive() {
                    info!(
                        app_id = crate::foreign_toplevel::app_id(window),
                        "not responding"
                    );
                    state.queue_redraw_window(window);
                }
                TimeoutAction::Drop
            },
        );
        if inserted.is_err() {
            ping_state(window).0.borrow_mut().waiting = None;
        }
    }

    /// A Wayland app answered: every window of it is responding.
    pub fn shell_client_answered(&mut self, client: &ShellClient) {
        let windows: Vec<Window> = self
            .all_windows()
            .filter(|w| w.toplevel().is_some_and(|t| t.client() == *client))
            .cloned()
            .collect();
        for window in windows {
            self.window_answered(&window);
        }
    }

    /// `window`'s app answered: it's responding.
    pub fn window_answered(&mut self, window: &Window) {
        let was = {
            let mut ping = ping_state(window).0.borrow_mut();
            ping.waiting = None;
            std::mem::take(&mut ping.not_responding)
        };
        if was {
            info!(
                app_id = crate::foreign_toplevel::app_id(window),
                "responding again"
            );
            self.queue_redraw_window(window);
        }
    }
}
