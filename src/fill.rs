//! Maximized and fullscreen windows: their state is the toplevel's pending
//! xdg state (an X11 window's own), the geometry they leave is kept in the
//! window's user data, and they're refit when the usable area changes.

use std::cell::RefCell;

use smithay::{
    backend::renderer::element::solid::SolidColorBuffer,
    desktop::Window,
    output::Output,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel,
    utils::{Logical, Point, Rectangle, Size},
};
use tracing::debug;

use crate::{decoration, placement::centered_location, state::Pila};

impl Pila {
    /// Drop maximized/fullscreen without restoring the old geometry (the
    /// caller places the window itself, e.g. snapping it): nor the side it
    /// had before fullscreen (`snap_after_fullscreen`).
    pub fn clear_fill_state(&mut self, window: &Window) {
        self.forget_snap_under_fullscreen(window);
        set_fullscreen_on(window, None);
        write_fill_states(window, false, false, |_| {});
        if let Some(restore) = window.user_data().get::<RestoreGeometry>() {
            restore.0.borrow_mut().take();
        }
    }

    /// Fit maximized, fullscreen and snapped windows to the usable area again
    /// after it changed (a panel appeared, resized or went away, or the
    /// output was resized), and tell X11 apps the new work area.
    pub fn refit_to_usable_area(&mut self) {
        self.update_x11_workarea();
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|w| is_filled(w))
            .cloned()
            .collect();
        for window in windows {
            let (maximized, fullscreen) = fill_state(&window);
            // Where it is in the stack stays.
            self.apply_fill_state(&window, maximized, fullscreen, None, false);
        }
        self.refit_snapped();
    }

    /// An X11 window's shadow (`_GTK_FRAME_EXTENTS`) changed, as GTK drops
    /// it when maximized or tiled: a filled or snapped window fills its
    /// place again with what it now shows; another stays where it shows,
    /// and X is told where the window now starts.
    pub fn x11_frame_extents_changed(&mut self, window: &Window) {
        let (maximized, fullscreen) = fill_state(window);
        if maximized || fullscreen {
            self.apply_fill_state(window, maximized, fullscreen, None, false);
        } else if crate::snap::snapped_side(window).is_some() {
            self.refit_snapped();
        } else {
            self.x11_window_moved(window);
        }
        self.queue_redraw_window(window);
    }

    /// Set a window's maximized/fullscreen states. Entering either state from
    /// a normal window remembers its geometry; leaving both restores it.
    /// `set_fill_state` for a client's or a taskbar's request: asked for the
    /// state the window is already in, nothing happens (GTK 4 unsets
    /// fullscreen as a drag on its own title bar starts), since
    /// `set_fill_state` would place a window that isn't filled. Returns
    /// whether the state changed.
    pub fn request_fill_state(
        &mut self,
        window: &Window,
        maximized: bool,
        fullscreen: bool,
    ) -> bool {
        let maximized = maximizable(window, maximized);
        if fill_state(window) == (maximized, fullscreen) {
            return false;
        }
        self.set_fill_state(window, maximized, fullscreen);
        true
    }

    pub fn set_fill_state(&mut self, window: &Window, maximized: bool, fullscreen: bool) {
        self.set_fill_state_on(window, maximized, fullscreen, None);
    }

    /// `set_fill_state`, filling `output` instead of the output the window
    /// is on (e.g. a client asked to go fullscreen on a specific monitor).
    pub fn set_fill_state_on(
        &mut self,
        window: &Window,
        maximized: bool,
        fullscreen: bool,
        output: Option<&Output>,
    ) {
        // Maximizing one that can't change size: nothing (not a restore).
        if maximized && !maximizable(window, maximized) {
            if fill_state(window) == (false, fullscreen) {
                return;
            }
            self.apply_fill_state(window, false, fullscreen, output, true);
        } else {
            self.apply_fill_state(window, maximized, fullscreen, output, true);
        }
        // The active window gone fullscreen goes above the windows kept on
        // top of its output, and back below them as it leaves fullscreen.
        self.keep_on_top();
    }

    /// `set_fill_state_on`, raising the window only with `raise` (a refit
    /// leaves it where it is in the stack).
    fn apply_fill_state(
        &mut self,
        window: &Window,
        maximized: bool,
        fullscreen: bool,
        output: Option<&Output>,
        raise: bool,
    ) {
        let toplevel = window.toplevel();
        let x11 = window.x11_surface();
        if toplevel.is_none() && x11.is_none() {
            return;
        }
        // On another workspace or minimized it counts as mapped too, at
        // the place it comes back to.
        let mapped_loc = self.window_location(window);
        let before_rect = self.window_visual_rect(window);
        let (was_maximized, was_fullscreen) = fill_state(window);
        // On screen and changing: move to the new rect, not jump (refits
        // keep the state and don't animate).
        if (maximized, fullscreen) != (was_maximized, was_fullscreen)
            && self.space.element_location(window).is_some()
        {
            self.animate_geometry(window);
        }
        let restore = &window.user_data().get_or_insert(RestoreGeometry::default).0;

        if maximized || fullscreen {
            if let (Some(loc), false) = (mapped_loc, was_maximized || was_fullscreen) {
                // What it has drawn may still be a filled size (a quick
                // unmaximize, then fullscreen).
                *restore.borrow_mut() = Some(Rectangle::new(loc, asked_size(window)));
            }
            // A snapped window returns to where it was before snapping; one
            // going fullscreen from its side returns to its side
            // (`snap_after_fullscreen`).
            let to_fullscreen = fullscreen && !maximized && !(was_maximized || was_fullscreen);
            if maximized {
                self.forget_snap_under_fullscreen(window);
            }
            let before = if to_fullscreen {
                self.keep_snap_under_fullscreen(window)
            } else {
                self.forget_snap(window)
            };
            if let Some(before) = before {
                *restore.borrow_mut() = Some(before);
            }
            let target = match output {
                Some(output) => Some(output.clone()),
                // A refit stays on the output it fills.
                None if fullscreen && was_fullscreen => self.fullscreen_output(window),
                None => self.output_for_window(window),
            };
            let output_geo = target
                .as_ref()
                .and_then(|o| self.output_area(o, !fullscreen));
            if fullscreen {
                // Remembered: its commits at another size, before it takes
                // this one, could be mostly over another output.
                set_fullscreen_on(window, target.as_ref().map(|o| o.name()));
            } else {
                set_fullscreen_on(window, None);
            }
            let Some(output_geo) = output_geo else {
                // No output at all (unplugged, or off the bus): the state is
                // kept, and filled once one comes (`fixup_windows` refits).
                debug!("no output to fill: the state waits for one");
                write_fill_states(window, maximized, fullscreen, |_| {});
                if let Some(toplevel) = toplevel.filter(|t| t.is_initial_configure_sent()) {
                    toplevel.send_pending_configure();
                }
                return;
            };
            let output_geo = self.fill_rect(window, output_geo, fullscreen);
            write_fill_states(window, maximized, fullscreen, |state| {
                state.size = Some(output_geo.size);
            });
            if let Some(x11) = x11 {
                // X applies the new geometry directly (no configure/ack cycle).
                crate::xwayland::configure_shown(x11, output_geo);
            }
            let loc = if fullscreen && was_fullscreen {
                // A refit: one smaller than its output stays centered.
                fullscreen_location(output_geo, window.geometry().size)
            } else {
                // Placed for the size it's asked to take: centered by its
                // commit if it keeps a smaller one (`fullscreen_committed`),
                // not now, or its next commit at the output's size would
                // reach past the output for a moment (and redraw the next).
                output_geo.loc
            };
            self.place_window(window, loc, raise);
        } else {
            set_fullscreen_on(window, None);
            // The saved geometry, or (if the window started out filled, as
            // a terminal configured to open maximized) two thirds of its
            // output, centered: left where it was, at a size of its own
            // choosing, it could end up in a corner straddling two outputs.
            // One snapped before going fullscreen: its side again.
            let resnapped = self.snap_after_fullscreen(window);
            let saved = match resnapped {
                Some((_, rect)) => {
                    restore.borrow_mut().take();
                    Some(rect)
                }
                None => {
                    let saved = restore.borrow_mut().take().or_else(|| {
                        self.output_geometry_for_window(window, true).map(|area| {
                            let size = (area.size.w * 2 / 3, area.size.h * 2 / 3).into();
                            let bar = decoration::layout_offset(window, false);
                            Rectangle::new(centered_location(area, size, bar), size)
                        })
                    });
                    // At the size the app allows now, inside the area if it grew.
                    saved.map(|rect| self.within_area(window, rect))
                }
            };
            write_fill_states(window, false, false, |state| {
                if let Some((side, _)) = resnapped {
                    crate::snap::set_tiled(state, side);
                }
                state.size = saved.map(|r| r.size);
            });
            if let (Some(x11), Some(saved)) = (x11, saved) {
                crate::xwayland::configure_shown(x11, saved);
            }
            if let Some(saved) = saved {
                self.place_window(window, saved.loc, raise);
            }
        }

        if let Some(toplevel) = toplevel.filter(|t| t.is_initial_configure_sent()) {
            toplevel.send_pending_configure();
        }
        if let Some(rect) = before_rect {
            self.queue_redraw_rect(rect);
        }
        self.queue_redraw_window(window);
    }

    /// `rect` (a window's restored place) at a size within the window's
    /// limits; one that grew is moved back inside the usable area of the
    /// output it's on, where it fits.
    fn within_area(
        &self,
        window: &Window,
        rect: Rectangle<i32, Logical>,
    ) -> Rectangle<i32, Logical> {
        let size = within_limits(window, rect.size);
        if size == rect.size {
            return rect;
        }
        let mut rect = Rectangle::new(rect.loc, size);
        let Some(area) = self.output_geometry_for_window(window, true) else {
            return rect;
        };
        let bar = decoration::layout_offset(window, false);
        rect.loc = crate::placement::fit_in_area(rect.loc, size, bar, area);
        rect
    }

    /// Where `window` goes, filling `area` (its output's, the usable part
    /// unless `fullscreen`): with `gaps` around it unless fullscreen, and
    /// its title bar visible above it, inside; on an area too short for the
    /// bar, the window keeps a pixel.
    pub fn fill_rect(
        &self,
        window: &Window,
        area: Rectangle<i32, Logical>,
        fullscreen: bool,
    ) -> Rectangle<i32, Logical> {
        let mut rect = if fullscreen {
            area
        } else {
            crate::snap::gapped(area, self.config.gaps)
        };
        let bar = decoration::layout_offset(window, fullscreen);
        rect.loc.y += bar;
        rect.size.h = (rect.size.h - bar).max(1);
        rect
    }

    /// Whether `window` fills its output to the edges (fullscreen, or
    /// maximized without `gaps`): then it's drawn square and without a
    /// shadow. Maximized with room around it, it looks like a floating
    /// window, shadow included.
    pub fn fills_output(&self, window: &Window) -> bool {
        let (maximized, fullscreen) = fill_state(window);
        fullscreen || (maximized && self.config.gaps == 0)
    }
}

/// Geometry to restore when a window leaves maximized/fullscreen.
#[derive(Default)]
pub(crate) struct RestoreGeometry(pub(crate) RefCell<Option<Rectangle<i32, Logical>>>);

/// Set where a window returns to when it leaves maximized/fullscreen.
pub fn set_restore_geometry(window: &Window, rect: Rectangle<i32, Logical>) {
    let restore = window.user_data().get_or_insert(RestoreGeometry::default);
    *restore.0.borrow_mut() = Some(rect);
}

pub fn restore_geometry(window: &Window) -> Option<Rectangle<i32, Logical>> {
    window
        .user_data()
        .get::<RestoreGeometry>()
        .and_then(|r| *r.0.borrow())
}

/// Change where a filled window goes back to when it's restored, if it has
/// such a place (`restore_geometry`): it follows its output, or comes back
/// onto one.
pub fn map_restore_geometry(window: &Window, change: impl FnOnce(&mut Rectangle<i32, Logical>)) {
    if let Some(restore) = window.user_data().get::<RestoreGeometry>() {
        if let Some(rect) = restore.0.borrow_mut().as_mut() {
            change(rect);
        }
    }
}

/// Maximized or fullscreen (`fill_state`): it fills its area, so it isn't
/// moved, snapped or centered by hand.
pub fn is_filled(window: &Window) -> bool {
    let (maximized, fullscreen) = fill_state(window);
    maximized || fullscreen
}

/// Whether the window can change size: not one whose minimum size is its
/// maximum (a dialog of a fixed size, xdg's `set_min_size`/`set_max_size` or
/// X11's `WM_NORMAL_HINTS`). One that can't isn't maximized or snapped, and
/// has no maximize button or resize border; fullscreen it still goes.
pub fn resizable(window: &Window) -> bool {
    let (min, max) = size_limits(window);
    !(min == max && min.w > 0 && min.h > 0)
}

/// The window's minimum size (0 where it sets none).
pub(crate) fn min_size(window: &Window) -> Size<i32, Logical> {
    size_limits(window).0
}

/// The window's minimum and maximum size (0 where it sets none), as
/// `consistent_limits` makes them.
fn size_limits(window: &Window) -> (Size<i32, Logical>, Size<i32, Logical>) {
    if let Some(x11) = window.x11_surface() {
        return consistent_limits(
            x11.min_size().unwrap_or_default(),
            x11.max_size().unwrap_or_default(),
        );
    }
    let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) else {
        return Default::default();
    };
    smithay::wayland::compositor::with_states(&surface, |states| {
        let mut cached = states
            .cached_state
            .get::<smithay::wayland::shell::xdg::SurfaceCachedState>();
        let current = cached.current();
        consistent_limits(current.min_size, current.max_size)
    })
}

/// A minimum and maximum size (0 where there's none) that agree: a
/// maximum below the minimum (an app's mistake, or X11 hints set one at a
/// time) is raised to it, so the window is of that size on that axis, for
/// resizes (`within_limits`) and `resizable` alike.
fn consistent_limits(
    min: Size<i32, Logical>,
    max: Size<i32, Logical>,
) -> (Size<i32, Logical>, Size<i32, Logical>) {
    let min = Size::from((min.w.max(0), min.h.max(0)));
    let raise = |max: i32, min: i32| if max > 0 { max.max(min) } else { 0 };
    (min, (raise(max.w, min.w), raise(max.h, min.h)).into())
}

/// `size` within the window's minimum and maximum, as they are now (they
/// may have changed while it was maximized), no smaller than Pila's title
/// bar needs (`decoration::min_size`, unless the window's maximum is), and
/// at least a pixel: what every resize asks for (restoring from a fill, the
/// pointer's and the keyboard's).
pub fn within_limits(window: &Window, size: Size<i32, Logical>) -> Size<i32, Logical> {
    let (min, max) = size_limits(window);
    let bar = crate::decoration::min_size(window);
    let fit = |v: i32, min: i32, bar: i32, max: i32| {
        let v = v.max(bar);
        let v = if max > 0 { v.min(max) } else { v };
        v.max(min).max(1)
    };
    (
        fit(size.w, min.w, bar.w, max.w),
        fit(size.h, min.h, bar.h, max.h),
    )
        .into()
}

/// The size a resize with the pointer or the keyboard gives `window` for
/// `size`: `within_limits`, and for an X11 window with resize increments
/// (`WM_NORMAL_HINTS`: a terminal's cells) a whole number of them past its
/// base size, rounded down (`on_increments`). Filling and snapping keep
/// the size they give (snapping, at least `min_size`).
pub fn resize_size(window: &Window, size: Size<i32, Logical>) -> Size<i32, Logical> {
    let size = within_limits(window, size);
    let Some(x11) = window.x11_surface() else {
        return size;
    };
    let Some(increment) = x11.size_hints().and_then(|hints| hints.size_increment) else {
        return size;
    };
    // Its base, else its minimum (ICCCM), else none.
    let base = x11.base_size().unwrap_or_default();
    within_limits(window, on_increments(size, base, increment.into()))
}

/// `size` down to `base` plus a whole number of `increment`s, on each axis
/// whose increment is above a pixel and which is past its base.
fn on_increments(
    size: Size<i32, Logical>,
    base: Size<i32, Logical>,
    increment: Size<i32, Logical>,
) -> Size<i32, Logical> {
    let step = |v: i32, base: i32, increment: i32| {
        if increment > 1 && v > base {
            base + (v - base) / increment * increment
        } else {
            v
        }
    };
    (
        step(size.w, base.w, increment.w),
        step(size.h, base.h, increment.h),
    )
        .into()
}

/// `maximized` as it can be for `window`: false for one that can't change
/// size (`resizable`), unless it's maximized already.
fn maximizable(window: &Window, maximized: bool) -> bool {
    maximized && (fill_state(window).0 || resizable(window))
}

/// (maximized, fullscreen) as last requested by the compositor.
pub fn fill_state(window: &Window) -> (bool, bool) {
    if let Some(x11) = window.x11_surface() {
        return (x11.is_maximized(), x11.is_fullscreen());
    }
    window.toplevel().map_or((false, false), |toplevel| {
        toplevel.with_pending_state(|state| {
            (
                state.states.contains(xdg_toplevel::State::Maximized),
                state.states.contains(xdg_toplevel::State::Fullscreen),
            )
        })
    })
}

/// The size `window` was last asked for, which it may not have drawn yet:
/// an xdg toplevel's pending size, an X11 window's last configure (without
/// its frame), else what it shows.
pub fn asked_size(window: &Window) -> Size<i32, Logical> {
    let pending = window
        .toplevel()
        .and_then(|t| t.with_pending_state(|s| s.size));
    let configured = || {
        window
            .x11_surface()
            .map(|x11| (x11.last_configure() - x11.frame_extents()).size)
    };
    pending
        .or_else(configured)
        .filter(|size| size.w > 0 && size.h > 0)
        .unwrap_or_else(|| window.geometry().size)
}

/// Tell `window`'s app it's `maximized` and `fullscreen` or not: the
/// pending xdg states, with what `edit` changes along (a size, tiled
/// edges), or X11's `_NET_WM_STATE`. Sending the configure is the caller's.
fn write_fill_states(
    window: &Window,
    maximized: bool,
    fullscreen: bool,
    edit: impl FnOnce(&mut smithay::wayland::shell::xdg::ToplevelState),
) {
    if let Some(toplevel) = window.toplevel() {
        toplevel.with_pending_state(|state| {
            set_state(&mut state.states, xdg_toplevel::State::Maximized, maximized);
            set_state(
                &mut state.states,
                xdg_toplevel::State::Fullscreen,
                fullscreen,
            );
            edit(state);
        });
    }
    if let Some(x11) = window.x11_surface() {
        let _ = x11.set_maximized(maximized);
        let _ = x11.set_fullscreen(fullscreen);
    }
}

fn set_state(
    states: &mut smithay::wayland::shell::xdg::ToplevelStateSet,
    state: xdg_toplevel::State,
    on: bool,
) {
    if on {
        states.set(state);
    } else {
        states.unset(state);
    }
}

/// The buffer of the black behind a fullscreen window (`Pila::fullscreen_black`).
#[derive(Default)]
struct FullscreenBlack(RefCell<SolidColorBuffer>);

/// The output a fullscreen window was put on, by name (`Pila::fullscreen_output`).
#[derive(Default)]
struct FullscreenOn(RefCell<Option<String>>);

pub(crate) fn set_fullscreen_on(window: &Window, output: Option<String>) {
    if output.is_some() || window.user_data().get::<FullscreenOn>().is_some() {
        let on = window.user_data().get_or_insert(FullscreenOn::default);
        *on.0.borrow_mut() = output;
    }
}

/// Where a fullscreen window of `size` goes on an output of `area`: its
/// corner when it fills it (or draws bigger), else centered, as xdg-shell
/// asks of a surface smaller than the output (a game of a fixed size);
/// black fills the rest (`Pila::fullscreen_backdrop`).
pub(crate) fn fullscreen_location(
    area: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
) -> Point<i32, Logical> {
    if size.is_empty() {
        return area.loc;
    }
    let x = ((area.size.w - size.w) / 2).max(0);
    let y = ((area.size.h - size.h) / 2).max(0);
    area.loc + Point::from((x, y))
}

impl Pila {
    /// A fullscreen window committed a size: centered on its output if it's
    /// smaller (`fullscreen_location`), back in the corner once it fills it.
    pub(crate) fn fullscreen_committed(&mut self, window: &Window) {
        if !fill_state(window).1 {
            return;
        }
        let Some(loc) = self.space.element_location(window) else {
            return;
        };
        let Some(area) = self.fullscreen_area(window) else {
            return;
        };
        let wanted = fullscreen_location(area, window.geometry().size);
        if wanted != loc {
            self.note_window_adjusted(window, |state| {
                state.place_window(window, wanted, false);
            });
        }
    }

    /// The black to draw behind a fullscreen window smaller than its output
    /// (`fullscreen_backdrop`), in a buffer of its own (element ids must be
    /// unique in a frame).
    pub(crate) fn fullscreen_black(
        &self,
        window: &Window,
    ) -> Option<(SolidColorBuffer, Rectangle<i32, Logical>)> {
        let rect = self.fullscreen_backdrop(window)?;
        let black = window.user_data().get_or_insert(FullscreenBlack::default);
        let mut buffer = black.0.borrow_mut();
        buffer.update(rect.size, [0.0, 0.0, 0.0, 1.0]);
        Some((buffer.clone(), rect))
    }

    /// The black behind a fullscreen window smaller than its output: the
    /// output's rect, or `None` when the window covers it.
    pub(crate) fn fullscreen_backdrop(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        if !fill_state(window).1 {
            return None;
        }
        let geo = self.space.element_geometry(window)?;
        let area = self.fullscreen_area(window)?;
        (!geo.contains_rect(area)).then_some(area)
    }

    /// The output a fullscreen window fills: the one it was put on, while
    /// that's there, not the one its size now overlaps most (a frame at its
    /// old size, drawn before it takes the new one, can be mostly over
    /// another output).
    pub(crate) fn fullscreen_area(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        self.space.output_geometry(&self.fullscreen_output(window)?)
    }

    /// The output a fullscreen window fills (`fullscreen_area`; the windows
    /// kept on top it goes above, `kept_on_top`).
    pub(crate) fn fullscreen_output(&self, window: &Window) -> Option<Output> {
        self.fullscreen_on(window)
            .or_else(|| self.output_for_window(window))
    }

    /// The output `window` was made fullscreen on (`FullscreenOn`), if it's
    /// still there.
    pub(crate) fn fullscreen_on(&self, window: &Window) -> Option<Output> {
        let name = window
            .user_data()
            .get::<FullscreenOn>()
            .and_then(|on| on.0.borrow().clone())?;
        self.space.outputs().find(|o| o.name() == name).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::{consistent_limits, on_increments};
    use smithay::utils::{Logical, Size};

    fn size(w: i32, h: i32) -> Size<i32, Logical> {
        (w, h).into()
    }

    #[test]
    fn resizes_go_by_whole_increments_from_the_base() {
        let (base, increment) = (size(5, 2), size(15, 18));
        assert_eq!(
            on_increments(size(305, 200), base, increment),
            size(305, 200)
        );
        assert_eq!(
            on_increments(size(345, 240), base, increment),
            size(335, 236)
        );
        assert_eq!(
            on_increments(size(319, 219), base, increment),
            size(305, 218)
        );
        // At or below the base, or no increment: as it is.
        assert_eq!(on_increments(size(4, 2), base, increment), size(4, 2));
        assert_eq!(
            on_increments(size(345, 240), base, size(1, 0)),
            size(345, 240)
        );
    }

    #[test]
    fn a_maximum_below_the_minimum_is_raised_to_it() {
        // Both axes inverted: a fixed size, the minimum.
        assert_eq!(
            consistent_limits(size(400, 300), size(200, 100)),
            (size(400, 300), size(400, 300))
        );
        // One axis: only that one is fixed; no maximum stays none.
        assert_eq!(
            consistent_limits(size(400, 100), size(200, 0)),
            (size(400, 100), size(400, 0))
        );
        // Limits that agree are kept.
        assert_eq!(
            consistent_limits(size(100, 50), size(800, 600)),
            (size(100, 50), size(800, 600))
        );
        assert_eq!(
            consistent_limits(size(0, 0), size(0, 0)),
            (size(0, 0), size(0, 0))
        );
    }
}
