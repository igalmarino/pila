//! Force close (`force-close`, the window menu's "Force close"): end the app
//! of a window that doesn't answer a close request. A Wayland app is
//! disconnected; an X11 one's X client is killed (`XKillClient`, as `xkill`
//! does), not Xwayland, which serves the other X11 apps too.

use std::cell::RefCell;

use smithay::{
    desktop::Window,
    reexports::{
        calloop::ping::Ping,
        wayland_server::{
            backend::{ClientId, DisconnectReason},
            Display, Resource,
        },
    },
};
use tracing::{debug, info};

use crate::Pila;

/// Clients killed outside a dispatch of their requests (`Pila::killed_clients`).
/// Killing one only marks it: its socket is closed, and its objects (its
/// windows) destroyed, by the next dispatch of its own, which a hung app
/// (or the idle ones around it) may not bring for long. `ping` runs one
/// (`finish_killed_clients`).
pub struct KilledClients {
    pub ping: Ping,
    pub clients: Vec<ClientId>,
}

impl KilledClients {
    pub fn new(ping: Ping) -> Self {
        Self {
            ping,
            clients: Vec::new(),
        }
    }
}

/// A dispatch for each client killed meanwhile, which closes its socket and
/// destroys its objects.
pub(crate) fn finish_killed_clients(display: &RefCell<Display<Pila>>, state: &mut Pila) {
    let killed = std::mem::take(&mut state.killed_clients.clients);
    // Never reentered: its source and the clients' dispatch are apart.
    let Ok(mut display) = display.try_borrow_mut() else {
        return;
    };
    for client in killed {
        // A killed client has nothing to read: its error is that.
        let _ = display.backend().dispatch_single_client(state, client);
    }
    state.housekeeping = true;
}

impl Pila {
    /// End `window`'s app. Not while the session is locked.
    pub fn force_close_window(&mut self, window: &Window) {
        if self.is_locked() {
            debug!("force close refused while locked");
            return;
        }
        let app_id = crate::foreign_toplevel::app_id(window);
        if let Some(x11) = window.x11_surface() {
            let Some(own) = self.xwayland.own_client.clone() else {
                return;
            };
            let id = x11.window_id();
            info!(app_id, "force closing an X11 app");
            self.off_loop(
                "pila-x11-kill",
                move || kill_x11_client(&own, id),
                |_, result| {
                    if let Err(err) = result {
                        info!(%err, "couldn't end the X11 app");
                    }
                },
            );
        } else if let Some(toplevel) = window.toplevel() {
            let Ok(client) = self.display_handle.get_client(toplevel.wl_surface().id()) else {
                return;
            };
            info!(app_id, "force closing an app: disconnecting it");
            self.display_handle
                .backend_handle()
                .kill_client(client.id(), DisconnectReason::ConnectionClosed);
            self.killed_clients.clients.push(client.id());
            self.killed_clients.ping.ping();
        }
    }
}

/// Have X close the connection of the client that made `window`, and with
/// it its windows. Blocks: run off the event loop.
fn kill_x11_client(own: &crate::xauth::OwnClient, window: u32) -> Result<(), String> {
    use x11rb::{connection::Connection, protocol::xproto::ConnectionExt as _};
    let conn = own.connect()?;
    conn.kill_client(window)
        .map_err(|err| err.to_string())?
        .check()
        .map_err(|err| err.to_string())?;
    conn.flush().map_err(|err| err.to_string())
}
