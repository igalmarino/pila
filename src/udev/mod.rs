//! Bare-metal backend: DRM/KMS outputs, libinput input, libseat session.
//! Run from a TTY (`pila --backend udev`, the default without a host session).
//!
//! Deliberately smaller than anvil's: one GPU renders (the seat's primary;
//! the others only scan out their monitors, `secondary.rs`), no DRM
//! leasing. An output without a position in `[[output]]` goes right of those
//! already there, in the order they're connected.
//!
//! Redraws stay on demand and per output (`redraw.rs`): one idle callback per
//! loop iteration renders every output asked for. An output with a frame in
//! flight renders again at its next vblank (`frame_finish`) instead, so
//! redraws are paced by the display. A session lock is confirmed only after a
//! locked frame has been shown on every output.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Duration,
};

use smithay::wayland::drm_syncobj::{supports_syncobj_eventfd, DrmSyncobjState};

use crate::edid::Monitor;

use smithay::{
    backend::{
        allocator::{
            format::FormatSet,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Format, Fourcc,
        },
        drm::VrrSupport,
        drm::{
            compositor::FrameFlags,
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
            DrmDevice, DrmDeviceFd, DrmEvent, DrmEventMetadata, DrmEventTime, DrmNode, NodeType,
        },
        egl::{EGLContext, EGLDevice, EGLDisplay},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{
            gles::GlesRenderer,
            multigpu::{GpuManager, MultiRenderer},
            ImportDma,
        },
        session::{libseat::LibSeatSession, Event as SessionEvent, Session},
        udev::{UdevBackend, UdevEvent},
    },
    desktop::{layer_map_for_output, utils::OutputPresentationFeedback},
    input::keyboard::LedState,
    output::{Mode as WlMode, Output, PhysicalProperties, Scale as OutputScale},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop, LoopHandle, RegistrationToken,
        },
        drm::{
            control::{
                atomic::AtomicModeReq, connector, crtc, property, AtomicCommitFlags, Device as _,
                Mode as DrmMode, ModeFlags, ModeTypeFlags,
            },
            Device as _,
        },
        input::{self as libinput, Libinput},
        rustix::fs::OFlags,
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback,
        wayland_server::backend::GlobalId,
    },
    utils::{DeviceFd, Logical, Point, Transform},
    wayland::{
        dmabuf::{DmabufFeedback, DmabufFeedbackBuilder},
        presentation::Refresh,
    },
};
use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};
use tracing::{debug, error, info, warn};

mod draw;
mod gamma;
mod gpus;
mod input;
mod outputs;
mod primary;
mod recovery;
mod render_late;
mod secondary;

use self::{draw::*, gamma::*, input::*, outputs::*, recovery::Recovery};
pub use outputs::apply_output_config;
pub use secondary::apply_other_gpus;

use crate::{
    backend::Backend,
    config::{AccelProfile, ClickMethod, InputConfig, OutputConfig, PointerConfig, ScrollMethod},
    frame,
    output_management::{HeadInfo, ModeInfo},
    render::{self, PilaRenderElement},
    Pila,
};

/// 8-bit formats only: widely supported, and what clients expect. Opaque
/// ones first: the primary plane is the bottom one, so the frame's alpha is
/// never used, and Smithay adds a client's buffer shown there as it is
/// (direct scanout) as the opaque variant of its format. A swapchain with
/// alpha would change the plane's format at every switch between the two,
/// which amdgpu answers with a plane reset that waits for every monitor's
/// flip (11 to 14 ms with the event loop held, measured on Renoir).
const COLOR_FORMATS: [Fourcc; 4] = [
    Fourcc::Xrgb8888,
    Fourcc::Xbgr8888,
    Fourcc::Argb8888,
    Fourcc::Abgr8888,
];

type PilaDrmOutput = DrmOutput<
    GbmAllocator<DrmDeviceFd>,
    GbmFramebufferExporter<DrmDeviceFd>,
    Option<OutputPresentationFeedback>,
    DrmDeviceFd,
>;
type PilaDrmOutputManager = DrmOutputManager<
    GbmAllocator<DrmDeviceFd>,
    GbmFramebufferExporter<DrmDeviceFd>,
    Option<OutputPresentationFeedback>,
    DrmDeviceFd,
>;

pub use gpus::GpuApi;

/// The primary GPU's renderer, lent by the `GpuManager` that owns it: a
/// `GlesRenderer` through `as_ref`/`as_mut`.
pub type PrimaryRenderer<'a> = MultiRenderer<'a, 'a, GpuApi, GpuApi>;

/// Lend the primary GPU's renderer; `None` if the GPU manager can't (`lend`).
fn primary_renderer<'a>(
    gpus: &'a mut GpuManager<GpuApi>,
    primary: &DrmNode,
) -> Option<PrimaryRenderer<'a>> {
    lend(primary, gpus.single_renderer(primary))
}

thread_local! {
    /// The GPUs, by their render node's device number (`DrmNode::dev_id`),
    /// the GPU manager failed to lend a renderer for, and that was logged
    /// (`lend`).
    static FAILING: std::cell::RefCell<HashSet<u64>> = Default::default();
}

/// The GPU `dev` failed to lend a renderer: whether that's new, to be logged.
/// It is again once one is lent for it (`failure_over`), or it left the GPU
/// manager and came back (`UdevData::release_render_node`).
fn first_failure(dev: u64) -> bool {
    FAILING.with_borrow_mut(|failing| failing.insert(dev))
}

/// The GPU `dev` lent a renderer, or left the GPU manager.
fn failure_over(dev: u64) {
    FAILING.with_borrow_mut(|failing| failing.remove(&dev));
}

/// A renderer the GPU manager lent for `node`, or `None`, its error logged
/// once until one is lent for that GPU again (they're asked for every frame,
/// and one GPU failing while another's are lent mustn't log at each).
fn lend<'a>(
    node: &DrmNode,
    lent: Result<PrimaryRenderer<'a>, smithay::backend::renderer::multigpu::Error<GpuApi, GpuApi>>,
) -> Option<PrimaryRenderer<'a>> {
    match lent {
        Ok(renderer) => {
            failure_over(node.dev_id());
            Some(renderer)
        }
        Err(err) => {
            if first_failure(node.dev_id()) {
                warn!(?err, gpu = %node, "no renderer for a GPU");
            }
            None
        }
    }
}

/// Whether a render node is still rendered with: the primary GPU's, or
/// another display device's (two may share one).
fn render_node_in_use<T: PartialEq>(
    node: T,
    primary: T,
    others: impl IntoIterator<Item = T>,
) -> bool {
    node == primary || others.into_iter().any(|other| other == node)
}

/// Whether a display device is the primary one, the one Pila started on:
/// the only one whose DRM events aren't a source of its own
/// (`GpuDevice::events`). Not by its render node: another device may render
/// with the primary GPU's (`render_node_in_use`).
fn is_primary_device<T>(events: Option<&T>) -> bool {
    events.is_none()
}

/// The display devices besides the primary one, from each device and its
/// DRM events.
fn other_devices<N, T>(devices: impl IntoIterator<Item = (N, Option<T>)>) -> Vec<N> {
    devices
        .into_iter()
        .filter(|(_, events)| !is_primary_device(events.as_ref()))
        .map(|(node, _)| node)
        .collect()
}

/// An output: a CRTC of a GPU's DRM device (two GPUs may number their
/// CRTCs alike).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct OutputId {
    /// The device's primary node: its key in `UdevData::devices`.
    pub node: DrmNode,
    pub crtc: crtc::Handle,
}

/// A GPU's display side: its DRM device and connectors.
pub(super) struct GpuDevice {
    drm: PilaDrmOutputManager,
    scanner: DrmScanner<DesktopCrtcMapper>,
    /// Its render node: its key in `UdevData::gpus`.
    render_node: DrmNode,
    /// Its DRM events (vblanks); a secondary GPU's is removed with it.
    events: Option<RegistrationToken>,
    /// Its `activate` failed when the session came back (DRM master not
    /// granted): every frame of its outputs fails with the device inactive
    /// until a retry activates it (`UdevData::retry_activation`,
    /// `recovery::RetryStep::Activate`).
    needs_activate: bool,
    /// The backoff of those retries, the device's own: it may have no
    /// output to hang them on (nothing plugged in, or what was unplugged
    /// while away), and monitors plugged in later need it active.
    activation: Recovery,
}

/// The renderer an output is set up or drawn with: on the primary GPU its
/// own `GlesRenderer` (`as_mut`), with Pila's elements as they are; on
/// another, a `MultiRenderer` with them wrapped (`secondary::PrimaryGpuElement`).
pub(super) enum OutputRenderer<'a> {
    Primary(PrimaryRenderer<'a>),
    Secondary(PrimaryRenderer<'a>),
}

/// Give the device's outputs back the modifiers (compression) a fallback
/// took away when a mode didn't fit the link's bandwidth, now that an output
/// went off, away or out of use and freed some. Only after such a fallback
/// does it commit anything: an empty frame on each output, drawn over at
/// its next frame.
pub(super) fn restore_modifiers(
    gpus: &mut GpuManager<GpuApi>,
    primary: &DrmNode,
    render_node: &DrmNode,
    drm: &mut PilaDrmOutputManager,
    after: &str,
) {
    let restored = match setup_renderer(gpus, primary, render_node) {
        Some(OutputRenderer::Primary(mut renderer)) => drm
            .lock()
            .try_to_restore_modifiers(
                renderer.as_mut(),
                &DrmOutputRenderElements::<_, PilaRenderElement>::default(),
            )
            .map_err(|err| format!("{err:?}")),
        Some(OutputRenderer::Secondary(mut renderer)) => drm
            .lock()
            .try_to_restore_modifiers(
                &mut renderer,
                &DrmOutputRenderElements::<_, secondary::PrimaryGpuElement>::default(),
            )
            .map_err(|err| format!("{err:?}")),
        None => Ok(()),
    };
    if let Err(err) = restored {
        debug!(?err, after, "couldn't restore modifiers");
    }
}

/// The renderer to set outputs of the GPU `render_node` up with (its own;
/// they're drawn with `draw_renderer`). `None` (logged once) if it can't be
/// lent.
fn setup_renderer<'a>(
    gpus: &'a mut GpuManager<GpuApi>,
    primary: &DrmNode,
    render_node: &DrmNode,
) -> Option<OutputRenderer<'a>> {
    if render_node == primary {
        return primary_renderer(gpus, primary).map(OutputRenderer::Primary);
    }
    lend(render_node, gpus.single_renderer(render_node)).map(OutputRenderer::Secondary)
}

/// The renderer to draw an output of the GPU `render_node` with, whose
/// frames are in `format`: rendering on the primary, copied to that GPU.
fn draw_renderer<'a>(
    gpus: &'a mut GpuManager<GpuApi>,
    primary: &DrmNode,
    render_node: &DrmNode,
    format: Fourcc,
) -> Option<OutputRenderer<'a>> {
    if render_node == primary {
        return primary_renderer(gpus, primary).map(OutputRenderer::Primary);
    }
    lend(render_node, gpus.renderer(primary, render_node, format)).map(OutputRenderer::Secondary)
}

/// Fields drop in declaration order, which matters here: the outputs go
/// before the DRM devices, and the DRM devices (which restore the previous
/// display state when dropped) before the session that grants access to
/// them.
pub struct UdevData {
    outputs: HashMap<OutputId, OutputSurface>,
    /// Outputs asked to come on while the session was away, which then
    /// couldn't (`power_on_waiting`): their power objects were told on,
    /// and hear off (`tell_power_on_failures`).
    power_on_failed: Vec<Output>,
    /// Outputs removed with a commit in flight (`OutputSurface::stale_flip`):
    /// set up again on the same CRTC (`outputs::connector_connected`), the
    /// new one may still read that commit's page flip event.
    stale_flips: HashSet<OutputId>,
    /// By primary node.
    devices: HashMap<DrmNode, GpuDevice>,
    /// Every GPU's renderer; only the primary's for now, which renders
    /// everything (`primary_renderer`).
    gpus: GpuManager<GpuApi>,
    /// The primary GPU's render node: its key in `gpus`.
    primary: DrmNode,
    /// What clients are told about dmabufs: the primary's formats. A surface
    /// an output shows as it is gets the output's instead
    /// (`OutputSurface::scanout_feedback`).
    dmabuf_feedback: DmabufFeedback,
    /// The dmabuf formats the primary's renderer reads.
    dmabuf_formats: FormatSet,
    libinput: Libinput,
    /// Keyboards, for the Caps/Num/Scroll Lock LEDs.
    keyboards: Vec<libinput::Device>,
    /// Touchpads and mice, to re-apply `[input]` when the config changes.
    pointers: Vec<libinput::Device>,
    /// A render pass is already queued for this loop iteration.
    redraw_scheduled: bool,
    /// GPUs whose connectors are to be scanned, after udev change events.
    pending_scans: PendingScans<DrmNode>,
    /// When redraws are asked for (`CrtcState::request`).
    clock: smithay::utils::Clock<smithay::utils::Monotonic>,
    loop_handle: LoopHandle<'static, Pila>,
    /// Last: see the struct docs.
    pub session: LibSeatSession,
}

struct OutputSurface {
    output: Output,
    /// The CRTC's surface: `None` while the output is powered off
    /// (`set_output_power`), which clears the CRTC.
    drm_output: Option<PilaDrmOutput>,
    connector: connector::Handle,
    /// The mode in use, to set the CRTC up again.
    mode: DrmMode,
    /// Its `wl_output` global: `None` while disabled (`enabled`).
    global: Option<GlobalId>,
    /// When the last frame was shown (the kernel's timestamp, on the
    /// presentation clock, if it gives one).
    last_vblank_time: Option<Duration>,
    /// A commit was in flight when the CRTC was last cleared or set up
    /// again: its page flip event may still come, after the new setup's
    /// commit (`draw::flip_predates_commit`). Kept across `CrtcState`
    /// resets, and across the output's removal (`UdevData::stale_flips`);
    /// cleared by the next page flip event.
    stale_flip: bool,
    /// A redraw asked for since the last frame, and the most what was asked
    /// brings (`redraw::Content`): a change of Pila's own waits only past
    /// `SURE_STREAK` redraws in a row that found nothing new, a client's new
    /// picture doesn't unless the last two redraws found nothing new
    /// (`idle_streak`), what may bring nothing does (`draw::idle_wait`).
    redraw: Option<crate::redraw::Content>,
    /// The connector's modes, for `[[output]]` mode changes on reload.
    modes: Vec<DrmMode>,
    /// The gamma ramps a client set (`gamma_control.rs`), re-applied
    /// whenever the CRTC is set up again.
    gamma: Option<Vec<u16>>,
    /// The CRTC's `GAMMA_LUT`, through which a client's ramps go out without
    /// blocking (`gamma.rs`); `None` on a legacy device or driver.
    gamma_lut: Option<property::Handle>,
    /// Powered on while the session was on another VT: it comes on when the
    /// session is back (`set_output_power`).
    power_on_when_active: bool,
    /// Ramps set but not sent yet: they go out once no frame is on its way
    /// (`commit_pending_gamma`).
    gamma_pending: Option<Vec<u16>>,
    /// Adaptive sync as `[[output]]` asks for it, set again whenever the
    /// CRTC is set up again (`outputs::apply_vrr`).
    adaptive_sync: bool,
    /// The frame last queued was a client's buffer as it is, on the primary
    /// plane (`draw::frame_flags`); logged when it changes.
    direct: bool,
    /// The format and modifier of the swapchain's last buffer and of the
    /// client's buffer last shown as it is, logged with `direct`: a change of
    /// either on the primary plane makes some drivers (amdgpu) wait for the
    /// device's other outputs' flips.
    swapchain_format: Option<Format>,
    client_format: Option<Format>,
    /// A client's buffer last refused the primary plane, and why
    /// (`draw::refused_scanout`); logged when it changes.
    refused_scanout: Option<(
        Option<Format>,
        smithay::backend::renderer::element::RenderingReason,
    )>,
    /// What a surface this output shows as it is, or could, is told about
    /// dmabufs: the formats its primary plane takes first (`scanout_feedback`).
    /// Only for an output on the primary GPU, with a CRTC.
    scanout_feedback: Option<DmabufFeedback>,
    /// That timer is set.
    idle_timer: bool,
    /// What its recent frames took to be ready, for rendering late
    /// (`render_late.rs`).
    render_timing: render_late::RenderTiming,
    /// The transform its `panel orientation` asks for, unless
    /// `[[output]] transform` says otherwise (`outputs::panel_orientation`).
    panel_transform: Transform,
    /// What lasts as long as the CRTC's current setup (`CrtcState`).
    crtc_state: CrtcState,
}

/// An output's state that lasts as long as its CRTC's current setup: the
/// frame in flight, the vblanks seen, the waits and holds on its frames, its
/// DRM failures. All of it starts over together whenever the CRTC is cleared
/// or set up again (powered off or on, disabled, enabled, the session back
/// from another VT): `CrtcState::default` (`CrtcState::reset_with` after a
/// device reset), never field by field.
struct CrtcState {
    /// A frame was queued and its vblank hasn't arrived yet.
    frame_pending: bool,
    /// When the commit in flight (`frame_pending`) was made: one whose
    /// vblank never comes (a driver that lost it) freezes the output, said
    /// once in the log (`draw::flip_overdue`).
    pending_since: Option<std::time::Instant>,
    /// The same, by the monotonic clock the kernel stamps vblanks with: a
    /// page flip event stamped before it is an older commit's
    /// (`draw::flip_predates_commit`).
    committed_at: Option<Duration>,
    /// That was said for the commit in flight.
    overdue_logged: bool,
    /// The sequence number of the vblank that showed the last frame.
    last_vblank: Option<u64>,
    /// Pila wanted a new frame at every vblank after `last_vblank` (an
    /// animation was running; `frame_stats.rs`).
    back_to_back: bool,
    /// Progress of the frame that confirms a session lock.
    lock_frame: LockFrame,
    /// The commit on its way (`frame_pending`) is a gamma change, not a frame.
    gamma_in_flight: bool,
    /// Frames that failed at the DRM level (`recovery.rs`): drawing waits
    /// for a retry instead of failing again on every event.
    recovery: Recovery,
    /// Whether the last frame shown was reported to clients with a variable
    /// refresh, logged when it changes (`scripts/check --vrr` reads it);
    /// forgotten while the CRTC is off.
    presented_variable: bool,
    /// The next frame is the first since the CRTC was set up (connected,
    /// enabled, powered on, a new mode, the session back): it allocates the
    /// swapchain and commits the modeset, a cost of setting the output up
    /// that's logged on its own, not counted in the frame budget.
    first_frame: bool,
    /// After a redraw that had nothing new to show, the next that may bring
    /// nothing either waits until then (`draw::idle_until`, `draw::idle_wait`):
    /// a client committing no new picture (no buffer, or one without damage)
    /// in a loop of frame callbacks or fifo barriers, or the
    /// pointer moving with no cursor drawn, redraw at most once per refresh.
    /// A timer then draws what's due.
    idle_until: Option<Duration>,
    /// Redraws in a row that found nothing new, since the last frame queued:
    /// past one a client's new picture waits too, past `SURE_STREAK` even a
    /// change of Pila's own (`draw::idle_wait`).
    idle_streak: u32,
    /// The first such request since the last redraw, then the one of the
    /// frame in flight: how late it shows is measured (`frame_stats.rs`).
    request: Option<Request>,
    queued_request: Option<Request>,
    /// Held to be drawn then, its margin before the next vblank
    /// (`render_late.rs`); a timer draws it. Cleared when drawn.
    render_at: Option<render_late::Hold>,
    /// The frame in flight was held so (`render_at`): if it shows late,
    /// rendering late backs off.
    queued_held: bool,
    /// The last frame shown was torn (`tearing.rs`): not held, a game that
    /// tears wants its frames at once.
    torn: bool,
    /// The client's buffer of a direct scanout frame whose commit failed:
    /// frames are composited until its element shows another
    /// (`draw::scanout_still_failed`), drawn at once rather than after a
    /// wait (`recovery.rs`), since Smithay tries the same buffer again
    /// unless the kernel said EINVAL.
    failed_scanout: Option<draw::FailedScanout>,
    /// Direct scanout frames whose commit failed, logged at the 1st, 2nd,
    /// 4th… so a game whose every buffer fails doesn't flood the log.
    scanout_failures: u32,
}

impl Default for CrtcState {
    fn default() -> Self {
        Self {
            frame_pending: false,
            pending_since: None,
            committed_at: None,
            overdue_logged: false,
            last_vblank: None,
            back_to_back: false,
            lock_frame: LockFrame::None,
            gamma_in_flight: false,
            recovery: Recovery::default(),
            presented_variable: false,
            first_frame: true,
            idle_until: None,
            idle_streak: 0,
            request: None,
            queued_request: None,
            render_at: None,
            queued_held: false,
            torn: false,
            failed_scanout: None,
            scanout_failures: 0,
        }
    }
}

impl CrtcState {
    /// The state of a CRTC whose device was reset (`UdevData::start_over`):
    /// everything starts over, but a frame Smithay still has on its way
    /// (`in_flight`), whose page flip event Pila hasn't read yet (both came
    /// in one loop iteration, the session back within a refresh of leaving),
    /// is still waited for. Taken as gone, the next frame would only be
    /// queued behind it, and that event, then ignored as a stray one, would
    /// never release either (`draw::frame_finish`): the output would freeze.
    /// The event is taken as the frame's own: there's no commit time to
    /// compare its stamp with (`draw::flip_predates_commit`).
    fn reset_with(in_flight: bool, now: std::time::Instant) -> Self {
        Self {
            frame_pending: in_flight,
            pending_since: in_flight.then_some(now),
            ..Self::default()
        }
    }

    /// The CRTC took a new mode: its state starts over, but for a commit
    /// still on its way, whose vblank is still waited for (`reset_with`),
    /// and taken for what it is (a gamma ramp's isn't a frame's).
    fn remodeled(&self, now: std::time::Instant) -> Self {
        Self {
            gamma_in_flight: self.gamma_in_flight,
            ..Self::reset_with(self.frame_pending, now)
        }
    }

    /// A commit (a frame, or a gamma ramp) was queued at `at` (monotonic):
    /// its page flip event is waited for.
    fn committed(&mut self, at: Duration) {
        self.frame_pending = true;
        self.pending_since = Some(std::time::Instant::now());
        self.committed_at = Some(at);
        self.overdue_logged = false;
    }
}

/// A redraw asked for with something new to show (`CrtcState::request`).
#[derive(Clone, Copy, Debug)]
struct Request {
    /// When (monotonic).
    at: Duration,
    /// A frame was on its way then: the vblank after its own is due.
    in_flight: bool,
    /// The last vblank that showed a frame then, the grid of the next ones.
    vblank: Duration,
    /// Held back, by the wait after a redraw with nothing new
    /// (`draw::idle_wait`) or to be drawn late (`draw::hold_late`), and when
    /// it was drawn (for the log of a frame shown late).
    held: bool,
    drawn: Option<Duration>,
    /// With a frame in flight when asked for: the vblank that showed that
    /// frame, set when this one is drawn (it's due one period later).
    after: Option<Duration>,
}

impl OutputSurface {
    /// The CRTC was set up (connected, enabled, powered on): everything
    /// about its frames starts over, and it draws its first.
    fn crtc_set_up(&mut self, drm_output: PilaDrmOutput) {
        self.drm_output = Some(drm_output);
        self.reset_crtc_state();
        self.needs_redraw();
        self.power_changed();
    }

    /// Whether a commit (a frame, a gamma ramp) can be queued now: none is
    /// on its way, the CRTC is set up, the session `active` and no recovery
    /// holds it back.
    fn can_commit(&self, active: bool) -> bool {
        !self.crtc_state.frame_pending
            && self.drm_output.is_some()
            && active
            && !self.crtc_state.recovery.blocks_render()
    }

    /// A redraw is due, of whatever it brings (a redraw asked already keeps
    /// what it brings).
    fn needs_redraw(&mut self) {
        self.redraw.get_or_insert(crate::redraw::Content::Maybe);
    }

    /// The CRTC was cleared (powered off, disabled): no frame is on its way,
    /// and the vblanks of the dark gap aren't missed refreshes.
    fn crtc_cleared(&mut self) {
        self.drm_output = None;
        self.reset_crtc_state();
        self.set_power_on_when_active(false);
    }

    /// Whether the output is powered on, or asked to come on when the
    /// session is back (`UdevData::output_power`).
    fn powered(&self) -> bool {
        self.drm_output.is_some() || self.power_on_when_active
    }

    /// `power_on_when_active`, through which alone it changes.
    fn set_power_on_when_active(&mut self, on: bool) {
        self.power_on_when_active = on;
        self.power_changed();
    }

    /// Its power may have changed (`powered`): the flag frame pacing reads
    /// follows (`output_power::set_off`). Called wherever `drm_output` or
    /// `power_on_when_active` changes, so the two never disagree.
    fn power_changed(&self) {
        crate::output_power::set_off(&self.output, !self.powered());
    }

    /// Everything about the CRTC's frames starts over; a commit still in
    /// flight may yet send its page flip event (`stale_flip`).
    fn reset_crtc_state(&mut self) {
        self.stale_flip |= self.crtc_state.frame_pending;
        self.crtc_state = CrtcState::default();
    }

    /// Not disabled (`[[output]]` or a display tool): a disabled one has no
    /// surface, no global and isn't mapped, but is still listed as a head.
    fn enabled(&self) -> bool {
        self.global.is_some()
    }

    /// Something changed on this output at `now`; `content`: surely shows.
    fn ask_redraw(&mut self, content: crate::redraw::Content, now: Duration) {
        self.redraw = self.redraw.max(Some(content));
        if content == crate::redraw::Content::Maybe {
            return;
        }
        if self.crtc_state.request.is_none() {
            self.crtc_state.request = self.last_vblank_time.map(|vblank| Request {
                at: now,
                in_flight: self.crtc_state.frame_pending,
                vblank,
                held: false,
                drawn: None,
                after: None,
            });
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LockFrame {
    None,
    Queued,
    Shown,
}

impl UdevData {
    /// The primary GPU's render node (`Backend::dmabuf_node`).
    pub fn primary_node(&self) -> DrmNode {
        self.primary
    }

    /// Ask every output for a new frame (see the module docs).
    pub fn queue_redraw(&mut self) {
        let now = self.clock.now().into();
        for surface in self.outputs.values_mut() {
            surface.ask_redraw(crate::redraw::Content::Sure, now);
        }
        self.schedule_render();
    }

    /// Ask `output` for a new frame; `content`: what changed surely shows.
    pub fn queue_redraw_output(&mut self, output: &Output, content: crate::redraw::Content) {
        let now = self.clock.now().into();
        let Some(surface) = self.outputs.values_mut().find(|s| s.output == *output) else {
            return;
        };
        surface.ask_redraw(content, now);
        self.schedule_render();
    }

    /// Render the outputs asked for in this loop iteration's idle callback.
    fn schedule_render(&mut self) {
        if !self.redraw_scheduled {
            self.redraw_scheduled = true;
            self.loop_handle.insert_idle(render_all);
        }
    }

    /// Take DRM master (again). logind grants it to the active session's
    /// fd, but after a switch between two compositors on one seat it has
    /// been seen missing; the kernel lets a process that was master once
    /// take it back without privileges.
    fn take_master(&self) {
        for device in self.devices.values() {
            if let Err(err) = device.drm.device().acquire_master_lock() {
                debug!(?err, "couldn't take DRM master");
            }
        }
    }

    /// A display device is gone, or couldn't be set up: its render node
    /// leaves the GPU manager, unless it's still rendered with
    /// (`render_node_in_use`; call it once the device is out of `devices`).
    fn release_render_node(&mut self, render_node: DrmNode) {
        let others = self.devices.values().map(|device| device.render_node);
        if render_node_in_use(render_node, self.primary, others) {
            return;
        }
        self.gpus.as_mut().remove_node(&render_node);
        failure_over(render_node.dev_id());
    }

    /// `id`'s CRTC after its device was reset (`activate(true)`: the session
    /// back, `activate_again`): no frame is on its way but one Smithay still
    /// has (`CrtcState::reset_with`), the vblanks start over, failures before were for lack of DRM master; and another VT
    /// may have changed its LUTs and color settings (an HDR session's
    /// `Colorspace`, `HDR_OUTPUT_METADATA`: `reset_color_properties`), put
    /// back unless the device is still inactive (`GpuDevice::needs_activate`:
    /// `activate_again` does it then).
    fn start_over(&mut self, id: OutputId) {
        let Some(surface) = self.outputs.get_mut(&id) else {
            return;
        };
        // Smithay's `reset_state` keeps a frame it has on its way.
        let in_flight = surface
            .drm_output
            .as_ref()
            .is_some_and(|o| o.with_pending_frame(|frame| frame.is_some()));
        // A commit Pila waited for that Smithay no longer has may still send
        // its page flip event (`OutputSurface::stale_flip`); one it still has
        // is waited for, and its event is its own.
        surface.stale_flip |= surface.crtc_state.frame_pending && !in_flight;
        surface.crtc_state = CrtcState::reset_with(in_flight, std::time::Instant::now());
        surface.needs_redraw();
        let (connector, name) = (surface.connector, surface.output.name());
        let Some(device) = self.devices.get(&id.node).filter(|d| !d.needs_activate) else {
            return;
        };
        reset_color_properties(&device.drm, connector, id.crtc, &name);
        self.reapply_gamma(id);
    }

    /// Power on the outputs asked to come on while the session was away
    /// (`power_on_when_active`), of the device `only` or of every device;
    /// not those of a device still inactive (`GpuDevice::needs_activate`),
    /// which wait for it.
    fn power_on_waiting(&mut self, only: Option<DrmNode>) {
        let UdevData {
            outputs, devices, ..
        } = self;
        let waiting: Vec<Output> = outputs
            .iter_mut()
            .filter(|(id, _)| only.is_none_or(|node| node == id.node))
            .filter(|(id, _)| !devices.get(&id.node).is_some_and(|d| d.needs_activate))
            .filter_map(|(_, surface)| {
                let waiting = surface.power_on_when_active && surface.enabled();
                // A power-on that fails leaves it off, and said so.
                surface.set_power_on_when_active(false);
                waiting.then(|| surface.output.clone())
            })
            .collect();
        for output in waiting {
            if !self.set_output_power(&output, true) {
                warn!(name = output.name(), "couldn't power the output on");
                self.power_on_failed.push(output);
            }
        }
    }

    /// Activate the device of `node` again, its `activate` having failed
    /// when the session came back (`GpuDevice::needs_activate`): its
    /// outputs start over as at `ActivateSession`, and those powered on
    /// meanwhile come on. Whether it worked.
    fn activate_again(&mut self, node: DrmNode) -> bool {
        let Some(device) = self.devices.get_mut(&node) else {
            return false;
        };
        if let Err(err) = device.drm.lock().activate(true) {
            debug!(?err, gpu = %node, "the DRM device still can't be resumed");
            return false;
        }
        device.needs_activate = false;
        device.activation = Recovery::default();
        info!(gpu = %node, "DRM device resumed on a retry");
        let ids: Vec<OutputId> = self
            .outputs
            .keys()
            .filter(|id| id.node == node)
            .copied()
            .collect();
        for id in ids {
            self.start_over(id);
        }
        self.power_on_waiting(Some(node));
        true
    }

    /// Try activating `node`'s device again later (`activate_again`), with
    /// its own backoff (`GpuDevice::activation`): at `ActivateSession`,
    /// where it failed, and after each retry that failed too. Its outputs'
    /// frames wait meanwhile. Nothing if a retry is scheduled already.
    fn retry_activation(&mut self, node: DrmNode) {
        let Some(device) = self.devices.get_mut(&node) else {
            return;
        };
        // The period only paces EBUSY's retries, not these.
        let retry = device
            .activation
            .failed(recovery::Fault::NoMaster, Duration::ZERO);
        let failures = device.activation.failures();
        if failures > 1 && device.activation.should_log() {
            warn!(
                gpu = %node,
                failures,
                retry_ms = retry.map(|d| d.as_secs_f64() * 1000.0),
                "the DRM device still can't be resumed; trying again later"
            );
        }
        let Some(delay) = retry else {
            return;
        };
        let timer = Timer::from_duration(delay);
        let inserted = self.loop_handle.insert_source(timer, move |_, _, state| {
            let Some(Backend::Udev(data)) = &mut state.backend else {
                return TimeoutAction::Drop;
            };
            let Some(device) = data.devices.get_mut(&node) else {
                // The GPU went away.
                return TimeoutAction::Drop;
            };
            device.activation.retry();
            let step = recovery::retry_step(data.session.is_active(), device.needs_activate);
            // Away, `ActivateSession` tries again; activated meanwhile (by a
            // frame's retry), nothing to do.
            if step != recovery::RetryStep::Activate {
                return TimeoutAction::Drop;
            }
            data.take_master();
            if data.activate_again(node) {
                activated(state, node);
            } else {
                data.retry_activation(node);
            }
            TimeoutAction::Drop
        });
        if let Err(err) = inserted {
            warn!(err = %err.error, gpu = %node, "can't schedule activating the DRM device again");
            if let Some(device) = self.devices.get_mut(&node) {
                device.activation.retry();
            }
        }
    }

    /// A frame on `id` failed at the DRM level: draw it again after
    /// `delay` (`Recovery::failed`), taking DRM master first in case that
    /// was it, and activating its device if that failed when the session
    /// came back (`GpuDevice::needs_activate`). The other outputs go on
    /// meanwhile. With the session on another VT by then, nothing
    /// (`recovery::retry_step`): the output still waits, and
    /// `ActivateSession` starts it over.
    fn schedule_recovery(&mut self, id: OutputId, delay: Duration) {
        let timer = Timer::from_duration(delay);
        let inserted = self.loop_handle.insert_source(timer, move |_, _, state| {
            let Some(Backend::Udev(data)) = &mut state.backend else {
                return TimeoutAction::Drop;
            };
            let needs_activate = data
                .devices
                .get(&id.node)
                .is_some_and(|device| device.needs_activate);
            let step = recovery::retry_step(data.session.is_active(), needs_activate);
            if step == recovery::RetryStep::Skip {
                return TimeoutAction::Drop;
            }
            data.take_master();
            if let Some(surface) = data.outputs.get_mut(&id) {
                surface.crtc_state.recovery.retry();
                surface.needs_redraw();
            }
            if step == recovery::RetryStep::Activate {
                if data.activate_again(id.node) {
                    activated(state, id.node);
                } else {
                    // Not left to the frame failing again: with nothing
                    // new to draw there may be no frame.
                    data.retry_activation(id.node);
                }
                return TimeoutAction::Drop;
            }
            data.schedule_render();
            TimeoutAction::Drop
        });
        if let Err(err) = inserted {
            // Without a timer the output would wait forever: retry on the
            // next redraw instead.
            warn!(err = %err.error, "can't schedule a retry for an output");
            if let Some(surface) = self.outputs.get_mut(&id) {
                surface.crtc_state.recovery.retry();
            }
        }
    }

    /// Draw `id` at `at` (monotonic), its margin before the next vblank
    /// (`render_late.rs`, `CrtcState::render_at`, which `draw::prepare`
    /// lets through from then on).
    fn schedule_late_render(&mut self, id: OutputId, at: Duration) {
        let delay = at.saturating_sub(self.clock.now().into());
        let inserted =
            self.loop_handle
                .insert_source(Timer::from_duration(delay), move |_, _, state| {
                    if let Some(Backend::Udev(data)) = &mut state.backend {
                        data.schedule_render();
                    }
                    TimeoutAction::Drop
                });
        if let Err(err) = inserted {
            // Without a timer the output would wait for the next redraw
            // asked for: draw it now instead.
            warn!(err = %err.error, "can't schedule an output's late render");
            if let Some(surface) = self.outputs.get_mut(&id) {
                surface.crtc_state.render_at = None;
            }
        }
    }

    /// The GPU finished, at `signal`, the frame of `output` whose drawing
    /// started at `started` (`frame_stats::GpuFrame`), for rendering late:
    /// how long before its vblank it was ready, if it was held.
    pub fn gpu_done(
        &mut self,
        output: &Output,
        started: Duration,
        signal: Duration,
    ) -> Option<Duration> {
        let surface = self.outputs.values_mut().find(|s| s.output == *output)?;
        surface.render_timing.gpu_done(started, signal)
    }

    /// Draw `id` again after `delay`, when its wait after a redraw with
    /// nothing new ends (`draw::idle_until`). One timer per output.
    fn schedule_idle_redraw(&mut self, id: OutputId, delay: Duration) {
        let Some(surface) = self.outputs.get_mut(&id) else {
            return;
        };
        if surface.idle_timer {
            return;
        }
        surface.idle_timer = true;
        let timer = Timer::from_duration(delay);
        let inserted = self.loop_handle.insert_source(timer, move |_, _, state| {
            if let Some(Backend::Udev(data)) = &mut state.backend {
                if let Some(surface) = data.outputs.get_mut(&id) {
                    surface.idle_timer = false;
                    surface.crtc_state.idle_until = None;
                }
                data.schedule_render();
            }
            TimeoutAction::Drop
        });
        if let Err(err) = inserted {
            // Without a timer the output would wait for the next redraw
            // asked for: don't wait at all then.
            warn!(err = %err.error, "can't schedule an output's redraw");
            if let Some(surface) = self.outputs.get_mut(&id) {
                surface.idle_timer = false;
                surface.crtc_state.idle_until = None;
            }
        }
    }

    pub fn update_leds(&mut self, leds: LedState) {
        for keyboard in &mut self.keyboards {
            keyboard.led_update(leds.into());
        }
    }

    pub fn change_vt(&mut self, vt: i32) {
        if let Err(err) = self.session.change_vt(vt) {
            warn!(vt, ?err, "failed to switch VT");
        }
    }

    /// Re-apply `[input]` to the connected touchpads and mice.
    pub fn apply_input_config(&mut self, input: &InputConfig) {
        for device in &mut self.pointers {
            if let Some(config) = pointer_config(device, input) {
                configure_pointer(device, config);
            }
        }
    }

    fn output_id(&self, output: &Output) -> Option<OutputId> {
        self.outputs
            .iter()
            .find(|(_, s)| &s.output == output)
            .map(|(id, _)| *id)
    }

    /// The DRM device of `id`'s GPU.
    fn drm_device(&self, id: OutputId) -> Option<&DrmDevice> {
        Some(self.devices.get(&id.node)?.drm.device())
    }

    /// The length of the output's gamma ramps (0 = no gamma support).
    pub fn gamma_size(&self, output: &Output) -> Option<u32> {
        let id = self.output_id(output)?;
        self.drm_device(id)?
            .get_crtc(id.crtc)
            .ok()
            .map(|info| info.gamma_length())
            .filter(|n| *n > 0)
    }

    /// Set the output's gamma ramps (`None`: linear) and remember them.
    pub fn set_gamma(&mut self, output: &Output, ramp: Option<&[u16]>) -> bool {
        let Some(id) = self.output_id(output) else {
            return false;
        };
        let Some(size) = self.gamma_size(output) else {
            return false;
        };
        let linear;
        let ramp = match ramp {
            Some(ramp) if ramp.len() == size as usize * 3 => ramp,
            Some(_) => return false,
            None => {
                linear = linear_ramp(size);
                &linear
            }
        };
        let active = self.session.is_active();
        let Some(surface) = self.outputs.get_mut(&id) else {
            return false;
        };
        if !active || surface.drm_output.is_none() {
            // On another VT (no DRM master: setting it would fail, and the
            // client's control with it) or powered off: remembered, and set
            // when the CRTC is back (`reapply_gamma`).
            surface.gamma_pending = None;
        } else if surface.gamma_lut.is_some() {
            // Sent when the CRTC is free, without blocking (`gamma.rs`); a
            // newer change before then replaces it.
            surface.gamma_pending = Some(ramp.to_vec());
            self.schedule_render();
        } else if !self
            .drm_device(id)
            .is_some_and(|drm| apply_gamma(drm, id.crtc, ramp, size, GammaCause::Client))
        {
            return false;
        }
        let Some(surface) = self.outputs.get_mut(&id) else {
            return false;
        };
        surface.gamma = ramp_if_set(ramp, size);
        info!(
            name = surface.output.name(),
            custom = surface.gamma.is_some(),
            "gamma set"
        );
        true
    }

    /// `restore_modifiers` on the device of `node`.
    pub(super) fn restore_modifiers_of(&mut self, node: DrmNode, after: &str) {
        let UdevData {
            devices,
            gpus,
            primary,
            ..
        } = self;
        if let Some(GpuDevice {
            drm, render_node, ..
        }) = devices.get_mut(&node)
        {
            restore_modifiers(gpus, primary, render_node, drm, after);
        }
    }

    /// Whether the output is powered on, or asked to come on when the
    /// session is back (`power_on_when_active`: what power clients were
    /// told, and what `power-off-monitors` must turn off); `None` for an
    /// unknown output.
    pub fn output_power(&self, output: &Output) -> Option<bool> {
        let id = self.output_id(output)?;
        Some(self.outputs[&id].powered())
    }

    /// Turn an output's display off (its CRTC is cleared, so the monitor
    /// goes to sleep) or back on (the CRTC is set up again with the same
    /// mode). The output stays mapped: windows and the pointer keep their
    /// places. `false` if it couldn't be done.
    pub fn set_output_power(&mut self, output: &Output, on: bool) -> bool {
        let Some(id) = self.output_id(output) else {
            return false;
        };
        let UdevData {
            outputs,
            devices,
            gpus,
            primary,
            session,
            dmabuf_formats,
            ..
        } = self;
        let Some(GpuDevice {
            drm, render_node, ..
        }) = devices.get_mut(&id.node)
        else {
            return false;
        };
        #[expect(clippy::expect_used, reason = "looked up just above")]
        let surface = outputs.get_mut(&id).expect("found above");
        let name = surface.output.name();
        if !surface.enabled() {
            // Disabled: no CRTC to clear, and none to set up off the layout.
            return false;
        }
        if !on {
            surface.set_power_on_when_active(false);
        }
        if on == surface.drm_output.is_some() {
            return true;
        }
        if on && !session.is_active() {
            // No DRM master on another VT: setting the CRTC up would fail.
            // It comes on at `ActivateSession`.
            surface.set_power_on_when_active(true);
            info!(name, "output comes on when the session is back");
            return true;
        }
        if !on {
            surface.crtc_cleared();
            // Off goes ahead without a renderer; only this needs one.
            restore_modifiers(gpus, primary, render_node, drm, "powering off");
            info!(name, "output powered off");
            return true;
        }
        // Another monitor may have taken the bandwidth meanwhile: then
        // the mode changes (`Pila::fit_to_outputs` follows it).
        let Some(drm_output) =
            outputs::initialize_on(drm, gpus, primary, render_node, id.crtc, surface)
        else {
            warn!(name, "failed to power the output on");
            return false;
        };
        outputs::crtc_came_up(
            surface,
            drm_output,
            id.node,
            *render_node,
            *primary,
            dmabuf_formats,
        );
        info!(name, "output powered on");
        self.reapply_gamma(id);
        self.queue_redraw();
        true
    }

    /// The names of the connected outputs, on or off.
    pub fn output_names(&self) -> Vec<String> {
        self.outputs.values().map(|s| s.output.name()).collect()
    }

    /// The outputs connected, on or off.
    pub fn connected_outputs(&self) -> Vec<smithay::output::Output> {
        self.outputs.values().map(|s| s.output.clone()).collect()
    }

    /// The monitors as wlr-output-management describes them, disabled ones
    /// included (`Pila::output_heads` puts them left to right).
    pub fn output_heads(&self) -> Vec<HeadInfo> {
        self.outputs
            .values()
            .map(|surface| {
                let modes: Vec<ModeInfo> = surface
                    .modes
                    .iter()
                    .map(|&mode| {
                        let wl = WlMode::from(mode);
                        ModeInfo {
                            size: (wl.size.w, wl.size.h),
                            refresh_mhz: wl.refresh,
                            preferred: mode.mode_type().contains(ModeTypeFlags::PREFERRED),
                        }
                    })
                    .collect();
                let adaptive_sync = surface.drm_output.as_ref().and_then(|o| {
                    o.with_compositor(|c| match c.vrr_supported(surface.connector) {
                        Ok(VrrSupport::NotSupported) | Err(_) => None,
                        Ok(_) => Some(c.vrr_enabled()),
                    })
                });
                HeadInfo::of(
                    &surface.output,
                    modes,
                    surface.modes.iter().position(|m| *m == surface.mode),
                    surface.enabled(),
                    adaptive_sync,
                )
            })
            .collect()
    }

    /// Put the output's gamma back after the CRTC was set up again or
    /// another compositor had the device (VT switch back, mode change,
    /// power on): the remembered ramps, or linear when no client set any
    /// (whoever had the CRTC may have left theirs).
    /// Blocking, which a modeset is too. Ramps still pending go with it.
    fn reapply_gamma(&mut self, id: OutputId) {
        let Some(surface) = self.outputs.get_mut(&id) else {
            return;
        };
        surface.gamma_pending = None;
        let output = surface.output.clone();
        let Some(size) = self.gamma_size(&output) else {
            return;
        };
        let Some(surface) = self.outputs.get_mut(&id) else {
            return;
        };
        // Set for the CRTC's size then; should it have changed since, the
        // ramps are dropped rather than read past their end.
        if surface
            .gamma
            .as_ref()
            .is_some_and(|ramp| !ramp_fits(ramp, size))
        {
            warn!(
                name = output.name(),
                size, "the CRTC's gamma size changed: its ramps go back to linear"
            );
            surface.gamma = None;
            // Its client is told, to make a control of the new size and set
            // its ramps again (wlsunset does), not to think them still set.
            let lost = output.clone();
            self.loop_handle
                .insert_idle(move |state| state.gamma_control_lost(&lost));
        }
        let surface = &self.outputs[&id];
        let linear;
        let ramp = match &surface.gamma {
            Some(ramp) => ramp,
            None => {
                linear = linear_ramp(size);
                &linear
            }
        };
        let applied = self
            .drm_device(id)
            .is_some_and(|drm| apply_gamma(drm, id.crtc, ramp, size, GammaCause::Modeset));
        if !applied {
            warn!(name = surface.output.name(), "failed to re-apply gamma");
        }
    }

    /// Linear gamma on every output: on exit, so the next compositor on
    /// the seat doesn't inherit a client's ramps.
    pub fn reset_gamma(&mut self) {
        let ids: Vec<_> = self.outputs.keys().copied().collect();
        for id in ids {
            if let Some(surface) = self.outputs.get_mut(&id) {
                if surface.gamma.take().is_some() {
                    self.reapply_gamma(id);
                }
            }
        }
    }

    /// When `output`'s last frame was shown.
    pub fn last_vblank_time(&self, output: &Output) -> Option<Duration> {
        self.outputs
            .values()
            .find(|surface| surface.output == *output)?
            .last_vblank_time
    }

    /// The primary GPU's renderer; `None` (logged) if it can't be lent.
    pub fn renderer(&mut self) -> Option<PrimaryRenderer<'_>> {
        primary_renderer(&mut self.gpus, &self.primary)
    }
}

/// The session is back from a VT switch: libinput and the DRM devices
/// resume, and every output starts over, monitors plugged or unplugged
/// meanwhile with them.
fn session_activated(state: &mut Pila) {
    info!("session resumed");
    if let Some(Backend::Udev(data)) = &mut state.backend {
        if let Err(err) = data.libinput.resume() {
            error!(?err, "failed to resume libinput");
        }
        // Take master first: resetting the device needs it.
        data.take_master();
        // Start from a clean device: another compositor on the
        // seat may have left the connectors on other CRTCs than
        // pila's, and moving them over piecemeal fails
        // (EINVAL). Disabling everything costs one modeset.
        // One that fails (DRM master not granted) is tried
        // again later (`UdevData::retry_activation`).
        for (node, device) in data.devices.iter_mut() {
            device.needs_activate = false;
            // Failures of an earlier time back don't lengthen
            // this one's wait (but a retry still due stays).
            if !device.activation.blocks_render() {
                device.activation = Recovery::default();
            }
            if let Err(err) = device.drm.lock().activate(true) {
                error!(
                    ?err,
                    gpu = %node,
                    "failed to resume the DRM device: trying again later"
                );
                device.needs_activate = true;
            }
        }
        let ids: Vec<_> = data.outputs.keys().copied().collect();
        for id in ids {
            data.start_over(id);
        }
        // A device that failed is activated again by a retry of
        // its own, whether it has outputs or not.
        let inactive: Vec<DrmNode> = data
            .devices
            .iter()
            .filter(|(_, d)| d.needs_activate)
            .map(|(node, _)| *node)
            .collect();
        for node in inactive {
            data.retry_activation(node);
        }
        // Powered on while away.
        data.power_on_waiting(None);
    }
    tell_power_on_failures(state);
    // Monitors plugged or unplugged while away. Those it found
    // then couldn't come on without DRM master: they do here.
    scan_connectors(state, None);
    // And GPUs added meanwhile, which couldn't be opened then.
    secondary::apply_other_gpus(state);
    state.apply_outputs();
    state.queue_redraw();
}

/// `node`'s device was activated on a retry (`UdevData::activate_again`):
/// as at `ActivateSession`, monitors plugged in meanwhile and those that
/// couldn't come on without it come on, and its outputs are drawn.
fn activated(state: &mut Pila, node: DrmNode) {
    if let Some(Backend::Udev(data)) = &mut state.backend {
        data.schedule_render();
    }
    tell_power_on_failures(state);
    scan_connectors(state, Some(node));
    state.apply_outputs();
}

/// The outputs that didn't come on as asked while the session was away
/// (`UdevData::power_on_failed`): their power objects, told on then, hear
/// off, and so do IPC subscribers.
fn tell_power_on_failures(state: &mut Pila) {
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    let failed = std::mem::take(&mut data.power_on_failed);
    if failed.is_empty() {
        return;
    }
    state.output_power_failed(&failed);
}

/// The primary node of the DRM device at `path` (a seat may name another):
/// its key in `UdevData::devices`.
fn primary_node(path: &Path) -> Result<DrmNode, Box<dyn std::error::Error>> {
    let node = DrmNode::from_path(path)?;
    Ok(node
        .node_with_type(NodeType::Primary)
        .and_then(Result::ok)
        .unwrap_or(node))
}

/// Open the DRM device at `path` through the session.
fn open_device(
    session: &mut LibSeatSession,
    path: &Path,
) -> Result<DrmDeviceFd, Box<dyn std::error::Error>> {
    let fd = session.open(path, DEVICE_FLAGS)?;
    Ok(DrmDeviceFd::new(DeviceFd::from(fd)))
}

const DEVICE_FLAGS: OFlags = OFlags::RDWR
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOCTTY)
    .union(OFlags::NONBLOCK);

/// How long the GPU may stay busy at startup: the session handing it over
/// (a greeter's compositor quitting) may still hold it.
const STARTUP_OPEN_WAIT: Duration = Duration::from_secs(5);

/// `open_device` at startup, tried again while the device is busy or
/// refused, or opens without DRM master (`STARTUP_OPEN_WAIT`,
/// `open_as_master`). Nothing else runs yet: the wait blocks.
fn open_device_at_startup(
    session: &mut LibSeatSession,
    path: &Path,
) -> Result<DrmDeviceFd, Box<dyn std::error::Error>> {
    let fd = open_as_master(
        session,
        path,
        STARTUP_OPEN_WAIT,
        Duration::from_millis(100),
        is_master,
    )?;
    Ok(DrmDeviceFd::new(DeviceFd::from(fd)))
}

/// What kept the GPU from opening as it should at startup
/// (`open_as_master`).
#[derive(Debug)]
enum StartupOpen<E> {
    /// The session couldn't open it.
    Open(E),
    /// It opened, but without DRM master.
    NoMaster(std::io::Error),
}

impl<E: std::fmt::Display> std::fmt::Display for StartupOpen<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(err) => err.fmt(f),
            Self::NoMaster(err) => write!(f, "opened without DRM master: {err}"),
        }
    }
}

/// The DRM device at `path`, opened through `session` and DRM master, tried
/// again while it's busy or refused (`retry_while_busy`), or opens without
/// master (`master` says so). seatd hands the device over even when another
/// session still holds master (a greeter's compositor quitting), and logind
/// may hand it over paused then: without master, the reset commit Smithay
/// makes as the device is set up fails and Pila would exit, while a device
/// opened again once the other session let go gets master (the kernel won't
/// let an fd that never was master take it without privileges, so the fd
/// is closed first). Still without master after `wait`, it's opened as it
/// comes, as before.
fn open_as_master<S: Session>(
    session: &mut S,
    path: &Path,
    wait: Duration,
    pause: Duration,
    master: impl Fn(std::os::fd::BorrowedFd<'_>) -> std::io::Result<()>,
) -> Result<std::os::fd::OwnedFd, Box<dyn std::error::Error>>
where
    S::Error: std::error::Error + 'static,
{
    use smithay::backend::session::AsErrno;
    use std::os::fd::AsFd;
    let opened = retry_while_busy(wait, pause, || {
        let fd = session.open(path, DEVICE_FLAGS).map_err(|err| {
            let errno = err.as_errno();
            (StartupOpen::Open(err), errno)
        })?;
        match master(fd.as_fd()) {
            Ok(()) => Ok(fd),
            Err(err) => {
                let errno = err.raw_os_error();
                if let Err(close) = session.close(fd) {
                    debug!(%close, "couldn't close the GPU opened without DRM master");
                }
                Err((StartupOpen::NoMaster(err), errno))
            }
        }
    });
    match opened {
        Ok(fd) => Ok(fd),
        Err(StartupOpen::Open(err)) => Err(Box::new(err)),
        Err(StartupOpen::NoMaster(err)) => {
            warn!(%err, "the GPU opened without DRM master; going on without it");
            Ok(session.open(path, DEVICE_FLAGS)?)
        }
    }
}

/// Whether the DRM device `fd` is DRM master (`Ok`), as libdrm's
/// `drmIsMaster` tells: authenticating a client takes master, and nothing
/// else (`EACCES` otherwise). Not by taking master, which the kernel
/// refuses an unprivileged process whose fd a session manager opened and
/// made master (logind), though the fd is master.
fn is_master(fd: std::os::fd::BorrowedFd<'_>) -> std::io::Result<()> {
    use smithay::reexports::drm::Device as _;
    struct Client<'a>(std::os::fd::BorrowedFd<'a>);
    impl std::os::fd::AsFd for Client<'_> {
        fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
            self.0
        }
    }
    impl smithay::reexports::drm::Device for Client<'_> {}
    let client = Client(fd);
    // This fd's own token: authenticating it changes nothing (an fd
    // opened by the session manager is authenticated already).
    #[expect(
        deprecated,
        reason = "the token is this fd's own, only to ask whether it's master"
    )]
    let token = client.generate_auth_token()?;
    client.authenticate_auth_token(token)
}

/// `attempt` until it works, fails other than busy or refused (`EBUSY`,
/// `EACCES`, `EPERM`, which it gives with its error), or `wait` is over,
/// `pause` apart; the first busy try is logged.
fn retry_while_busy<T, E: std::fmt::Display>(
    wait: Duration,
    pause: Duration,
    mut attempt: impl FnMut() -> Result<T, (E, Option<i32>)>,
) -> Result<T, E> {
    let started = std::time::Instant::now();
    let mut said = false;
    loop {
        let (err, errno) = match attempt() {
            Ok(done) => return Ok(done),
            Err(failed) => failed,
        };
        let busy = matches!(errno, Some(libc::EBUSY | libc::EACCES | libc::EPERM));
        if !busy || started.elapsed() >= wait {
            return Err(err);
        }
        if !std::mem::replace(&mut said, true) {
            warn!(%err, "the GPU is busy (another session still has it?): trying again");
        }
        std::thread::sleep(pause);
    }
}

/// A GPU's render node (`node` if it has none), which its renderer is keyed
/// by, and the EGL display it was found with. Smithay shares one display per
/// GBM device and terminates it with the last handle: keep this one until the
/// GPU manager holds its own (`add_node`), or the display is initialized
/// twice.
fn render_node(
    gbm: &GbmDevice<DrmDeviceFd>,
    node: DrmNode,
) -> Result<(DrmNode, EGLDisplay), Box<dyn std::error::Error>> {
    // SAFETY: the GBM device outlives the display (the output manager and
    // the GPU manager hold it, in `UdevData`).
    let display = unsafe { EGLDisplay::new(gbm.clone())? };
    let render_node = EGLDevice::device_for_display(&display)?
        .try_get_render_node()
        .ok()
        .flatten()
        .unwrap_or(node);
    Ok((render_node, display))
}

/// A GPU's output manager: buffers allocated on it for rendering and scanout,
/// in the formats its renderer draws (`render_formats`).
fn output_manager(
    drm: DrmDevice,
    gbm: GbmDevice<DrmDeviceFd>,
    render_node: DrmNode,
    render_formats: FormatSet,
) -> PilaDrmOutputManager {
    let allocator = GbmAllocator::new(
        gbm.clone(),
        GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
    );
    let exporter = GbmFramebufferExporter::new(gbm.clone(), render_node.into());
    DrmOutputManager::new(
        drm,
        allocator,
        exporter,
        Some(gbm),
        COLOR_FORMATS,
        render_formats,
    )
}

/// Set up the session, the GPU, outputs and input, and make pila run on them.
pub fn init_udev(
    event_loop: &mut EventLoop<'static, Pila>,
    state: &mut Pila,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut session, notifier) = LibSeatSession::new()
        .map_err(|err| format!("could not start a session (run pila from a TTY): {err}"))?;
    let seat = session.seat();
    info!(seat, "session started");

    // The GPU that renders: `render-gpu`'s, or the boot one if it can.
    let (path, reason) = primary::pick(&seat, state.config.render_gpu.as_deref())?;
    let node = primary_node(&path)?;
    info!(gpu = %path.display(), ?reason, "using GPU");

    let fd = open_device_at_startup(&mut session, &path)?;
    if supports_syncobj_eventfd(&fd) {
        state.protocols.syncobj = Some(DrmSyncobjState::new::<Pila>(
            &state.display_handle,
            fd.clone(),
        ));
    }
    let (drm, drm_notifier) = DrmDevice::new(fd.clone(), true)?;
    let gbm = GbmDevice::new(fd)?;

    let (render_node, _display) = render_node(&gbm, node)?;
    // The GPU manager owns the renderer, keyed by the render node. It only
    // logs a renderer it can't create and leaves the GPU out: keep the error
    // to say why the GPU is missing.
    let factory_error = std::rc::Rc::new(std::cell::RefCell::new(None));
    let error_slot = factory_error.clone();
    let mut api = GpuApi::with_factory(move |display| {
        let created = EGLContext::new(display)
            .map_err(smithay::backend::renderer::multigpu::gbm::Error::from)
            // SAFETY: the context was just created for this renderer only.
            .and_then(|context| Ok(unsafe { GlesRenderer::new(context)? }));
        if let Err(err) = &created {
            *error_slot.borrow_mut() = Some(err.to_string());
        }
        created
    });
    api.add_node(render_node, gbm.clone())?;
    let mut gpus = GpuManager::new(api)?;
    let mut lent = gpus.single_renderer(&render_node).map_err(|err| {
        match factory_error.borrow_mut().take() {
            Some(cause) => format!("could not set up the GPU's renderer: {cause}"),
            None => format!("could not set up the GPU's renderer: {err}"),
        }
    })?;
    let renderer = lent.as_mut();
    // Client buffers: shm in the formats the renderer reads (and its warm-up
    // and capture target, as every backend), dmabuf on this GPU.
    crate::render::renderer_ready(state, renderer, Some(render_node.dev_id()));

    let render_formats = renderer.egl_context().dmabuf_render_formats().clone();
    let drm = output_manager(drm, gbm, render_node, render_formats);

    let dmabuf_formats = renderer.dmabuf_formats();
    let feedback =
        DmabufFeedbackBuilder::new(render_node.dev_id(), dmabuf_formats.clone()).build()?;
    drop(lent);
    state
        .protocols
        .dmabuf
        .create_global_with_default_feedback::<Pila>(&state.display_handle, &feedback);

    // Input.
    let mut libinput =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput
        .udev_assign_seat(&seat)
        .map_err(|()| "failed to assign the libinput seat")?;
    event_loop.handle().insert_source(
        LibinputInputBackend::new(libinput.clone()),
        |mut event, _, state| {
            on_input_device(state, &mut event);
            // It asks for the redraws it needs (`process_input_event`).
            state.process_input_event(event);
        },
    )?;

    // VT switches.
    event_loop
        .handle()
        .insert_source(notifier, |event, _, state| match event {
            SessionEvent::PauseSession => {
                info!("session paused");
                // Keys held for the VT switch never get a release otherwise.
                state.release_all_keys();
                if let Some(Backend::Udev(data)) = &mut state.backend {
                    data.libinput.suspend();
                    for device in data.devices.values_mut() {
                        device.drm.pause();
                    }
                }
            }
            SessionEvent::ActivateSession => session_activated(state),
        })?;

    // Vblanks.
    event_loop
        .handle()
        .insert_source(drm_notifier, move |event, metadata, state| match event {
            DrmEvent::VBlank(crtc) => frame_finish(state, OutputId { node, crtc }, metadata),
            DrmEvent::Error(err) => error!(?err, "DRM error"),
        })?;

    // Monitors plugged in and out, GPUs added and removed.
    let udev = UdevBackend::new(&seat)?;
    event_loop
        .handle()
        .insert_source(udev, move |event, _, state| match event {
            // Scanned once for all the events read in this loop iteration
            // (`PendingScans`). Inserted from an event source's callback,
            // the idle callback runs once this iteration's events are read:
            // no `Pila::wake` needed.
            UdevEvent::Changed { device_id } => {
                let Some(Backend::Udev(data)) = &mut state.backend else {
                    return;
                };
                let node = data
                    .devices
                    .keys()
                    .copied()
                    .find(|node| node.dev_id() == device_id);
                if let Some(node) = node {
                    if data.pending_scans.mark(node) {
                        data.loop_handle.insert_idle(scan_pending);
                    }
                }
            }
            UdevEvent::Added { path, .. } => {
                if state.config.other_gpus {
                    secondary::add_gpu(state, &path);
                } else {
                    secondary::say_unused(&path);
                }
            }
            UdevEvent::Removed { device_id } => secondary::remove_gpu(state, device_id),
        })?;

    state.backend = Some(Backend::Udev(Box::new(UdevData {
        power_on_failed: Vec::new(),
        session,
        loop_handle: event_loop.handle(),
        libinput,
        gpus,
        primary: render_node,
        dmabuf_feedback: feedback,
        dmabuf_formats,
        devices: HashMap::from([(
            node,
            GpuDevice {
                drm,
                scanner: DrmScanner::new(),
                render_node,
                events: None,
                needs_activate: false,
                activation: Recovery::default(),
            },
        )]),
        outputs: HashMap::new(),
        stale_flips: HashSet::new(),
        redraw_scheduled: false,
        pending_scans: PendingScans::default(),
        clock: smithay::utils::Clock::new(),
        keyboards: Vec::new(),
        pointers: Vec::new(),
    })));

    scan_connectors(state, None);
    // The seat's other GPUs: their monitors drawn on the primary, if the
    // config asks for them.
    secondary::apply_other_gpus(state);
    // Start with the pointer in the middle of the first output.
    if let (Some(geo), Some(pointer)) = (
        state.output_geometry_at((0.0, 0.0).into()),
        state.seat.get_pointer(),
    ) {
        pointer.set_location((geo.loc + geo.size.downscale(2).to_point()).to_f64());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GPU that failed, left and came back failing is logged again.
    #[test]
    fn a_gpu_failing_again_after_it_came_back_is_logged_again() {
        let dev = 0xfeed;
        assert!(first_failure(dev));
        assert!(!first_failure(dev), "logged once");
        failure_over(dev);
        assert!(first_failure(dev), "lent again, then failing");
        failure_over(dev);
    }

    /// The devices besides the primary are told by their own DRM events, not
    /// by their render node: one rendering with the primary GPU (a
    /// DisplayLink or KMS-only device) is one of them, to drop with
    /// `other-gpus = false` or when it's unplugged.
    #[test]
    fn a_device_sharing_the_primarys_render_node_is_another() {
        // (device, its events): 1 the primary, 2 and 3 others, 2 rendering
        // with the primary's render node.
        let devices = [(1, None), (2, Some("events")), (3, Some("events"))];
        let mut others = other_devices(devices);
        others.sort();
        assert_eq!(others, [2, 3]);
        assert!(!is_primary_device(Some(&"events")));
        assert!(is_primary_device::<()>(None));
    }

    /// A render node two display devices share stays while one of them does.
    #[test]
    fn a_render_node_another_device_shares_stays() {
        assert!(render_node_in_use(2, 1, [3, 2]));
        assert!(render_node_in_use(1, 1, []), "the primary's");
        assert!(!render_node_in_use(2, 1, [3]));
    }

    /// The GPU busy or refused at startup is tried again until it opens or
    /// the wait is over; any other failure is at once.
    #[test]
    fn a_busy_gpu_is_tried_again_for_a_while() {
        let pause = Duration::ZERO;
        let mut tries = 0;
        let opened = retry_while_busy(Duration::from_secs(5), pause, || {
            tries += 1;
            if tries < 3 {
                Err(("busy", Some(libc::EBUSY)))
            } else {
                Ok(tries)
            }
        });
        assert_eq!(opened, Ok(3));

        let mut tries = 0;
        let missing: Result<(), &str> = retry_while_busy(Duration::from_secs(5), pause, || {
            tries += 1;
            Err(("missing", Some(libc::ENOENT)))
        });
        assert_eq!((missing, tries), (Err("missing"), 1));

        let mut tries = 0;
        let refused: Result<(), &str> = retry_while_busy(Duration::ZERO, pause, || {
            tries += 1;
            Err(("refused", Some(libc::EACCES)))
        });
        assert_eq!((refused, tries), (Err("refused"), 1), "no time left");
    }

    /// A session opening devices: `/dev/null` for each, counting opens and
    /// closes.
    #[derive(Default)]
    struct FakeSession {
        opened: u32,
        closed: u32,
    }

    #[derive(Debug)]
    struct FakeError;

    impl std::fmt::Display for FakeError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("fake")
        }
    }

    impl std::error::Error for FakeError {}

    impl smithay::backend::session::AsErrno for FakeError {
        fn as_errno(&self) -> Option<i32> {
            None
        }
    }

    impl Session for FakeSession {
        type Error = FakeError;
        fn open(&mut self, _: &Path, _: OFlags) -> Result<std::os::fd::OwnedFd, Self::Error> {
            self.opened += 1;
            std::fs::File::open("/dev/null")
                .map(Into::into)
                .map_err(|_| FakeError)
        }
        fn close(&mut self, _: std::os::fd::OwnedFd) -> Result<(), Self::Error> {
            self.closed += 1;
            Ok(())
        }
        fn change_vt(&mut self, _: i32) -> Result<(), Self::Error> {
            Ok(())
        }
        fn is_active(&self) -> bool {
            true
        }
        fn seat(&self) -> String {
            "seat0".into()
        }
    }

    /// The GPU opened at startup without DRM master (another session still
    /// has it) is closed and opened again until it opens as master; still
    /// without after the wait, it's opened as it comes. Another failure to
    /// say whether it's master doesn't wait.
    #[test]
    fn a_gpu_opened_without_drm_master_at_startup_is_opened_again() {
        let path = Path::new("/dev/dri/card0");
        let refused = || std::io::Error::from_raw_os_error(libc::EACCES);
        let tries = std::cell::Cell::new(0);
        let mut session = FakeSession::default();
        let opened = open_as_master(
            &mut session,
            path,
            Duration::from_secs(5),
            Duration::ZERO,
            |_| {
                tries.set(tries.get() + 1);
                if tries.get() < 3 {
                    Err(refused())
                } else {
                    Ok(())
                }
            },
        );
        assert!(opened.is_ok());
        assert_eq!((session.opened, session.closed), (3, 2));

        let mut session = FakeSession::default();
        let opened = open_as_master(&mut session, path, Duration::ZERO, Duration::ZERO, |_| {
            Err(refused())
        });
        assert!(opened.is_ok(), "opened as it comes");
        assert_eq!((session.opened, session.closed), (2, 1));

        let mut session = FakeSession::default();
        let opened = open_as_master(
            &mut session,
            path,
            Duration::from_secs(5),
            Duration::ZERO,
            |_| Err(std::io::Error::from_raw_os_error(libc::EINVAL)),
        );
        assert!(opened.is_ok());
        assert_eq!((session.opened, session.closed), (2, 1), "no wait");
    }

    /// An fd that isn't a DRM device isn't taken for a master.
    #[test]
    fn a_file_that_isnt_a_drm_device_isnt_master() {
        use std::os::fd::AsFd;
        let null = std::fs::File::open("/dev/null").expect("/dev/null");
        assert!(is_master(null.as_fd()).is_err());
    }

    #[test]
    fn the_swapchain_is_opaque_like_a_clients_buffer_on_the_primary_plane() {
        // Smithay adds a client's buffer shown on the primary plane as the
        // opaque variant of its format (ARGB8888 as XRGB8888): a swapchain
        // with alpha would change the plane's format at every switch, which
        // amdgpu answers with a plane reset that waits for every monitor.
        use smithay::backend::allocator::format::has_alpha;
        assert!(!has_alpha(COLOR_FORMATS[0]), "{:?}", COLOR_FORMATS[0]);
        assert!(!has_alpha(COLOR_FORMATS[1]), "{:?}", COLOR_FORMATS[1]);
    }

    /// A gamma ramp still on its way when the mode changes: its vblank is
    /// still a gamma ramp's, not counted as a frame shown.
    #[test]
    fn a_gamma_ramp_on_its_way_through_a_mode_change_stays_one() {
        let mut state = CrtcState::default();
        state.committed(Duration::from_secs(1));
        state.gamma_in_flight = true;
        let state = state.remodeled(std::time::Instant::now());
        assert!(state.frame_pending && state.gamma_in_flight);
        assert!(state.first_frame && state.committed_at.is_none());
        let state = CrtcState::default().remodeled(std::time::Instant::now());
        assert!(!state.frame_pending && !state.gamma_in_flight);
    }

    #[test]
    fn a_crtc_set_up_again_starts_with_its_first_frame_and_nothing_on_its_way() {
        let state = CrtcState::default();
        assert!(state.first_frame);
        assert!(!state.frame_pending && !state.gamma_in_flight && !state.queued_held);
        assert!(state.lock_frame == LockFrame::None);
        // The vblanks before aren't counted against the ones after.
        assert!(state.last_vblank.is_none() && !state.back_to_back);
        assert!(state.render_at.is_none() && state.idle_until.is_none());
        assert!(state.request.is_none() && state.queued_request.is_none());
        assert!(!state.recovery.blocks_render());
    }

    #[test]
    fn a_connector_name_another_gpu_has_gets_a_number() {
        use super::outputs::free_name;
        assert_eq!(free_name("DP-1".into(), |_| false), "DP-1");
        let taken = ["DP-1", "DP-1-2"];
        assert_eq!(free_name("DP-1".into(), |n| taken.contains(&n)), "DP-1-3");
        assert_eq!(
            free_name("HDMI-A-1".into(), |n| taken.contains(&n)),
            "HDMI-A-1"
        );
    }

    #[test]
    fn built_in_screens_are_recognized_by_connector() {
        use crate::output_management::is_internal;
        for name in ["eDP-1", "LVDS-1", "DSI-2"] {
            assert!(is_internal(name), "{name}");
        }
        for name in ["HDMI-A-1", "DP-2", "DVI-D-1", "eDP"] {
            assert!(!is_internal(name), "{name}");
        }
    }

    #[test]
    fn linear_ramps_are_recognized() {
        let linear = linear_ramp(256);
        assert_eq!(linear.len(), 3 * 256);
        assert_eq!((linear[0], linear[255], linear[256]), (0, 0xffff, 0));
        assert_eq!(ramp_if_set(&linear, 256), None);
        let mut dimmed = linear.clone();
        dimmed[100] /= 2;
        assert_eq!(ramp_if_set(&dimmed, 256), Some(dimmed.clone()));
        // A size of one doesn't divide by zero.
        assert_eq!(linear_ramp(1), vec![0, 0, 0]);
    }
}
