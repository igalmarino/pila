//! Limits on the sizes and places clients give their surfaces.
//!
//! Every number a client sends about where a surface is and how big it is
//! (buffer sizes, viewports, subsurface positions, window geometry,
//! layer-shell sizes and margins, popup positioners) must stay within
//! `MAX_EXTENT` logical px: far more than any screen, and far from where
//! adding a position to a size overflows. Past it the client gets a protocol
//! error. Checking here, before a commit applies, keeps the numbers out of all
//! of Pila's layout and drawing code and of Smithay's (bounding boxes, popup
//! placement), which no guard at each sum could reach.

use smithay::{
    backend::renderer::buffer_dimensions,
    reexports::wayland_server::{protocol::wl_surface, Resource},
    utils::{Logical, Point, Rectangle, Size},
    wayland::{
        compositor::{
            get_children, get_parent, with_surface_tree_downward, BufferAssignment,
            SubsurfaceCachedState, SurfaceAttributes, SurfaceData, TraversalAction,
            SUBSURFACE_ROLE,
        },
        shell::{
            wlr_layer::{ExclusiveZone, LayerSurfaceCachedState, LAYER_SURFACE_ROLE},
            xdg::{PositionerState, SurfaceCachedState, XDG_POPUP_ROLE, XDG_TOPLEVEL_ROLE},
        },
        viewporter::ViewportCachedState,
    },
    xwayland::XWaylandClientData,
};
use tracing::warn;

/// The largest size, and the farthest position from the root of its surface
/// tree, a client may give a surface, in logical px (buffers: in pixels).
pub const MAX_EXTENT: i32 = 32768;

/// The most levels of subsurfaces under a root surface, and the most
/// subsurfaces in its tree: far more than any app uses (a few, a few dozen
/// in a browser). Applying a commit down a chain takes time that grows with
/// its depth's cube, and a commit of a tree with its count's square: a
/// thousand levels froze the desktop for seconds.
pub const MAX_SUBSURFACE_DEPTH: usize = 32;
pub const MAX_SUBSURFACES: usize = 256;

/// A new subsurface of `parent`: past `MAX_SUBSURFACE_DEPTH` or
/// `MAX_SUBSURFACES` in its tree, the client gets a protocol error.
pub fn check_new_subsurface(surface: &wl_surface::WlSurface, parent: &wl_surface::WlSurface) {
    // The levels the new subsurface brings with it (a chain can be built
    // from the bottom up and put on a window at the end), then those above.
    let mut depth = subtree_levels(surface);
    if depth > MAX_SUBSURFACE_DEPTH {
        return refuse(
            surface,
            format!("a surface tree deeper than {MAX_SUBSURFACE_DEPTH} levels"),
        );
    }
    let mut root = parent.clone();
    while let Some(up) = get_parent(&root) {
        depth += 1;
        if depth > MAX_SUBSURFACE_DEPTH {
            return refuse(
                surface,
                format!("a surface tree deeper than {MAX_SUBSURFACE_DEPTH} levels"),
            );
        }
        root = up;
    }
    let count = std::cell::Cell::new(0usize);
    with_surface_tree_downward(
        &root,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, _, _| count.set(count.get() + 1),
        |_, _, _| count.get() <= MAX_SUBSURFACES + 1,
    );
    // The root counts as one of its own tree.
    if count.get() > MAX_SUBSURFACES + 1 {
        refuse(
            surface,
            format!("a surface tree of more than {MAX_SUBSURFACES} subsurfaces"),
        );
    }
}

/// The levels of `surface`'s tree, itself one: stops counting past
/// `MAX_SUBSURFACE_DEPTH`, as no deeper tree got in.
fn subtree_levels(surface: &wl_surface::WlSurface) -> usize {
    let mut deepest = 0;
    let mut stack = vec![(surface.clone(), 1)];
    while let Some((surface, level)) = stack.pop() {
        deepest = deepest.max(level);
        if level <= MAX_SUBSURFACE_DEPTH {
            stack.extend(get_children(&surface).into_iter().map(|c| (c, level + 1)));
        }
    }
    deepest
}

pub fn position_ok(x: i64, y: i64) -> bool {
    let range = -(MAX_EXTENT as i64)..=MAX_EXTENT as i64;
    range.contains(&x) && range.contains(&y)
}

pub fn size_ok(w: i32, h: i32) -> bool {
    (0..=MAX_EXTENT).contains(&w) && (0..=MAX_EXTENT).contains(&h)
}

/// A rectangle a client gives that the protocol lets be anything (a text
/// cursor's), brought within the limits: its place within ±`MAX_EXTENT`,
/// its size within `0..=MAX_EXTENT`.
pub fn clamp_rect(rect: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let place = |v: i32| v.clamp(-MAX_EXTENT, MAX_EXTENT);
    let size = |v: i32| v.clamp(0, MAX_EXTENT);
    Rectangle::new(
        (place(rect.loc.x), place(rect.loc.y)).into(),
        (size(rect.size.w), size(rect.size.h)).into(),
    )
}

fn past(what: &str, value: impl std::fmt::Debug) -> String {
    format!("{what} {value:?} is past the limit of {MAX_EXTENT} px")
}

/// Called before a commit of `surface` applies: checks the pending state of
/// its whole surface tree (a parent's commit applies its synchronized
/// subsurfaces' positions without their own commit). What's past the limit
/// is a protocol error, and is clamped or dropped so that what applies
/// before the client is gone is within it.
pub fn check_commit(surface: &wl_surface::WlSurface) {
    let root = crate::redraw::root_surface(surface);
    let errors = std::cell::RefCell::new(Vec::new());
    // Where each surface will be once all that's pending applies, and how far
    // it may be on the way: a subsurface's place applies on its parent's
    // commit, so this commit may apply a child's place while its parent
    // stays where it is, or the other way round. Each level counts the
    // farther of its place now and its place pending.
    with_surface_tree_downward(
        &root,
        (Point::<i64, Logical>::from((0, 0)), (0i64, 0i64)),
        |surface, states, (parent_loc, parent_reach)| {
            let (mut loc, mut reach) = (*parent_loc, *parent_reach);
            if states.role == Some(SUBSURFACE_ROLE) && surface != &root {
                let mut cached = states.cached_state.get::<SubsurfaceCachedState>();
                let now = cached.current().location;
                let pending = cached.pending();
                loc += Point::from((pending.location.x as i64, pending.location.y as i64));
                let farther =
                    |now: i32, pending: i32| (now as i64).abs().max((pending as i64).abs());
                reach.0 += farther(now.x, pending.location.x);
                reach.1 += farther(now.y, pending.location.y);
                let err = if !position_ok(loc.x, loc.y) {
                    Some(past("a subsurface at", (loc.x, loc.y)))
                } else if !position_ok(reach.0, reach.1) {
                    Some(past("a subsurface as far as", reach))
                } else {
                    None
                };
                if let Some(err) = err {
                    errors.borrow_mut().push((surface.clone(), err));
                    // At its parent's place, it's as far as its parent.
                    pending.location = (0, 0).into();
                    (loc, reach) = (*parent_loc, *parent_reach);
                }
            }
            TraversalAction::DoChildren((loc, reach))
        },
        |surface, states, _| {
            if let Some(err) = check_surface(states) {
                errors.borrow_mut().push((surface.clone(), err));
            }
        },
        |_, _, _| true,
    );
    for (surface, err) in errors.into_inner() {
        refuse(&surface, err);
    }
}

/// A protocol error for what's past the limit (it ends the client). Not for
/// Xwayland, one client for every X11 app: a window its app makes too large
/// isn't drawn (what's past the limit was dropped), and the others go on.
pub fn refuse(surface: &wl_surface::WlSurface, err: String) {
    warn!(surface = surface.id().protocol_id(), "{err}");
    let xwayland = surface
        .client()
        .is_some_and(|client| client.get_data::<XWaylandClientData>().is_some());
    if xwayland {
        return;
    }
    surface.post_error(wl_surface::Error::InvalidSize, err);
}

/// The pending state of one surface, without its place in the tree.
fn check_surface(states: &SurfaceData) -> Option<String> {
    let mut error = None;
    {
        let mut cached = states.cached_state.get::<SurfaceAttributes>();
        let pending = cached.pending();
        if let Some(BufferAssignment::NewBuffer(buffer)) = &pending.buffer {
            if let Some(size) = buffer_dimensions(buffer).filter(|s| !size_ok(s.w, s.h)) {
                error.get_or_insert(past("a buffer of", (size.w, size.h)));
                pending.buffer = Some(BufferAssignment::Removed);
            }
        }
        if let Some(delta) = pending
            .buffer_delta
            .filter(|d| !position_ok(d.x.into(), d.y.into()))
        {
            error.get_or_insert(past("a buffer offset of", (delta.x, delta.y)));
            pending.buffer_delta = None;
        }
    }
    if states.cached_state.has::<ViewportCachedState>() {
        let mut cached = states.cached_state.get::<ViewportCachedState>();
        let pending = cached.pending();
        if let Some(dst) = pending.dst.filter(|d| !size_ok(d.w, d.h)) {
            error.get_or_insert(past("a viewport of", (dst.w, dst.h)));
            pending.dst = None;
        }
    }
    match states.role {
        Some(XDG_TOPLEVEL_ROLE) | Some(XDG_POPUP_ROLE) => {
            let mut cached = states.cached_state.get::<SurfaceCachedState>();
            let pending = cached.pending();
            if let Some(geo) = pending.geometry.filter(|g| {
                !position_ok(g.loc.x.into(), g.loc.y.into()) || !size_ok(g.size.w, g.size.h)
            }) {
                error.get_or_insert(past("a window geometry of", geo));
                pending.geometry = None;
            }
            // Not errors: a large maximum can mean "no limit".
            pending.min_size = clamp_size(pending.min_size);
            pending.max_size = clamp_size(pending.max_size);
        }
        Some(LAYER_SURFACE_ROLE) => {
            let mut cached = states.cached_state.get::<LayerSurfaceCachedState>();
            let pending = cached.pending();
            // Sent as u32: past i32::MAX it reads as negative.
            if !size_ok(pending.size.w, pending.size.h) {
                error.get_or_insert(past("a layer surface of", pending.size));
                pending.size = (0, 0).into();
            }
            let m = pending.margin;
            if ![m.top, m.right, m.bottom, m.left]
                .iter()
                .all(|&v| position_ok(v.into(), 0))
            {
                error.get_or_insert(past("a margin of", (m.top, m.right, m.bottom, m.left)));
                pending.margin = Default::default();
            }
            if let ExclusiveZone::Exclusive(zone) = pending.exclusive_zone {
                if zone > MAX_EXTENT as u32 {
                    error.get_or_insert(past("an exclusive zone of", zone));
                    pending.exclusive_zone = ExclusiveZone::Neutral;
                }
            }
        }
        _ => {}
    }
    error
}

fn clamp_size(size: Size<i32, Logical>) -> Size<i32, Logical> {
    (size.w.clamp(0, MAX_EXTENT), size.h.clamp(0, MAX_EXTENT)).into()
}

/// A popup's positioner, which Pila applies as the popup is made or moved,
/// not at a commit: its sizes and places within the limit, else the error.
pub fn check_positioner(positioner: &PositionerState) -> Result<(), String> {
    let size = positioner.rect_size;
    let rect = positioner.anchor_rect;
    let offset = positioner.offset;
    let parent = positioner.parent_size.unwrap_or_default();
    if !size_ok(size.w, size.h) || !size_ok(parent.w, parent.h) {
        return Err(past("a popup of", size));
    }
    if !position_ok(rect.loc.x.into(), rect.loc.y.into()) || !size_ok(rect.size.w, rect.size.h) {
        return Err(past("an anchor rectangle of", rect));
    }
    if !position_ok(offset.x.into(), offset.y.into()) {
        return Err(past("a popup offset of", offset));
    }
    Ok(())
}
