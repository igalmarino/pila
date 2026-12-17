//! Screen capture permissions for direct Wayland protocols
//! (`wlr-screencopy` and `ext-image-copy-capture`).
//!
//! Off by default (`[permissions] enforce = false`): any unsandboxed client
//! may capture the screen (sandboxed apps never see these protocols,
//! `clients::is_privileged`). With `enforce = true`, capture requests from
//! clients are checked against:
//!
//! 1. `[[permission]]` rules in `config.toml`, matched against the client's
//!    executable path (`/proc/<pid>/exe`, read off the event loop) with `*`
//!    wildcards (`rules::wildcard_match`), last match winning (`allow`, `ask`,
//!    `deny`). The config is the only place a permission outlives Pila.
//! 2. Grants given in the prompt, in memory until Pila exits (the user logs
//!    out).
//! 3. Otherwise, a modal confirmation panel (`panel.rs`) showing the program
//!    name and full executable path, with Allow (`Enter`) and Deny (`Esc`).
//!
//! While the screen is locked, clients that would need a prompt are denied
//! outright; clients a rule or a grant allows (such as a locker capturing a
//! blurred background) continue to work.
//!
//! Portal screen sharing and portal screenshots always use Pila's own picker
//! (`share_picker.rs`) and grants (`screen_grants.rs`) and are unaffected.

use crate::i18n::{tr, tr_with};
use crate::render::Canvas;
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use smithay::{
    backend::renderer::gles::GlesRenderer,
    input::keyboard::Keysym,
    reexports::{
        calloop::timer::{TimeoutAction, Timer},
        wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
        wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        wayland_server::{backend::ClientId, Client, Resource},
    },
    utils::{Logical, Point, Rectangle, Scale, Size},
};
use tracing::{debug, info, warn};

use crate::{
    clients::ClientState,
    config::{Colors, PermissionAccess, PermissionRule},
    panel::{self, Item, ModalBuffers, ModalText},
    render::PilaRenderElement,
    rules::wildcard_match,
    Pila,
};

/// Panel geometry (logical pixels): wide enough for the question whole with a
/// long program name (`the_question_fits_for_a_long_program_name`), the
/// Allow/Deny buttons where `panel::footer_buttons` puts them.
const WIDTH: i32 = 720;
/// Its lines under the title: the program's path, what it asks, and how
/// long an answer lasts.
const PATH_AT: i32 = panel::NOTE_AT;
const NOTE_AT: i32 = PATH_AT + 24;
const LASTS_AT: i32 = NOTE_AT + 24;

/// How long Allow does nothing once the prompt shows: it may pop up while
/// the user is typing, and an Enter meant for the app mustn't allow a capture.
/// Deny works at once.
pub const ALLOW_DELAY: Duration = Duration::from_millis(500);

/// A capture request waiting on permission resolution or user confirmation.
#[derive(Clone)]
pub enum PendingCapture {
    Session(ExtImageCopyCaptureSessionV1),
    Screencopy(ZwlrScreencopyFrameV1),
}

impl PendingCapture {
    fn is_alive(&self) -> bool {
        match self {
            PendingCapture::Session(resource) => resource.is_alive(),
            PendingCapture::Screencopy(frame) => frame.is_alive(),
        }
    }

    /// The client that asked.
    fn client_id(&self) -> Option<ClientId> {
        match self {
            PendingCapture::Session(resource) => resource.client(),
            PendingCapture::Screencopy(frame) => frame.client(),
        }
        .map(|client| client.id())
    }

    fn matches_session(&self, target: &ExtImageCopyCaptureSessionV1) -> bool {
        matches!(self, PendingCapture::Session(resource) if resource == target)
    }

    fn matches_screencopy(&self, target: &ZwlrScreencopyFrameV1) -> bool {
        matches!(self, PendingCapture::Screencopy(frame) if frame == target)
    }
}

/// What groups concurrent requests into one prompt so a tool capturing
/// multiple outputs (e.g. `grim`) prompts once rather than per output.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PromptKey {
    Executable(String),
    Client(ClientId),
}

impl PromptKey {
    /// The program asking, if its executable is known.
    fn executable(&self) -> Option<&str> {
        match self {
            PromptKey::Executable(exe) => Some(exe),
            PromptKey::Client(_) => None,
        }
    }
}

/// A queued prompt waiting for its turn behind another prompt or modal panel.
struct Queued {
    key: PromptKey,
    requests: Vec<PendingCapture>,
}

/// The prompt currently shown on screen.
struct Shown {
    key: PromptKey,
    output: String,
    requests: Vec<PendingCapture>,
    /// The clients whose requests it shows. A request given up (a client that
    /// times out its frame, and asks again when the user tries again) leaves
    /// the prompt up while one of them is connected
    /// (`close_abandoned_capture_prompt`).
    asked_by: Vec<ClientId>,
    /// Allow waits `ALLOW_DELAY` from when it's seen.
    arming: Arming,
}

impl Shown {
    fn armed(&self) -> bool {
        self.arming.armed()
    }
}

/// When a consent panel (this prompt, the share picker, an app's shortcuts)
/// was first seen, its text drawn: its consent (Allow, Share, Remember,
/// Save) takes input `ALLOW_DELAY` after, so keys typed for an app or a
/// click meant for what was there before don't give it.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Arming(Option<Instant>);

impl Arming {
    pub(crate) fn armed(&self) -> bool {
        self.0.is_some_and(|since| since.elapsed() >= ALLOW_DELAY)
    }

    /// The panel is seen (its text is drawn), from its next frame. `true`
    /// the first time: the caller has it drawn again when it takes input
    /// (`Pila::redraw_when_armed`).
    pub(crate) fn seen(&mut self) -> bool {
        let first = self.0.is_none();
        self.0.get_or_insert_with(Instant::now);
        first
    }
}

/// Where the prompt panel and its interactive controls sit, global logical
/// coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub panel: Rectangle<i32, Logical>,
    pub allow: Rectangle<i32, Logical>,
    pub deny: Rectangle<i32, Logical>,
}

/// Whether the client `id` is still connected. Not `get_client_data`: a
/// client killed outside a dispatch (a protocol error from a commit applied
/// in `after_frames`) keeps its data until the next dispatch cleans it up.
fn connected(dh: &smithay::reexports::wayland_server::backend::Handle, id: &ClientId) -> bool {
    let mut found = false;
    dh.with_all_clients(|client| found |= client == *id);
    found
}

/// Lay out the prompt centered in `area`, `grow` wider than `WIDTH` (its
/// text in a longer language, `panel::fit`), narrower on an output that is.
pub fn layout(area: Rectangle<i32, Logical>, grow: i32) -> Layout {
    let width = panel::dialog_width(WIDTH, grow, area, panel::DIALOG_MIN_WIDTH);
    let body_bottom = LASTS_AT + panel::LINE_HEIGHT;
    let height = body_bottom + panel::FOOTER_GAP + panel::BUTTON_HEIGHT + panel::PADDING;
    let panel = panel::centered(area, Size::from((width, height)));
    let (allow, deny) = panel::footer_buttons(panel);
    Layout { panel, allow, deny }
}

/// What `Pila::scene` passes to the renderer while the prompt is open.
#[derive(Clone)]
pub struct ScenePrompt {
    pub output: String,
    pub layout: Layout,
    /// Allow takes input (`ALLOW_DELAY`): until then it's veiled.
    pub armed: bool,
    pub rounding: panel::Shape,
    /// What its text shows, for this layout.
    items: Vec<Item>,
    buffers: Rc<RefCell<ModalBuffers>>,
}

/// Capture permission state (`Pila::capture_permissions`).
#[derive(Default)]
pub struct CapturePermissions {
    /// Capture permissions given in the prompt until Pila exits, by
    /// executable path.
    grants: BTreeSet<String>,
    /// Session-only grants for clients whose executable couldn't be read.
    client_grants: HashSet<ClientId>,
    /// Connections whose request the user denied: the next ones that would
    /// ask fail without asking, until the program connects again (one
    /// retrying would bring the modal prompt back forever).
    client_denials: HashSet<ClientId>,
    /// Connections whose captures the user stopped (the tray's Stop): their
    /// next requests fail, enforced or not and whatever the rules say, until
    /// the program connects again, or one recording would start over at once.
    stopped: HashSet<ClientId>,
    /// Requests waiting for `/proc/<pid>/exe` to be read on a thread.
    resolving: HashMap<ClientId, Vec<PendingCapture>>,
    /// Clients whose executable is being read (`Pila::read_client_executable`).
    pub(crate) reading: HashSet<ClientId>,
    /// Prompts queued behind the current prompt or another modal panel.
    waiting: VecDeque<Queued>,
    /// The modal prompt currently shown.
    shown: Option<Shown>,
    /// The prompt's text.
    text: ModalText,
}

/// The decision of policy evaluation for an executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
    Ask,
}

/// What `client`'s capture gets: allowed when the prompt allowed this
/// connection, whose executable couldn't be read (`client_grants`), else what
/// the rules and grants say for its executable (`evaluate`). The one rule a
/// new capture and one going on (`stop_denied_captures`) are held to.
fn decision(
    rules: &[PermissionRule],
    grants: &BTreeSet<String>,
    client_grants: &HashSet<ClientId>,
    client: &ClientId,
    executable: Option<&str>,
) -> Decision {
    if executable.is_none() && client_grants.contains(client) {
        return Decision::Allow;
    }
    evaluate(rules, grants, executable)
}

/// Evaluate `[[permission]]` rules (last match wins), falling back to the
/// prompt's grants, then `Ask`.
pub fn evaluate(
    rules: &[PermissionRule],
    grants: &BTreeSet<String>,
    executable: Option<&str>,
) -> Decision {
    let Some(exe) = executable else {
        return Decision::Ask;
    };
    let rule = rules
        .iter()
        .rev()
        .find(|rule| wildcard_match(&rule.executable, exe))
        .map(|rule| rule.access);
    match rule {
        Some(PermissionAccess::Allow) => Decision::Allow,
        Some(PermissionAccess::Deny) => Decision::Deny,
        Some(PermissionAccess::Ask) | None => {
            if grants.contains(exe) {
                Decision::Allow
            } else {
                Decision::Ask
            }
        }
    }
}

/// The prompt's question, short enough to fit whole for a long program
/// name. A permission is a program's, for every capture (the screen or any
/// window), whatever it asked for first: the note under it says so.
fn title(executable: Option<&str>) -> String {
    match executable {
        Some(exe) => tr_with(
            "Allow {program} to capture your screen?",
            &[("program", program_name(exe))],
        ),
        None => tr("Allow an unknown program to capture your screen?").to_string(),
    }
}

/// Short program name for the prompt title (e.g. `"/usr/bin/grim"` -> `"grim"`).
pub(crate) fn program_name(executable: &str) -> &str {
    Path::new(executable)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(executable)
}

/// The executable a `/proc/<pid>/exe` link names: without the ` (deleted)`
/// the kernel adds once the file is gone, as when a package update replaced
/// a program still running, so its rules and grants still match. `None` for
/// a program run from memory (`/memfd:<any name it chose>`), or anything
/// else but a path: no rule or grant can name it, so it's always asked.
fn executable_path(target: &Path) -> Option<String> {
    let path = target.to_string_lossy();
    if !path.starts_with('/') || path.starts_with("/memfd:") {
        return None;
    }
    Some(path.strip_suffix(" (deleted)").unwrap_or(&path).to_string())
}

/// Read `/proc/<pid>/exe` off the event loop: the executable's canonical
/// path, if it can be read.
pub(crate) fn read_executable(pid: i32) -> Option<String> {
    let path = format!("/proc/{pid}/exe");
    match std::fs::read_link(&path) {
        Ok(target) => {
            let path = executable_path(&target);
            if path.is_none() {
                info!(
                    pid,
                    ?target,
                    "permissions: a client run from memory, no executable"
                );
            }
            path
        }
        Err(err) => {
            debug!(pid, ?err, "permissions: couldn't read client executable");
            None
        }
    }
}

impl Pila {
    /// Check whether `client` is allowed to carry out `request`.
    ///
    /// When `[permissions] enforce` is off, allows immediately with no I/O.
    /// Otherwise resolves `/proc/<pid>/exe` off the event loop (cached on
    /// `ClientState`), evaluates `[[permission]]` rules and grants, and either
    /// executes `request`, denies it, or opens the modal prompt.
    pub(crate) fn authorize_capture(&mut self, client: &Client, request: PendingCapture) {
        // Stopped by the user (the tray's Stop, `stop_client_captures`),
        // enforced or not.
        if self.capture_permissions.stopped.contains(&client.id()) {
            // Logged once, when stopped (`tray.rs`): a recorder retries a
            // few times before it gives up.
            debug!("capture refused: stopped on this connection");
            self.deny_capture(request);
            return;
        }
        if !self.config.permissions.enforce {
            self.approve_capture(request);
            return;
        }
        let client_id = client.id();
        let cached = client
            .get_data::<ClientState>()
            .and_then(|s| s.executable.get().cloned());
        if let Some(identity) = cached {
            self.decide_capture(client_id, identity, request);
            return;
        }
        self.capture_permissions
            .resolving
            .entry(client_id)
            .or_default()
            .push(request);
        self.read_client_executable(client);
    }

    /// Read `client`'s executable on a thread (`ClientState::executable`),
    /// unless it's on its way; then whoever waits for it is told: the
    /// requests waiting in `resolving` are decided, its captures stopped if
    /// it isn't allowed (`stop_denied_captures`), and the capture indicator
    /// names it. Without a process id, or a thread, it's unknown.
    pub(crate) fn read_client_executable(&mut self, client: &Client) {
        if !self.capture_permissions.reading.insert(client.id()) {
            return;
        }
        let pid = client.get_data::<ClientState>().and_then(|s| s.pid);
        let Some(pid) = pid else {
            return self.client_executable_read(client.clone(), None);
        };
        let waiting = client.clone();
        let started = self.off_loop(
            "pila-client-exe",
            move || read_executable(pid),
            move |state, executable| state.client_executable_read(waiting, executable),
        );
        if !started {
            self.client_executable_read(client.clone(), None);
        }
    }

    fn client_executable_read(&mut self, client: Client, executable: Option<String>) {
        self.capture_permissions.reading.remove(&client.id());
        if let Some(data) = client.get_data::<ClientState>() {
            let _ = data.executable.set(executable.clone());
        }
        self.capturing_program_read(&client, executable.as_deref());
        let client_id = client.id();
        let requests = self
            .capture_permissions
            .resolving
            .remove(&client_id)
            .unwrap_or_default();
        for request in requests {
            if !request.is_alive() {
                continue;
            }
            if !self.config.permissions.enforce {
                self.approve_capture(request);
            } else {
                self.decide_capture(client_id.clone(), executable.clone(), request);
            }
        }
        // Its captures started while `enforce` was off, unchecked.
        self.stop_denied_captures();
    }

    fn decide_capture(
        &mut self,
        client_id: ClientId,
        executable: Option<String>,
        request: PendingCapture,
    ) {
        let exe = executable.as_deref();
        match decision(
            &self.config.permission_rules,
            &self.capture_permissions.grants,
            &self.capture_permissions.client_grants,
            &client_id,
            exe,
        ) {
            Decision::Allow => {
                debug!(executable = exe.unwrap_or("?"), "capture allowed");
                self.approve_capture(request);
            }
            Decision::Deny => {
                info!(executable = exe.unwrap_or("?"), "capture denied by rule");
                self.deny_capture(request);
            }
            Decision::Ask => {
                if self.capture_permissions.client_denials.contains(&client_id) {
                    info!(
                        executable = exe.unwrap_or("?"),
                        "capture denied: denied before on this connection"
                    );
                    self.deny_capture(request);
                    return;
                }
                if self.is_locked() {
                    info!(
                        executable = exe.unwrap_or("?"),
                        "capture denied while locked"
                    );
                    self.deny_capture(request);
                    return;
                }
                self.queue_capture_prompt(client_id, executable, request);
            }
        }
    }

    fn queue_capture_prompt(
        &mut self,
        client_id: ClientId,
        executable: Option<String>,
        request: PendingCapture,
    ) {
        let key = match executable {
            Some(exe) => PromptKey::Executable(exe),
            None => PromptKey::Client(client_id.clone()),
        };
        // Coalesce into an open prompt for the same program/client.
        if let Some(shown) = self.capture_permissions.shown.as_mut() {
            if shown.key == key {
                if !shown.asked_by.contains(&client_id) {
                    shown.asked_by.push(client_id);
                }
                shown.requests.push(request);
                return;
            }
        }
        // Or into an already-queued prompt for the same program/client.
        if let Some(queued) = self
            .capture_permissions
            .waiting
            .iter_mut()
            .find(|q| q.key == key)
        {
            queued.requests.push(request);
            return;
        }
        self.capture_permissions.waiting.push_back(Queued {
            key,
            requests: vec![request],
        });
        self.show_capture_permission();
    }

    /// Show the next queued permission prompt if no modal panel is open.
    pub(crate) fn show_capture_permission(&mut self) {
        if self.capture_permissions.shown.is_some() || self.capture_permissions.waiting.is_empty() {
            return;
        }
        if self.is_locked() {
            let waiting = std::mem::take(&mut self.capture_permissions.waiting);
            for queued in waiting {
                for request in queued.requests {
                    self.deny_capture(request);
                }
            }
            return;
        }
        // Its own isn't (just above): another one.
        if self.modal_panel_open() {
            return;
        }
        while let Some(mut queued) = self.capture_permissions.waiting.pop_front() {
            queued.requests.retain(PendingCapture::is_alive);
            if queued.requests.is_empty() {
                continue;
            }
            // Decided since it was queued (a rule reloaded, a grant given to
            // the same program by another prompt): never asked about.
            match self.capture_decision(&queued.key) {
                Decision::Allow => {
                    self.resolve_captures(queued.requests, true);
                    continue;
                }
                Decision::Deny => {
                    self.resolve_captures(queued.requests, false);
                    continue;
                }
                Decision::Ask => {}
            }
            let Some(output) = self.output_at(self.pointer_location()) else {
                for request in queued.requests {
                    self.deny_capture(request);
                }
                continue;
            };
            self.close_transient_panels();
            info!(
                executable = queued.key.executable().unwrap_or("?"),
                "asking for screen capture permission"
            );
            let mut asked_by: Vec<ClientId> = Vec::new();
            for id in queued.requests.iter().filter_map(PendingCapture::client_id) {
                if !asked_by.contains(&id) {
                    asked_by.push(id);
                }
            }
            self.capture_permissions.shown = Some(Shown {
                key: queued.key,
                output: output.name(),
                requests: queued.requests,
                asked_by,
                arming: Arming::default(),
            });
            self.capture_permissions.text.reset();
            self.queue_redraw();
            self.draw_capture_permission_text();
            return;
        }
    }

    /// What the rules and grants say now about the program `key` names.
    fn capture_decision(&self, key: &PromptKey) -> Decision {
        evaluate(
            &self.config.permission_rules,
            &self.capture_permissions.grants,
            key.executable(),
        )
    }

    pub fn capture_permission_open(&self) -> bool {
        self.capture_permissions.shown.is_some()
    }

    /// A panel whose consent (Allow, Share, Remember) was just seen: `redraw`
    /// once `ALLOW_DELAY` has passed, when it takes input and its veil
    /// (`panel::unarmed_veil`) goes. A timer that paces no frames: one
    /// redraw.
    pub(crate) fn redraw_when_armed(&mut self, redraw: fn(&mut Pila)) {
        let timer = Timer::from_duration(ALLOW_DELAY);
        let inserted = self.loop_handle.insert_source(timer, move |_, _, state| {
            redraw(state);
            TimeoutAction::Drop
        });
        if let Err(err) = inserted {
            warn!(%err, "can't time when a panel takes input");
        }
    }

    /// The prompt has been seen long enough to take an Allow (`ALLOW_DELAY`).
    fn capture_permission_armed(&self) -> bool {
        self.capture_permissions
            .shown
            .as_ref()
            .is_some_and(Shown::armed)
    }

    fn take_capture_permission(&mut self) -> Option<Shown> {
        let shown = self.capture_permissions.shown.take()?;
        self.capture_permissions.text.reset();
        self.queue_redraw();
        Some(shown)
    }

    fn after_capture_permission_closed(&mut self) {
        self.show_capture_permission();
        if !self.capture_permission_open() {
            self.show_share_picker();
        }
    }

    /// User clicked Allow or pressed Enter: record the grant, until Pila
    /// exits, and proceed with the pending captures.
    fn allow_capture_permission(&mut self) {
        let Some(shown) = self.take_capture_permission() else {
            return;
        };
        match &shown.key {
            PromptKey::Executable(exe) => {
                info!(executable = exe.as_str(), "capture permission allowed");
                self.record_capture_grant(exe.clone());
            }
            PromptKey::Client(id) => {
                // Those gone are forgotten, as denials are.
                let dh = self.display_handle.backend_handle();
                let grants = &mut self.capture_permissions.client_grants;
                grants.retain(|id| connected(&dh, id));
                grants.insert(id.clone());
                info!("capture permission allowed for unknown client (this session)");
            }
        }
        self.resolve_captures(shown.requests, true);
        self.after_capture_permission_closed();
    }

    /// User clicked Deny or pressed Escape: fail/stop the pending captures,
    /// and remember it for the connections that asked
    /// (`CapturePermissions::client_denials`).
    fn deny_capture_permission(&mut self) {
        let Some(shown) = self.take_capture_permission() else {
            return;
        };
        info!(
            executable = shown.key.executable().unwrap_or("?"),
            "capture permission denied"
        );
        // Not asked again on these connections; those gone are forgotten.
        let dh = self.display_handle.backend_handle();
        let denials = &mut self.capture_permissions.client_denials;
        denials.retain(|id| connected(&dh, id));
        denials.extend(
            shown
                .asked_by
                .iter()
                .filter(|id| connected(&dh, id))
                .cloned(),
        );
        self.resolve_captures(shown.requests, false);
        self.after_capture_permission_closed();
    }

    /// Cancel the open and queued capture prompts (when the session locks).
    /// Requests still waiting for an executable aren't decided yet: they're
    /// decided once it's read, and those that would ask are refused then,
    /// while locked (`decide_capture`).
    pub fn cancel_capture_permissions(&mut self) {
        let waiting = std::mem::take(&mut self.capture_permissions.waiting);
        for queued in waiting {
            self.resolve_captures(queued.requests, false);
        }
        if let Some(shown) = self.take_capture_permission() {
            info!(
                executable = shown.key.executable().unwrap_or("?"),
                "capture permission cancelled"
            );
            self.resolve_captures(shown.requests, false);
        }
    }

    /// Approve (`approve`) or deny the requests still alive.
    fn resolve_captures(&mut self, requests: Vec<PendingCapture>, approve: bool) {
        for request in requests.into_iter().filter(PendingCapture::is_alive) {
            if approve {
                self.approve_capture(request);
            } else {
                self.deny_capture(request);
            }
        }
    }

    /// A client destroyed an ext-image-copy-capture session while it may have
    /// been awaiting permission.
    pub(crate) fn cancel_pending_capture_session(
        &mut self,
        session: &ExtImageCopyCaptureSessionV1,
    ) {
        self.remove_pending_capture(|r| r.matches_session(session));
    }

    /// A client destroyed a wlr-screencopy frame while it may have been
    /// awaiting permission.
    pub(crate) fn cancel_pending_screencopy(&mut self, frame: &ZwlrScreencopyFrameV1) {
        self.remove_pending_capture(|r| r.matches_screencopy(frame));
    }

    fn remove_pending_capture(&mut self, matches: impl Fn(&PendingCapture) -> bool) {
        for requests in self.capture_permissions.resolving.values_mut() {
            requests.retain(|r| !matches(r));
        }
        self.capture_permissions
            .resolving
            .retain(|_, requests| !requests.is_empty());
        for queued in &mut self.capture_permissions.waiting {
            queued.requests.retain(|r| !matches(r));
        }
        self.capture_permissions
            .waiting
            .retain(|q| !q.requests.is_empty());
        // The prompt stays: its program may ask again (`asked_by`).
        if let Some(shown) = self.capture_permissions.shown.as_mut() {
            shown.requests.retain(|r| !matches(r));
        }
    }

    /// Close the prompt once nothing it asks about is left: no request, and
    /// none of the clients that asked connected. Every loop iteration
    /// (`after_frames`): a disconnect cancels the requests still pending
    /// (the `destroyed` callbacks, `remove_pending_capture`), but one after
    /// they were given up calls nothing.
    pub(crate) fn close_abandoned_capture_prompt(&mut self) {
        let Some(shown) = self.capture_permissions.shown.as_ref() else {
            return;
        };
        if !shown.requests.is_empty() {
            return;
        }
        let dh = self.display_handle.backend_handle();
        if shown.asked_by.iter().any(|id| connected(&dh, id)) {
            return;
        }
        info!(
            executable = shown.key.executable().unwrap_or("?"),
            "capture permission prompt closed: its program is gone"
        );
        self.take_capture_permission();
        self.after_capture_permission_closed();
    }

    fn approve_capture(&mut self, request: PendingCapture) {
        // Whatever path approves it (an executable read, a reload, a
        // prompt), a connection whose captures the user stopped gets none.
        let stopped = request
            .client_id()
            .is_some_and(|id| self.capture_permissions.stopped.contains(&id));
        if stopped {
            debug!("capture refused: stopped on this connection");
            self.deny_capture(request);
            return;
        }
        match request {
            PendingCapture::Session(resource) => self.authorize_capture_session(&resource),
            PendingCapture::Screencopy(frame) => self.enqueue_screencopy(&frame),
        }
    }

    fn deny_capture(&mut self, request: PendingCapture) {
        match request {
            PendingCapture::Session(resource) => self.deny_capture_session(&resource),
            PendingCapture::Screencopy(frame) => {
                if frame.is_alive() {
                    frame.failed();
                }
            }
        }
    }

    fn record_capture_grant(&mut self, executable: String) {
        self.capture_permissions.grants.insert(executable);
    }

    /// Re-evaluate open/queued prompts and active captures when `[permissions]`
    /// or `[[permission]]` changed on config reload.
    pub(crate) fn permissions_config_changed(&mut self) {
        if !self.config.permissions.enforce {
            let waiting = std::mem::take(&mut self.capture_permissions.waiting);
            for queued in waiting {
                self.resolve_captures(queued.requests, true);
            }
            if let Some(shown) = self.take_capture_permission() {
                self.resolve_captures(shown.requests, true);
                self.after_capture_permission_closed();
            }
            return;
        }

        // The queued prompts first: closing the one shown brings up the next
        // (`after_capture_permission_closed`), which must be decided by the
        // new rules already.
        let waiting = std::mem::take(&mut self.capture_permissions.waiting);
        for queued in waiting {
            match self.capture_decision(&queued.key) {
                Decision::Allow => self.resolve_captures(queued.requests, true),
                Decision::Deny => self.resolve_captures(queued.requests, false),
                Decision::Ask => self.capture_permissions.waiting.push_back(queued),
            }
        }

        // Then the prompt shown.
        let decision = (self.capture_permissions.shown.as_ref())
            .map(|shown| self.capture_decision(&shown.key));
        match decision {
            Some(Decision::Allow) => {
                if let Some(shown) = self.take_capture_permission() {
                    self.resolve_captures(shown.requests, true);
                    self.after_capture_permission_closed();
                }
            }
            // The rule's answer, not the user's: nothing remembered, the
            // rule says it while it's there.
            Some(Decision::Deny) => {
                if let Some(shown) = self.take_capture_permission() {
                    self.resolve_captures(shown.requests, false);
                    self.after_capture_permission_closed();
                }
            }
            Some(Decision::Ask) | None => self.show_capture_permission(),
        }

        // Stop any running captures whose executable is now explicitly denied.
        self.stop_denied_captures();
    }

    /// Stop active capture sessions / pending screencopies whose client is no
    /// longer allowed (after forgetting a grant or adding a `deny` rule).
    fn stop_denied_captures(&mut self) {
        if !self.config.permissions.enforce {
            return;
        }
        let rules = &self.config.permission_rules;
        let grants = &self.capture_permissions.grants;
        let client_grants = &self.capture_permissions.client_grants;
        // Whether the client of `id` may capture: `None` while its
        // executable isn't known yet (it captured while `enforce` was off),
        // to be read and checked then (`read_client_executable`).
        let mut unresolved = Vec::new();
        let mut allowed = |dh: &smithay::reexports::wayland_server::DisplayHandle,
                           id: smithay::reexports::wayland_server::backend::ObjectId|
         -> Option<bool> {
            let client = dh.get_client(id).ok()?;
            // A client without `ClientState` (Xwayland's own) has no
            // executable to read: unknown now, as it will stay. Sent to be
            // read, it would come back here at once, and again.
            let executable = match client.get_data::<ClientState>() {
                Some(data) => match data.executable.get() {
                    Some(executable) => executable.clone(),
                    None => {
                        unresolved.push(client);
                        return None;
                    }
                },
                None => None,
            };
            let exe = executable.as_deref();
            Some(decision(rules, grants, client_grants, &client.id(), exe) == Decision::Allow)
        };

        let mut stopped = Vec::new();
        for session in &self.capture.sessions {
            if session.is_authorized()
                && allowed(&self.display_handle, session.resource_id()) == Some(false)
            {
                stopped.push(session.resource());
            }
        }
        let dh = &self.display_handle;
        self.capture.screencopies.retain(|frame| {
            let keep = allowed(dh, frame.id()) != Some(false);
            if !keep && frame.is_alive() {
                frame.failed();
            }
            keep
        });
        for resource in stopped {
            self.deny_capture_session(&resource);
        }
        for client in unresolved {
            self.read_client_executable(&client);
        }
    }

    /// The user stopped `client`'s captures (the tray's Stop,
    /// `Pila::stop_capture`): its sessions stop, its screencopies fail, and
    /// so do its next requests until it connects again (`stopped`).
    pub(crate) fn stop_client_captures(&mut self, client: &ClientId) {
        let dh = self.display_handle.backend_handle();
        let stopped = &mut self.capture_permissions.stopped;
        stopped.retain(|id| connected(&dh, id));
        stopped.insert(client.clone());
        let mine = |owner: Option<Client>| owner.is_some_and(|c| c.id() == *client);
        let sessions: Vec<_> = self
            .capture
            .sessions
            .iter()
            .map(|session| session.resource())
            .filter(|resource| mine(resource.client()))
            .collect();
        for resource in sessions {
            self.deny_capture_session(&resource);
        }
        self.capture.screencopies.retain(|frame| {
            let stop = mine(frame.client());
            if stop && frame.is_alive() {
                frame.failed();
            }
            !stop
        });
    }

    /// The prompt's grants, for the state dump (`capture_permission_json`).
    fn grants_json(&self) -> Vec<Value> {
        (self.capture_permissions.grants.iter())
            .map(|executable| json!({ "executable": executable }))
            .collect()
    }

    // --- Input (`input.rs`) -------------------------------------------------

    /// Key press while the prompt is open (modal: takes every key).
    pub fn capture_permission_key(&mut self, sym: Keysym) {
        if self.capture_permissions.shown.is_none() {
            return;
        }
        match sym {
            Keysym::Return | Keysym::KP_Enter if self.capture_permission_armed() => {
                self.allow_capture_permission()
            }
            Keysym::Escape => self.deny_capture_permission(),
            _ => {}
        }
    }

    /// Pointer press at `location` while the prompt is open (modal: takes every
    /// click).
    pub fn capture_permission_press(&mut self, location: Point<f64, Logical>) {
        let Some(view) = self.scene_capture_permission() else {
            return;
        };
        let layout = &view.layout;
        if layout.allow.to_f64().contains(location) {
            if self.capture_permission_armed() {
                self.allow_capture_permission();
            }
        } else if layout.deny.to_f64().contains(location) {
            self.deny_capture_permission();
        }
    }

    // --- Scene & Rendering (`render.rs`, `panel.rs`) ------------------------

    /// The prompt for `Pila::scene`, while it's open.
    pub(crate) fn scene_capture_permission(&self) -> Option<ScenePrompt> {
        let shown = self.capture_permissions.shown.as_ref()?;
        let (output, area) = self.output_named_or_first(Some(&shown.output))?;
        let (layout, items) = panel::fit(
            |grow| layout(area, grow),
            |l| l.panel,
            |l| items(shown, l, &self.config.colors),
        );
        Some(ScenePrompt {
            output: output.name(),
            armed: shown.armed(),
            layout,
            rounding: panel::rounding(&self.config),
            items,
            buffers: self.capture_permissions.text.buffers.clone(),
        })
    }

    /// Render the prompt's text on a background thread when needed.
    pub(crate) fn draw_capture_permission_text(&mut self) {
        let Some(view) = self.scene_capture_permission() else {
            return;
        };
        let key = self.panel_text_key(
            &view.output,
            view.items,
            (view.layout.panel.size.w, view.layout.panel.size.h),
        );
        self.draw_panel_text(
            key,
            view.buffers.borrow().text.as_ref(),
            "pila-permission-text",
            |state| &mut state.capture_permissions.text.pending,
            Self::draw_capture_permission_text,
            |state, text| {
                state.capture_permissions.text.buffers.borrow_mut().text = Some(text);
                // Seen from its next frame: Allow counts from now, and is
                // drawn again when it takes input.
                if let Some(shown) = state.capture_permissions.shown.as_mut() {
                    if shown.arming.seen() {
                        state.redraw_when_armed(|state| {
                            if let Some(view) = state.scene_capture_permission() {
                                state.queue_redraw_named_output(&view.output);
                            }
                        });
                    }
                }
                state.queue_redraw();
            },
        );
    }

    /// State dump for automated tests (`introspect.rs`).
    pub fn capture_permission_json(&self) -> Value {
        let rect = crate::introspect::rect;
        let shown = self
            .capture_permissions
            .shown
            .as_ref()
            .zip(self.scene_capture_permission())
            .map(|(shown, view)| {
                json!({
                    "executable": shown.key.executable(),
                    "title": title(shown.key.executable()),
                    "output": view.output,
                    "requests": shown.requests.len(),
                    "panel": rect(view.layout.panel),
                    "allow": rect(view.layout.allow),
                    "deny": rect(view.layout.deny),
                    "text": view.buffers.borrow().text.is_some(),
                    "armed": shown.armed(),
                })
            });
        json!({
            "enforce": self.config.permissions.enforce,
            "shown": shown,
            "waiting": self.capture_permissions.waiting.len(),
            "grants": self.grants_json(),
        })
    }
}

fn items(shown: &Shown, layout: &Layout, colors: &Colors) -> Vec<Item> {
    let width = layout.panel.size.w;
    let title = title(shown.key.executable());
    let path_line = shown
        .key
        .executable()
        .unwrap_or(tr("Executable path unavailable"))
        .to_string();
    // A program allowed may capture anything, whatever it asked for first.
    let detail = tr("It will be able to see everything on your screen, and any window.");
    // Only the config keeps a permission past the session.
    let lasts = tr("Allowed until you log out. To always allow it, add a [[permission]] rule.");
    let mut items = vec![
        panel::title(&title, width, colors),
        panel::note(&path_line, PATH_AT, width, colors),
        panel::note(detail, NOTE_AT, width, colors),
        panel::note(lasts, LASTS_AT, width, colors),
    ];
    items.extend(panel::button_labels(
        layout.panel,
        (layout.allow, tr("Allow")),
        (layout.deny, tr("Deny")),
        colors,
    ));
    items
}

/// The prompt's render elements for `output_name`, front to back: the panel on
/// its output once its text is drawn, and the modal dim on every output.
pub fn elements(
    renderer: &mut GlesRenderer,
    view: &ScenePrompt,
    colors: &Colors,
    output_name: &str,
    output_geo: Rectangle<i32, Logical>,
    scale: Scale<f64>,
) -> Vec<PilaRenderElement> {
    let layout = &view.layout;
    let mut elements = panel::modal_elements(
        renderer,
        &mut view.buffers.borrow_mut(),
        &view.output,
        layout.panel,
        view.rounding,
        panel::buttons(layout.allow, layout.deny, colors),
        colors,
        output_name,
        output_geo,
        scale,
    );
    panel::veil_until_armed(
        &mut elements,
        view.armed,
        &mut view.buffers.borrow_mut(),
        output_name == view.output,
        layout.allow,
        colors,
        Canvas {
            origin: output_geo.loc,
            scale,
        },
    );
    elements
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(executable: &str, access: PermissionAccess) -> PermissionRule {
        PermissionRule {
            executable: executable.to_string(),
            access,
        }
    }

    #[test]
    fn rules_apply_in_order_and_override_grants() {
        let rules = [
            rule("*", PermissionAccess::Deny),
            rule("/usr/bin/grim", PermissionAccess::Allow),
            rule("/usr/bin/wf-*", PermissionAccess::Ask),
        ];
        let grants = BTreeSet::from(["/usr/bin/wf-recorder".into(), "/usr/bin/secret".into()]);
        // Explicitly allowed by rule.
        assert_eq!(
            evaluate(&rules, &grants, Some("/usr/bin/grim")),
            Decision::Allow
        );
        // `ask` rule honors a grant from the prompt.
        assert_eq!(
            evaluate(&rules, &grants, Some("/usr/bin/wf-recorder")),
            Decision::Allow
        );
        // `ask` rule without grant prompts.
        assert_eq!(
            evaluate(&rules, &grants, Some("/usr/bin/wf-other")),
            Decision::Ask
        );
        // `deny` rule overrides even a grant from the prompt (a rule
        // reloaded after it was given).
        assert_eq!(
            evaluate(&rules, &grants, Some("/usr/bin/secret")),
            Decision::Deny
        );
        // Unknown executable always asks (never matches wildcards or grants).
        assert_eq!(evaluate(&rules, &grants, None), Decision::Ask);
    }

    #[test]
    fn prompt_layout_fits_inside_panel_without_overlapping_buttons() {
        let narrow = Rectangle::new((0, 0).into(), (480, 800).into());
        let l = layout(narrow, 0);
        assert!(narrow.contains_rect(l.panel));
        assert!(l.panel.contains_rect(l.deny) && !l.allow.overlaps(l.deny));
        let area = Rectangle::new((0, 0).into(), (1280, 800).into());
        let l = layout(area, 0);
        assert!(area.contains_rect(l.panel));
        assert!(l.panel.contains_rect(l.allow));
        assert!(l.panel.contains_rect(l.deny));
        assert!(!l.allow.overlaps(l.deny));
        // The buttons sit below the notes.
        assert!(l.allow.loc.y >= l.panel.loc.y + LASTS_AT + panel::LINE_HEIGHT);
    }

    /// The question fits the prompt whole for a long program name (it used
    /// to end in "…" for one as long as wf-recorder).
    #[test]
    fn the_question_fits_for_a_long_program_name() {
        let style = crate::text::Style {
            size: f32::from(panel::TITLE.size),
            bold: panel::TITLE.bold,
        };
        for question in [title(Some("/usr/bin/gpu-screen-recorder")), title(None)] {
            let Some(fits) = crate::text::fits(&question, style, WIDTH - 2 * panel::PADDING) else {
                eprintln!("no fonts: skipped");
                return;
            };
            assert!(fits, "{question:?} is cut");
        }
    }

    #[test]
    fn a_replaced_executable_keeps_its_path() {
        assert_eq!(
            executable_path(Path::new("/usr/bin/wf-recorder (deleted)")).as_deref(),
            Some("/usr/bin/wf-recorder")
        );
        assert_eq!(
            executable_path(Path::new("/usr/bin/grim")).as_deref(),
            Some("/usr/bin/grim")
        );
    }

    /// A program run from memory (`memfd_create` and `execveat`) has no
    /// file: its name is anything it chose, `*/grim` included, so it's no
    /// one a rule or grant could name.
    #[test]
    fn a_program_run_from_memory_has_no_executable() {
        assert_eq!(executable_path(Path::new("/memfd:/grim (deleted)")), None);
        assert_eq!(executable_path(Path::new("/memfd:grim (deleted)")), None);
        assert_eq!(executable_path(Path::new("grim")), None);
    }

    #[test]
    fn program_name_extracts_basename() {
        assert_eq!(program_name("/usr/bin/grim"), "grim");
        assert_eq!(program_name("grim"), "grim");
        assert_eq!(program_name("/"), "/");
    }
}
