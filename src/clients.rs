//! Clients: what Pila keeps of each (`ClientState`), which may use the
//! privileged protocols (`is_privileged`; sandboxed apps may not), and
//! globals taken away from them without a protocol error.

use smithay::{
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            LoopHandle,
        },
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            Client, DisplayHandle, Resource,
        },
    },
    wayland::{compositor::CompositorClientState, security_context::SecurityContext},
    xwayland::XWaylandClientData,
};
use tracing::{debug, warn};

use crate::state::Pila;

/// How long a global clients were told is gone can still be bound
/// (`retire_global`).
const GLOBAL_RETIRE_DELAY: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Set for a client that connected through a security context
    /// (`handlers/protocols.rs`): a sandboxed app (Flatpak).
    pub security_context: Option<SecurityContext>,
    /// The client's process (its socket's peer credentials), for the log.
    pub pid: Option<i32>,
    /// Its executable's path from `/proc/<pid>/exe` (`None`: unreadable),
    /// read once, off the event loop (`Pila::read_client_executable`).
    pub executable: std::sync::OnceLock<Option<String>>,
}

impl ClientState {
    pub fn for_stream(stream: &std::os::unix::net::UnixStream) -> Self {
        Self {
            pid: peer_pid(stream),
            ..Default::default()
        }
    }
}

/// The process at the other end of a Unix socket (`SO_PEERCRED`).
fn peer_pid(stream: &std::os::unix::net::UnixStream) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` describe a valid ucred buffer for the call.
    let ret = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if ret != 0 {
        return None;
    }
    // 0: a process outside Pila's pid namespace.
    (cred.pid > 0).then_some(cred.pid)
}

/// Take a global away without killing the client binding it right then, before
/// it heard: clients are told now, and it's removed some time later.
pub fn retire_global(
    display: &smithay::reexports::wayland_server::DisplayHandle,
    loop_handle: &LoopHandle<'static, Pila>,
    global: smithay::reexports::wayland_server::backend::GlobalId,
) {
    display.disable_global::<Pila>(global.clone());
    let timer = Timer::from_duration(GLOBAL_RETIRE_DELAY);
    let inserted = loop_handle.insert_source(timer, move |_, _, state| {
        state.display_handle.remove_global::<Pila>(global.clone());
        TimeoutAction::Drop
    });
    if let Err(err) = inserted {
        warn!(%err, "can't schedule removing a global");
    }
}

/// `GlobalDispatch::can_view` of a global not for sandboxed apps
/// (`is_privileged`).
macro_rules! privileged_global {
    () => {
        fn can_view(client: smithay::reexports::wayland_server::Client, _: &()) -> bool {
            $crate::clients::is_privileged(&client)
        }
    };
}
pub(crate) use privileged_global;

/// Global data of a Smithay global that Smithay can't filter, re-created by
/// pila (`hide_from_sandboxes`) to be hidden like the privileged ones: binding
/// is Smithay's (`GlobalData`), only `can_view` is pila's.
pub struct Privileged;

impl<I: Resource> smithay::wayland::GlobalDispatch2<I, Pila> for Privileged
where
    smithay::wayland::GlobalData: smithay::wayland::GlobalDispatch2<I, Pila>,
{
    fn bind(
        &self,
        state: &mut Pila,
        handle: &DisplayHandle,
        client: &Client,
        resource: smithay::reexports::wayland_server::New<I>,
        data_init: &mut smithay::reexports::wayland_server::DataInit<'_, Pila>,
    ) {
        smithay::wayland::GlobalData.bind(state, handle, client, resource, data_init);
    }

    fn can_view(&self, client: &Client) -> bool {
        is_privileged(client)
    }
}

/// Replace the global `global` (of interface `I`, at `version`), which Smithay
/// made visible to every client, by one only privileged clients see.
pub fn hide_from_sandboxes<I: Resource + 'static>(
    dh: &DisplayHandle,
    global: smithay::reexports::wayland_server::backend::GlobalId,
    version: u32,
) where
    Pila: smithay::reexports::wayland_server::GlobalDispatch<I, Privileged>,
{
    dh.remove_global::<Pila>(global);
    dh.create_global::<Pila, I, _>(version, Privileged);
}

/// Whether `client` may use the privileged protocols (capturing the
/// screen, reading the clipboard, typing for others, locking, panels and
/// the like): any client but a sandboxed one, i.e. one that connected
/// through a security context. Xwayland is trusted (X11 has no such
/// boundary anyway).
pub fn is_privileged(client: &Client) -> bool {
    if client.get_data::<XWaylandClientData>().is_some() {
        return true;
    }
    client
        .get_data::<ClientState>()
        .is_some_and(|state| state.security_context.is_none())
}

/// The app a sandboxed `client` is, as its sandbox named it (`""` if it
/// named none: all those are one app, for the limits kept per app); `None`
/// for one that isn't sandboxed.
pub fn sandboxed_app(client: &Client) -> Option<String> {
    let state = client.get_data::<ClientState>()?;
    let context = state.security_context.as_ref()?;
    Some(context.app_id.clone().unwrap_or_default())
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, reason: DisconnectReason) {
        let pid = self.pid.unwrap_or(0);
        match reason {
            DisconnectReason::ProtocolError(err) => {
                warn!(pid, %err, "client disconnected by a protocol error");
            }
            DisconnectReason::ConnectionClosed => debug!(pid, "client disconnected"),
        }
    }
}
