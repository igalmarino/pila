//! Minimized windows: taken out of the `Space` (not drawn, no input) and kept
//! in `Pila::windows.minimized`, with where they were. They come back through Mod+Tab
//! (minimized windows stay in its recent-use order, `switcher.rs`, show while
//! selected, and are restored when the switch ends on them), through a
//! taskbar using wlr-foreign-toplevel-management (`toplevel_management.rs`)
//! or through `restore` (`Pila::restore_last_minimized`).
//! Where it was and its workspace are kept like a parked window's
//! (`workspaces.rs`); restored by a taskbar's unminimize, it comes back on
//! the active workspace.

use std::cell::Cell;

use smithay::{
    desktop::Window,
    utils::{IsAlive, SERIAL_COUNTER},
};
use tracing::debug;

use crate::{
    workspaces::{deactivate, leave_space, space_location},
    Pila,
};

/// In a minimized window's user data: it went with its parent, and comes
/// back with it (`transients.rs`).
#[derive(Default)]
struct WentWithParent(Cell<bool>);

fn went_with_parent(window: &Window) -> &Cell<bool> {
    &window.user_data().get_or_insert(WentWithParent::default).0
}

/// In a window's user data: it asked to be minimized before it mapped (an
/// app started minimized, Qt's `showMinimized()`): it maps minimized
/// (`placement.rs`), as an X11 one in IconicState does.
#[derive(Default)]
struct MinimizeAtMap(Cell<bool>);

/// Taken by `placement.rs` as the window maps.
pub(crate) fn minimize_at_map(window: &Window) -> &Cell<bool> {
    &window.user_data().get_or_insert(MinimizeAtMap::default).0
}

/// What `show-desktop` took off screen, to bring back on that workspace.
pub struct DesktopShown {
    workspace: usize,
    /// Back to front.
    pub windows: Vec<Window>,
    focused: Option<Window>,
}

impl Pila {
    /// Minimize the workspace's windows; again, bring those back in their
    /// order. Opening a window or bringing one back forgets them, so the next
    /// time starts over. Those already minimized stay so.
    pub fn show_desktop(&mut self) {
        let active = self.workspaces.active;
        if let Some(shown) = self
            .windows
            .desktop_shown
            .take()
            .filter(|shown| shown.workspace == active && !shown.windows.is_empty())
        {
            for window in &shown.windows {
                // Alone, without the window minimized before that one went
                // after (`WentWithParent`).
                if self.workspace_of(window) == active {
                    self.show_minimized(window);
                }
            }
            // Not one that went off the space meanwhile (unmapped itself,
            // still alive): the keys would go to a window not shown.
            match shown
                .focused
                .filter(|w| w.alive() && self.space.element_location(w).is_some())
            {
                Some(window) => self.focus_window(Some(window), SERIAL_COUNTER.next_serial()),
                None => self.focus_recent_window(),
            }
            self.refresh_pointer_focus();
            return;
        }
        let focused = self.focused_window();
        let candidates: Vec<Window> = self
            .space
            .elements()
            .filter(|w| !crate::workspaces::is_override_redirect(w))
            .cloned()
            .collect();
        // Those with no parent on the `Space` first, their children going
        // with them; then what's left: a window set on one off it (taken
        // above), or X11 windows transient for each other (none a root).
        let (roots, rest): (Vec<Window>, Vec<Window>) = candidates.into_iter().partition(|w| {
            self.transient_parent(w)
                .is_none_or(|p| self.space.element_location(&p).is_none())
        });
        let mut windows = Vec::new();
        for window in roots.into_iter().chain(rest) {
            if self.hide_window(&window) {
                windows.push(window);
            }
        }
        if windows.is_empty() {
            return;
        }
        debug!(count = windows.len(), "showing the desktop");
        self.windows.desktop_shown = Some(DesktopShown {
            workspace: active,
            windows,
            focused,
        });
        self.focus_recent_window();
        self.refresh_pointer_focus();
    }

    /// The `restore` action with no snap or maximize to undo (nor a
    /// fullscreen window focused): the window
    /// minimized last on this workspace back, focused, as a taskbar's
    /// unminimize does it (`activate_window`: nothing while locked). None
    /// onto an output a fullscreen window covers (a game, with the focus
    /// on another output): it would come back over it.
    pub(crate) fn restore_last_minimized(&mut self) {
        let active = self.workspaces.active;
        let last = self
            .windows
            .minimized
            .iter()
            .rev()
            .find(|w| self.workspace_of(w) == active)
            .cloned();
        let Some(window) = last else {
            return;
        };
        let back_on = self.output_for_window(&self.minimized_root(&window));
        if let Some(game) = back_on.and_then(|output| self.fullscreen_on_top(&output)) {
            debug!(?game, "restore: none back over a fullscreen window");
            return;
        }
        self.activate_window(&window);
    }

    pub fn is_minimized(&self, window: &Window) -> bool {
        self.windows.minimized.contains(window)
    }

    /// Minimize `window` (title bar button, Mod+N, the client or a taskbar
    /// asking, `pila msg minimize`); a modal dialog, from the window it's
    /// modal for (`modal_root`), which would be left on screen taking the
    /// focus and ignoring every key; one of a window minimized already
    /// (opened since), on its own, to come back with that window.
    /// Focus moves to the most recently used window still on screen.
    pub fn minimize_window(&mut self, window: &Window) {
        let focused = self.focused_window();
        let window = &self.modal_root_where(window, |parent| !self.is_minimized(parent));
        if !self.hide_window(window) {
            // Not mapped yet: minimized as it maps.
            if self.windows.unmapped.contains(window) {
                debug!("minimized before mapping");
                minimize_at_map(window).set(true);
            }
            return;
        }
        // It, or a child that went with it.
        if focused.is_some_and(|focused| self.is_minimized(&focused)) {
            self.focus_recent_window();
        }
    }

    /// Take a mapped window off screen, its children with it; a modal dialog
    /// of a window minimized already comes back with that one. Returns false
    /// if it wasn't mapped.
    fn hide_window(&mut self, window: &Window) -> bool {
        self.hide_window_but(window, &[])
    }

    /// `hide_window`, leaving the children in `staying` on screen.
    pub(crate) fn hide_window_but(&mut self, window: &Window, staying: &[Window]) -> bool {
        let Some(loc) = self.space.element_location(window) else {
            return false;
        };
        leave_space(window, self.workspaces.active, loc);
        // Snapshot taken while it's still mapped.
        self.animate_minimize(window);
        self.unmap_window(window);
        deactivate(window);
        self.x11_window_hidden(window);
        self.windows.minimized.push(window.clone());
        went_with_parent(window).set(self.goes_with_parent(window));
        for child in self.transient_children(window) {
            if !staying.contains(&child) && self.hide_window_but(&child, staying) {
                went_with_parent(&child).set(true);
            }
        }
        true
    }

    /// Put a minimized window back where it was (or centered, if that spot
    /// is no longer on any output) without focusing it, and the children
    /// that went with it; a child that went with its parent, from that
    /// parent (`minimized_root`).
    pub(crate) fn show_window(&mut self, window: &Window) {
        // A child that went with its parent comes back with it.
        let root = self.minimized_root(window);
        self.show_minimized(&root);
    }

    /// `show_window` for the window the family is shown from: up through no
    /// parents (in a cycle of X11 parents, each would lead to another).
    fn show_minimized(&mut self, window: &Window) {
        let Some(index) = self.windows.minimized.iter().position(|w| w == window) else {
            return;
        };
        self.windows.minimized.remove(index);
        self.forget_shown_desktop();
        went_with_parent(window).set(false);
        self.map_window(window.clone(), space_location(window), false);
        // Back on screen even if its output went away meanwhile.
        self.fixup_windows();
        self.animate_restore(window);
        self.x11_window_shown(window);
        self.keep_transients_above(window);
        for child in self.transient_children(window) {
            if went_with_parent(&child).get() {
                self.show_minimized(&child);
            }
        }
    }

    /// The minimized window `window` went with, up through parents it went
    /// with too; `window` itself if it was minimized on its own. X11 parents
    /// can make a cycle, so the walk remembers where it has been.
    pub(crate) fn minimized_root(&self, window: &Window) -> Window {
        let mut current = window.clone();
        let mut seen = vec![current.clone()];
        while went_with_parent(&current).get() {
            let Some(parent) = self
                .transient_parent(&current)
                .filter(|p| !seen.contains(p) && self.is_minimized(p))
            else {
                break;
            };
            seen.push(parent.clone());
            current = parent;
        }
        current
    }
}
