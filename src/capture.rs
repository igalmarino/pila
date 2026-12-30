//! Screen capture: ext-image-capture-source-v1 (what to capture: an output
//! or a window) and ext-image-copy-capture-v1 (copying it into client
//! buffers). Screenshot tools (grim) and screen sharing
//! (xdg-desktop-portal-wlr, for browsers and OBS through PipeWire) use them.
//! Built on the bindings from `wayland-protocols`: Smithay implements both
//! too (`wayland::image_copy_capture`), but accepts misuses Pila refuses. As
//! protocol errors: a frame attached to or captured again after `capture`, a
//! `capture` with no buffer, a cursor's second session (`duplicate_session`),
//! an unknown option to the manager (`invalid_option`). By failing the frame
//! (`buffer_constraints`): an shm buffer of another size than advertised,
//! larger ones included. (`tests/capture.rs`:
//! `a_frame_misused_is_a_protocol_error`,
//! `a_cursor_session_is_stopped_from_the_start`,
//! `a_buffer_of_the_wrong_size_fails`.)
//!
//! A session advertises its buffer constraints (the source's size in
//! physical pixels and the shm formats), then copies one frame per `capture`.
//! The first frame of a session is copied right away; later ones wait until
//! the source changes: after every event-loop iteration that drew a frame
//! (`Pila::after_frames`) pending captures are checked against a per-session damage tracker, and
//! only copied (with that damage) once something changed. A source that
//! changes size re-sends the constraints and fails the pending frame; a
//! source that goes away stops the session.
//!
//! Frames are rendered offscreen from the same scene the backends draw
//! (`render.rs`), at the source's scale: an output at its own scale, a window
//! at the scale of the output it's drawn for (`Pila::window_output`), or off
//! every output at the scale its client was last told, so a share keeps its
//! size when the window is minimized. A window is captured without pila's
//! title bar. While the session is locked, outputs capture the lock screen
//! and window captures wait. With `paint_cursors`, the cursor is included
//! (nested, only client-drawn cursors: the host draws named ones).
//!
//! Buffers may be shm (read back from an offscreen texture, rows reversed:
//! GL reads bottom-up) or dma-buf on the renderer's device (rendered into
//! directly; what xdg-desktop-portal-wlr uses for PipeWire). Cursor
//! sessions are created stopped. Any client but a sandboxed one
//! (`clients::is_privileged`) may capture, as with other compositors.

use crate::copy_thread::Job;
use crate::render::Canvas;
use crate::sync::Locked;
use std::{
    cell::RefCell,
    collections::HashMap,
    os::fd::OwnedFd,
    rc::Rc,
    sync::Mutex,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, Buffer as _, Fourcc},
        egl::fence::EGLFence,
        renderer::{
            buffer_type,
            damage::OutputDamageTracker,
            element::AsRenderElements,
            gles::{GlesMapping, GlesRenderer, GlesTarget, GlesTexture},
            sync::SyncPoint,
            Bind, BufferType, ExportMem, Offscreen, Texture, TextureMapping,
        },
    },
    desktop::Window,
    output::{Output, WeakOutput},
    reexports::{
        calloop::{
            generic::Generic,
            timer::{TimeoutAction, Timer},
            Interest, Mode, PostAction,
        },
        wayland_protocols::ext::{
            image_capture_source::v1::server::{
                ext_foreign_toplevel_image_capture_source_manager_v1::{
                    self as toplevel_source_manager, ExtForeignToplevelImageCaptureSourceManagerV1,
                },
                ext_image_capture_source_v1::{self as source, ExtImageCaptureSourceV1},
                ext_output_image_capture_source_manager_v1::{
                    self as output_source_manager, ExtOutputImageCaptureSourceManagerV1,
                },
            },
            image_copy_capture::v1::server::{
                ext_image_copy_capture_cursor_session_v1::{
                    self as cursor_session, ExtImageCopyCaptureCursorSessionV1,
                },
                ext_image_copy_capture_frame_v1::{
                    self as frame, ExtImageCopyCaptureFrameV1, FailureReason,
                },
                ext_image_copy_capture_manager_v1::{
                    self as manager, ExtImageCopyCaptureManagerV1,
                },
                ext_image_copy_capture_session_v1::{
                    self as session, ExtImageCopyCaptureSessionV1,
                },
            },
        },
        wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        wayland_server::{
            backend::{ClientId, ObjectId},
            protocol::{wl_buffer::WlBuffer, wl_output, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
        },
    },
    utils::{Logical, Monotonic, Physical, Point, Rectangle, Scale, Size, Time, Transform},
    wayland::{
        compositor::with_states,
        dmabuf::get_dmabuf,
        foreign_toplevel_list::ForeignToplevelHandle,
        fractional_scale::with_fractional_scale,
        seat::WaylandFocus,
        shm::{with_buffer_contents, with_buffer_contents_mut},
    },
};
use tracing::{debug, trace, warn};

use crate::{
    render::{self, PilaRenderElement},
    scale::output_scale,
    Pila,
};

/// The shm formats offered. Rendering reads back RGBA, swizzled per format
/// (`shm_read_order`: each one has its order, a test checks).
pub(crate) const SHM_FORMATS: [wl_shm::Format; 4] = [
    wl_shm::Format::Argb8888,
    wl_shm::Format::Xrgb8888,
    wl_shm::Format::Abgr8888,
    wl_shm::Format::Xbgr8888,
];

/// The order a copy into a client's shm buffer of `format` reads the
/// pixels back in: the client's byte order (ARGB is B, G, R, A in memory).
/// `None` for one Pila doesn't copy into.
fn shm_read_order(format: wl_shm::Format) -> Option<Fourcc> {
    match format {
        wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888 => Some(Fourcc::Argb8888),
        wl_shm::Format::Abgr8888 | wl_shm::Format::Xbgr8888 => Some(Fourcc::Abgr8888),
        _ => None,
    }
}

/// The dma-buf formats offered: what clients (PipeWire consumers) expect.
pub(crate) const DMABUF_FORMATS: [Fourcc; 2] = [Fourcc::Argb8888, Fourcc::Xrgb8888];

/// Where and how clients may allocate dma-bufs for captures: the renderer's
/// DRM device and the modifiers it can render to, per format. Set by the
/// backend (`Pila::capture.dmabuf`); without it only shm is offered.
pub struct DmabufTarget {
    device: u64,
    formats: Vec<(Fourcc, Vec<u64>)>,
}

impl DmabufTarget {
    /// The renderer's DRM device.
    pub(crate) fn device(&self) -> u64 {
        self.device
    }

    /// The modifiers of `code` the renderer can draw into.
    pub(crate) fn modifiers(&self, code: Fourcc) -> Vec<u64> {
        self.formats
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, modifiers)| modifiers.clone())
            .unwrap_or_default()
    }

    /// The dma-buf formats `renderer` can draw into on `device`: `None`
    /// if there's none (only shm is offered then).
    pub fn new(device: u64, renderer: &GlesRenderer) -> Option<Self> {
        let render_formats = renderer.egl_context().dmabuf_render_formats();
        let formats = DMABUF_FORMATS
            .iter()
            .map(|&code| {
                let modifiers = render_formats
                    .iter()
                    .filter(|f| f.code == code)
                    .map(|f| u64::from(f.modifier))
                    .collect::<Vec<_>>();
                (code, modifiers)
            })
            .filter(|(_, modifiers)| !modifiers.is_empty())
            .collect::<Vec<_>>();
        (!formats.is_empty()).then_some(Self { device, formats })
    }
}

/// The size in pixels a region of `size` (logical) is captured at, at
/// `scale`: its sides rounded down to even numbers (at least 2), as video
/// encoders such as x264 need them, and recorders (Kooha) pass a stream on
/// to them as it comes. Down keeps it inside what was picked.
pub(crate) fn region_pixels(size: Size<i32, Logical>, scale: Scale<f64>) -> Size<i32, Physical> {
    let size = size.to_f64().to_physical(scale).to_i32_round::<i32>();
    let even = |side: i32| (side & !1).max(2);
    Size::from((even(size.w), even(size.h)))
}

/// What of an output a `Target` shows (`Pila::target_area`).
pub(crate) struct TargetArea {
    pub output: Output,
    /// What's shown, global.
    pub area: Rectangle<i32, Logical>,
    /// The output's geometry.
    pub geo: Rectangle<i32, Logical>,
}

/// Behind a captured window's (possibly translucent) surfaces.
pub(crate) const TRANSPARENT: [f32; 4] = [0.0, 0.0, 0.0, 0.0];

/// What an `ext_image_capture_source_v1` captures.
#[derive(Debug, Clone)]
pub enum Target {
    Output(WeakOutput),
    /// A part of an output: a rectangle of it, from its top-left (logical),
    /// that the user picked to share or take (`share_picker.rs`). Clipped to
    /// the output as it is: one that shrank shows what's left of it.
    Region(WeakOutput, Rectangle<i32, Logical>),
    /// A window, by its foreign-toplevel identifier (`foreign_toplevel.rs`).
    Toplevel(String),
    /// The output or window was already gone when the source was created.
    Gone,
}

/// Screen capture state (`Pila::capture`).
#[derive(Default)]
pub struct Captures {
    /// ext-image-copy-capture sessions.
    pub sessions: Vec<Session>,
    /// Where captures may use dma-bufs (set by the backend).
    pub dmabuf: Option<DmabufTarget>,
    /// wlr-screencopy frames waiting to be copied, the damage trackers of
    /// `copy_with_damage` and the presentation time of each manager's last
    /// frame of an output's region, the next waiting for a later refresh
    /// (`screencopy.rs`).
    pub screencopies: Vec<ZwlrScreencopyFrameV1>,
    pub screencopy_trackers: HashMap<crate::screencopy::TrackerKey, CaptureTracker>,
    pub screencopy_presented: HashMap<crate::screencopy::PresentedKey, Duration>,
    /// A timer is set to try frames held back again (`Pila::retry_captures`).
    retry_armed: bool,
    /// When the frame being processed started to be built (its scene and
    /// elements, then the copy if it changed), for `Pila::record_capture`;
    /// `None` if it went no further than its checks.
    pub building: Option<Instant>,
    /// Offscreen textures shm copies were rendered into, by size, for the
    /// next ones (`MAX_SHM_TEXTURES`): kept while captures go on, dropped
    /// once none does (`trim_textures`), since a 4K one is 33 MB.
    shm_textures: Vec<GlesTexture>,
    /// Where copies into memory that may be new are written
    /// (`Write::OffLoop`).
    pub copy_thread: crate::copy_thread::CopyThread,
}

/// A pending output capture to fill from the frame its output just
/// composited (`Captures::take_composited`), then hand to
/// `Pila::finish_composited`.
pub(crate) struct Composited {
    pub buffer: WlBuffer,
    pub size: Size<i32, Physical>,
    pub scale: Scale<f64>,
    resource: ExtImageCopyCaptureSessionV1,
    frame: ExtImageCopyCaptureFrameV1,
    damage: Vec<Rectangle<i32, Physical>>,
}

/// The longest side, in pixels, of a window's capture (16384: the largest
/// texture GPUs commonly draw): a larger window is captured scaled down
/// (`Pila::capture_geometry`). A frame then stays within 1 GiB, and its
/// size within `i32` arithmetic.
pub(crate) const MAX_SIDE: i32 = 16384;

/// The size in pixels of `logical` at `scale`, and that scale, or both
/// scaled down for its longest side to be `MAX_SIDE`, its shape kept: a
/// capture larger than a texture may be.
pub(crate) fn fit_max_side(
    logical: Size<f64, Logical>,
    mut scale: Scale<f64>,
) -> (Size<i32, Physical>, Scale<f64>) {
    let mut size: Size<i32, Physical> = logical.to_physical(scale).to_i32_round();
    let longest = size.w.max(size.h);
    if longest > MAX_SIDE {
        scale = Scale::from(scale.x * f64::from(MAX_SIDE) / f64::from(longest));
        size = logical.to_physical(scale).to_i32_round();
        size.w = size.w.clamp(1, MAX_SIDE);
        size.h = size.h.clamp(1, MAX_SIDE);
    }
    (size, scale)
}

/// How many sizes of offscreen textures `Captures` keeps: an output and a
/// window or two captured at once.
const MAX_SHM_TEXTURES: usize = 4;

impl Captures {
    /// The session of `resource`, if it's still there.
    fn session_mut(&mut self, resource: &ExtImageCopyCaptureSessionV1) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.resource == *resource)
    }

    /// The sessions capturing: allowed, not stopped, their clients' and
    /// targets (`capture_indicator.rs`).
    pub(crate) fn capturing(
        &self,
    ) -> impl Iterator<Item = (Option<smithay::reexports::wayland_server::Client>, &Target)> {
        self.sessions
            .iter()
            .filter(|s| s.status == Status::Allowed && s.resource.is_alive())
            .map(|s| (s.resource.client(), &s.target))
    }

    /// Whether any capture session, pending screencopy or kept offscreen
    /// texture needs attention from `after_frames`.
    pub fn has_work(&self) -> bool {
        !self.sessions.is_empty() || !self.screencopies.is_empty() || !self.shm_textures.is_empty()
    }

    /// Drop the offscreen textures when no capture may want them: no
    /// session, no screencopy waiting, no screencopy client keeping damage,
    /// no portal share `streaming`.
    pub fn trim_textures(&mut self, streaming: bool) {
        if !streaming
            && self.sessions.is_empty()
            && self.screencopies.is_empty()
            && self.screencopy_trackers.is_empty()
        {
            self.shm_textures.clear();
        }
    }

    /// The pending captures of `output` that the frame just composited for
    /// it from `elements` can fill, by a blit instead of drawing the scene
    /// again (`udev/draw.rs`), each with the damage its session's tracker
    /// sees in `elements`. Only those that would get the same picture: of
    /// an output that isn't turned (its scanout buffer is upright), with the
    /// cursor as that frame has it (painted, or not on this output), at the
    /// size and scale advertised. The rest are left to `process_captures`,
    /// and so are those without a change, once checked here.
    pub(crate) fn take_composited(
        &mut self,
        output: &Output,
        elements: &[PilaRenderElement],
        clear: [f32; 4],
        pointer_here: bool,
    ) -> Vec<Composited> {
        if output.current_transform() != Transform::Normal {
            return Vec::new();
        }
        let Some(mode) = output.current_mode() else {
            return Vec::new();
        };
        let geometry = (mode.size, output_scale(output));
        let mut jobs = Vec::new();
        for session in &mut self.sessions {
            let ours = matches!(&session.target, Target::Output(o) if o.upgrade().as_ref() == Some(output));
            if !ours
                || session.status != Status::Allowed
                || !session.pending()
                || session.geometry != Some(geometry)
                || (pointer_here && !session.paint_cursors)
            {
                continue;
            }
            let Some(frame) = session.frame_resource() else {
                continue;
            };
            let buffer = frame
                .data::<FrameData>()
                .and_then(|data| data.state.locked().buffer.clone());
            let Some(buffer) = buffer else {
                continue;
            };
            let (size, scale) = geometry;
            let damage = session.take_damage(size, scale, elements, clear);
            session.composited = true;
            let Some(damage) = damage else {
                continue;
            };
            jobs.push(Composited {
                buffer,
                size,
                scale,
                resource: session.resource.clone(),
                frame,
                damage,
            });
        }
        jobs
    }

    /// Offscreen textures kept, for tests (`Pila::state_json`).
    pub fn texture_count(&self) -> usize {
        self.shm_textures.len()
    }
}

/// A capture session (`Captures::sessions`).
/// A window's elements for a capture of it alone: the buffer's origin at
/// the top-left of its geometry. Black if a rule blocks it out of captures
/// (`block_out.rs`).
pub(crate) fn window_elements(
    renderer: &mut GlesRenderer,
    window: &Window,
    scale: Scale<f64>,
) -> Vec<PilaRenderElement> {
    if crate::block_out::window_blocked(window) {
        return vec![crate::block_out::alone_element(renderer, window, scale)];
    }
    let loc: Point<i32, Physical> =
        (Point::default() - window.geometry().loc).to_physical_precise_round(scale);
    AsRenderElements::<GlesRenderer>::render_elements(window, renderer, loc, scale, 1.0)
}

/// What a capture is cleared to: transparent around a window, the
/// desktop's background under outputs.
pub(crate) fn clear_for(window: Option<&Window>, scene: &render::Scene) -> [f32; 4] {
    match window {
        Some(_) => TRANSPARENT,
        None => render::clear_color(scene),
    }
}

/// An output's whole size in pixels, in its orientation (a monitor turned
/// a quarter is captured upright, taller than wide).
pub(crate) fn output_pixels(output: &Output) -> Option<Size<i32, Physical>> {
    Some(
        output
            .current_transform()
            .transform_size(output.current_mode()?.size),
    )
}

/// The damage tracker for a capture stream: Smithay's `OutputDamageTracker`
/// tracks only elements, so this also remembers the last clear color and
/// reports full damage when it changes (e.g. background color reload or
/// locking an empty output).
pub struct CaptureTracker {
    tracker: OutputDamageTracker,
    size: Size<i32, Physical>,
    last_clear: Option<[f32; 4]>,
}

impl CaptureTracker {
    pub(crate) fn new(size: Size<i32, Physical>, scale: Scale<f64>) -> Self {
        Self {
            tracker: OutputDamageTracker::new(size, scale, Transform::Normal),
            size,
            last_clear: None,
        }
    }

    pub(crate) fn damage(
        &mut self,
        elements: &[PilaRenderElement],
        clear: [f32; 4],
        what: &str,
    ) -> Damage {
        let clear_changed = self.last_clear != Some(clear);
        let result = damage_of(&mut self.tracker, elements, what);
        if matches!(result, Damage::Unknown) {
            return Damage::Unknown;
        }
        self.last_clear = Some(clear);
        if clear_changed {
            Damage::Rects(vec![Rectangle::from_size(self.size)])
        } else {
            result
        }
    }
}

/// What changed in a capture since its tracker's last frame (`damage_of`).
pub(crate) enum Damage {
    Unchanged,
    Rects(Vec<Rectangle<i32, Physical>>),
    /// The tracker failed: all of it may have.
    Unknown,
}

/// `elements` compared with what `tracker` saw last; `what` names the
/// capture in the log.
pub(crate) fn damage_of(
    tracker: &mut OutputDamageTracker,
    elements: &[PilaRenderElement],
    what: &str,
) -> Damage {
    match tracker.damage_output(1, elements) {
        Ok((Some(rects), _)) if !rects.is_empty() => Damage::Rects(rects.clone()),
        Ok(_) => Damage::Unchanged,
        Err(err) => {
            warn!(?err, what, "damage tracking failed");
            Damage::Unknown
        }
    }
}

pub struct Session {
    resource: ExtImageCopyCaptureSessionV1,
    target: Target,
    paint_cursors: bool,
    /// The size and scale last advertised to the client.
    geometry: Option<(Size<i32, Physical>, Scale<f64>)>,
    /// Damage since the last copied frame; `None` before the first (or
    /// after `start_over`): a new tracker's first damage is the whole frame.
    tracker: Option<CaptureTracker>,
    /// The session's frame object, if the client has one.
    frame: Option<SessionFrame>,
    status: Status,
    /// The frame its output just composited filled or checked its pending
    /// frame in this event-loop iteration (`Captures::take_composited`):
    /// `process_captures` leaves it.
    composited: bool,
    /// The presentation time of the last frame sent: the next waits for a
    /// later refresh (`process_capture`).
    last_presented: Option<Duration>,
}

/// Where a capture session is: waiting for its permission
/// (`permissions.rs`), allowed to send buffer constraints and capture
/// frames, or stopped for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Waiting,
    Allowed,
    Stopped,
}

/// A session's frame object, and whether it asked to be captured and
/// hasn't been yet.
struct SessionFrame {
    resource: ExtImageCopyCaptureFrameV1,
    pending: bool,
}

/// A frame's buffer and whether `capture` was sent.
#[derive(Default)]
pub struct FrameState {
    buffer: Option<WlBuffer>,
    captured: bool,
}

/// User data of a frame: its session and state.
pub struct FrameData {
    session: ExtImageCopyCaptureSessionV1,
    state: Mutex<FrameState>,
}

/// Create the globals. Called once from `Pila::new`.
pub fn init_globals(dh: &DisplayHandle) {
    dh.create_global::<Pila, ExtOutputImageCaptureSourceManagerV1, ()>(1, ());
    dh.create_global::<Pila, ExtForeignToplevelImageCaptureSourceManagerV1, ()>(1, ());
    dh.create_global::<Pila, ExtImageCopyCaptureManagerV1, ()>(1, ());
}

impl Session {
    fn new(resource: ExtImageCopyCaptureSessionV1, target: Target, paint_cursors: bool) -> Self {
        Self {
            resource,
            target,
            paint_cursors,
            geometry: None,
            tracker: None,
            frame: None,
            status: Status::Waiting,
            composited: false,
            last_presented: None,
        }
    }

    pub(crate) fn is_authorized(&self) -> bool {
        self.status == Status::Allowed
    }

    pub(crate) fn resource(&self) -> ExtImageCopyCaptureSessionV1 {
        self.resource.clone()
    }

    pub(crate) fn resource_id(&self) -> ObjectId {
        self.resource.id()
    }

    fn stop(&mut self) {
        if self.status == Status::Stopped {
            return;
        }
        self.status = Status::Stopped;
        self.resource.stopped();
        if self.pending() {
            self.fail(FailureReason::Stopped);
        }
    }

    /// A copy failed, or was given up on, after the damage tracker saw its
    /// changes: the next frame is copied at once and whole, as a session's
    /// first is, or a still source would never send it.
    fn start_over(&mut self) {
        self.tracker = None;
    }

    /// What changed in `elements` since the frame copied last, `None` if
    /// nothing did; all of it, with a new tracker, when that's unknown. A
    /// new tracker's first damage is all of it.
    fn take_damage(
        &mut self,
        size: Size<i32, Physical>,
        scale: Scale<f64>,
        elements: &[PilaRenderElement],
        clear: [f32; 4],
    ) -> Option<Vec<Rectangle<i32, Physical>>> {
        let tracker = self
            .tracker
            .get_or_insert_with(|| CaptureTracker::new(size, scale));
        match tracker.damage(elements, clear, "capture") {
            Damage::Unchanged => None,
            Damage::Rects(rects) => Some(rects),
            Damage::Unknown => {
                self.start_over();
                Some(vec![Rectangle::from_size(size)])
            }
        }
    }

    fn fail(&mut self, reason: FailureReason) {
        if let Some(frame) = &mut self.frame {
            frame.pending = false;
            frame.resource.failed(reason);
        }
    }

    /// Its frame asked to be captured and hasn't been yet.
    fn pending(&self) -> bool {
        self.frame.as_ref().is_some_and(|frame| frame.pending)
    }

    /// Its frame was captured (or failed): no longer pending.
    fn done(&mut self) {
        if let Some(frame) = &mut self.frame {
            frame.pending = false;
        }
    }

    fn frame_resource(&self) -> Option<ExtImageCopyCaptureFrameV1> {
        self.frame.as_ref().map(|frame| frame.resource.clone())
    }

    /// Advertise the buffer constraints for `geometry`.
    fn send_constraints(
        &mut self,
        geometry: (Size<i32, Physical>, Scale<f64>),
        dmabuf: Option<&DmabufTarget>,
    ) {
        let size = geometry.0;
        self.resource.buffer_size(size.w as u32, size.h as u32);
        for format in SHM_FORMATS {
            self.resource.shm_format(format);
        }
        if let Some(dmabuf) = dmabuf {
            self.resource
                .dmabuf_device(dmabuf.device.to_ne_bytes().to_vec());
            for (code, modifiers) in &dmabuf.formats {
                let modifiers = modifiers.iter().flat_map(|m| m.to_ne_bytes()).collect();
                self.resource.dmabuf_format(*code as u32, modifiers);
            }
        }
        self.resource.done();
        self.geometry = Some(geometry);
        self.tracker = None;
    }
}

/// What a capture shows, for where the pointer shows in it
/// (`Pila::pointer_shown`).
pub(crate) enum Shown<'a> {
    /// An output's screen, or a region of it (global).
    Area(Rectangle<i32, Logical>),
    Window(&'a Window),
}

/// What a capture draws this frame: part of the screen (an output's, named
/// `name` at `geo`, or a region of it: `area`, global), or a window.
pub(crate) enum View {
    Screen {
        name: String,
        geo: Rectangle<i32, Logical>,
        area: Rectangle<i32, Logical>,
    },
    Window(Window),
}

impl View {
    /// What the pointer must be over to show (`Pila::pointer_shown`).
    pub(crate) fn shown(&self) -> Shown<'_> {
        match self {
            View::Screen { area, .. } => Shown::Area(*area),
            View::Window(window) => Shown::Window(window),
        }
    }

    pub(crate) fn window(&self) -> Option<&Window> {
        match self {
            View::Window(window) => Some(window),
            View::Screen { .. } => None,
        }
    }
}

impl Pila {
    /// Whether the pointer shows in a capture of `shown`, at `pointer`
    /// (global): where it's in the area, or over the window while the window
    /// is on the screen. A window minimized or on another workspace is
    /// still captured, with no pointer over it.
    pub(crate) fn pointer_shown(&self, shown: Shown<'_>, pointer: Point<f64, Logical>) -> bool {
        let rect = match shown {
            Shown::Area(area) => Some(area),
            Shown::Window(window) => self.space.element_geometry(window),
        };
        rect.is_some_and(|rect| rect.to_f64().contains(pointer))
    }

    /// The size (physical pixels) and scale `target` is captured at, or
    /// `None` if it's gone. `last`: the geometry advertised before, if any.
    pub(crate) fn capture_geometry(
        &self,
        target: &Target,
        last: Option<(Size<i32, Physical>, Scale<f64>)>,
    ) -> Option<(Size<i32, Physical>, Scale<f64>)> {
        match target {
            Target::Output(output) => {
                let output = output.upgrade()?;
                // Not mapped any more: unplugged.
                self.space.output_geometry(&output)?;
                Some((output_pixels(&output)?, output_scale(&output)))
            }
            Target::Region(..) => {
                let TargetArea { output, area, .. } = self.target_area(target)?;
                let scale = output_scale(&output);
                Some((region_pixels(area.size, scale), scale))
            }
            Target::Toplevel(identifier) => {
                let window = self.window_for_identifier(identifier)?;
                let scale = self.window_capture_scale(&window, last.map(|(_, scale)| scale));
                // A window may be larger than a texture can be.
                Some(fit_max_side(window.geometry().size.to_f64(), scale))
            }
            Target::Gone => None,
        }
    }

    /// What of an output `target` shows, global: an output's whole
    /// geometry, a region's rectangle on it (clipped to the output as it is
    /// now), with the output and its geometry; `None` for a window, or if
    /// it's gone (unplugged, or nothing of the region left on it).
    pub(crate) fn target_area(&self, target: &Target) -> Option<TargetArea> {
        let (output, region) = match target {
            Target::Output(output) => (output.upgrade()?, None),
            Target::Region(output, region) => (output.upgrade()?, Some(*region)),
            Target::Toplevel(_) | Target::Gone => return None,
        };
        let geo = self.space.output_geometry(&output)?;
        let area = match region {
            None => geo,
            Some(region) => {
                let area = Rectangle::new(geo.loc + region.loc, region.size).intersection(geo)?;
                if area.is_empty() {
                    return None;
                }
                area
            }
        };
        Some(TargetArea { output, area, geo })
    }

    /// The scale a window is captured at: its output's (`window_output`, the
    /// one it's drawn for, so a window across two outputs doesn't flip
    /// between them), else, off every output (minimized, on another
    /// workspace), the scale its client was last told and still draws at,
    /// else the one captured at before. A share keeps its size when the
    /// window leaves the screen, instead of renegotiating its buffers.
    fn window_capture_scale(&self, window: &Window, last: Option<Scale<f64>>) -> Scale<f64> {
        if let Some(output) = self.window_output(window) {
            return output_scale(&output);
        }
        let told = window.wl_surface().and_then(|surface| {
            with_states(&surface, |states| {
                with_fractional_scale(states, |fractional| fractional.preferred_scale())
            })
        });
        told.map(Scale::from)
            .or(last)
            .unwrap_or_else(|| Scale::from(1.0))
    }

    /// Permission granted for `resource`: advertise buffer constraints (or
    /// stop if its target went away meanwhile).
    pub(crate) fn authorize_capture_session(&mut self, resource: &ExtImageCopyCaptureSessionV1) {
        let Some(index) = self
            .capture
            .sessions
            .iter()
            .position(|s| s.resource == *resource)
        else {
            return;
        };
        if self.capture.sessions[index].status != Status::Waiting {
            return;
        }
        let target = self.capture.sessions[index].target.clone();
        let geometry = self.capture_geometry(&target, None);
        let dmabuf = self.capture.dmabuf.as_ref();
        let session = &mut self.capture.sessions[index];
        session.status = Status::Allowed;
        self.capture_indicator.dirty = true;
        match geometry {
            Some(geometry) => session.send_constraints(geometry, dmabuf),
            None => session.stop(),
        }
    }

    /// Permission denied or revoked for `resource`: stop the session.
    pub(crate) fn deny_capture_session(&mut self, resource: &ExtImageCopyCaptureSessionV1) {
        if let Some(session) = self.capture.session_mut(resource) {
            session.stop();
        }
    }

    /// Copy every pending frame whose source changed (or that is a
    /// session's first), from `after_frames`: after a frame drawn, or with
    /// `capture_due`. `input` is the scene of this pass, built by the first
    /// capture that needs it (`after_frames` shares it with the screencopies).
    #[profiling::function]
    pub fn process_captures(&mut self, input: &mut Option<crate::render::FrameInput>) {
        if !self.capture.sessions.iter().any(Session::pending) {
            return;
        }
        let mut sessions = std::mem::take(&mut self.capture.sessions);
        for session in sessions.iter_mut() {
            if std::mem::take(&mut session.composited) || !session.pending() {
                continue;
            }
            self.process_capture(session, input);
            if let Some(started) = self.capture.building.take() {
                self.record_capture(started.elapsed());
            }
        }
        // Sessions created meanwhile (none expected) are kept too.
        sessions.append(&mut self.capture.sessions);
        self.capture.sessions = sessions;
    }

    fn process_capture(
        &mut self,
        session: &mut Session,
        input: &mut Option<crate::render::FrameInput>,
    ) {
        if session.status != Status::Allowed {
            return;
        }
        let Some(geometry) = self.capture_geometry(&session.target, session.geometry) else {
            session.stop();
            return;
        };
        if session.geometry != Some(geometry) {
            session.send_constraints(geometry, self.capture.dmabuf.as_ref());
            session.fail(FailureReason::BufferConstraints);
            return;
        }
        let (size, scale) = geometry;
        if size.w <= 0 || size.h <= 0 {
            // A window that hasn't got a size yet: wait for one.
            return;
        }
        // Window contents stay private while the screen is locked.
        if self.is_locked() && matches!(session.target, Target::Toplevel(_)) {
            return;
        }
        let Some(frame) = session.frame_resource() else {
            return;
        };
        let Some(frame_data) = frame.data::<FrameData>() else {
            return;
        };
        let Some(buffer) = frame_data.state.locked().buffer.clone() else {
            return;
        };

        // Everything taken from `self` before borrowing the renderer.
        self.capture.building = Some(Instant::now());
        let input = &*input.get_or_insert_with(|| self.capture_input());
        let scene = &input.scene;
        // What's captured; it was there for `capture_geometry`, this pass.
        let view = match &session.target {
            Target::Output(_) | Target::Region(..) => {
                let Some(TargetArea { output, area, geo }) = self.target_area(&session.target)
                else {
                    return;
                };
                View::Screen {
                    name: output.name(),
                    geo,
                    area,
                }
            }
            Target::Toplevel(identifier) => {
                let Some(window) = self.window_for_identifier(identifier) else {
                    return;
                };
                View::Window(window)
            }
            Target::Gone => return,
        };
        let origin = match &view {
            View::Screen { area, .. } => area.loc,
            View::Window(window) => self.space.element_location(window).unwrap_or_default(),
        };
        // Where the frame's content shows, for its presentation time.
        let shown_on = self.target_output(&session.target);
        let Some(shown) = self.next_presentation(shown_on.as_ref(), session.last_presented) else {
            return;
        };
        let clear = clear_for(view.window(), scene);
        let with_pointer = session.paint_cursors && self.pointer_shown(view.shown(), input.pointer);
        let Pila {
            backend,
            blur,
            capture,
            cursor_theme,
            ..
        } = self;
        let Some(backend) = backend.as_mut() else {
            return;
        };
        let Some(mut renderer) = backend.renderer() else {
            return;
        };
        let renderer = &mut *renderer;

        let canvas = Canvas { origin, scale };
        let mut elements: Vec<PilaRenderElement> = Vec::new();
        if with_pointer {
            elements = render::pointer_elements(renderer, input, cursor_theme, canvas);
        }
        match &view {
            View::Window(window) => elements.extend(window_elements(renderer, window, scale)),
            // Blurred backdrops are part of the screen; they're prepared
            // for this output as the backends do.
            View::Screen { name, geo, .. } => elements.extend(render::output_elements(
                renderer, blur, scene, name, *geo, canvas,
            )),
        }

        // Changes since the last copied frame; later frames wait for one.
        let Some(damage) = session.take_damage(size, scale, &elements, clear) else {
            return;
        };

        let source = Source::Elements {
            elements: &elements,
            clear,
            transform: Transform::Normal,
        };
        let copied = match copy_frame(renderer, &buffer, capture, size, scale, source) {
            Ok(copied) => copied,
            Err(err) => {
                session.start_over();
                session.fail(copy_failure(err));
                return;
            }
        };
        session.done();
        let resource = session.resource.clone();
        session.last_presented = Some(shown);
        self.send_copied(resource, frame, damage, copied, shown);
    }

    /// Send a copied frame's events once the copy is complete: its damage,
    /// presentation time and `ready`; or, if the copy failed on the GPU,
    /// `failed`, starting its session over.
    fn send_copied(
        &mut self,
        resource: ExtImageCopyCaptureSessionV1,
        frame: ExtImageCopyCaptureFrameV1,
        damage: Vec<Rectangle<i32, Physical>>,
        copied: Copied,
        shown: Duration,
    ) {
        let (hi, lo, nanos) = split_timestamp(shown);
        let wanted = frame.clone();
        self.when_copied(
            copied,
            move || wanted.is_alive(),
            move |state, result| {
                if let Err(err) = result {
                    if let Some(session) = state.capture.session_mut(&resource) {
                        session.start_over();
                        // Its next frame may wait already.
                        state.capture_due = true;
                    }
                    frame.failed(copy_failure(err));
                    return;
                }
                frame.transform(wl_output::Transform::Normal);
                for rect in damage {
                    frame.damage(rect.loc.x, rect.loc.y, rect.size.w, rect.size.h);
                }
                frame.presentation_time(hi, lo, nanos);
                frame.ready();
            },
        );
    }

    /// A capture `take_composited` gave for `output` was copied (or not).
    pub(crate) fn finish_composited(
        &mut self,
        job: Composited,
        copied: Result<Copied, CopyError>,
        output: &Output,
    ) {
        let presented: Duration = self.presented_at(Some(output)).into();
        let Some(session) = self.capture.session_mut(&job.resource) else {
            return;
        };
        session.composited = false;
        let copied = match copied {
            Ok(copied) => copied,
            Err(err) => {
                session.start_over();
                session.fail(copy_failure(err));
                return;
            }
        };
        // Already presented at that refresh (a copy from the scene this
        // period): not sent, and drawn whole at the next, since its damage
        // was taken.
        if session.last_presented.is_some_and(|last| presented <= last) {
            session.start_over();
            self.request_redraw_as(output, crate::redraw::Content::Maybe);
            return;
        }
        session.done();
        session.last_presented = Some(presented);
        self.send_copied(job.resource, job.frame, job.damage, copied, presented);
    }

    /// When a frame copied now shows on `output`: copies follow the frame
    /// just queued there (`after_frames`), which shows at the next refresh
    /// (`Backend::next_frame_time`: the next vblank on bare metal, one period
    /// on nested). Shown on no output (a window off the screen), or on one
    /// that's off (no refresh comes): now. What captures send as the
    /// frame's presentation time, which recorders use to keep sound and
    /// picture in step.
    pub(crate) fn presented_at(&self, output: Option<&Output>) -> Time<Monotonic> {
        let now = self.clock.now();
        match (output, &self.backend) {
            (Some(output), Some(backend)) if !self.output_off(output) => {
                backend.next_frame_time(output, now)
            }
            _ => now,
        }
    }

    /// When a frame copied now shows on `output` (`presented_at`), unless
    /// that's when the frame sent `last` showed: one frame per refresh, as
    /// one presented at the same time as the last would stop recorders
    /// (#17). Then it waits, before its damage is taken, for the output's
    /// next frame (asked for here); with none to come (no output, or one
    /// that's off), until `last` is past (`retry_captures`).
    pub(crate) fn next_presentation(
        &mut self,
        output: Option<&Output>,
        last: Option<Duration>,
    ) -> Option<Duration> {
        let shown: Duration = self.presented_at(output).into();
        if let Some(last) = last.filter(|last| shown <= *last) {
            match output.filter(|output| !self.output_off(output)) {
                Some(output) => self.request_redraw_as(output, crate::redraw::Content::Maybe),
                None => self.retry_captures(last - shown),
            }
            return None;
        }
        Some(shown)
    }

    /// Try the frames held back again `after` from now (`capture_due`), by
    /// one timer at a time: what they wait for is at most a refresh away.
    /// It wakes the captures alone, not an output.
    fn retry_captures(&mut self, after: Duration) {
        if self.capture.retry_armed {
            return;
        }
        let inserted =
            self.loop_handle
                .insert_source(Timer::from_duration(after), |_, _, state| {
                    state.capture.retry_armed = false;
                    state.capture_due = true;
                    TimeoutAction::Drop
                });
        match inserted {
            Ok(_) => self.capture.retry_armed = true,
            Err(err) => warn!(%err, "capture: can't time the next frame"),
        }
    }

    /// The output `target` shows on: its own, or the window's.
    pub(crate) fn target_output(&self, target: &Target) -> Option<Output> {
        match target {
            Target::Output(output) | Target::Region(output, _) => output.upgrade(),
            Target::Toplevel(identifier) => self
                .window_for_identifier(identifier)
                .and_then(|window| self.window_output(&window)),
            Target::Gone => None,
        }
    }

    /// Frame callbacks for the surfaces of a captured `window` that aren't
    /// shown on any output (covered, minimized, on another workspace), sent
    /// when the next frame is asked for: the screen paces only the ones it
    /// shows (hidden ones get one a second, off-space ones none), and a
    /// client that draws on frame callbacks would stall the share. Shown
    /// surfaces keep the screen's pace. Not frame pacing by pila: the
    /// capture client sets the rate, one window frame per captured frame.
    pub(crate) fn send_capture_frames(&self, window: &Window) {
        let Some(output) = self.space.outputs().next().cloned() else {
            return;
        };
        // Off the space a surface keeps the primary output it last had:
        // nothing draws it to update that. On an output that's off, it's
        // shown nowhere either (`frame::shown_on`).
        let shown = self.space.element_location(window).is_some();
        let time = self.clock.now();
        window.send_frame(&output, time, None, |surface, data| {
            let hidden = !shown || crate::frame::shown_on(surface, data).is_none();
            hidden.then(|| output.clone())
        });
    }

    /// The window with foreign-toplevel `identifier` is gone: stop its
    /// sessions now, whether or not a frame is waiting.
    pub fn stop_window_captures(&mut self, identifier: &str) {
        for session in &mut self.capture.sessions {
            if matches!(&session.target, Target::Toplevel(id) if id == identifier) {
                session.stop();
            }
        }
    }

    /// Stop the sessions of an output that went away.
    pub fn stop_captures_of(&mut self, output: &Output) {
        for session in &mut self.capture.sessions {
            if matches!(&session.target, Target::Output(o) | Target::Region(o, _) if o.upgrade().as_ref() == Some(output))
            {
                session.stop();
            }
        }
    }
}

/// A copy into a client's buffer, done, still on the GPU, or read back and
/// left for the copy thread to write.
pub(crate) enum Copied {
    Done,
    /// `finish` completes it once `fence` (a native fence fd) is signaled.
    InFlight {
        fence: OwnedFd,
        finish: Finish,
    },
    /// Read back; the copy thread writes it (`Write::OffLoop`).
    Writing(Job),
}

/// What completes a copy once the GPU is done with it, on the event loop:
/// all of it, or all but the write the copy thread does (`Write::OffLoop`).
pub(crate) type Finish = Box<dyn FnOnce(&mut GlesRenderer) -> Result<Option<Job>, CopyError>>;

impl Pila {
    /// `when_copied` for a copy that may not have started: `then` gets its
    /// error at once.
    pub(crate) fn when_copied_or(
        &mut self,
        copied: Result<Copied, CopyError>,
        wanted: impl Fn() -> bool + 'static,
        then: impl FnOnce(&mut Pila, Result<(), CopyError>) + 'static,
    ) {
        match copied {
            Ok(copied) => self.when_copied(copied, wanted, then),
            Err(err) => then(self, Err(err)),
        }
    }

    /// Run `then` once `copied` is complete: now, or when the GPU (and the
    /// copy thread, for a write off the event loop) is done with it, without
    /// waiting on the event loop. A copy still on the GPU or the copy thread
    /// never completes within this call, so `then` may look up the sessions
    /// `process_captures` holds meanwhile. If `wanted` says the client gave
    /// up on the frame by then (destroyed it), the rest of the copy (writing
    /// into its shm buffer, which it may have reused) doesn't run, but for a
    /// write already on the copy thread, and `then` gets
    /// `CopyError::Unwanted`: the changes it carried weren't delivered.
    pub(crate) fn when_copied(
        &mut self,
        copied: Copied,
        wanted: impl Fn() -> bool + 'static,
        then: impl FnOnce(&mut Pila, Result<(), CopyError>) + 'static,
    ) {
        let (fence, finish) = match copied {
            Copied::Done => return then(self, Ok(())),
            Copied::Writing(job) => return self.write_then(job, wanted, then),
            Copied::InFlight { fence, finish } => (fence, finish),
        };
        trace!("capture: waiting for the GPU's fence");
        // Taken by whichever runs it: the source, or this if it can't be added.
        let pending = Rc::new(RefCell::new(Some((finish, wanted, then))));
        fn run<W: Fn() -> bool + 'static, T: FnOnce(&mut Pila, Result<(), CopyError>) + 'static>(
            state: &mut Pila,
            pending: &RefCell<Option<(Finish, W, T)>>,
        ) {
            let taken = pending.borrow_mut().take();
            if let Some((finish, wanted, then)) = taken {
                if !wanted() {
                    return then(state, Err(CopyError::Unwanted));
                }
                let started = Instant::now();
                let result = match state.backend.as_mut().and_then(|b| b.renderer()) {
                    Some(mut renderer) => finish(&mut renderer),
                    None => Err(CopyError::Render("no renderer".into())),
                };
                // It holds the event loop: counted apart (`copies`).
                state.record_copy(started.elapsed());
                match result {
                    Ok(Some(job)) => state.write_then(job, wanted, then),
                    Ok(None) => then(state, Ok(())),
                    Err(err) => then(state, Err(err)),
                }
            }
        }
        let in_source = pending.clone();
        let inserted = self.loop_handle.insert_source(
            Generic::new(fence, Interest::READ, Mode::OneShot),
            move |_, _, state| {
                run(state, &in_source);
                Ok(PostAction::Remove)
            },
        );
        if let Err(err) = inserted {
            // `finish` waits for the GPU by itself; after this iteration, as
            // from the source.
            warn!(err = %err.error, "can't wait for a capture's fence");
            self.loop_handle
                .insert_idle(move |state| run(state, &pending));
            self.wake.ping();
        }
    }

    /// Write a copy on the copy thread, then `then` (`when_copied`).
    fn write_then(
        &mut self,
        job: Job,
        wanted: impl Fn() -> bool + 'static,
        then: impl FnOnce(&mut Pila, Result<(), CopyError>) + 'static,
    ) {
        self.write_off_loop(job, move |state, result| {
            let result = if wanted() {
                result
            } else {
                Err(CopyError::Unwanted)
            };
            then(state, result);
        });
    }
}

#[derive(Debug)]
pub(crate) enum CopyError {
    /// The buffer isn't shm, or doesn't match the size or formats.
    Constraints,
    Render(String),
    /// Its client gave up on it meanwhile (`Pila::when_copied`).
    Unwanted,
}

impl std::fmt::Display for CopyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CopyError::Constraints => f.write_str("the buffer doesn't match the size or formats"),
            CopyError::Render(err) => f.write_str(err),
            CopyError::Unwanted => f.write_str("the frame is gone; its copy is dropped"),
        }
    }
}

impl CopyError {
    /// Log a copy into an app's buffer that failed, `what` ("screencopy")
    /// naming it: a buffer that doesn't match is the app's mistake (debug),
    /// a render that failed Pila's (warn), one given up on nobody's.
    pub(crate) fn log(&self, what: &str) {
        match self {
            CopyError::Constraints => debug!("{what}: {self}"),
            CopyError::Unwanted => trace!("{what}: {self}"),
            CopyError::Render(_) => warn!("{what} failed: {self}"),
        }
    }
}

/// A timestamp as protocols send it: seconds (high and low 32 bits) and
/// nanoseconds.
pub(crate) fn split_timestamp(time: Duration) -> (u32, u32, u32) {
    let secs = time.as_secs();
    ((secs >> 32) as u32, secs as u32, time.subsec_nanos())
}

/// Copy `elements` into the client's `buffer`: rendered straight into a
/// dma-buf, or offscreen and read back into shm.
/// A dma-buf must be of a format and modifier `capture.dmabuf` offers; shm
/// copies reuse `capture`'s offscreen textures.
pub(crate) fn copy_frame(
    renderer: &mut GlesRenderer,
    buffer: &WlBuffer,
    capture: &mut Captures,
    size: Size<i32, Physical>,
    scale: Scale<f64>,
    source: Source<'_>,
) -> Result<Copied, CopyError> {
    match buffer_type(buffer) {
        Some(BufferType::Shm) => copy_to_shm(renderer, capture, buffer, size, scale, source),
        Some(BufferType::Dma) => {
            let dmabuf = capture.dmabuf.as_ref();
            render_to_dmabuf(renderer, buffer, dmabuf, size, scale, source)
        }
        _ => Err(CopyError::Constraints),
    }
}

/// How a copy draws its frame into the buffer it fills, all of it, top row
/// first.
pub(crate) enum Source<'a> {
    /// Render these elements over `clear`, as the backends draw an output of
    /// `transform` (`Normal`: upright).
    Elements {
        elements: &'a [PilaRenderElement],
        clear: [f32; 4],
        transform: Transform,
    },
    /// Some other way: the frame a DRM output just composited, blitted
    /// (`udev/draw.rs`). The error is logged.
    Draw(&'a mut dyn FnMut(&mut GlesRenderer, &mut GlesTarget<'_>) -> Result<SyncPoint, String>),
}

/// Draw `source` into `target`, of `size` at `scale`.
fn draw(
    renderer: &mut GlesRenderer,
    target: &mut GlesTarget<'_>,
    size: Size<i32, Physical>,
    scale: Scale<f64>,
    source: Source<'_>,
) -> Result<SyncPoint, CopyError> {
    match source {
        Source::Elements {
            elements,
            clear,
            transform,
        } => {
            let mut tracker = OutputDamageTracker::new(size, scale, transform);
            tracker
                .render_output(renderer, target, 0, elements, clear)
                .map(|result| result.sync)
                .map_err(|e| render_error(&e))
        }
        Source::Draw(draw) => draw(renderer, target).map_err(CopyError::Render),
    }
}

/// Whether `target` offers dma-bufs of format `code` with `modifier`: what
/// the renderer can draw into. linux-dmabuf accepts any format it can
/// texture from, more than that, and a buffer it can't draw into would
/// fail to bind with no hint for the client to allocate another.
fn dmabuf_offered(target: Option<&DmabufTarget>, code: Fourcc, modifier: u64) -> bool {
    target.is_some_and(|target| {
        target
            .formats
            .iter()
            .any(|(c, modifiers)| *c == code && modifiers.contains(&modifier))
    })
}

/// Why a frame failed, for a copy that did, logged.
fn copy_failure(err: CopyError) -> FailureReason {
    err.log("capture");
    match err {
        CopyError::Constraints => FailureReason::BufferConstraints,
        // (A frame that's gone hears nothing.)
        CopyError::Render(_) | CopyError::Unwanted => FailureReason::Unknown,
    }
}

fn render_error(err: &dyn std::fmt::Debug) -> CopyError {
    CopyError::Render(render::error_text(err))
}

/// Draw `source` into `dmabuf`, all of it, top row first: done once the
/// GPU is (`Copied::InFlight`'s fence), else waited for.
pub(crate) fn render_into_dmabuf(
    renderer: &mut GlesRenderer,
    dmabuf: &mut Dmabuf,
    size: Size<i32, Physical>,
    scale: Scale<f64>,
    source: Source<'_>,
) -> Result<Copied, CopyError> {
    let mut target = renderer.bind(dmabuf).map_err(|e| render_error(&e))?;
    let sync = draw(renderer, &mut target, size, scale, source)?;
    if let Some(fence) = sync.export() {
        return Ok(Copied::InFlight {
            fence,
            finish: Box::new(|_| Ok(None)),
        });
    }
    sync.wait().map_err(|e| render_error(&e))?;
    Ok(Copied::Done)
}

/// Draw `source` into the client's dma-buf: no copy through the CPU.
fn render_to_dmabuf(
    renderer: &mut GlesRenderer,
    buffer: &WlBuffer,
    offered: Option<&DmabufTarget>,
    size: Size<i32, Physical>,
    scale: Scale<f64>,
    source: Source<'_>,
) -> Result<Copied, CopyError> {
    let mut dmabuf = get_dmabuf(buffer)
        .map_err(|_| CopyError::Constraints)?
        .clone();
    let buffer_size = dmabuf.size();
    let format = dmabuf.format();
    if (buffer_size.w, buffer_size.h) != (size.w, size.h)
        || !dmabuf_offered(offered, format.code, u64::from(format.modifier))
    {
        return Err(CopyError::Constraints);
    }
    // Drawn like a DRM output's buffer: top row first, so `Normal`. The
    // client reads it as soon as it gets `ready`: once the GPU is done.
    render_into_dmabuf(renderer, &mut dmabuf, size, scale, source)
}

/// Draw `source` offscreen and copy the pixels into the shm `buffer`.
fn copy_to_shm(
    renderer: &mut GlesRenderer,
    capture: &mut Captures,
    buffer: &WlBuffer,
    size: Size<i32, Physical>,
    scale: Scale<f64>,
    source: Source<'_>,
) -> Result<Copied, CopyError> {
    let (w, h) = (size.w, size.h);
    let format = with_buffer_contents(buffer, |_, _, data| {
        (data.width == w && data.height == h && data.stride >= w * 4).then_some(data.format)
    })
    .ok()
    .flatten()
    .ok_or(CopyError::Constraints)?;
    let wanted = shm_read_order(format).ok_or(CopyError::Constraints)?;
    let buffer = buffer.clone();
    capture.read_back(
        renderer,
        size,
        scale,
        source,
        wanted,
        // A client's buffer may be new: its first write faults its pages in.
        // Smithay's shm pools may be written from any thread: the pool is
        // locked while it is (a resize waits), and a SIGBUS caught there.
        Write::OffLoop(Box::new(move |pixels| {
            with_buffer_contents_mut(&buffer, |ptr, len, data| {
                // SAFETY: the pool stays mapped, `len` bytes long, for the
                // duration of this closure; `write_into` checks the range.
                let dst = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
                pixels.write_into(dst, data.offset as usize, data.stride as usize)
            })
            .map_err(|_| CopyError::Constraints)?
        })),
    )
}

/// Where a read-back's pixels are written, and so on which thread.
pub(crate) enum Write {
    /// On the event loop: little, or into memory written before (a portal
    /// share's buffers, mapped once and used again).
    OnLoop(Box<dyn FnOnce(&ReadBack<'_>) -> WriteResult>),
    /// On the copy thread (`copy_thread.rs`): into memory that may be new
    /// (a client's shm buffer, a screenshot's), whose first write faults
    /// its pages in, milliseconds for a screen.
    OffLoop(Box<dyn FnOnce(&ReadBack<'_>) -> WriteResult + Send>),
}

type WriteResult = Result<(), CopyError>;

/// A read-back's pixels, mapped, handed to the copy thread with the mapping
/// that keeps them so.
struct Mapped {
    pixels: *const u8,
    len: usize,
    width: usize,
    height: usize,
    bottom_up: bool,
    swap_rb: bool,
    /// Unmapped once dropped (on the renderer's next cleanup).
    _mapping: GlesMapping,
}

// SAFETY: `pixels` is only read, and stays mapped while `_mapping` lives
// (its drop only queues the unmap for the renderer, on the event loop) and
// the renderer does: it outlives the copy thread (`copy_thread.rs`).
unsafe impl Send for Mapped {}

impl Mapped {
    fn read_back(&self) -> ReadBack<'_> {
        ReadBack {
            // SAFETY: see `Send` above; `len` bytes were mapped.
            pixels: unsafe { std::slice::from_raw_parts(self.pixels, self.len) },
            width: self.width,
            height: self.height,
            bottom_up: self.bottom_up,
            swap_rb: self.swap_rb,
        }
    }
}

/// Pixels read back from an offscreen texture (`Captures::read_back`), in the byte
/// order asked for once written.
pub(crate) struct ReadBack<'a> {
    pixels: &'a [u8],
    width: usize,
    height: usize,
    /// glReadPixels returns rows bottom-up: an offscreen texture drawn with
    /// `Transform::Normal` reads back upside down unless the mapping says
    /// it's already flipped.
    bottom_up: bool,
    /// Read as RGBA where GL couldn't read the order asked for.
    swap_rb: bool,
}

impl ReadBack<'_> {
    /// Write the pixels into `dst`, top row first at `offset`, rows
    /// `stride` bytes apart.
    pub(crate) fn write_into(
        &self,
        dst: &mut [u8],
        offset: usize,
        stride: usize,
    ) -> Result<(), CopyError> {
        let (row, h) = (self.width * 4, self.height);
        if h == 0 {
            return Ok(());
        }
        if stride < row || offset + stride * (h - 1) + row > dst.len() {
            return Err(CopyError::Constraints);
        }
        for y in 0..h {
            let src_y = if self.bottom_up { h - 1 - y } else { y };
            let src = &self.pixels[src_y * row..][..row];
            let start = offset + y * stride;
            let out = &mut dst[start..start + row];
            if self.swap_rb {
                for (o, s) in out
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<4>().0)
                {
                    *o = [s[2], s[1], s[0], s[3]];
                }
            } else {
                out.copy_from_slice(src);
            }
        }
        Ok(())
    }
}

impl Captures {
    /// Make the offscreen texture a `size` read-back draws into, and draw
    /// into it once, ahead of the first one: what that first frame would
    /// otherwise pay for (a portal share's, made when its stream is, before
    /// an app links to it). Kept like the others (`trim_textures`).
    pub(crate) fn prepare_read_back(
        &mut self,
        renderer: &mut GlesRenderer,
        size: Size<i32, Physical>,
    ) {
        if size.w <= 0
            || size.h <= 0
            || self
                .shm_textures
                .iter()
                .any(|t| t.size() == (size.w, size.h).into())
        {
            return;
        }
        let texture = Offscreen::<GlesTexture>::create_buffer(
            renderer,
            Fourcc::Abgr8888,
            (size.w, size.h).into(),
        );
        let mut texture = match texture {
            Ok(texture) => texture,
            Err(err) => {
                debug!(?err, "capture: no texture to prepare");
                return;
            }
        };
        let cleared = renderer.bind(&mut texture).map(|mut target| {
            let mut tracker = OutputDamageTracker::new(size, 1.0, Transform::Normal);
            let elements: [PilaRenderElement; 0] = [];
            tracker
                .render_output(renderer, &mut target, 0, &elements, TRANSPARENT)
                .is_ok()
        });
        if !matches!(cleared, Ok(true)) {
            debug!("capture: can't prepare a texture");
            return;
        }
        self.shm_textures.push(texture);
        if self.shm_textures.len() > MAX_SHM_TEXTURES {
            self.shm_textures.remove(0);
        }
    }

    /// Draw `source` offscreen and hand its pixels, in `wanted`'s byte
    /// order (`Argb8888` or `Abgr8888`), to `write`: once the GPU is done,
    /// off the event loop's back where a fence says when
    /// (`Pila::when_copied`), on the thread `write` says. Reuses the
    /// offscreen textures of shm copies.
    pub(crate) fn read_back(
        &mut self,
        renderer: &mut GlesRenderer,
        size: Size<i32, Physical>,
        scale: Scale<f64>,
        source: Source<'_>,
        wanted: Fourcc,
        write: Write,
    ) -> Result<Copied, CopyError> {
        let (w, h) = (size.w, size.h);
        // One of this size from an earlier copy, or a new one.
        let mut texture = match self
            .shm_textures
            .iter()
            .position(|t| t.size() == (w, h).into())
        {
            Some(i) => self.shm_textures.remove(i),
            None => {
                Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, (w, h).into())
                    .map_err(|e| render_error(&e))?
            }
        };
        let mut target = renderer.bind(&mut texture).map_err(|e| render_error(&e))?;
        // The read-back below comes after the drawing in the same context: no
        // need to wait for it.
        let _ = draw(renderer, &mut target, size, scale, source)?;
        let region = Rectangle::from_size((w, h).into());
        // Read back directly in the order wanted where GL can; otherwise read
        // RGBA and swap per pixel.
        let (mapping, swap_rb) = match renderer.copy_framebuffer(&target, region, wanted) {
            Ok(mapping) => (mapping, false),
            Err(_) => (
                renderer
                    .copy_framebuffer(&target, region, Fourcc::Abgr8888)
                    .map_err(|e| render_error(&e))?,
                wanted != Fourcc::Abgr8888,
            ),
        };
        drop(target);
        // The read-back above is ordered before anything drawn into it next.
        self.shm_textures.push(texture);
        if self.shm_textures.len() > MAX_SHM_TEXTURES {
            self.shm_textures.remove(0);
        }
        // Reading the pixels waits for the GPU: with a fence to wait on, that's
        // after it signals, off the event loop's back.
        let display = renderer.egl_context().display().clone();
        let fence = renderer
            .with_context(|gl| {
                let fence = EGLFence::create(&display).ok();
                // SAFETY: a plain flush in the renderer's current context.
                unsafe { gl.Flush() };
                fence
            })
            .ok()
            .flatten()
            .and_then(|fence| fence.export().ok());
        let finish = move |renderer: &mut GlesRenderer| -> Result<Option<Job>, CopyError> {
            let bottom_up = !mapping.flipped();
            let (width, height) = (w as usize, h as usize);
            let (pixels, len) = {
                let pixels = renderer
                    .map_texture(&mapping)
                    .map_err(|e| render_error(&e))?;
                (pixels.as_ptr(), pixels.len())
            };
            if len < width * 4 * height {
                return Err(CopyError::Render("short read-back".into()));
            }
            let mapped = Mapped {
                pixels,
                len,
                width,
                height,
                bottom_up,
                swap_rb,
                _mapping: mapping,
            };
            match write {
                Write::OnLoop(write) => write(&mapped.read_back()).map(|()| None),
                Write::OffLoop(write) => Ok(Some(Box::new(move || write(&mapped.read_back())))),
            }
        };
        match fence {
            Some(fence) => Ok(Copied::InFlight {
                fence,
                finish: Box::new(finish),
            }),
            None => Ok(match finish(renderer)? {
                Some(job) => Copied::Writing(job),
                None => Copied::Done,
            }),
        }
    }
}

// --- Globals ---------------------------------------------------------------

impl GlobalDispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Pila {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ExtOutputImageCaptureSourceManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    crate::clients::privileged_global!();
}

impl GlobalDispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Pila {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ExtForeignToplevelImageCaptureSourceManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    crate::clients::privileged_global!();
}

impl GlobalDispatch<ExtImageCopyCaptureManagerV1, ()> for Pila {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ExtImageCopyCaptureManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    crate::clients::privileged_global!();
}

// --- Sources ---------------------------------------------------------------

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Pila {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ExtOutputImageCaptureSourceManagerV1,
        request: output_source_manager::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            output_source_manager::Request::CreateSource { source, output } => {
                let target = state
                    .live_output(&output)
                    .map(|o| Target::Output(o.downgrade()))
                    .unwrap_or(Target::Gone);
                data_init.init(source, target);
            }
            output_source_manager::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Pila {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ExtForeignToplevelImageCaptureSourceManagerV1,
        request: toplevel_source_manager::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            toplevel_source_manager::Request::CreateSource {
                source,
                toplevel_handle,
            } => {
                let target = ForeignToplevelHandle::from_resource(&toplevel_handle)
                    .map(|h| Target::Toplevel(h.identifier()))
                    .unwrap_or(Target::Gone);
                data_init.init(source, target);
            }
            toplevel_source_manager::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCaptureSourceV1, Target> for Pila {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ExtImageCaptureSourceV1,
        _request: source::Request,
        _: &Target,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        // Only `destroy`; sessions keep their own copy of the target.
    }
}

// --- Sessions --------------------------------------------------------------

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for Pila {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &ExtImageCopyCaptureManagerV1,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            manager::Request::CreateSession {
                session,
                source,
                options,
            } => {
                let options = match options {
                    WEnum::Value(options) => options,
                    WEnum::Unknown(bits) => {
                        resource.post_error(
                            manager::Error::InvalidOption,
                            format!("invalid options {bits:#x}"),
                        );
                        return;
                    }
                };
                let target = source.data::<Target>().cloned().unwrap_or(Target::Gone);
                let resource = data_init.init(session, ());
                let paint_cursors = options.contains(manager::Options::PaintCursors);
                let session = Session::new(resource.clone(), target, paint_cursors);
                debug!(target = ?session.target, paint_cursors = session.paint_cursors, "capture session");
                state.capture.sessions.push(session);
                state.authorize_capture(
                    client,
                    crate::permissions::PendingCapture::Session(resource),
                );
            }
            manager::Request::CreatePointerCursorSession { session, .. } => {
                data_init.init(session, Mutex::new(false));
            }
            manager::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, Mutex<bool>> for Pila {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ExtImageCopyCaptureCursorSessionV1,
        request: cursor_session::Request,
        got_session: &Mutex<bool>,
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            cursor_session::Request::GetCaptureSession { session } => {
                let mut got = got_session.locked();
                if *got {
                    resource.post_error(
                        cursor_session::Error::DuplicateSession,
                        "get_capture_session sent twice",
                    );
                    return;
                }
                *got = true;
                // Cursor capture isn't supported: the session is stopped
                // from the start (clients use `paint_cursors` instead).
                let resource = data_init.init(session, ());
                let mut session = Session::new(resource, Target::Gone, false);
                session.stop();
                state.capture.sessions.push(session);
            }
            cursor_session::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for Pila {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ExtImageCopyCaptureSessionV1,
        request: session::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            session::Request::CreateFrame { frame } => {
                let Some(session) = state.capture.session_mut(resource) else {
                    data_init.init(
                        frame,
                        FrameData {
                            session: resource.clone(),
                            state: Default::default(),
                        },
                    );
                    return;
                };
                if session
                    .frame
                    .as_ref()
                    .is_some_and(|f| f.resource.is_alive())
                {
                    resource.post_error(
                        session::Error::DuplicateFrame,
                        "create_frame before the previous frame was destroyed",
                    );
                    return;
                }
                let frame = data_init.init(
                    frame,
                    FrameData {
                        session: resource.clone(),
                        state: Default::default(),
                    },
                );
                session.frame = Some(SessionFrame {
                    resource: frame,
                    pending: false,
                });
            }
            session::Request::Destroy => {}
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, resource: &ExtImageCopyCaptureSessionV1, _: &()) {
        // The frame it leaves lives on: told, if it waits, that nothing comes.
        if let Some(session) = state.capture.session_mut(resource) {
            if session.pending() {
                session.fail(FailureReason::Stopped);
            }
        }
        state.capture.sessions.retain(|s| s.resource != *resource);
        state.cancel_pending_capture_session(resource);
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, FrameData> for Pila {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ExtImageCopyCaptureFrameV1,
        request: frame::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let mut frame_state = data.state.locked();
        match request {
            frame::Request::AttachBuffer { buffer } => {
                if frame_state.captured {
                    resource.post_error(frame::Error::AlreadyCaptured, "attach after capture");
                    return;
                }
                frame_state.buffer = Some(buffer);
            }
            frame::Request::DamageBuffer {
                x,
                y,
                width,
                height,
            } => {
                if frame_state.captured {
                    resource.post_error(frame::Error::AlreadyCaptured, "damage after capture");
                } else if x < 0 || y < 0 || width <= 0 || height <= 0 {
                    resource.post_error(frame::Error::InvalidBufferDamage, "invalid damage");
                }
                // pila always copies the whole buffer, so the region itself
                // doesn't matter.
            }
            frame::Request::Capture => {
                if frame_state.captured {
                    resource.post_error(frame::Error::AlreadyCaptured, "capture sent twice");
                    return;
                }
                if frame_state.buffer.is_none() {
                    resource.post_error(frame::Error::NoBuffer, "capture without a buffer");
                    return;
                }
                frame_state.captured = true;
                drop(frame_state);
                let Some(session) = state.capture.session_mut(&data.session) else {
                    resource.failed(FailureReason::Stopped);
                    return;
                };
                if session.status == Status::Stopped {
                    resource.failed(FailureReason::Stopped);
                    return;
                }
                match &mut session.frame {
                    Some(frame) if frame.resource == *resource => frame.pending = true,
                    _ => return,
                }
                // Processed in `after_frames` of this very iteration, frame
                // drawn or not: a first frame is copied right away.
                state.capture_due = true;
                if let Target::Toplevel(identifier) = session.target.clone() {
                    if !state.is_locked() {
                        if let Some(window) = state.window_for_identifier(&identifier) {
                            state.send_capture_frames(&window);
                        }
                    }
                }
            }
            frame::Request::Destroy => {}
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        _: ClientId,
        resource: &ExtImageCopyCaptureFrameV1,
        _: &FrameData,
    ) {
        for session in &mut state.capture.sessions {
            if session
                .frame
                .as_ref()
                .is_some_and(|f| f.resource == *resource)
            {
                session.frame = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A format offered and copied into with no order to read it in would
    /// fail every copy.
    #[test]
    fn every_shm_format_offered_has_a_read_order() {
        for format in SHM_FORMATS {
            assert!(shm_read_order(format).is_some(), "{format:?}");
        }
        // One it doesn't copy into has none.
        assert_eq!(shm_read_order(wl_shm::Format::Rgb565), None);
    }

    /// A read-back is written top row first (GL's bottom-up rows turned),
    /// red and blue swapped where GL read the other order, each row at its
    /// stride, the bytes between rows left alone; a buffer too small for it,
    /// or a stride shorter than a row, takes nothing.
    #[test]
    fn a_read_back_is_flipped_swapped_and_kept_inside_its_buffer() {
        // 2×2: the bottom row first, as GL reads.
        let pixels: Vec<u8> = (1..=16).collect();
        let read_back = |bottom_up, swap_rb| ReadBack {
            pixels: &pixels,
            width: 2,
            height: 2,
            bottom_up,
            swap_rb,
        };
        let mut dst = [0u8; 24];
        read_back(true, true).write_into(&mut dst, 0, 12).unwrap();
        assert_eq!(
            dst,
            [11, 10, 9, 12, 15, 14, 13, 16, 0, 0, 0, 0, 3, 2, 1, 4, 7, 6, 5, 8, 0, 0, 0, 0]
        );
        let mut dst = [0u8; 20];
        read_back(false, false).write_into(&mut dst, 4, 8).unwrap();
        assert_eq!(dst[..4], [0; 4]);
        assert_eq!(dst[4..], pixels[..]);

        let mut dst = [0u8; 24];
        assert!(matches!(
            read_back(false, false).write_into(&mut dst, 0, 4),
            Err(CopyError::Constraints)
        ));
        assert!(matches!(
            read_back(false, false).write_into(&mut dst, 8, 12),
            Err(CopyError::Constraints)
        ));
        assert_eq!(dst, [0; 24]);
        let empty = ReadBack {
            pixels: &[],
            width: 2,
            height: 0,
            bottom_up: true,
            swap_rb: false,
        };
        empty.write_into(&mut [], 0, 0).unwrap();
    }

    #[test]
    fn a_dmabuf_must_be_of_a_format_and_modifier_offered() {
        let target = DmabufTarget {
            device: 0,
            formats: vec![(Fourcc::Argb8888, vec![0, 42])],
        };
        assert!(dmabuf_offered(Some(&target), Fourcc::Argb8888, 0));
        assert!(dmabuf_offered(Some(&target), Fourcc::Argb8888, 42));
        // A modifier the GPU can only texture from (external-only).
        assert!(!dmabuf_offered(Some(&target), Fourcc::Argb8888, 7));
        assert!(!dmabuf_offered(Some(&target), Fourcc::Xrgb8888, 0));
        // No dma-bufs offered at all.
        assert!(!dmabuf_offered(None, Fourcc::Argb8888, 0));
    }
}
