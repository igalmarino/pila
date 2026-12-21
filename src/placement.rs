//! Where windows go: a new window's first place (rules, session, the
//! pointer's output, cascading), and moving a window, mapped or not.

use smithay::{
    desktop::Window,
    output::Output,
    utils::{Logical, Point, Rectangle, Size},
};

use tracing::debug;

use crate::{
    decoration,
    fill::{fill_state, set_restore_geometry},
    state::Pila,
};

/// Offset applied to each new window that would land exactly on top of another.
pub(crate) const CASCADE_STEP: i32 = 32;

impl Pila {
    /// Put a window at `loc`: in the `Space` if it's there, else where it
    /// comes back to when shown again. Nothing for an unmapped window.
    pub(crate) fn place_window(&mut self, window: &Window, loc: Point<i32, Logical>, raise: bool) {
        if self.space.element_location(window).is_some() {
            if raise {
                // Raised, not made the active window unless it's focused:
                // Smithay's activation deactivates every other window.
                let focused = self.focused_window().as_ref() == Some(window);
                self.map_window(window.clone(), loc, focused);
                self.keep_transients_above(window);
            } else {
                self.move_window(window, loc);
            }
        } else if self.off_space_windows().any(|w| w == window) {
            crate::workspaces::set_space_location(window, loc);
        }
    }

    /// The output a window is mostly on, else the one under its middle; for
    /// one not placed yet, where it opens.
    pub(crate) fn output_for_window(&self, window: &Window) -> Option<Output> {
        let pos = match self.window_location(window) {
            Some(loc) => {
                // The output it overlaps most, as `window_output` picks the
                // one it draws for; its middle may be on none (beside a
                // shorter output).
                let rect = Rectangle::new(loc, window.geometry().size);
                if let Some(output) = self.output_overlapping(rect) {
                    return Some(output);
                }
                (loc + window.geometry().size.downscale(2).to_point()).to_f64()
            }
            // Not placed yet: where its rules or session put it, or at the
            // pointer.
            None => match self.opening_output(window) {
                Some(output) if self.space.output_geometry(&output).is_some() => {
                    return Some(output)
                }
                _ => self.seat.get_pointer()?.current_location(),
            },
        };
        self.output_at(pos)
    }

    /// Geometry of the output a window is on (`output_for_window`): all of
    /// it, or only the `usable` part.
    pub(crate) fn output_geometry_for_window(
        &self,
        window: &Window,
        usable: bool,
    ) -> Option<Rectangle<i32, Logical>> {
        self.output_area(&self.output_for_window(window)?, usable)
    }

    /// Map a window the first time it has content: centered on the pointer's
    /// output (a dialog over its parent), or where its session says if the client restored one
    /// (`session_management.rs`), cascaded if that spot is taken; or filling
    /// the output if the client asked for maximize/fullscreen before mapping
    /// or its session has it filled. Window rules may give it an output, a
    /// position, another workspace (it opens there, unfocused), or leave the
    /// keyboard focus where it was.
    pub fn place_new_window(&mut self, window: Window) {
        // Its app id and title are known by now.
        let props = self.resolve_window_rules(&window);
        self.place_new_window_with(window, props);
    }

    /// `place_new_window` with its window rules already resolved (an X11
    /// window's, whose size had to be set before).
    pub fn place_new_window_with(&mut self, window: Window, props: crate::rules::WindowProps) {
        self.windows.desktop_shown = None;
        self.mark_new_window(
            &window,
            props.open_always_on_top == Some(true),
            props.open_on_all_workspaces == Some(true),
        );
        let pointer_location = self.pointer_location();
        let (maximized, fullscreen) = fill_state(&window);
        // A rule's output (`open-on-output`) wins over the session's, and a
        // position rule over the session's place; a position is from the
        // output the window opens on, the rule's or the pointer's.
        let rule_output = self.rule_output(&window);
        let restored = self
            .take_session_restore(&window)
            .filter(|_| props.open_position.is_none())
            .filter(|(_, output)| rule_output.as_ref().is_none_or(|rule| rule == output));
        let restored_rect = restored.as_ref().map(|(rect, _)| *rect);
        let placed_output = rule_output
            .or(restored.map(|(_, output)| output))
            .and_then(|output| self.space.output_geometry(&output));
        // A dialog (a window set on another) opens over its parent, on the
        // parent's output, unless a rule or its session says where.
        let parent = self
            .transient_parent(&window)
            .filter(|_| placed_output.is_none())
            .and_then(|parent| Some((self.window_location(&parent)?, parent)));
        let output_geo = match &parent {
            Some((_, parent)) => self.output_geometry_for_window(parent, !fullscreen),
            None => {
                // A window filled from the start whose app gave a place (an
                // X11 window's `WM_NORMAL_HINTS`: a game set to the second
                // monitor) fills the output that place is on.
                let app_anchor = props
                    .app_position
                    .filter(|_| maximized || fullscreen)
                    .map(|loc| (loc + window.geometry().size.to_point().downscale(2)).to_f64());
                // Fullscreen asked for before mapping, on an output the app
                // named (`fullscreen_request`): there.
                let fullscreen_on = fullscreen
                    .then(|| self.fullscreen_on(&window))
                    .flatten()
                    .and_then(|output| self.space.output_geometry(&output))
                    .map(|geo| geo.loc.to_f64());
                let anchor = placed_output
                    .map(|geo| geo.loc.to_f64())
                    .or(app_anchor)
                    .or(fullscreen_on)
                    .unwrap_or(pointer_location);
                if fullscreen {
                    self.output_geometry_at(anchor)
                } else {
                    self.usable_geometry_at(anchor)
                }
            }
        }
        .unwrap_or_else(|| Rectangle::from_size((800, 600).into()));
        // The parent with its title bar.
        let parent_frame = parent.map(|(loc, parent)| {
            let bar = decoration::layout_offset(&parent, fill_state(&parent).1);
            Rectangle::new(
                loc - Point::from((0, bar)),
                parent.geometry().size + smithay::utils::Size::from((0, bar)),
            )
        });

        // Room for the title bar above the window, if pila draws one.
        let bar = decoration::layout_offset(&window, fullscreen);
        // Attached to an app's drag: under the pointer (a tab dragged out).
        let dragged = (!maximized && !fullscreen)
            .then(|| self.toplevel_drag_place(&window))
            .flatten();
        let location = if let Some(location) = dragged {
            debug!(?location, "placed by a toplevel drag");
            location
        } else if maximized || fullscreen {
            self.fill_rect(&window, output_geo, fullscreen).loc
        } else if let Some((x, y)) = props.open_position {
            debug!(target: "pila::rules", x, y, "placed by rule");
            output_geo.loc + Point::from((x, y + bar))
        } else if let Some(location) = props.app_position {
            debug!(?location, "placed where its app asked");
            location
        } else {
            let size = window.geometry().size;
            let taken = |loc| {
                self.space
                    .elements()
                    .any(|w| self.space.element_location(w) == Some(loc))
            };
            let fits = |loc: Point<i32, Logical>| {
                let end = output_geo.loc + output_geo.size.to_point();
                loc.x + size.w <= end.x && loc.y + size.h <= end.y
            };
            let mut loc = match restored_rect {
                Some(rect) => fit_in_area(rect.loc, size, bar, output_geo),
                None => match parent_frame {
                    Some(frame) => centered_over(frame, size, bar, output_geo),
                    None => centered_location(output_geo, size, bar),
                },
            };
            // Each window takes at most one spot, so this many steps find a
            // free one unless wrapping comes back to taken spots.
            for _ in 0..self.space.elements().count() {
                if !taken(loc) {
                    break;
                }
                loc += Point::from((CASCADE_STEP, CASCADE_STEP));
                // Off the bottom/right of the area: start again at its top left.
                if !fits(loc) {
                    loc = output_geo.loc + Point::from((0, bar));
                }
            }
            loc
        };

        // Restored, a window filled from the start goes back where its
        // session or its app had it.
        let restore_rect = restored_rect.or_else(|| {
            props
                .app_position
                .map(|loc| Rectangle::new(loc, window.geometry().size))
        });
        if let (Some(rect), true) = (restore_rect, maximized || fullscreen) {
            set_restore_geometry(&window, rect);
        }

        // The app id, for window rules.
        let app_id = crate::foreign_toplevel::app_id(&window);
        let focused = props.open_focused != Some(false);
        debug!(app_id, ?location, size = ?window.geometry().size, maximized, fullscreen, focused, "mapping window");
        // Don't activate yet: `focus_window` below does if it actually takes
        // focus (not parked elsewhere, starting minimized, locked, or no-input).
        self.map_window(window.clone(), location, false);
        // Mapped on top: the windows kept there go back above it now, not
        // in the focus that follows, which goes to the lock screen while
        // locked and doesn't come for a window that opens unfocused.
        self.keep_on_top();
        self.announce_toplevel(&window);
        // A window set on another one opens where that one is; one launched
        // on another workspace, there.
        let parent_workspace = self
            .transient_parent(&window)
            .map(|parent| self.workspace_of(&parent));
        let launch_workspace = self.launch_workspace(&window);
        let elsewhere = props
            .open_on_workspace
            .or(parent_workspace)
            .or(launch_workspace)
            .filter(|index| *index != self.workspaces.active)
            .filter(|_| !crate::stacking::is_on_all_workspaces(&window));
        // An X11 app that asked to start minimized (`WM_HINTS` IconicState,
        // which Smithay turns into hidden), or a Wayland one that asked
        // before mapping: no focus, straight to minimized; on the
        // workspace it opens on, where restoring it brings it.
        if window.x11_surface().is_some_and(|x11| x11.is_hidden())
            || crate::minimize::minimize_at_map(&window).take()
        {
            debug!(app_id, "starts minimized");
            if let Some(index) = elsewhere {
                crate::workspaces::leave_space(&window, index, location);
                self.unmap_window(&window);
                crate::workspaces::deactivate(&window);
                self.x11_window_hidden(&window);
                self.windows.minimized.push(window.clone());
            } else {
                self.minimize_window(&window);
            }
            self.refresh_pointer_focus();
            return;
        }
        if let Some(index) = elsewhere {
            debug!(target: "pila::rules", app_id, workspace = index + 1, "opens on workspace");
            self.park(&window, index);
            self.refresh_pointer_focus();
            return;
        }
        // One carried by a drag follows the pointer at once.
        if dragged.is_none() {
            self.animate_open(&window);
        }
        if !focused {
            // On top, but the keyboard and the active window stay as they
            // were.
            debug!(target: "pila::rules", app_id, "opens unfocused");
            self.keep_transients_above(&window);
            if let Some(toplevel) = window.toplevel() {
                toplevel.send_pending_configure();
            }
            self.refresh_pointer_focus();
            return;
        }
        self.focus_window(Some(window), smithay::utils::SERIAL_COUNTER.next_serial());
    }
}

/// Where a window of `size` goes to be centered in `area` together with its
/// title bar (`bar` pixels above it), staying inside `area` if it's larger.
pub fn centered_location(
    area: Rectangle<i32, Logical>,
    size: smithay::utils::Size<i32, Logical>,
    bar: i32,
) -> Point<i32, Logical> {
    area.loc
        + Point::from((
            (area.size.w - size.w).max(0) / 2,
            (area.size.h - size.h - bar).max(0) / 2 + bar,
        ))
}

/// `loc` moved as little as possible for a window of `size`, with a title bar
/// `bar` high above it, to be inside `area`; its top left stays inside if it's
/// too big to fit.
pub fn fit_in_area(
    loc: Point<i32, Logical>,
    size: Size<i32, Logical>,
    bar: i32,
    area: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let end = area.loc + area.size.to_point();
    Point::from((
        loc.x.min(end.x - size.w).max(area.loc.x),
        loc.y.min(end.y - size.h).max(area.loc.y + bar),
    ))
}

/// Where a window of `size` goes to be centered, with its title bar (`bar`
/// pixels above it), over `parent` (its frame, title bar included), kept
/// inside `area` as far as it fits.
pub fn centered_over(
    parent: Rectangle<i32, Logical>,
    size: smithay::utils::Size<i32, Logical>,
    bar: i32,
    area: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let x = parent.loc.x + (parent.size.w - size.w) / 2;
    let top = parent.loc.y + (parent.size.h - size.h - bar) / 2;
    fit_in_area((x, top + bar).into(), size, bar, area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centered_over_centers_on_the_parent_and_stays_in_the_area() {
        let area = Rectangle::new((0, 0).into(), (1280, 800).into());
        // A 400x330 frame (30 px bar); a 200x100 window with a 30 px bar.
        let parent = Rectangle::new((100, 100).into(), (400, 330).into());
        assert_eq!(
            centered_over(parent, (200, 100).into(), 30, area),
            Point::from((200, 100 + 100 + 30))
        );
        // Off the bottom right: pulled in.
        let parent = Rectangle::new((1100, 700).into(), (400, 330).into());
        assert_eq!(
            centered_over(parent, (200, 100).into(), 30, area),
            Point::from((1080, 700))
        );
        // Larger than the area: its top left.
        assert_eq!(
            centered_over(parent, (2000, 1000).into(), 30, area),
            Point::from((0, 30))
        );
    }

    #[test]
    fn centered_location_centers_window_and_title_bar() {
        let area = Rectangle::new((100, 50).into(), (1000, 800).into());
        // 600x400 window with a 30px bar: 430 tall in total.
        let loc = centered_location(area, (600, 400).into(), 30);
        assert_eq!(loc, Point::from((100 + 200, 50 + 185 + 30)));
    }

    #[test]
    fn centered_location_keeps_oversized_windows_in_the_area() {
        let area = Rectangle::new((1920, 0).into(), (1280, 720).into());
        let loc = centered_location(area, (2000, 1000).into(), 30);
        // Top-left corner (below the bar) instead of off the area.
        assert_eq!(loc, Point::from((1920, 30)));
    }
}
