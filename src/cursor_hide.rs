//! The cursor hidden while typing (`[cursor] hide-when-typing`: a key a
//! window gets) or after a while without pointer input
//! (`hide-after-inactive-ms`), until the pointer is used again.
//!
//! While it's hidden, `Pila::cursor_status` is `Hidden`: whatever draws or
//! captures the cursor, and the nested host, has nothing to show, with no
//! check of its own. What clients and grabs set meanwhile waits in
//! `CursorHide::saved` (`SeatHandler::cursor_image`) and is what comes back.
//!
//! The inactivity timer doesn't pace frames: it's armed at the start and by
//! pointer input when none is (not reset by each motion), again by a reload
//! that changes the time, and when it fires it either hides the cursor, one
//! redraw, or waits for the rest of the time since the last input.

use std::time::{Duration, Instant};

use smithay::{
    input::pointer::CursorImageStatus,
    reexports::calloop::{
        timer::{TimeoutAction, Timer},
        RegistrationToken,
    },
};
use tracing::warn;

use crate::Pila;

pub struct CursorHide {
    /// The cursor clients and grabs set, while it's hidden.
    saved: Option<CursorImageStatus>,
    /// When the pointer was last used.
    last_pointer_input: Instant,
    /// The inactivity timer, while armed, and the `hide-after-inactive-ms`
    /// it was armed for.
    timer: Option<(RegistrationToken, u32)>,
}

impl Default for CursorHide {
    fn default() -> Self {
        Self {
            saved: None,
            last_pointer_input: Instant::now(),
            timer: None,
        }
    }
}

impl CursorHide {
    /// Whether the cursor is hidden; then `status`, a client's new cursor, is
    /// kept for when it shows again.
    pub fn keep_while_hidden(&mut self, status: &CursorImageStatus) -> bool {
        match &mut self.saved {
            Some(saved) => {
                *saved = status.clone();
                true
            }
            None => false,
        }
    }
}

impl Pila {
    /// A key reached a window (not a modifier alone).
    pub(crate) fn cursor_typed(&mut self) {
        if self.config.cursor.hide_when_typing {
            self.hide_cursor();
        }
    }

    /// The pointer was used (moved, clicked, scrolled, a gesture): the cursor
    /// shows again, and the inactivity timer counts from now.
    pub(crate) fn cursor_pointer_input(&mut self) {
        self.cursor_hide.last_pointer_input = Instant::now();
        if let Some(status) = self.cursor_hide.saved.take() {
            self.set_shown_cursor(status);
        }
        self.arm_cursor_hide_timer();
    }

    /// Start counting `hide-after-inactive-ms`, unless counting already for
    /// it or it's 0: at the start, on pointer input, and on a reload
    /// (`apply_config`), where a new time takes the old timer's place.
    pub fn arm_cursor_hide_timer(&mut self) {
        let after = self.config.cursor.hide_after_inactive_ms;
        match self.cursor_hide.timer {
            Some((_, armed)) if armed == after => return,
            Some((timer, _)) => {
                self.loop_handle.remove(timer);
                self.cursor_hide.timer = None;
            }
            None => {}
        }
        if after == 0 {
            return;
        }
        // A new time takes this timer's place (above): it always counts
        // `rest`.
        let rest = Duration::from_millis(after.into());
        let left = rest.saturating_sub(self.cursor_hide.last_pointer_input.elapsed());
        let inserted =
            self.loop_handle
                .insert_source(Timer::from_duration(left), move |_, _, state| {
                    let rested = state.cursor_hide.last_pointer_input.elapsed();
                    if rested < rest {
                        return TimeoutAction::ToDuration(rest - rested);
                    }
                    state.cursor_hide.timer = None;
                    state.hide_cursor();
                    TimeoutAction::Drop
                });
        match inserted {
            Ok(timer) => self.cursor_hide.timer = Some((timer, after)),
            Err(err) => warn!(?err, "can't time hiding the cursor"),
        }
    }

    fn hide_cursor(&mut self) {
        if self.cursor_hide.saved.is_some() {
            return;
        }
        let status = std::mem::replace(&mut self.cursor_status, CursorImageStatus::Hidden);
        self.cursor_hide.saved = Some(status);
        let magnified = self.shake_cursor.magnified();
        if let Some(backend) = &mut self.backend {
            backend.cursor_changed(&CursorImageStatus::Hidden, magnified);
        }
        let at = self.pointer_location();
        self.queue_redraw_pointer(at, at, crate::redraw::Content::Sure);
    }

    /// Show `status`, the cursor kept while hidden.
    fn set_shown_cursor(&mut self, status: CursorImageStatus) {
        let magnified = self.shake_cursor.magnified();
        if let Some(backend) = &mut self.backend {
            backend.cursor_changed(&status, magnified);
        }
        self.cursor_status = status;
        let at = self.pointer_location();
        self.queue_redraw_pointer(at, at, crate::redraw::Content::Sure);
    }
}
