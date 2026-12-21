//! zwp_pointer_constraints_v1: games and 3D apps lock the pointer in place
//! (and read relative motion) or confine it to a surface region.
//!
//! A constraint only activates while the pointer is over its surface (inside
//! the constraint's region) *and* the surface's window has keyboard focus,
//! so an unfocused client can't trap the pointer; moving keyboard focus away
//! (Mod+Tab, clicking elsewhere, locking the session) releases it.
//!
//! Nested, winit only reports absolute positions: relative motion is derived
//! from the host pointer's movement, a locked pointer keeps pila's pointer in
//! place while the host pointer still moves (until it leaves the window), and
//! a confined pointer stops at the region's edge (`confined_motion`).

use smithay::{
    desktop::WindowSurfaceType,
    input::pointer::PointerHandle,
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource},
    utils::{Logical, Point, Rectangle},
    wayland::{
        compositor::RegionAttributes,
        pointer_constraints::{
            with_pointer_constraint, ConstraintRemove, PointerConstraint, PointerConstraintsHandler,
        },
        seat::WaylandFocus,
        shell::wlr_layer::Layer,
    },
};

use crate::{redraw::root_surface, Pila};

/// What the active constraint (if any) allows for the next pointer motion.
pub enum Constraint {
    None,
    Locked,
    /// Motion must stay on the surface, and inside the region if there's one
    /// (surface-local coordinates).
    Confined(Option<RegionAttributes>),
}

/// Whether the surface-local point `local` is in the constraint's region.
fn in_region(region: Option<&RegionAttributes>, local: Point<f64, Logical>) -> bool {
    region.is_none_or(|region| region.contains(local.to_i32_round()))
}

impl Pila {
    /// The surface under `pos` that a constraint can be on: `surface_under`,
    /// except that over one of a window's popups (a menu the constrained
    /// client opened) it's the window's own surface beneath the popup, so a
    /// confinement neither stops at the popup nor ends on it.
    pub fn constraint_surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        self.constraint_surface_of(self.surface_under(pos), pos)
    }

    /// `constraint_surface_under` from what `surface_under(pos)` found
    /// already (the motion path has it: one hit test fewer per motion).
    pub fn constraint_surface_of(
        &self,
        found: Option<(WlSurface, Point<f64, Logical>)>,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let (surface, origin) = found?;
        let Some(root) = self.popup_root(&surface) else {
            return Some((surface, origin));
        };
        let window = self
            .space
            .elements()
            .find(|w| w.wl_surface().is_some_and(|s| *s == root))?;
        let render_loc = self.space.element_location(window)? - window.geometry().loc;
        window
            .surface_under(
                pos - render_loc.to_f64(),
                WindowSurfaceType::TOPLEVEL | WindowSurfaceType::SUBSURFACE,
            )
            .map(|(surface, origin)| (surface, (origin + render_loc).to_f64()))
    }

    /// The active constraint on `surface` (origin `origin`), with the
    /// pointer at `pos`.
    pub fn active_constraint(
        &self,
        surface: &WlSurface,
        origin: Point<f64, Logical>,
        pos: Point<f64, Logical>,
    ) -> Constraint {
        let Some(pointer) = self.seat.get_pointer() else {
            return Constraint::None;
        };
        with_pointer_constraint(surface, &pointer, |constraint| match constraint {
            Some(constraint)
                if constraint.is_active() && in_region(constraint.region(), pos - origin) =>
            {
                match &*constraint {
                    PointerConstraint::Locked(_) => Constraint::Locked,
                    PointerConstraint::Confined(confined) => {
                        Constraint::Confined(confined.region().cloned())
                    }
                }
            }
            _ => Constraint::None,
        })
    }

    /// Activate the constraint of the surface under the pointer (`surface`,
    /// origin `origin`, pointer at `pos`), if its window has keyboard focus.
    pub fn maybe_activate_constraint(
        &mut self,
        surface: &WlSurface,
        origin: Point<f64, Logical>,
        pos: Point<f64, Logical>,
    ) {
        if self.is_locked() || !self.has_keyboard_focus(&root_surface(surface)) {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let activated = with_pointer_constraint(surface, &pointer, |constraint| match constraint {
            Some(constraint)
                if !constraint.is_active() && in_region(constraint.region(), pos - origin) =>
            {
                constraint.activate();
                true
            }
            _ => false,
        });
        if !activated {
            return;
        }
        // One constraint is active at a time: the one before (the window's
        // own, with a subsurface of it now under the pointer) is let go, not
        // left active with Pila no longer holding the pointer to it.
        let before = self.input.constrained.replace(surface.clone());
        if let Some(before) = before.filter(|b| b != surface && b.is_alive()) {
            with_pointer_constraint(&before, &pointer, |constraint| {
                if let Some(constraint) = constraint.filter(|c| c.is_active()) {
                    constraint.deactivate();
                }
            });
        }
    }

    /// Release any active pointer constraint (focus left, the overview or a
    /// modal panel opened).
    pub fn release_constraint(&mut self) {
        let Some(surface) = self.input.constrained.take() else {
            return;
        };
        if !surface.is_alive() {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        with_pointer_constraint(&surface, &pointer, |constraint| {
            if let Some(constraint) = constraint.filter(|c| c.is_active()) {
                constraint.deactivate();
            }
        });
    }

    /// Release the active constraint when keyboard focus moves to `focused`,
    /// unless that's still the constrained surface's window (or its menu).
    pub fn release_constraint_for_focus(&mut self, focused: Option<&WlSurface>) {
        let Some(surface) = self.input.constrained.as_ref() else {
            return;
        };
        let focused_root = focused.map(|f| self.popup_root(f).unwrap_or_else(|| f.clone()));
        if surface.is_alive() && focused_root.as_ref() == Some(&root_surface(surface)) {
            return;
        }
        self.release_constraint();
    }

    /// Where a pointer confined to `surface` (origin `origin`, inside
    /// `region` if there's one) at `from` goes for a motion to `to`: there
    /// if that stays inside, else as far as the edge on the way, then along
    /// the edge with what's left of each axis (a game scrolling at the
    /// screen's edge gets there). Found by bisection, as the region may be
    /// any shape; `from` is inside (the constraint is active there).
    pub fn confined_motion(
        &self,
        surface: &WlSurface,
        origin: Point<f64, Logical>,
        region: Option<&RegionAttributes>,
        from: Point<f64, Logical>,
        to: Point<f64, Logical>,
    ) -> Point<f64, Logical> {
        let inside = |p: Point<f64, Logical>| {
            self.constraint_surface_under(p)
                .is_some_and(|(under, _)| under == *surface)
                && in_region(region, p - origin)
        };
        if inside(to) {
            return to;
        }
        // A rectangle (the surface, or a region of one rectangle in it, as
        // games ask): the bisection below would find `to` clamped to it, axis
        // by axis; checked once, instead of some sixty hit tests per motion
        // while the pointer pushes against the edge. Covered, or another shape:
        // the bisection.
        if let Some(clamped) = self.clamped_into(surface, origin, region, to) {
            if inside(clamped) {
                return clamped;
            }
        }
        // The farthest point from `a` toward `b` that's inside, within a
        // sixty-fourth of a pixel on a whole screen's way.
        let farthest = |a: Point<f64, Logical>, b: Point<f64, Logical>| {
            if inside(b) {
                return b;
            }
            let (mut inside_t, mut outside_t) = (0.0, 1.0);
            for _ in 0..18 {
                let t = (inside_t + outside_t) / 2.0;
                if inside(a + (b - a).upscale(t)) {
                    inside_t = t;
                } else {
                    outside_t = t;
                }
            }
            a + (b - a).upscale(inside_t)
        };
        let edge = farthest(from, to);
        let along_x = farthest(edge, Point::from((to.x, edge.y)));
        farthest(along_x, Point::from((along_x.x, to.y)))
    }

    /// `to` clamped into what `surface` (at `origin`) shows, within
    /// `region` if it's one rectangle; `None` for a region of another shape.
    fn clamped_into(
        &self,
        surface: &WlSurface,
        origin: Point<f64, Logical>,
        region: Option<&RegionAttributes>,
        to: Point<f64, Logical>,
    ) -> Option<Point<f64, Logical>> {
        use smithay::wayland::compositor::RectangleKind;
        let (_, shown) = self.surface_origin(surface)?;
        let area = match region.map(|r| r.rects.as_slice()) {
            None => shown,
            Some([(RectangleKind::Add, rect)]) => rect.intersection(shown)?,
            Some(_) => return None,
        };
        if area.is_empty() {
            return None;
        }
        // Just inside the far edges, as close as the bisection gets.
        let clamp = |v: f64, start: i32, len: i32| {
            v.clamp(f64::from(start), f64::from(start + len) - 1.0 / 64.0)
        };
        let local = to - origin;
        Some(
            origin
                + Point::from((
                    clamp(local.x, area.loc.x, area.size.w),
                    clamp(local.y, area.loc.y, area.size.h),
                )),
        )
    }

    /// Where the pointer at `pos` goes back to when the surface whose
    /// constraint is active no longer is under it (its window shrank away:
    /// a game left fullscreen): the nearest point of what the surface shows
    /// (in the constraint's region: its first rectangle there), so it isn't
    /// left free while the client believes it's held. `None` while it's
    /// still on it, or during one of Pila's own grabs or panels.
    pub fn pull_into_constraint(&self, pos: Point<f64, Logical>) -> Option<Point<f64, Logical>> {
        if self.is_locked() || self.modal_panel_open() || self.overview_open() {
            return None;
        }
        let surface = self.input.constrained.clone().filter(|s| s.is_alive())?;
        let pointer = self.seat.get_pointer()?;
        if pointer.is_grabbed() {
            return None;
        }
        let region = with_pointer_constraint(&surface, &pointer, |constraint| {
            constraint
                .filter(|c| c.is_active())
                .map(|c| c.region().cloned())
        })?;
        let (origin, shown) = self.surface_origin(&surface)?;
        let on_it = self
            .constraint_surface_under(pos)
            .is_some_and(|(under, _)| under == surface);
        if on_it && in_region(region.as_ref(), pos - origin) {
            return None;
        }
        let area = region
            .as_ref()
            .and_then(|region| {
                region.rects.iter().find_map(|(kind, rect)| {
                    matches!(kind, smithay::wayland::compositor::RectangleKind::Add)
                        .then(|| rect.intersection(shown))
                        .flatten()
                })
            })
            .unwrap_or(shown);
        if area.is_empty() {
            return None;
        }
        let local = pos - origin;
        let clamp =
            |v: f64, start: i32, len: i32| v.clamp(start as f64, (start + len) as f64 - 1.0);
        Some(
            origin
                + Point::from((
                    clamp(local.x, area.loc.x, area.size.w),
                    clamp(local.y, area.loc.y, area.size.h),
                )),
        )
    }

    /// Global origin of a window's or layer surface's main surface, and
    /// the part of it that's shown (surface-local: a window's geometry, a
    /// layer surface's size); of a subsurface of one (a game's drawing area),
    /// its place in its tree's and its size.
    pub(crate) fn surface_origin(
        &self,
        surface: &WlSurface,
    ) -> Option<(Point<f64, Logical>, Rectangle<i32, Logical>)> {
        use smithay::wayland::compositor::{get_parent, with_states, SubsurfaceCachedState};
        if get_parent(surface).is_some() {
            let mut offset = Point::<i32, Logical>::from((0, 0));
            let mut at = surface.clone();
            while let Some(parent) = get_parent(&at) {
                offset += with_states(&at, |states| {
                    states
                        .cached_state
                        .get::<SubsurfaceCachedState>()
                        .current()
                        .location
                });
                at = parent;
            }
            let (root, _) = self.surface_origin(&at)?;
            let size =
                smithay::backend::renderer::utils::with_renderer_surface_state(surface, |state| {
                    state.surface_size()
                })
                .flatten()?;
            return Some((root + offset.to_f64(), Rectangle::from_size(size)));
        }
        let window = self
            .space
            .elements()
            .find(|w| w.wl_surface().is_some_and(|s| *s == *surface));
        if let Some(window) = window {
            let geometry = window.geometry();
            let loc = self.space.element_location(window)? - geometry.loc;
            return Some((loc.to_f64(), geometry));
        }
        let (layer, loc) = self
            .layer_surfaces(&[Layer::Overlay, Layer::Top, Layer::Bottom, Layer::Background])
            .into_iter()
            .find(|(layer, _)| layer.wl_surface() == surface)?;
        let size = layer.bbox().size;
        Some((loc.to_f64(), Rectangle::from_size(size)))
    }
}

impl PointerConstraintsHandler for Pila {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        // Not while one of Pila's grabs (a move, a resize, a menu) has the
        // pointer: the next motion after it activates it, as motions do. A
        // button held on the surface (Smithay's click grab: a browser locking
        // the pointer on a press) is no such grab.
        if crate::grabs::pilas_grab(pointer) {
            return;
        }
        // Activate right away if the pointer is already over the surface.
        let pos = pointer.current_location();
        if let Some((under, origin)) = self.surface_under(pos) {
            if under == *surface {
                self.maybe_activate_constraint(surface, origin, pos);
            }
        }
    }

    fn remove_constraint(
        &mut self,
        surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        _removed: ConstraintRemove,
    ) {
        // The client let go (Xwayland, once a game shows its cursor again):
        // nothing is constrained any more.
        if self.input.constrained.as_ref() == Some(surface) {
            self.input.constrained = None;
        }
    }

    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        // A locked client draws its own cursor; keep pila's pointer where the
        // client says it is, so unlocking doesn't jump. (Nested, the next host
        // motion moves it back to the host pointer anyway.) The hint is kept
        // on the surface: a client can't send the pointer elsewhere.
        let active =
            with_pointer_constraint(surface, pointer, |c| c.is_some_and(|c| c.is_active()));
        if let (true, Some((origin, shown))) = (active, self.surface_origin(surface)) {
            if shown.is_empty() {
                return;
            }
            let min = shown.loc.to_f64();
            let max = (shown.loc + shown.size.to_point()).to_f64() - Point::from((1.0, 1.0));
            let clamped = Point::from((
                location.x.clamp(min.x, max.x),
                location.y.clamp(min.y, max.y),
            ));
            pointer.set_location(origin + clamped);
        }
    }
}
