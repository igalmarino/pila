//! The work area X11 apps see (`_NET_WORKAREA` on the root window): what
//! panels leave of the outputs, so Wine, Qt (`availableGeometry`) and Java
//! maximize and open menus clear of a panel.
//!
//! EWMH gives one rectangle for the whole screen: the box around the
//! outputs, each side brought in by the usable areas of the outputs along
//! it (a panel on an inner edge between two outputs leaves it as it is).
//! Told when Xwayland starts, when an exclusive zone changes
//! (`refit_to_usable_area`) and when the outputs do (`refresh_output_heads`),
//! from an X client of Pila's own on a thread, as `x11_primary.rs` does.
//! A newer area supersedes a thread that hasn't written yet (`Ask`).

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use smithay::utils::{Logical, Rectangle};
use tracing::debug;
use x11rb::{
    connection::Connection as _,
    protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode},
    wrapper::ConnectionExt as _,
};

use crate::state::Pila;

/// Which area a thread writes: the latest one asked for, else it gives up.
#[derive(Debug, Default)]
pub struct Ask(Arc<AtomicU64>);

type Rect = Rectangle<i32, Logical>;

/// The work area of outputs given as (whole, usable) rectangles, in X's
/// root coordinates (from 0: what lies left of or above them X can't
/// show); `None` without outputs.
pub fn workarea(outputs: &[(Rect, Rect)]) -> Option<Rect> {
    let left = outputs.iter().map(|(o, _)| o.loc.x).min()?.max(0);
    let top = outputs.iter().map(|(o, _)| o.loc.y).min()?.max(0);
    let right = outputs
        .iter()
        .map(|(o, _)| o.loc.x + o.size.w)
        .max()?
        .max(0);
    let bottom = outputs
        .iter()
        .map(|(o, _)| o.loc.y + o.size.h)
        .max()?
        .max(0);
    let (mut x1, mut y1, mut x2, mut y2) = (left, top, right, bottom);
    for (whole, usable) in outputs {
        if whole.loc.x <= left {
            x1 = x1.max(usable.loc.x);
        }
        if whole.loc.y <= top {
            y1 = y1.max(usable.loc.y);
        }
        if whole.loc.x + whole.size.w >= right {
            x2 = x2.min(usable.loc.x + usable.size.w);
        }
        if whole.loc.y + whole.size.h >= bottom {
            y2 = y2.min(usable.loc.y + usable.size.h);
        }
    }
    Some(Rectangle::new(
        (x1, y1).into(),
        ((x2 - x1).max(0), (y2 - y1).max(0)).into(),
    ))
}

impl Pila {
    /// Tell X the work area, if Xwayland runs and it changed since X was
    /// last told.
    pub(crate) fn update_x11_workarea(&mut self) {
        let (Some(_), Some(reservation)) = (&self.xwayland.wm, &self.xwayland.reservation) else {
            return;
        };
        let display = reservation.display.display_number();
        let cookie = reservation.authority.cookie();
        let outputs: Vec<_> = self
            .space
            .outputs()
            .filter_map(|output| {
                Some((
                    self.output_area(output, false)?,
                    self.output_area(output, true)?,
                ))
            })
            .collect();
        // No outputs: X keeps the one it had until there are.
        let Some(area) = workarea(&outputs) else {
            return;
        };
        if self.xwayland.workarea == Some(area) {
            return;
        }
        self.xwayland.workarea = Some(area);
        let asks = self.xwayland.workarea_ask.0.clone();
        let ask = asks.fetch_add(1, Ordering::Relaxed) + 1;
        debug!(?area, "telling X11 apps the work area");
        self.off_loop(
            "pila-x11-workarea",
            move || {
                let still_asked = || asks.load(Ordering::Relaxed) == ask;
                set_workarea(display, &cookie, area, still_asked)
            },
            |_, result| {
                if let Err(err) = result {
                    debug!(%err, "couldn't set the work area for X11 apps");
                }
            },
        );
    }
}

/// Write `area` as the root window's `_NET_WORKAREA`, and list it in
/// `_NET_SUPPORTED` (GTK reads it only then), unless `still_asked` turned
/// false (a newer area). Blocks: run off the event loop.
fn set_workarea(
    display: u32,
    cookie: &[u8],
    area: Rect,
    still_asked: impl Fn() -> bool,
) -> Result<(), String> {
    let error = |err: &dyn std::fmt::Display| err.to_string();
    let (conn, screen) = crate::xauth::connect(display, cookie)?;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .ok_or("X has no such screen")?
        .root;
    let atom = |name: &str| -> Result<u32, String> {
        Ok(conn
            .intern_atom(false, name.as_bytes())
            .map_err(|e| error(&e))?
            .reply()
            .map_err(|e| error(&e))?
            .atom)
    };
    let (workarea, supported) = (atom("_NET_WORKAREA")?, atom("_NET_SUPPORTED")?);
    if !still_asked() {
        return Ok(());
    }
    let value = [area.loc.x, area.loc.y, area.size.w, area.size.h].map(|v| v.max(0) as u32);
    conn.change_property32(
        PropMode::REPLACE,
        root,
        workarea,
        AtomEnum::CARDINAL,
        &value,
    )
    .map_err(|e| error(&e))?;
    let listed = conn
        .get_property(false, root, supported, AtomEnum::ATOM, 0, u32::MAX)
        .map_err(|e| error(&e))?
        .reply()
        .map_err(|e| error(&e))?
        .value32()
        .is_some_and(|mut atoms| atoms.any(|a| a == workarea));
    if !listed {
        conn.change_property32(
            PropMode::APPEND,
            root,
            supported,
            AtomEnum::ATOM,
            &[workarea],
        )
        .map_err(|e| error(&e))?;
    }
    // Its reply means X has done both.
    conn.get_input_focus()
        .map_err(|e| error(&e))?
        .reply()
        .map_err(|e| error(&e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn the_work_area_is_what_panels_on_the_outer_edges_leave() {
        assert_eq!(workarea(&[]), None);
        // One output, a panel along its top.
        assert_eq!(
            workarea(&[(rect(0, 0, 1280, 800), rect(0, 30, 1280, 770))]),
            Some(rect(0, 30, 1280, 770))
        );
        // Two side by side, a panel at the top of the left one and at the
        // bottom of the right one: both outer edges.
        let left = (rect(0, 0, 1920, 1080), rect(0, 30, 1920, 1050));
        let right = (rect(1920, 0, 1280, 1080), rect(1920, 0, 1280, 1040));
        assert_eq!(workarea(&[left, right]), Some(rect(0, 30, 3200, 1010)));
        // A panel on the left output's right edge, between the two: an inner
        // edge, left as it is.
        let left = (rect(0, 0, 1920, 1080), rect(0, 0, 1880, 1080));
        assert_eq!(workarea(&[left, right]), Some(rect(0, 0, 3200, 1040)));
        // Outputs left of X's origin: what X can show starts at 0.
        assert_eq!(
            workarea(&[(rect(-1280, 0, 1280, 800), rect(-1280, 0, 1280, 800))]),
            Some(rect(0, 0, 0, 800))
        );
    }
}
