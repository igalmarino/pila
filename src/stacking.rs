//! Windows that stay put as others come and go: above the others
//! (`always-on-top`) or on every workspace (`all-workspaces`), and moving
//! windows and focus between outputs.
//!
//! Both marks are in the window's user data, set by a window rule when it opens
//! (`open-always-on-top`, `open-on-all-workspaces`)
//! or by a binding. A window's transient family shares them: a dialog opened from
//! a marked window is marked too.
//!
//! `Pila::keep_on_top` puts always-on-top windows back above the others, keeping
//! their order. Whatever raises a window has to end in it: `raise_family` and
//! `keep_transients_above` do. A window on all workspaces is never parked:
//! `workspaces.rs` leaves it in the `Space` and draws it fixed during a slide.

use std::cell::Cell;

use smithay::{
    desktop::Window,
    output::Output,
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
};
use tracing::debug;

use crate::{
    config::OutputTarget,
    decoration,
    fill::{fill_state, map_restore_geometry},
    placement::fit_in_area,
    workspaces::{is_override_redirect, leave_space, space_location},
    Pila,
};

#[derive(Default)]
struct Marks {
    on_top: Cell<bool>,
    all_workspaces: Cell<bool>,
}

fn marks(window: &Window) -> &Marks {
    window.user_data().get_or_insert(Marks::default)
}

pub fn is_always_on_top(window: &Window) -> bool {
    marks(window).on_top.get()
}

pub fn is_on_all_workspaces(window: &Window) -> bool {
    marks(window).all_workspaces.get()
}

/// Mark `window` always on top or not; an X11 window's `_NET_WM_STATE_ABOVE`
/// follows, so the app shows it and a TOGGLE (decided from it) turns it off.
fn set_on_top(window: &Window, on: bool) {
    marks(window).on_top.set(on);
    if let Some(x11) = window.x11_surface() {
        let _ = x11.set_above(on);
    }
}

/// Mark `window` on all workspaces or not, with X11's
/// `_NET_WM_STATE_STICKY` (see `set_on_top`).
fn set_all_workspaces(window: &Window, on: bool) {
    marks(window).all_workspaces.set(on);
    if let Some(x11) = window.x11_surface() {
        let _ = x11.set_sticky(on);
    }
}

/// Whether `window` is the active one (`raise_family` makes it so), even
/// while the keyboard is on a layer surface.
fn is_activated(window: &Window) -> bool {
    if let Some(x11) = window.x11_surface() {
        return x11.is_activated();
    }
    window.toplevel().is_some_and(|toplevel| {
        toplevel.with_pending_state(|state| {
            state
                .states
                .contains(smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State::Activated)
        })
    })
}

/// `window` stops being on all workspaces, with its family.
pub fn leave_all_workspaces(family: &[Window]) {
    for member in family {
        set_all_workspaces(member, false);
    }
}

/// `next` or `prev` of `outputs` from `from`, around the end; `None` with no other.
fn neighbor(outputs: &[Output], from: &Output, target: OutputTarget) -> Option<Output> {
    let index = outputs.iter().position(|o| o == from)?;
    let count = outputs.len();
    if count < 2 {
        return None;
    }
    let next = crate::switcher::step(index, count, target == OutputTarget::Next);
    Some(outputs[next].clone())
}

/// Whether `window` is an X11 menu kept above every other window
/// (`Pila::keep_on_top`): an override-redirect window (a menu, a tooltip),
/// or a popup mapped through the window manager
/// (`xwayland::is_managed_popup`), which goes above a window kept on top as
/// one override-redirect would.
pub(crate) fn is_x11_menu(window: &Window) -> bool {
    is_override_redirect(window) || crate::xwayland::is_managed_popup(window)
}

impl Pila {
    /// The fullscreen window `output` shows, if the top one of its windows
    /// is: windows kept on top above it (a picture in picture) don't count,
    /// it's still what the output is given to.
    pub(crate) fn fullscreen_on_top(&self, output: &Output) -> Option<Window> {
        self.space
            .elements()
            .rev()
            .filter(|w| !is_x11_menu(w))
            .filter(|w| !is_always_on_top(w) || fill_state(w).1)
            .find(|w| {
                let on = if fill_state(w).1 {
                    self.fullscreen_output(w)
                } else {
                    self.window_output(w)
                };
                on.as_ref() == Some(output)
            })
            .filter(|w| fill_state(w).1)
            .cloned()
    }

    /// Mark `window` as `rule` says when it opens, or as its parent is.
    pub(crate) fn mark_new_window(&mut self, window: &Window, on_top: bool, all_workspaces: bool) {
        let parent = self.transient_parent(window);
        let inherit = |mark: fn(&Window) -> bool| parent.as_ref().is_some_and(mark);
        set_on_top(window, on_top || inherit(is_always_on_top));
        set_all_workspaces(window, all_workspaces || inherit(is_on_all_workspaces));
    }

    pub fn toggle_always_on_top(&mut self, window: &Window) {
        let on = !is_always_on_top(window);
        debug!(on, "always on top");
        let family = self.transient_family(window);
        for member in &family {
            set_on_top(member, on);
        }
        // The last one marked comes first among those marked.
        self.raise_in_order(&family);
        self.keep_on_top();
        self.refresh_pointer_focus();
        for member in &family {
            self.queue_redraw_window(member);
        }
    }

    pub fn toggle_all_workspaces(&mut self, window: &Window) {
        let on = !is_on_all_workspaces(window);
        debug!(on, "on all workspaces");
        let active = self.workspaces.active;
        for member in self.transient_family(window) {
            set_all_workspaces(&member, on);
            // On this one alone from now on, minimized ones too, not on the
            // one they were minimized on.
            if !on && self.is_minimized(&member) {
                leave_space(&member, active, space_location(&member));
            }
        }
        // Parked on another workspace (an X11 app asking from there): on
        // all of them now, it shows on this one.
        if on {
            self.unpark_all_workspaces_windows();
        }
    }

    /// Put the always-on-top windows above the others, in their order (but
    /// below an active fullscreen window on their output: `kept_on_top`),
    /// and X11 menus (`is_x11_menu`) above those. Nothing if they already
    /// are: a change of order redraws what it touches, and this runs on each
    /// step of a drag.
    pub(crate) fn keep_on_top(&mut self) {
        let all: Vec<Window> = self.space.elements().cloned().collect();
        let (menus, managed): (Vec<Window>, Vec<Window>) =
            all.iter().cloned().partition(is_x11_menu);
        let top = self.kept_on_top(&managed);
        // With no window on top, a window raised can still go over a menu.
        if managed.ends_with(&top) && all.ends_with(&menus) {
            return;
        }
        self.raise_in_order(&top);
        self.raise_in_order(&menus);
    }

    /// The windows that go at the top of `managed` (the `Space`'s windows
    /// but X11 menus, back to front), in their order: the always-on-top
    /// ones; but while the active window (`raise_family` made it so) is
    /// fullscreen (a game, a video), those on its output go below it and
    /// its family, so an X11 app asking to be above (any may) or a
    /// picture-in-picture video doesn't cover it. Focusing one of them, or
    /// the window leaving fullscreen, puts them back above.
    pub(crate) fn kept_on_top(&self, managed: &[Window]) -> Vec<Window> {
        let marked: Vec<Window> = managed
            .iter()
            .filter(|w| is_always_on_top(w))
            .cloned()
            .collect();
        let Some(fullscreen) = managed
            .iter()
            .find(|w| !is_always_on_top(w) && fill_state(w).1 && is_activated(w))
        else {
            return marked;
        };
        // The output it fills, not the one its old size still overlaps most
        // while it takes the size of another (sent to a smaller output).
        let output = self.fullscreen_output(fullscreen);
        let (below, above): (Vec<Window>, Vec<Window>) = marked
            .into_iter()
            .partition(|w| output.is_some() && self.window_output(w) == output);
        if below.is_empty() {
            return above;
        }
        let family = self.transient_family(fullscreen);
        let family = managed
            .iter()
            .filter(|w| !is_always_on_top(w) && family.contains(w))
            .cloned();
        below.into_iter().chain(family).chain(above).collect()
    }

    /// Send `window` with its family below the other windows, which keep
    /// their order (a middle click on its title bar). If it had the focus,
    /// the regular window now on top takes it, not an always-on-top one
    /// (a picture-in-picture video the next key would reach), unless only
    /// those are left, nor one that takes no input (`focus_window` would
    /// only raise it); else the focus stays where it is.
    pub fn lower_family(&mut self, window: &Window) {
        let family = self.transient_family(window);
        let others: Vec<Window> = self
            .space
            .elements()
            .filter(|w| !family.contains(w))
            .cloned()
            .collect();
        self.raise_in_order(&others);
        self.keep_on_top();
        if !self
            .focused_window()
            .is_some_and(|focused| family.contains(&focused))
        {
            return;
        }
        let candidates = || {
            self.space
                .elements()
                .rev()
                .filter(|w| crate::xwayland::can_take_focus(w) && !family.contains(w))
        };
        let top = candidates()
            .find(|w| !is_always_on_top(w))
            .or_else(|| candidates().next())
            .cloned();
        if top.is_some() {
            self.focus_window(top, SERIAL_COUNTER.next_serial());
        }
    }

    /// The outputs, by position.
    fn outputs_in_order(&self) -> Vec<Output> {
        let mut outputs: Vec<(Output, (i32, i32))> = self
            .space
            .outputs()
            .filter_map(|output| {
                let geo = self.space.output_geometry(output)?;
                Some((output.clone(), (geo.loc.x, geo.loc.y)))
            })
            .collect();
        outputs.sort_by_key(|(_, position)| *position);
        outputs.into_iter().map(|(output, _)| output).collect()
    }

    /// Send the focused window, with its family, to another output. It keeps
    /// its place relative to the free area there, or fills it or snaps to the
    /// same side. Not while it's being moved or resized.
    pub fn move_focused_to_output(&mut self, target: OutputTarget) {
        let Some(window) = self.focused_window() else {
            return;
        };
        let Some(from) = self.window_output(&window) else {
            return;
        };
        let Some(to) = neighbor(&self.outputs_in_order(), &from, target) else {
            return;
        };
        self.move_window_to_output(&window, &to);
    }

    /// Send `window`, with its family, to output `to` (`move_focused_to_output`;
    /// the overview's drop on another output's thumbnail). Nothing if it's
    /// already there, or not on the `Space`, or being moved or resized.
    pub(crate) fn move_window_to_output(&mut self, window: &Window, to: &Output) {
        let window = window.clone();
        let family = self.transient_family(&window);
        if self
            .grabbed_window()
            .is_some_and(|grabbed| family.contains(&grabbed))
        {
            return;
        }
        let Some(from) = self.window_output(&window) else {
            return;
        };
        if &from == to {
            return;
        }
        let to = to.clone();
        let Some(to_area) = self.output_area(&to, true) else {
            return;
        };
        let Some(from_area) = self.output_area(&from, true) else {
            return;
        };
        debug!(to = to.name(), "moving window to output");
        // Those minimized too: they come back on that output.
        for member in &family {
            let Some(at) = self.window_location(member) else {
                continue;
            };
            crate::windows_return::sent_elsewhere(member);
            let member_from = self
                .output_for_window(member)
                .and_then(|o| self.output_area(&o, true))
                .unwrap_or(from_area);
            let moved = |rect: Rectangle<i32, Logical>, bar: i32| -> Point<i32, Logical> {
                let loc = to_area.loc + (rect.loc - member_from.loc);
                fit_in_area(loc, rect.size, bar, to_area)
            };
            let bar = decoration::layout_offset(member, false);
            let (maximized, fullscreen) = fill_state(member);
            if maximized || fullscreen {
                let move_saved = |rect: &mut Rectangle<i32, Logical>| {
                    rect.loc = moved(*rect, bar);
                };
                map_restore_geometry(member, move_saved);
                crate::snap::map_snap_restore_geometry(member, move_saved);
                self.animate_geometry(member);
                self.set_fill_state_on(member, maximized, fullscreen, Some(&to));
            } else if !self.move_snapped_to(member, to_area, |rect| moved(rect, bar)) {
                let rect = Rectangle::new(at, member.geometry().size);
                let loc = moved(rect, bar);
                self.animate_geometry(member);
                self.place_window(member, loc, false);
                self.x11_window_moved(member);
            }
        }
        self.raise_in_order(&family);
        self.keep_on_top();
        self.refresh_pointer_focus();
    }

    /// Go to another output: the pointer to its middle, unless a client holds
    /// it, and the focus to its top window that takes input (else none). Not
    /// during a pointer grab.
    pub fn focus_output(&mut self, target: OutputTarget) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if pointer.is_grabbed() {
            return;
        }
        let at = pointer.current_location();
        let Some(from) = self.space.output_under(at).next().cloned() else {
            return;
        };
        let Some(to) = neighbor(&self.outputs_in_order(), &from, target) else {
            return;
        };
        let Some(geo) = self.space.output_geometry(&to) else {
            return;
        };
        debug!(to = to.name(), "focusing output");
        let middle = Point::<f64, Logical>::from((
            f64::from(geo.loc.x) + f64::from(geo.size.w) / 2.0,
            f64::from(geo.loc.y) + f64::from(geo.size.h) / 2.0,
        ));
        self.warp_pointer(middle);
        // The regular window on top there, not one kept on top above it
        // (as `lower_family`), unless only those are there.
        let candidates = || {
            self.space.elements().rev().filter(|w| {
                crate::xwayland::can_take_focus(w) && self.window_output(w).as_ref() == Some(&to)
            })
        };
        let top = candidates()
            .find(|w| !is_always_on_top(w))
            .or_else(|| candidates().next())
            .cloned();
        self.focus_window(top, SERIAL_COUNTER.next_serial());
        self.queue_redraw_pointer(at, middle, crate::redraw::Content::Sure);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::output::{PhysicalProperties, Subpixel};

    fn output(name: &str) -> Output {
        Output::new(
            name.to_string(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: String::new(),
                model: String::new(),
                serial_number: String::new(),
            },
        )
    }

    #[test]
    fn the_next_and_previous_output_go_around() {
        let outputs = [output("a"), output("b"), output("c")];
        let at = |from: usize, target| neighbor(&outputs, &outputs[from], target).unwrap().name();
        assert_eq!(at(0, OutputTarget::Next), "b");
        assert_eq!(at(2, OutputTarget::Next), "a");
        assert_eq!(at(0, OutputTarget::Prev), "c");
        assert!(neighbor(&outputs[..1], &outputs[0], OutputTarget::Next).is_none());
    }
}
