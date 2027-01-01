//! The IPC socket, what `pila msg` talks to (`ipc_client.rs`):
//! `$XDG_RUNTIME_DIR/pila-<WAYLAND_DISPLAY>.sock`, in `PILA_SOCKET` for the
//! programs pila starts. One JSON request per line, one JSON response per line.
//! The format is public: `docs/IPC.md` says what it guarantees.
//!
//! It's on the event loop, so nothing here may block or take long whatever a
//! client does: reads and writes don't block, what a client hasn't read waits in
//! a queue, and a client past a limit is disconnected. Answers are only built
//! when asked for.
//!
//! A client may `subscribe` to events: whole snapshots of the windows,
//! workspaces, outputs, keyboard layouts, colors, the window switch, captures,
//! whether the config file is in use, or the layer surfaces, sent first as
//! they are and then whenever one changes (`Pila::send_ipc_events`, from
//! `after_frames`, where the taskbars hear about windows too, and the layer
//! surfaces are as drawn; the layouts every loop iteration,
//! `send_keyboard_events`; the switch in the iteration it changed,
//! `send_switch_events`; the colors when the config is applied,
//! `send_colors_event`; the config when it's read again, `send_config_event`).
//! A change that may come with no frame at all (the monitors turned off) sends
//! them anyway (`ipc_events_due`). Each subscriber
//! keeps the last snapshot it got of each kind; with none, nothing is built.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io::{Read, Write},
    net::Shutdown,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    rc::Rc,
    rc::Weak,
};

use serde_json::{json, Value};
use smithay::{
    desktop::{layer_map_for_output, Window},
    reexports::calloop::{generic::Generic, Interest, Mode, PostAction, RegistrationToken},
    utils::{IsAlive, SERIAL_COUNTER},
    wayland::shell::wlr_layer::{ExclusiveZone, KeyboardInteractivity, Layer},
};
use tracing::{debug, info, warn};

use crate::{
    config::Action,
    fill::fill_state,
    foreign_toplevel::{identifier, title_and_app_id},
    snap,
    stacking::{is_always_on_top, is_on_all_workspaces},
    workspaces::is_override_redirect,
    Pila,
};

/// Raised when a field is removed or changes meaning; adding one doesn't.
const PROTOCOL: u32 = 4;
/// The longest request. Longer means a client that's wrong.
const MAX_REQUEST: usize = 64 * 1024;
/// How much a client may leave unread before it's disconnected.
const MAX_UNREAD: usize = 1024 * 1024;
const MAX_CLIENTS: usize = 32;
/// Reads per wake, so that a client sending nonstop can't hold the loop (the
/// source stays ready, and the rest comes next time round).
const READS_PER_WAKE: usize = 16;
/// Requests answered per wake: thousands in one write would hold the loop
/// for a frame or more. The rest are answered from an idle callback, after
/// the loop's other sources (`answer_some`).
const REQUESTS_PER_WAKE: usize = 64;

/// One client's state, shared by its read source and, while it's behind, its
/// write source. Dropped with the last of them, which frees its place.
struct Client {
    stream: UnixStream,
    /// Read, waiting for the end of a line.
    pending: Vec<u8>,
    /// Answered, waiting to be written.
    unread: Vec<u8>,
    /// Written right after the answer being built: a new subscriber's first
    /// events.
    after_answer: Vec<u8>,
    writing: bool,
    /// An idle callback is queued to answer the rest of `pending`.
    continuing: bool,
    /// The client reached EOF (`shutdown(SHUT_WR)`) and its read source is gone.
    at_end: bool,
    /// It was ended (`disconnect`), maybe from inside one of its own requests.
    gone: bool,
    /// Watches for peer hangup (`EPOLLHUP`) on a half-closed subscriber so
    /// closing its socket frees its slot even if no event fires.
    hangup: Option<RegistrationToken>,
    clients: Rc<Cell<usize>>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.clients.set(self.clients.get() - 1);
    }
}

impl Client {
    /// Whether `pending` holds a whole request.
    fn has_request(&self) -> bool {
        self.pending.contains(&b'\n')
    }

    /// Write what fits. An error means the client is gone.
    fn flush(&mut self) -> std::io::Result<()> {
        let mut written = 0;
        let result = loop {
            if written == self.unread.len() {
                break Ok(());
            }
            match (&self.stream).write(&self.unread[written..]) {
                Ok(0) => break Err(std::io::ErrorKind::WriteZero.into()),
                Ok(n) => written += n,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break Ok(()),
                Err(err) => break Err(err),
            }
        };
        self.unread.drain(..written);
        result
    }
}

/// Open the socket. Without it pila works all the same, so a failure is logged.
pub fn init(state: &mut Pila) {
    if let Err(err) = open(state) {
        warn!(%err, "no IPC socket: pila msg won't work");
    }
}

/// The IPC socket's name in `$XDG_RUNTIME_DIR` for the Wayland socket
/// `display`: `pila-<display>.sock`, where `pila msg` looks for it.
pub(crate) fn socket_file_name(display: impl AsRef<std::ffi::OsStr>) -> std::ffi::OsString {
    let mut name = std::ffi::OsString::from("pila-");
    name.push(display);
    name.push(".sock");
    name
}

fn open(state: &mut Pila) -> std::io::Result<()> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| std::io::Error::other("XDG_RUNTIME_DIR is not set"))?;
    let path = dir.join(socket_file_name(&state.socket_name));
    // Left by a pila that crashed: the Wayland socket's name is ours now.
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let clients = Rc::new(Cell::new(0));
    let mut spare = crate::accept::Spare::new("an IPC client");
    state
        .loop_handle
        .insert_source(
            Generic::new(listener, Interest::READ, Mode::Level),
            move |_, listener, state| {
                loop {
                    match listener.accept() {
                        Ok((stream, _)) if clients.get() >= MAX_CLIENTS => {
                            debug!("IPC: too many clients");
                            drop(stream);
                        }
                        Ok((stream, _)) => add_client(state, stream, &clients, &mut spare),
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(err) => {
                            if !spare.failed(&err, || listener.accept().map(|_| true)) {
                                break;
                            }
                        }
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    info!(path = %path.display(), "IPC socket");
    state.ipc_socket = Some(path);
    Ok(())
}

/// Remove the socket when pila quits.
pub fn close(state: &Pila) {
    if let Some(path) = &state.ipc_socket {
        let _ = std::fs::remove_file(path);
    }
}

fn add_client(
    state: &mut Pila,
    stream: UnixStream,
    clients: &Rc<Cell<usize>>,
    spare: &mut crate::accept::Spare,
) {
    if let Err(err) = stream.set_nonblocking(true) {
        warn!(?err, "IPC: client setup failed");
        return;
    }
    // The socket is in the user's runtime directory, which only the user
    // may enter; root aside, anyone else is turned away all the same.
    match peer_uid(&stream) {
        // SAFETY: geteuid has no failure modes or preconditions.
        Ok(uid) if uid == 0 || uid == unsafe { libc::geteuid() } => {}
        Ok(uid) => {
            warn!(uid, "IPC: a client of another user turned away");
            return;
        }
        Err(err) => {
            warn!(?err, "IPC: can't tell who a client is; turned away");
            return;
        }
    }
    // Taken with the last free descriptor, there's none left for the copy
    // its source reads: turned away as if `accept` had failed.
    let source = match stream.try_clone() {
        Ok(source) => source,
        Err(err) => {
            spare.turned_away(&err);
            return;
        }
    };
    clients.set(clients.get() + 1);
    let client = Rc::new(RefCell::new(Client {
        stream,
        pending: Vec::new(),
        unread: Vec::new(),
        after_answer: Vec::new(),
        writing: false,
        continuing: false,
        at_end: false,
        gone: false,
        hangup: None,
        clients: clients.clone(),
    }));
    let result = state.loop_handle.insert_source(
        Generic::new(source, Interest::READ, Mode::Level),
        move |_, _, state| Ok(client_readable(state, &client)),
    );
    if let Err(err) = result {
        warn!(?err, "IPC: client setup failed");
    }
}

/// The user id of the process at the other end of `stream`.
fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    use std::os::fd::AsRawFd;
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `credentials` is a `ucred` and `len` its size, as SO_PEERCRED
    // fills; the descriptor is `stream`'s, open while it's borrowed.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut credentials).cast(),
            &raw mut len,
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(credentials.uid)
}

fn client_readable(state: &mut Pila, client: &Rc<RefCell<Client>>) -> PostAction {
    // Requests already read and not answered yet go first: read no more
    // until they are, so what's held stays bounded.
    let at_end = !client.borrow().has_request() && read_some(client);
    if at_end {
        client.borrow_mut().at_end = true;
    }
    if answer_some(state, client).is_err() {
        return disconnect(state, client);
    }
    if at_end {
        // The write source, if any, keeps the client until it's all written,
        // and a queued `continue_later` until its requests are answered; a
        // subscriber stays alive via a hangup watcher until the peer closes.
        let weak = Rc::downgrade(client);
        if state.ipc_events.list.iter().any(|s| s.client.ptr_eq(&weak)) {
            watch_hangup(state, client);
        }
        PostAction::Remove
    } else {
        PostAction::Continue
    }
}

/// Read up to `READS_PER_WAKE` chunks into `pending`; whether the client
/// is done sending.
fn read_some(client: &Rc<RefCell<Client>>) -> bool {
    let mut chunk = [0u8; 4096];
    for _ in 0..READS_PER_WAKE {
        // Bound first: reading doesn't borrow the client while it's filled.
        let read = (&client.borrow().stream).read(&mut chunk);
        match read {
            Ok(0) => return true,
            Ok(n) => client.borrow_mut().pending.extend_from_slice(&chunk[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return false,
            Err(_) => return true,
        }
    }
    false
}

/// Answer up to `REQUESTS_PER_WAKE` of the requests read, in order, the
/// rest later (`continue_later`). An error means the client is to go.
fn answer_some(state: &mut Pila, client: &Rc<RefCell<Client>>) -> Result<(), ()> {
    // Where the next request starts: `pending` is drained once, at the end
    // (each request drained apart would move the rest each time).
    let mut start = 0;
    for _ in 0..REQUESTS_PER_WAKE {
        let line = {
            let client = client.borrow();
            let Some(len) = client.pending[start..].iter().position(|b| *b == b'\n') else {
                break;
            };
            let line = client.pending[start..start + len].to_vec();
            start += len + 1;
            line
        };
        if line.len() >= MAX_REQUEST {
            return Err(());
        }
        let mut text = respond(state, client, &line).to_string();
        // Its own request found it gone (an event of it couldn't be
        // written): `pending` is empty by now.
        if client.borrow().gone {
            return Err(());
        }
        text.push('\n');
        {
            let mut client = client.borrow_mut();
            client.unread.extend_from_slice(text.as_bytes());
            let events = std::mem::take(&mut client.after_answer);
            client.unread.extend_from_slice(&events);
        }
        if client.borrow().unread.len() > MAX_UNREAD {
            // Written as it goes: only what it really left unread counts.
            let flushed = client.borrow_mut().flush();
            if flushed.is_err() || client.borrow().unread.len() > MAX_UNREAD {
                debug!("IPC: a client isn't reading");
                return Err(());
            }
        }
    }
    let more = {
        let mut client = client.borrow_mut();
        client.pending.drain(..start);
        client.has_request()
    };
    if !more && client.borrow().pending.len() > MAX_REQUEST {
        debug!("IPC: a request is too long");
        return Err(());
    }
    if client.borrow_mut().flush().is_err() {
        return Err(());
    }
    write_the_rest(state, client);
    if more {
        continue_later(state, client);
    }
    Ok(())
}

/// Answer more of the client's requests after the loop's other sources: its
/// socket may have nothing new to wake its read source.
fn continue_later(state: &mut Pila, client: &Rc<RefCell<Client>>) {
    if std::mem::replace(&mut client.borrow_mut().continuing, true) {
        return;
    }
    let client = client.clone();
    state.loop_handle.insert_idle(move |state| {
        client.borrow_mut().continuing = false;
        if answer_some(state, &client).is_err() {
            disconnect(state, &client);
        }
    });
    state.wake.ping();
}

fn remove_subscriber(state: &mut Pila, client: &Rc<RefCell<Client>>) {
    let weak = Rc::downgrade(client);
    state.ipc_events.list.retain(|s| !s.client.ptr_eq(&weak));
}

/// Watch a half-closed subscriber (`shutdown(SHUT_WR)`) with `Interest::EMPTY`
/// so epoll wakes on `EPOLLHUP` as soon as the peer closes its socket, freeing
/// the client slot without waiting for an event of its subscribed kind.
fn watch_hangup(state: &mut Pila, client: &Rc<RefCell<Client>>) {
    if client.borrow().hangup.is_some() {
        return;
    }
    // Bound first: `disconnect` borrows the client too.
    let source = client.borrow().stream.try_clone();
    let source = match source {
        Ok(source) => source,
        Err(err) => {
            warn!(?err, "IPC: can't watch subscriber hangup");
            disconnect(state, client);
            return;
        }
    };
    let shared = client.clone();
    match state.loop_handle.insert_source(
        Generic::new(source, Interest::EMPTY, Mode::Level),
        move |_, _, state| {
            shared.borrow_mut().hangup = None;
            remove_subscriber(state, &shared);
            Ok(PostAction::Remove)
        },
    ) {
        Ok(token) => client.borrow_mut().hangup = Some(token),
        Err(err) => {
            warn!(?err, "IPC: can't watch subscriber hangup");
            disconnect(state, client);
        }
    }
}

/// End a client: drop its subscription and hangup watcher, and shut down the
/// socket so any other source finds out.
fn disconnect(state: &mut Pila, client: &Rc<RefCell<Client>>) -> PostAction {
    remove_subscriber(state, client);
    if let Some(token) = client.borrow_mut().hangup.take() {
        state.loop_handle.remove(token);
    }
    let mut client = client.borrow_mut();
    client.gone = true;
    // Nothing more answered: a queued `continue_later` finds no request.
    client.pending.clear();
    let _ = client.stream.shutdown(Shutdown::Both);
    PostAction::Remove
}

/// What didn't fit in the socket goes when the client reads some.
fn write_the_rest(state: &mut Pila, client: &Rc<RefCell<Client>>) {
    {
        let client = client.borrow();
        if client.writing || client.unread.is_empty() {
            return;
        }
    }
    // Bound first: `disconnect` borrows the client too.
    let source = client.borrow().stream.try_clone();
    let source = match source {
        Ok(source) => source,
        Err(err) => {
            // Out of fds: what's left would wait forever, and the client
            // with it. It's told by the connection closing.
            warn!(?err, "IPC: can't wait to write");
            disconnect(state, client);
            return;
        }
    };
    client.borrow_mut().writing = true;
    let shared = client.clone();
    let result = state.loop_handle.insert_source(
        Generic::new(source, Interest::WRITE, Mode::Level),
        move |_, _, state| {
            let failed = shared.borrow_mut().flush().is_err();
            if failed {
                shared.borrow_mut().writing = false;
                return Ok(disconnect(state, &shared));
            }
            let mut client = shared.borrow_mut();
            if client.unread.is_empty() {
                client.writing = false;
                return Ok(PostAction::Remove);
            }
            Ok(PostAction::Continue)
        },
    );
    if let Err(err) = result {
        warn!(?err, "IPC: can't wait to write");
        client.borrow_mut().writing = false;
        disconnect(state, client);
    }
}

fn respond(state: &mut Pila, client: &Rc<RefCell<Client>>, line: &[u8]) -> Value {
    let answer = parse_request(line).and_then(|request| handle(state, client, request));
    match answer {
        Ok(Value::Object(mut map)) => {
            map.insert("ok".into(), true.into());
            Value::Object(map)
        }
        Ok(_) => json!({ "ok": true }),
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

/// A request of `pila msg`'s protocol (`docs/IPC.md`), as `parse_request`
/// reads it.
#[derive(Debug, PartialEq)]
pub enum Request {
    Version,
    /// What an event of this kind tells, asked once: the windows, outputs,
    /// workspaces, keyboard layouts, `[colors]` (for clients that look like
    /// Pila), the Mod+Tab in progress, what's capturing the screen (with the
    /// last capture), whether the config file is in use, the layer surfaces.
    State(Kind),
    /// Events of these kinds, from now on.
    Subscribe(Vec<Kind>),
    Focused,
    /// `None` for `"none"`.
    Action(Option<Action>),
    /// By the window's id.
    Focus(String),
    Close(String),
    /// By the window's id; `Focus` brings it back.
    Minimize(String),
    /// The screen shares remembered for apps (`screen_grants.rs`).
    ScreenShares,
    /// Forget one, by its id, or all of them (`None`).
    ForgetScreenShare(Option<String>),
    /// What keeps the screen on now (`idle.rs`).
    IdleInhibitors,
}

/// A line of the protocol as a request, or why it isn't one. Reads it and
/// nothing else, so it can be fuzzed (`fuzz/`): what a request does, and
/// whether it may while locked, is `handle`'s.
pub fn parse_request(line: &[u8]) -> Result<Request, String> {
    let request =
        serde_json::from_slice::<Value>(line).map_err(|err| format!("bad request: {err}"))?;
    let name = request
        .get("request")
        .and_then(Value::as_str)
        .ok_or("a request needs a \"request\" string")?;
    Ok(match name {
        "version" => Request::Version,
        "subscribe" => Request::Subscribe(match request.get("events") {
            None => Kind::ALL.to_vec(),
            Some(Value::Array(names)) if !names.is_empty() => {
                // Each kind once, in the order first named.
                let mut kinds: Vec<Kind> = Vec::new();
                for name in names {
                    let kind = name
                        .as_str()
                        .and_then(Kind::named)
                        .ok_or_else(|| format!("no such events {name}"))?;
                    if !kinds.contains(&kind) {
                        kinds.push(kind);
                    }
                }
                kinds
            }
            Some(_) => return Err("\"events\" is a list of event names".to_string()),
        }),
        "focused" => Request::Focused,
        "action" => Request::Action(Action::parse(string_field(&request, "action")?)?),
        "focus" => Request::Focus(string_field(&request, "id")?.to_string()),
        "close" => Request::Close(string_field(&request, "id")?.to_string()),
        "minimize" => Request::Minimize(string_field(&request, "id")?.to_string()),
        "screen-shares" => Request::ScreenShares,
        "forget-screen-share" => Request::ForgetScreenShare(match request.get("all") {
            Some(Value::Bool(true)) => None,
            _ => Some(string_field(&request, "id")?.to_string()),
        }),
        "idle-inhibitors" => Request::IdleInhibitors,
        other => match Kind::named(other) {
            Some(kind) => Request::State(kind),
            None => return Err(format!("unknown request {other:?}")),
        },
    })
}

fn handle(
    state: &mut Pila,
    client: &Rc<RefCell<Client>>,
    request: Request,
) -> Result<Value, String> {
    match request {
        Request::Version => Ok(json!({ "protocol": PROTOCOL, "version": crate::version() })),
        Request::State(kind) => {
            let mut answer = state.kind_body(kind, false);
            answer.insert("protocol".into(), PROTOCOL.into());
            Ok(Value::Object(answer))
        }
        Request::Subscribe(kinds) => {
            state.subscribe(client, kinds);
            Ok(json!({ "protocol": PROTOCOL }))
        }
        Request::Focused => {
            let window = state.focused_window().and_then(|w| state.ipc_window(&w));
            Ok(json!({ "protocol": PROTOCOL, "window": window }))
        }
        Request::Action(action) => {
            // Not even `quit`: a program mustn't get past the lock screen this
            // way. A few actions get past nothing (`runs_while_locked`).
            if state.is_locked() && !action.as_ref().is_some_and(Action::runs_while_locked) {
                return Err("the session is locked".to_string());
            }
            if let Some(action) = action {
                state.ipc_action(action);
            }
            Ok(json!({}))
        }
        Request::Focus(_) | Request::Close(_) | Request::Minimize(_) if state.is_locked() => {
            Err("the session is locked".to_string())
        }
        Request::Focus(id) => {
            state.activate_window(&named_window(state, &id)?);
            Ok(json!({}))
        }
        Request::Close(id) => {
            let window = named_window(state, &id)?;
            state.request_close(&window);
            Ok(json!({}))
        }
        Request::Minimize(id) => {
            let window = named_window(state, &id)?;
            state.minimize_window(&window);
            Ok(json!({}))
        }
        Request::ScreenShares => Ok(json!({
            "protocol": PROTOCOL,
            "screen_shares": state.ipc_screen_shares(),
        })),
        // Forgetting what isn't read yet would forget nothing, and it would
        // be back once read.
        Request::ForgetScreenShare(_) if !state.screen_grants_read() => Err(
            "the remembered screen shares are not read yet: Pila reads them once it serves \
             the desktop portal"
                .to_string(),
        ),
        // Forgetting takes access away: allowed while locked too.
        Request::ForgetScreenShare(Some(id)) => match state.forget_screen_grant(&id) {
            true => Ok(json!({})),
            false => Err(format!("no screen share remembered as {id:?}")),
        },
        Request::ForgetScreenShare(None) => {
            Ok(json!({ "forgotten": state.forget_screen_grants() }))
        }
        Request::IdleInhibitors => Ok(json!({
            "protocol": PROTOCOL,
            "idle_inhibitors": state.ipc_idle_inhibitors(),
        })),
    }
}

fn string_field<'a>(request: &'a Value, name: &str) -> Result<&'a str, String> {
    request
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("a request needs a {name:?} string"))
}

fn named_window(state: &Pila, id: &str) -> Result<Window, String> {
    state
        .window_for_identifier(id)
        .ok_or_else(|| format!("no window {id:?}"))
}

/// What a client can subscribe to: one snapshot each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Windows,
    Workspaces,
    Outputs,
    Keyboard,
    Colors,
    Switch,
    Captures,
    Config,
    Layers,
}

impl Kind {
    const ALL: [Kind; 9] = [
        Kind::Windows,
        Kind::Workspaces,
        Kind::Outputs,
        Kind::Keyboard,
        Kind::Colors,
        Kind::Switch,
        Kind::Captures,
        Kind::Config,
        Kind::Layers,
    ];
    /// Built after frames are drawn; the rest every loop iteration.
    const AFTER_FRAMES: [Kind; 4] = [Kind::Windows, Kind::Workspaces, Kind::Outputs, Kind::Layers];

    fn name(self) -> &'static str {
        match self {
            Kind::Windows => "windows",
            Kind::Workspaces => "workspaces",
            Kind::Outputs => "outputs",
            Kind::Keyboard => "keyboard",
            Kind::Colors => "colors",
            Kind::Switch => "switch",
            Kind::Captures => "captures",
            Kind::Config => "config",
            Kind::Layers => "layers",
        }
    }

    /// The event's list (or object, for colors and the switch): named as the answer to the request of the same
    /// name has it.
    fn field(self) -> &'static str {
        match self {
            Kind::Keyboard => "layouts",
            other => other.name(),
        }
    }

    fn named(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

struct Subscriber {
    client: Weak<RefCell<Client>>,
    kinds: Vec<Kind>,
    /// The last event of each kind it was sent, by `Kind::ALL`'s order.
    last: [Option<String>; Kind::ALL.len()],
}

/// The clients subscribed to events (`Pila::ipc_events`).
#[derive(Default)]
pub struct Subscribers {
    list: Vec<Subscriber>,
    /// Something changed that no frame may follow (the monitors went off):
    /// `after_frames` sends the events anyway (`send_ipc_events_due`).
    due: bool,
    /// The layouts, and the one in use, the last keyboard event was made
    /// from (`send_keyboard_events`).
    keyboard: Option<(Vec<String>, usize)>,
    /// The window switch changed this iteration (`Pila::switch_changed`).
    switch: bool,
    /// Where each window was in the last windows event, by id: the window
    /// being moved or resized with the pointer stays there until it's let
    /// go, so that a drag sends one event rather than one a frame.
    settled: HashMap<String, serde_json::Map<String, Value>>,
}

/// A premultiplied color as `#rrggbb`, or `#rrggbbaa` when not opaque.
fn hex([r, g, b, a]: [f32; 4]) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let straight = |v: f32| if a > 0.0 { byte(v / a) } else { 0 };
    let rgb = format!("#{:02x}{:02x}{:02x}", straight(r), straight(g), straight(b));
    match byte(a) {
        255 => rgb,
        alpha => format!("{rgb}{alpha:02x}"),
    }
}

/// A window's geometry in IPC answers.
const GEOMETRY: [&str; 4] = ["x", "y", "width", "height"];

impl Pila {
    /// Subscribe `client` to `kinds` (again, if it already was: the new list
    /// replaces the old). Its first events are what's there now.
    fn subscribe(&mut self, client: &Rc<RefCell<Client>>, kinds: Vec<Kind>) {
        let weak = Rc::downgrade(client);
        self.ipc_events.list.retain(|s| !s.client.ptr_eq(&weak));
        let mut subscriber = Subscriber {
            client: weak,
            kinds,
            last: Default::default(),
        };
        let mut first = String::new();
        for &kind in &subscriber.kinds {
            let event = self.ipc_event(kind);
            first.push_str(&event);
            first.push('\n');
            subscriber.last[kind as usize] = Some(event);
        }
        client
            .borrow_mut()
            .after_answer
            .extend_from_slice(first.as_bytes());
        self.ipc_events.list.push(subscriber);
        if client.borrow().at_end {
            watch_hangup(self, client);
        }
    }

    /// Send each subscriber the windows, workspaces and outputs that changed
    /// since it got its last ones. Called after frames are drawn, as taskbars
    /// are updated.
    pub fn send_ipc_events(&mut self) {
        self.ipc_events.due = false;
        self.send_events_of(&Kind::AFTER_FRAMES);
    }

    /// Send the events after a change no frame may follow (`ipc_events_due`),
    /// from `after_frames` when nothing was drawn.
    pub fn send_ipc_events_due(&mut self) {
        if std::mem::take(&mut self.ipc_events.due) {
            self.send_ipc_events();
        }
    }

    /// Something changed that may come with no frame (every monitor turned
    /// off draws nothing): send the events at the end of this iteration.
    pub fn ipc_events_due(&mut self) {
        self.ipc_events.due = true;
    }

    /// The colors, to their subscribers, if they changed since their last
    /// event: when the config is applied (`apply_config`).
    pub fn send_colors_event(&mut self) {
        self.send_events_of(&[Kind::Colors]);
    }

    /// The config was read again (`reload_config`): to its subscribers if
    /// whether it's in use, or its warnings, changed.
    pub fn send_config_event(&mut self) {
        self.send_events_of(&[Kind::Config]);
    }

    /// The config file Pila reads (`path`; `null` without one, or for a
    /// path that isn't UTF-8, which JSON can't carry), whether it's
    /// in use (`error`: why not, `null` if it is) and the warnings of the one
    /// in use.
    fn ipc_config(&self) -> Value {
        json!({
            "path": self.config_path.as_deref().and_then(std::path::Path::to_str),
            "error": self.config_error,
            "warnings": self.config.warnings,
        })
    }

    /// What's capturing changed (`capture_indicator.rs`): to its
    /// subscribers at once, since an ending capture may draw nothing.
    pub fn send_captures_event(&mut self) {
        self.send_events_of(&[Kind::Captures]);
    }

    /// The window switch started, stepped, lost a window or ended: its
    /// subscribers hear of it at the end of this loop iteration
    /// (`send_switch_events`), drawn or not, since a switch can end with
    /// nothing new to draw.
    pub fn switch_changed(&mut self) {
        self.ipc_events.switch = true;
        self.switcher_view_changed();
    }

    /// The switch, to its subscribers, if it changed this iteration.
    pub fn send_switch_events(&mut self) {
        if std::mem::take(&mut self.ipc_events.switch) {
            self.send_events_of(&[Kind::Switch]);
        }
    }

    /// The same for the keyboard layouts, every loop iteration: an xkb
    /// option's keys switch them with nothing to draw. The event is made
    /// only when they changed since the last one (`keyboard_layouts_are`).
    pub fn send_keyboard_events(&mut self) {
        let subscribed = self
            .ipc_events
            .list
            .iter()
            .any(|s| s.kinds.contains(&Kind::Keyboard));
        if !subscribed {
            return;
        }
        if let Some((names, active)) = self.ipc_events.keyboard.take() {
            let same = self.keyboard_layouts_are(&names, active);
            self.ipc_events.keyboard = Some((names, active));
            if same {
                return;
            }
        }
        self.ipc_events.keyboard = Some(self.keyboard_layouts());
        self.send_events_of(&[Kind::Keyboard]);
    }

    fn send_events_of(&mut self, kinds: &[Kind]) {
        self.ipc_events.list.retain(|s| s.client.strong_count() > 0);
        if self.ipc_events.list.is_empty() {
            return;
        }
        let mut events: [Option<String>; Kind::ALL.len()] = Default::default();
        for &kind in kinds {
            if self.ipc_events.list.iter().any(|s| s.kinds.contains(&kind)) {
                events[kind as usize] = Some(self.ipc_event(kind));
            }
        }
        // A client is subscribed once (`subscribe` replaces its entry).
        let mut written = Vec::new();
        for subscriber in &mut self.ipc_events.list {
            let Some(client) = subscriber.client.upgrade() else {
                continue;
            };
            let mut out = String::new();
            for &kind in &subscriber.kinds {
                let Some(event) = &events[kind as usize] else {
                    continue;
                };
                if subscriber.last[kind as usize].as_ref() != Some(event) {
                    subscriber.last[kind as usize] = Some(event.clone());
                    out.push_str(event);
                    out.push('\n');
                }
            }
            if !out.is_empty() {
                client.borrow_mut().unread.extend_from_slice(out.as_bytes());
                written.push(client);
            }
        }
        for client in written {
            let behind = {
                let mut c = client.borrow_mut();
                c.flush().is_err() || c.unread.len() > MAX_UNREAD
            };
            if behind {
                debug!("IPC: a subscriber isn't reading");
                disconnect(self, &client);
                continue;
            }
            write_the_rest(self, &client);
        }
    }

    /// An event line: `{"event": kind, field: [...]}` (`{...}` for colors).
    fn ipc_event(&mut self, kind: Kind) -> String {
        let mut event = self.kind_body(kind, true);
        event.insert("event".into(), kind.name().into());
        Value::Object(event).to_string()
    }

    /// What a `kind` event tells, as the request of its name answers it
    /// too: its field (`Kind::field`), and for captures the last one. The
    /// windows `settled` (`ipc_windows_settled`) for an event.
    fn kind_body(&mut self, kind: Kind, settled: bool) -> serde_json::Map<String, Value> {
        let value = match kind {
            Kind::Windows if settled => Value::Array(self.ipc_windows_settled()),
            Kind::Windows => Value::Array(self.ipc_windows()),
            Kind::Workspaces => Value::Array(self.ipc_workspaces()),
            Kind::Outputs => Value::Array(self.ipc_outputs()),
            Kind::Keyboard => Value::Array(self.ipc_layouts()),
            Kind::Colors => self.ipc_colors(),
            Kind::Switch => self.ipc_switch(),
            Kind::Captures => Value::Array(self.ipc_captures()),
            Kind::Config => self.ipc_config(),
            Kind::Layers => Value::Array(self.ipc_layers()),
        };
        let mut body = serde_json::Map::new();
        body.insert(kind.field().into(), value);
        if kind == Kind::Captures {
            body.insert("last".into(), self.ipc_last_capture());
        }
        body
    }

    /// The windows, the one being moved or resized with the pointer where it
    /// was before (`Subscribers::settled`; as it is if it wasn't listed yet).
    fn ipc_windows_settled(&mut self) -> Vec<Value> {
        let grabbed = self.grabbed_window().and_then(|w| identifier(&w));
        let mut windows = self.ipc_windows();
        let mut settled = HashMap::with_capacity(windows.len());
        for window in &mut windows {
            let Value::Object(fields) = window else {
                continue;
            };
            let Some(id) = fields.get("id").and_then(Value::as_str).map(str::to_string) else {
                continue;
            };
            let kept = (grabbed.as_ref() == Some(&id))
                .then(|| self.ipc_events.settled.remove(&id))
                .flatten();
            let geometry = match kept {
                Some(kept) => {
                    fields.extend(kept.clone());
                    kept
                }
                None => GEOMETRY
                    .iter()
                    .filter_map(|&f| Some((f.to_string(), fields.get(f)?.clone())))
                    .collect(),
            };
            settled.insert(id, geometry);
        }
        self.ipc_events.settled = settled;
        windows
    }

    /// A binding's action, but with no key held: a window switch ends at once,
    /// where one from the keyboard ends as its modifiers are released.
    fn ipc_action(&mut self, action: Action) {
        self.run_action(action, SERIAL_COUNTER.next_serial());
        if self.windows.switch.is_some() {
            self.end_switch();
        }
        self.queue_redraw();
    }

    /// Managed windows, mapped ones back to front, then those off the `Space`.
    fn ipc_windows(&self) -> Vec<Value> {
        self.all_windows()
            .filter(|w| !is_override_redirect(w))
            .filter_map(|w| self.ipc_window(w))
            .collect()
    }

    fn ipc_window(&self, window: &Window) -> Option<Value> {
        let id = identifier(window)?;
        let (title, app_id) = title_and_app_id(window);
        let location = self.window_location(window)?;
        let size = window.geometry().size;
        let (maximized, fullscreen) = fill_state(window);
        Some(json!({
            "id": id,
            "app_id": app_id,
            "title": title,
            "workspace": self.workspace_of(window) + 1,
            "output": self.window_output(window).map(|o| o.name()),
            "focused": self.focused_window().as_ref() == Some(window),
            "x": location.x,
            "y": location.y,
            "width": size.w,
            "height": size.h,
            "minimized": self.is_minimized(window),
            "maximized": maximized,
            "fullscreen": fullscreen,
            "snapped": snap::snapped_side(window).map(snap::Side::name),
            "always_on_top": is_always_on_top(window),
            "all_workspaces": is_on_all_workspaces(window),
            "urgent": crate::urgency::is_urgent(window),
            "not_responding": crate::not_responding::is_not_responding(window),
            "x11": window.x11_surface().is_some(),
        }))
    }

    /// The layer surfaces shown (with a buffer), monitor by monitor, front to
    /// back: Overlay, Top, Bottom, Background, each newest first, as drawn.
    fn ipc_layers(&self) -> Vec<Value> {
        // A layer surface's popup holding the keyboard counts as its own.
        let focus = self
            .keyboard_focus()
            .map(|focus| self.owner_surface(&focus));
        let mut layers = Vec::new();
        for output in self.space.outputs() {
            let map = layer_map_for_output(output);
            let origin = self.space.output_geometry(output).unwrap_or_default().loc;
            // Front to back as `layers::push_layer` draws them: the newest in
            // front within a layer.
            let shown: Vec<_> = [Layer::Overlay, Layer::Top, Layer::Bottom, Layer::Background]
                .into_iter()
                .flat_map(|layer| map.layers_on(layer).rev())
                .filter(|layer| crate::state::has_buffer(layer.wl_surface()))
                .filter_map(|layer| Some((layer, map.layer_geometry(layer)?)))
                .collect();
            for (layer, geo) in shown {
                let cached = layer.cached_state();
                layers.push(json!({
                    "namespace": layer.namespace(),
                    "layer": crate::layers::layer_name(layer.layer()),
                    "output": output.name(),
                    "x": origin.x + geo.loc.x,
                    "y": origin.y + geo.loc.y,
                    "width": geo.size.w,
                    "height": geo.size.h,
                    "exclusive_zone": match cached.exclusive_zone {
                        ExclusiveZone::Exclusive(n) => i64::from(n),
                        ExclusiveZone::Neutral => 0,
                        ExclusiveZone::DontCare => -1,
                    },
                    "keyboard_interactivity": match cached.keyboard_interactivity {
                        KeyboardInteractivity::None => "none",
                        KeyboardInteractivity::Exclusive => "exclusive",
                        KeyboardInteractivity::OnDemand => "on-demand",
                    },
                    "focused": focus.as_ref() == Some(layer.wl_surface()),
                }));
            }
        }
        layers
    }

    fn ipc_outputs(&self) -> Vec<Value> {
        let pointer = self.pointer_location();
        self.space
            .outputs()
            .filter_map(|output| {
                let geo = self.space.output_geometry(output)?;
                let properties = output.physical_properties();
                Some(json!({
                    "name": output.name(),
                    "make": properties.make,
                    "model": properties.model,
                    "x": geo.loc.x,
                    "y": geo.loc.y,
                    "width": geo.size.w,
                    "height": geo.size.h,
                    "refresh": output.current_mode().map(|mode| mode.refresh),
                    "scale": output.current_scale().fractional_scale(),
                    "transform": crate::config::transform_name(output.current_transform()),
                    "focused": geo.to_f64().contains(pointer),
                    "power": self
                        .backend
                        .as_ref()
                        .and_then(|b| b.output_power(output))
                        .unwrap_or(true),
                }))
            })
            .collect()
    }

    /// The Mod+Tab in progress: its windows' ids in its order (most recent
    /// first), the selected one's and the output it shows on; null if none.
    fn ipc_switch(&self) -> Value {
        let Some(switch) = &self.windows.switch else {
            return Value::Null;
        };
        let (order, index) = switch.order();
        let selected = order.get(index).filter(|w| w.alive()).and_then(identifier);
        json!({
            "windows": order.iter().filter(|w| w.alive()).filter_map(identifier).collect::<Vec<_>>(),
            "selected": selected,
            "output": switch.output(),
        })
    }

    /// `[colors]` as the config writes them (`#rrggbb`, or `#rrggbbaa` when
    /// translucent), named with `_` for `-`.
    fn ipc_colors(&self) -> Value {
        // The config's keys, in snake case as the rest of the IPC.
        Value::Object(
            self.config
                .colors
                .named()
                .into_iter()
                .map(|(name, color)| (name.replace('-', "_"), hex(color).into()))
                .collect(),
        )
    }

    /// The physical keyboard's layouts, in order.
    fn ipc_layouts(&mut self) -> Vec<Value> {
        let (names, active) = self.keyboard_layouts();
        names
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                json!({ "index": index + 1, "name": name, "active": index == active })
            })
            .collect()
    }

    fn ipc_workspaces(&self) -> Vec<Value> {
        let managed: Vec<usize> = self
            .all_windows()
            .filter(|w| !is_override_redirect(w))
            .map(|w| self.workspace_of(w))
            .collect();
        (0..self.config.workspaces)
            .map(|index| {
                json!({
                    "index": index + 1,
                    "active": index == self.workspaces.active,
                    "window_count": managed.iter().filter(|w| **w == index).count(),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    /// `colors` writes a color as `[colors]` does, translucent ones
    /// included (premultiplied inside Pila).
    #[test]
    fn colors_read_back_as_written() {
        for text in [
            "#2f3136",
            "#000000",
            "#ffffff",
            "#4477cc4d",
            "#c42b1c80",
            "#12345601",
        ] {
            let color = crate::config::parse_color("c", text, true).unwrap();
            assert_eq!(super::hex(color), text);
        }
        // Fully transparent: no color left to tell.
        let clear = crate::config::parse_color("c", "#ff000000", true).unwrap();
        assert_eq!(super::hex(clear), "#00000000");
    }

    /// `pila msg`'s usage names every kind of event a subscription can ask
    /// for.
    #[test]
    fn the_usage_names_every_event() {
        let usage = crate::ipc_client::USAGE;
        let events = usage.split("Events as they happen:").nth(1).unwrap();
        let events = events.split("(all of").next().unwrap();
        let named: Vec<&str> = events.split([',', ' ', '\n']).collect();
        for kind in super::Kind::ALL {
            assert!(
                named.contains(&kind.name()),
                "{} isn't in the usage",
                kind.name()
            );
        }
    }
}
