//! ext-session-lock: screen lockers such as swaylock.
//!
//! While locked, only lock surfaces are drawn (on black) and only they get
//! input: `surface_under` returns the lock surface of the output under the
//! pointer, keyboard focus stays on a lock surface, popup and move/resize
//! grabs are refused, and keybindings don't run, except the actions that get
//! past nothing (`Action::runs_while_locked`), spawns with
//! `allow-when-locked`, and Quit in debug builds, so a nested session can
//! always be escaped. If the locker dies, the session
//! stays locked (one that withdraws its lock before it's confirmed unlocks
//! it: `lock_destroyed`); another locker may then take over the lock, and a spawn
//! binding of the program that held it may start one (`restarts_dead_locker`).
//!
//! Locking is confirmed to the client (`SessionLocker::lock`) only after a
//! locked frame has been rendered (`Pila::confirm_lock`, from the backend).
//!
//! Smithay calls `SessionLockHandler::unlock` only for the `unlock_and_destroy`
//! of the lock that was confirmed (`SessionLocker::lock`, which Pila calls only
//! for the lock it keeps); any other is a protocol error.

use smithay::{
    desktop::utils::under_from_surface_tree,
    desktop::WindowSurfaceType,
    input::pointer::{CursorImageStatus, MotionEvent},
    output::Output,
    reexports::{
        wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1,
        wayland_server::{
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
            Client, Resource,
        },
    },
    utils::{Logical, Point, Serial, SERIAL_COUNTER},
    wayland::session_lock::{
        LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker,
    },
};
use tracing::{debug, info, warn};

use crate::Pila;

#[derive(Default)]
pub enum LockState {
    #[default]
    Unlocked,
    /// Lock requested; confirmed once a locked frame has been rendered.
    Locking(SessionLocker),
    Locked,
}

/// Its default (no lock, no surfaces) while unlocked: `unlock` resets it.
#[derive(Default)]
pub struct SessionLock {
    pub state: LockState,
    /// The lock object of the client holding the lock.
    lock: Option<ExtSessionLockV1>,
    /// One per output, from the client holding the lock.
    surfaces: Vec<(Output, LockSurface)>,
    /// A refusal was logged during this lock (`refused_while_locked`).
    refusal_logged: bool,
    /// The client holding the lock, whose program (`ClientState::executable`,
    /// read when it locked) a binding may start again once it's dead.
    holder: Option<Client>,
}

impl Pila {
    pub fn is_locked(&self) -> bool {
        !matches!(self.session_lock.state, LockState::Unlocked)
    }

    /// Whether `action` starts again the program whose lock is left with no
    /// client (a locker that crashed): a spawn binding whose command runs that
    /// program (`missing_program::programs`), by its executable's name
    /// (`playerctl pause; swaylock -f` for swaylock). Only
    /// this one runs then, besides `allow-when-locked`; with the locker
    /// alive, it's refused as any other (a second lock would be anyway).
    pub fn restarts_dead_locker(&self, action: &crate::config::Action) -> bool {
        let crate::config::Action::Spawn(command) = action else {
            return false;
        };
        let alive = self
            .session_lock
            .lock
            .as_ref()
            .is_some_and(|l| l.is_alive());
        if !matches!(self.session_lock.state, LockState::Locked) || alive {
            return false;
        }
        let Some(executable) = self
            .session_lock
            .holder
            .as_ref()
            .and_then(|c| c.get_data::<crate::clients::ClientState>())
            .and_then(|s| s.executable.get().cloned().flatten())
        else {
            return false;
        };
        let program = crate::permissions::program_name(&executable);
        crate::missing_program::programs(command)
            .iter()
            .any(|run| std::path::Path::new(run).file_name() == Some(program.as_ref()))
    }

    /// Locking, but not confirmed yet: the next frame must be drawn in full.
    pub fn lock_pending(&self) -> bool {
        matches!(self.session_lock.state, LockState::Locking(_))
    }

    /// Whether `surface` belongs to a lock surface (it, or a subsurface).
    pub fn is_lock_surface(&self, surface: &WlSurface) -> bool {
        let root = crate::redraw::root_surface(surface);
        self.session_lock
            .surfaces
            .iter()
            .any(|(_, lock)| *lock.wl_surface() == root)
    }

    /// The session lock's guarantee (`focus.rs`): whether `what` (keyboard
    /// or pointer focus, an event to it) must not reach `surface` (`None`:
    /// no surface, an X11 window without one), because the session is locked
    /// and it isn't a lock surface. Logs the attempt once per lock, and panics
    /// in debug builds to show the path that tried: every such path is a bug,
    /// a check missing above (each path refuses what it shouldn't do while
    /// locked on its own too).
    pub fn refused_while_locked(&mut self, surface: Option<&WlSurface>, what: &str) -> bool {
        if !self.is_locked() || surface.is_some_and(|s| self.is_lock_surface(s)) {
            return false;
        }
        // Gone with its client (a subsurface of a locker that died, still
        // the pointer's until the next motion or, held by a button, its
        // release): nothing reaches it, and it's no app's.
        if surface.is_some_and(|s| !s.is_alive()) {
            return true;
        }
        self.log_refusal(what);
        debug_assert!(
            false,
            "{what} refused while locked: something tried to give it to a client \
             other than the locker's (see the backtrace)"
        );
        true
    }

    /// Log a refusal (`refused_while_locked`) with its backtrace, the first
    /// of the lock only: a path that tries on every event would fill the log.
    fn log_refusal(&mut self, what: &str) {
        if std::mem::replace(&mut self.session_lock.refusal_logged, true) {
            return;
        }
        warn!(
            what,
            backtrace = %std::backtrace::Backtrace::force_capture(),
            "{what} refused while locked"
        );
    }

    /// The lock surface for `output`, if the locker made one.
    pub fn lock_surface(&self, output: &Output) -> Option<&LockSurface> {
        self.session_lock
            .surfaces
            .iter()
            .find(|(o, s)| o == output && s.alive())
            .map(|(_, s)| s)
    }

    /// The output `surface` is a lock surface for, even while it's being
    /// destroyed (`Pila::surface_outputs`).
    pub fn lock_surface_output(&self, surface: &WlSurface) -> Option<Output> {
        self.session_lock
            .surfaces
            .iter()
            .find(|(_, lock)| *lock.wl_surface() == *surface)
            .map(|(output, _)| output.clone())
    }

    /// While locked: the (sub)surface of the lock surface under `pos`, with
    /// its origin.
    pub fn lock_surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let output = self.space.output_under(pos).next()?;
        let output_loc = self.space.output_geometry(output)?.loc;
        let surface = self.lock_surface(output)?;
        under_from_surface_tree(
            surface.wl_surface(),
            pos,
            output_loc,
            WindowSurfaceType::ALL,
        )
        .map(|(surface, origin)| (surface, origin.to_f64()))
    }

    /// While locked, keyboard focus goes to the lock surface of the
    /// pointer's output (or any lock surface), never to anything else.
    pub fn focus_lock_surface(&mut self, serial: Serial) {
        let pointer = self.pointer_location();
        let surface = self
            .output_at(pointer)
            .and_then(|output| self.lock_surface(&output).cloned())
            .or_else(|| {
                self.session_lock
                    .surfaces
                    .iter()
                    .find(|(_, s)| s.alive())
                    .map(|(_, s)| s.clone())
            })
            .map(|s| s.wl_surface().clone());
        if self.keyboard_focus() != surface {
            self.set_keyboard_focus(surface.map(Into::into), serial);
        }
    }

    /// Called by the backend after it rendered a locked frame on every output.
    pub fn confirm_lock(&mut self) {
        if let LockState::Locking(_) = self.session_lock.state {
            if let LockState::Locking(locker) =
                std::mem::replace(&mut self.session_lock.state, LockState::Locked)
            {
                locker.lock();
                info!("session locked");
            }
        }
    }

    /// A pending lock with nothing shown anywhere (no output at all, or
    /// every one off): confirmed now, as no frame will come to confirm it,
    /// and a locker waiting for it would leave the session unlocked when an
    /// output comes back. Called when the lock comes and when an output goes
    /// or turns off.
    pub fn confirm_lock_if_nothing_shown(&mut self) {
        if self.lock_pending() && self.space.outputs().all(|o| self.output_off(o)) {
            debug!("nothing shown anywhere: the lock confirmed at once");
            self.confirm_lock();
        }
    }

    /// Back to the session as it was: its windows shown, the keyboard on one.
    fn end_lock(&mut self) {
        self.session_lock = SessionLock::default();
        self.queue_redraw();
        self.focus_recent_window();
        self.refresh_pointer_focus();
    }

    /// Forget the lock surface of an output that went away. The session stays
    /// locked; the remaining outputs keep theirs.
    pub fn drop_lock_surface(&mut self, output: &Output) {
        // A button held on it: the click's grab would keep sending the
        // pointer there, no longer one of the lock's. Ended while it still
        // is (ending it sends one last motion where it was).
        let dropped: Vec<WlSurface> = self
            .session_lock
            .surfaces
            .iter()
            .filter(|(o, _)| o == output)
            .map(|(_, lock)| lock.wl_surface().clone())
            .collect();
        if let Some(pointer) = self.seat.get_pointer().filter(|p| p.is_grabbed()) {
            let on_it = pointer.current_focus().is_some_and(|focus| {
                focus
                    .surface()
                    .is_some_and(|s| dropped.contains(&crate::redraw::root_surface(s)))
            });
            if on_it {
                let time = smithay::backend::input::InputTime::now();
                pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
            }
        }
        self.session_lock.surfaces.retain(|(o, _)| o != output);
        if self.is_locked() {
            self.focus_lock_surface(SERIAL_COUNTER.next_serial());
        }
    }

    /// Size each lock surface to its output. Call when outputs change.
    pub fn configure_lock_surfaces(&self) {
        for (output, surface) in &self.session_lock.surfaces {
            let Some(geo) = self.space.output_geometry(output) else {
                continue;
            };
            surface.with_pending_state(|state| {
                state.size = Some((geo.size.w as u32, geo.size.h as u32).into());
            });
            surface.send_configure();
        }
    }

    /// Called on every commit: once a lock surface first shows content,
    /// move the pointer onto it (it had no input region before).
    pub fn handle_lock_commit(&mut self, surface: &WlSurface) {
        let is_lock_surface = self
            .session_lock
            .surfaces
            .iter()
            .any(|(_, s)| s.wl_surface() == surface);
        // There are lock surfaces only while locked (`SessionLock`).
        if !is_lock_surface {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let under = self
            .surface_under(pointer.current_location())
            .map(|(s, _)| s.into());
        if pointer.current_focus() != under {
            self.refresh_pointer_focus();
        }
    }

    /// Re-pick the pointer's focus at its current position, e.g. after the
    /// session (un)locked and what's under it changed.
    pub(crate) fn refresh_pointer_focus(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        // A confined pointer whose surface shrank away from it (a game left
        // fullscreen) goes back into it rather than leaving it, which would
        // let the constraint go (`pull_into_constraint`).
        let current = pointer.current_location();
        let location = self.pull_into_constraint(current).unwrap_or(current);
        let under = self.surface_under(location);
        pointer.motion(
            self,
            under.map(|(s, at)| (s.into(), at)),
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: smithay::backend::input::InputTime::now(),
            },
        );
        pointer.frame(self);
    }
}

impl SessionLockHandler for Pila {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.protocols.session_lock
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        // Nothing is shared without the user's say, and nothing is asked
        // while locked: the requests waiting go first, or cancelling the
        // picker shown would show the next one (the session isn't locked
        // yet), unseen but taking the keys typed on the lock screen.
        for ask in self.screencast.waiting.drain(..) {
            ask.cancel();
        }
        self.cancel_share_picker();
        self.cancel_color_pick();
        self.cancel_app_shortcuts();
        self.cancel_capture_permissions();
        self.cancel_quit_dialog();
        self.close_window_menu();
        self.hide_shortcuts();
        self.close_overview();
        // A Mod+Tab in progress ends as if Mod were let go, its switcher
        // with it.
        self.end_switch();
        let held = self
            .session_lock
            .lock
            .as_ref()
            .is_some_and(|l| l.is_alive());
        if self.is_locked() && held {
            // Already locked by a live client: dropping `confirmation` tells
            // the new one it failed (`finished`).
            warn!("refusing a second session lock");
            return;
        }

        // Drop menus, drags and moves first: ending a grab sends the pointer's
        // focus a motion, which must not come once the session is locked.
        self.dismiss_popup_grab();
        if let Some(pointer) = self.seat.get_pointer() {
            let time = smithay::backend::input::InputTime::now();
            pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
        }

        let already_locked = matches!(self.session_lock.state, LockState::Locked);
        self.session_lock.lock = Some(confirmation.ext_session_lock().clone());
        self.session_lock.holder = confirmation.ext_session_lock().client();
        if let Some(holder) = self.session_lock.holder.clone() {
            // Its program, for `restarts_dead_locker`.
            self.read_client_executable(&holder);
        }
        self.session_lock.surfaces.clear();
        self.session_lock.state = if already_locked {
            // A new locker taking over from one that died: nothing but black
            // is on screen already.
            info!("session lock taken over by a new client");
            confirmation.lock();
            LockState::Locked
        } else {
            info!("locking session");
            LockState::Locking(confirmation)
        };

        // The keyboard and the pointer go to the lock surfaces (or nothing).
        self.focus_lock_surface(SERIAL_COUNTER.next_serial());
        self.set_cursor(CursorImageStatus::default_named());
        self.refresh_pointer_focus();
        // Every output goes black until its lock surface shows.
        self.queue_redraw();
        self.confirm_lock_if_nothing_shown();
    }

    fn unlock(&mut self) {
        info!("session unlocked");
        self.end_lock();
    }

    /// The locker withdrew its lock before it was confirmed (one that died
    /// instead leaves the session locked). Smithay doesn't call this for a
    /// lock that was refused.
    fn lock_destroyed(&mut self, lock: &ExtSessionLockV1) {
        let pending = match &self.session_lock.state {
            LockState::Locking(locker) => Some(locker.ext_session_lock()),
            LockState::Unlocked | LockState::Locked => None,
        };
        if pending == Some(lock) {
            info!("lock withdrawn before it was confirmed: session unlocked");
            self.end_lock();
        }
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        // Only the lock in force may cover the screen (Smithay already skips
        // locks that were refused; several may be in flight). There is one
        // only while locked (`SessionLock`).
        let ours = self.session_lock.lock.as_ref() == Some(surface.ext_session_lock());
        if !ours {
            warn!("ignoring a lock surface of a lock that isn't in force");
            return;
        }
        let Some(output) = self.live_output(&output) else {
            return;
        };
        crate::scale::send_scale_to_tree(surface.wl_surface(), &output);
        if let Some(geo) = self.space.output_geometry(&output) {
            // Smithay sends the initial configure after this returns.
            surface.with_pending_state(|state| {
                state.size = Some((geo.size.w as u32, geo.size.h as u32).into());
            });
        }
        self.session_lock.surfaces.retain(|(o, _)| o != &output);
        self.session_lock.surfaces.push((output, surface));
        self.focus_lock_surface(SERIAL_COUNTER.next_serial());
        self.refresh_pointer_focus();
    }
}
