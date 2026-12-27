//! Workspaces (virtual desktops): numbered sets of windows, one shown at a
//! time across all outputs. Their number is `workspaces` in the config.
//!
//! The `Space` holds exactly the active workspace's windows (plus X11
//! override-redirect windows, which belong to none). The other workspaces'
//! windows are parked in `Workspaces::parked`, back to front, each with its
//! workspace and location in its user data, like minimized windows
//! (`minimize.rs`); minimized windows remember their workspace the same way.
//! Switching parks the shown windows and maps the target's back in their old
//! order, then focuses the target's most recently used window. A window
//! being moved or resized with the pointer comes along.
//!
//! A window on all workspaces (`stacking.rs`) is never parked: it stays in the
//! `Space`, over what comes in, and a slide draws it fixed.
//!
//! Mod+Tab only goes through the active workspace's windows. Activating a
//! window elsewhere (a taskbar, xdg-activation) switches to its workspace.
//! Taskbars and panels see and switch workspaces through ext-workspace
//! (`ext_workspace.rs`).

use std::cell::Cell;

use smithay::{
    desktop::Window,
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER},
};
use tracing::debug;

use crate::{
    config::WorkspaceTarget,
    grabs::{MoveSurfaceGrab, ResizeSurfaceGrab},
    stacking::{is_on_all_workspaces, leave_all_workspaces},
    Pila,
};

/// The workspaces' state (`Pila::workspaces`).
#[derive(Default)]
pub struct Workspaces {
    /// The workspace shown, counted from 0.
    pub active: usize,
    /// The one shown before it, for `workspace back`; none until a switch.
    pub previous: Option<usize>,
    /// Windows on the other workspaces, out of the `Space`, back to front.
    pub parked: Vec<Window>,
}

/// What a window off the `Space` (parked or minimized) remembers: its
/// workspace and where it was.
#[derive(Default)]
struct OffSpace {
    index: Cell<usize>,
    at: Cell<Point<i32, Logical>>,
}

fn on_workspace(window: &Window) -> &OffSpace {
    window.user_data().get_or_insert(OffSpace::default)
}

/// Record that `window`, leaving the `Space` from `at`, is on workspace
/// `index`.
pub fn leave_space(window: &Window, index: usize, at: Point<i32, Logical>) {
    let data = on_workspace(window);
    data.index.set(index);
    data.at.set(at);
}

/// Change where `window`, off the `Space`, comes back to (e.g. it was
/// maximized meanwhile).
pub fn set_space_location(window: &Window, at: Point<i32, Logical>) {
    on_workspace(window).at.set(at);
}

/// Where `window` was when it left the `Space`.
pub fn space_location(window: &Window) -> Point<i32, Logical> {
    on_workspace(window).at.get()
}

/// Tell a window that just left the `Space` it's no longer activated: the
/// space only deactivates windows it holds.
pub fn deactivate(window: &Window) {
    window.set_activated(false);
    if let Some(toplevel) = window.toplevel() {
        toplevel.send_pending_configure();
    }
}

/// Whether `window` is an X11 menu or tooltip (on no workspace).
pub(crate) fn is_override_redirect(window: &Window) -> bool {
    window
        .x11_surface()
        .is_some_and(|x11| x11.is_override_redirect())
}

/// The workspace `target` names, from `active` (shown after `previous`)
/// out of `count`; `None` if there's no such workspace.
pub fn resolve(
    target: WorkspaceTarget,
    active: usize,
    previous: Option<usize>,
    count: usize,
) -> Option<usize> {
    let index = match target {
        WorkspaceTarget::Index(index) => index,
        WorkspaceTarget::Next => active + 1,
        WorkspaceTarget::Prev => active.checked_sub(1)?,
        WorkspaceTarget::Back => previous?,
    };
    (index < count).then_some(index)
}

impl Pila {
    /// The workspace `window` is on.
    pub fn workspace_of(&self, window: &Window) -> usize {
        if is_on_all_workspaces(window) {
            return self.workspaces.active;
        }
        let off_space = self.workspaces.parked.contains(window) || self.is_minimized(window);
        match window.user_data().get::<OffSpace>() {
            Some(data) if off_space => data.index.get(),
            _ => self.workspaces.active,
        }
    }

    /// Parked windows and minimized ones: managed windows off the `Space`.
    pub fn off_space_windows(&self) -> impl Iterator<Item = &Window> {
        self.workspaces
            .parked
            .iter()
            .chain(self.windows.minimized.iter())
    }

    /// Every mapped window Pila manages, on the `Space` (back to front) or
    /// off it (`off_space_windows`); not the unmapped ones.
    pub fn all_windows(&self) -> impl Iterator<Item = &Window> {
        self.space.elements().chain(self.off_space_windows())
    }

    /// `all_windows`, each with whether it's on the `Space`, for a loop
    /// that changes them.
    pub fn all_windows_placed(&self) -> Vec<(Window, bool)> {
        let on_space = self.space.elements().map(|w| (w.clone(), true));
        let off_space = self.off_space_windows().map(|w| (w.clone(), false));
        on_space.chain(off_space).collect()
    }

    /// Go to the workspace `target` names (a binding or gesture).
    pub fn go_to_workspace(&mut self, target: WorkspaceTarget) {
        if let Some(index) = self.resolve_workspace(target) {
            self.switch_workspace(index);
        }
    }

    /// The workspace `target` names, as things are.
    fn resolve_workspace(&self, target: WorkspaceTarget) -> Option<usize> {
        let workspaces = &self.workspaces;
        resolve(
            target,
            workspaces.active,
            workspaces.previous,
            self.config.workspaces,
        )
    }

    /// Move the focused window to the workspace `target` names, staying on
    /// this one, or with `follow` going there too (the window keeps the
    /// focus: it's the most recent there). Not while that window is being
    /// moved or resized.
    pub fn move_focused_to_workspace(&mut self, target: WorkspaceTarget, follow: bool) {
        let (Some(window), Some(index)) = (self.focused_window(), self.resolve_workspace(target))
        else {
            return;
        };
        self.move_window_to_workspace(&window, index);
        if follow && self.workspace_of(&window) == index {
            self.switch_workspace(index);
        }
    }

    /// Move `window` (with its transient family) from the active workspace
    /// to workspace `index`, staying on this one; a minimized one stays
    /// minimized there. One on all workspaces is on that one alone from then
    /// on, the active one too. Not while it's being moved or resized.
    pub(crate) fn move_window_to_workspace(&mut self, window: &Window, index: usize) {
        let family = self.transient_family(window);
        let grabbed = self.grabbed_window();
        if index >= self.config.workspaces
            || grabbed.is_some_and(|grabbed| family.contains(&grabbed))
        {
            return;
        }
        debug!(index, "moving window to workspace");
        // A Mod+Tab in progress must not come back to the parked window.
        self.end_switch();
        leave_all_workspaces(&family);
        for member in family.iter().filter(|w| self.is_minimized(w)) {
            leave_space(member, index, space_location(member));
        }
        if index == self.workspaces.active {
            return; // It's shown there already.
        }
        // (Those minimized aren't on the `Space`: left alone.)
        for member in &family {
            self.park(member, index);
        }
        if let Some(hidden) = &mut self.windows.desktop_shown {
            hidden.windows.retain(|w| !family.contains(w));
        }
        self.focus_recent_window();
        self.refresh_pointer_focus();
        self.queue_redraw();
    }

    /// Show workspace `index`. Ignored while the session is locked.
    pub fn switch_workspace(&mut self, index: usize) {
        if self.is_locked() || index >= self.config.workspaces || index == self.workspaces.active {
            return;
        }
        debug!(index, "switching workspace");
        self.close_window_menu();
        self.show_workspace(index, true);
    }

    /// If `window` is on another workspace, switch to that one (before
    /// activating the window).
    pub fn reveal_workspace_of(&mut self, window: &Window) {
        let index = self.workspace_of(window);
        if index != self.workspaces.active {
            self.switch_workspace(index);
        }
    }

    /// The window the pointer holds, if any: one Pila is moving or resizing,
    /// or one an app's drag carries (`toplevel_drag.rs`).
    pub(crate) fn grabbed_window(&self) -> Option<Window> {
        self.pointer_grab_window()
            .or_else(|| self.toplevel_drags.dragged().cloned())
    }

    /// The window Pila's own grab moves or resizes (not an app's drag,
    /// whose Escape is the app's).
    pub(crate) fn pointer_grab_window(&self) -> Option<Window> {
        self.seat.get_pointer()?.with_grab(|_, grab| {
            if let Some(grab) = grab.downcast_ref::<MoveSurfaceGrab>() {
                Some(grab.window.clone())
            } else {
                grab.downcast_ref::<ResizeSurfaceGrab>()
                    .map(|grab| grab.window().clone())
            }
        })?
    }

    /// Swap the shown windows for workspace `index`'s, then focus the most
    /// recent one there. A window being moved or resized comes along (so a
    /// drag can carry it to another workspace); other pointer grabs (a
    /// client's drag and drop, a click held down) carry on untouched. The
    /// windows leaving slide out if `slide`: not when they're about to come
    /// back on `index` (`apply_workspace_count`).
    fn show_workspace(&mut self, index: usize, slide: bool) {
        // A Mod+Tab in progress ends on the window it's at.
        self.end_switch();
        self.dismiss_popup_grab();
        // Not one that left the screen meanwhile (unmapped, minimized): its
        // grab, which ends at the next motion, no longer carries it.
        let grabbed = self
            .grabbed_window()
            .filter(|window| !crate::grabs::window_left(window, self));
        // The window dragged comes along with its family, as one sent there
        // does (`move_window_to_workspace`): no dialog is left behind.
        let family = grabbed
            .as_ref()
            .map(|window| self.transient_family(window))
            .unwrap_or_default();
        // They stay where they are, in their order, as the others change.
        let staying: Vec<Window> = self
            .space
            .elements()
            .filter(|w| is_on_all_workspaces(w) || family.contains(w))
            .cloned()
            .collect();
        // Each output's picture of the windows leaving, for the slide; the
        // overview shows the new ones in their places at once.
        if !slide {
            // Nor does one still running go on, over windows that stay.
            let running = self.workspace_slide.take();
            self.retire_slide(running);
        } else if !self.overview_open() {
            self.start_workspace_slide(index, staying.clone());
        }
        // Never `index`: both callers switch to another workspace.
        let from = self.workspaces.active;
        self.workspaces.previous = Some(from);
        let shown: Vec<Window> = self
            .space
            .elements()
            .filter(|w| !is_override_redirect(w) && !staying.contains(w))
            .cloned()
            .collect();
        for window in shown {
            self.park(&window, from);
        }
        self.workspaces.active = index;
        // Minimized members of the dragged family follow it onto `index`.
        for member in &family {
            if self.is_minimized(member) {
                leave_space(member, index, space_location(member));
            }
        }
        if !family.is_empty() {
            if let Some(hidden) = &mut self.windows.desktop_shown {
                hidden.windows.retain(|w| !family.contains(w));
            }
        }
        self.unpark_active();
        match grabbed {
            Some(window) => self.focus_window(Some(window), SERIAL_COUNTER.next_serial()),
            None => self.focus_arriving_window(),
        }
        // Over what came in, even the window that took the focus.
        self.raise_in_order(&staying);
        self.keep_on_top();
        self.refresh_pointer_focus();
        self.refresh_workspaces();
        self.queue_redraw();
    }

    /// Take a mapped window off the `Space` onto workspace `index`.
    pub(crate) fn park(&mut self, window: &Window, index: usize) {
        let Some(loc) = self.space.element_location(window) else {
            return;
        };
        leave_space(window, index, loc);
        self.forget_animations(window);
        self.unmap_window(window);
        deactivate(window);
        self.x11_window_hidden(window);
        self.workspaces.parked.push(window.clone());
    }

    /// Map the parked windows now on all workspaces back where they were:
    /// a window on all of them is never parked.
    pub(crate) fn unpark_all_workspaces_windows(&mut self) {
        let (back, parked): (Vec<Window>, Vec<Window>) =
            std::mem::take(&mut self.workspaces.parked)
                .into_iter()
                .partition(is_on_all_workspaces);
        self.workspaces.parked = parked;
        if back.is_empty() {
            return;
        }
        for window in back {
            self.map_window(window.clone(), space_location(&window), false);
            self.x11_window_shown(&window);
        }
        self.fixup_windows();
        self.keep_on_top();
        self.refresh_workspaces();
    }

    /// Map the active workspace's parked windows back where they were, on
    /// top in their old order, and fit them to the outputs as they are now
    /// (one may have gone, or a panel changed).
    fn unpark_active(&mut self) {
        let active = self.workspaces.active;
        let (back, parked) = std::mem::take(&mut self.workspaces.parked)
            .into_iter()
            .partition(|w| on_workspace(w).index.get() == active);
        self.workspaces.parked = parked;
        let back: Vec<Window> = back;
        for window in back {
            self.map_window(window.clone(), space_location(&window), false);
            self.x11_window_shown(&window);
        }
        self.fixup_windows();
    }

    /// After a switch: the most recent of the workspace's own windows, or else
    /// whatever `focus_recent_window` finds. Not one that takes no input,
    /// which `focus_window` would only raise, leaving the keyboard on the
    /// window parked.
    fn focus_arriving_window(&mut self) {
        let own = self
            .windows
            .focus_history
            .iter()
            .find(|w| {
                !is_on_all_workspaces(w)
                    && !crate::xwayland::takes_no_input(w)
                    && self.space.elements().any(|m| m == *w)
            })
            .or_else(|| {
                self.space.elements().rev().find(|w| {
                    !is_override_redirect(w)
                        && !is_on_all_workspaces(w)
                        && !crate::xwayland::takes_no_input(w)
                })
            })
            .cloned();
        match own {
            Some(window) => self.focus_window(Some(window), SERIAL_COUNTER.next_serial()),
            None => self.focus_recent_window(),
        }
    }

    /// Focus the most recently used window on screen (or the top one, or
    /// none), e.g. after the focused one was minimized, closed or left the
    /// workspace, a launcher went away or the session was unlocked. Not the
    /// top one first: an always-on-top window is always that. Never one
    /// that takes no input (`focus_window` would only raise it, the keyboard
    /// left on the window gone): none rather than that.
    pub(crate) fn focus_recent_window(&mut self) {
        let next = self
            .windows
            .focus_history
            .iter()
            .find(|w| !crate::xwayland::takes_no_input(w) && self.space.elements().any(|m| m == *w))
            .cloned()
            .or_else(|| {
                self.space
                    .elements()
                    .rev()
                    .find(|w| crate::xwayland::can_take_focus(w))
                    .cloned()
            });
        self.focus_window(next, SERIAL_COUNTER.next_serial());
    }

    /// The focused window closed: the window it was set on (a dialog's,
    /// `transient_parent`, looked up before it went) if that's on the
    /// screen and takes input, though another was focused since; else
    /// `focus_recent_window` (`focus_window` only raises one that takes no
    /// input, which would leave the keyboard on the window that closed).
    pub(crate) fn focus_after_closing(&mut self, parent: Option<Window>) {
        match parent
            .filter(|p| self.space.elements().any(|w| w == p))
            .filter(|p| !crate::xwayland::takes_no_input(p))
        {
            Some(parent) => self.focus_window(Some(parent), SERIAL_COUNTER.next_serial()),
            None => self.focus_recent_window(),
        }
    }

    /// Forget a window off the `Space` (parked or minimized) whose client
    /// went away.
    pub fn forget_off_space(&mut self, window: &Window) {
        self.workspaces.parked.retain(|w| w != window);
        self.windows.minimized.retain(|w| w != window);
        if let Some(hidden) = &mut self.windows.desktop_shown {
            hidden.windows.retain(|w| w != window);
        }
    }

    /// The number of workspaces changed (config reload): windows on
    /// workspaces that are gone move to the last one left.
    pub fn apply_workspace_count(&mut self) {
        self.drop_thumbnails_gone();
        let last = self.config.workspaces - 1;
        let active_gone = self.workspaces.active > last;
        // Before the switch below gives the focus to a window of `last`.
        let focused = self.focused_window();
        if active_gone {
            // Even while locked: the active workspace must exist. First, so
            // that the windows it parks are moved below with the others,
            // and with no slide: they're back on screen at once.
            self.show_workspace(last, false);
        }
        for window in self.off_space_windows() {
            let data = on_workspace(window);
            if data.index.get() > last {
                data.index.set(last);
            }
        }
        self.workspaces.parked.retain(IsAlive::alive);
        // Windows moved onto the active workspace come on screen, below
        // those on top.
        self.unpark_active();
        if active_gone {
            // The window that had the focus on the workspace gone came
            // along, and keeps it: not the one `last` had most recent.
            match focused.filter(|window| self.space.elements().any(|w| w == window)) {
                Some(window) => self.focus_window(Some(window), SERIAL_COUNTER.next_serial()),
                None => self.focus_arriving_window(),
            }
        }
        self.keep_on_top();
        self.refresh_pointer_focus();
        self.refresh_workspaces();
        self.queue_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::resolve;
    use crate::config::WorkspaceTarget::{Back, Index, Next, Prev};

    #[test]
    fn targets_resolve_without_wrapping() {
        assert_eq!(resolve(Index(2), 0, None, 4), Some(2));
        assert_eq!(resolve(Index(4), 0, None, 4), None);
        assert_eq!(resolve(Next, 2, None, 4), Some(3));
        assert_eq!(resolve(Next, 3, None, 4), None);
        assert_eq!(resolve(Prev, 1, None, 4), Some(0));
        assert_eq!(resolve(Prev, 0, None, 4), None);
    }

    #[test]
    fn back_is_the_workspace_shown_before() {
        assert_eq!(resolve(Back, 0, Some(2), 4), Some(2));
        assert_eq!(resolve(Back, 0, None, 4), None);
        // One gone since (fewer workspaces now).
        assert_eq!(resolve(Back, 0, Some(5), 4), None);
    }
}
