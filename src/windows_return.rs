//! Windows go back to a monitor plugged in (or turned on) again: those its
//! going moved onto another (`Pila::fixup_windows`) are noted with where
//! they were on it (`Pila::note_windows_leaving`) and where they were put
//! (`Pila::note_windows_placed`). When an output of that name is back
//! (`Pila::refresh_output_heads`), each one still where it was put goes back
//! where it was on it, a maximized one maximized there, and its restored
//! place with it (`Pila::bring_windows_back`). One moved meanwhile stays
//! where it was moved: the user put it there.
//!
//! Windows also follow an output that moves (one plugged in to its left, a
//! scale changed on the one beside it): `Pila::follow_outputs`.

use std::{cell::RefCell, collections::HashMap};

use smithay::{
    desktop::{Space, Window},
    output::Output,
    utils::{Logical, Point, Rectangle, Size},
};
use tracing::debug;

use crate::{
    decoration,
    fill::{is_filled, map_restore_geometry, restore_geometry},
    state::Pila,
};

/// Where a window was on the output that went, and where it was put.
#[derive(Debug, Clone)]
struct Left {
    output: String,
    /// Its place and its restored place, relative to that output.
    at: Point<i32, Logical>,
    restore_at: Option<Point<i32, Logical>>,
    /// The output it was put on and its place there, once put.
    placed: Option<(String, Point<i32, Logical>)>,
}

#[derive(Debug, Default)]
struct LeftOutput(RefCell<Option<Left>>);

fn left(window: &Window) -> &LeftOutput {
    window.user_data().get_or_insert(LeftOutput::default)
}

/// An output's place in the layout, as the `Space` has it (also for one
/// just taken out of it).
fn output_rect(output: &Output) -> Option<Rectangle<i32, Logical>> {
    let mode = output.current_mode()?;
    let size = output
        .current_transform()
        .transform_size(mode.size)
        .to_f64()
        .to_logical(output.current_scale().fractional_scale())
        .to_i32_ceil();
    Some(Rectangle::new(output.current_location(), size))
}

/// Whether a rectangle is (partly) on one of the `Space`'s outputs.
pub(crate) fn on_an_output(space: &Space<Window>, rect: Rectangle<i32, Logical>) -> bool {
    space
        .outputs()
        .filter_map(|o| space.output_geometry(o))
        .any(|geo| geo.overlaps(rect))
}

/// `window` was sent to another output: it doesn't go back to the one it
/// left. One off the screen (a minimized dialog, with its window) isn't seen
/// to have moved otherwise (`bring_windows_back`).
pub(crate) fn sent_elsewhere(window: &Window) {
    left(window).0.borrow_mut().take();
}

/// Whether `window` was just noted as leaving an output and not put
/// anywhere yet: `fixup_windows` moves it, even with a sliver of it on
/// another output.
pub(crate) fn just_left(window: &Window) -> bool {
    window
        .user_data()
        .get::<LeftOutput>()
        .is_some_and(|left| left.0.borrow().as_ref().is_some_and(|n| n.placed.is_none()))
}

fn area(rect: Option<Rectangle<i32, Logical>>) -> i64 {
    rect.map_or(0, |r| i64::from(r.size.w) * i64::from(r.size.h))
}

impl Pila {
    /// `output` was taken out of the `Space`: note the windows that were
    /// mostly on it (more of it there than on any output left: a sliver
    /// elsewhere doesn't keep it where it is), which `fixup_windows` moves
    /// next, and where they were on it. One still where another output that
    /// went before left it (every monitor powered off, one after the other),
    /// or off the screen since, keeps that note: it goes back to that one.
    pub(crate) fn note_windows_leaving(&mut self, output: &Output) {
        let Some(gone) = output_rect(output) else {
            return;
        };
        // Those off the screen too (minimized, on another workspace), at the
        // place they come back to.
        let windows: Vec<Window> = self.all_windows().cloned().collect();
        for window in &windows {
            let Some((loc, geo)) = self.place_and_rect(window) else {
                continue;
            };
            let on_gone = area(geo.intersection(gone));
            let elsewhere = self
                .space
                .outputs()
                .filter_map(|o| self.space.output_geometry(o))
                .map(|o| area(geo.intersection(o)))
                .max()
                .unwrap_or(0);
            if on_gone == 0 || elsewhere >= on_gone {
                continue;
            }
            let mut note = left(window).0.borrow_mut();
            // Off the screen, it wasn't put anywhere since: this output only
            // took the place in the layout of the one it left.
            let on_space = self.space.element_location(window).is_some();
            if !on_space && note.as_ref().is_some_and(|n| n.placed.is_none()) {
                continue;
            }
            let here = Some((output.name(), loc - gone.loc));
            if let Some(note) = note.as_mut().filter(|n| n.placed == here) {
                note.placed = None;
                continue;
            }
            let restore_at = restore_geometry(window)
                .or_else(|| crate::snap::snapped_from(window))
                .map(|r| r.loc - gone.loc);
            *note = Some(Left {
                output: output.name(),
                at: loc - gone.loc,
                restore_at,
                placed: None,
            });
        }
    }

    /// After `fixup_windows`: note where each window just noted was put.
    pub(crate) fn note_windows_placed(&mut self) {
        for window in self.space.elements() {
            let mut note = left(window).0.borrow_mut();
            let Some(note) = note.as_mut().filter(|n| n.placed.is_none()) else {
                continue;
            };
            note.placed = self.place_on_output(window);
        }
    }

    /// Run `place` on `window`, keeping `Left::placed` in sync if the window
    /// was still where `fixup_windows` put it (e.g. `fullscreen_committed`
    /// shifting a fullscreen window once it commits its new size).
    pub(crate) fn note_window_adjusted(&mut self, window: &Window, place: impl FnOnce(&mut Self)) {
        let still_placed = left(window)
            .0
            .borrow()
            .as_ref()
            .and_then(|n| n.placed.as_ref())
            .is_some_and(|placed| self.place_on_output(window).as_ref() == Some(placed));
        place(self);
        if still_placed {
            if let Some(note) = left(window).0.borrow_mut().as_mut() {
                note.placed = self.place_on_output(window);
            }
        }
    }

    /// A window's place and rect: in the `Space`, or (off it) where it comes
    /// back to.
    fn place_and_rect(
        &self,
        window: &Window,
    ) -> Option<(Point<i32, Logical>, Rectangle<i32, Logical>)> {
        match self.space.element_location(window) {
            Some(loc) => Some((loc, self.space.element_geometry(window)?)),
            None => {
                let loc = crate::workspaces::space_location(window);
                Some((loc, Rectangle::new(loc, window.geometry().size)))
            }
        }
    }

    /// The output a window is mostly on and its place relative to it.
    fn place_on_output(&self, window: &Window) -> Option<(String, Point<i32, Logical>)> {
        let (loc, geo) = self.place_and_rect(window)?;
        let output = self
            .space
            .outputs()
            .filter_map(|o| {
                let area = self.space.output_geometry(o)?.intersection(geo)?;
                Some((o, area.size.w * area.size.h))
            })
            .max_by_key(|(_, area)| *area)?
            .0;
        let origin = self.space.output_geometry(output)?.loc;
        Some((output.name(), loc - origin))
    }

    /// Outputs came (or changed): windows noted as having left one of
    /// them go back, if still where they were put.
    pub(crate) fn bring_windows_back(&mut self) {
        let windows: Vec<(Window, bool)> = self.all_windows_placed();
        let mut moved = false;
        for (window, on_space) in windows {
            let Some(note) = left(&window).0.borrow().clone() else {
                continue;
            };
            let Some(home) = self
                .space
                .outputs()
                .find(|o| o.name() == note.output)
                .and_then(|o| self.space.output_geometry(o))
            else {
                continue;
            };
            left(&window).0.borrow_mut().take();
            // One off the screen since it left wasn't put anywhere (one sent
            // to another output has no note left: `sent_elsewhere`): it goes
            // back as long as nothing did since.
            let stayed = match note.placed {
                Some(_) => self.place_on_output(&window) == note.placed,
                None => !on_space,
            };
            if !stayed {
                continue;
            }
            debug!(output = note.output, "a window back on its output");
            // Where it is in the stack: windows raised meanwhile stay above.
            self.place_window(&window, home.loc + note.at, false);
            if crate::fill::fill_state(&window).1 {
                // So `refit_to_usable_area` fills this output, not the
                // fallback one it was moved onto while this one was gone.
                crate::fill::set_fullscreen_on(&window, Some(note.output.clone()));
            }
            if let Some(at) = note.restore_at {
                map_restore_geometry(&window, |rect| rect.loc = home.loc + at);
                crate::snap::map_snap_restore_geometry(&window, |rect| rect.loc = home.loc + at);
            }
            self.keep_transients_above(&window);
            self.x11_window_moved(&window);
            moved = true;
        }
        if moved {
            // Maximized, fullscreen and snapped ones fill their output again.
            self.refit_to_usable_area();
        }
    }
}

/// The name of the output (in `places`) `rect` is mostly on, if any.
fn mostly_on(
    places: &HashMap<String, Rectangle<i32, Logical>>,
    rect: Rectangle<i32, Logical>,
) -> Option<&String> {
    places
        .iter()
        .map(|(name, place)| (name, area(place.intersection(rect))))
        .filter(|(_, area)| *area > 0)
        .max_by_key(|(_, area)| *area)
        .map(|(name, _)| name)
}

/// `loc`, for a window of `size` with a title bar `bar` high above it,
/// moved the least that puts its title bar inside `area`: all of its width
/// (from the left edge if it's wider), below the top and above the bottom.
fn bar_inside(
    area: Rectangle<i32, Logical>,
    loc: Point<i32, Logical>,
    size: Size<i32, Logical>,
    bar: i32,
) -> Point<i32, Logical> {
    let right = area.loc.x + area.size.w;
    let x = if size.w >= area.size.w {
        area.loc.x
    } else {
        loc.x.clamp(area.loc.x, right - size.w)
    };
    let top = area.loc.y + bar;
    let y = loc.y.clamp(top, (area.loc.y + area.size.h).max(top));
    Point::from((x, y))
}

impl Pila {
    /// Windows follow their output: one mostly on an output that moved
    /// since windows were last fit to the outputs (`Outputs::places`) moves
    /// as much, on the `Space` or off it (another workspace, minimized),
    /// its restored place with it, and so does the pointer; a move or resize
    /// under way ends. Then each window
    /// on an output that moved or changed size gets its title bar back inside
    /// the usable area if it left it (`bar_inside`): an output that shrank.
    /// First thing in `fixup_windows` (after `start_layout_at_origin`),
    /// before it moves those left on no output.
    pub(crate) fn follow_outputs(&mut self) {
        let now: HashMap<String, Rectangle<i32, Logical>> = self
            .space
            .outputs()
            .filter_map(|o| Some((o.name(), self.space.output_geometry(o)?)))
            .collect();
        let before = std::mem::replace(&mut self.outputs.places, now.clone());
        let changed: HashMap<&String, Point<i32, Logical>> = before
            .iter()
            .filter_map(|(name, old)| {
                let new = now.get(name)?;
                (new != old).then(|| (name, new.loc - old.loc))
            })
            .collect();
        if changed.is_empty() {
            return;
        }
        // A window moved or resized goes from where it and the pointer were
        // in the layout: it ends there.
        if changed.values().any(|delta| *delta != Point::from((0, 0))) {
            self.end_move_or_resize();
        }
        let delta_for = |rect: Rectangle<i32, Logical>| {
            mostly_on(&before, rect).and_then(|name| changed.get(name).copied())
        };
        // The pointer stays on the same spot of its output.
        let pointer = self.pointer_location();
        let spot = Rectangle::new(pointer.to_i32_floor(), (1, 1).into());
        let moved = delta_for(spot).filter(|delta| *delta != Point::from((0, 0)));
        if let (Some(delta), Some(handle)) = (moved, self.seat.get_pointer()) {
            handle.set_location(pointer + delta.to_f64());
            self.pointer_focus_stale = true;
        }
        let windows: Vec<(Window, bool)> = self.all_windows_placed();
        let mut followed = Vec::new();
        for (window, on_space) in windows {
            let loc = if on_space {
                self.space.element_location(&window)
            } else {
                Some(crate::workspaces::space_location(&window))
            };
            let Some(loc) = loc else {
                continue;
            };
            let follow = |rect: &mut Rectangle<i32, Logical>| {
                if let Some(delta) = delta_for(*rect) {
                    rect.loc += delta;
                }
            };
            map_restore_geometry(&window, follow);
            crate::snap::map_snap_restore_geometry(&window, follow);
            let Some(delta) = delta_for(Rectangle::new(loc, window.geometry().size)) else {
                continue;
            };
            if delta != Point::from((0, 0)) {
                debug!(?delta, "a window following its output");
                self.place_window(&window, loc + delta, false);
                if on_space {
                    self.x11_window_moved(&window);
                }
            }
            if on_space {
                followed.push(window);
            }
        }
        // Maximized, fullscreen and snapped ones are refit next.
        for window in followed {
            if is_filled(&window)
                || crate::snap::snapped_side(&window).is_some()
                || crate::workspaces::is_override_redirect(&window)
            {
                continue;
            }
            let (Some(loc), Some(area)) = (
                self.space.element_location(&window),
                self.usable_area_for(&window),
            ) else {
                continue;
            };
            let bar = decoration::layout_offset(&window, false);
            let inside = bar_inside(area, loc, window.geometry().size, bar);
            if inside != loc {
                debug!(?loc, ?inside, "a title bar back inside its output");
                self.place_window(&window, inside, false);
                self.x11_window_moved(&window);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_bar_inside_stays() {
        let area = Rectangle::new((0, 30).into(), (1280, 770).into());
        let loc = (100, 200).into();
        assert_eq!(bar_inside(area, loc, (400, 300).into(), 30), loc);
    }

    #[test]
    fn a_title_bar_past_an_edge_comes_back_in() {
        let area = Rectangle::new((0, 30).into(), (1280, 770).into());
        // Past the right edge, then above the top (under a panel).
        assert_eq!(
            bar_inside(area, (1200, 200).into(), (400, 300).into(), 30),
            (880, 200).into()
        );
        assert_eq!(
            bar_inside(area, (100, 20).into(), (400, 300).into(), 30),
            (100, 60).into()
        );
        // Below the bottom: the bar on its last line.
        assert_eq!(
            bar_inside(area, (100, 900).into(), (400, 300).into(), 30),
            (100, 800).into()
        );
        // Wider than the area: from its left edge.
        assert_eq!(
            bar_inside(area, (300, 200).into(), (2000, 300).into(), 30),
            (0, 200).into()
        );
    }

    #[test]
    fn mostly_on_takes_the_largest_overlap() {
        let places = HashMap::from([
            (
                "A".to_string(),
                Rectangle::new((0, 0).into(), (1280, 800).into()),
            ),
            (
                "B".to_string(),
                Rectangle::new((1280, 0).into(), (1280, 800).into()),
            ),
        ]);
        let rect = Rectangle::new((1000, 100).into(), (400, 300).into());
        assert_eq!(mostly_on(&places, rect).map(String::as_str), Some("A"));
        let rect = Rectangle::new((1200, 100).into(), (400, 300).into());
        assert_eq!(mostly_on(&places, rect).map(String::as_str), Some("B"));
        let rect = Rectangle::new((3000, 100).into(), (400, 300).into());
        assert_eq!(mostly_on(&places, rect), None);
    }
}
