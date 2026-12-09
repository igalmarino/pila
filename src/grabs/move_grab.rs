// Based on Smithay's smallvil example (MIT).
use crate::{
    decoration,
    fill::set_restore_geometry,
    snap::{edge_target, Side, SnapTarget},
    Pila,
};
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
    output::Output,
    utils::{IsAlive, Logical, Point, Rectangle},
};

pub struct MoveSurfaceGrab {
    pub start_data: PointerGrabStartData<Pila>,
    pub window: Window,
    pub initial_window_location: Point<i32, Logical>,
    /// Where the window snaps if released now (pointer at an output edge).
    pub snap: Option<SnapTarget>,
    /// The pointer moved since the grab started. The press that started a
    /// modifier or title bar drag reaches the grab after it's installed; only
    /// a press after some motion means a release was lost.
    pub moved: bool,
    /// The window is maximized, fullscreen or snapped: it's restored (and
    /// starts following the pointer) only once the pointer has moved
    /// `RESTORE_DISTANCE` from where the grab started.
    pub restore_on_drag: bool,
    /// A move the client asked for on a press (Qt's title bars do): its
    /// window keeps the pointer, and gets the motion and the release, until
    /// the pointer has moved `CLIENT_MOVE_DISTANCE`; released before, it's
    /// a click (a double click on the title bar works).
    pub keeps_pointer: bool,
    /// How the window was when the move started, for Escape to put it back.
    pub origin: MoveOrigin,
    /// Escape put the window back: the rest of the drag moves nothing.
    pub cancelled: bool,
}

/// Where a moved window was, and whether it filled its output or was
/// snapped, when the move started (`MoveSurfaceGrab::origin`).
pub struct MoveOrigin {
    pub location: Point<i32, Logical>,
    pub fill: (bool, bool),
    /// The output it filled, which it fills again: the drag may have taken
    /// it to another.
    pub output: Option<Output>,
    /// The size and place a maximize goes back to.
    pub restore: Option<Rectangle<i32, Logical>>,
    /// The side it was snapped to, and the size and place it had before.
    pub snapped: Option<(Side, Rectangle<i32, Logical>)>,
}

impl MoveSurfaceGrab {
    /// Escape: the window where and as it was when the move started, and
    /// no snap preview. A filled or snapped window the drag restored fills
    /// or snaps again, keeping what it goes back to.
    fn put_back(&mut self, data: &mut Pila) {
        self.cancelled = true;
        self.snap = None;
        if data.snap_preview.take().is_some() {
            data.queue_redraw();
        }
        // Still waiting for the pointer to move far enough: nothing changed.
        if self.restore_on_drag {
            return;
        }
        let window = &self.window;
        let (maximized, fullscreen) = self.origin.fill;
        if maximized || fullscreen {
            // Its output, unless that's gone meanwhile: then the one it's on.
            let output = (self.origin.output.as_ref())
                .filter(|output| data.space.outputs().any(|o| o == *output))
                .cloned();
            data.set_fill_state_on(window, maximized, fullscreen, output.as_ref());
            if let Some(restore) = self.origin.restore {
                set_restore_geometry(window, restore);
            }
        } else if let Some((side, before)) = self.origin.snapped {
            // Where it was before, as snapping remembers where it is.
            data.map_window(window.clone(), before.loc, true);
            data.snap_window(window, side);
        } else {
            data.map_window(window.clone(), self.origin.location, true);
            data.keep_transients_above(window);
            data.x11_window_moved(window);
        }
    }
}

impl Pila {
    /// `location` for `window` moved with the pointer at `pointer`, its
    /// title bar kept where the pointer can grab it again: not above the
    /// usable area of the output the pointer is on (under a top bar's
    /// exclusive zone, or past the output's top).
    pub(crate) fn reachable_location(
        &self,
        window: &Window,
        pointer: Point<f64, Logical>,
        location: Point<i32, Logical>,
    ) -> Point<i32, Logical> {
        let output = self.space.output_under(pointer).next().cloned();
        self.reachable_on(window, output.as_ref(), location)
    }

    /// `location` for `window`, its title bar (or top) kept below the top
    /// of `output`'s usable area (`reachable_location`, and a move from the
    /// keyboard: `Pila::move_window_by`).
    pub(crate) fn reachable_on(
        &self,
        window: &Window,
        output: Option<&Output>,
        mut location: Point<i32, Logical>,
    ) -> Point<i32, Logical> {
        let usable_top = output
            .and_then(|output| self.output_area(output, true))
            .map(|area| area.loc.y);
        if let Some(top) = usable_top {
            // The bar it's laid out with (none if a rule hides it).
            let bar = decoration::layout_offset(window, false);
            location.y = location.y.max(top + bar);
        }
        location
    }
}

/// How far the pointer moves before a drag restores a filled or snapped
/// window, in logical pixels: less is a click.
const RESTORE_DISTANCE: f64 = 8.0;

/// How far the pointer moves before a move a client asked for on its press
/// takes the pointer from it (`MoveSurfaceGrab::keeps_pointer`).
const CLIENT_MOVE_DISTANCE: f64 = 1.0;

impl PointerGrab<Pila> for MoveSurfaceGrab {
    fn motion(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        focus: Option<(crate::focus::PointerFocus, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        if self.keeps_pointer {
            let delta = event.location - self.start_data.location;
            if delta.x.hypot(delta.y) < CLIENT_MOVE_DISTANCE {
                handle.motion(data, focus, event);
                return;
            }
        }
        // While the grab is active, no client has pointer focus
        handle.motion(data, None, event);
        if std::mem::take(&mut self.keeps_pointer) {
            // A drag: the move took the pointer, and shows its cursor.
            data.set_cursor(CursorImageStatus::Named(CursorIcon::Grabbing));
        }
        // Minimized, moved to another workspace or closed meanwhile: the
        // move is over (and must not map the window again).
        if !self.window.alive() || data.space.element_location(&self.window).is_none() {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }
        if std::mem::take(&mut data.input.cancel_drag) && !self.cancelled {
            self.put_back(data);
        }
        if self.cancelled {
            return;
        }
        self.moved = true;

        if self.restore_on_drag {
            let delta = event.location - self.start_data.location;
            if delta.x.hypot(delta.y) < RESTORE_DISTANCE {
                return;
            }
            self.restore_on_drag = false;
            data.restore_for_drag(&self.window, self.start_data.location, event.location);
            let Some(location) = data.space.element_location(&self.window) else {
                handle.unset_grab(self, data, event.serial, event.time, true);
                return;
            };
            // The drag goes on from here.
            self.initial_window_location = location;
            self.start_data.location = event.location;
        }

        let delta = event.location - self.start_data.location;
        let new_location = data.reachable_location(
            &self.window,
            event.location,
            (self.initial_window_location.to_f64() + delta).to_i32_round(),
        );
        data.map_window(self.window.clone(), new_location, true);
        data.keep_transients_above(&self.window);
        data.x11_window_moved(&self.window);

        // At an output edge: preview where the window would snap (not one
        // that can't change size).
        let target = data
            .output_geometry_at(event.location)
            .and_then(|output| edge_target(output, event.location))
            .filter(|_| crate::fill::resizable(&self.window));
        if target != self.snap {
            tracing::debug!(?target, location = ?event.location, "move grab: snap target changed");
            self.snap = target;
            data.snap_preview = target.and_then(|t| data.snap_target_rect(&self.window, t));
            if let Some(rect) = data.snap_preview {
                data.snap_preview_buffer
                    .update(rect.size, data.config.colors.snap_preview);
            }
            data.queue_redraw();
        }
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
        tracing::debug!(button = event.button, state = ?event.state, snap = ?self.snap, "move grab: button");

        // End the grab when the button that started it is released
        // (left for client moves, left or right for modifier drags). A new
        // press of that button means its release got lost (nested: released
        // over the host window's own title bar), so that ends it too.
        let pressed_again = self.moved
            && event.state == ButtonState::Pressed
            && event.button == self.start_data.button;
        if pressed_again || !handle.current_pressed().contains(&self.start_data.button) {
            // No more buttons are pressed, release the grab (snapping the
            // window if it was dropped at an output edge).
            // Not a window minimized, parked or closed meanwhile: dropped
            // where it isn't shown, it isn't snapped or maximized there.
            let shown = self.window.alive() && data.space.element_location(&self.window).is_some();
            if let Some(target) = self.snap.take().filter(|_| shown) {
                data.apply_snap_target(&self.window, target);
            }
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

    fn unset(&mut self, data: &mut Pila) {
        data.set_cursor(CursorImageStatus::default_named());
        if data.snap_preview.take().is_some() {
            data.queue_redraw();
        }
    }
}
