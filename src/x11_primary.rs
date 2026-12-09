//! The primary monitor X11 apps see (RandR): Wine and games go full screen
//! on it. It's the monitor an `[[output]]` section marks `primary`, else the
//! leftmost one (of those, the top one), told to X again whenever the
//! outputs change (`Pila::refresh_output_heads`) and when Xwayland starts.
//!
//! Set from an X client of Pila's own, on a thread: RandR's requests wait
//! for X's answers, and a monitor just plugged in reaches X a moment after
//! Pila has it (Xwayland makes its RandR output once it has bound the new
//! `wl_output`), so the thread waits for X's RandR events until X has it.
//! A newer choice supersedes a thread still waiting (`Ask`).

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use tracing::{debug, info};
use x11rb::{
    connection::Connection as _,
    protocol::randr::{ConnectionExt as _, NotifyMask},
};

use crate::state::Pila;

/// Which choice a thread sets: the latest one asked for, else it gives up.
#[derive(Debug, Default)]
pub struct Ask(Arc<AtomicU64>);

impl Pila {
    /// The output X11 apps should take as primary: the first marked
    /// `primary`, else the leftmost (the top one of those). `None` without
    /// outputs.
    pub(crate) fn x11_primary_choice(&self) -> Option<String> {
        let mut outputs: Vec<_> = self
            .space
            .outputs()
            .filter_map(|output| {
                let loc = self.space.output_geometry(output)?.loc;
                Some((output.name(), (loc.x, loc.y)))
            })
            .collect();
        outputs.sort_by_key(|(_, (x, y))| (*x, *y));
        let marked = outputs
            .iter()
            .find(|(name, _)| self.effective_output_config(name).primary == Some(true));
        marked.or(outputs.first()).map(|(name, _)| name.clone())
    }

    /// Tell X the primary output, if Xwayland runs and the choice changed
    /// since it was last told.
    pub(crate) fn update_x11_primary(&mut self) {
        let (Some(_), Some(reservation)) = (&self.xwayland.wm, &self.xwayland.reservation) else {
            return;
        };
        let display = reservation.display.display_number();
        let cookie = reservation.authority.cookie();
        let choice = self.x11_primary_choice();
        if choice == self.xwayland.primary_output {
            return;
        }
        self.xwayland.primary_output.clone_from(&choice);
        // No outputs: X keeps the one it had until there are.
        let Some(name) = choice else {
            return;
        };
        let asks = self.xwayland.primary_ask.0.clone();
        let ask = asks.fetch_add(1, Ordering::Relaxed) + 1;
        debug!(output = name, "telling X11 apps the primary output");
        self.off_loop(
            "pila-x11-primary",
            move || {
                let still_asked = || asks.load(Ordering::Relaxed) == ask;
                set_primary(display, &cookie, &name, still_asked).map(|set| (name, set))
            },
            |_, result| match result {
                Ok((name, true)) => info!(output = name, "primary output for X11 apps"),
                Ok((_, false)) => {}
                Err(err) => debug!(%err, "couldn't set the primary output for X11 apps"),
            },
        );
    }
}

/// Make the RandR output `name` X's primary, waiting for X to have it;
/// `false` if `still_asked` turned false first (a newer choice). Blocks: run
/// off the event loop.
fn set_primary(
    display: u32,
    cookie: &[u8],
    name: &str,
    still_asked: impl Fn() -> bool,
) -> Result<bool, String> {
    let error = |err: &dyn std::fmt::Display| err.to_string();
    let (conn, screen) = crate::xauth::connect(display, cookie)?;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .ok_or("X has no such screen")?
        .root;
    // RandR 1.3 for the requests below.
    conn.randr_query_version(1, 3)
        .map_err(|e| error(&e))?
        .reply()
        .map_err(|e| error(&e))?;
    conn.randr_select_input(root, NotifyMask::OUTPUT_CHANGE | NotifyMask::SCREEN_CHANGE)
        .map_err(|e| error(&e))?;
    loop {
        if !still_asked() {
            return Ok(false);
        }
        let resources = conn
            .randr_get_screen_resources_current(root)
            .map_err(|e| error(&e))?
            .reply()
            .map_err(|e| error(&e))?;
        for output in resources.outputs {
            let info = conn
                .randr_get_output_info(output, resources.config_timestamp)
                .map_err(|e| error(&e))?
                .reply()
                .map_err(|e| error(&e))?;
            if info.name == name.as_bytes() {
                // Its reply means X has done it.
                conn.randr_set_output_primary(root, output)
                    .map_err(|e| error(&e))?;
                conn.randr_get_output_primary(root)
                    .map_err(|e| error(&e))?
                    .reply()
                    .map_err(|e| error(&e))?;
                return Ok(true);
            }
        }
        // Not in X yet: wait for its next RandR change.
        conn.wait_for_event().map_err(|e| error(&e))?;
    }
}
