//! Hidden windows are suspended: a Wayland window shown on no output
//! (covered by opaque windows, minimized, on another workspace) for
//! `SUSPEND_AFTER` gets xdg_toplevel's `suspended` state, which tells its app
//! it may stop drawing, animating and decoding video (browsers, GTK 4); shown
//! again, it's told at once. A window a capture shows, or any while the
//! switcher or the overview (which preview them) is open, isn't hidden.
//!
//! Shown means drawn: some surface of the window has a primary output from
//! the last frames (`frame::update_primary_outputs`); off the `Space` a
//! surface keeps the one it had, so a window there is hidden whatever it
//! says. Checked after the frames of an iteration (a change that hides or
//! shows a window redraws), and by a timer for the first window due.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

use smithay::{
    desktop::{utils::surface_primary_scanout_output, Window},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            RegistrationToken,
        },
        wayland_protocols::xdg::shell::server::xdg_toplevel,
    },
};

use crate::Pila;

/// How long a window is hidden before it's suspended: switching back and
/// forth between windows or workspaces doesn't make apps stop and start.
pub const SUSPEND_AFTER: Duration = Duration::from_secs(3);

/// The xdg_toplevel version that has `suspended`.
const SUSPENDED_SINCE: u32 = 6;

/// Since when a window has been hidden.
#[derive(Default)]
struct HiddenSince(Cell<Option<Instant>>);

/// The timer that wakes the loop when the first hidden window is due.
#[derive(Default)]
pub struct SuspendTimer(Option<(RegistrationToken, Instant)>);

/// Whether some surface of `window` was drawn on an output in the last
/// frames.
fn drawn(window: &Window) -> bool {
    let mut drawn = false;
    window.with_surfaces(|surface, data| {
        drawn |= surface_primary_scanout_output(surface, data).is_some();
    });
    drawn
}

/// Whether `window` is told it's suspended (its pending state).
pub fn is_suspended(window: &Window) -> bool {
    window.toplevel().is_some_and(|toplevel| {
        toplevel.with_pending_state(|state| state.states.contains(xdg_toplevel::State::Suspended))
    })
}

impl Pila {
    /// Suspend the windows hidden for `SUSPEND_AFTER`, and tell those shown
    /// again; wake for the next one due.
    pub(crate) fn update_suspensions(&mut self) {
        let now = Instant::now();
        let previewed = self.overview_open() || self.switcher_view.shown();
        let windows: Vec<(Window, bool)> = self.all_windows_placed();
        let mut next: Option<Instant> = None;
        for (window, on_space) in windows {
            let Some(toplevel) = window.toplevel() else {
                continue;
            };
            if toplevel.version() < SUSPENDED_SINCE {
                continue;
            }
            let shown = previewed || (on_space && drawn(&window)) || self.window_captured(&window);
            let since = window.user_data().get_or_insert(HiddenSince::default);
            let suspend = if shown {
                since.0.set(None);
                false
            } else {
                let hidden = since.0.get().unwrap_or(now);
                since.0.set(Some(hidden));
                let due = hidden + SUSPEND_AFTER;
                if due > now {
                    next = Some(next.map_or(due, |next| next.min(due)));
                }
                due <= now
            };
            let changed = toplevel.with_pending_state(|state| {
                if suspend {
                    state.states.set(xdg_toplevel::State::Suspended)
                } else {
                    state.states.unset(xdg_toplevel::State::Suspended)
                }
            });
            if changed && toplevel.is_initial_configure_sent() {
                toplevel.send_pending_configure();
            }
        }
        if let Some(due) = next {
            self.wake_for_suspensions(due);
        }
    }

    /// Run `update_suspensions` at `due`, unless a timer already will by
    /// then.
    fn wake_for_suspensions(&mut self, due: Instant) {
        if let Some((token, at)) = self.suspend_timer.0 {
            if at <= due {
                return;
            }
            self.loop_handle.remove(token);
        }
        let timer = Timer::from_deadline(due);
        let inserted = self.loop_handle.insert_source(timer, |_, _, state| {
            state.suspend_timer.0 = None;
            state.update_suspensions();
            TimeoutAction::Drop
        });
        self.suspend_timer.0 = inserted.ok().map(|token| (token, due));
    }
}
