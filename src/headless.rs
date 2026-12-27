//! Headless backend, for automated tests (`--backend headless`): virtual
//! outputs rendered offscreen on the GPU (a render node, or Mesa's software
//! device), input injected through the control socket (`test_control.rs`)
//! as `TestInput` events, which go through `Pila::process_input_event` like
//! real input. Frames are paced by a timer at each output's refresh rate,
//! since there is no vblank; only while a redraw was asked for, each output
//! by its own redraws.
//!
//! With `PILA_HEADLESS_CHECK_REDRAWS=1` (the test harness sets it) Pila also
//! checks that nothing changes on an output without a redraw being asked for
//! it (`check_redraws`): every output not asked for is checked for damage on
//! each render pass and every `CHECK_EVERY`, and Pila panics if one has some
//! that no request explains within `CHECK_GRACE`. A change that asked for
//! none would only show at an unrelated redraw.
//!
//! With `PILA_HEADLESS_CHECK_INVARIANTS=1` (the harness sets it too) Pila
//! checks every `CHECK_EVERY` that input is in a state it can leave and the
//! windows are where they belong (`broken_invariant`): no popup grab outlives
//! its popups, the keyboard isn't left on a layer surface that takes none,
//! nothing but the lock screen has the keyboard or the pointer while locked,
//! each window is in one place only (on screen, on another workspace,
//! minimized or unmapped; one ever focused is in one of the first three), and
//! the always-on-top windows are above the others with X11 menus above all
//! (`Pila::keep_on_top`). One that stays broken for `INVARIANT_GRACE` (a
//! client may take a moment to destroy a dismissed menu) is a panic: a stuck
//! grab or a lost keyboard otherwise only shows as the next click or key going
//! nowhere, a window in two places or under a window kept on top as a wrong
//! picture.

use std::{
    os::unix::fs::MetadataExt,
    path::PathBuf,
    time::{Duration, Instant},
};

use crate::edid::Monitor;
use smithay::reexports::wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags;
use smithay::backend::drm::DrmDeviceFd;
use smithay::utils::DeviceFd;
use smithay::wayland::drm_syncobj::{supports_syncobj_eventfd, DrmSyncobjState};
use smithay::{
    backend::{
        allocator::Fourcc,
        egl::{EGLContext, EGLDevice, EGLDisplay},
        input::{
            AxisRelativeDirection, AxisSource, ButtonState, Device, DeviceCapability, Event,
            GestureBeginEvent, GestureEndEvent, GestureHoldBeginEvent, GestureHoldEndEvent,
            GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
            GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, InputBackend,
            InputTime, KeyState, KeyboardKeyEvent, Keycode, PointerAxisEvent, PointerButtonEvent,
            PointerMotionEvent, Switch, SwitchState, SwitchToggleEvent, UnusedEvent,
        },
        renderer::{
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
            Bind, ExportMem, ImportDma, Offscreen, Renderer as _, TextureMapping,
        },
    },
    desktop::layer_map_for_output,
    output::{Mode, Output, PhysicalProperties, Scale as OutputScale, Subpixel},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            LoopHandle, RegistrationToken,
        },
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback,
        wayland_server::backend::GlobalId,
    },
    utils::{Physical, Point, Rectangle, Size, Transform},
    wayland::{
        dmabuf::{DmabufFeedback, DmabufFeedbackBuilder, SurfaceDmabufFeedbackState},
        presentation::Refresh,
    },
};
use tracing::{error, info, warn};

use crate::{
    backend::Backend,
    config::{ModeSpec, OutputConfig},
    frame,
    output_management::{placing_order, HeadInfo, ModeInfo},
    render, Pila,
};

/// The virtual outputs when `--headless-outputs` doesn't name any.
pub const DEFAULT_OUTPUTS: &str = "HEADLESS-1:1280x800@60";

/// Extra modes every virtual output offers besides its own, so that mode
/// changes (config, wlr-output-management) can be tested.
const EXTRA_MODES: [(i32, i32, i32); 2] = [(1024, 768, 60_000), (1920, 1080, 60_000)];

/// A virtual output as `--headless-outputs` gives it:
/// `NAME:WxH[@HZ][/fixed][=MAKE/MODEL[/SERIAL]]`. A real output's monitor
/// comes from its EDID (`edid.rs`); this one stands in for it.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputSpec {
    pub name: String,
    pub size: (i32, i32),
    pub refresh_mhz: i32,
    pub monitor: Option<Monitor>,
    /// It can do adaptive sync: all but a `/fixed` one (a monitor of a
    /// fixed refresh rate, as most are).
    pub vrr: bool,
}

/// Parse `OutputSpec`s, several separated by commas.
pub fn parse_output_specs(text: &str) -> Result<Vec<OutputSpec>, String> {
    text.split(',')
        .filter(|s| !s.trim().is_empty())
        .map(|spec| parse_output_spec(spec.trim()))
        .collect()
}

pub fn parse_output_spec(spec: &str) -> Result<OutputSpec, String> {
    let (output, monitor) = match spec.split_once('=') {
        Some((output, monitor)) => (output, Some(monitor)),
        None => (spec, None),
    };
    let monitor = monitor
        .map(|monitor| {
            let mut parts = monitor.split('/');
            match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some(make), Some(model), serial, None) => Ok(Monitor {
                    make: make.to_string(),
                    model: model.to_string(),
                    serial: serial.map(str::to_string),
                }),
                _ => Err(format!("output {spec:?}: expected MAKE/MODEL[/SERIAL]")),
            }
        })
        .transpose()?;
    let (name, mode) = output
        .split_once(':')
        .ok_or_else(|| format!("output {spec:?}: expected NAME:WxH[@HZ]"))?;
    if name.is_empty() {
        return Err(format!("output {spec:?}: empty name"));
    }
    let (mode, vrr) = match mode.split_once('/') {
        None => (mode, true),
        Some((mode, "fixed")) => (mode, false),
        Some(_) => return Err(format!("output {spec:?}: expected /fixed after the mode")),
    };
    let (size, hz) = match mode.split_once('@') {
        Some((size, hz)) => (size, Some(hz)),
        None => (mode, None),
    };
    let (w, h) = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<i32>().ok()?, h.parse::<i32>().ok()?)))
        .filter(|(w, h)| *w > 0 && *h > 0)
        .ok_or_else(|| format!("output {spec:?}: bad size {size:?}"))?;
    let refresh_mhz = match hz {
        None => 60_000,
        Some(hz) => hz
            .parse::<f64>()
            .ok()
            .filter(|hz| hz.is_finite())
            .map(|hz| (hz * 1000.0).round() as i32)
            .filter(|mhz| *mhz > 0)
            .ok_or_else(|| format!("output {spec:?}: bad refresh {hz:?}"))?,
    };
    Ok(OutputSpec {
        name: name.to_string(),
        size: (w, h),
        refresh_mhz,
        monitor,
        vrr,
    })
}

pub struct HeadlessOutput {
    pub output: Output,
    pub modes: Vec<Mode>,
    /// Its `wl_output` global: `None` while disabled (`enabled`).
    global: Option<GlobalId>,
    /// What the output shows: the last frame drawn.
    texture: Option<GlesTexture>,
    damage_tracker: OutputDamageTracker,
    /// A redraw was asked for it since its last one (`queue_redraw_output`).
    redraw_needed: bool,
    /// The texture holds a frame (else the next one is drawn whole).
    drawn: bool,
    /// The last redraw, with something new or not: an output redraws at most
    /// once per refresh.
    last_render: Option<Instant>,
    /// When it last redrew, on Pila's clock: the frames' vblank, which
    /// `Backend::next_frame_time` counts from as bare metal does from its
    /// last vblank, so a frame presented in a refresh period is presented at
    /// the same time however many passes copy it.
    rendered_at: Option<Duration>,
    /// `PILA_HEADLESS_CHECK_REDRAWS`: a damage tracker of its own, and since
    /// when it has found damage no redraw was asked for (`check_redraws`).
    check: Option<(OutputDamageTracker, Option<Instant>)>,
    /// Frames drawn, for tests (`frames` in the state).
    pub frames: u64,
    /// Redraws that found nothing new to show (`idle` in the state).
    pub idle: u64,
    pub power: bool,
    /// The gamma ramps set (red, green, blue concatenated); `None` linear.
    pub gamma: Option<Vec<u16>>,
    /// Adaptive sync as `[[output]]` or a display tool asked, reported back
    /// as udev does, on an output that can do it (`vrr`).
    pub adaptive_sync: bool,
    pub vrr: bool,
}

pub struct HeadlessData {
    pub renderer: GlesRenderer,
    pub outputs: Vec<HeadlessOutput>,
    loop_handle: LoopHandle<'static, Pila>,
    /// The next `apply_output_config` fails, as a modeset can (`output_fail_next`).
    pub fail_next_apply: bool,
    /// The next output powered on fails, as a modeset the kernel refuses (the
    /// control socket's `power_fail_next`).
    pub fail_next_power_on: bool,
    /// The timer of the next frame, and when it fires, while one is scheduled.
    timer: Option<(RegistrationToken, Instant)>,
    /// `PILA_HEADLESS_CHECK_REDRAWS` is set (see the module docs).
    check_redraws: bool,
    /// A render feedback and a scanout one, as bare metal tells a surface
    /// as it goes on and off a plane (`set_surface_feedback`); `None`
    /// without a render node.
    feedbacks: Option<(DmabufFeedback, DmabufFeedback)>,
}

/// How often outputs not asked to redraw are checked for damage, and how long
/// damage may wait for the request that explains it (one may come later in
/// the same loop iteration, or from a timer due at the same moment).
const CHECK_EVERY: Duration = Duration::from_millis(50);
const CHECK_GRACE: Duration = Duration::from_millis(20);
const INVARIANT_GRACE: Duration = Duration::from_millis(500);

/// Gamma ramps of virtual outputs are this long.
pub const GAMMA_SIZE: u32 = 256;

impl HeadlessData {
    pub fn queue_redraw(&mut self) {
        for o in &mut self.outputs {
            o.ask_redraw();
        }
        self.schedule();
    }

    pub fn queue_redraw_output(&mut self, output: &Output) {
        if let Some(o) = self.find_mut(output) {
            o.ask_redraw();
        }
        self.schedule();
    }

    /// Set the timer for the earliest output due to redraw: one period after
    /// its last redraw, at once if that's past.
    fn schedule(&mut self) {
        let now = Instant::now();
        let Some(due) = self
            .outputs
            .iter()
            .filter(|o| o.redraw_needed)
            .map(|o| o.next_render(now))
            .min()
        else {
            return;
        };
        if let Some((token, at)) = self.timer {
            if at <= due {
                return;
            }
            self.loop_handle.remove(token);
            self.timer = None;
        }
        let token = self
            .loop_handle
            .insert_source(Timer::from_deadline(due), |_, _, state| {
                render_all(state);
                TimeoutAction::Drop
            });
        match token {
            Ok(token) => self.timer = Some((token, due)),
            Err(err) => error!(?err, "failed to schedule a frame"),
        }
    }

    pub fn output_heads(&self) -> Vec<HeadInfo> {
        self.outputs
            .iter()
            .map(|o| {
                let current = o.output.current_mode();
                let modes = o.modes.iter().enumerate().map(|(i, m)| ModeInfo {
                    size: (m.size.w, m.size.h),
                    refresh_mhz: m.refresh,
                    preferred: i == 0,
                });
                HeadInfo::of(
                    &o.output,
                    modes.collect(),
                    current.and_then(|c| o.modes.iter().position(|m| *m == c)),
                    o.enabled(),
                    o.vrr.then_some(o.adaptive_sync),
                )
            })
            .collect()
    }

    fn find(&self, output: &Output) -> Option<&HeadlessOutput> {
        self.outputs.iter().find(|o| o.output == *output)
    }

    fn find_mut(&mut self, output: &Output) -> Option<&mut HeadlessOutput> {
        self.outputs.iter_mut().find(|o| o.output == *output)
    }

    pub fn gamma_size(&self, output: &Output) -> Option<u32> {
        self.find(output).map(|_| GAMMA_SIZE)
    }

    pub fn set_gamma(&mut self, output: &Output, ramp: Option<&[u16]>) -> bool {
        match self.find_mut(output) {
            Some(o) => {
                o.gamma = ramp.map(<[u16]>::to_vec);
                true
            }
            None => false,
        }
    }

    pub fn reset_gamma(&mut self) {
        for o in &mut self.outputs {
            o.gamma = None;
        }
    }

    /// When `output` last redrew, its last "vblank" (`rendered_at`).
    pub fn last_render_time(&self, output: &Output) -> Option<Duration> {
        self.find(output).and_then(|o| o.rendered_at)
    }

    pub fn output_power(&self, output: &Output) -> Option<bool> {
        self.find(output).map(|o| o.power)
    }

    pub fn set_output_power(&mut self, output: &Output, on: bool) -> bool {
        if on && std::mem::take(&mut self.fail_next_power_on) {
            return false;
        }
        match self.find_mut(output) {
            Some(o) => {
                o.set_power(on);
                o.drawn = false;
                true
            }
            None => false,
        }
    }

    /// The pixels of `rect` (physical, in `output`'s buffer) as RGBA rows,
    /// top row first, from the last frame drawn.
    pub fn read_pixels(
        &mut self,
        output: &Output,
        rect: Rectangle<i32, Physical>,
    ) -> Result<Vec<u8>, String> {
        let HeadlessData {
            renderer, outputs, ..
        } = self;
        let o = outputs
            .iter_mut()
            .find(|o| o.output == *output)
            .ok_or("no such output")?;
        let texture = o.texture.as_mut().ok_or("nothing drawn yet")?;
        let size = texture_size(texture);
        let full: Rectangle<i32, Physical> = Rectangle::from_size((size.w, size.h).into());
        if !full.contains_rect(rect) {
            return Err(format!("{rect:?} is outside the output ({size:?})"));
        }
        let target = renderer.bind(texture).map_err(|e| format!("{e:?}"))?;
        // The whole frame, read back as captures do (`capture::copy_to_shm`):
        // rows bottom-up unless the mapping says they're flipped already.
        // Then the rectangle is cut out of it.
        let full_region = Rectangle::from_size((size.w, size.h).into());
        let mapping = renderer
            .copy_framebuffer(&target, full_region, Fourcc::Abgr8888)
            .map_err(|e| format!("{e:?}"))?;
        drop(target);
        let bottom_up = !mapping.flipped();
        let pixels = renderer
            .map_texture(&mapping)
            .map_err(|e| format!("{e:?}"))?;
        let stride = size.w as usize * 4;
        if pixels.len() < stride * size.h as usize {
            return Err("short read-back".into());
        }
        let row = rect.size.w as usize * 4;
        let mut out = Vec::with_capacity(row * rect.size.h as usize);
        for y in rect.loc.y..rect.loc.y + rect.size.h {
            let src_y = if bottom_up { size.h - 1 - y } else { y } as usize;
            let start = src_y * stride + rect.loc.x as usize * 4;
            out.extend_from_slice(&pixels[start..start + row]);
        }
        // Freed now, not with the next frame: a still screen has none, and
        // each read (a test waiting for a pixel) would keep a frame's size.
        drop(mapping);
        renderer
            .cleanup_texture_cache()
            .map_err(|e| format!("{e:?}"))?;
        Ok(out)
    }
}

impl HeadlessOutput {
    /// Not disabled (`[[output]]` or a display tool).
    pub fn enabled(&self) -> bool {
        self.global.is_some()
    }

    /// Its display on or off, and the flag frame pacing reads
    /// (`output_power::set_off`) with it.
    fn set_power(&mut self, on: bool) {
        self.power = on;
        crate::output_power::set_off(&self.output, !on);
    }

    fn ask_redraw(&mut self) {
        self.redraw_needed = true;
        // A request explains the damage the check found.
        if let Some((_, suspect)) = &mut self.check {
            *suspect = None;
        }
    }

    /// When this output may redraw next: a period after its last redraw.
    fn next_render(&self, now: Instant) -> Instant {
        let period = crate::frame_stats::refresh_period(&self.output);
        self.last_render
            .map_or(now, |last| (last + period).max(now))
    }

    /// Due to redraw at `now` (a timer may fire a little early).
    fn due(&self, now: Instant) -> bool {
        self.next_render(now) <= now + Duration::from_millis(1)
    }
}

fn texture_size(texture: &GlesTexture) -> Size<i32, smithay::utils::Buffer> {
    use smithay::backend::renderer::Texture;
    texture.size()
}

/// The renderer, and the render node it runs on (path, device number).
type Renderer = (GlesRenderer, Option<(PathBuf, u64)>);

/// The renderer: on a render node if there is one, else on Mesa's software
/// device (llvmpipe, e.g. in CI). `PILA_HEADLESS_DEVICE=software` picks the
/// software device even where there's a GPU (to test what CI runs).
fn create_renderer() -> Result<Renderer, Box<dyn std::error::Error>> {
    let mut devices: Vec<EGLDevice> = EGLDevice::enumerate()?.collect();
    if std::env::var("PILA_HEADLESS_DEVICE").as_deref() == Ok("software") {
        devices.retain(EGLDevice::is_software);
    }
    // Hardware first.
    devices.sort_by_key(EGLDevice::is_software);
    let mut last_err: Option<Box<dyn std::error::Error>> = None;
    for device in devices {
        let node = device
            .render_device_path()
            .ok()
            .and_then(|path| Some((path.clone(), std::fs::metadata(&path).ok()?.rdev())));
        let software = device.is_software();
        if !software && node.is_none() {
            continue;
        }
        // SAFETY: the display is only used from this thread, by the renderer.
        let result = unsafe { EGLDisplay::new(device) }
            .and_then(|display| EGLContext::new(&display))
            .map_err(Box::<dyn std::error::Error>::from)
            .and_then(|context| {
                // SAFETY: the context was just created for this renderer alone.
                unsafe { GlesRenderer::new(context) }.map_err(Into::into)
            });
        match result {
            Ok(renderer) => {
                info!(
                    software,
                    device = ?node.as_ref().map(|(p, _)| p.display().to_string()),
                    "headless renderer"
                );
                return Ok((renderer, node));
            }
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| "no EGL device".into()))
}

pub fn init_headless(
    state: &mut Pila,
    specs: &[OutputSpec],
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut renderer, node) = create_renderer()?;
    render::renderer_ready(state, &mut renderer, node.as_ref().map(|(_, dev)| *dev));

    let formats = renderer.dmabuf_formats();
    let feedback = node.as_ref().and_then(|(_, dev)| {
        DmabufFeedbackBuilder::new(*dev, formats.clone())
            .build()
            .ok()
    });
    // A scanout one as `udev::outputs::scanout_feedback` makes it.
    let feedbacks = node
        .as_ref()
        .zip(feedback.clone())
        .and_then(|((_, dev), render)| {
            DmabufFeedbackBuilder::new(*dev, formats.clone())
                .add_preference_tranche(*dev, TrancheFlags::Scanout, formats.iter().copied(), 4..=6)
                .build()
                .ok()
                .map(|scanout| (render, scanout))
        });
    match feedback {
        Some(feedback) => {
            state
                .protocols
                .dmabuf
                .create_global_with_default_feedback::<Pila>(&state.display_handle, &feedback);
        }
        None => {
            state
                .protocols
                .dmabuf
                .create_global::<Pila>(&state.display_handle, formats);
        }
    }
    if let Some((path, _)) = &node {
        let device = std::fs::File::options().read(true).write(true).open(path);
        if let Ok(device) = device {
            let fd = DrmDeviceFd::new(DeviceFd::from(std::os::fd::OwnedFd::from(device)));
            if supports_syncobj_eventfd(&fd) {
                state.protocols.syncobj =
                    Some(DrmSyncobjState::new::<Pila>(&state.display_handle, fd));
            }
        }
    }

    let checking = std::env::var_os("PILA_HEADLESS_CHECK_REDRAWS").is_some_and(|v| v == "1");
    state.backend = Some(Backend::Headless(Box::new(HeadlessData {
        renderer,
        outputs: Vec::new(),
        loop_handle: state.loop_handle.clone(),
        fail_next_apply: false,
        fail_next_power_on: false,
        timer: None,
        check_redraws: checking,
        feedbacks,
    })));
    if std::env::var_os("PILA_HEADLESS_CHECK_INVARIANTS").is_some_and(|v| v == "1") {
        info!("checking input invariants");
        let mut broken_since: Option<(Instant, String)> = None;
        let timer = Timer::from_duration(CHECK_EVERY);
        state
            .loop_handle
            .insert_source(timer, move |_, _, state| {
                match (broken_invariant(state), &broken_since) {
                    (None, _) => broken_since = None,
                    (Some(what), Some((since, was))) if *was == what => {
                        assert!(
                            since.elapsed() < INVARIANT_GRACE,
                            "invariant broken for {:?}: {what}",
                            since.elapsed()
                        );
                    }
                    (Some(what), _) => broken_since = Some((Instant::now(), what)),
                }
                TimeoutAction::ToDuration(CHECK_EVERY)
            })
            .map_err(|err| err.error)?;
    }
    if checking {
        info!("checking that every change asks for its redraws");
        let timer = Timer::from_duration(CHECK_EVERY);
        state
            .loop_handle
            .insert_source(timer, |_, _, state| {
                check_redraws(state);
                TimeoutAction::ToDuration(CHECK_EVERY)
            })
            .map_err(|err| err.error)?;
    }
    for spec in specs {
        add_output(state, spec);
    }
    Ok(())
}

/// Plug a virtual output in, placed and set up by its `[[output]]` config.
pub fn add_output(state: &mut Pila, spec: &OutputSpec) -> bool {
    let Some(Backend::Headless(data)) = &mut state.backend else {
        return false;
    };
    if data.outputs.iter().any(|o| o.output.name() == spec.name) {
        warn!(name = spec.name, "an output with that name exists");
        return false;
    }
    let output = Output::new(
        spec.name.clone(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: spec
                .monitor
                .as_ref()
                .map_or("pila".into(), |m| m.make.clone()),
            model: spec
                .monitor
                .as_ref()
                .map_or("headless".into(), |m| m.model.clone()),
            // Not told, as on bare metal: Smithay would log it.
            serial_number: String::new(),
        },
    );
    // Right of the others, once `apply_output_config` places them.
    output.change_current_state(None, None, None, Some((i32::MAX, 0).into()));
    if let Some(monitor) = &spec.monitor {
        state
            .outputs
            .monitors
            .insert(spec.name.clone(), monitor.clone());
    }
    let Some(Backend::Headless(data)) = &mut state.backend else {
        return false;
    };
    let own = Mode {
        size: spec.size.into(),
        refresh: spec.refresh_mhz,
    };
    let mut modes = vec![own];
    for (w, h, refresh) in EXTRA_MODES {
        let mode = Mode {
            size: (w, h).into(),
            refresh,
        };
        if !modes.contains(&mode) {
            modes.push(mode);
        }
    }
    output.set_preferred(own);
    output.change_current_state(Some(own), Some(Transform::Normal), None, None);
    let check = data
        .check_redraws
        .then(|| (OutputDamageTracker::from_output(&output), None));
    data.outputs.push(HeadlessOutput {
        damage_tracker: OutputDamageTracker::from_output(&output),
        output: output.clone(),
        modes,
        global: None,
        texture: None,
        redraw_needed: true,
        drawn: false,
        last_render: None,
        rendered_at: None,
        check,
        frames: 0,
        idle: 0,
        power: true,
        gamma: None,
        adaptive_sync: false,
        vrr: spec.vrr,
    });
    info!(name = spec.name, size = ?spec.size, refresh_mhz = spec.refresh_mhz, "output connected");
    apply_output_config(state);
    state.keep_off_until_input(&output);
    state.reserve_uploads();
    // Windows follow the outputs that moved, and refit.
    state.fixup_windows();
    state.configure_lock_surfaces();
    state.refresh_output_heads();
    state.refresh_workspaces();
    state.queue_redraw();
    true
}

/// Unplug a virtual output.
pub fn remove_output(state: &mut Pila, name: &str) -> bool {
    let Some(Backend::Headless(data)) = &mut state.backend else {
        return false;
    };
    let Some(index) = data.outputs.iter().position(|o| o.output.name() == name) else {
        return false;
    };
    let removed = data.outputs.remove(index);
    state.outputs.monitors.remove(name);
    info!(name, "output disconnected");
    if let Some(global) = removed.global {
        state.retire_output(&removed.output, global);
    }
    // With the lid closed, the built-in screen comes back if that was the
    // last monitor (`Pila::lid_rule`), as on bare metal.
    if state.outputs.lid_closed {
        state.apply_outputs();
    }
    // Fewer outputs: the room for uploads and its limit too.
    state.reserve_uploads();
    state.refresh_output_heads();
    state.refresh_workspaces();
    state.queue_redraw();
    true
}

/// Replace a virtual output's modes (as a monitor rescan or nested resize can)
/// and notify wlr-output-management clients.
pub fn set_output_modes(state: &mut Pila, name: &str, modes: Vec<Mode>) -> bool {
    let Some(Backend::Headless(data)) = &mut state.backend else {
        return false;
    };
    let Some(o) = data.outputs.iter_mut().find(|o| o.output.name() == name) else {
        return false;
    };
    let Some(&first) = modes.first() else {
        return false;
    };
    o.modes = modes;
    if o.output
        .current_mode()
        .is_none_or(|cur| !o.modes.contains(&cur))
    {
        o.output.change_current_state(Some(first), None, None, None);
    }
    state.refresh_output_heads();
    state.queue_redraw();
    true
}

/// The mode `spec` asks for, as bare metal picks it (`ModeSpec::pick`), else
/// the output's own (the first, its preferred one).
fn pick_mode(modes: &[Mode], spec: Option<ModeSpec>) -> Mode {
    let sizes: Vec<_> = modes
        .iter()
        .map(|m| ((m.size.w, m.size.h), m.refresh))
        .collect();
    spec.and_then(|spec| spec.pick(&sizes, Some(0)))
        .map_or(modes[0], |i| modes[i])
}

/// Apply the config (and overrides) to every virtual output: enabled, mode,
/// scale, transform and position (else right of the previous ones). Never
/// leaves every output off. Whether it could (a test can ask it not to:
/// `fail_next_apply`).
pub fn apply_output_config(state: &mut Pila) -> bool {
    let Some(Backend::Headless(data)) = &mut state.backend else {
        return false;
    };
    if std::mem::take(&mut data.fail_next_apply) {
        return false;
    }
    let Some(Backend::Headless(data)) = &state.backend else {
        return false;
    };
    let configs: Vec<OutputConfig> = data
        .outputs
        .iter()
        .map(|o| state.effective_output_config(&o.output.name()))
        .collect();
    let any_on = configs.iter().any(OutputConfig::enabled);
    let places: Vec<_> = data
        .outputs
        .iter()
        .map(|o| (o.output.name(), o.output.current_location()))
        .collect();
    let kept = crate::output_management::output_to_keep(&places).filter(|_| !any_on);
    let display_handle = state.display_handle.clone();
    let loop_handle = state.loop_handle.clone();
    let Some(Backend::Headless(data)) = &mut state.backend else {
        return false;
    };
    let mut right_edge = 0;
    let mut placed = Vec::new();
    let mut off = Vec::new();
    let mut disabled = Vec::new();
    let mut order: Vec<_> = data.outputs.iter_mut().zip(&configs).enumerate().collect();
    // Else as they were plugged in.
    order.sort_by_key(|(_, (o, config))| {
        let x = o.output.current_location().x;
        placing_order(x, config.position.is_some(), o.enabled())
    });
    for (i, (o, config)) in order {
        // Never zero outputs: one stays on.
        let enabled = config.enabled() || kept == Some(i);
        let mode = pick_mode(&o.modes, config.mode);
        let scale = config.scale();
        let transform = config.transform.unwrap_or(Transform::Normal);
        let loc: Point<i32, smithay::utils::Logical> =
            config.position.unwrap_or((right_edge, 0)).into();
        // Left out: off, as at startup.
        o.adaptive_sync = o.vrr && config.adaptive_sync();
        if o.output.current_mode() != Some(mode) {
            info!(name = o.output.name(), mode = ?mode.size, refresh_mhz = mode.refresh, "output mode changed");
            o.texture = None;
            o.drawn = false;
        }
        o.output.change_current_state(
            Some(mode),
            Some(transform),
            Some(OutputScale::Fractional(scale)),
            Some(loc),
        );
        o.redraw_needed = true;
        if !enabled {
            // Dark, as bare metal clears its CRTC (or never set one up).
            o.set_power(false);
            // Enabled until now: it has a global.
            if let Some(global) = o.global.take() {
                o.drawn = false;
                crate::clients::retire_global(&display_handle, &loop_handle, global);
                info!(name = o.output.name(), "output disabled");
                disabled.push(o.output.clone());
            }
            off.push((o.output.clone(), loc));
            continue;
        }
        if !o.enabled() {
            o.global = Some(o.output.create_global::<Pila>(&display_handle));
            // Lit, as bare metal sets its CRTC up, whatever its power was.
            o.set_power(true);
            info!(name = o.output.name(), "output enabled");
        }
        let width = crate::scale::logical_width(&o.output, transform, scale);
        right_edge = right_edge.max(loc.x + width);
        placed.push((o.output.clone(), loc));
    }
    // As bare metal does: those turned on first, then the ones off gone, each
    // with the others where they were, then every place (again: the layout
    // may have shifted as one went, `Pila::fixup_windows`).
    for (output, loc) in &placed {
        if !state.space.outputs().any(|o| o == output) {
            state.space.map_output(output, *loc);
        }
    }
    for output in disabled {
        state.space.unmap_output(&output);
        state.output_removed(&output);
    }
    for (output, loc) in off.iter().chain(&placed) {
        output.change_current_state(None, None, None, Some(*loc));
    }
    for (output, loc) in placed {
        state.space.map_output(&output, loc);
        layer_map_for_output(&output).arrange();
    }
    if let Some((name, _)) = kept.and_then(|i| places.get(i)) {
        state.no_output_left_on(name);
    }
    true
}

fn render_all(state: &mut Pila) {
    let Some(Backend::Headless(data)) = &mut state.backend else {
        return;
    };
    data.timer = None;
    let now = Instant::now();
    // The outputs due now; the others asked for wait their turn.
    let due: Vec<bool> = data.outputs.iter().map(|o| o.due(now)).collect();
    let lock_pending = state.lock_pending();
    let mut locked_everywhere = true;
    // One scene for every output drawn in this pass, built once each one's
    // commit timers have applied; its cost counts in the first one's frame.
    let mut ready = Vec::new();
    for (index, due) in due.into_iter().enumerate() {
        if !due && !lock_pending {
            continue;
        }
        match prepare(state, index, lock_pending) {
            Ok(output) => ready.push((index, output)),
            Err(shown) => locked_everywhere &= shown,
        }
    }
    if !ready.is_empty() {
        let started = Instant::now();
        let input = state.frame_input();
        let mut scene_cpu = started.elapsed();
        for (index, (output, output_geo, prepare_cpu)) in ready {
            let cpu = prepare_cpu + std::mem::take(&mut scene_cpu);
            if !render_output(state, index, lock_pending, &input, output, output_geo, cpu) {
                locked_everywhere = false;
            }
        }
    }
    if lock_pending {
        if locked_everywhere {
            state.confirm_lock();
        } else {
            state.queue_redraw();
        }
    }
    if let Some(Backend::Headless(data)) = &mut state.backend {
        data.schedule();
    }
    check_redraws(state);
}

/// `PILA_HEADLESS_CHECK_INVARIANTS` (see the module docs): what's wrong
/// with the input state or the windows, if anything.
pub fn broken_invariant(state: &Pila) -> Option<String> {
    locked_input(state)
        .or_else(|| misplaced_window(state))
        .or_else(|| misstacked_window(state))
        .or_else(|| broken_input(state))
        .or_else(|| stale_power(state))
}

/// Frame pacing's flag of an output that's off (`output_power::is_off`)
/// says what the backend does (`Pila::output_off`).
fn stale_power(state: &Pila) -> Option<String> {
    state
        .space
        .outputs()
        .find(|o| crate::output_power::is_off(o) != state.output_off(o))
        .map(|o| format!("{}'s off flag disagrees with its backend", o.name()))
}

/// While locked, the keyboard and the pointer are on a lock surface or on
/// nothing.
fn locked_input(state: &Pila) -> Option<String> {
    if !state.is_locked() {
        return None;
    }
    let keyboard = state.keyboard_focus();
    let pointer = state
        .seat
        .get_pointer()
        .and_then(|p| p.current_focus())
        .and_then(|focus| {
            smithay::wayland::seat::WaylandFocus::wl_surface(&focus).map(|s| s.into_owned())
        });
    [("keyboard", keyboard), ("pointer", pointer)]
        .into_iter()
        .find_map(|(what, focus)| {
            let focus = focus?;
            (!state.is_lock_surface(&focus)).then(|| {
                format!("the {what} is on something other than the lock screen while locked")
            })
        })
}

/// Each window in one place: on screen, on another workspace, minimized or
/// unmapped; one ever focused (and still there) is in one of the first three.
fn misplaced_window(state: &Pila) -> Option<String> {
    use smithay::{desktop::Window, utils::IsAlive};
    let places = [
        ("on screen", state.space.elements().collect::<Vec<_>>()),
        (
            "on another workspace",
            state.workspaces.parked.iter().collect(),
        ),
        ("minimized", state.windows.minimized.iter().collect()),
        ("unmapped", state.windows.unmapped.iter().collect()),
    ];
    let mut seen: Vec<(&Window, &str)> = Vec::new();
    for (place, windows) in &places {
        for window in windows {
            if let Some((_, first)) = seen.iter().find(|(w, _)| w == window) {
                let name = crate::foreign_toplevel::app_id(window);
                return Some(format!("{name:?} is both {first} and {place}"));
            }
            seen.push((window, place));
        }
    }
    let mapped = |window: &Window| {
        places[..3]
            .iter()
            .any(|(_, windows)| windows.contains(&window))
    };
    state
        .windows
        .focus_history
        .iter()
        .find(|w| w.alive() && !mapped(w))
        .map(|w| {
            let name = crate::foreign_toplevel::app_id(w);
            format!("{name:?}, focused before, is nowhere (not on screen, parked or minimized)")
        })
}

/// The always-on-top windows above the others (below an active fullscreen
/// window on their output: `Pila::kept_on_top`), X11 menus
/// (`stacking::is_x11_menu`) above all (`Pila::keep_on_top`).
fn misstacked_window(state: &Pila) -> Option<String> {
    let mut menu_seen = false;
    let mut managed = Vec::new();
    for window in state.space.elements() {
        if crate::stacking::is_x11_menu(window) {
            menu_seen = true;
        } else if menu_seen {
            let name = crate::foreign_toplevel::app_id(window);
            return Some(format!("{name:?} is above an X11 menu"));
        } else {
            managed.push(window.clone());
        }
    }
    let top = state.kept_on_top(&managed);
    if managed.ends_with(&top) {
        return None;
    }
    let names = |windows: &[smithay::desktop::Window]| -> Vec<String> {
        windows
            .iter()
            .map(crate::foreign_toplevel::app_id)
            .collect()
    };
    Some(format!(
        "the windows kept on top aren't at the top as {:?} (back to front: {:?})",
        names(&top),
        names(&managed)
    ))
}

/// No popup grab outlives its popups, and the keyboard isn't left on a layer
/// surface that takes none.
fn broken_input(state: &Pila) -> Option<String> {
    use smithay::{
        desktop::{layer_map_for_output, PopupKind, PopupManager},
        wayland::{seat::WaylandFocus, shell::wlr_layer::KeyboardInteractivity},
    };
    // Popups open on windows (mapped, minimized or parked) and layer surfaces.
    let mut roots: Vec<_> = state
        .all_windows()
        .filter_map(|w| w.wl_surface().map(|s| s.into_owned()))
        .collect();
    for output in state.space.outputs() {
        let map = layer_map_for_output(output);
        roots.extend(map.layers().map(|l| l.wl_surface().clone()));
    }
    // Menus: an input method's candidate window keeps no grab.
    let popups = roots.iter().any(|root| {
        PopupManager::popups_for_surface(root).any(|(popup, _)| matches!(popup, PopupKind::Xdg(_)))
    });

    if state.pointer_popup_grab() && !popups {
        return Some("the pointer has a popup grab and no popup is left".into());
    }
    // An input method's keyboard grab isn't a menu's.
    let keyboard_grab = state.keyboard_popup_grab();
    if keyboard_grab && !popups {
        return Some("the keyboard has a popup grab and no popup is left".into());
    }
    let focus = state.keyboard_focus()?;
    let surface = focus.wl_surface()?;
    let (_, layer) = state.layer_for_surface(&surface)?;
    (layer.cached_state().keyboard_interactivity == KeyboardInteractivity::None).then(|| {
        format!(
            "the keyboard is on {:?}, a layer surface that takes none",
            layer.namespace()
        )
    })
}

/// `PILA_HEADLESS_CHECK_REDRAWS` (see the module docs): the outputs no
/// redraw was asked for have no damage, or one is asked for soon after.
fn check_redraws(state: &mut Pila) {
    let Some(Backend::Headless(data)) = &state.backend else {
        return;
    };
    // Redraws asked for and still on their way (`defer_redraws`) explain
    // what they'll draw.
    if !data.check_redraws
        || state.lock_pending()
        || state.animating()
        || state.animations_held()
        || state.deferred_redraw_idles > 0
    {
        return;
    }
    let now = Instant::now();
    let candidates: Vec<usize> = data
        .outputs
        .iter()
        .enumerate()
        .filter(|(_, o)| o.enabled() && o.power && o.drawn && !o.redraw_needed)
        .map(|(index, _)| index)
        .collect();
    if candidates.is_empty() {
        return;
    }
    let input = state.frame_input();
    let Pila {
        backend,
        blur,
        cursor_theme,
        space,
        ..
    } = state;
    let Some(Backend::Headless(data)) = backend else {
        return;
    };
    let HeadlessData {
        renderer, outputs, ..
    } = &mut **data;
    for index in candidates {
        let o = &mut outputs[index];
        let output = o.output.clone();
        let Some((tracker, suspect)) = &mut o.check else {
            continue;
        };
        if let Some(since) = *suspect {
            assert!(
                now.duration_since(since) < CHECK_GRACE,
                "output {} changed and no redraw was asked for it \
                 (PILA_HEADLESS_CHECK_REDRAWS; see redraw.rs)",
                output.name()
            );
            continue;
        }
        let Some(output_geo) = space.output_geometry(&output) else {
            continue;
        };
        let scale = crate::scale::output_scale(&output);
        let elements = render::frame_elements(
            renderer,
            blur,
            cursor_theme,
            &input,
            &output.name(),
            output_geo,
            scale,
            output_geo.to_f64().contains(input.pointer),
        );
        if let Ok((Some(damage), _)) = tracker.damage_output(1, &elements) {
            if !damage.is_empty() {
                warn!(
                    output = output.name(),
                    ?damage,
                    "damage no redraw was asked for"
                );
                *suspect = Some(now);
            }
        }
    }
}

/// An output to draw (its place, and the CPU time `prepare` took), or why
/// not: whether it shows the scene anyway (`render_output`'s answer).
type Prepared = Result<(Output, Rectangle<i32, smithay::utils::Logical>, Duration), bool>;

/// Whether output `index` is to be drawn (something changed, or a lock
/// waits); if so, its commit timers applied, so the scene built next has what
/// they unblocked.
fn prepare(state: &mut Pila, index: usize, lock_pending: bool) -> Prepared {
    let Some(Backend::Headless(data)) = &mut state.backend else {
        return Err(false);
    };
    let Some(o) = data.outputs.get_mut(index) else {
        return Err(false);
    };
    // An output that is off or asleep shows nothing, locked or not. What was
    // asked for it is dropped, as bare metal drops it for an output without a
    // CRTC: kept, it would bring the frame timer back at once, forever (its
    // last frame doesn't move on). Coming back asks for a redraw of its own
    // (`Pila::set_output_power`, `apply_outputs`).
    if !o.enabled() || !o.power {
        o.redraw_needed = false;
        return Err(true);
    }
    if !o.redraw_needed && !lock_pending {
        return Err(true);
    }
    let output = o.output.clone();
    let Some(output_geo) = state.space.output_geometry(&output) else {
        return Err(true);
    };
    let started = Instant::now();
    state.before_output_frame(&output);
    Ok((output, output_geo, started.elapsed()))
}

/// Draw output `index` from `input` (shared by the outputs of a pass), with
/// `cpu` already spent on it (`prepare`, the scene's share). Returns whether
/// the output now shows the scene (for a pending lock: a locked frame).
#[profiling::function]
fn render_output(
    state: &mut Pila,
    index: usize,
    lock_pending: bool,
    input: &crate::render::FrameInput,
    output: Output,
    output_geo: Rectangle<i32, smithay::utils::Logical>,
    cpu: Duration,
) -> bool {
    let now_instant = Instant::now();
    let started = now_instant.checked_sub(cpu).unwrap_or(now_instant);
    let scene = &input.scene;
    let scale = crate::scale::output_scale(&output);
    let pointer_here = output_geo.to_f64().contains(input.pointer);

    let Pila {
        backend,
        blur,
        cursor_theme,
        clock,
        ..
    } = state;
    let rendering_started = clock.now().into();
    let Some(Backend::Headless(data)) = backend else {
        return false;
    };
    let HeadlessData {
        renderer, outputs, ..
    } = &mut **data;
    let o = &mut outputs[index];
    o.redraw_needed = false;
    o.last_render = Some(Instant::now());
    o.rendered_at = Some(rendering_started);

    let Some(mode) = output.current_mode() else {
        return false;
    };
    if o.texture.is_none() {
        match Offscreen::<GlesTexture>::create_buffer(
            renderer,
            Fourcc::Abgr8888,
            (mode.size.w, mode.size.h).into(),
        ) {
            Ok(texture) => {
                o.texture = Some(texture);
                o.drawn = false;
            }
            Err(err) => {
                error!(?err, "failed to create the output's texture");
                return false;
            }
        }
    }
    #[expect(clippy::expect_used, reason = "created just above")]
    let texture = o.texture.as_mut().expect("created above");

    // Named cursors are left out unless magnified, as nested (the host
    // would draw them).
    let mut elements = render::frame_elements(
        renderer,
        blur,
        cursor_theme,
        input,
        &output.name(),
        output_geo,
        scale,
        pointer_here,
    );
    // The check's tracker follows what's drawn (`check_redraws`).
    if let Some((tracker, suspect)) = &mut o.check {
        let _ = tracker.damage_output(1, &elements);
        *suspect = None;
    }
    crate::debug_damage::add(&output, output_geo.size, scale, &mut elements);
    // The texture keeps the last frame: age 1, or 0 to draw it whole. A
    // frame confirming a lock keeps nothing of the unlocked screen.
    let age = if o.drawn && !lock_pending { 1 } else { 0 };
    let result = match renderer.bind(texture) {
        Ok(mut target) => o
            .damage_tracker
            .render_output(
                renderer,
                &mut target,
                age,
                &elements,
                render::clear_color(scene),
            )
            .map(|r| {
                // What the GPU drew, to measure its time (`frame_stats.rs`).
                let gpu = crate::frame_stats::GpuFrame::new(
                    &r.sync,
                    rendering_started,
                    clock.now().into(),
                );
                let _ = r.sync.wait();
                (r.damage.is_some(), r.states, gpu)
            })
            .map_err(|err| error!(?err, "render failed"))
            .ok(),
        Err(err) => {
            error!(?err, "failed to bind the output's texture");
            None
        }
    };
    let Some((damaged, states, gpu)) = result else {
        o.redraw_needed = true;
        return false;
    };
    o.drawn = true;
    let period = crate::frame_stats::refresh_period(&output);
    if damaged {
        o.frames += 1;
    } else {
        o.idle += 1;
    }
    let cursor_surface = input.cursor_wl_surface();
    state.hidden_frames_dirty |=
        frame::update_primary_outputs(scene, cursor_surface, &output, &states);
    if damaged {
        frame::presentation_feedback(scene, cursor_surface, &output, &states).presented(
            state.clock.now(),
            Refresh::fixed(period),
            0,
            wp_presentation_feedback::Kind::Vsync,
        );
        let frame = crate::frame_stats::Drawn {
            cpu: started.elapsed(),
            ..Default::default()
        };
        state.record_frame(&output, frame);
        if let Some(gpu) = gpu {
            state.watch_gpu(&output, gpu);
        }
    } else {
        state.record_idle_frame(&output, started.elapsed());
    }
    frame::send_frames(scene, cursor_surface, &output, state.clock.now().into());
    state.post_render(&output);
    scene.locked
}

// --- Injected input ---------------------------------------------------------

/// Input injected through the control socket.
#[derive(Debug)]
pub struct TestInput;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TestDevice;

impl Device for TestDevice {
    fn id(&self) -> String {
        "pila-test".into()
    }
    fn name(&self) -> String {
        "pila test input".into()
    }
    fn has_capability(&self, capability: DeviceCapability) -> bool {
        matches!(
            capability,
            DeviceCapability::Keyboard | DeviceCapability::Pointer | DeviceCapability::Gesture
        )
    }
    fn usb_id(&self) -> Option<(u32, u32)> {
        None
    }
    fn syspath(&self) -> Option<PathBuf> {
        None
    }
}

/// Input event times: microseconds of `CLOCK_MONOTONIC`, libinput's clock
/// and the one of the events pila makes up (`InputTime::now`).
pub fn event_time() -> u64 {
    InputTime::now().micros()
}

macro_rules! test_event {
    ($ty:ident) => {
        impl Event<TestInput> for $ty {
            fn time(&self) -> InputTime {
                InputTime::from_micros(self.time)
            }
            fn device(&self) -> TestDevice {
                TestDevice
            }
        }
    };
}

pub struct KeyEvent {
    pub time: u64,
    pub key: Keycode,
    pub state: KeyState,
}
test_event!(KeyEvent);
impl KeyboardKeyEvent<TestInput> for KeyEvent {
    fn key_code(&self) -> Keycode {
        self.key
    }
    fn state(&self) -> KeyState {
        self.state
    }
    fn count(&self) -> u32 {
        u32::from(self.state == KeyState::Pressed)
    }
}

pub struct MotionEvent {
    pub time: u64,
    pub delta: (f64, f64),
}
test_event!(MotionEvent);
impl PointerMotionEvent<TestInput> for MotionEvent {
    fn delta_x(&self) -> f64 {
        self.delta.0
    }
    fn delta_y(&self) -> f64 {
        self.delta.1
    }
    fn delta_x_unaccel(&self) -> f64 {
        self.delta.0
    }
    fn delta_y_unaccel(&self) -> f64 {
        self.delta.1
    }
}

pub struct ButtonEvent {
    pub time: u64,
    /// Linux input event code (BTN_LEFT = 0x110).
    pub button: u32,
    pub state: ButtonState,
}
test_event!(ButtonEvent);
impl PointerButtonEvent<TestInput> for ButtonEvent {
    fn button_code(&self) -> u32 {
        self.button
    }
    fn state(&self) -> ButtonState {
        self.state
    }
}

pub struct AxisEvent {
    pub time: u64,
    pub source: AxisSource,
    /// Horizontal, vertical: steps (v120 / 120) for a wheel, else pixels.
    pub amount: (f64, f64),
}
test_event!(AxisEvent);
impl PointerAxisEvent<TestInput> for AxisEvent {
    fn amount(&self, axis: smithay::backend::input::Axis) -> Option<f64> {
        let value = match axis {
            smithay::backend::input::Axis::Horizontal => self.amount.0,
            smithay::backend::input::Axis::Vertical => self.amount.1,
        };
        match self.source {
            AxisSource::Wheel | AxisSource::WheelTilt => Some(value * 15.0),
            _ => Some(value),
        }
    }
    fn amount_v120(&self, axis: smithay::backend::input::Axis) -> Option<f64> {
        let value = match axis {
            smithay::backend::input::Axis::Horizontal => self.amount.0,
            smithay::backend::input::Axis::Vertical => self.amount.1,
        };
        match self.source {
            AxisSource::Wheel | AxisSource::WheelTilt => Some(value * 120.0),
            _ => None,
        }
    }
    fn source(&self) -> AxisSource {
        self.source
    }
    fn relative_direction(&self, _: smithay::backend::input::Axis) -> AxisRelativeDirection {
        AxisRelativeDirection::Identical
    }
}

/// Every touchpad gesture event: begin (fingers), update (delta, scale,
/// rotation) and end (cancelled).
#[derive(Default)]
pub struct GestureEvent {
    pub time: u64,
    pub fingers: u32,
    pub delta: (f64, f64),
    pub scale: f64,
    pub rotation: f64,
    pub cancelled: bool,
}
test_event!(GestureEvent);
impl GestureBeginEvent<TestInput> for GestureEvent {
    fn fingers(&self) -> u32 {
        self.fingers
    }
}
impl GestureEndEvent<TestInput> for GestureEvent {
    fn cancelled(&self) -> bool {
        self.cancelled
    }
}
impl GestureSwipeUpdateEvent<TestInput> for GestureEvent {
    fn delta_x(&self) -> f64 {
        self.delta.0
    }
    fn delta_y(&self) -> f64 {
        self.delta.1
    }
}
impl GesturePinchUpdateEvent<TestInput> for GestureEvent {
    fn delta_x(&self) -> f64 {
        self.delta.0
    }
    fn delta_y(&self) -> f64 {
        self.delta.1
    }
    fn scale(&self) -> f64 {
        self.scale
    }
    fn rotation(&self) -> f64 {
        self.rotation
    }
}
impl GestureSwipeBeginEvent<TestInput> for GestureEvent {}
impl GestureSwipeEndEvent<TestInput> for GestureEvent {}
impl GesturePinchBeginEvent<TestInput> for GestureEvent {}
impl GesturePinchEndEvent<TestInput> for GestureEvent {}
impl GestureHoldBeginEvent<TestInput> for GestureEvent {}
impl GestureHoldEndEvent<TestInput> for GestureEvent {}

/// A laptop's lid (the control socket's `lid`).
pub struct SwitchEvent {
    pub time: u64,
    pub state: SwitchState,
}
test_event!(SwitchEvent);
impl SwitchToggleEvent<TestInput> for SwitchEvent {
    fn switch(&self) -> Option<Switch> {
        Some(Switch::Lid)
    }
    fn state(&self) -> SwitchState {
        self.state
    }
}

impl InputBackend for TestInput {
    type Device = TestDevice;
    type KeyboardKeyEvent = KeyEvent;
    type PointerAxisEvent = AxisEvent;
    type PointerButtonEvent = ButtonEvent;
    type PointerMotionEvent = MotionEvent;
    type PointerMotionAbsoluteEvent = UnusedEvent;
    type GestureSwipeBeginEvent = GestureEvent;
    type GestureSwipeUpdateEvent = GestureEvent;
    type GestureSwipeEndEvent = GestureEvent;
    type GesturePinchBeginEvent = GestureEvent;
    type GesturePinchUpdateEvent = GestureEvent;
    type GesturePinchEndEvent = GestureEvent;
    type GestureHoldBeginEvent = GestureEvent;
    type GestureHoldEndEvent = GestureEvent;
    type TouchDownEvent = UnusedEvent;
    type TouchUpEvent = UnusedEvent;
    type TouchMotionEvent = UnusedEvent;
    type TouchCancelEvent = UnusedEvent;
    type TouchFrameEvent = UnusedEvent;
    type TabletToolAxisEvent = UnusedEvent;
    type TabletToolProximityEvent = UnusedEvent;
    type TabletToolTipEvent = UnusedEvent;
    type TabletPadButtonEvent = UnusedEvent;
    type TabletPadRingEvent = UnusedEvent;
    type TabletPadStripEvent = UnusedEvent;
    type TabletToolButtonEvent = UnusedEvent;
    type SwitchToggleEvent = SwitchEvent;
    type SpecialEvent = ();
}

/// Whether a frame is scheduled or an output waits to be drawn.
pub fn redraw_pending(data: &HeadlessData) -> bool {
    data.timer.is_some()
        || data
            .outputs
            .iter()
            .any(|o| o.enabled() && o.power && o.redraw_needed)
}

/// Tell every window's surfaces the scanout feedback (`scanout`) or the
/// render one, as bare metal does as they go on and off a plane
/// (`frame::send_dmabuf_feedback`): the control socket's
/// `dmabuf_feedback`. An error without a render node.
pub fn set_surface_feedback(state: &mut Pila, scanout: bool) -> Result<(), String> {
    let Some(Backend::Headless(data)) = &state.backend else {
        return Err("not headless".into());
    };
    let Some((render, scanout_feedback)) = &data.feedbacks else {
        return Err("no render node".into());
    };
    let feedback = if scanout { scanout_feedback } else { render };
    for window in state.space.elements() {
        window.with_surfaces(|_, states| {
            if let Some(surface_feedback) = SurfaceDmabufFeedbackState::from_states(states) {
                surface_feedback.set_feedback(feedback);
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_specs_parse() {
        assert_eq!(
            parse_output_specs("A:800x600,B-2:1920x1080@144").unwrap(),
            vec![
                OutputSpec {
                    name: "A".into(),
                    size: (800, 600),
                    refresh_mhz: 60_000,
                    monitor: None,
                    vrr: true,
                },
                OutputSpec {
                    name: "B-2".into(),
                    size: (1920, 1080),
                    refresh_mhz: 144_000,
                    monitor: None,
                    vrr: true,
                },
            ]
        );
        let fixed = parse_output_spec("A:800x600@75/fixed=GSM/27GL 850").unwrap();
        assert_eq!((fixed.refresh_mhz, fixed.vrr), (75_000, false));
        assert!(parse_output_spec("A:800x600/vrr").is_err());
        assert!(parse_output_spec("A").is_err());
        // A refresh of no millihertz (or none at all) is an error.
        for bad in ["inf", "0.0001", "0"] {
            assert!(
                parse_output_spec(&format!("A:800x600@{bad}")).is_err(),
                "{bad}"
            );
        }
        let monitor = parse_output_spec("A:800x600=GSM/27GL 850/ABC")
            .unwrap()
            .monitor;
        assert_eq!(
            monitor,
            Some(Monitor {
                make: "GSM".into(),
                model: "27GL 850".into(),
                serial: Some("ABC".into()),
            })
        );
        let monitor = parse_output_spec("A:800x600=GSM/27GL").unwrap().monitor;
        assert_eq!(monitor.unwrap().serial, None);
        assert!(parse_output_spec("A:800x600=GSM").is_err());
        assert!(parse_output_spec(":800x600").is_err());
        assert!(parse_output_spec("A:800").is_err());
        assert!(parse_output_spec("A:0x600").is_err());
        assert!(parse_output_spec("A:800x600@0").is_err());
    }
}
