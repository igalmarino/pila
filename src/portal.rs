//! The desktop portal's ScreenCast backend, served by Pila itself
//! (`org.freedesktop.impl.portal.desktop.pila` on the session bus):
//! xdg-desktop-portal hands apps' screen-sharing requests to it, and the
//! streams are Pila's own PipeWire nodes (`screencast.rs`), fed from the
//! frames it draws. No program of its own: the service lives in the
//! compositor.
//!
//! The bus is served from zbus's thread, never the event loop: a request
//! that needs Pila (`Start`) goes to the event loop as a `Request` and its
//! method waits there, off the loop, for the `Reply`.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use tracing::{debug, info, warn};
use zbus::{
    fdo, message::Header, object_server::SignalEmitter, ObjectPath, ObjectServer, OwnedObjectPath,
    OwnedVariant, Variant,
};

use crate::sync::Locked;

/// The name xdg-desktop-portal finds this backend by (`pila.portal`).
pub const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.pila";
/// xdg-desktop-portal's own name: the frontend apps call, the one caller
/// Pila's backend answers (`from_frontend`).
const FRONTEND: &str = "org.freedesktop.portal.Desktop";
/// Where backends serve their interfaces.
const PATH: &str = "/org/freedesktop/portal/desktop";

/// Source types (`AvailableSourceTypes`): a monitor, a window.
const SOURCE_MONITOR: u32 = 1;
const SOURCE_WINDOW: u32 = 2;

/// What an app may share (`SelectSources`' `types`): the picker offers
/// these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sources {
    pub monitors: bool,
    pub windows: bool,
}

impl Sources {
    /// The types an app asked for; a monitor if it asked for none, as the
    /// portal's documentation has it. `None`: none Pila shares.
    fn from_request(types: Option<u32>) -> Option<Self> {
        let types = types.unwrap_or(SOURCE_MONITOR);
        let sources = Sources {
            monitors: types & SOURCE_MONITOR != 0,
            windows: types & SOURCE_WINDOW != 0,
        };
        (sources.monitors || sources.windows).then_some(sources)
    }
}

/// What a stream shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceType {
    Monitor,
    Window,
}
/// Cursor modes (`AvailableCursorModes`): hidden, drawn into the frames, or
/// sent beside them for the app to draw (metadata: what browsers ask for,
/// and they ask for nothing if it isn't offered).
const CURSOR_HIDDEN: u32 = 1;
const CURSOR_EMBEDDED: u32 = 2;
const CURSOR_METADATA: u32 = 4;

/// How a stream shows the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorMode {
    Hidden,
    /// Drawn into the frames.
    Embedded,
    /// Its position and image in each buffer's cursor metadata, for the
    /// app to draw.
    Metadata,
}

impl CursorMode {
    /// The mode an app asked for (`cursor_mode`); hidden if it asked for
    /// none, as the portal's documentation has it.
    fn from_request(mode: Option<u32>) -> Self {
        match mode {
            Some(CURSOR_EMBEDDED) => CursorMode::Embedded,
            Some(CURSOR_METADATA) => CursorMode::Metadata,
            _ => CursorMode::Hidden,
        }
    }
}

/// A portal response: done, cancelled by the user, or failed.
const RESPONSE_SUCCESS: u32 = 0;
const RESPONSE_CANCELLED: u32 = 1;
const RESPONSE_OTHER: u32 = 2;

/// What the bus asks of the event loop.
pub enum Request {
    /// Pila owns the bus name; keep the connection (dropping it stops the
    /// service).
    Serving(zbus::Connection),
    /// The bus couldn't be served.
    Failed(String),
    /// What connecting to PipeWire loads is loaded (`warm_pipewire`): the
    /// event loop connects.
    PipeWireWarm,
    /// Start the streams of a session and reply with them: what's shared
    /// is picked now, by the user (`share_picker.rs`), unless it was
    /// remembered.
    Start(crate::screencast::Share),
    /// The app (or xdg-desktop-portal) closed `session`: stop its streams.
    Close { session: String },
    /// An app gave up on a request (`OngoingRequest`), whose `Reply` says
    /// so: it isn't asked, or no longer.
    GivenUp,
    /// A screenshot of what the user picks, answered with its file's URI.
    Screenshot { shot: crate::screenshot::Shot },
    /// A color the user picks on the screen (`color_pick.rs`).
    PickColor {
        reply: Reply<Result<crate::color_pick::Color, Refused>>,
    },
    /// What apps' shortcuts were confirmed before, read from their file
    /// (`app_shortcuts.rs`).
    ShortcutsStore(crate::app_shortcuts::Store),
    /// The screen shares remembered for apps, read from their file
    /// (`screen_grants.rs`).
    ScreenGrants(crate::screen_grants::Store),
    /// An app's global shortcuts session began.
    ShortcutsSession {
        session: String,
        app_id: String,
        reply: Reply<bool>,
    },
    /// A session binds its shortcuts: answered once they are.
    BindShortcuts {
        session: String,
        parent: Option<ParentWindow>,
        shortcuts: Vec<crate::app_shortcuts::Asked>,
        reply: Reply<Result<Vec<crate::app_shortcuts::Bound>, Refused>>,
    },
    /// The shortcuts a session has bound.
    ListShortcuts {
        session: String,
        reply: Reply<Vec<crate::app_shortcuts::Bound>>,
    },
    /// Show the panel for a session's shortcuts again.
    ConfigureShortcuts { session: String },
    /// The apps holding an `org.freedesktop.ScreenSaver` inhibit cookie
    /// now (`screensaver.rs`): idle is inhibited while there's one.
    DbusInhibitors(Vec<crate::screensaver::Inhibitor>),
    /// An app said the user is active (`SimulateUserActivity`): counted as
    /// input is.
    UserActivity,
    /// Whether the screen saver is on (`GetActive`): the session is locked.
    ScreenSaverActive { reply: Reply<bool> },
}

/// A stream started for a session, as `Start` answers it.
#[derive(Debug, Clone)]
pub struct Stream {
    pub node_id: u32,
    pub source_type: SourceType,
    /// Where the source is (a monitor's) and its size, in logical
    /// coordinates.
    pub position: (i32, i32),
    pub size: (i32, i32),
}

/// What `Start` answers: the streams, and the grant the share is
/// remembered by (`screen_grants.rs`), if it is: its id and `persist_mode`.
#[derive(Debug, Clone)]
pub struct Started {
    pub streams: Vec<Stream>,
    pub remembered: Option<(String, u32)>,
}

/// Why a session didn't start.
#[derive(Debug)]
pub enum Refused {
    /// Nothing was picked.
    Cancelled,
    /// Something failed (logged).
    Failed,
}

/// Start serving the portal on the bus at `address`, on a thread: `send`
/// gets `Request::Serving` (or `Failed`), then the requests, and
/// `Request::PipeWireWarm` among them.
pub fn serve(address: String, send: crate::channel::Sender<Request>) {
    let thread_send = send.clone();
    let spawned = std::thread::Builder::new()
        .name("pila-portal".into())
        .spawn(move || {
            let send = thread_send;
            let opened = Opened::default();
            let screencast = ScreenCast {
                send: send.clone(),
                sessions: SessionCounts::default(),
                opened: opened.clone(),
            };
            let screenshot = Screenshot {
                send: send.clone(),
                opened: opened.clone(),
            };
            let shortcuts = GlobalShortcuts {
                send: send.clone(),
                opened: opened.clone(),
            };
            // What was confirmed before, read here: off the event loop.
            let _ = send.send(Request::ShortcutsStore(crate::app_shortcuts::read_store()));
            let _ = send.send(Request::ScreenGrants(crate::screen_grants::read_store()));
            let built = zbus::block_on(
                crate::session_bus::builder(&address)
                    .name(BUS_NAME)
                    .serve_at(PATH, screencast)
                    .serve_at(PATH, screenshot)
                    .serve_at(PATH, shortcuts)
                    .build(),
            );
            let connection = match built {
                Ok(connection) => connection,
                Err(err) => {
                    let _ = send.send(Request::Failed(err.to_string()));
                    return;
                }
            };
            // Apps' requests to keep the screen on, on the same connection
            // under a name of their own (one someone else has only costs
            // this).
            zbus::block_on(crate::screensaver::serve(&connection, send.clone()));
            // From before the first session, not once PipeWire is warm.
            let frontend = zbus::block_on(frontend_changes(&connection));
            // Kept at once: the portal answers from now on, and what Pila
            // sends apps on the bus (a shortcut's signals) needs it.
            let _ = send.send(Request::Serving(connection.clone()));
            // Off the event loop, what its connection to PipeWire would
            // otherwise load from a cold disk (10 ms on bare metal), before
            // it connects.
            crate::screencast::warm_pipewire();
            let _ = send.send(Request::PipeWireWarm);
            match frontend {
                Ok(changes) => zbus::block_on(watch_frontend(&connection, changes, &opened)),
                Err(err) => warn!(%err, "portal: can't watch xdg-desktop-portal leave the bus"),
            }
        });
    if let Err(err) = spawned {
        let _ = send.send(Request::Failed(err.to_string()));
    }
}

/// What xdg-desktop-portal has open with Pila (sessions, requests the user is
/// asked), by its path on the bus, and what ends it: the frontend closes each
/// one, but not as it crashes or restarts (`watch_frontend`).
#[derive(Clone, Default)]
struct Opened(Arc<Mutex<HashMap<String, End>>>);

/// What ends something open (`Opened`).
type End = Arc<dyn Fn() + Send + Sync>;

/// An entry of `Opened`, out of it once dropped.
struct OpenedEntry {
    opened: Opened,
    path: String,
}

impl Opened {
    /// `None` for a path open already: that one's entry stays.
    fn add(&self, path: &OwnedObjectPath, end: End) -> Option<OpenedEntry> {
        let path = path.to_string();
        let mut opened = self.0.locked();
        if opened.contains_key(&path) {
            return None;
        }
        opened.insert(path.clone(), end);
        Some(OpenedEntry {
            opened: self.clone(),
            path,
        })
    }
}

impl Drop for OpenedEntry {
    fn drop(&mut self) {
        self.opened.0.locked().remove(&self.path);
    }
}

/// The bus's word of each time xdg-desktop-portal takes its name or loses it,
/// from now on, kept until read.
async fn frontend_changes(
    connection: &zbus::Connection,
) -> zbus::Result<fdo::NameOwnerChangedStream> {
    fdo::DBusProxy::new(connection)
        .await?
        .receive_name_owner_changed_with_args(&[(0, FRONTEND)])
        .await
}

/// End all that's `opened` each time xdg-desktop-portal leaves the bus, and
/// as the bus goes: no one is left to close it, and the apps that asked for it
/// got a new frontend's sessions or none.
async fn watch_frontend(
    connection: &zbus::Connection,
    mut changes: fdo::NameOwnerChangedStream,
    opened: &Opened,
) {
    loop {
        let left = match crate::session_bus::next_change(&mut changes).await {
            Some(change) => change.args().is_ok_and(|args| args.old_owner().is_some()),
            None => true,
        };
        if left {
            // Taken out first: ending one takes its own entry out.
            let open: Vec<(String, End)> = opened.0.locked().drain().collect();
            if !open.is_empty() {
                info!(
                    open = open.len(),
                    "portal: xdg-desktop-portal left; what it had open ends"
                );
            }
            for (path, end) in open {
                end();
                // A request's is taken down by `ask`.
                let _ = connection
                    .object_server()
                    .remove::<Session, _>(path.as_str())
                    .await;
            }
        }
        if connection.is_closed() {
            return;
        }
    }
}

/// Tell the app that Pila ended `session` (its source went away) and stop
/// serving it, on a thread: the bus may be slow.
pub fn end_session(connection: &zbus::Connection, session: String) {
    let connection = connection.clone();
    on_bus_thread("pila-portal-end", "end a session on the bus", move || {
        zbus::block_on(async {
            let server = connection.object_server();
            let iface = server.interface::<_, Session>(session.as_str()).await?;
            // Taken down even if the app can't be told.
            let told = Session::closed(iface.signal_emitter()).await;
            server.remove::<Session, _>(session.as_str()).await?;
            told
        })
    });
}

/// What `SelectSources` chose for a session, used by `Start`.
#[derive(Debug, Clone)]
struct Selection {
    cursor: CursorMode,
    sources: Sources,
    persist: u32,
    restore: Option<String>,
}

/// Who wrote the `restore_data` Pila answers, and how (`restore_data`'s
/// vendor and version): it reads none other.
const RESTORE_VENDOR: &str = "pila";
const RESTORE_VERSION: u32 = 1;

/// The grant `restore_data` (`(suv)`) names, if it's Pila's.
fn restore_id(data: &Variant<'_>) -> Option<String> {
    let Variant::Structure(data) = data else {
        return None;
    };
    let [Variant::Str(vendor), Variant::U32(version), Variant::Variant(id)] = data.fields() else {
        return None;
    };
    let Variant::Str(id) = &**id else {
        return None;
    };
    (vendor.as_str() == RESTORE_VENDOR && *version == RESTORE_VERSION).then(|| id.to_string())
}

/// `restore_data` naming grant `id`.
fn restore_data(id: &str) -> Variant<'static> {
    Variant::from((
        RESTORE_VENDOR.to_string(),
        RESTORE_VERSION,
        Variant::from(id.to_string()),
    ))
}

/// `org.freedesktop.impl.portal.ScreenCast`.
struct ScreenCast {
    send: crate::channel::Sender<Request>,
    /// The screencast sessions served, by the app id they were created with.
    sessions: SessionCounts,
    opened: Opened,
}

/// An app's screencast sessions at once (`SessionCounts`), as of shortcuts
/// sessions (`app_shortcuts::MAX_SESSIONS`): each is kept until the app's
/// portal closes it, and an app looping would grow Pila's memory without
/// end. Apps with no app id (outside a sandbox) share a larger bound.
const MAX_SCREENCAST_SESSIONS: usize = 16;
const MAX_UNNAMED_SCREENCAST_SESSIONS: usize = 64;

type SessionCounts = Arc<Mutex<HashMap<String, usize>>>;

/// A screencast session's place in its app's count, given back when the
/// session is dropped (closed, ended, or never served).
struct SessionSlot {
    counts: SessionCounts,
    app_id: String,
}

impl SessionSlot {
    /// A place for one more of `app_id`'s sessions, if it has room.
    fn take(counts: &SessionCounts, app_id: &str) -> Option<SessionSlot> {
        let most = if app_id.is_empty() {
            MAX_UNNAMED_SCREENCAST_SESSIONS
        } else {
            MAX_SCREENCAST_SESSIONS
        };
        let mut held = counts.locked();
        let count = held.entry(app_id.to_string()).or_default();
        if *count >= most {
            return None;
        }
        *count += 1;
        Some(SessionSlot {
            counts: counts.clone(),
            app_id: app_id.to_string(),
        })
    }
}

impl Drop for SessionSlot {
    fn drop(&mut self) {
        let mut held = self.counts.locked();
        if let Some(count) = held.get_mut(&self.app_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                held.remove(&self.app_id);
            }
        }
    }
}

type Results = HashMap<String, OwnedVariant>;

/// Hand the event loop the request `make` builds with its reply, if
/// xdg-desktop-portal asks (`from_frontend`), and wait for the answer:
/// refused, the response the portal gives (cancelled, or another failure).
/// Meanwhile the app may give up on it, at `handle` on the bus
/// (`OngoingRequest`): cancelled too, and the event loop told.
async fn ask<T: Send + 'static>(
    send: &crate::channel::Sender<Request>,
    opened: &Opened,
    header: &Header<'_>,
    bus: &zbus::Connection,
    handle: &OwnedObjectPath,
    make: impl FnOnce(Reply<Result<T, Refused>>) -> Request,
) -> Result<T, u32> {
    let (reply, mut answer) = reply_channel();
    let server = bus.object_server();
    let give_up = answer.give_up();
    // First of all: an app gone as it asked closes it right behind.
    let _entry = opened.add(handle, give_up.clone());
    let request = OngoingRequest { give_up };
    let served = matches!(server.at(handle.as_ref(), request).await, Ok(None));
    if !served {
        warn!(%handle, "portal: can't serve a request: its app can't give up on it");
    }
    let asked = from_frontend(header, bus).await && send.send(make(reply)).is_ok();
    let answered = if asked { (&mut answer).await } else { None };
    if served {
        if let Err(err) = server.remove::<OngoingRequest, _>(handle.as_ref()).await {
            warn!(%err, "portal: can't stop serving a request");
        }
    }
    match answered {
        Some(Ok(value)) => Ok(value),
        Some(Err(Refused::Cancelled)) => Err(RESPONSE_CANCELLED),
        None if asked && answer.given_up() => {
            // Told from here, after the request itself.
            let _ = send.send(Request::GivenUp);
            Err(RESPONSE_CANCELLED)
        }
        Some(Err(Refused::Failed)) | None => Err(RESPONSE_OTHER),
    }
}

/// A success with one result, `key`.
fn one_result(key: &str, value: Variant<'_>) -> (u32, Results) {
    match OwnedVariant::try_from(value) {
        Ok(value) => (RESPONSE_SUCCESS, Results::from([(key.to_string(), value)])),
        Err(_) => response_other(),
    }
}

/// Whether a call comes from xdg-desktop-portal, the owner of `FRONTEND`:
/// it knows which app asks (sandboxed or not) and has asked its permission
/// store. Any other program on the bus could otherwise bind shortcuts in
/// another app's name or close the frontend's sessions.
async fn from_frontend(header: &Header<'_>, bus: &zbus::Connection) -> bool {
    let Some(sender) = header.sender() else {
        return false;
    };
    let owner = bus
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(FRONTEND,),
        )
        .await
        .and_then(|reply| reply.body().deserialize::<String>());
    if owner.as_deref().is_ok_and(|owner| owner == sender.as_str()) {
        return true;
    }
    warn!(%sender, "portal: a call not from xdg-desktop-portal refused");
    false
}

/// The answer to a call refused or failed: no results.
fn response_other() -> (u32, Results) {
    (RESPONSE_OTHER, Results::new())
}

/// Serve a `Session` at `handle`; whether it's served. A path served
/// already (an app reusing its token) isn't: the session there stays.
async fn serve_session(
    send: &crate::channel::Sender<Request>,
    opened: &Opened,
    server: &ObjectServer,
    handle: &OwnedObjectPath,
    selection: Option<Selection>,
    slot: Option<SessionSlot>,
) -> bool {
    let end = {
        let (send, path) = (send.clone(), handle.to_string());
        Arc::new(move || {
            let session = path.clone();
            let _ = send.send(Request::Close { session });
        })
    };
    let session = Session {
        send: send.clone(),
        path: handle.to_string(),
        selection: Mutex::new(selection),
        _slot: slot,
        _entry: opened.add(handle, end),
    };
    match server.at(handle.as_ref(), session).await {
        Ok(None) => true,
        Ok(Some(_)) => {
            debug!(session = %handle, "portal: a session already served there; refused");
            false
        }
        Err(err) => {
            warn!(%err, "portal: can't serve a session");
            false
        }
    }
}

/// Run `change` on the selection of the screencast session at `path`, while
/// it's served: a closed session's is gone with it.
async fn with_selection<T>(
    server: &ObjectServer,
    path: &OwnedObjectPath,
    change: impl FnOnce(&mut Selection) -> T,
) -> Option<T> {
    let session = server.interface::<_, Session>(path.as_str()).await.ok()?;
    let session = session.get().await;
    let mut selection = session.selection.locked();
    selection.as_mut().map(change)
}

/// Run `work` (a bus call) on a thread named `thread`: the bus may be slow.
/// `what` names it in the log when it fails.
fn on_bus_thread(
    thread: &str,
    what: &'static str,
    work: impl FnOnce() -> zbus::Result<()> + Send + 'static,
) {
    let spawned = std::thread::Builder::new()
        .name(thread.into())
        .spawn(move || {
            if let Err(err) = work() {
                bus_failure(&err, what);
            }
        });
    if let Err(err) = spawned {
        warn!(?err, "portal: can't {what}");
    }
}

/// Log a bus call that failed, `what` naming it: an object gone meanwhile
/// (a session its app ended) at debug, anything else at warn.
fn bus_failure(err: &zbus::Error, what: &str) {
    match err {
        zbus::Error::InterfaceNotFound => debug!(%err, "portal: can't {what}"),
        _ => warn!(%err, "portal: can't {what}"),
    }
}

/// The `GlobalShortcuts` interface served on `connection`, for its signals.
async fn shortcuts_interface(
    connection: &zbus::Connection,
) -> zbus::Result<zbus::object_server::InterfaceRef<GlobalShortcuts>> {
    connection
        .object_server()
        .interface::<_, GlobalShortcuts>(PATH)
        .await
}

#[zbus::interface(name = "org.freedesktop.impl.portal.ScreenCast")]
impl ScreenCast {
    async fn create_session(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> (u32, Results) {
        if !from_frontend(&header, bus).await {
            return response_other();
        }
        let server = bus.object_server();
        debug!(app_id, session = %session_handle, "portal: new screencast session");
        let selection = Selection {
            cursor: CursorMode::Hidden,
            sources: Sources {
                monitors: true,
                windows: false,
            },
            persist: crate::screen_grants::PERSIST_NONE,
            restore: None,
        };
        let Some(slot) = SessionSlot::take(&self.sessions, &app_id) else {
            warn!(app_id, "portal: too many screencast sessions; refused");
            return response_other();
        };
        let served = serve_session(
            &self.send,
            &self.opened,
            server,
            &session_handle,
            Some(selection),
            Some(slot),
        )
        .await;
        if !served {
            return response_other();
        }
        (RESPONSE_SUCCESS, Results::new())
    }

    async fn select_sources(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        _app_id: String,
        options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> (u32, Results) {
        if !from_frontend(&header, bus).await {
            return response_other();
        }
        let server = bus.object_server();
        let wanted = |key: &str| options.get(key).and_then(|v| u32::try_from(v).ok());
        let types = wanted("types");
        let Some(sources) = Sources::from_request(types) else {
            debug!(types, "portal: only monitors and windows can be shared");
            return response_other();
        };
        let cursor = CursorMode::from_request(wanted("cursor_mode"));
        let persist = wanted("persist_mode").unwrap_or(crate::screen_grants::PERSIST_NONE);
        let restore = options
            .get("restore_data")
            .and_then(|data| restore_id(data));
        debug!(
            ?sources,
            ?cursor,
            persist,
            restore = restore.is_some(),
            "portal: sources selected"
        );
        let selected = with_selection(server, &session_handle, |selection| {
            *selection = Selection {
                cursor,
                sources,
                persist,
                restore,
            };
        });
        match selected.await {
            Some(()) => (RESPONSE_SUCCESS, Results::new()),
            None => response_other(),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the method's own arguments, and what zbus hands in"
    )]
    async fn start(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> (u32, Results) {
        let server = bus.object_server();
        let Some(selection) = with_selection(server, &session_handle, |s| s.clone()).await else {
            return response_other();
        };
        let session = session_handle.to_string();
        let asked = ask(&self.send, &self.opened, &header, bus, &handle, |reply| {
            Request::Start(crate::screencast::Share {
                session,
                cursor: selection.cursor,
                sources: selection.sources,
                app: app_name(&app_id, &data_dirs()),
                app_id,
                parent: parent_handle(&parent_window),
                persist: selection.persist,
                restore: selection.restore,
                reply,
            })
        });
        let started = match asked.await {
            Ok(started) => started,
            Err(response) => return (response, Results::new()),
        };
        match start_results(&started) {
            Ok(results) => (RESPONSE_SUCCESS, results),
            Err(err) => {
                warn!(%err, "portal: can't describe the streams");
                response_other()
            }
        }
    }

    #[zbus(property)]
    fn available_source_types(&self) -> u32 {
        SOURCE_MONITOR | SOURCE_WINDOW
    }

    #[zbus(property)]
    fn available_cursor_modes(&self) -> u32 {
        CURSOR_HIDDEN | CURSOR_EMBEDDED | CURSOR_METADATA
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        5
    }
}

/// `org.freedesktop.impl.portal.GlobalShortcuts`.
struct GlobalShortcuts {
    send: crate::channel::Sender<Request>,
    opened: Opened,
}

/// A shortcut as the portal describes it (`a(sa{sv})`).
type ShortcutEntry = (String, HashMap<String, OwnedVariant>);

/// `shortcuts` as `BindShortcuts`' results and `ShortcutsChanged` give them.
fn shortcut_entries(shortcuts: &[crate::app_shortcuts::Bound]) -> Vec<ShortcutEntry> {
    shortcuts
        .iter()
        .map(|bound| {
            let mut properties = HashMap::new();
            if let Ok(description) =
                OwnedVariant::try_from(Variant::from(bound.description.as_str()))
            {
                properties.insert("description".to_string(), description);
            }
            let trigger = bound.trigger_description().unwrap_or_default();
            if let Ok(trigger) = OwnedVariant::try_from(Variant::from(trigger)) {
                properties.insert("trigger_description".to_string(), trigger);
            }
            (bound.id.clone(), properties)
        })
        .collect()
}

#[zbus::interface(name = "org.freedesktop.impl.portal.GlobalShortcuts")]
impl GlobalShortcuts {
    async fn create_session(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> (u32, Results) {
        if !from_frontend(&header, bus).await {
            return response_other();
        }
        let server = bus.object_server();
        let path = session_handle.to_string();
        if !serve_session(
            &self.send,
            &self.opened,
            server,
            &session_handle,
            None,
            None,
        )
        .await
        {
            return response_other();
        }
        let (reply, answer) = reply_channel();
        let request = Request::ShortcutsSession {
            session: path,
            app_id,
            reply,
        };
        let kept = self.send.send(request).is_ok() && answer.await == Some(true);
        if !kept {
            // Refused (`app_shortcuts::MAX_SESSIONS`): not served either.
            let _ = server.remove::<Session, _>(session_handle.as_str()).await;
            return response_other();
        }
        (RESPONSE_SUCCESS, Results::new())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the method's own arguments, and what zbus hands in"
    )]
    async fn bind_shortcuts(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<ShortcutEntry>,
        parent_window: String,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> (u32, Results) {
        use crate::app_shortcuts::{bounded, MAX_ID, MAX_SHORTCUTS};
        if shortcuts.len() > MAX_SHORTCUTS || shortcuts.iter().any(|(id, _)| id.len() > MAX_ID) {
            warn!(
                shortcuts = shortcuts.len(),
                "portal: too many global shortcuts asked for, or an id too long"
            );
            return response_other();
        }
        let text = |properties: &HashMap<String, OwnedVariant>, key: &str| {
            properties
                .get(key)
                .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                .map(bounded)
        };
        let asked = shortcuts
            .iter()
            .map(|(id, properties)| crate::app_shortcuts::Asked {
                id: id.clone(),
                description: text(properties, "description").unwrap_or_else(|| bounded(id.clone())),
                preferred: text(properties, "preferred_trigger"),
            })
            .collect();
        let bound = ask(&self.send, &self.opened, &header, bus, &handle, |reply| {
            Request::BindShortcuts {
                session: session_handle.to_string(),
                parent: parent_handle(&parent_window),
                shortcuts: asked,
                reply,
            }
        });
        match bound.await {
            Ok(bound) => one_result("shortcuts", Variant::from(shortcut_entries(&bound))),
            Err(response) => (response, Results::new()),
        }
    }

    async fn list_shortcuts(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> (u32, Results) {
        if !from_frontend(&header, bus).await {
            return response_other();
        }
        let (reply, answer) = reply_channel();
        let request = Request::ListShortcuts {
            session: session_handle.to_string(),
            reply,
        };
        if self.send.send(request).is_err() {
            return response_other();
        }
        let Some(bound) = answer.await else {
            return response_other();
        };
        one_result("shortcuts", Variant::from(shortcut_entries(&bound)))
    }

    async fn configure_shortcuts(
        &self,
        session_handle: OwnedObjectPath,
        _parent_window: String,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) {
        if !from_frontend(&header, bus).await {
            return;
        }
        let _ = self.send.send(Request::ConfigureShortcuts {
            session: session_handle.to_string(),
        });
    }

    #[zbus(signal)]
    async fn activated(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<String, OwnedVariant>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn deactivated(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<String, OwnedVariant>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn shortcuts_changed(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcuts: Vec<ShortcutEntry>,
    ) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

/// Send a session's shortcut signal (`Activated`, `Deactivated`): blocks
/// on the bus, so from a thread (`app_shortcuts.rs`).
pub fn emit_shortcut(
    connection: &zbus::Connection,
    session: &str,
    id: &str,
    signal: crate::app_shortcuts::Signal,
    millis: u64,
) {
    let emitted = zbus::block_on(async {
        let iface = shortcuts_interface(connection).await?;
        let emitter = iface.signal_emitter();
        let session = ObjectPath::try_from(session)?;
        match signal {
            crate::app_shortcuts::Signal::Activated => {
                GlobalShortcuts::activated(emitter, session, id, millis, HashMap::new()).await
            }
            crate::app_shortcuts::Signal::Deactivated => {
                GlobalShortcuts::deactivated(emitter, session, id, millis, HashMap::new()).await
            }
        }
    });
    if let Err(err) = emitted {
        bus_failure(&err, &format!("send {id}'s signal to {session}"));
    }
}

/// Tell a session its shortcuts changed (`ConfigureShortcuts` saved), on a
/// thread.
pub fn shortcuts_changed(
    connection: &zbus::Connection,
    session: String,
    shortcuts: Vec<crate::app_shortcuts::Bound>,
) {
    let connection = connection.clone();
    on_bus_thread(
        "pila-portal-shortcuts",
        "send ShortcutsChanged",
        move || {
            zbus::block_on(async {
                let iface = shortcuts_interface(&connection).await?;
                let session = ObjectPath::try_from(session.as_str())?;
                GlobalShortcuts::shortcuts_changed(
                    iface.signal_emitter(),
                    session,
                    shortcut_entries(&shortcuts),
                )
                .await
            })
        },
    );
}

/// `org.freedesktop.impl.portal.Screenshot`.
struct Screenshot {
    send: crate::channel::Sender<Request>,
    opened: Opened,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Screenshot {
    async fn screenshot(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> (u32, Results) {
        // Always asked, whatever `interactive` and `permission_store_checked`
        // say: an app's own word, or a store that let it through once, takes
        // nothing of the screen unless the user picks it.
        debug!(app_id, "portal: screenshot");
        let taken = self::ask(&self.send, &self.opened, &header, bus, &handle, |reply| {
            Request::Screenshot {
                shot: crate::screenshot::Shot {
                    app: app_name(&app_id, &data_dirs()),
                    app_id,
                    parent: parent_handle(&parent_window),
                    reply,
                },
            }
        });
        match taken.await {
            Ok(uri) => one_result("uri", Variant::from(uri)),
            Err(response) => (response, Results::new()),
        }
    }

    async fn pick_color(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> (u32, Results) {
        debug!(app_id, "portal: pick a color");
        match ask(&self.send, &self.opened, &header, bus, &handle, |reply| {
            Request::PickColor { reply }
        })
        .await
        {
            Ok([r, g, b]) => one_result("color", Variant::from((r, g, b))),
            Err(response) => (response, Results::new()),
        }
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

/// The app's window a portal request comes from (its `parent_window`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParentWindow {
    /// `wayland:<handle>`: the xdg-foreign handle the app exported it as.
    Wayland(String),
    /// `x11:<id>`: an X11 window's id, in hexadecimal.
    X11(u32),
}

/// A request's `parent_window` (none for an empty or unknown one).
fn parent_handle(parent_window: &str) -> Option<ParentWindow> {
    let parent_window = parent_window.trim();
    if let Some(handle) = parent_window.strip_prefix("wayland:") {
        let handle = handle.trim();
        return (!handle.is_empty()).then(|| ParentWindow::Wayland(handle.to_string()));
    }
    let id = parent_window.strip_prefix("x11:")?.trim();
    let id = id.strip_prefix("0x").unwrap_or(id);
    u32::from_str_radix(id, 16).ok().map(ParentWindow::X11)
}

/// Where desktop entries are looked for: `$XDG_DATA_HOME` (or
/// `~/.local/share`), then `$XDG_DATA_DIRS` (or `/usr/local/share` and
/// `/usr/share`), each's `applications`.
pub(crate) fn data_dirs() -> Vec<std::path::PathBuf> {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = env("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| env("HOME").map(|home| std::path::Path::new(&home).join(".local/share")));
    let system = env("XDG_DATA_DIRS")
        .map(|dirs| std::env::split_paths(&dirs).collect::<Vec<_>>())
        .unwrap_or_else(|| vec!["/usr/local/share".into(), "/usr/share".into()]);
    home.into_iter()
        .chain(system)
        .map(|dir| dir.join("applications"))
        .collect()
}

/// The name an app goes by: its desktop entry's `Name` (the first
/// `<app_id>.desktop` in `dirs`), else the app id itself; `None` for no app
/// id (apps outside a sandbox often have none). Reads files: on the bus's
/// thread, never the event loop.
pub fn app_name(app_id: &str, dirs: &[std::path::PathBuf]) -> Option<String> {
    let app_id = app_id.trim();
    if app_id.is_empty() {
        return None;
    }
    // An app id may come from the window an app names: it's a file name,
    // never a path.
    let plain = !app_id.starts_with('.') && !app_id.contains(['/', '\0']);
    let file = format!("{app_id}.desktop");
    let name = dirs.iter().filter(|_| plain).find_map(|dir| {
        let text = read_desktop_entry(&dir.join(&file))?;
        let mut in_entry = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
            } else if in_entry {
                if let Some(name) = line.strip_prefix("Name=") {
                    return Some(name.trim().to_string()).filter(|n| !n.is_empty());
                }
            }
        }
        None
    });
    Some(name.unwrap_or_else(|| app_id.to_string()))
}

/// A desktop entry's text: a plain file's (never a FIFO's, which would block),
/// its first 64 KiB.
fn read_desktop_entry(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(64 * 1024).read_to_string(&mut text).ok()?;
    Some(text)
}

/// `Start`'s results: `streams`, and the grant it's remembered by, if it
/// is (`restore_data`, `persist_mode`).
fn start_results(started: &Started) -> zbus::Result<Results> {
    let mut results = streams_result(&started.streams)?;
    if let Some((id, mode)) = &started.remembered {
        results.insert(
            "restore_data".to_string(),
            OwnedVariant::try_from(restore_data(id))?,
        );
        results.insert("persist_mode".to_string(), OwnedVariant::from(*mode));
    }
    Ok(results)
}

/// `Start`'s streams: `streams`, `a(ua{sv})`.
fn streams_result(streams: &[Stream]) -> zbus::Result<Results> {
    let streams: Vec<(u32, HashMap<String, Variant<'static>>)> = streams
        .iter()
        .map(|stream| {
            let mut properties = HashMap::from([("size".to_string(), Variant::from(stream.size))]);
            let source_type = match stream.source_type {
                SourceType::Monitor => {
                    // Only a monitor's position means anything.
                    properties.insert("position".to_string(), Variant::from(stream.position));
                    SOURCE_MONITOR
                }
                SourceType::Window => SOURCE_WINDOW,
            };
            properties.insert("source_type".to_string(), Variant::from(source_type));
            (stream.node_id, properties)
        })
        .collect();
    let streams = OwnedVariant::try_from(Variant::from(streams))?;
    Ok(Results::from([("streams".to_string(), streams)]))
}

/// `org.freedesktop.impl.portal.Session`, one per screencast or shortcuts
/// session.
struct Session {
    send: crate::channel::Sender<Request>,
    path: String,
    /// What `SelectSources` chose, for `Start`: a screencast session's.
    selection: Mutex<Option<Selection>>,
    /// A screencast session's place in its app's count.
    _slot: Option<SessionSlot>,
    _entry: Option<OpenedEntry>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Session")]
impl Session {
    async fn close(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> fdo::Result<()> {
        if !from_frontend(&header, bus).await {
            return Err(fdo::Error::AccessDenied("not xdg-desktop-portal".into()));
        }
        let server = bus.object_server();
        let _ = self.send.send(Request::Close {
            session: self.path.clone(),
        });
        server.remove::<Session, _>(self.path.as_str()).await?;
        Ok(())
    }

    #[zbus(signal)]
    async fn closed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

/// `org.freedesktop.impl.portal.Request`, one per request that asks the
/// user, while it waits (`ask`): xdg-desktop-portal closes it when the app
/// gives up on it, or goes.
struct OngoingRequest {
    /// `Answer::give_up` of its answer.
    give_up: End,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl OngoingRequest {
    async fn close(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> fdo::Result<()> {
        if !from_frontend(&header, bus).await {
            return Err(fdo::Error::AccessDenied("not xdg-desktop-portal".into()));
        }
        debug!("portal: an app gave up on its request");
        (self.give_up)();
        Ok(())
    }
}

/// The event loop's side of a request's answer: `send` it once. Dropped
/// unsent, the waiting method gets `None`.
pub struct Reply<T>(Arc<Mutex<Slot<T>>>);

/// The bus's side: a future of the answer.
pub(crate) struct Answer<T>(Arc<Mutex<Slot<T>>>);

struct Slot<T> {
    value: Option<T>,
    closed: bool,
    /// Nobody waits for the value anymore (`Answer::give_up`).
    given_up: bool,
    waker: Option<Waker>,
}

pub(crate) fn reply_channel<T>() -> (Reply<T>, Answer<T>) {
    let slot = Arc::new(Mutex::new(Slot {
        value: None,
        closed: false,
        given_up: false,
        waker: None,
    }));
    (Reply(slot.clone()), Answer(slot))
}

impl<T> Reply<T> {
    pub fn send(self, value: T) {
        self.0.locked().value = Some(value);
        // Drop wakes the method.
    }

    /// Whether the app gave up on the request (`Request::GivenUp`).
    pub(crate) fn given_up(&self) -> bool {
        self.0.locked().given_up
    }
}

impl<T: Send + 'static> Answer<T> {
    /// What ends the wait for the answer, with `None`, unless it came.
    fn give_up(&self) -> End {
        let slot = self.0.clone();
        Arc::new(move || {
            let mut slot = slot.locked();
            slot.given_up = true;
            if let Some(waker) = slot.waker.take() {
                waker.wake();
            }
        })
    }

    fn given_up(&self) -> bool {
        self.0.locked().given_up
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        let mut slot = self.0.locked();
        slot.closed = true;
        if let Some(waker) = slot.waker.take() {
            waker.wake();
        }
    }
}

impl<T> Future for Answer<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut slot = self.0.locked();
        if let Some(value) = slot.value.take() {
            return Poll::Ready(Some(value));
        }
        if slot.closed || slot.given_up {
            return Poll::Ready(None);
        }
        slot.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_what_was_sent_or_none_if_dropped() {
        let (reply, answer) = reply_channel::<u32>();
        reply.send(7);
        assert_eq!(zbus::block_on(answer), Some(7));
        let (reply, answer) = reply_channel::<u32>();
        drop(reply);
        assert_eq!(zbus::block_on(answer), None);
    }

    #[test]
    fn an_app_is_named_by_its_desktop_entry_else_its_id() {
        let dir = std::env::temp_dir().join(format!("pila-app-name-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("org.example.Browser.desktop"),
            "[Desktop Action new]\nName=New Window\n\n[Desktop Entry]\nName[es]=Navegador\nName=Web Browser\n",
        )
        .unwrap();
        let dirs = [dir.join("missing"), dir.clone()];
        assert_eq!(
            app_name("org.example.Browser", &dirs).as_deref(),
            Some("Web Browser")
        );
        assert_eq!(
            app_name("org.example.Other", &dirs).as_deref(),
            Some("org.example.Other")
        );
        assert_eq!(app_name("", &dirs), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The app id may come from the window an app names (`share_picker.rs`):
    /// it's no path, and a desktop entry that's no plain file isn't read.
    #[test]
    fn an_app_id_reads_no_file_but_its_desktop_entry() {
        let dir = std::env::temp_dir().join(format!("pila-app-path-{}", std::process::id()));
        let apps = dir.join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(dir.join("secret.desktop"), "[Desktop Entry]\nName=Secret\n").unwrap();
        std::fs::write(
            apps.join(".hidden.desktop"),
            "[Desktop Entry]\nName=Hidden\n",
        )
        .unwrap();
        use std::os::unix::ffi::OsStringExt;
        let fifo =
            std::ffi::CString::new(apps.join("fifo.desktop").into_os_string().into_vec()).unwrap();
        // SAFETY: a plain syscall with a valid path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let dirs = vec![apps];
        for id in ["../secret", "a/../../secret", ".hidden"] {
            assert_eq!(app_name(id, &dirs).as_deref(), Some(id));
        }
        // A FIFO would block the reader until someone writes into it.
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(app_name("fifo", &dirs)));
        let name = receive.recv_timeout(std::time::Duration::from_secs(2));
        assert_eq!(name, Ok(Some("fifo".to_string())), "blocked on the FIFO");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn streams_are_described_as_the_portal_wants() {
        let results = streams_result(&[
            Stream {
                node_id: 42,
                source_type: SourceType::Monitor,
                position: (1920, 0),
                size: (1920, 1080),
            },
            Stream {
                node_id: 43,
                source_type: SourceType::Window,
                position: (0, 0),
                size: (800, 600),
            },
        ])
        .unwrap();
        let streams = &results["streams"];
        assert_eq!(streams.value_signature().to_string(), "a(ua{sv})");
        let streams: Vec<(u32, HashMap<String, OwnedVariant>)> =
            streams.try_clone().unwrap().try_into().unwrap();
        let property = |i: usize, key: &str| streams[i].1.get(key).map(|v| u32::try_from(v).ok());
        assert_eq!(property(0, "source_type"), Some(Some(SOURCE_MONITOR)));
        assert!(streams[0].1.contains_key("position"));
        // A window's position means nothing: it has none.
        assert_eq!(property(1, "source_type"), Some(Some(SOURCE_WINDOW)));
        assert!(!streams[1].1.contains_key("position"));
    }

    /// `restore_data` is `(suv)`, Pila's vendor and version, the grant's id
    /// in the variant; Pila reads back its own and no other.
    #[test]
    fn restore_data_names_the_grant_and_reads_back() {
        let started = Started {
            streams: Vec::new(),
            remembered: Some(("0a1b".to_string(), 2)),
        };
        let results = start_results(&started).unwrap();
        let data = &results["restore_data"];
        assert_eq!(data.value_signature().to_string(), "(suv)");
        assert_eq!(u32::try_from(&results["persist_mode"]).unwrap(), 2);
        assert_eq!(restore_id(data), Some("0a1b".to_string()));
        let other = Variant::from(("gnome".to_string(), 1u32, Variant::from("0a1b")));
        assert_eq!(restore_id(&other), None, "another backend's");
        let newer = Variant::from(("pila".to_string(), 2u32, Variant::from("0a1b")));
        assert_eq!(restore_id(&newer), None, "another version");
        assert_eq!(restore_id(&Variant::from(7u32)), None);
        let unremembered = start_results(&Started {
            streams: Vec::new(),
            remembered: None,
        })
        .unwrap();
        assert!(!unremembered.contains_key("restore_data"));
    }

    /// A request's parent window: a Wayland handle, an X11 window's id in
    /// hexadecimal (with `0x` or not), or nothing Pila can use.
    #[test]
    fn a_parent_window_is_a_handle_or_an_x11_id() {
        assert_eq!(
            parent_handle("wayland:abc123"),
            Some(ParentWindow::Wayland("abc123".into()))
        );
        assert_eq!(
            parent_handle("x11:5e00006"),
            Some(ParentWindow::X11(0x5e00006))
        );
        assert_eq!(parent_handle("x11:0x2a"), Some(ParentWindow::X11(0x2a)));
        assert_eq!(parent_handle(""), None);
        assert_eq!(parent_handle("wayland:"), None);
        assert_eq!(parent_handle("x11:nothex"), None);
        assert_eq!(parent_handle("other:1"), None);
    }

    /// The types an app selects: a monitor by default, windows when asked
    /// for, nothing Pila doesn't share (a virtual monitor alone).
    #[test]
    fn the_sources_are_what_the_app_selects() {
        let sources = |monitors, windows| Some(Sources { monitors, windows });
        assert_eq!(Sources::from_request(None), sources(true, false));
        assert_eq!(Sources::from_request(Some(1)), sources(true, false));
        assert_eq!(Sources::from_request(Some(2)), sources(false, true));
        assert_eq!(Sources::from_request(Some(3)), sources(true, true));
        assert_eq!(Sources::from_request(Some(4)), None);
        assert_eq!(Sources::from_request(Some(6)), sources(false, true));
    }
}
