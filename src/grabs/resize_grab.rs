// Based on Smithay's smallvil example (MIT).
use crate::Pila;
use smithay::xwayland::xwm::ResizeEdge as X11ResizeEdge;
use smithay::{
    backend::input::ButtonState,
    desktop::Window,
    input::pointer::{
        AxisFrame, ButtonEvent, CursorIcon, CursorImageStatus, GestureHoldBeginEvent,
        GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
        GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent,
        GrabStartData as PointerGrabStartData, MotionEvent, PointerGrab, PointerInnerHandle,
        RelativeMotionEvent,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{IsAlive, Logical, Point, Rectangle, Serial, Size},
    wayland::{
        compositor,
        shell::xdg::{ToplevelSurface, XdgToplevelSurfaceData},
    },
};

use crate::sync::Locked;
use std::cell::RefCell;

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct ResizeEdge: u32 {
        const TOP          = 0b0001;
        const BOTTOM       = 0b0010;
        const LEFT         = 0b0100;
        const RIGHT        = 0b1000;

        const TOP_LEFT     = Self::TOP.bits() | Self::LEFT.bits();
        const BOTTOM_LEFT  = Self::BOTTOM.bits() | Self::LEFT.bits();

        const TOP_RIGHT    = Self::TOP.bits() | Self::RIGHT.bits();
        const BOTTOM_RIGHT = Self::BOTTOM.bits() | Self::RIGHT.bits();
    }
}

impl ResizeEdge {
    /// The cursor shown while resizing from this edge or corner.
    pub fn cursor_icon(self) -> CursorIcon {
        match self {
            Self::TOP => CursorIcon::NResize,
            Self::BOTTOM => CursorIcon::SResize,
            Self::LEFT => CursorIcon::WResize,
            Self::RIGHT => CursorIcon::EResize,
            Self::TOP_LEFT => CursorIcon::NwResize,
            Self::TOP_RIGHT => CursorIcon::NeResize,
            Self::BOTTOM_LEFT => CursorIcon::SwResize,
            Self::BOTTOM_RIGHT => CursorIcon::SeResize,
            _ => CursorIcon::Default,
        }
    }
}

impl From<xdg_toplevel::ResizeEdge> for ResizeEdge {
    #[inline]
    fn from(x: xdg_toplevel::ResizeEdge) -> Self {
        // Every xdg edge is a combination of these bits.
        Self::from_bits_truncate(x as u32)
    }
}

impl From<X11ResizeEdge> for ResizeEdge {
    fn from(edge: X11ResizeEdge) -> Self {
        match edge {
            X11ResizeEdge::Top => Self::TOP,
            X11ResizeEdge::Bottom => Self::BOTTOM,
            X11ResizeEdge::Left => Self::LEFT,
            X11ResizeEdge::Right => Self::RIGHT,
            X11ResizeEdge::TopLeft => Self::TOP_LEFT,
            X11ResizeEdge::TopRight => Self::TOP_RIGHT,
            X11ResizeEdge::BottomLeft => Self::BOTTOM_LEFT,
            X11ResizeEdge::BottomRight => Self::BOTTOM_RIGHT,
        }
    }
}

pub struct ResizeSurfaceGrab {
    start_data: PointerGrabStartData<Pila>,
    window: Window,

    edges: ResizeEdge,

    initial_rect: Rectangle<i32, Logical>,
    last_window_size: Size<i32, Logical>,
    /// Escape gave the window back its size: the rest of the drag resizes
    /// nothing.
    cancelled: bool,
    /// The pointer moved since the grab started (`MoveSurfaceGrab::moved`):
    /// only a press of its button after that means its release was lost.
    moved: bool,
}

impl ResizeSurfaceGrab {
    pub fn start(
        start_data: PointerGrabStartData<Pila>,
        window: Window,
        edges: ResizeEdge,
        initial_window_rect: Rectangle<i32, Logical>,
    ) -> Self {
        let initial_rect = initial_window_rect;

        // xdg windows apply the size on their next commit
        // (`finish_resize_commit` moves them for top/left edges); X11 windows
        // are configured directly.
        if let Some(toplevel) = window.toplevel() {
            ResizeSurfaceState::with(toplevel.wl_surface(), |state| {
                *state = ResizeSurfaceState::Resizing {
                    edges,
                    initial_rect,
                };
            });
        }

        Self {
            start_data,
            window,
            edges,
            initial_rect,
            last_window_size: initial_rect.size,
            cancelled: false,
            moved: false,
        }
    }
}

impl ResizeSurfaceGrab {
    /// The window being resized.
    pub fn window(&self) -> &Window {
        &self.window
    }

    /// Ask the window for `last_window_size` (an X11 one is set to it), the
    /// edge opposite the one dragged staying put.
    fn apply_size(&self, data: &mut Pila) {
        if let Some(xdg) = self.window.toplevel() {
            xdg.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
                state.size = Some(self.last_window_size);
            });
            // One configure in flight: a pointer reports up to a thousand
            // motions a second, more than an app draws. The size pending
            // when the app acks goes then (`resize_acked`).
            if !awaiting_ack(xdg) {
                xdg.send_pending_configure();
            }
        } else if let Some(x11) = self.window.x11_surface() {
            // Keep the opposite edge in place when resizing from top/left.
            let mut loc = self.initial_rect.loc;
            if self.edges.intersects(ResizeEdge::LEFT) {
                loc.x += self.initial_rect.size.w - self.last_window_size.w;
            }
            if self.edges.intersects(ResizeEdge::TOP) {
                loc.y += self.initial_rect.size.h - self.last_window_size.h;
            }
            // Placed now if X has the size already, else once the app has
            // drawn it (`configure_shown_synced`).
            let rect = Rectangle::new(loc, self.last_window_size);
            if crate::xwayland::configure_shown_synced(x11, rect) {
                data.map_window(self.window.clone(), loc, true);
                data.keep_transients_above(&self.window);
            }
        }
    }
}

impl PointerGrab<Pila> for ResizeSurfaceGrab {
    fn motion(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        _focus: Option<(crate::focus::PointerFocus, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // While the grab is active, no client has pointer focus
        handle.motion(data, None, event);

        // Minimized, moved to another workspace or closed meanwhile: the
        // resize is over (and must not map the window again).
        if !self.window.alive() || data.space.element_location(&self.window).is_none() {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }
        self.moved = true;
        // Escape: its size and place when the resize started.
        if std::mem::take(&mut data.input.cancel_drag) && !self.cancelled {
            self.cancelled = true;
            self.last_window_size = self.initial_rect.size;
            self.apply_size(data);
        }
        if self.cancelled {
            return;
        }

        let mut delta = event.location - self.start_data.location;

        let mut new_window_width = self.initial_rect.size.w;
        let mut new_window_height = self.initial_rect.size.h;

        if self.edges.intersects(ResizeEdge::LEFT | ResizeEdge::RIGHT) {
            if self.edges.intersects(ResizeEdge::LEFT) {
                delta.x = -delta.x;
            }

            new_window_width = (self.initial_rect.size.w as f64 + delta.x) as i32;
        }

        if self.edges.intersects(ResizeEdge::TOP | ResizeEdge::BOTTOM) {
            if self.edges.intersects(ResizeEdge::TOP) {
                delta.y = -delta.y;
            }

            new_window_height = (self.initial_rect.size.h as f64 + delta.y) as i32;
        }

        // Past the opposite edge the pointer would make it negative: no
        // `Size` is (`resize_size` then brings it to the window's minimum).
        self.last_window_size = crate::fill::resize_size(
            &self.window,
            (new_window_width.max(0), new_window_height.max(0)).into(),
        );
        self.apply_size(data);
    }

    fn relative_motion(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        focus: Option<(crate::focus::PointerFocus, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn button(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);

        // End the grab when the button that started it is released
        // (left for client resizes, left or right for modifier drags). A new
        // press of that button means its release got lost (nested: released
        // over the host window's own title bar), so that ends it too.
        let pressed_again = self.moved
            && event.state == ButtonState::Pressed
            && event.button == self.start_data.button;
        if pressed_again || !handle.current_pressed().contains(&self.start_data.button) {
            // No more buttons are pressed, release the grab (`unset` ends
            // the resize).
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn axis(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        details: AxisFrame,
    ) {
        handle.axis(data, details)
    }

    fn frame(&mut self, data: &mut Pila, handle: &mut PointerInnerHandle<'_, Pila>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event)
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event)
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event)
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event)
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event)
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event)
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event)
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event)
    }

    fn start_data(&self) -> &PointerGrabStartData<Pila> {
        &self.start_data
    }

    /// However the grab ends (button released, the session locked, another
    /// grab taking over), the client is told the resize is over; otherwise
    /// it would stay `Resizing`, and every later commit would be placed
    /// from this resize's start.
    fn unset(&mut self, data: &mut Pila) {
        data.set_cursor(CursorImageStatus::default_named());

        // X11 windows already have their final geometry. An xdg toplevel
        // its app unmapped meanwhile gets no configure: it must commit again
        // first, as a new window (`unmap_if_buffer_removed`), and an app
        // answering it would map itself again. Nor is it placed by this
        // resize any more once it maps again.
        let Some(toplevel) = self.window.toplevel().filter(|t| t.alive()) else {
            return;
        };
        if !toplevel.is_initial_configure_sent() {
            ResizeSurfaceState::with(toplevel.wl_surface(), |state| {
                *state = ResizeSurfaceState::Idle;
            });
            return;
        }
        let xdg = toplevel;
        xdg.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Resizing);
            state.size = Some(self.last_window_size);
        });
        let last = xdg.send_pending_configure();

        let placed_at = data.space.element_location(&self.window);
        ResizeSurfaceState::with(xdg.wl_surface(), |state| {
            *state = ResizeSurfaceState::WaitingForLastCommit {
                edges: self.edges,
                initial_rect: self.initial_rect,
                placed_at,
                last,
            };
        });
    }
}

/// State of the resize operation.
///
/// It is stored inside of WlSurface,
/// and can be accessed using [`ResizeSurfaceState::with`]
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
enum ResizeSurfaceState {
    #[default]
    Idle,
    Resizing {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
    },
    /// Resize is done, we are now waiting for last commit, to do the final move
    WaitingForLastCommit {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
        /// Where the window was as the resize ended (then where each commit
        /// since put it): placed elsewhere by then (maximized, snapped,
        /// moved by a key), its last commit is that place's, and the move
        /// is skipped.
        placed_at: Option<Point<i32, Logical>>,
        /// The configure the resize ended with: until a commit has acked it
        /// (a frame at the size before, an app animating), each commit is
        /// moved, not only the first (`None`: none was sent, the first).
        last: Option<Serial>,
    },
}

impl ResizeSurfaceState {
    fn with<F, T>(surface: &WlSurface, cb: F) -> T
    where
        F: FnOnce(&mut Self) -> T,
    {
        compositor::with_states(surface, |states| {
            let state = states.data_map.get_or_insert(RefCell::<Self>::default);

            cb(&mut state.borrow_mut())
        })
    }

    /// A commit of the window, now at `loc`: the resize's edges and start if
    /// it's to be moved for them.
    /// A commit with the window at `loc`, which acked the configure of
    /// `acked`: the edges and initial rect to move it by, if any.
    fn commit(
        &mut self,
        loc: Point<i32, Logical>,
        acked: Option<Serial>,
    ) -> Option<(ResizeEdge, Rectangle<i32, Logical>)> {
        match *self {
            Self::Resizing {
                edges,
                initial_rect,
            } => Some((edges, initial_rect)),
            Self::WaitingForLastCommit {
                edges,
                initial_rect,
                placed_at,
                last,
            } => {
                // The resize is done once the last configure is in.
                let done = match (last, acked) {
                    (Some(last), Some(acked)) => acked.is_no_older_than(&last),
                    _ => true,
                };
                if done {
                    *self = Self::Idle;
                }
                (placed_at == Some(loc)).then_some((edges, initial_rect))
            }
            Self::Idle => None,
        }
    }

    /// The window was moved to `loc` by a commit: the next one is moved
    /// from there.
    fn moved(&mut self, loc: Point<i32, Logical>) {
        if let Self::WaitingForLastCommit { placed_at, .. } = self {
            *placed_at = Some(loc);
        }
    }
}

/// Whether `xdg` has a configure it hasn't acked yet.
fn awaiting_ack(xdg: &ToplevelSurface) -> bool {
    compositor::with_states(xdg.wl_surface(), |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .is_some_and(|data| !data.locked().pending_configures().is_empty())
    })
}

impl Pila {
    /// `surface` acked a configure: during an interactive resize, the size the
    /// pointer asked for since goes out (called from `ack_configure`).
    pub fn resize_acked(&mut self, surface: &WlSurface) {
        let resizing = ResizeSurfaceState::with(surface, |state| {
            matches!(state, ResizeSurfaceState::Resizing { .. })
        });
        if !resizing {
            return;
        }
        if let Some(xdg) = self
            .window_for_surface(surface)
            .and_then(|w| w.toplevel().cloned())
        {
            if !awaiting_ack(&xdg) {
                xdg.send_pending_configure();
            }
        }
    }

    /// A commit of `surface` after a resize from the top or left edge: the
    /// window moves so that its bottom right corner stays (called from
    /// `commit`, after `handle_xdg_commit`).
    pub fn finish_resize_commit(&mut self, surface: &WlSurface) {
        // Only xdg toplevels resize through it (X11 windows are configured
        // directly).
        let Some(window) = self
            .window_for_surface(surface)
            .filter(|w| w.toplevel().is_some())
        else {
            return;
        };
        let Some(mut window_loc) = self.space.element_location(&window) else {
            return;
        };
        let geometry = window.geometry();
        let acked = window
            .toplevel()
            .and_then(|t| t.with_cached_state(|s| s.last_acked.as_ref().map(|c| c.serial)));

        let new_loc: Point<Option<i32>, Logical> = ResizeSurfaceState::with(surface, |state| {
            state
                .commit(window_loc, acked)
                .and_then(|(edges, initial_rect)| {
                    // If the window is being resized by top or left, its location must be adjusted
                    // accordingly.
                    edges.intersects(ResizeEdge::TOP_LEFT).then(|| {
                        let new_x = edges.intersects(ResizeEdge::LEFT).then_some(
                            initial_rect.loc.x + (initial_rect.size.w - geometry.size.w),
                        );

                        let new_y = edges.intersects(ResizeEdge::TOP).then_some(
                            initial_rect.loc.y + (initial_rect.size.h - geometry.size.h),
                        );

                        (new_x, new_y).into()
                    })
                })
                .unwrap_or_default()
        });

        if new_loc.x.is_none() && new_loc.y.is_none() {
            return;
        }
        if let Some(new_x) = new_loc.x {
            window_loc.x = new_x;
        }
        if let Some(new_y) = new_loc.y {
            window_loc.y = new_y;
        }
        ResizeSurfaceState::with(surface, |state| state.moved(window_loc));
        // Mapping it again raised it: its transients go back above it.
        self.map_window(window.clone(), window_loc, false);
        self.keep_transients_above(&window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_edge_and_corner_has_its_cursor_and_anything_else_the_default() {
        assert_eq!(ResizeEdge::TOP.cursor_icon(), CursorIcon::NResize);
        assert_eq!(ResizeEdge::BOTTOM_RIGHT.cursor_icon(), CursorIcon::SeResize);
        assert_eq!(ResizeEdge::TOP_LEFT.cursor_icon(), CursorIcon::NwResize);
        // An app's resize from no edge, or from two opposite ones.
        assert_eq!(ResizeEdge::empty().cursor_icon(), CursorIcon::Default);
        assert_eq!(
            (ResizeEdge::TOP | ResizeEdge::BOTTOM).cursor_icon(),
            CursorIcon::Default
        );
    }
}
