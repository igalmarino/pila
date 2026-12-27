//! X11 apps through Xwayland. pila reserves an X display at launch (its
//! number, lock file and sockets: `XWaylandDisplay`), which spawned clients get
//! as `DISPLAY`, and starts Xwayland when an X11 app first connects to it
//! (`listen_for_x11`), running Smithay's X11 window manager (`X11Wm`) on it.
//! With `[xwayland] idle-timeout` it stops again once no X11 client is left
//! (`check_xwayland_idle`), and the next one starts it. `[xwayland] enabled =
//! false` reserves nothing; turned off while Xwayland runs, it stays for its
//! apps and the display goes when it stops (`xwayland_config_changed`).
//!
//! X11 windows live in the same `Space` as Wayland ones (`Window::new_x11_window`).
//! Managed windows are placed and focused like Wayland toplevels; override-
//! redirect windows (menus, tooltips) sit where they ask, above everything,
//! without focus. pila tells X where a managed window is (`X11Surface::configure`)
//! whenever it moves it (`Pila::x11_window_moved`).
//!
//! The app waits in the socket's queue while Xwayland starts, so `pila -c
//! xterm` works. Xwayland dying before it's ready counts as failed
//! (`XWaylandSource`).

use std::{
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    process::Stdio,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use smithay::{
    desktop::Window,
    input::{pointer::GrabStartData as PointerGrabStartData, Seat},
    reexports::calloop::{
        generic::Generic,
        timer::{TimeoutAction, Timer},
        EventSource, Interest, Mode, Poll, PostAction, Readiness, RegistrationToken, Token,
        TokenFactory,
    },
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Client, Resource},
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{
        compositor::CompositorHandler,
        selection::{
            data_device::{
                clear_data_device_selection, current_data_device_selection_userdata,
                request_data_device_client_selection, set_data_device_selection,
            },
            primary_selection::{
                clear_primary_selection, current_primary_selection_userdata,
                request_primary_client_selection, set_primary_selection,
            },
            SelectionTarget,
        },
        xwayland_keyboard_grab::{XWaylandKeyboardGrab, XWaylandKeyboardGrabHandler},
        xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        xwm::{
            Reorder, ResizeEdge as X11ResizeEdge, SpaceAssignment, WmInputModel, WmWindowProperty,
            WmWindowType, XwmId,
        },
        X11Surface, X11Wm, XWayland, XWaylandClientData, XWaylandDisplay, XWaylandEvent,
        XwmHandler,
    },
};
use tracing::{debug, info, warn};

use crate::{focus::KeyboardFocus, sync::Locked, x11_focus::OnMap, x11_watchdog::Watchdog, Pila};

/// Which value a thread telling X something sets: only the latest one
/// asked for; a thread with an older one gives up (`x11_primary.rs`,
/// `x11_workarea.rs`).
#[derive(Debug, Default)]
pub struct LatestAsk(Arc<AtomicU64>);

impl LatestAsk {
    /// A new ask, superseding those before: whether it's still the latest.
    pub fn ask(&self) -> impl Fn() -> bool + Send + 'static {
        let asks = self.0.clone();
        let ask = asks.fetch_add(1, Ordering::Relaxed) + 1;
        move || asks.load(Ordering::Relaxed) == ask
    }
}

/// Where X servers put their sockets. Usually created at boot (tmpfiles)
/// or by the first X server; a minimal system or a container may lack it,
/// and then Xwayland can't start. Created like X does: world-writable with
/// the sticky bit.
const X11_SOCKET_DIR: &str = "/tmp/.X11-unix";

/// Whether a directory is safe for this user's X sockets: a directory, not a
/// symlink to one; root's or this user's own (anyone else's could listen in);
/// and, if others may write in it, sticky (or they could replace a socket).
fn trusted_socket_dir(is_dir: bool, owner: u32, mode: u32, me: u32) -> bool {
    let others_write = mode & 0o022 != 0;
    let sticky = mode & 0o1000 != 0;
    is_dir && (owner == 0 || owner == me) && (!others_write || sticky)
}

/// Make the X11 socket directory if it's missing; whether it's safe to put
/// this user's X sockets in (`trusted_socket_dir`).
fn ensure_x11_socket_dir() -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = std::path::Path::new(X11_SOCKET_DIR);
    if std::fs::symlink_metadata(dir).is_err() {
        let created = std::fs::create_dir(dir)
            .and_then(|()| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o1777)));
        match created {
            Ok(()) => info!(dir = X11_SOCKET_DIR, "created the X11 socket directory"),
            // Another X server may have just made it: checked below.
            Err(_) if dir.exists() => {}
            Err(err) => {
                warn!(
                    ?err,
                    dir = X11_SOCKET_DIR,
                    "can't create the X11 socket directory"
                );
                return false;
            }
        }
    }
    let Ok(metadata) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    // SAFETY: geteuid has no failure modes or preconditions.
    let me = unsafe { libc::geteuid() };
    let trusted = trusted_socket_dir(metadata.is_dir(), metadata.uid(), metadata.mode(), me);
    if !trusted {
        tracing::error!(
            dir = X11_SOCKET_DIR,
            owner = metadata.uid(),
            mode = format_args!("{:o}", metadata.mode() & 0o7777),
            symlink = metadata.is_symlink(),
            "the X11 socket directory isn't root's or yours, or others may replace its \
             sockets: no X11 display, X11 apps won't run"
        );
    }
    trusted
}

/// How many times Xwayland may fail (die, or not start) within
/// `RESTART_WINDOW` and still be started again: an app waiting in the socket's
/// queue would start a broken one forever.
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(60);

/// How many times X's focus is put back within `FOCUS_WINDOW` after apps set
/// it themselves (`XwmHandler::focus_taken`): one that takes it again each time
/// it loses it would keep Pila and itself busy forever.
const MAX_FOCUS_RESTORES: usize = 10;
const FOCUS_WINDOW: Duration = Duration::from_secs(1);

/// Whether what was done at `times` lately may be done again `now` (then
/// noted), at most `most` times within `window`.
fn may_again(times: &mut Vec<Instant>, now: Instant, most: usize, window: Duration) -> bool {
    times.retain(|at| now.duration_since(*at) < window);
    if times.len() >= most {
        return false;
    }
    times.push(now);
    true
}

/// One of the reserved display's listening sockets, watched while Xwayland
/// doesn't run (`Pila::listen_for_x11`). Holding the reservation keeps the
/// socket open while it's watched.
struct ListenSocket(XWaylandDisplay, usize);

impl AsFd for ListenSocket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.listen_sockets()[self.1].as_fd()
    }
}

/// Whether the X clients on `display` are all pila's own (its window manager
/// and the connection asking) or Xwayland's (`xwayland`: it has one of its
/// own). X knows a local client's process from its socket (XRes
/// `LocalClientPID`); one X can't name counts as someone else's. Blocks: run
/// off the event loop.
fn only_pilas_x11_clients(own: &crate::xauth::OwnClient, xwayland: u32) -> Result<bool, String> {
    use x11rb::{
        connection::RequestConnection,
        protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _},
    };
    let error = |err: &dyn std::fmt::Display| err.to_string();
    let conn = own.connect()?;
    conn.extension_information(x11rb::protocol::res::X11_EXTENSION_NAME)
        .map_err(|e| error(&e))?
        .ok_or("Xwayland has no X-Resource extension")?;
    conn.res_query_version(1, 2)
        .map_err(|e| error(&e))?
        .reply()
        .map_err(|e| error(&e))?;
    let clients = conn
        .res_query_clients()
        .map_err(|e| error(&e))?
        .reply()
        .map_err(|e| error(&e))?
        .clients;
    let all = ClientIdSpec {
        client: 0,
        mask: ClientIdMask::LOCAL_CLIENT_PID,
    };
    let ids = conn
        .res_query_client_ids(&[all])
        .map_err(|e| error(&e))?
        .reply()
        .map_err(|e| error(&e))?
        .ids;
    let pids: Vec<u32> = ids
        .iter()
        .filter_map(|id| id.value.first().copied())
        .collect();
    debug!(clients = clients.len(), ?pids, "X11 clients");
    Ok(all_ours(
        clients.len(),
        &pids,
        &[std::process::id(), xwayland],
    ))
}

/// Whether each of `clients` X clients is of one of the processes `ours`,
/// given the process IDs X knows (`only_pilas_x11_clients`).
fn all_ours(clients: usize, pids: &[u32], ours: &[u32]) -> bool {
    pids.len() == clients && pids.iter().all(|pid| ours.contains(pid))
}

/// `f` with the signals of pila's signal source unblocked, for what starts a
/// program pila can't reach into (`Pila::session_env` does it for the others):
/// a blocked mask survives exec. One arriving meanwhile acts as if pila had no
/// source for it, so this is only for what takes as little as starting a program.
fn with_signals_unblocked<T>(f: impl FnOnce() -> T) -> T {
    // SAFETY: the sets are initialized by sigemptyset and sigaddset, or written
    // by pthread_sigmask, before they're read.
    unsafe {
        let mut signals = std::mem::zeroed::<libc::sigset_t>();
        let mut previous = std::mem::zeroed::<libc::sigset_t>();
        libc::sigemptyset(&mut signals);
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGCHLD] {
            libc::sigaddset(&mut signals, signal);
        }
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &signals, &mut previous);
        let result = f();
        libc::pthread_sigmask(libc::SIG_SETMASK, &previous, std::ptr::null_mut());
        result
    }
}

/// The X display reserved (`XwaylandState::reservation`).
pub struct Reservation {
    /// Its number, lock file and listening sockets.
    pub display: XWaylandDisplay,
    /// Its cookie (`xauth.rs`): Xwayland's `-auth` file, and `XAUTHORITY`
    /// for what Pila starts.
    pub authority: crate::xauth::Xauthority,
}

/// Xwayland's process, as Pila runs it.
pub enum Process {
    /// Not started, or stopped and done with.
    None,
    /// Started: its event source, removed to stop it (`kill_xwayland`), and
    /// its process id.
    Running {
        token: RegistrationToken,
        pid: Option<u32>,
    },
    /// Stopped for being idle: its window manager's connection closing,
    /// still to come, isn't a crash (`xwayland_gone`).
    StoppedIdle,
}

/// Xwayland and the display it serves (`Pila::xwayland`).
pub struct XwaylandState {
    /// The X display pila holds from startup, whether Xwayland runs or not.
    /// `None` when X11 apps can't run (no Xwayland installed, it keeps
    /// failing, or it's turned off).
    pub reservation: Option<Reservation>,
    /// Watching the reservation's sockets while Xwayland doesn't run
    /// (`listen_for_x11`).
    pub listening: Vec<RegistrationToken>,
    /// Its window manager, once it's ready.
    pub wm: Option<X11Wm>,
    pub shell_state: XWaylandShellState,
    pub process: Process,
    /// How Pila's own X clients reach it, while it runs.
    pub own_client: Option<crate::xauth::OwnClient>,
    /// What ends it if it hangs with Pila waiting for it, once it's ready
    /// (`x11_watchdog.rs`).
    pub watchdog: Option<RegistrationToken>,
    /// When it failed lately (`MAX_RESTARTS`).
    pub failures: Vec<Instant>,
    /// When X's focus was put back lately (`MAX_FOCUS_RESTORES`).
    pub focus_restores: Vec<Instant>,
    /// The Wayland clipboard's and primary selection's MIME types, offered to
    /// a window manager that starts after they were set.
    pub clipboard: Option<Vec<String>>,
    pub primary: Option<Vec<String>>,
    /// An X11 app was refused a selection, none having the keyboard: they're
    /// offered again as one gets it (`reoffer_refused_selections`).
    pub selection_refused: bool,
    /// The idle check's timer (`[xwayland] idle-timeout`), while one's due.
    pub idle_check: Option<RegistrationToken>,
    /// The output X was last told is primary (`x11_primary.rs`), and the
    /// latest ask, which supersedes a thread still waiting.
    pub primary_output: Option<String>,
    pub primary_ask: LatestAsk,
    /// The work area X was last told (`x11_workarea.rs`), and the latest ask.
    pub workarea: Option<smithay::utils::Rectangle<i32, smithay::utils::Logical>>,
    pub workarea_ask: LatestAsk,
    /// Pila's own X client reading windows' user times, while Xwayland runs
    /// (`x11_focus.rs`).
    pub user_times: Option<crate::x11_focus::UserTimes>,
}

impl XwaylandState {
    pub fn new(shell_state: XWaylandShellState) -> Self {
        Self {
            reservation: None,
            listening: Vec::new(),
            wm: None,
            shell_state,
            process: Process::None,
            own_client: None,
            watchdog: None,
            failures: Vec::new(),
            focus_restores: Vec::new(),
            clipboard: None,
            primary: None,
            selection_refused: false,
            idle_check: None,
            primary_output: None,
            primary_ask: Default::default(),
            workarea: None,
            workarea_ask: Default::default(),
            user_times: None,
        }
    }

    /// The display reserved for X11 apps, from startup on; what new programs
    /// get as `DISPLAY` is `Pila::x11_display`.
    pub fn display(&self) -> Option<u32> {
        self.reservation
            .as_ref()
            .map(|reservation| reservation.display.display_number())
    }

    /// Whether Xwayland is up, with its window manager.
    pub fn running(&self) -> bool {
        self.wm.is_some()
    }

    /// Whether Xwayland's process was started and not stopped since.
    fn started(&self) -> bool {
        matches!(self.process, Process::Running { .. })
    }
}

/// Smithay's Xwayland event source, plus the one failure it misses: Xwayland
/// dying before it's ready (a crash, a broken install) closes the pipe it
/// writes its display number to, and Smithay takes that end of file for "not
/// yet". Watched level-triggered, the pipe then wakes the event loop forever
/// and the app waiting for X never hears back.
///
/// It also unregisters once: Smithay's disables itself once Xwayland is ready
/// (calloop unregisters it then), and removing it later must not try again.
struct XWaylandSource {
    xwayland: XWayland,
    registered: bool,
}

impl EventSource for XWaylandSource {
    type Event = XWaylandEvent;
    type Metadata = ();
    type Ret = ();
    type Error = std::io::Error;

    fn process_events<F>(
        &mut self,
        readiness: Readiness,
        token: Token,
        mut callback: F,
    ) -> std::io::Result<PostAction>
    where
        F: FnMut(XWaylandEvent, &mut ()),
    {
        if readiness.readable && closed_unwritten(self.xwayland.poll_fd()) {
            callback(XWaylandEvent::Error, &mut ());
            return Ok(PostAction::Disable);
        }
        self.xwayland.process_events(readiness, token, callback)
    }

    fn register(
        &mut self,
        poll: &mut Poll,
        factory: &mut TokenFactory,
    ) -> smithay::reexports::calloop::Result<()> {
        self.xwayland.register(poll, factory)?;
        self.registered = true;
        Ok(())
    }

    fn reregister(
        &mut self,
        poll: &mut Poll,
        factory: &mut TokenFactory,
    ) -> smithay::reexports::calloop::Result<()> {
        self.xwayland.reregister(poll, factory)
    }

    fn unregister(&mut self, poll: &mut Poll) -> smithay::reexports::calloop::Result<()> {
        if !std::mem::replace(&mut self.registered, false) {
            return Ok(());
        }
        self.xwayland.unregister(poll)
    }
}

/// Whether the pipe's writer is gone with nothing left in it to read: what
/// Xwayland wrote before dying is still read first.
fn closed_unwritten(fd: BorrowedFd<'_>) -> bool {
    let mut poll = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd, no wait.
    let hung_up = unsafe { libc::poll(&mut poll, 1, 0) } == 1 && poll.revents & libc::POLLHUP != 0;
    let mut unread: libc::c_int = 0;
    // SAFETY: FIONREAD writes one c_int.
    hung_up
        && unsafe { libc::ioctl(fd.as_raw_fd(), libc::FIONREAD, &mut unread) } == 0
        && unread == 0
}

impl Pila {
    /// Hold an X display for X11 apps from startup: they get its `DISPLAY` at
    /// once, and the first to connect starts Xwayland (`listen_for_x11`).
    pub fn reserve_xwayland(&mut self) {
        if !self.config.xwayland.enabled {
            info!("Xwayland is turned off ([xwayland] enabled = false): no X11 display");
            return;
        }
        if self.xwayland.reservation.is_some() {
            return;
        }
        if !crate::config::in_path("Xwayland") {
            info!("Xwayland isn't installed; X11 apps won't run");
            return;
        }
        if !ensure_x11_socket_dir() {
            return;
        }
        // Only the socket file, no abstract socket: an abstract socket has no
        // permissions, so any process in the network namespace (a Flatpak
        // with network access but no X11 permission, another user) could
        // reach X and, with the cookie leaked or `-auth` gone, get the
        // clipboard and XTEST into X11 apps.
        let reservation = match XWaylandDisplay::new(None, false) {
            Ok(reservation) => reservation,
            Err(err) => {
                warn!(?err, "can't reserve an X11 display; X11 apps won't run");
                return;
            }
        };
        let number = reservation.display_number();
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
        let authority = runtime
            .ok_or_else(|| std::io::Error::other("XDG_RUNTIME_DIR is not set"))
            .and_then(|runtime| crate::xauth::Xauthority::create(&runtime, number));
        let authority = match authority {
            Ok(authority) => authority,
            Err(err) => {
                warn!(?err, "can't write the X11 cookie; X11 apps won't run");
                return;
            }
        };
        info!(
            display = number,
            "X11 display reserved; Xwayland starts when an X11 app connects"
        );
        self.xwayland.reservation = Some(Reservation {
            display: reservation,
            authority,
        });
        self.listen_for_x11();
    }

    /// Watch the reserved display's sockets, while Xwayland doesn't run: an
    /// app connecting makes one readable. The connection waits in the
    /// socket's queue for Xwayland to take it (`x11_app_connecting`).
    fn listen_for_x11(&mut self) {
        // Turned off while it ran: the display goes with it.
        if !self.config.xwayland.enabled {
            info!("Xwayland is turned off; X11 display released");
            self.stop_xwayland();
            return;
        }
        let Some(reservation) = self.xwayland.reservation.as_ref() else {
            return;
        };
        let reservation = reservation.display.clone();
        if !self.xwayland.listening.is_empty() {
            return;
        }
        for index in 0..reservation.listen_sockets().len() {
            let socket = ListenSocket(reservation.clone(), index);
            let source = Generic::new(socket, Interest::READ, Mode::Level);
            let inserted = self.loop_handle.insert_source(source, |_, _, state| {
                // Not from here: a source removed from its own callback
                // stays in the poll. The idle callback runs before the next
                // poll, and inside a source it needs no wake.
                state
                    .loop_handle
                    .insert_idle(|state| state.x11_app_connecting());
                Ok(PostAction::Continue)
            });
            match inserted {
                Ok(token) => self.xwayland.listening.push(token),
                Err(err) => warn!(error = ?err.error, "can't watch the X11 display's socket"),
            }
        }
    }

    fn stop_listening(&mut self) {
        for token in self.xwayland.listening.drain(..) {
            self.loop_handle.remove(token);
        }
    }

    /// An X11 app is connecting to the reserved display: start Xwayland,
    /// which takes the connection waiting in the socket.
    fn x11_app_connecting(&mut self) {
        self.stop_listening();
        if !self.xwayland.started() {
            self.spawn_xwayland();
        }
    }

    /// Start Xwayland on the reserved display. Once it's ready its window
    /// manager starts, with the selections Wayland clients set meanwhile.
    fn spawn_xwayland(&mut self) {
        let Some(Reservation { display, authority }) = &self.xwayland.reservation else {
            return;
        };
        let reservation = display.clone();
        let number = reservation.display_number();
        let (own_client, own_socket) = match crate::xauth::OwnClient::create(authority) {
            Ok(own) => own,
            Err(err) => {
                warn!(?err, "can't make Pila's own socket to Xwayland");
                self.xwayland_failed();
                return;
            }
        };
        // Only clients with the cookie get in; the window manager's
        // connection (`-wm`) needs none.
        let auth = [
            "-auth".to_string(),
            authority.path().to_string_lossy().into_owned(),
        ];
        // Its stderr says why it fails (a broken install, no GPU driver).
        let stderr = xwayland_stderr();
        let spawned = with_signals_unblocked(|| {
            XWayland::spawn_with_inherited_env_on_display(
                &self.display_handle,
                reservation,
                vec![own_socket.into()],
                std::iter::empty::<(String, String)>(),
                auth,
                Stdio::null(),
                stderr,
                |_| (),
            )
        });
        self.xwayland.own_client = Some(own_client);
        let (xwayland, client) = match spawned {
            Ok(spawned) => spawned,
            Err(err) => {
                warn!(?err, "failed to start Xwayland");
                self.xwayland_failed();
                return;
            }
        };
        info!(display = number, "starting Xwayland for an X11 app");
        let pid = xwayland.pid();
        let inserted = self.loop_handle.insert_source(
            XWaylandSource {
                xwayland,
                registered: false,
            },
            move |event, _, state| {
                match event {
                    XWaylandEvent::Ready { x11_socket, .. } => {
                        state.watch_xwayland(&client);
                        // Nested and on a TTY alike, Xwayland runs at scale 1.
                        state.client_compositor_state(&client).set_client_scale(1.0);
                        match X11Wm::start_wm(
                            state.loop_handle.clone(),
                            &state.display_handle,
                            x11_socket,
                            client.clone(),
                        ) {
                            Ok(wm) => {
                                info!(display = number, "Xwayland ready");
                                state.xwayland.wm = Some(wm);
                                state.connect_x11_user_times();
                                state.set_x11_default_cursor();
                                state.update_x11_primary();
                                state.update_x11_workarea();
                                state.offer_selections_to_x11();
                                state.arm_xwayland_idle_check();
                            }
                            Err(err) => {
                                warn!(?err, "failed to start the X11 window manager");
                                // Not from its own source's callback.
                                state.loop_handle.insert_idle(Pila::xwayland_failed);
                            }
                        }
                    }
                    XWaylandEvent::Error => {
                        warn!("Xwayland failed to start");
                        state.loop_handle.insert_idle(Pila::xwayland_failed);
                    }
                }
            },
        );
        match inserted {
            Ok(token) => self.xwayland.process = Process::Running { token, pid },
            Err(err) => {
                warn!(error = ?err.error, "failed to watch Xwayland");
                self.xwayland_failed();
            }
        }
    }

    /// End Xwayland (`client`) if it hangs with Pila waiting for it, from now
    /// on: before the window manager, which waits for it as it starts.
    fn watch_xwayland(&mut self, client: &Client) {
        let process = client
            .get_data::<XWaylandClientData>()
            .and_then(|data| data.pidfd()?.try_clone_to_owned().ok());
        let (Some(process), Some(own)) = (process, self.xwayland.own_client.clone()) else {
            warn!("can't watch Xwayland: Pila hangs if it does");
            return;
        };
        let inserted = Watchdog::start(process, own).and_then(|watchdog| {
            self.loop_handle
                .insert_source(watchdog, |_, _, _| {})
                .map_err(|err| std::io::Error::other(err.error))
        });
        match inserted {
            Ok(token) => self.xwayland.watchdog = Some(token),
            Err(err) => warn!(?err, "can't watch Xwayland: Pila hangs if it does"),
        }
    }

    /// Xwayland didn't get as far as its window manager: stop what's left
    /// of it, and wait for the next app unless it keeps failing.
    fn xwayland_failed(&mut self) {
        self.kill_xwayland();
        self.listen_again_unless_failing();
    }

    /// Wait for the next X11 app after Xwayland failed, unless it failed too
    /// often lately (`MAX_RESTARTS`): then let the display go, so apps get
    /// refused rather than start it forever.
    fn listen_again_unless_failing(&mut self) {
        if may_again(
            &mut self.xwayland.failures,
            Instant::now(),
            MAX_RESTARTS,
            RESTART_WINDOW,
        ) {
            self.listen_for_x11();
        } else {
            warn!("Xwayland keeps failing; X11 apps won't run until pila restarts");
            self.stop_xwayland();
        }
    }

    /// Stop the X server: dropping its event source kills it. Its window
    /// manager goes first, so the connection closing isn't taken for a crash
    /// (`XwmHandler::disconnected` compares ids).
    fn kill_xwayland(&mut self) {
        self.xwayland.wm = None;
        self.xwayland.user_times = None;
        if let Some(own) = self.xwayland.own_client.take() {
            own.remove();
        }
        // The next Xwayland is told again.
        self.xwayland.primary_output = None;
        self.xwayland.workarea = None;
        let process = std::mem::replace(&mut self.xwayland.process, Process::None);
        if let Process::Running { token, .. } = process {
            self.loop_handle.remove(token);
        }
        if let Some(token) = self.xwayland.idle_check.take() {
            self.loop_handle.remove(token);
        }
        if let Some(token) = self.xwayland.watchdog.take() {
            self.loop_handle.remove(token);
        }
    }

    /// Stop Xwayland on exit, and give the display back: the reservation's
    /// last holder removes its lock and socket files. (Left to the event
    /// loop's own drop, it doesn't happen.)
    pub fn stop_xwayland(&mut self) {
        self.kill_xwayland();
        self.stop_listening();
        self.xwayland.reservation = None;
    }

    /// The window manager's connection to X closed: Xwayland stopped for
    /// being idle, or died. The next X11 app starts it again, on the same
    /// display, unless it keeps dying.
    fn xwayland_gone(&mut self) {
        if matches!(self.xwayland.process, Process::StoppedIdle) {
            info!("Xwayland stopped; it starts again when an X11 app connects");
            self.forget_xwayland();
            self.listen_for_x11();
        } else {
            warn!("Xwayland died; it starts again when an X11 app connects");
            self.forget_xwayland();
            self.listen_again_unless_failing();
        }
    }

    /// Stop Xwayland and forget what went with it: its windows, its
    /// selections, the focus on one of them.
    fn forget_xwayland(&mut self) {
        let was_focused = matches!(
            self.seat.get_keyboard().and_then(|k| k.current_focus()),
            Some(KeyboardFocus::X11(_))
        );
        let windows: Vec<Window> = self
            .all_windows()
            .filter(|w| w.x11_surface().is_some())
            .cloned()
            .collect();
        for window in &windows {
            self.forget_window(window);
            self.forget_animations(window);
            self.unmap_window(window);
        }
        self.x11_cleared_selection(SelectionTarget::Clipboard);
        self.x11_cleared_selection(SelectionTarget::Primary);
        // Off the X11 windows while there's still a window manager: a drag
        // over one leaves it through it (`xwm_state`, which can't do without).
        self.refresh_pointer_focus();
        self.kill_xwayland();
        if was_focused {
            self.focus_recent_window();
        }
        self.queue_redraw();
    }

    /// Whether any X11 window is managed or shown, minimized ones and
    /// menus included.
    fn has_x11_windows(&self) -> bool {
        self.all_windows().any(|w| w.x11_surface().is_some())
    }

    /// With `[xwayland] idle-timeout`, while Xwayland runs with no X11
    /// window: check whether any X11 client is left once the timeout is over
    /// (`check_xwayland_idle`). Read when the last X11 window goes (and on a
    /// config change).
    pub fn arm_xwayland_idle_check(&mut self) {
        let Some(seconds) = self.config.xwayland.idle_timeout else {
            return;
        };
        if !self.xwayland.running() || self.xwayland.idle_check.is_some() || self.has_x11_windows()
        {
            return;
        }
        let timer = Timer::from_duration(Duration::from_secs(seconds.into()));
        let inserted = self.loop_handle.insert_source(timer, |_, _, state| {
            state.xwayland.idle_check = None;
            state.check_xwayland_idle();
            TimeoutAction::Drop
        });
        match inserted {
            Ok(token) => self.xwayland.idle_check = Some(token),
            Err(err) => warn!(error = ?err.error, "can't time Xwayland's idle check"),
        }
    }

    /// `[xwayland]` changed. Turned on: reserve the display (programs Pila
    /// starts from then on get it). Turned off: give it back, or, while
    /// Xwayland runs, leave it to its apps until it stops (`listen_for_x11`).
    /// Then time the idle check again.
    pub fn xwayland_config_changed(&mut self) {
        if !self.config.xwayland.enabled && !self.xwayland.running() && !self.xwayland.started() {
            if self.xwayland.reservation.is_some() {
                info!("Xwayland is turned off; X11 display released");
                self.stop_xwayland();
            }
        } else if self.config.xwayland.enabled && self.xwayland.reservation.is_none() {
            self.reserve_xwayland();
        }
        if let Some(token) = self.xwayland.idle_check.take() {
            self.loop_handle.remove(token);
        }
        self.arm_xwayland_idle_check();
    }

    /// The display new programs get as `DISPLAY`: none while X11 apps are
    /// turned off, even if Xwayland still runs for those it has.
    pub fn x11_display(&self) -> Option<u32> {
        self.xwayland
            .display()
            .filter(|_| self.config.xwayland.enabled)
    }

    /// The Xauthority file new programs get as `XAUTHORITY`, with
    /// `x11_display`.
    pub fn x11_authority(&self) -> Option<&std::path::Path> {
        self.x11_display()?;
        self.xwayland
            .reservation
            .as_ref()
            .map(|reservation| reservation.authority.path())
    }

    /// The idle timeout is over with no X11 window: ask X, on a thread (it
    /// blocks), whether only pila's own clients are left.
    fn check_xwayland_idle(&mut self) {
        let (Some(wm), Some(own), Process::Running { pid: Some(pid), .. }) = (
            &self.xwayland.wm,
            self.xwayland.own_client.clone(),
            &self.xwayland.process,
        ) else {
            return;
        };
        let pid = *pid;
        if self.config.xwayland.idle_timeout.is_none() || self.has_x11_windows() {
            return;
        }
        let id = wm.id();
        self.off_loop(
            "pila-x11-idle",
            move || only_pilas_x11_clients(&own, pid),
            move |state, result| state.xwayland_idle_checked(id, result),
        );
    }

    /// What X said about its clients (`check_xwayland_idle`): with only
    /// pila's own left, stop Xwayland until an X11 app connects again; with
    /// others (a settings daemon, an app with no window yet), check again
    /// after another timeout.
    fn xwayland_idle_checked(&mut self, id: XwmId, result: Result<bool, String>) {
        // Xwayland may have gone, or a window come, meanwhile.
        let same = self.xwayland.wm.as_ref().is_some_and(|wm| wm.id() == id);
        if !same || self.config.xwayland.idle_timeout.is_none() || self.has_x11_windows() {
            return;
        }
        match result {
            Ok(true) => {
                info!("no X11 clients left; stopping Xwayland");
                // Only the server: its window manager, which X may still send
                // events to, goes when the connection closes (`xwayland_gone`).
                let Process::Running { token, pid } = self.xwayland.process else {
                    return;
                };
                self.xwayland.process = Process::StoppedIdle;
                self.loop_handle.remove(token);
                // Dropping the source only marks its Wayland client dead,
                // until a Wayland client's next request: end it at once. Not
                // reaped before that client's cleanup, the process is still
                // Xwayland.
                // Never 0 or less: that would signal Pila's own process
                // group, or every process it may signal.
                let pid = pid.and_then(|pid| i32::try_from(pid).ok());
                if let Some(pid) = pid.filter(|pid| *pid > 0) {
                    // SAFETY: a signal, to pila's own child.
                    unsafe { libc::kill(pid, libc::SIGTERM) };
                }
            }
            Ok(false) => {
                debug!("X11 clients without windows are left; Xwayland keeps running");
                self.arm_xwayland_idle_check();
            }
            Err(err) => warn!(%err, "can't ask Xwayland for its clients; it keeps running"),
        }
    }

    /// An X11 window got the keyboard: its app may read the selections now.
    /// One refused before may ask only as a selection changes hands (FreeRDP,
    /// to tell the remote computer what was copied), so they're offered anew.
    pub fn reoffer_refused_selections(&mut self) {
        if std::mem::take(&mut self.xwayland.selection_refused) {
            self.offer_selections_to_x11();
        }
    }

    /// Offer X the Wayland selections: those set before its window manager
    /// started, or that an app was refused.
    fn offer_selections_to_x11(&mut self) {
        let Some(wm) = self.xwayland.wm.as_mut() else {
            return;
        };
        let selections = [
            (SelectionTarget::Clipboard, self.xwayland.clipboard.clone()),
            (SelectionTarget::Primary, self.xwayland.primary.clone()),
        ];
        for (target, mime_types) in selections {
            if let Some(mime_types) = mime_types {
                // Not over one an X11 app just took (`xclip`, which Xwayland
                // starts for): the newer one, which `new_selection` is about
                // to bring.
                if let Err(err) = wm.offer_selection(target, mime_types) {
                    warn!(?err, ?target, "failed to offer the selection to X11 apps");
                }
            }
        }
    }

    /// A Wayland client set (or cleared) a selection: kept for an X that
    /// starts later, offered to a running one.
    pub fn wayland_selection_changed(
        &mut self,
        target: SelectionTarget,
        mime_types: Option<Vec<String>>,
    ) {
        match target {
            SelectionTarget::Clipboard => self.xwayland.clipboard = mime_types.clone(),
            SelectionTarget::Primary => self.xwayland.primary = mime_types.clone(),
        }
        if let Some(xwm) = self.xwayland.wm.as_mut() {
            if let Err(err) = xwm.new_selection(target, mime_types) {
                warn!(?err, ?target, "failed to offer the selection to X11 apps");
            }
        }
    }

    /// The managed window (mapped, minimized or on another workspace) for
    /// an X11 surface.
    pub fn window_for_x11(&self, surface: &X11Surface) -> Option<Window> {
        self.all_windows()
            .find(|w| w.x11_surface() == Some(surface))
            .cloned()
    }

    /// Tell X where pila put a managed X11 window (after placing or moving it),
    /// so its menus and coordinates line up. No-op for Wayland windows.
    pub fn x11_window_moved(&self, window: &Window) {
        let Some(x11) = window.x11_surface() else {
            return;
        };
        if x11.is_override_redirect() {
            return;
        }
        if let Some(loc) = self.space.element_location(window) {
            // The size X was last given (`geometry` follows X's answer), and
            // the place where what it shows starts, its shadow around it.
            let extents = x11.frame_extents();
            let start = loc - Point::from((extents.left, extents.top));
            let _ = x11.configure(Rectangle::new(start, x11.last_configure().size));
        }
    }

    /// Raise an X11 window in X's own stacking order too, so X keeps
    /// delivering input to the window pila shows on top.
    pub fn x11_window_raised(&mut self, window: &Window) {
        if let (Some(x11), Some(xwm)) = (window.x11_surface(), self.xwayland.wm.as_mut()) {
            let _ = xwm.raise_window(x11);
        }
    }

    /// `window` back on screen (restored, its workspace shown again): no
    /// longer hidden for X, and where Pila put it (`x11_window_moved`). The
    /// other way of `x11_window_hidden`.
    pub fn x11_window_shown(&mut self, window: &Window) {
        if let Some(x11) = window.x11_surface() {
            let _ = x11.set_hidden(false);
        }
        self.x11_window_moved(window);
    }

    /// `window` taken off screen (minimized, on another workspace): hidden
    /// for X too (`_NET_WM_STATE_HIDDEN`, IconicState), and below every X11
    /// window Pila shows in X's stacking order. It stays mapped in X, which
    /// picks the window under the pointer by its own stack: left at its
    /// place, it would get the pointer's events over the windows below it.
    pub fn x11_window_hidden(&mut self, window: &Window) {
        let Some(x11) = window.x11_surface() else {
            return;
        };
        let _ = x11.set_hidden(true);
        let Some(xwm) = self.xwayland.wm.as_mut() else {
            return;
        };
        // Top to bottom: those on screen as Pila stacks them, then it. Each
        // one above the one before goes just below it (Smithay's
        // `update_stacking_order_downwards`, whatever its doc says).
        let shown: Vec<X11Surface> = self
            .space
            .elements()
            .rev()
            .filter_map(|w| w.x11_surface().cloned())
            .collect();
        let _ = xwm.update_stacking_order_downwards(shown.iter().chain([x11]));
    }
}

/// The X11 surface whose app grabbed the keyboard (XGrabKeyboard, through
/// xwayland-keyboard-grab), on the seat's user data, until Xwayland lets go;
/// and whether it holds Pila's keys (`toggle-shortcuts-inhibit` lets go of
/// them, or takes them again).
#[derive(Default)]
struct XWaylandGrab(std::sync::Mutex<Option<GrabbedSurface>>);

struct GrabbedSurface {
    surface: WlSurface,
    grab: XWaylandKeyboardGrab<Pila>,
    holds_keys: bool,
}

impl XWaylandKeyboardGrabHandler for Pila {
    /// Not Smithay's keyboard grab: it would hold the focus where it is
    /// (Mod+Tab, a click elsewhere, the lock screen couldn't take it) and a
    /// device has one grab, the input method's. The grabbing surface's app
    /// gets the keys of Pila's bindings while it has the focus instead, as
    /// with keyboard-shortcuts-inhibit (`Pila::shortcuts_inhibited`): a
    /// click elsewhere gets out, and Quit is never inhibited.
    fn grab(&mut self, surface: WlSurface, seat: Seat<Self>, grab: XWaylandKeyboardGrab<Self>) {
        debug!(surface = ?surface.id(), "X11 keyboard grab");
        let slot = seat.user_data().get_or_insert(XWaylandGrab::default);
        *slot.0.locked() = Some(GrabbedSurface {
            surface,
            grab,
            holds_keys: true,
        });
    }

    fn keyboard_focus_for_xsurface(&self, surface: &WlSurface) -> Option<KeyboardFocus> {
        self.window_for_surface(surface)
            .and_then(|window| crate::state::focus_target(&window))
    }
}

/// At most this many lines a second of Xwayland's stderr go to the log.
const XWAYLAND_LINES_PER_SECOND: u32 = 20;

/// Xwayland's stderr (`spawn_xwayland`): a pipe whose lines a thread logs
/// until Xwayland exits (the writing end is its alone once it's spawned), a
/// flood only so fast, saying how many lines were dropped. Without a pipe
/// or a thread, nowhere: a pipe nobody read would stop Xwayland.
fn xwayland_stderr() -> Stdio {
    let (reader, writer) = match std::io::pipe() {
        Ok(pipe) => pipe,
        Err(err) => {
            warn!(?err, "no pipe for Xwayland's messages");
            return Stdio::null();
        }
    };
    let spawned = std::thread::Builder::new()
        .name("xwayland-messages".into())
        .spawn(move || {
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(reader);
            let mut line = Vec::new();
            let mut second = std::time::Instant::now();
            let (mut logged, mut dropped) = (0, 0u64);
            let report = |dropped: u64| {
                if dropped > 0 {
                    warn!(dropped, "Xwayland's messages dropped: too many");
                }
            };
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                if second.elapsed() >= std::time::Duration::from_secs(1) {
                    report(std::mem::take(&mut dropped));
                    second = std::time::Instant::now();
                    logged = 0;
                }
                if logged >= XWAYLAND_LINES_PER_SECOND {
                    dropped += 1;
                    continue;
                }
                logged += 1;
                let text = String::from_utf8_lossy(&line);
                info!("Xwayland: {}", text.trim_end());
            }
            report(dropped);
        });
    match spawned {
        Ok(_) => Stdio::from(writer),
        Err(err) => {
            warn!(?err, "no thread for Xwayland's messages");
            Stdio::null()
        }
    }
}

/// Whether `window` is a managed X11 popup: a menu, tooltip or combo list
/// that goes through the window manager rather than override-redirect, as
/// Java's and JetBrains' do. Like an override-redirect one it gets no
/// title bar (`decoration::is_ssd`), never the keyboard (`takes_no_input`),
/// and stays off Mod+Tab, the overview and taskbars; set on its window
/// (`WM_TRANSIENT_FOR`), it stays above it as a transient does.
pub fn is_managed_popup(window: &Window) -> bool {
    window.x11_surface().is_some_and(|surface| {
        !surface.is_override_redirect()
            && matches!(
                surface.window_type(),
                Some(
                    WmWindowType::PopupMenu
                        | WmWindowType::Tooltip
                        | WmWindowType::Combo
                        | WmWindowType::DropdownMenu
                )
            )
    })
}

/// Whether `window` can have the keyboard: neither an X11 menu or tooltip
/// (`is_override_redirect`) nor a window that takes no input
/// (`takes_no_input`).
pub fn can_take_focus(window: &Window) -> bool {
    !crate::workspaces::is_override_redirect(window) && !takes_no_input(window)
}

/// Whether `window` is an X11 one that takes no input (`WM_HINTS` input
/// False and no `WM_TAKE_FOCUS`: xclock, conky), a splash screen
/// (`is_splash`), a managed popup (`is_managed_popup`), or a dock, a
/// desktop or a notification (`_NET_WM_WINDOW_TYPE`): it's raised, never
/// given the keyboard, which stays where it was (`Pila::focus_window`).
pub fn takes_no_input(window: &Window) -> bool {
    is_splash(window)
        || is_managed_popup(window)
        || window.x11_surface().is_some_and(|surface| {
            surface.input_model() == WmInputModel::None
                || matches!(
                    surface.window_type(),
                    Some(WmWindowType::Dock | WmWindowType::Desktop | WmWindowType::Notification)
                )
        })
}

/// Whether `window` is an X11 splash screen (`_NET_WM_WINDOW_TYPE_SPLASH`,
/// shown while its app starts): not given the keyboard (`takes_no_input`),
/// not in Mod+Tab (`switch_order`) nor on taskbars (`skips_taskbar`).
pub fn is_splash(window: &Window) -> bool {
    window
        .x11_surface()
        .is_some_and(|surface| surface.window_type() == Some(WmWindowType::Splash))
}

/// Whether `window` stays off taskbars (wlr-foreign-toplevel-management): an
/// X11 splash screen, or one asking (`_NET_WM_STATE_SKIP_TASKBAR`, as dialogs
/// do), which is otherwise a window as any other.
pub fn skips_taskbar(window: &Window) -> bool {
    is_splash(window)
        || is_managed_popup(window)
        || window
            .x11_surface()
            .is_some_and(X11Surface::is_skip_taskbar)
}

/// Whether an override-redirect window gets the keyboard when it's mapped:
/// one with no menu-like window type (a launcher like dmenu, which grabs the
/// keyboard in X) that takes input. Menus, tooltips and the like don't; nor
/// does one set on a window (`WM_TRANSIENT_FOR`) or whose app asks not to be
/// focused (`_NET_WM_USER_TIME` 0, `user_time`): Wine types its menus and
/// tooltips NORMAL or DIALOG, with an input model that takes input, and each
/// would take the keyboard, even from a Wayland window. A launcher has
/// neither.
/// `user_time` is asked last, only if it decides (a blocking read of X).
fn override_redirect_takes_keyboard(
    surface: &X11Surface,
    user_time: impl FnOnce() -> Option<u32>,
) -> bool {
    let menu_like = matches!(
        surface.window_type(),
        Some(
            WmWindowType::Combo
                | WmWindowType::Dnd
                | WmWindowType::DropdownMenu
                | WmWindowType::Menu
                | WmWindowType::Notification
                | WmWindowType::PopupMenu
                | WmWindowType::Splash
                | WmWindowType::Tooltip
                | WmWindowType::Utility
        )
    );
    !menu_like
        && surface.input_model() != WmInputModel::None
        && surface.is_transient_for().is_none()
        && user_time() != Some(0)
}

/// In an override-redirect window's user data: it took the keyboard as it
/// mapped (`override_redirect_takes_keyboard`), as a launcher does.
struct TookKeyboard;

/// Whether `surface`'s app holds an X11 keyboard grab on `seat` that holds
/// Pila's keys.
pub fn has_keyboard_grab(seat: &Seat<Pila>, surface: &WlSurface) -> bool {
    seat.user_data().get::<XWaylandGrab>().is_some_and(|slot| {
        slot.0
            .locked()
            .as_ref()
            .is_some_and(|grabbed| grabbed.holds_keys && grabbed.is(surface))
    })
}

/// `toggle-shortcuts-inhibit` for `surface`'s X11 keyboard grab: whether
/// its app holds one, whose hold on Pila's keys is let go of or taken again.
pub fn toggle_keyboard_grab(seat: &Seat<Pila>, surface: &WlSurface) -> bool {
    let Some(slot) = seat.user_data().get::<XWaylandGrab>() else {
        return false;
    };
    let mut grabbed = slot.0.locked();
    match grabbed.as_mut() {
        Some(grabbed) if grabbed.is(surface) => {
            grabbed.holds_keys = !grabbed.holds_keys;
            debug!(holds_keys = grabbed.holds_keys, "X11 keyboard grab toggled");
            true
        }
        _ => false,
    }
}

impl GrabbedSurface {
    /// A live grab of `surface`'s.
    fn is(&self, surface: &WlSurface) -> bool {
        self.grab.grab().is_alive() && self.surface == *surface
    }
}

impl XWaylandShellHandler for Pila {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland.shell_state
    }

    /// An X11 window got its surface. When X names it after the surface's
    /// commit, what it shows appears now, with no commit to redraw it; and
    /// with a surface it counts as focused, so the window that had the
    /// focus before draws its title bar unfocused. Once per X11 window.
    fn surface_associated(&mut self, _xwm: XwmId, _wl_surface: WlSurface, _surface: X11Surface) {
        self.queue_redraw();
        // Mapped before its surface came, with a buffer already: only now
        // under the pointer (`pointer_focus.rs`).
        self.pointer_focus_stale = true;
    }
}

impl XwmHandler for Pila {
    fn ping_acked(&mut self, _xwm: XwmId, window: X11Surface, _timestamp: u32) {
        if let Some(window) = self.window_for_x11(&window) {
            self.window_answered(&window);
        }
    }

    /// `_NET_CLOSE_WINDOW` (a taskbar's close, `wmctrl -c`): closed as the
    /// user closing it, the app asked (and pinged, `request_close`). Not while
    /// locked, as nothing behind the lock screen changes.
    fn close_window_request(&mut self, _xwm: XwmId, surface: X11Surface, _timestamp: u32) {
        if self.is_locked() {
            debug!(
                class = surface.class(),
                "X11 close request refused while locked"
            );
            return;
        }
        if let Some(window) = self.window_for_x11(&surface) {
            self.request_close(&window);
        }
    }

    // Smithay asks from the window manager's own event sources, which
    // `stop_xwayland`/`xwayland_gone` end with it (a clipboard transfer's
    // too: they're removed as the window manager is dropped), and from a
    // drag over an X11 window, which `forget_xwayland` moves off them before
    // it lets the window manager go. It takes a reference, so it can't be
    // told there's none.
    #[expect(
        clippy::expect_used,
        reason = "it returns a reference: no fallback to give (see above)"
    )]
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwayland
            .wm
            .as_mut()
            .expect("X11 event without a window manager")
    }

    fn disconnected(&mut self, xwm: XwmId) {
        if self.xwayland.wm.as_ref().is_some_and(|wm| wm.id() == xwm) {
            self.xwayland_gone();
        }
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}
    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Err(err) = surface.set_mapped(true) {
            warn!(?err, "failed to map X11 window");
            return;
        }
        let window = Window::new_x11_window(surface.clone());
        // A size from window rules first: placing it uses its size.
        let mut props = self.resolve_window_rules(&window);
        // Above and sticky set before mapping (`mpv --ontop`), unless a rule
        // says otherwise.
        if surface.is_above() {
            props.open_always_on_top.get_or_insert(true);
        }
        if surface.is_sticky() {
            props.open_on_all_workspaces.get_or_insert(true);
        }
        // All workspaces set before mapping (`_NET_WM_DESKTOP`), as sticky
        // is; one workspace isn't taken (`space_assignment_request`).
        if matches!(surface.space_assignment(), Some(SpaceAssignment::All)) {
            props.open_on_all_workspaces.get_or_insert(true);
        }
        if let Some((w, h)) = props.open_size {
            let loc = surface.last_configure().loc;
            debug!(target: "pila::rules", app_id = surface.class(), w, h, "initial size");
            configure_shown(&surface, Rectangle::new(loc, (w, h).into()));
        }
        // A place its app gives (`xterm -geometry +X+Y`: USPosition, or
        // PPosition) is where X has it now.
        if surface
            .size_hints()
            .is_some_and(|hints| hints.position.is_some())
        {
            let asked = surface.last_configure();
            props.app_position = self.x11_place_asked(&window, &surface, asked.loc, asked.size);
        }
        // Focused as it opens unless its app had no input since the focused
        // window's, or it's a palette (`x11_focus.rs`); a rule's
        // `open-focused` wins.
        let on_map = match props.open_focused {
            Some(_) => OnMap::Focused,
            None => self.x11_focus_on_map(&window, &surface),
        };
        if !matches!(on_map, OnMap::Focused) {
            props.open_focused = Some(false);
        }
        // Placed like a Wayland window (centered on the pointer's output,
        // focused), or where its app asked, then X is told where it ended
        // up. A window that asked to
        // be maximized or fullscreen before mapping (or whose rules say so)
        // gets that size now.
        self.place_new_window_with(window.clone(), props.clone());
        if !self.apply_open_fill(&window, &props) {
            self.x11_window_moved(&window);
        }
        // Filling it raised it again: below the focused window after.
        if let OnMap::Behind(focused) = &on_map {
            self.open_behind(&window, focused);
        }
        // Urgent from the start (the hint or the state set before mapping):
        // it shows on a window that doesn't take the focus as it opens.
        self.x11_urgency_hint(&window, surface.hints().is_some_and(|hints| hints.urgent));
        if surface.demands_attention() {
            self.set_urgent(&window, true);
        }
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, surface: X11Surface) {
        // Menus and tooltips: exactly where X put them, on top, unfocused.
        let location = surface.last_configure().loc;
        let times = self.xwayland.user_times.as_ref();
        let takes_keyboard = override_redirect_takes_keyboard(&surface, || {
            times.and_then(|times| times.of(surface.window_id()))
        });
        // A menu of the app that has the keyboard already (LibreOffice types
        // its menus nothing, and closes one as its window loses the
        // keyboard): not a launcher, whatever it looks like.
        let takes_keyboard = takes_keyboard && !self.x11_app_focused(&surface);
        let window = Window::new_x11_window(surface.clone());
        // Its looks, and whether it's blocked out of captures with its app.
        self.resolve_window_rules(&window);
        if takes_keyboard {
            window.user_data().insert_if_missing(|| TookKeyboard);
        }
        self.map_window(window, location, false);
        self.queue_redraw();
        // A launcher (dmenu) grabs the keyboard in X, which only gets keys
        // while one of Xwayland's surfaces has it: it gets the keyboard, out
        // of the focus history, and `unmapped_window` gives it back. Not
        // over the lock screen or a layer surface's exclusive keyboard.
        if takes_keyboard && !self.is_locked() && self.exclusive_layer().is_none() {
            debug!(
                class = surface.class(),
                "X11 override-redirect window takes the keyboard"
            );
            self.dismiss_popup_grab();
            self.set_keyboard_focus(Some(surface.into()), SERIAL_COUNTER.next_serial());
        }
    }

    fn unmapped_window(&mut self, _xwm: XwmId, surface: X11Surface) {
        let was_focused = self
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .is_some_and(|focus| focus == surface.clone().into());
        let parent = self
            .window_for_x11(&surface)
            .and_then(|window| self.take_closed_window(&window, true));
        if !surface.is_override_redirect() {
            let _ = surface.set_mapped(false);
            // Withdrawn: EWMH has the window manager remove its
            // `_NET_WM_STATE`. The states Pila writes there would otherwise
            // read back as its app asking when it maps again
            // (`map_window_request`: kept on top, on all workspaces, urgent,
            // minimized, maximized, fullscreen, modal).
            let _ = surface.set_above(false);
            let _ = surface.set_sticky(false);
            let _ = surface.set_demands_attention(false);
            let _ = surface.set_hidden(false);
            let _ = surface.set_maximized(false);
            let _ = surface.set_fullscreen(false);
            let _ = surface.set_modal(false);
        }
        if was_focused {
            // A launcher closing over another one still open (its own
            // popup taking the keyboard too) gives the keyboard back to it,
            // not to the window under both.
            let launcher_below = surface
                .is_override_redirect()
                .then(|| {
                    self.space
                        .elements()
                        .rev()
                        .filter(|w| w.user_data().get::<TookKeyboard>().is_some())
                        .filter_map(|w| w.x11_surface())
                        .find(|x11| **x11 != surface)
                        .cloned()
                })
                .flatten()
                .filter(|_| !self.is_locked() && self.exclusive_layer().is_none());
            match launcher_below {
                Some(launcher) => {
                    self.set_keyboard_focus(Some(launcher.into()), SERIAL_COUNTER.next_serial())
                }
                None => self.focus_after_closing(parent),
            }
        }
        self.queue_redraw();
        self.arm_xwayland_idle_check();
    }

    fn destroyed_window(&mut self, _xwm: XwmId, _surface: X11Surface) {}

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        surface: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        // Sizes are honored, and so are places: before Pila manages the
        // window as they are, after only for a floating window on the
        // screen and not being dragged (Wine moving its windows, a game
        // going to 0,0), kept on an output with Pila's title bar on it. A
        // fullscreen, maximized or snapped window keeps the size and place
        // it was given (a game changing resolution would end up smaller and
        // still marked fullscreen): X is told them again.
        let mut geo = surface.last_configure();
        let window = self.window_for_x11(&surface);
        if window.as_ref().is_some_and(crate::snap::is_placed) {
            let _ = surface.configure(geo);
            return;
        }
        // Within what Pila draws: past it (`wmctrl -e` with a negative size
        // reads as 65535) its buffers wouldn't show.
        let extent = |asked: u32| asked.clamp(1, crate::surface_limits::MAX_EXTENT as u32) as i32;
        if let Some(w) = w {
            geo.size.w = extent(w);
        }
        if let Some(h) = h {
            geo.size.h = extent(h);
        }
        let start = Point::from((x.unwrap_or(geo.loc.x), y.unwrap_or(geo.loc.y)));
        match window {
            None => geo.loc = start,
            Some(window)
                if start != geo.loc
                    && self.space.element_location(&window).is_some()
                    && self.grabbed_window().as_ref() != Some(&window) =>
            {
                if let Some(loc) = self.x11_place_asked(&window, &surface, start, geo.size) {
                    debug!(class = surface.class(), ?loc, "X11 window moves itself");
                    let extents = surface.frame_extents();
                    geo.loc = loc - Point::from((extents.left, extents.top));
                    self.move_window(&window, loc);
                }
            }
            Some(_) => {}
        }
        let _ = surface.configure(geo);
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        surface: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _above: Option<u32>,
    ) {
        // Override-redirect windows move themselves; follow them. Where it
        // is in the stack stays Pila's: keeping menus above the windows
        // restacks them in X (`keep_on_top`), and each ConfigureNotify that
        // brings raising one again would reorder the others, a loop of
        // restacks and redraws that never ends.
        if !surface.is_override_redirect() {
            return;
        }
        let Some(window) = self.window_for_x11(&surface) else {
            return;
        };
        match self.space.element_location(&window) {
            Some(loc) if loc == geometry.loc => {}
            Some(_) => self.move_window(&window, geometry.loc),
            None => {
                self.map_window(window, geometry.loc, false);
                self.queue_redraw();
            }
        }
    }

    fn property_notify(&mut self, _xwm: XwmId, surface: X11Surface, property: WmWindowProperty) {
        // The urgency hint (`urgency.rs`).
        if property == WmWindowProperty::Hints {
            if let Some(window) = self.window_for_x11(&surface) {
                let urgent = surface.hints().is_some_and(|hints| hints.urgent);
                self.x11_urgency_hint(&window, urgent);
            }
        }
        // The shadow it draws changed (GTK drops it when maximized or
        // tiled): what it shows fills its place again, or stays where it is
        // with X told where the window now starts.
        if property == WmWindowProperty::FrameExtents {
            if let Some(window) = self.window_for_x11(&surface) {
                self.x11_frame_extents_changed(&window);
            }
        }
        // Its app fades it: drawn with it from now on.
        if property == WmWindowProperty::Opacity {
            if let Some(window) = self.window_for_x11(&surface) {
                self.queue_redraw_window(&window);
                self.overview_committed(&window);
            }
        }
        if property == WmWindowProperty::TransientFor {
            if let Some(window) = self.window_for_x11(&surface) {
                self.transient_parent_changed(&window);
            }
        }
        // The title bar and taskbars show the title, the overview both;
        // decorations may change. Its outputs redraw, as a Wayland window's
        // (`XdgShellHandler::title_changed`).
        if matches!(
            property,
            WmWindowProperty::Title | WmWindowProperty::Class | WmWindowProperty::MotifHints
        ) {
            if let Some(window) = self.window_for_x11(&surface) {
                self.update_foreign_toplevel_x11(&window);
                self.queue_redraw_window(&window);
                self.overview_committed(&window);
                // The title bar it may have lost, measured out of what's
                // redrawn above: its place, which can be on an output the
                // window itself isn't on.
                if property == WmWindowProperty::MotifHints {
                    if let Some(loc) = self.space.element_location(&window) {
                        let height = crate::decoration::TITLE_BAR_HEIGHT;
                        self.queue_redraw_rect(Rectangle::new(
                            (loc.x, loc.y - height).into(),
                            (window.geometry().size.w, height).into(),
                        ));
                    }
                    self.x11_title_bar_changed(&window, &surface);
                } else {
                    self.rules_maybe_changed(&window);
                }
            }
        }
    }

    // `_NET_WM_STATE_ABOVE`, `_STICKY` and `_DEMANDS_ATTENTION`: Pila's own
    // always on top, on all workspaces and urgency.
    fn above_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_on_top(&surface, true);
    }

    fn unabove_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_on_top(&surface, false);
    }

    fn stick_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_on_all_workspaces(&surface, true);
    }

    /// `_NET_WM_DESKTOP` asked once mapped: all workspaces, as sticky is.
    /// One workspace isn't taken: Pila publishes no `_NET_CURRENT_DESKTOP`,
    /// so an app meaning the one shown names 0 (GTK 3 unsticking a window,
    /// Qt opening one), which would take its window to the first.
    fn space_assignment_request(
        &mut self,
        _xwm: XwmId,
        surface: X11Surface,
        assignment: SpaceAssignment,
    ) {
        match assignment {
            SpaceAssignment::All => self.x11_on_all_workspaces(&surface, true),
            SpaceAssignment::Single(desktop) => {
                debug!(
                    desktop,
                    "X11 window asking for one workspace: left where it is"
                );
            }
        }
    }

    fn unstick_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_on_all_workspaces(&surface, false);
    }

    /// The app drew the size an interactive resize gave it (or took longer
    /// than Smithay waits): see `configure_shown_synced`.
    fn sync_request_acked(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_resize_drawn(&surface);
    }

    fn sync_request_timeout(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_resize_drawn(&surface);
    }

    fn demands_attention_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(window) = self.window_for_x11(&surface) {
            self.set_urgent(&window, true);
        }
    }

    fn undemands_attention_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(window) = self.window_for_x11(&surface) {
            self.set_urgent(&window, false);
        }
    }

    /// `_NET_ACTIVE_WINDOW`: an X11 app bringing a window of its own to the
    /// front (Steam, a chat app raising itself). X has no tokens: allowed
    /// when the focused window is the same app's (one window of it
    /// activating another), as xdg-activation allows a token for input the
    /// app had; otherwise the window is only marked urgent. So is it when
    /// its time is older than the focused window's last input (`x11_focus.rs`):
    /// the app asked before what you did since.
    fn active_window_request(
        &mut self,
        _xwm: XwmId,
        surface: X11Surface,
        timestamp: u32,
        currently_active: Option<X11Surface>,
    ) {
        let Some(window) = self.window_for_x11(&surface) else {
            return;
        };
        let focused = self.focused_window();
        let focused_x11 = focused.as_ref().and_then(|f| f.x11_surface());
        let same_app = focused_x11.is_some_and(|f| {
            Some(f) == currently_active.as_ref() || (f.pid().is_some() && f.pid() == surface.pid())
        });
        let stale = timestamp != 0 && self.x11_input_since(timestamp);
        if same_app && !stale {
            self.activate_window(&window);
        } else {
            debug!(
                class = surface.class(),
                same_app, stale, "X11 activation from another app or stale: urgent"
            );
            self.set_urgent(&window, true);
        }
    }

    /// X's focus set by an app itself (`XSetInputFocus`: Java, Tk, SDL), where
    /// the keys Xwayland gets go: Pila's follows it to another window of the
    /// app that has the keyboard, and it's put back otherwise, but not to an
    /// app that keeps taking it (`MAX_FOCUS_RESTORES`): it has it until Pila
    /// focuses another X11 window, or none.
    fn focus_taken(&mut self, _xwm: XwmId, surface: Option<X11Surface>) {
        if let Some(surface) = &surface {
            if self.x11_app_focused(surface) {
                // Its menu, taking its own keys.
                if surface.is_override_redirect() {
                    return;
                }
                if let Some(window) = self.window_for_x11(surface) {
                    self.activate_window(&window);
                }
            }
        }
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        let given = match &focus {
            Some(KeyboardFocus::X11(focused)) => Some(focused),
            _ => None,
        };
        if surface.is_some() && surface.as_ref() == given {
            return;
        }
        let to = surface.map(|s| s.class());
        let restores = &mut self.xwayland.focus_restores;
        if !may_again(restores, Instant::now(), MAX_FOCUS_RESTORES, FOCUS_WINDOW) {
            debug!(to, "X's focus set by an X11 app: left there");
            return;
        }
        if restores.len() == MAX_FOCUS_RESTORES {
            warn!(to, "X11 apps keep taking X's focus: not put back for now");
        }
        debug!(to, "X's focus set by an X11 app: put back");
        if let Some(wm) = &self.xwayland.wm {
            if let Err(err) = wm.restore_focus() {
                warn!(%err, "failed to put X's focus back");
            }
        }
    }

    fn skip_taskbar_changed(&mut self, _xwm: XwmId, _surface: X11Surface) {
        self.refresh_toplevels();
    }

    fn minimize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(window) = self.window_for_x11(&surface) {
            self.minimize_window(&window);
        }
    }

    fn unminimize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(window) = self
            .window_for_x11(&surface)
            .filter(|w| self.is_minimized(w))
        {
            // As a taskbar's unminimize: on its own workspace, nothing
            // while locked.
            self.activate_window(&window);
        }
    }

    fn modal_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_modal_request(&surface, true);
    }

    fn unmodal_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_modal_request(&surface, false);
    }

    fn maximize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_fill_request(&surface, |_, fullscreen| (true, fullscreen));
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_fill_request(&surface, |_, fullscreen| (false, fullscreen));
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_fill_request(&surface, |maximized, _| (maximized, true));
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        self.x11_fill_request(&surface, |maximized, _| (maximized, false));
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        surface: X11Surface,
        _button: u32,
        edges: X11ResizeEdge,
    ) {
        // `_NET_WM_MOVERESIZE` from the client's own frame or handles.
        let (Some(window), Some(start)) = (self.window_for_x11(&surface), x11_grab(self, &surface))
        else {
            return;
        };
        self.begin_resize(window, edges.into(), start, SERIAL_COUNTER.next_serial());
    }

    // Selections (clipboard, primary) the other way: X11 apps set and read
    // them. Only the X11 app with keyboard focus may read, like Wayland's
    // data device; one refused hears of them again when it may
    // (`reoffer_refused_selections`).
    fn allow_selection_access(&mut self, xwm: XwmId, _selection: SelectionTarget) -> bool {
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        let allowed = matches!(
            &focus,
            Some(KeyboardFocus::X11(window)) if window.xwm_id() == Some(xwm)
        );
        debug!(allowed, ?focus, "X11 app asks to read a selection");
        self.xwayland.selection_refused |= !allowed;
        allowed
    }

    fn new_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        // While locked, no X11 app is focused nor can be: none takes the
        // clipboard (a Wayland app would paste it after the unlock).
        if self.is_locked() {
            debug!(?selection, "an X11 selection refused while locked");
            return;
        }
        // X's own now: nothing of Wayland's to offer a later X.
        match selection {
            SelectionTarget::Clipboard => self.xwayland.clipboard = None,
            SelectionTarget::Primary => self.xwayland.primary = None,
        }
        match selection {
            SelectionTarget::Clipboard => {
                set_data_device_selection(&self.display_handle, &self.seat, mime_types, ())
            }
            SelectionTarget::Primary => {
                set_primary_selection(&self.display_handle, &self.seat, mime_types, ())
            }
        }
    }

    fn send_selection(
        &mut self,
        _xwm: XwmId,
        selection: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
    ) {
        let result = match selection {
            SelectionTarget::Clipboard => {
                request_data_device_client_selection(&self.seat, mime_type, fd)
                    .map_err(|e| e.to_string())
            }
            SelectionTarget::Primary => request_primary_client_selection(&self.seat, mime_type, fd)
                .map_err(|e| e.to_string()),
        };
        if let Err(err) = result {
            warn!(
                err,
                ?selection,
                "failed to send a Wayland selection to an X11 app"
            );
        }
    }

    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        self.x11_cleared_selection(selection);
    }

    fn move_request(&mut self, _xwm: XwmId, surface: X11Surface, _button: u32) {
        let (Some(window), Some(start)) = (self.window_for_x11(&surface), x11_grab(self, &surface))
        else {
            return;
        };
        self.begin_move(
            window,
            start,
            SERIAL_COUNTER.next_serial(),
            crate::grabs::move_grab::MoveStart::TitleBar,
        );
    }
}

impl Pila {
    /// An X11 app gave up a selection it set (or Xwayland went away).
    fn x11_cleared_selection(&mut self, selection: SelectionTarget) {
        // Only clear what X11 set (pila's selection user data); a Wayland
        // client's selection stays.
        match selection {
            SelectionTarget::Clipboard => {
                if current_data_device_selection_userdata(&self.seat).is_some() {
                    clear_data_device_selection(&self.display_handle, &self.seat)
                }
            }
            SelectionTarget::Primary => {
                if current_primary_selection_userdata(&self.seat).is_some() {
                    clear_primary_selection(&self.display_handle, &self.seat)
                }
            }
        }
    }
}

impl Pila {
    /// Maximize/fullscreen requests from X11 clients. Before mapping, only the
    /// flags are set; `map_window_request` applies them.
    fn x11_fill_request(
        &mut self,
        surface: &X11Surface,
        f: impl FnOnce(bool, bool) -> (bool, bool),
    ) {
        let (maximized, fullscreen) = f(surface.is_maximized(), surface.is_fullscreen());
        match self.window_for_x11(surface) {
            // As for a Wayland window: a state it's already in changes
            // nothing (Smithay passes on an unfullscreen of a window that
            // isn't).
            Some(window) => {
                self.request_fill_state(&window, maximized, fullscreen);
            }
            None => {
                let _ = surface.set_maximized(maximized);
                let _ = surface.set_fullscreen(fullscreen);
            }
        }
    }

    /// `_NET_WM_STATE_MODAL` asked for or taken back: X keeps the state
    /// (`X11Surface::is_modal` reads it, as `transients.rs` does), and a
    /// mapped dialog turning modal takes the focus from its parent.
    fn x11_modal_request(&mut self, surface: &X11Surface, modal: bool) {
        if let Err(err) = surface.set_modal(modal) {
            warn!(?err, "failed to set an X11 window's modal state");
            return;
        }
        if let Some(window) = self.window_for_x11(surface) {
            self.modal_changed(&window, modal);
        }
    }
}

impl Pila {
    /// The cursor X shows over a window that sets none (most X11 apps set
    /// none for their main area): the theme's arrow, at its size, rather
    /// than X's own. Set when the window manager starts and whenever the
    /// theme has loaded (`cursor_loaded`), a reload's too, with XSETTINGS.
    pub(crate) fn set_x11_default_cursor(&mut self) {
        self.set_xsettings();
        let Some(wm) = self.xwayland.wm.as_mut() else {
            return;
        };
        let cursor = self
            .cursor_theme
            .get(smithay::input::pointer::CursorIcon::Default, 1);
        let image = &cursor.image;
        let (Ok(width), Ok(height), Ok(x), Ok(y)) = (
            u16::try_from(image.width),
            u16::try_from(image.height),
            u16::try_from(image.hotspot.0),
            u16::try_from(image.hotspot.1),
        ) else {
            return;
        };
        // Argb8888 (B, G, R, A in memory) to the R, G, B, A X is given.
        let rgba: Vec<u8> = image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[b, g, r, a]| [r, g, b, a])
            .collect();
        if rgba.len() < usize::from(width) * usize::from(height) * 4 {
            return;
        }
        if let Err(err) = wm.set_cursor(&rgba, (width, height).into(), (x, y).into()) {
            warn!(?err, "couldn't set X's default cursor");
        }
    }

    /// What X11 apps that read XSETTINGS (GTK on X) take from the desktop:
    /// the cursor theme and its size, Pila's, and the DPI they're drawn at
    /// (96: Xwayland runs at scale 1, and Pila scales its windows). With
    /// the default cursor (`set_x11_default_cursor`), so a reload's theme
    /// too.
    fn set_xsettings(&mut self) {
        use smithay::xwayland::xwm::settings::Value;
        let Some(wm) = self.xwayland.wm.as_mut() else {
            return;
        };
        let size = i32::try_from(self.cursor_theme.size()).unwrap_or(24);
        let settings = [
            (
                "Gtk/CursorThemeName".to_string(),
                Value::String(self.cursor_theme.name().to_string()),
            ),
            ("Gtk/CursorThemeSize".to_string(), Value::Integer(size)),
            // In 1/1024ths of a dot per inch.
            ("Xft/DPI".to_string(), Value::Integer(96 * 1024)),
        ];
        if let Err(err) = wm.set_xsettings(settings.into_iter()) {
            warn!(?err, "couldn't set XSETTINGS");
        }
    }

    /// Where an X11 window whose app asks for X's rectangle `start`, `size`
    /// (its shadow included) shows: there, but low enough for Pila's title
    /// bar to stay on the output it's mostly on; `None` if that's on no
    /// output.
    fn x11_place_asked(
        &self,
        window: &Window,
        x11: &X11Surface,
        start: Point<i32, Logical>,
        size: smithay::utils::Size<i32, Logical>,
    ) -> Option<Point<i32, Logical>> {
        // A shadow wider than the window leaves nothing shown, not a
        // negative size.
        let shown = Rectangle::new(start, size) - x11.frame_extents();
        // The whole output, not its usable area: over a panel is where the
        // app asked.
        let output = self.output_overlapping(shown)?;
        let output = self.space.output_geometry(&output)?;
        let bar = crate::decoration::layout_offset(window, false);
        Some(Point::from((
            shown.loc.x,
            shown.loc.y.max(output.loc.y + bar),
        )))
    }

    /// An X11 window may have dropped its title bar or taken one
    /// (`_MOTIF_WM_HINTS`): filled or snapped, it fills its place again,
    /// with or without it; floating, its new bar stays on the output.
    fn x11_title_bar_changed(&mut self, window: &Window, surface: &X11Surface) {
        if !crate::snap::is_placed(window) {
            let at = self.space.element_location(window);
            let asked = surface.last_configure();
            if let Some(loc) = at
                .and_then(|_| self.x11_place_asked(window, surface, asked.loc, asked.size))
                .filter(|loc| Some(*loc) != at)
            {
                self.move_window(window, loc);
            }
        }
        self.x11_frame_extents_changed(window);
    }

    /// An X11 app asking for its window to be always on top, or not.
    fn x11_on_top(&mut self, surface: &X11Surface, on: bool) {
        if let Some(window) = self.window_for_x11(surface) {
            if crate::stacking::is_always_on_top(&window) != on {
                self.toggle_always_on_top(&window);
            }
        }
    }

    /// An X11 app asking for its window to be on all workspaces, or not.
    fn x11_on_all_workspaces(&mut self, surface: &X11Surface, on: bool) {
        if let Some(window) = self.window_for_x11(surface) {
            if crate::stacking::is_on_all_workspaces(&window) != on {
                self.toggle_all_workspaces(&window);
            }
        }
    }
}

/// Configure an X11 window so that what it shows (its geometry, without the
/// shadow it draws around: `_GTK_FRAME_EXTENTS`) is `shown`: X gets the
/// rectangle with the shadow.
pub fn configure_shown(x11: &X11Surface, shown: Rectangle<i32, Logical>) {
    let _ = x11.configure(shown + x11.frame_extents());
}

/// `configure_shown` for an interactive resize, in step with the app's
/// drawing where it takes `_NET_WM_SYNC_REQUEST` (Steam, Electron, Java,
/// Wine): one size in flight, a newer one held by Smithay until the app has
/// drawn it, and X's commits held meanwhile, so no edge shows a size the app
/// hasn't drawn. Whether X has it now (an app without sync, or the same
/// size); else the window moves to it when the app has drawn it
/// (`Pila::x11_resize_drawn`). Moving it meanwhile would tell X its place,
/// a configure, which drops the sync.
pub fn configure_shown_synced(x11: &X11Surface, shown: Rectangle<i32, Logical>) -> bool {
    let rect = shown + x11.frame_extents();
    let _ = x11.configure_with_sync(rect, None);
    x11.last_configure() == rect
}

impl Pila {
    /// An X11 app drew the size an interactive resize gave it, or took too
    /// long: its window goes where that size was asked for, as X has it
    /// (`configure_shown_synced`), so the edge opposite the one dragged
    /// stays put.
    fn x11_resize_drawn(&mut self, x11: &X11Surface) {
        let Some(window) = self.window_for_x11(x11) else {
            return;
        };
        let extents = x11.frame_extents();
        let loc = x11.last_configure().loc + Point::from((extents.left, extents.top));
        if self
            .space
            .element_location(&window)
            .is_some_and(|at| at != loc)
        {
            self.move_window(&window, loc);
        }
    }
}

/// The pointer grab a client-initiated X11 move/resize starts from: the
/// button must still be held (an implicit grab) on that window's surface,
/// like `check_grab` for xdg windows.
fn x11_grab(state: &Pila, surface: &X11Surface) -> Option<PointerGrabStartData<Pila>> {
    let pointer = state.seat.get_pointer()?;
    let start = pointer.grab_start_data()?;
    let (focus, _) = start.focus.as_ref()?;
    let same = surface
        .wl_surface()
        .is_some_and(|wl| focus.surface() == Some(&wl));
    (same && !state.is_locked()).then_some(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xwayland_stops_restarting_if_it_keeps_dying() {
        let start = Instant::now();
        let mut failures = Vec::new();
        let mut may_restart = |now| may_again(&mut failures, now, MAX_RESTARTS, RESTART_WINDOW);
        for _ in 0..MAX_RESTARTS {
            assert!(may_restart(start));
        }
        assert!(!may_restart(start + Duration::from_secs(1)));
        assert!(may_restart(start + RESTART_WINDOW));
    }

    #[test]
    fn xwayland_is_idle_with_only_pilas_own_clients_left() {
        assert!(all_ours(3, &[8, 7, 7], &[7, 8]));
        assert!(!all_ours(4, &[8, 7, 7, 9], &[7, 8]));
        // A client X can't name the process of isn't taken for pila's.
        assert!(!all_ours(4, &[8, 7, 7], &[7, 8]));
    }

    #[test]
    fn x11_sockets_are_only_trusted_in_a_directory_of_root_or_the_user() {
        assert!(trusted_socket_dir(true, 0, 0o1777, 1000));
        assert!(trusted_socket_dir(true, 1000, 0o1777, 1000));
        assert!(trusted_socket_dir(true, 1000, 0o755, 1000));
        assert!(!trusted_socket_dir(true, 1001, 0o1777, 1000));
        // A symlink (to a directory of anyone's) isn't the directory.
        assert!(!trusted_socket_dir(false, 0, 0o1777, 1000));
        // Writable by all but not sticky: anyone may replace the socket.
        assert!(!trusted_socket_dir(true, 0, 0o777, 1000));
        // Writable by the group, not sticky either.
        assert!(!trusted_socket_dir(true, 0, 0o775, 1000));
        assert!(trusted_socket_dir(true, 0, 0o1775, 1000));
    }
}
