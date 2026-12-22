//! The pointer's focus follows what's under it when that changes and the
//! pointer doesn't move: a window opened, closed, raised, moved, grown or
//! shrunk, a title bar come or gone, a layer surface shown, hidden or moved,
//! a panel of Pila's over it come or gone.
//! Each of those marks it stale (`Pila::pointer_focus_stale`), and once the
//! event loop's iteration is over (`Pila::after_frames`) the apps are told
//! with an enter and a leave if what's on top under the pointer is no longer
//! what it entered: the next click and scroll go where they're seen to go.
//! Changes that aren't the `Space`'s or a commit's (locking, the overview,
//! a menu's grab ending) re-pick it themselves (`refresh_pointer_focus`).

use std::cell::Cell;

use smithay::{
    desktop::Window,
    utils::{Logical, Rectangle},
    wayland::seat::WaylandFocus,
};

use crate::Pila;

/// What a window committed that decides where it takes the pointer.
#[derive(Clone, Copy, PartialEq)]
struct Shape {
    /// Whether it has a buffer: an X11 window may draw its first after
    /// it's mapped.
    drawn: bool,
    /// Its surfaces' extent.
    extent: Rectangle<i32, Logical>,
    /// Whether it has Pila's title bar.
    title_bar: bool,
}

/// A window's last `Shape`.
#[derive(Default)]
struct DrawnShape(Cell<Option<Shape>>);

/// Whether `window` was asked for a size it hasn't drawn yet. Placed where
/// it goes at that size (maximized, fullscreen, refit), it isn't there yet
/// for the pointer: at its old size it may leave a pointer it will cover
/// again, and a scroll meanwhile would reach nothing. Its commit at the new
/// size marks the focus stale instead (`Pila::window_shape_committed`).
pub(crate) fn resizing(window: &Window) -> bool {
    window.toplevel().is_some_and(|toplevel| {
        let asked = toplevel.with_pending_state(|state| state.size);
        let drawn = toplevel.with_committed_state(|state| state.and_then(|state| state.size));
        asked.is_some_and(|size| size.w > 0 && size.h > 0) && asked != drawn
    })
}

impl Pila {
    /// A window's commit: drawn for the first time, grown, shrunk, or its
    /// title bar come or gone, it may now be under a pointer that doesn't
    /// move, or no longer.
    pub(crate) fn window_shape_committed(&mut self, window: &Window) {
        let shape = Shape {
            drawn: window
                .wl_surface()
                .is_some_and(|surface| crate::state::has_buffer(&surface)),
            extent: window.bbox(),
            title_bar: crate::decoration::has_title_bar(window),
        };
        let drawn = window.user_data().get_or_insert(DrawnShape::default);
        if drawn.0.replace(Some(shape)) != Some(shape) {
            self.pointer_focus_stale = true;
        }
    }

    /// A panel of Pila's (a modal one, the cheatsheet, the switcher) came
    /// over the pointer or went, however it did: what's under it is another.
    /// Every iteration, from `after_frames`.
    pub(crate) fn panel_over_pointer_changed(&mut self) {
        let over = self.panel_covers(self.pointer_location());
        if std::mem::replace(&mut self.panel_over_pointer, over) != over {
            self.pointer_focus_stale = true;
        }
    }

    /// Once something under the pointer may have changed
    /// (`Pila::pointer_focus_stale`): if the pointer, which may not have
    /// moved, has entered something other than what's on top under it now,
    /// re-pick its focus. A grab picks the focus itself: checked again once
    /// it's over.
    pub(crate) fn refresh_stale_pointer_focus(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if pointer.is_grabbed() {
            return;
        }
        self.pointer_focus_stale = false;
        let under = self
            .surface_under(pointer.current_location())
            .map(|(s, _)| s.into());
        if pointer.current_focus() != under {
            self.refresh_pointer_focus();
            // Left by a window for Pila's own: the cursor is Pila's to set
            // (the color picker's crosshair).
            self.update_decoration_cursor(pointer.current_location());
        }
    }
}
