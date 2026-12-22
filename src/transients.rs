//! Transient windows: a dialog set on its parent with
//! `xdg_toplevel.set_parent` (or xdg-foreign's `set_parent_of`) or, on X11,
//! `WM_TRANSIENT_FOR` (set on the group's leader or the root: on the
//! group's main windows). A window and its descendants are a family: children
//! stay above their parent in the `Space`'s stacking order, and the family
//! minimizes and changes workspace together. A modal child (xdg-dialog's
//! `set_modal`, X11's `_NET_WM_STATE_MODAL`, set before mapping or asked for
//! after) takes the focus whenever its parent would get it; the client keeps
//! blocking its own widgets, pila neither blocks the pointer over the parent
//! nor dims it.
//!
//! Smithay's `Space::map_element` puts the window on top, so whatever moves
//! a mapped window then calls `keep_transients_above`.
//!
//! X11 can make cycles of `WM_TRANSIENT_FOR`, so walks remember where they
//! have been instead of trusting the relation to be a tree.

use smithay::{
    desktop::Window,
    wayland::{
        compositor::with_states,
        shell::xdg::{
            dialog::{ToplevelDialogHint, XdgDialogHandler},
            ToplevelSurface, XdgToplevelSurfaceData,
        },
    },
};

use crate::{sync::Locked, workspaces::is_override_redirect, Pila};

/// The window a dialog was set on when it last got the focus
/// (`Pila::remember_parent`): a portal's dialog, set on an app's window
/// through xdg-foreign, loses that link (its imported object destroyed)
/// before it closes.
#[derive(Default)]
struct ParentWhenFocused(std::cell::RefCell<Option<Window>>);

/// Whether `window` asked to be modal.
fn is_modal(window: &Window) -> bool {
    if let Some(x11) = window.x11_surface() {
        return x11.is_modal();
    }
    window.toplevel().is_some_and(|toplevel| {
        with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .is_some_and(|data| data.locked().dialog_hint == ToplevelDialogHint::Modal)
        })
    })
}

impl XdgDialogHandler for Pila {
    fn dialog_hint_changed(&mut self, toplevel: ToplevelSurface, hint: ToplevelDialogHint) {
        if let Some(window) = self.window_for_surface(toplevel.wl_surface()) {
            self.modal_changed(&window, hint == ToplevelDialogHint::Modal);
        }
    }
}

impl Pila {
    /// After `window` turned modal or stopped being so: a dialog turning
    /// modal takes the focus from its parent.
    pub fn modal_changed(&mut self, window: &Window, is_modal: bool) {
        let parent = self.transient_parent(window);
        if is_modal && parent.is_some() && parent == self.focused_window() {
            self.focus_window(parent, smithay::utils::SERIAL_COUNTER.next_serial());
        }
    }

    /// Who gets the focus when `window` should: its topmost modal child on
    /// screen, that one's if it has one, and so on; else `window` itself.
    pub fn focus_redirect(&self, window: Window) -> Window {
        let mut seen = Vec::new();
        let mut current = window;
        loop {
            let modal = self
                .transient_children(&current)
                .into_iter()
                .rev()
                .find(|w| {
                    // (`transient_children` leaves out `current` itself.)
                    is_modal(w) && self.space.element_location(w).is_some() && !seen.contains(w)
                });
            match modal {
                Some(modal) => seen.push(std::mem::replace(&mut current, modal)),
                None => return current,
            }
        }
    }

    /// Whether `window` is a modal dialog that goes with its parent
    /// (`modal_root`): no place of its own in the overview or Mod+Tab.
    pub(crate) fn goes_with_parent(&self, window: &Window) -> bool {
        is_modal(window) && self.modal_root(window) != *window
    }

    /// Managed windows, on the `Space` (back to front) or off it.
    fn managed_windows(&self) -> impl Iterator<Item = &Window> {
        self.all_windows().filter(|w| !is_override_redirect(w))
    }

    /// Whether `parent` is the window `child` is set on.
    fn is_parent_of(&self, parent: &Window, child: &Window) -> bool {
        if parent == child {
            return false;
        }
        if let Some(x11) = child.x11_surface() {
            let (Some(set_on), Some(parent_x11)) = (x11.is_transient_for(), parent.x11_surface())
            else {
                return false;
            };
            if x11.is_override_redirect() {
                return false;
            }
            if set_on == parent_x11.window_id() {
                return true;
            }
            // A group transient: set on a window that isn't managed (the
            // group's leader, never mapped, as Qt does for a dialog without a
            // parent; or the root), it belongs to the group's windows that
            // aren't transient themselves (ICCCM's WM_HINTS window_group).
            let group = |w: &smithay::xwayland::X11Surface| w.hints().and_then(|h| h.window_group);
            return group(x11).is_some()
                && group(parent_x11) == group(x11)
                && parent_x11.is_transient_for().is_none()
                && !self
                    .managed_windows()
                    .any(|w| w.x11_surface().is_some_and(|w| w.window_id() == set_on));
        }
        match (child.toplevel().and_then(|t| t.parent()), parent.toplevel()) {
            (Some(surface), Some(toplevel)) => surface == *toplevel.wl_surface(),
            _ => false,
        }
    }

    /// The window `window` is set on, if that one is managed (for an X11
    /// group transient, the first of its group's main windows).
    pub fn transient_parent(&self, window: &Window) -> Option<Window> {
        self.managed_windows()
            .find(|w| self.is_parent_of(w, window))
            .cloned()
    }

    /// `window` gets the focus: the window it's set on now, if any, is kept
    /// for `closing_parent`.
    pub(crate) fn remember_parent(&self, window: &Window) {
        let parent = self.transient_parent(window);
        let kept = window.user_data().get_or_insert(ParentWhenFocused::default);
        *kept.0.borrow_mut() = parent;
    }

    /// The window `window`, closing or unmapped, was set on: now, or else
    /// when it last had the focus (`remember_parent`).
    pub(crate) fn closing_parent(&self, window: &Window) -> Option<Window> {
        self.transient_parent(window).or_else(|| {
            window
                .user_data()
                .get::<ParentWhenFocused>()
                .and_then(|kept| kept.0.borrow().clone())
                .filter(|parent| parent != window)
        })
    }

    /// `window` closed or unmapped by its app: forgotten and taken off the
    /// screen, with its close animation if `animate`. Returns the window it
    /// was set on (`closing_parent`), for `focus_after_closing`.
    pub(crate) fn take_closed_window(&mut self, window: &Window, animate: bool) -> Option<Window> {
        let parent = self.closing_parent(window);
        self.forget_window(window);
        if animate {
            self.animate_close(window);
        }
        self.unmap_window(window);
        parent
    }

    /// The windows set on `window`, back to front.
    pub fn transient_children(&self, window: &Window) -> Vec<Window> {
        self.managed_windows()
            .filter(|w| self.is_parent_of(window, w))
            .cloned()
            .collect()
    }

    /// The window a modal dialog blocks, up through modal dialogs of modal
    /// dialogs; `window` itself if it isn't a modal one.
    pub(crate) fn modal_root(&self, window: &Window) -> Window {
        self.modal_root_where(window, |_| true)
    }

    /// `modal_root`, going up only onto the windows `onto` accepts.
    pub(crate) fn modal_root_where(
        &self,
        window: &Window,
        onto: impl Fn(&Window) -> bool,
    ) -> Window {
        let mut current = window.clone();
        let mut seen = vec![current.clone()];
        while is_modal(&current) {
            let Some(parent) = self.transient_parent(&current) else {
                break;
            };
            if seen.contains(&parent) || !onto(&parent) {
                break;
            }
            seen.push(parent.clone());
            current = parent;
        }
        current
    }

    /// `window`'s ancestors, nearest first.
    fn transient_ancestors(&self, window: &Window) -> Vec<Window> {
        let mut ancestors: Vec<Window> = Vec::new();
        let mut current = window.clone();
        while let Some(parent) = self.transient_parent(&current) {
            if parent == *window || ancestors.contains(&parent) {
                break;
            }
            ancestors.push(parent.clone());
            current = parent;
        }
        ancestors
    }

    /// `root` and its descendants, each before its children. Children keep
    /// their order, except that the one leading to `path` goes last.
    fn descendants_in_order(&self, root: &Window, path: &[Window], out: &mut Vec<Window>) {
        if out.contains(root) {
            return;
        }
        out.push(root.clone());
        let children = self.transient_children(root);
        let (leading, others): (Vec<_>, Vec<_>) =
            children.into_iter().partition(|w| path.contains(w));
        for child in others.iter().chain(&leading) {
            self.descendants_in_order(child, path, out);
        }
    }

    /// `window`'s family, each window before its children, ending as high
    /// as it can with `window`'s own line.
    pub fn transient_family(&self, window: &Window) -> Vec<Window> {
        let mut path = self.transient_ancestors(window);
        let root = path.last().cloned().unwrap_or_else(|| window.clone());
        path.push(window.clone());
        let mut family = Vec::new();
        self.descendants_in_order(&root, &path, &mut family);
        family
    }

    /// Put `windows` on top, in order, in X's stacking order too
    /// (`raise_window`).
    pub(crate) fn raise_in_order(&mut self, windows: &[Window]) {
        for window in windows {
            self.raise_window(window);
        }
    }

    /// Raise `window` with its family, and make it the active window. Its
    /// children stay above it even though it has the focus.
    pub fn raise_family(&mut self, window: &Window) {
        let family = self.transient_family(window);
        self.raise_in_order(&family);
        // Active first: an active fullscreen window stays above the windows
        // kept on top (`kept_on_top`).
        for w in self.space.elements() {
            w.set_activated(w == window);
        }
        self.keep_on_top();
    }

    /// Put `window`'s descendants back above it, after it was raised alone.
    /// Nothing for a window without children, the usual case.
    pub fn keep_transients_above(&mut self, window: &Window) {
        let mut descendants = Vec::new();
        self.descendants_in_order(window, &[], &mut descendants);
        if descendants.len() > 1 {
            self.raise_in_order(&descendants[1..]);
        }
        self.keep_on_top();
    }

    /// `window` was set on another window, or on none: if that left it
    /// below its new parent, it comes above, without taking the focus.
    pub fn transient_parent_changed(&mut self, window: &Window) {
        let Some(parent) = self.transient_parent(window) else {
            return;
        };
        // It takes its new parent's marks, keeping its own.
        self.mark_new_window(
            window,
            crate::stacking::is_always_on_top(window),
            crate::stacking::is_on_all_workspaces(window),
        );
        if crate::stacking::is_on_all_workspaces(window) {
            self.unpark_all_workspaces_windows();
        }
        if crate::stacking::is_always_on_top(window) {
            self.keep_on_top();
        }
        let position = |w: &Window, space: &smithay::desktop::Space<Window>| {
            space.elements().position(|e| e == w)
        };
        if let (Some(child_at), Some(parent_at)) = (
            position(window, &self.space),
            position(&parent, &self.space),
        ) {
            if child_at < parent_at {
                self.raise_in_order(std::slice::from_ref(window));
                self.keep_transients_above(window);
                self.refresh_pointer_focus();
            }
        }
        if is_modal(window) && self.space.element_location(window).is_some() {
            if let Some(focused) = self.focused_window() {
                if self.focus_redirect(focused.clone()) != focused {
                    self.focus_window(Some(focused), smithay::utils::SERIAL_COUNTER.next_serial());
                }
            }
        }
    }
}
