//! Switching windows by recent use (Mod+Tab).
//!
//! `Pila::windows.focus_history` lists windows most recently focused first; every
//! focus change through `focus_window` moves the window to the front, except
//! while switching. The first `cycle-focus` takes a snapshot of that order and
//! focuses (and raises) the second window; further presses step on, and
//! `cycle-focus-back` steps back. Releasing all of Ctrl/Alt/Super ends the
//! switch (`Pila::end_switch`, from the keyboard path): the chosen window
//! becomes the most recent. So a quick Mod+Tab toggles between the last two
//! windows. Every change to a switch (its start, a step, a window gone, its
//! end) is sent to the IPC's `switch` subscribers (`Pila::switch_changed`),
//! and shown by Pila's own switcher (`switcher_view.rs`).
//!
//! The windows only passed over leave no trace: their urgency stays
//! (`focus_changed` keeps it while switching), a minimized one is minimized
//! again in its place (`restore` still brings back the window minimized
//! last), and the stacking order goes back to the one the switch started
//! from, with the pick on top. Escape cancels a switch
//! (`Pila::cancel_switch`): focus and stacking as before; the arrows step
//! through it as Tab and Shift+Tab do.

use smithay::{
    desktop::Window,
    utils::{IsAlive, Serial},
};

use crate::Pila;

/// A minimized window shown while Mod+Tab is on it, and what showing it
/// changed, to put back if it isn't the one chosen (`Pila::minimize_again`).
struct ShownPick {
    window: Window,
    /// The windows minimized before, in their order.
    minimized: Vec<Window>,
    /// Those of its family on screen without it (a dialog opened since).
    on_screen: Vec<Window>,
    /// What `show-desktop` had taken off screen: a window brought back for
    /// good forgets it.
    desktop: Option<crate::minimize::DesktopShown>,
}

/// A Mod+Tab in progress.
pub struct Switch {
    /// Snapshot of the candidates, most recent first.
    order: Vec<Window>,
    index: usize,
    /// The current pick was minimized and is only shown while selected.
    shown_minimized: Option<ShownPick>,
    /// The output the pointer was on when it started, where a switcher
    /// shows it (`docs/IPC.md`).
    output: Option<String>,
    /// The focused window when it started, focused again if it's cancelled.
    before: Option<Window>,
    /// The `Space`'s windows when it started, back to front: the order it
    /// leaves behind.
    stacking: Vec<Window>,
}

impl Switch {
    /// The candidates, most recent first, and the index of the pick.
    pub(crate) fn order(&self) -> (&[Window], usize) {
        (&self.order, self.index)
    }

    pub(crate) fn output(&self) -> Option<&str> {
        self.output.as_deref()
    }
}

/// The next index when stepping `forward` or back through `len` windows (or
/// outputs), around the ends.
pub fn step(index: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (index + 1) % len
    } else {
        (index + len - 1) % len
    }
}

impl Pila {
    /// Record that `window` got focus (called by `focus_window`). Not a
    /// window that takes no input, never given the keyboard
    /// (`xwayland::takes_no_input`): the most recent window is one to give
    /// it back to.
    pub fn touch_focus_history(&mut self, window: &Window) {
        if self.windows.switch.is_some() || !crate::xwayland::can_take_focus(window) {
            return;
        }
        self.windows.focus_history.retain(|w| w != window);
        self.windows.focus_history.insert(0, window.clone());
    }

    /// Switchable windows on the active workspace (mapped or minimized),
    /// most recently focused first; windows never focused follow in stacking
    /// order (top first), but those that take no input, which switching to
    /// can't focus (`xwayland::takes_no_input`). A modal dialog is its window's entry, in the place
    /// of whichever of the two had the focus last (`modal_root`).
    fn switch_order(&mut self) -> Vec<Window> {
        let mut mapped: Vec<Window> = self.space.elements().rev().cloned().collect();
        let active = self.workspaces.active;
        mapped.extend(
            self.windows
                .minimized
                .iter()
                .filter(|w| self.workspace_of(w) == active)
                .cloned(),
        );
        self.windows.focus_history.retain(IsAlive::alive);
        let mut order: Vec<Window> = Vec::new();
        for window in self
            .windows
            .focus_history
            .iter()
            .filter(|w| mapped.contains(w))
        {
            let root = self.modal_root(window);
            if mapped.contains(&root) && !order.contains(&root) {
                order.push(root);
            }
        }
        let never_focused: Vec<Window> = mapped
            .into_iter()
            .filter(|w| {
                crate::xwayland::can_take_focus(w)
                    && !self.goes_with_parent(w)
                    && !order.contains(w)
            })
            .collect();
        order.extend(never_focused);
        order
    }

    /// One step of Mod+Tab (or Mod+Shift+Tab when `!forward`).
    pub fn cycle_focus(&mut self, forward: bool, serial: Serial) {
        // A step, a start, or an end if every window went away.
        self.switch_changed();
        let mut switch = match self.windows.switch.take() {
            Some(switch) => switch,
            None => {
                let order = self.switch_order();
                // Nothing to switch to: no window, or only the shown one. A
                // lone minimized window is still brought back.
                let only_shown = order.len() == 1 && !self.is_minimized(&order[0]);
                if order.is_empty() || only_shown {
                    return;
                }
                // Starting point: the focused window if it's in the list;
                // with none focused (e.g. the last shown one was just
                // minimized), the first step lands on the most recent. A
                // modal dialog focused stands for its window.
                let focused = self.focused_window();
                let index = focused
                    .as_ref()
                    .map(|f| self.modal_root(f))
                    .and_then(|f| order.iter().position(|w| *w == f))
                    .unwrap_or(if forward { order.len() - 1 } else { 0 });
                Switch {
                    order,
                    index,
                    shown_minimized: None,
                    output: self.output_at(self.pointer_location()).map(|o| o.name()),
                    before: focused,
                    stacking: self.space.elements().cloned().collect(),
                }
            }
        };
        // Skip windows that went away since the snapshot.
        switch.order.retain(|w| w.alive());
        if switch.order.is_empty() {
            return;
        }
        switch.index = step(switch.index, switch.order.len(), forward);
        let window = switch.order[switch.index].clone();
        switch.shown_minimized = self.show_pick(switch.shown_minimized.take(), &window);
        // `focus_window` must not reorder the history mid-switch.
        self.windows.switch = Some(switch);
        // Shown after its delay, or redrawn on the step (`switcher_view.rs`).
        self.switcher_view_changed();
        self.focus_window(Some(window), serial);
    }

    /// The modifiers were released: the window switched to becomes the most
    /// recent one.
    pub fn end_switch(&mut self) {
        let Some(switch) = self.windows.switch.take() else {
            return;
        };
        self.switch_changed();
        // Not one that went off the space meanwhile (minimized itself,
        // moved to another workspace): the keys would go to a window that
        // isn't shown.
        let pick = switch
            .order
            .get(switch.index)
            .filter(|w| w.alive() && self.space.element_location(w).is_some())
            .cloned();
        self.restore_stacking(&switch.stacking, pick.as_ref());
        let Some(window) = pick else {
            return;
        };
        // The focus can have gone elsewhere meanwhile (the window the
        // switch was on closed, another opened): it goes with the window
        // put on top, or keys would go to one under it.
        let root = self.modal_root(&window);
        let focused_root = self.focused_window().map(|w| self.modal_root(&w));
        if focused_root.as_ref() != Some(&root) {
            self.focus_window(
                Some(window.clone()),
                smithay::utils::SERIAL_COUNTER.next_serial(),
            );
        }
        self.touch_focus_history(&window);
        // Stopping there is looking at it (`urgency.rs`), and at the
        // modal dialog focused in its place.
        self.set_urgent(&window, false);
        if let Some(focused) = self.focused_window() {
            self.set_urgent(&focused, false);
        }
    }

    /// Escape during Mod+Tab: the focus and the stacking order go back to
    /// how they were when it started; a minimized pick is hidden again.
    pub fn cancel_switch(&mut self, serial: Serial) {
        let Some(mut switch) = self.windows.switch.take() else {
            return;
        };
        if let Some(shown) = switch.shown_minimized.take() {
            self.minimize_again(shown);
        }
        self.switch_changed();
        self.restore_stacking(&switch.stacking, None);
        match switch
            .before
            .filter(|w| w.alive() && self.space.element_location(w).is_some())
        {
            Some(window) => self.focus_window(Some(window), serial),
            None => self.focus_recent_window(),
        }
    }

    /// The switch is on `pick` now: the window shown for the pick before
    /// (`Switch::shown_minimized`) goes back to being minimized, and `pick`
    /// is shown if it's minimized. What's shown for it.
    fn show_pick(&mut self, previous: Option<ShownPick>, pick: &Window) -> Option<ShownPick> {
        if let Some(previous) = previous {
            self.minimize_again(previous);
        }
        if !self.is_minimized(pick) {
            return None;
        }
        // A dialog that went with its window, with that window.
        let shown = self.minimized_root(pick);
        let minimized = self.windows.minimized.clone();
        let mut on_screen = self.transient_family(&shown);
        on_screen.retain(|w| self.space.element_location(w).is_some());
        let desktop = self.windows.desktop_shown.take();
        self.show_window(&shown);
        Some(ShownPick {
            window: shown,
            minimized,
            on_screen,
            desktop,
        })
    }

    /// A minimized pick passed over (or the one Escape left) minimized
    /// again, in its place among the windows minimized, with the dialogs
    /// that came with it:
    /// not as the window minimized last, which `restore` brings back. Those
    /// minimized since go after them, as they were. The desktop is shown
    /// again if it was.
    fn minimize_again(&mut self, shown: ShownPick) {
        self.hide_window_but(&shown.window, &shown.on_screen);
        self.windows.minimized.sort_by_key(|w| {
            let before = shown.minimized.iter().position(|m| m == w);
            before.unwrap_or(usize::MAX)
        });
        if shown.desktop.is_some() {
            self.windows.desktop_shown = shown.desktop;
        }
    }

    /// A window opened or was brought back for good: `show-desktop` starts
    /// over (the windows a switch in progress would put it back to, too).
    pub(crate) fn forget_shown_desktop(&mut self) {
        self.windows.desktop_shown = None;
        let shown = self.windows.switch.as_mut();
        if let Some(shown) = shown.and_then(|s| s.shown_minimized.as_mut()) {
            shown.desktop = None;
        }
    }

    /// Put the windows of `order` (back to front) back in that order, then
    /// `pick` with its family on top: what the steps of a switch raised is
    /// undone.
    fn restore_stacking(&mut self, order: &[Window], pick: Option<&Window>) {
        let back: Vec<Window> = order
            .iter()
            .filter(|w| w.alive() && Some(*w) != pick && self.space.element_location(w).is_some())
            .cloned()
            .collect();
        self.raise_in_order(&back);
        if let Some(pick) = pick.filter(|w| self.space.element_location(w).is_some()) {
            // Raise `pick`'s family without altering activation: if `pick`
            // has a modal dialog, the dialog stays activated (`end_switch`
            // focuses if needed).
            let family = self.transient_family(pick);
            self.raise_in_order(&family);
        }
        self.keep_on_top();
    }

    /// Take a window that went away out of a Mod+Tab in progress.
    fn forget_in_switch(&mut self, window: &Window) {
        let Some(switch) = &mut self.windows.switch else {
            return;
        };
        let Some(index) = switch.order.iter().position(|w| w == window) else {
            return;
        };
        let was_selected = index == switch.index;
        switch.order.remove(index);
        if switch.index > index || switch.index >= switch.order.len() {
            switch.index = switch.index.saturating_sub(1);
        }
        if switch
            .shown_minimized
            .as_ref()
            .is_some_and(|shown| shown.window == *window)
        {
            let shown = switch.shown_minimized.take();
            if let Some(desktop) = shown.and_then(|shown| shown.desktop) {
                self.windows.desktop_shown = Some(desktop);
            }
        }
        // None left to switch to: it ends there, not an empty switcher
        // until Mod is released.
        if switch.order.is_empty() {
            self.end_switch();
            return;
        }
        if was_selected {
            let next = switch.order[switch.index].clone();
            let previous = switch.shown_minimized.take();
            let shown = self.show_pick(previous, &next);
            if let Some(switch) = &mut self.windows.switch {
                switch.shown_minimized = shown;
            }
        }
        self.switch_changed();
    }

    /// A managed window went away, for whatever reason: nothing of pila's
    /// keeps it, on screen or off.
    pub fn forget_window(&mut self, window: &Window) {
        // Its place in the overview and its workspace's thumbnail, which
        // nothing else redraws for a window on another workspace.
        self.overview_committed(window);
        self.close_window_menu_of(window);
        self.remove_foreign_toplevel(window);
        self.windows.focus_history.retain(|w| w != window);
        if self.last_focused.as_ref() == Some(window) {
            self.last_focused = None;
        }
        self.forget_in_switch(window);
        self.forget_off_space(window);
        // A capture or screencast of an off-space window (minimized or on
        // another workspace) has no output redraw when it closes.
        if self.capture.has_work() || self.screencast.active() {
            self.capture_due = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn steps_wrap_around_both_ways() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 0);
        assert_eq!(step(0, 3, false), 2);
        assert_eq!(step(1, 3, false), 0);
        assert_eq!(step(0, 0, true), 0);
    }
}
