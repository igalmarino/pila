// Based on Smithay's smallvil example (MIT).
use crate::{
    decoration,
    fill::set_restore_geometry,
    snap::{edge_target, Side, SnapTarget},
    Pila,
};
use smithay::{
    desktop::Window,
    input::pointer::{
        ButtonEvent, CursorIcon, CursorImageStatus, GrabStartData as PointerGrabStartData,
        MotionEvent, PointerGrab, PointerInnerHandle,
    },
    output::Output,
    utils::{IsAlive, Logical, Point, Rectangle},
};

pub struct MoveSurfaceGrab {
    pub start_data: PointerGrabStartData<Pila>,
    pub window: Window,
    pub initial_window_location: Point<i32, Logical>,
    /// Where the window snaps if released now (pointer at an output edge),
    /// and on which output: the pointer's, not the one most of the window
    /// is on (none, hanging below the bottom edge by its title bar).
    pub snap: Option<(SnapTarget, Output)>,
    /// The pointer moved since the grab started. The press that started a
    /// modifier or title bar drag reaches the grab after it's installed; only
    /// a press after some motion means a release was lost.
    pub moved: bool,
    /// The window is maximized, fullscreen or snapped, when the grab started
    /// or since (a binding, its app): it's restored (and starts following
    /// the pointer) only once the pointer has moved `RESTORE_DISTANCE` from
    /// where it was then (`start_data`'s location).
    pub restore_on_drag: bool,
    /// A move the client asked for on a press (Qt's title bars do): its
    /// window keeps the pointer, and gets the motion and the release, until
    /// the pointer has moved `CLIENT_MOVE_DISTANCE`; released before, it's
    /// a click (a double click on the title bar works).
    pub keeps_pointer: bool,
    /// Its title bar is kept where the pointer can grab it again
    /// (`Pila::reachable_location`): it's moved by it, not with Mod, whose
    /// next drag takes it from any part left on the screen.
    pub by_title_bar: bool,
    /// How the window was when the move started, for Escape to put it back.
    pub origin: MoveOrigin,
    /// Escape put the window back: the rest of the drag moves nothing.
    pub cancelled: bool,
}

/// What started a move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveStart {
    /// A press on the title bar, Pila's or an X11 app's own.
    TitleBar,
    /// Mod and a press anywhere in the window.
    Mod,
    /// An xdg client asked for it on a press (`MoveSurfaceGrab::keeps_pointer`).
    Client,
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
    /// The side it was snapped to (before fullscreen, if it was fullscreen),
    /// and the size and place it had before.
    pub snapped: Option<(Side, Rectangle<i32, Logical>)>,
}

impl MoveSurfaceGrab {
    /// Escape: the window where and as it was when the move started, and
    /// no snap preview. A filled or snapped window the drag restored fills
    /// or snaps again, keeping what it goes back to.
    fn put_back(&mut self, data: &mut Pila) {
        self.cancelled = true;
        self.forget_snap_target(data);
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
            if self.origin.snapped.is_some() {
                crate::snap::set_snap_under_fullscreen(window, self.origin.snapped);
            }
        } else if let Some((side, before)) = self.origin.snapped {
            // Its output, unless that's gone meanwhile: then the one it's on.
            let output = (self.origin.output.as_ref())
                .filter(|output| data.space.outputs().any(|o| o == *output))
                .cloned();
            data.snap_window_on(window, side, output.as_ref());
            crate::snap::map_snap_restore_geometry(window, |rect| *rect = before);
        } else {
            let focused = data.focused_window().as_ref() == Some(window);
            data.map_window(window.clone(), self.origin.location, focused);
            data.keep_transients_above(window);
            data.x11_window_moved(window);
        }
    }

    /// Released now, the window doesn't snap: no preview.
    fn forget_snap_target(&mut self, data: &mut Pila) {
        self.snap = None;
        if data.snap_preview.take().is_some() {
            data.queue_redraw();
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
        mut location: Point<i32, Logical>,
    ) -> Point<i32, Logical> {
        let output = self.space.output_under(pointer).next();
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
    super::pass_on_to_pointer!();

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
        let from = handle.current_location();
        // While the grab is active, no client has pointer focus
        handle.motion(data, None, event);
        if std::mem::take(&mut self.keeps_pointer) {
            // A drag: the move took the pointer, and shows its cursor.
            data.set_cursor(CursorImageStatus::Named(CursorIcon::Grabbing));
        }
        if super::window_left(&self.window, data) {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }
        // Filled or snapped since the last motion (a binding, a taskbar, its
        // app): dragged from here as one that was from the start.
        if !self.restore_on_drag && !self.cancelled && crate::snap::is_placed(&self.window) {
            self.restore_on_drag = true;
            self.start_data.location = from;
            self.forget_snap_target(data);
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
        let mut new_location = (self.initial_window_location.to_f64() + delta).to_i32_round();
        if self.by_title_bar {
            new_location = data.reachable_location(&self.window, event.location, new_location);
        }
        let focused = data.focused_window().as_ref() == Some(&self.window);
        data.map_window(self.window.clone(), new_location, focused);
        data.keep_transients_above(&self.window);
        data.x11_window_moved(&self.window);

        // At an output edge: preview where the window would snap (not one
        // that can't change size).
        let target = data
            .output_at(event.location)
            .and_then(|output| {
                let geometry = data.space.output_geometry(&output)?;
                let on_output = |pos| data.space.output_under(pos).next().is_some();
                Some((edge_target(geometry, event.location, on_output)?, output))
            })
            .filter(|_| crate::fill::resizable(&self.window));
        if target != self.snap {
            tracing::debug!(?target, location = ?event.location, "move grab: snap target changed");
            self.snap = target.clone();
            data.snap_preview = target
                .and_then(|(target, output)| data.snap_target_rect(&self.window, target, &output));
            if let Some(rect) = data.snap_preview {
                data.snap_preview_buffer
                    .update(rect.size, data.config.colors.snap_preview);
            }
            data.queue_redraw();
        }
    }

    fn button(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        tracing::debug!(button = event.button, state = ?event.state, snap = ?self.snap, "move grab: button");

        if super::start_button_done(&self.start_data, self.moved, handle, event) {
            // No more buttons are pressed, release the grab (snapping the
            // window if it was dropped at an output edge).
            // Not a window minimized, parked or closed meanwhile: dropped
            // where it isn't shown, it isn't snapped or maximized there. Nor
            // one filled or snapped meanwhile, which stays so (snapped to the
            // same side again, it would go back).
            let dragged = self.window.alive()
                && data.space.element_location(&self.window).is_some()
                && !crate::snap::is_placed(&self.window);
            if let Some((target, output)) = self.snap.take().filter(|_| dragged) {
                data.apply_snap_target(&self.window, target, &output);
            }
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn unset(&mut self, data: &mut Pila) {
        data.set_cursor(CursorImageStatus::default_named());
        if data.snap_preview.take().is_some() {
            data.queue_redraw();
        }
    }
}
