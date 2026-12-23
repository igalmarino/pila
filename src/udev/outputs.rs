//! Monitors: connectors found and lost, outputs set up, enabled and disabled,
//! `[[output]]` applied.

use super::*;

use smithay::reexports::drm::control::Device as ControlDevice;
use smithay::reexports::wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags;
use smithay_drm_extras::drm_scanner::{CrtcMapper, SimpleCrtcMapper};

/// The mode `config` asks for among a connector's `modes`, else its
/// preferred mode, else its first, progressive ones over interlaced ones
/// (`pick_index`).
pub(super) fn pick_mode(name: &str, modes: &[DrmMode], config: &OutputConfig) -> Option<DrmMode> {
    let keys: Vec<ModeKey> = modes.iter().map(ModeKey::from).collect();
    let preferred = modes
        .iter()
        .position(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED));
    let picked = pick_index(name, &keys, preferred, config.mode)?;
    modes.get(picked).copied()
}

/// How far above an interlaced mode's refresh a progressive mode of its
/// size may be and still stand in for it (`progressive_stand_in`): the
/// 60 Hz of one timing and the 59.94 Hz of the other.
const STAND_IN_SLACK_MHZ: i32 = 100;

/// `pick_mode` on what it compares of the modes (`ModeKey`), `preferred`
/// being the one the monitor marks so. Progressive modes come first: some
/// TVs mark an interlaced one preferred (1080i before 1080p), which some
/// drivers refuse and which flickers where they don't, and a mode spec
/// says nothing of interlacing. So the preferred mode, if interlaced, gives
/// way to the progressive one of its size (`progressive_stand_in`), the one
/// `spec` asks for is looked for among progressive modes first, and with
/// neither the first progressive mode is taken.
pub(super) fn pick_index(
    name: &str,
    modes: &[ModeKey],
    preferred: Option<usize>,
    spec: Option<crate::config::ModeSpec>,
) -> Option<usize> {
    let preferred = preferred
        .filter(|&i| i < modes.len())
        .map(|i| progressive_stand_in(i, modes).unwrap_or(i));
    let progressive: Vec<usize> = (0..modes.len()).filter(|&i| !modes[i].interlaced).collect();
    let configured = spec.and_then(|spec| {
        let sizes = |among: &[usize]| -> Vec<((i32, i32), i32)> {
            among
                .iter()
                .map(|&i| ((modes[i].w, modes[i].h), modes[i].refresh_mhz))
                .collect()
        };
        let in_progressive = preferred.and_then(|p| progressive.iter().position(|&i| i == p));
        let all: Vec<usize> = (0..modes.len()).collect();
        let picked = spec
            .pick(&sizes(&progressive), in_progressive)
            .map(|j| progressive[j])
            .or_else(|| spec.pick(&sizes(&all), preferred));
        if picked.is_none() {
            warn!(
                name,
                ?spec,
                "the monitor has no such mode; using its preferred one"
            );
        }
        picked
    });
    configured
        .or(preferred)
        .or_else(|| progressive.first().copied())
        .or_else(|| (!modes.is_empty()).then_some(0))
}

/// For the interlaced mode `i`, the progressive one of its size to use
/// instead: the fastest no faster than it (1080p60 for 1080i60). `None` if
/// `i` is progressive, or its size has no progressive mode.
fn progressive_stand_in(i: usize, modes: &[ModeKey]) -> Option<usize> {
    let asked = modes.get(i).filter(|m| m.interlaced)?;
    (0..modes.len())
        .filter(|&j| {
            let m = &modes[j];
            !m.interlaced
                && (m.w, m.h) == (asked.w, asked.h)
                && m.refresh_mhz <= asked.refresh_mhz + STAND_IN_SLACK_MHZ
        })
        .max_by_key(|&j| modes[j].refresh_mhz)
}

/// How many modes `initialize_with_fallback` tries, the one asked for
/// included: each failure costs test commits, paid when a monitor comes on.
const MAX_MODE_ATTEMPTS: usize = 8;

/// What `fallback_order` compares of a mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ModeKey {
    w: i32,
    h: i32,
    refresh_mhz: i32,
    interlaced: bool,
}

impl From<&DrmMode> for ModeKey {
    fn from(mode: &DrmMode) -> Self {
        let wl = WlMode::from(*mode);
        Self {
            w: wl.size.w,
            h: wl.size.h,
            refresh_mhz: wl.refresh,
            interlaced: mode.flags().contains(ModeFlags::INTERLACE),
        }
    }
}

impl ModeKey {
    fn area(&self) -> i64 {
        i64::from(self.w) * i64::from(self.h)
    }
}

/// The modes to try, as indices into `modes`, when `first` may not come
/// on (typically: two monitors beyond a dock's bandwidth): `first`, then the
/// same size at lower refresh rates, then smaller sizes, largest first,
/// each from its highest refresh rate down. Never one asking more than
/// `first`, nor an interlaced one or a duplicate; at most
/// `MAX_MODE_ATTEMPTS`. After an interlaced `first`, which the driver may
/// not do at all, the progressive modes of its size at its refresh come
/// first too (1080p60 after 1080i60; Smithay gives both 60 Hz).
pub(super) fn fallback_order(first: usize, modes: &[ModeKey]) -> Vec<usize> {
    let Some(asked) = modes.get(first) else {
        return Vec::new();
    };
    let lighter = |m: &ModeKey| {
        let same_size = (m.w, m.h) == (asked.w, asked.h);
        let slower = m.refresh_mhz < asked.refresh_mhz
            || (asked.interlaced && m.refresh_mhz <= asked.refresh_mhz + STAND_IN_SLACK_MHZ);
        !m.interlaced && ((same_size && slower) || (!same_size && m.area() < asked.area()))
    };
    let mut rest: Vec<usize> = (0..modes.len()).filter(|&i| lighter(&modes[i])).collect();
    rest.sort_by_key(|&i| {
        let m = &modes[i];
        (
            std::cmp::Reverse(m.area()),
            std::cmp::Reverse(m.refresh_mhz),
        )
    });
    let mut order = vec![first];
    for i in rest {
        if !order.iter().any(|&j| modes[j] == modes[i]) {
            order.push(i);
        }
    }
    order.truncate(MAX_MODE_ATTEMPTS);
    order
}

/// The modes to try, as indices into `modes`, after one asked for that
/// isn't among them (the connector's modes changed since: a link retrained
/// at a lower rate drops the modes it can't carry): a listed one of its size
/// and refresh with its fallbacks, else the lighter ones, as
/// `fallback_order` would order them.
pub(super) fn fallback_for_unlisted(asked: ModeKey, modes: &[ModeKey]) -> Vec<usize> {
    if let Some(same) = modes.iter().position(|m| *m == asked) {
        return fallback_order(same, modes);
    }
    let mut keys = vec![asked];
    keys.extend_from_slice(modes);
    fallback_order(0, &keys)
        .into_iter()
        .skip(1)
        .map(|i| i - 1)
        .collect()
}

/// Set `surface`'s CRTC up with its mode or, if that fails, with the first
/// of its `fallback_order` that works, which then becomes its mode (and its
/// `Output`'s). `None` if none did.
pub(super) fn initialize_with_fallback<R, E>(
    drm: &mut PilaDrmOutputManager,
    renderer: &mut R,
    crtc: crtc::Handle,
    surface: &mut OutputSurface,
) -> Option<PilaDrmOutput>
where
    R: smithay::backend::renderer::Renderer
        + smithay::backend::renderer::Bind<smithay::backend::allocator::dmabuf::Dmabuf>,
    R::TextureId: smithay::backend::renderer::Texture + 'static,
    R::Error: Send + Sync + 'static,
    E: smithay::backend::renderer::element::RenderElement<R>,
{
    let name = surface.output.name();
    let keys: Vec<ModeKey> = surface.modes.iter().map(ModeKey::from).collect();
    let candidates: Vec<DrmMode> = match surface.modes.iter().position(|m| *m == surface.mode) {
        Some(first) => fallback_order(first, &keys)
            .into_iter()
            .map(|i| surface.modes[i])
            .collect(),
        // Tried as it is first: the kernel may still take it.
        None => std::iter::once(surface.mode)
            .chain(
                fallback_for_unlisted(ModeKey::from(&surface.mode), &keys)
                    .into_iter()
                    .map(|i| surface.modes[i])
                    .filter(|mode| *mode != surface.mode),
            )
            .take(MAX_MODE_ATTEMPTS)
            .collect(),
    };
    let describe = |mode: &DrmMode| {
        let wl = WlMode::from(*mode);
        format!(
            "{}x{}@{:.3}",
            wl.size.w,
            wl.size.h,
            wl.refresh as f64 / 1000.0
        )
    };
    for mode in &candidates {
        let planes = drm.device().planes(&crtc).ok();
        match drm.lock().initialize_output::<R, E>(
            crtc,
            *mode,
            &[surface.connector],
            &surface.output,
            planes,
            renderer,
            &DrmOutputRenderElements::default(),
        ) {
            Ok(drm_output) => {
                if *mode != surface.mode {
                    warn!(
                        name,
                        asked = describe(&surface.mode),
                        using = describe(mode),
                        "the mode asked for didn't come on; using a lighter one"
                    );
                    surface.mode = *mode;
                    surface.output.change_current_state(
                        Some(WlMode::from(*mode)),
                        None,
                        None,
                        None,
                    );
                }
                return Some(drm_output);
            }
            Err(err) => warn!(name, mode = describe(mode), ?err, "failed to set up output"),
        }
    }
    let tried: Vec<String> = candidates.iter().map(describe).collect();
    warn!(name, ?tried, "no mode came on: the output stays off");
    None
}

/// `initialize_with_fallback` with the renderer the outputs of the GPU
/// `render_node` are set up with (`setup_renderer`). `None` if none can be
/// lent or no mode came on.
pub(super) fn initialize_on(
    drm: &mut PilaDrmOutputManager,
    gpus: &mut GpuManager<GpuApi>,
    primary: &DrmNode,
    render_node: &DrmNode,
    crtc: crtc::Handle,
    surface: &mut OutputSurface,
) -> Option<PilaDrmOutput> {
    match setup_renderer(gpus, primary, render_node)? {
        OutputRenderer::Primary(mut renderer) => {
            initialize_with_fallback::<_, PilaRenderElement>(drm, renderer.as_mut(), crtc, surface)
        }
        OutputRenderer::Secondary(mut renderer) => initialize_with_fallback::<
            _,
            secondary::PrimaryGpuElement,
        >(drm, &mut renderer, crtc, surface),
    }
}

/// `attempt` each of `items` in order, then once more (`again`) those that
/// failed, if another worked meanwhile: a mode change that only fits once
/// another output's went first (on a link two outputs share, one going up
/// while the other goes down) works then, whatever their order. The items
/// that failed for good, with their last error.
pub(super) fn with_retry_after_others<T: Copy, E>(
    items: &[T],
    mut attempt: impl FnMut(T, bool) -> Result<(), E>,
) -> Vec<(T, E)> {
    let failed: Vec<(T, E)> = items
        .iter()
        .filter_map(|&item| attempt(item, false).err().map(|err| (item, err)))
        .collect();
    if failed.len() == items.len() {
        // Nothing changed that could make room.
        return failed;
    }
    failed
        .into_iter()
        .filter_map(|(item, _)| attempt(item, true).err().map(|err| (item, err)))
        .collect()
}

/// Re-apply `[[output]]` (mode, scale, position) to the connected outputs
/// after the config changed. Outputs keep their left-to-right order
/// (`output_management::placing_order`); those
/// without a position go right of the ones placed before them. Whether every
/// output could be set up as asked.
pub fn apply_output_config(state: &mut Pila) -> bool {
    let mut applied = true;
    let Some(Backend::Udev(data)) = &state.backend else {
        return false;
    };
    let mut configs: Vec<(OutputId, OutputConfig)> = data
        .outputs
        .iter()
        .map(|(id, s)| (*id, state.effective_output_config(&s.output.name())))
        .collect();
    configs.sort_by_cached_key(|(id, config)| {
        let surface = &data.outputs[id];
        let x = surface.output.current_location().x;
        let place = placing_order(x, config.position.is_some(), surface.enabled());
        // Else by name: the map's own order is another each time.
        (place, surface.output.name())
    });

    // Enabling and disabling first: they change what the space holds. Never
    // none on: with every output off in the config, one stays on
    // (`output_to_keep`), and one isn't turned off while no other is on
    // (those it turns on failed); the user is told (`Pila::no_output_left_on`).
    let any_on = configs.iter().any(|(_, c)| c.enabled());
    let places: Vec<_> = configs
        .iter()
        .map(|(id, _)| {
            let output = &data.outputs[id].output;
            (output.name(), output.current_location())
        })
        .collect();
    let first = crate::output_management::output_to_keep(&places)
        .map(|i| configs[i].0)
        .filter(|_| !any_on);
    let wanted_on = |id: &OutputId, config: &OutputConfig| config.enabled() || Some(*id) == first;
    for (id, config) in &configs {
        if wanted_on(id, config) {
            applied &= enable_output(state, *id);
        }
    }
    let mut kept = first;
    for (id, config) in &configs {
        if wanted_on(id, config) {
            continue;
        }
        let Some(Backend::Udev(data)) = &state.backend else {
            return false;
        };
        let other_on = data
            .outputs
            .iter()
            .any(|(other, s)| other != id && s.enabled());
        if other_on || !data.outputs.get(id).is_some_and(|s| s.enabled()) {
            disable_output(state, *id);
        } else {
            kept = Some(*id);
        }
    }
    if let Some(id) = kept {
        let Some(Backend::Udev(data)) = &state.backend else {
            return false;
        };
        if let Some(name) = data.outputs.get(&id).map(|s| s.output.name()) {
            state.no_output_left_on(&name);
        }
    }

    let Some(Backend::Udev(data)) = &mut state.backend else {
        return false;
    };
    let UdevData {
        outputs,
        devices,
        gpus,
        primary,
        ..
    } = &mut **data;
    // Modes first, then places, which their sizes decide. One that fails
    // is tried again after the others: on a link two outputs share, one
    // going up may only fit once the other went down.
    let wanted: Vec<(OutputId, DrmMode)> = configs
        .iter()
        .filter_map(|(id, config)| {
            let surface = outputs.get(id)?;
            let mode = pick_mode(&surface.output.name(), &surface.modes, config)?;
            (surface.output.current_mode() != Some(WlMode::from(mode))).then_some((*id, mode))
        })
        .collect();
    let mut remodeled: Vec<OutputId> = Vec::new();
    let failed = with_retry_after_others(&wanted, |(id, mode), again| {
        let Some(surface) = outputs.get_mut(&id) else {
            return Ok::<(), String>(());
        };
        let name = surface.output.name();
        let wl_mode = WlMode::from(mode);
        // Powered off: the mode is set when the CRTC comes back.
        let result = match (&surface.drm_output, devices.get_mut(&id.node)) {
            (
                Some(_),
                Some(GpuDevice {
                    drm, render_node, ..
                }),
            ) => match setup_renderer(gpus, primary, render_node) {
                Some(OutputRenderer::Primary(mut renderer)) => drm
                    .lock()
                    .use_mode(
                        &id.crtc,
                        mode,
                        renderer.as_mut(),
                        &DrmOutputRenderElements::<_, PilaRenderElement>::default(),
                    )
                    .map_err(|err| format!("{err:?}")),
                Some(OutputRenderer::Secondary(mut renderer)) => drm
                    .lock()
                    .use_mode(
                        &id.crtc,
                        mode,
                        &mut renderer,
                        &DrmOutputRenderElements::<_, secondary::PrimaryGpuElement>::default(),
                    )
                    .map_err(|err| format!("{err:?}")),
                None => Err("no renderer".to_string()),
            },
            (Some(_), None) => Err("no DRM device".to_string()),
            (None, _) => Ok(()),
        };
        result?;
        let on = surface.drm_output.is_some();
        surface.mode = mode;
        surface
            .output
            .change_current_state(Some(wl_mode), None, None, None);
        info!(
            name,
            mode = ?wl_mode.size,
            refresh_mhz = wl_mode.refresh,
            after_the_others = again,
            "output mode changed"
        );
        // The CRTC is set up again: its state starts over
        // (`CrtcState::remodeled`). Powered off, the mode waits, and the
        // gamma with it.
        if on {
            surface.crtc_state = surface.crtc_state.remodeled(std::time::Instant::now());
            remodeled.push(id);
        }
        Ok(())
    });
    for ((id, _), err) in failed {
        let name = outputs.get(&id).map(|s| s.output.name());
        warn!(name, err, "failed to change the output mode");
        applied = false;
    }

    let mut placed: Vec<(Output, Point<i32, Logical>)> = Vec::new();
    let mut vrr: Vec<(OutputId, bool)> = Vec::new();
    let mut right_edge = 0;
    for (id, config) in &configs {
        let id = *id;
        #[expect(
            clippy::expect_used,
            reason = "the configs are made from these outputs"
        )]
        let surface = outputs.get_mut(&id).expect("listed above");
        let scale = config.scale();
        let transform = config.transform.unwrap_or(surface.panel_transform);
        surface.output.change_current_state(
            None,
            Some(transform),
            Some(OutputScale::Fractional(scale)),
            None,
        );
        let loc: Point<i32, Logical> = config.position.unwrap_or((right_edge, 0)).into();
        surface
            .output
            .change_current_state(None, None, None, Some(loc));
        // Rotated a quarter turn, width and height swap.
        let width = crate::scale::logical_width(&surface.output, transform, scale);
        // Left out of the config, it goes off.
        vrr.push((id, config.adaptive_sync()));
        if !surface.enabled() {
            continue;
        }
        right_edge = right_edge.max(loc.x + width);
        surface.needs_redraw();
        placed.push((surface.output.clone(), loc));
    }
    for id in remodeled {
        data.reapply_gamma(id);
    }
    for (id, on) in vrr {
        set_vrr(data, id, on);
    }
    for (output, loc) in placed {
        state.space.map_output(&output, loc);
    }
    applied
}

/// The GPUs udev said changed (`UdevEvent::Changed`) since their connectors
/// were last scanned, by node: scanned once, from an idle callback, however
/// many events came (`scan_pending`).
#[derive(Debug)]
pub(super) struct PendingScans<N> {
    nodes: Vec<N>,
    events: u32,
}

impl<N> Default for PendingScans<N> {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            events: 0,
        }
    }
}

impl<N: Copy + PartialEq> PendingScans<N> {
    /// A change event of `node`'s: whether the scan is to be scheduled
    /// (none was since the last).
    pub fn mark(&mut self, node: N) -> bool {
        let first = self.nodes.is_empty();
        if !self.nodes.contains(&node) {
            self.nodes.push(node);
        }
        self.events = self.events.saturating_add(1);
        first
    }

    /// What to scan now, and for how many events: the one GPU marked
    /// (`Some`), or every GPU (`None`) when more than one was. `None` if
    /// none was.
    pub fn take(&mut self) -> Option<(Option<N>, u32)> {
        let events = std::mem::take(&mut self.events);
        match std::mem::take(&mut self.nodes).as_slice() {
            [] => None,
            [one] => Some((Some(*one), events)),
            _ => Some((None, events)),
        }
    }
}

/// The scan the udev change events read in this loop iteration asked for
/// (`PendingScans`), from the idle callback they scheduled.
pub(super) fn scan_pending(state: &mut Pila) {
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    let Some((only, events)) = data.pending_scans.take() else {
        return;
    };
    if events > 1 {
        debug!(
            target: "pila::frames",
            gpu = only.map(|node| node.to_string()),
            events,
            "udev change events, one connector scan"
        );
    }
    scan_connectors(state, only);
}

/// Set up newly connected monitors and drop disconnected ones, on the GPU
/// `only` or on every GPU; then, with all of them seen, retrain bad links
/// and keep a screen on.
///
/// It runs on the event loop after udev change events of a GPU, and the
/// kernel probes every connector for it (an EDID read over DDC for each
/// monitor), which some drivers send in bursts: those read in one loop
/// iteration (the ones that came during the last scan included) make one
/// scan (`PendingScans`, `scan_pending`). Its time is logged
/// (`pila::frames`, `connector scan`), the probe's apart.
pub(super) fn scan_connectors(state: &mut Pila, only: Option<DrmNode>) {
    let started = std::time::Instant::now();
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    let nodes: Vec<DrmNode> = data
        .devices
        .keys()
        .copied()
        .filter(|node| only.is_none_or(|only| only == *node))
        .collect();
    let mut probe = Duration::ZERO;
    let mut connectors = 0;
    for node in nodes {
        let (took, count) = scan_device(state, node);
        probe += took;
        connectors += count;
    }
    retrain_bad_links(state);
    // With the lid closed, a monitor that came or went turns the built-in
    // screen off or back on (`Pila::lid_rule`).
    if state.outputs.lid_closed {
        state.apply_outputs();
    }
    // Once every new output is set up (or failed to be).
    keep_a_screen_on(state);
    // And the room for uploads, once for the outputs that came and went.
    state.reserve_uploads();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    debug!(
        target: "pila::frames",
        gpu = only.map(|node| node.to_string()),
        connectors,
        probe_ms = ms(probe),
        total_ms = ms(started.elapsed()),
        "connector scan"
    );
}

/// Connectors connected and disconnected on one GPU. The time the kernel
/// took to probe its connectors, and how many it has.
fn scan_device(state: &mut Pila, node: DrmNode) -> (Duration, usize) {
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return Default::default();
    };
    let Some(GpuDevice { drm, scanner, .. }) = data.devices.get_mut(&node) else {
        return Default::default();
    };
    let started = std::time::Instant::now();
    let scanned = scanner.scan_connectors(drm.device());
    let probe = started.elapsed();
    let connectors = scanner.connectors().len();
    let events = match scanned {
        Ok(result) => result.into_iter().collect::<Vec<_>>(),
        Err(err) => {
            warn!(?err, "failed to scan connectors");
            return (probe, connectors);
        }
    };
    for event in events {
        match event {
            DrmScanEvent::Connected {
                connector,
                crtc: Some(crtc),
            } => connector_connected(state, connector, OutputId { node, crtc }),
            DrmScanEvent::Disconnected {
                crtc: Some(crtc), ..
            } => connector_disconnected(state, OutputId { node, crtc }),
            // Modes that changed on a connector that stayed connected:
            // `rescan_connected` looks at each of those below, its EDID
            // too, which the scanner doesn't compare.
            DrmScanEvent::Changed { .. } => {}
            DrmScanEvent::Connected {
                connector,
                crtc: None,
            } => connected_without_crtc(state, node, &connector),
            // It had no CRTC, so no output either.
            DrmScanEvent::Disconnected { crtc: None, .. } => {}
        }
    }
    rescan_connected(state, node);
    (probe, connectors)
}

/// What a connector scan found on a connector that stayed connected, of
/// which the scanner reports only modes that changed, not another monitor
/// (`rescanned`).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Rescan {
    /// Nothing that matters changed.
    Same,
    /// Its modes changed, the current one still among them: the list is
    /// taken (display tools see it).
    Modes,
    /// Another monitor (a KVM switch, a dock), or the current mode is gone:
    /// the output is set up again, as if unplugged and plugged.
    SetUpAgain,
}

/// What changed on a connector that stayed connected, from what Pila keeps
/// of it (`stored_monitor`, from its EDID; `stored_modes`, `current`) and
/// what the scan read (`scanned_monitor`, `scanned_modes`). No modes, or an
/// EDID that couldn't be read, is taken as a moment of the switch, not as
/// a change: the output isn't touched for it. Without the EDID the modes
/// are the kernel's fallback ones (1024x768 and below), not the monitor's.
pub(super) fn rescanned<M: PartialEq>(
    stored_monitor: Option<&Monitor>,
    stored_modes: &[M],
    current: &M,
    scanned_monitor: Option<&Monitor>,
    scanned_modes: &[M],
) -> Rescan {
    let Some(scanned_monitor) = scanned_monitor else {
        return Rescan::Same;
    };
    if scanned_modes.is_empty() {
        return Rescan::Same;
    }
    if Some(scanned_monitor) != stored_monitor {
        return Rescan::SetUpAgain;
    }
    if scanned_modes == stored_modes {
        Rescan::Same
    } else if scanned_modes.contains(current) {
        Rescan::Modes
    } else {
        Rescan::SetUpAgain
    }
}

/// The connectors of `node` that stayed connected, which the scanner
/// reports only for a change of modes (`DrmScanEvent::Changed`): one
/// connected with no modes then (no output was made) gets its output once
/// it lists some; one whose monitor or modes changed (`rescanned`) has them
/// taken, or its output set up again.
/// Outputs with a bad link are left to `retrain_bad_links`, which reads
/// their modes again itself; with the session away nothing can be set up
/// (the scan at `ActivateSession` sees it all).
fn rescan_connected(state: &mut Pila, node: DrmNode) {
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    if !data.session.is_active() {
        return;
    }
    let Some(device) = data.devices.get(&node) else {
        return;
    };
    // The scan just probed them: modes and EDID are fresh.
    let connected: Vec<(connector::Info, crtc::Handle)> = device
        .scanner
        .crtcs()
        .filter(|(info, _)| info.state() == connector::State::Connected)
        .map(|(info, crtc)| (info.clone(), crtc))
        .collect();
    for (info, crtc) in connected {
        let id = OutputId { node, crtc };
        let Some(Backend::Udev(data)) = &state.backend else {
            return;
        };
        let Some(device) = data.devices.get(&node) else {
            return;
        };
        let Some(surface) = data.outputs.get(&id) else {
            // Skipped when it connected: it had no modes, or no CRTC (one
            // was freed since, `DesktopCrtcMapper`).
            if !info.modes().is_empty() && !is_non_desktop(&device.drm, &info) {
                info!(
                    name = connector_name(&info),
                    modes = info.modes().len(),
                    "a connector without an output (no modes or no CRTC then) gets one now"
                );
                connector_connected(state, info, id);
            }
            continue;
        };
        if surface.connector != info.handle()
            || link_status(&device.drm, info.handle()).is_some_and(|(_, v)| v == LINK_STATUS_BAD)
        {
            continue;
        }
        let name = surface.output.name();
        let scanned = read_monitor(&device.drm, &info);
        let change = rescanned(
            state.outputs.monitors.get(&name),
            &surface.modes,
            &surface.mode,
            scanned.as_ref(),
            info.modes(),
        );
        match change {
            Rescan::Same => {}
            Rescan::Modes => {
                info!(
                    name,
                    modes = info.modes().len(),
                    "the monitor's modes changed"
                );
                if let Some(Backend::Udev(data)) = &mut state.backend {
                    if let Some(surface) = data.outputs.get_mut(&id) {
                        surface.modes = info.modes().to_vec();
                    }
                }
                state.refresh_output_heads();
            }
            Rescan::SetUpAgain => {
                info!(
                    name,
                    monitor = ?scanned,
                    "another monitor, or its mode gone: setting the output up again"
                );
                // Reconnecting right away below: don't turn a disabled screen
                // back on in between (`scan_connectors` runs `keep_a_screen_on`
                // once every output is set up).
                disconnect_connector(state, id, false);
                connector_connected(state, info, id);
            }
        }
    }
}

/// `link-status` values (`drm_mode.h`).
const LINK_STATUS_GOOD: u64 = 0;
const LINK_STATUS_BAD: u64 = 1;

/// The connector's `link-status` property and its value, if it has one.
fn link_status(
    drm: &PilaDrmOutputManager,
    connector: connector::Handle,
) -> Option<(property::Handle, u64)> {
    let device = drm.device();
    let props = device.get_properties(connector).ok()?;
    props.into_iter().find_map(|(handle, value)| {
        let info = device.get_property(handle).ok()?;
        (info.name().to_str() == Ok("link-status")).then_some((handle, value))
    })
}

/// Outputs whose link the kernel marked bad (DisplayPort link training
/// failed, typically after a resume or through a dock) show nothing until
/// the compositor sets them up again: it sends a hotplug event and waits.
/// Checked after every connector scan with the session active (on another
/// VT nothing could be set up: the scan at `ActivateSession` checks again).
/// The connector's modes are read again first, since the kernel drops those
/// the link can no longer carry. With the mode still listed, on an atomic
/// device the property is set back to good, which makes the kernel set that
/// mode again; otherwise, or if that fails, the output is turned off and on,
/// falling back to a lighter mode if it must (`initialize_with_fallback`),
/// and what's on it is fitted to the new mode.
fn retrain_bad_links(state: &mut Pila) {
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    if !data.session.is_active() {
        return;
    }
    let bad: Vec<(OutputId, Output, property::Handle)> = data
        .outputs
        .iter()
        .filter(|(_, s)| s.enabled() && s.drm_output.is_some())
        .filter_map(|(id, s)| {
            let (prop, value) = link_status(&data.devices.get(&id.node)?.drm, s.connector)?;
            (value == LINK_STATUS_BAD).then(|| (*id, s.output.clone(), prop))
        })
        .collect();
    // Nothing to set up again (every hotplug scan comes here): no redraw.
    if bad.is_empty() {
        return;
    }
    let mut refit = false;
    let mut stayed_off = Vec::new();
    for (id, output, prop) in bad {
        let name = output.name();
        warn!(name, "the monitor's link went bad: setting it up again");
        let connector = data.outputs[&id].connector;
        let Some(device) = data.drm_device(id) else {
            continue;
        };
        let modes = device
            .get_connector(connector, false)
            .map(|info| info.modes().to_vec())
            .unwrap_or_default();
        let Some(surface) = data.outputs.get_mut(&id) else {
            continue;
        };
        if !modes.is_empty() && modes != surface.modes {
            info!(name, modes = modes.len(), "the monitor's modes changed");
            surface.modes = modes;
        }
        let listed = surface.modes.contains(&surface.mode);
        let mode_before = output.current_mode();
        let Some(device) = data.drm_device(id) else {
            continue;
        };
        let retrained = listed && device.is_atomic() && {
            let mut request = AtomicModeReq::new();
            request.add_property(
                connector,
                prop,
                property::Value::UnsignedRange(LINK_STATUS_GOOD),
            );
            match device.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, request) {
                Ok(()) => true,
                Err(err) => {
                    warn!(name, ?err, "couldn't set the link back to good");
                    false
                }
            }
        };
        if !retrained {
            if !data.set_output_power(&output, false) {
                warn!(name, "couldn't set the output up again");
                continue;
            }
            if !data.set_output_power(&output, true) {
                // Off now, as power clients must be told; input or
                // `power-on-monitors` tries again (`wake_monitors`).
                warn!(
                    name,
                    "couldn't turn the output back on: it stays off until input"
                );
                stayed_off.push(output);
                continue;
            }
        }
        refit |= output.current_mode() != mode_before;
        // A frame in flight still gets its vblank (`frame_finish`).
        if let Some(surface) = data.outputs.get_mut(&id) {
            surface.needs_redraw();
        }
        info!(name, "link set up again");
    }
    // `scan_pending` runs from an idle callback: `state.queue_redraw()` also
    // pings `Pila::wake` so the newly queued render idle runs immediately.
    state.queue_redraw();
    // On a lighter mode: windows, panels and lock surfaces follow it.
    if refit {
        state.fit_to_outputs();
    }
    for output in stayed_off {
        // Off already: this tells the power clients and IPC.
        state.set_output_power(&output, false);
        state.outputs.off_until_input.push(output.name());
    }
}

/// `name` for the output `id`, unless an output of another GPU has it (both
/// may have a `DP-1`): then `free_name`'s.
pub(super) fn unique_name(data: &UdevData, id: OutputId, name: String) -> String {
    free_name(name, |candidate| {
        data.outputs
            .iter()
            .any(|(other, s)| other.node != id.node && s.output.name() == candidate)
    })
}

/// `name` if it isn't `taken`, else the first of `name-2`, `name-3`, ...
/// that isn't.
#[expect(
    clippy::expect_used,
    reason = "an unbounded range always has a free name"
)]
pub(super) fn free_name(name: String, taken: impl Fn(&str) -> bool) -> String {
    if !taken(&name) {
        return name;
    }
    (2..)
        .map(|n| format!("{name}-{n}"))
        .find(|candidate| !taken(candidate))
        .expect("an unbounded range has a free name")
}

/// A connector's name as outputs are known by, e.g. `eDP-1`.
pub(super) fn connector_name(connector: &connector::Info) -> String {
    format!(
        "{}-{}",
        connector.interface().as_str(),
        connector.interface_id()
    )
}

pub(super) fn connector_connected(state: &mut Pila, connector: connector::Info, id: OutputId) {
    let name = match &state.backend {
        Some(Backend::Udev(data)) => unique_name(data, id, connector_name(&connector)),
        _ => connector_name(&connector),
    };
    // Before its settings: an `[[output]]` section may name the monitor.
    let monitor = match &state.backend {
        Some(Backend::Udev(data)) => data
            .devices
            .get(&id.node)
            .and_then(|device| read_monitor(&device.drm, &connector)),
        _ => None,
    };
    let (make, model) = match &monitor {
        Some(monitor) => (monitor.make.clone(), monitor.model.clone()),
        None => ("Unknown".to_string(), "Unknown".to_string()),
    };
    let serial_number = monitor
        .as_ref()
        .and_then(|m| m.serial.clone())
        .unwrap_or_default();
    info!(name, make, model, "monitor");
    match monitor {
        Some(monitor) => state.outputs.monitors.insert(name.clone(), monitor),
        None => state.outputs.monitors.remove(&name),
    };
    let output_config = state.effective_output_config(&name);
    let modes = connector.modes().to_vec();
    let Some(drm_mode) = pick_mode(&name, &modes, &output_config) else {
        warn!(name, "connector has no modes");
        return;
    };
    let scale = output_config.scale();
    let (panel, transform) = match &state.backend {
        Some(Backend::Udev(data)) => match data.devices.get(&id.node) {
            Some(device) => {
                reset_color_properties(&device.drm, connector.handle(), id.crtc, &name);
                let panel = panel_orientation(&device.drm, &connector);
                (panel, output_config.transform.unwrap_or(panel))
            }
            None => (
                Transform::Normal,
                output_config.transform.unwrap_or(Transform::Normal),
            ),
        },
        _ => (
            Transform::Normal,
            output_config.transform.unwrap_or(Transform::Normal),
        ),
    };
    let enabled = output_config.enabled();

    // Where the config puts it, else right of the outputs already there.
    let (x, y) = output_config.position.unwrap_or_else(|| {
        let x = match &state.backend {
            Some(Backend::Udev(data)) => data
                .outputs
                .values()
                .filter(|s| s.enabled())
                .map(|s| {
                    let o = &s.output;
                    let scale = o.current_scale().fractional_scale();
                    o.current_location().x
                        + crate::scale::logical_width(o, o.current_transform(), scale)
                })
                .max()
                .unwrap_or(0),
            _ => 0,
        };
        (x, 0)
    });

    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    let Some(device) = data.devices.get(&id.node) else {
        return;
    };
    if is_non_desktop(&device.drm, &connector) {
        info!(name, "skipping non-desktop connector (e.g. a VR headset)");
        return;
    }

    let (phys_w, phys_h) = connector.size().unwrap_or((0, 0));
    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: (phys_w as i32, phys_h as i32).into(),
            subpixel: connector.subpixel().into(),
            make,
            model,
            serial_number,
        },
    );
    let wl_mode = WlMode::from(drm_mode);
    output.set_preferred(wl_mode);
    output.change_current_state(
        Some(wl_mode),
        Some(transform),
        Some(OutputScale::Fractional(scale)),
        Some((x, y).into()),
    );

    let gamma_lut = gamma_lut_property(&device.drm, id.crtc);
    // No CRTC yet: off until it's enabled (`OutputSurface::power_changed`).
    crate::output_power::set_off(&output, true);
    data.outputs.insert(
        id,
        OutputSurface {
            output: output.clone(),
            drm_output: None,
            connector: connector.handle(),
            mode: drm_mode,
            global: None,
            last_vblank_time: None,
            stale_flip: data.stale_flips.remove(&id),
            redraw: Some(crate::redraw::Content::Maybe),
            modes,
            gamma: None,
            gamma_lut,
            power_on_when_active: false,
            gamma_pending: None,
            adaptive_sync: false,
            direct: false,
            swapchain_format: None,
            client_format: None,
            refused_scanout: None,
            scanout_feedback: None,
            idle_timer: false,
            render_timing: Default::default(),
            panel_transform: panel,

            crtc_state: CrtcState::default(),
        },
    );
    if !enabled {
        info!(name, "output connected, disabled by its config");
        state.refresh_output_heads();
        return;
    }
    if !enable_output(state, id) {
        // Its head is listed all the same, disabled.
        state.refresh_output_heads();
        return;
    }
    // A lighter one if that one didn't come on.
    let wl_mode = output.current_mode().unwrap_or(wl_mode);
    info!(
        name,
        mode = ?wl_mode.size,
        refresh_mhz = wl_mode.refresh,
        scale,
        x,
        y,
        gpu = %id.node,
        "output connected"
    );
    if let (Some(on), Some(Backend::Udev(data))) = (output_config.adaptive_sync, &mut state.backend)
    {
        set_vrr(data, id, on);
    }
    state.keep_off_until_input(&output);
    // Windows follow the outputs that moved, and refit.
    state.fixup_windows();
    state.configure_lock_surfaces();
    state.refresh_output_heads();
    state.queue_redraw();
}

/// What a surface that an output shows as it is, or could, is told about
/// dmabufs: first the formats the output's primary plane takes (`plane`, of
/// the DRM device `scanout`) among those the renderer reads (`render`, of the
/// device `main`), so a buffer in one can be drawn too when it isn't shown as
/// it is; then all the renderer's. `None` if the two share no format.
fn scanout_feedback(
    main: libc::dev_t,
    render: &FormatSet,
    scanout: libc::dev_t,
    plane: &FormatSet,
) -> Option<DmabufFeedback> {
    let formats: Vec<_> = plane.intersection(render).copied().collect();
    if formats.is_empty() {
        return None;
    }
    DmabufFeedbackBuilder::new(main, render.iter().copied())
        .add_preference_tranche(scanout, TrancheFlags::Scanout, formats, 4..=6)
        .build()
        .inspect_err(|err| warn!(%err, "can't tell clients an output's formats"))
        .ok()
}

/// Set a connected output up: its CRTC, its `wl_output` global and its
/// place in the space. `false` if the CRTC couldn't be set up.
pub(super) fn enable_output(state: &mut Pila, id: OutputId) -> bool {
    let Some(Backend::Udev(data)) = &mut state.backend else {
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
    } = &mut **data;
    let (
        Some(surface),
        Some(GpuDevice {
            drm, render_node, ..
        }),
    ) = (outputs.get_mut(&id), devices.get_mut(&id.node))
    else {
        return false;
    };
    if surface.enabled() {
        return true;
    }
    let name = surface.output.name();
    // No DRM master on another VT: it comes on at `ActivateSession`.
    if !session.is_active() {
        debug!(name, "session inactive: output left off until it's back");
        return false;
    }
    let Some(drm_output) = initialize_on(drm, gpus, primary, render_node, id.crtc, surface) else {
        // Trying, it drew empty frames on the device's others.
        data.queue_redraw();
        return false;
    };
    crtc_came_up(
        surface,
        drm_output,
        id.node,
        *render_node,
        *primary,
        dmabuf_formats,
    );
    surface.global = Some(surface.output.create_global::<Pila>(&state.display_handle));
    let output = surface.output.clone();
    let loc = output.current_location();
    data.reapply_gamma(id);
    state.space.map_output(&output, loc);
    layer_map_for_output(&output).arrange();
    // The room for uploads is made once every output has its mode and
    // scale (`scan_connectors`, `Pila::fit_to_outputs`), not here for the
    // mode this one came on with, then again.
    true
}

/// A CRTC was set up for `surface` (enabled, or powered back on), on the
/// GPU `node` whose renderer is `render_node`: what clients may show on it
/// as it is (only the primary's outputs do, by their primary plane's
/// formats), its frames started over, its adaptive sync. Its gamma is
/// `UdevData::reapply_gamma`'s, after.
pub(super) fn crtc_came_up(
    surface: &mut OutputSurface,
    drm_output: PilaDrmOutput,
    node: DrmNode,
    render_node: DrmNode,
    primary: DrmNode,
    dmabuf_formats: &FormatSet,
) {
    surface.scanout_feedback = (render_node == primary)
        .then(|| {
            let plane = drm_output
                .with_compositor(|compositor| compositor.surface().plane_info().formats.clone());
            scanout_feedback(primary.dev_id(), dmabuf_formats, node.dev_id(), &plane)
        })
        .flatten();
    // `false`: its primary plane and the renderer share no format, so no
    // client is told one it could show as it is.
    debug!(
        target: "pila::frames",
        name = surface.output.name(),
        scanout_formats = surface.scanout_feedback.is_some(),
        "direct scanout formats for clients"
    );
    surface.crtc_set_up(drm_output);
    apply_vrr(surface);
}

/// Take an output out of use: its CRTC is cleared, its global removed and
/// its windows moved elsewhere. It stays known, to be enabled again.
pub(super) fn disable_output(state: &mut Pila, id: OutputId) {
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    let Some(surface) = data.outputs.get_mut(&id) else {
        return;
    };
    // Already disabled: no global.
    let Some(global) = surface.global.take() else {
        return;
    };
    surface.crtc_cleared();
    surface.scanout_feedback = None;
    let output = surface.output.clone();
    info!(name = output.name(), "output disabled");
    data.restore_modifiers_of(id.node, "disabling an output");
    state.retire_output(&output, global);
}

/// Turn variable refresh rate on or off where the monitor supports it,
/// now and whenever the CRTC is set up again (powered on, enabled).
pub(super) fn set_vrr(data: &mut UdevData, id: OutputId, on: bool) {
    let Some(surface) = data.outputs.get_mut(&id) else {
        return;
    };
    surface.adaptive_sync = on;
    apply_vrr(surface);
}

/// Bring the CRTC's adaptive sync to what `[[output]]` asks for. A CRTC
/// may take it while the monitor can't do it (`vrr_capable`, off in a
/// monitor's own menu too): that's checked first.
pub(super) fn apply_vrr(surface: &OutputSurface) {
    let Some(drm_output) = &surface.drm_output else {
        return;
    };
    /// Why adaptive sync isn't as asked.
    enum Unset {
        NotSupported,
        /// Whether the monitor supports it couldn't be read.
        Unknown(String),
        Failed(String),
    }
    let on = surface.adaptive_sync;
    let result = drm_output.with_compositor(|c| {
        if c.vrr_enabled() == on {
            return Ok(false);
        }
        if on {
            match c.vrr_supported(surface.connector) {
                Ok(VrrSupport::NotSupported) => return Err(Unset::NotSupported),
                Err(err) => return Err(Unset::Unknown(format!("{err:?}"))),
                Ok(_) => {}
            }
        }
        c.use_vrr(on)
            .map(|()| true)
            .map_err(|err| Unset::Failed(format!("{err:?}")))
    });
    let name = surface.output.name();
    match result {
        Ok(true) => info!(name, on, "adaptive sync set"),
        Ok(false) => {}
        Err(Unset::NotSupported) => info!(name, "adaptive sync not supported by the monitor"),
        Err(Unset::Unknown(err)) => {
            warn!(
                name,
                err, "can't tell whether the monitor supports adaptive sync; left off"
            );
        }
        Err(Unset::Failed(err)) => warn!(name, err, on, "couldn't set adaptive sync"),
    }
}

/// With no output left on (the external monitor went, and the config turns the
/// built-in screen off; or at startup, the only monitor off in the config), one
/// comes back, as `apply_output_config` keeps one (`output_to_keep`; the next
/// if it can't be set up), and the user is told: there'd be nothing to see
/// otherwise, not even how to change that.
pub(super) fn keep_a_screen_on(state: &mut Pila) {
    let Some(Backend::Udev(data)) = &state.backend else {
        return;
    };
    if data.outputs.values().any(|s| s.enabled()) {
        return;
    }
    let mut ids: Vec<OutputId> = data.outputs.keys().copied().collect();
    let mut places: Vec<_> = ids
        .iter()
        .map(|id| {
            let output = &data.outputs[id].output;
            (output.name(), output.current_location())
        })
        .collect();
    loop {
        let Some(i) = crate::output_management::output_to_keep(&places) else {
            return;
        };
        let (id, (name, _)) = (ids.remove(i), places.remove(i));
        if enable_output(state, id) {
            state.no_output_left_on(&name);
            break;
        }
    }
    state.fixup_windows();
    state.refit_to_usable_area();
    state.configure_lock_surfaces();
    state.refresh_output_heads();
    state.queue_redraw();
}

pub(super) fn connector_disconnected(state: &mut Pila, id: OutputId) {
    disconnect_connector(state, id, true);
}

fn disconnect_connector(state: &mut Pila, id: OutputId, keep_screen_on: bool) {
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    let Some(mut surface) = data.outputs.remove(&id) else {
        return;
    };
    info!(name = surface.output.name(), "output disconnected");
    // Its CRTC freed first: the others may get their modifiers back.
    surface.crtc_cleared();
    if surface.stale_flip {
        data.stale_flips.insert(id);
    }
    data.restore_modifiers_of(id.node, "a disconnect");
    state.outputs.monitors.remove(&surface.output.name());
    if keep_screen_on {
        // Before it's unmapped: the windows of the monitor that went away move
        // onto the built-in screen, if that has to come back.
        keep_a_screen_on(state);
    }
    // Enabled: it has a global, and is mapped.
    if let Some(global) = surface.global {
        state.retire_output(&surface.output, global);
    }
    state.refresh_output_heads();
    state.queue_redraw();
}

/// The monitor on the connector, from its `EDID` property.
pub(super) fn read_monitor(
    drm: &PilaDrmOutputManager,
    connector: &connector::Info,
) -> Option<Monitor> {
    let device = drm.device();
    let props = device.get_properties(connector.handle()).ok()?;
    let (info, value) = props.into_iter().find_map(|(handle, value)| {
        let info = device.get_property(handle).ok()?;
        (info.name().to_str() == Ok("EDID")).then_some((info, value))
    })?;
    let blob = info.value_type().convert_value(value).as_blob()?;
    crate::edid::parse(&device.get_property_blob(blob).ok()?)
}

/// Whether the connector is marked `non-desktop` (VR headsets and the like).
pub(super) fn is_non_desktop(drm: &PilaDrmOutputManager, connector: &connector::Info) -> bool {
    non_desktop(drm.device(), connector.handle())
}

/// `is_non_desktop` on any DRM device (the CRTC mapper is given a bare one).
fn non_desktop(device: &impl ControlDevice, connector: connector::Handle) -> bool {
    let Ok(props) = device.get_properties(connector) else {
        return false;
    };
    props.into_iter().any(|(handle, value)| {
        device.get_property(handle).is_ok_and(|info| {
            info.name().to_str() == Ok("non-desktop")
                && info.value_type().convert_value(value).as_boolean() == Some(true)
        })
    })
}

/// Which CRTC drives each connector: Smithay's `SimpleCrtcMapper` (the CRTC
/// the boot display or the session before had on it, else the first free
/// one its encoders can drive, kept while it stays connected), shown only
/// the connectors Pila sets up: a VR headset (`non-desktop`), never shown,
/// would take a CRTC a monitor plugged after it then goes without. A
/// connector left without one is said in the log (`scan_device`).
#[derive(Debug, Default)]
pub(super) struct DesktopCrtcMapper(SimpleCrtcMapper);

impl CrtcMapper for DesktopCrtcMapper {
    fn map<'a>(
        &mut self,
        drm: &impl ControlDevice,
        connectors: impl Iterator<Item = &'a connector::Info> + Clone,
    ) {
        // A connector left out loses its CRTC, as a disconnected one does.
        self.0.map(
            drm,
            connectors.filter(|info| {
                wants_crtc(info.state() == connector::State::Connected, || {
                    non_desktop(drm, info.handle())
                })
            }),
        );
    }

    fn crtc_for_connector(&self, connector: &connector::Handle) -> Option<crtc::Handle> {
        self.0.crtc_for_connector(connector)
    }
}

/// Whether a connector gets a CRTC (`DesktopCrtcMapper`): connected, and
/// not `non_desktop`, which is read (property ioctls) only for a connected
/// one.
fn wants_crtc(connected: bool, non_desktop: impl FnOnce() -> bool) -> bool {
    connected && !non_desktop()
}

/// A connector connected without a CRTC (`DesktopCrtcMapper`): a VR
/// headset, which Pila doesn't show, or one more monitor than the GPU has
/// CRTCs for (a laptop with three and a dock with three monitors), which
/// stays dark; said in the log, as nothing else shows it. It comes on if a
/// CRTC is freed (`rescan_connected`).
fn connected_without_crtc(state: &Pila, node: DrmNode, connector: &connector::Info) {
    let Some(Backend::Udev(data)) = &state.backend else {
        return;
    };
    let name = connector_name(connector);
    let headset = data
        .devices
        .get(&node)
        .is_some_and(|device| is_non_desktop(&device.drm, connector));
    if headset {
        info!(name, "skipping non-desktop connector (e.g. a VR headset)");
    } else {
        warn!(
            name,
            "no CRTC left for the monitor (more monitors than the GPU can drive?): it stays off"
        );
    }
}

/// The transform that puts a panel mounted as its `panel orientation` says
/// upright (a handheld's or a tablet's): as Weston reads it.
fn panel_transform(orientation: &str) -> Transform {
    match orientation {
        "Upside Down" => Transform::_180,
        "Left Side Up" => Transform::_90,
        "Right Side Up" => Transform::_270,
        _ => Transform::Normal,
    }
}

/// The connector's `panel orientation` as a transform: its default, which
/// `[[output]] transform` replaces.
pub(super) fn panel_orientation(
    drm: &PilaDrmOutputManager,
    connector: &connector::Info,
) -> Transform {
    let device = drm.device();
    let Ok(props) = device.get_properties(connector.handle()) else {
        return Transform::Normal;
    };
    props
        .into_iter()
        .find_map(|(handle, value)| {
            let info = device.get_property(handle).ok()?;
            if info.name().to_str() != Ok("panel orientation") {
                return None;
            }
            match info.value_type().convert_value(value) {
                property::Value::Enum(Some(orientation)) => {
                    orientation.name().to_str().ok().map(panel_transform)
                }
                _ => None,
            }
        })
        .unwrap_or(Transform::Normal)
}

/// Put back the color settings another session (a game in gamescope, another
/// desktop) may have left on the connector and its CRTC, which Pila doesn't
/// set and would show washed out or tinted: no `HDR_OUTPUT_METADATA`, the
/// `Default` `Colorspace`, no `DEGAMMA_LUT` or `CTM`
/// (`color_property_reset`). Only what differs is set, before the output is
/// set up, and again once its device is back from another VT, where another
/// session may have set them (`UdevData::start_over`).
pub(super) fn reset_color_properties(
    drm: &PilaDrmOutputManager,
    connector: connector::Handle,
    crtc: crtc::Handle,
    name: &str,
) {
    reset_properties_of(drm, connector, name);
    reset_properties_of(drm, crtc, name);
}

/// `reset_color_properties` for one of the connector's DRM objects.
fn reset_properties_of<H: smithay::reexports::drm::control::ResourceHandle>(
    drm: &PilaDrmOutputManager,
    object: H,
    name: &str,
) {
    let device = drm.device();
    let Ok(props) = device.get_properties(object) else {
        return;
    };
    for (handle, value) in props {
        let Ok(info) = device.get_property(handle) else {
            continue;
        };
        let default_enum = match info.value_type() {
            property::ValueType::Enum(values) => {
                let (raw, names) = values.values();
                raw.iter()
                    .zip(names)
                    .find(|(_, v)| v.name().to_str() == Ok("Default"))
                    .map(|(raw, _)| *raw)
            }
            _ => None,
        };
        let property = info.name().to_string_lossy().into_owned();
        let Some(wanted) = color_property_reset(&property, value, default_enum) else {
            continue;
        };
        match device.set_property(object, handle, wanted) {
            Ok(()) => info!(name, property, "color setting reset"),
            Err(err) => warn!(name, property, ?err, "couldn't reset a color setting"),
        }
    }
}

/// What a color property Pila doesn't set must be put back to, if `value`
/// isn't it: no blob for `HDR_OUTPUT_METADATA`, `DEGAMMA_LUT` and `CTM`, the
/// enum's `Default` (`default_enum`) for `Colorspace`. `None` for any other
/// property, or one already right.
fn color_property_reset(property: &str, value: u64, default_enum: Option<u64>) -> Option<u64> {
    match property {
        "HDR_OUTPUT_METADATA" | "DEGAMMA_LUT" | "CTM" => (value != 0).then_some(0),
        "Colorspace" => default_enum.filter(|default| *default != value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_settings_left_by_another_session_are_put_back() {
        assert_eq!(
            color_property_reset("HDR_OUTPUT_METADATA", 7, None),
            Some(0)
        );
        assert_eq!(color_property_reset("DEGAMMA_LUT", 12, None), Some(0));
        assert_eq!(color_property_reset("CTM", 13, None), Some(0));
        assert_eq!(color_property_reset("CTM", 0, None), None);
        assert_eq!(color_property_reset("Colorspace", 9, Some(0)), Some(0));
        assert_eq!(color_property_reset("Colorspace", 0, Some(0)), None);
        assert_eq!(color_property_reset("Colorspace", 9, None), None);
        // Pila's own: gamma ramps (`gamma.rs`), and anything else.
        assert_eq!(color_property_reset("GAMMA_LUT", 14, None), None);
        assert_eq!(color_property_reset("max bpc", 8, None), None);
    }

    /// A connector that stayed connected: its output is set up again for
    /// another monitor or a mode gone, takes a changed list of modes that
    /// still has its mode, and isn't touched for a scan that read no modes
    /// or no EDID (a moment of a switch).
    #[test]
    fn a_connector_that_stayed_connected_is_set_up_again_for_another_monitor() {
        let monitor = |model: &str| Monitor {
            make: "DEL".into(),
            model: model.into(),
            serial: None,
        };
        let (a, b) = (monitor("U2720Q"), monitor("P2419H"));
        let modes = [1, 2, 3];
        let check = |scanned: Option<&Monitor>, scanned_modes: &[u32]| {
            rescanned(Some(&a), &modes, &2, scanned, scanned_modes)
        };
        assert_eq!(check(Some(&a), &modes), Rescan::Same);
        assert_eq!(check(Some(&b), &modes), Rescan::SetUpAgain);
        assert_eq!(check(Some(&b), &[4, 5]), Rescan::SetUpAgain);
        assert_eq!(check(Some(&a), &[1, 2]), Rescan::Modes);
        assert_eq!(
            check(Some(&a), &[1, 3]),
            Rescan::SetUpAgain,
            "its mode gone"
        );
        assert_eq!(check(Some(&a), &[]), Rescan::Same, "no modes read");
        assert_eq!(check(Some(&b), &[]), Rescan::Same, "no modes read");
        assert_eq!(check(None, &modes), Rescan::Same, "no EDID read");
        // The kernel's fallback modes when it couldn't read the EDID (a KVM
        // switching, a monitor in standby with its hotplug line high): its
        // own mode isn't among them, and it isn't set up again at 640x480.
        assert_eq!(check(None, &[1, 2]), Rescan::Same, "no EDID read");
        assert_eq!(check(None, &[4]), Rescan::Same, "no EDID read");
        // An EDID read now that couldn't be when it connected.
        assert_eq!(
            rescanned(None, &modes, &2, Some(&a), &modes),
            Rescan::SetUpAgain
        );
    }

    #[test]
    fn a_panels_orientation_is_the_transform_that_puts_it_upright() {
        assert_eq!(panel_transform("Normal"), Transform::Normal);
        assert_eq!(panel_transform("Upside Down"), Transform::_180);
        assert_eq!(panel_transform("Left Side Up"), Transform::_90);
        assert_eq!(panel_transform("Right Side Up"), Transform::_270);
        assert_eq!(panel_transform("Unknown"), Transform::Normal);
    }

    #[test]
    fn an_outputs_formats_are_told_only_if_the_renderer_reads_some() {
        use smithay::backend::allocator::{Format, Modifier};
        let format = |code, modifier| Format { code, modifier };
        let render: FormatSet = [
            format(Fourcc::Argb8888, Modifier::Linear),
            format(Fourcc::Xrgb8888, Modifier::Linear),
        ]
        .into_iter()
        .collect();
        let shared: FormatSet = [
            format(Fourcc::Xrgb8888, Modifier::Linear),
            format(Fourcc::Nv12, Modifier::Linear),
        ]
        .into_iter()
        .collect();
        let apart: FormatSet = [format(Fourcc::Nv12, Modifier::Linear)]
            .into_iter()
            .collect();
        assert!(scanout_feedback(1, &render, 2, &shared).is_some());
        assert!(scanout_feedback(1, &render, 2, &apart).is_none());
        assert!(scanout_feedback(1, &render, 2, &FormatSet::default()).is_none());
    }

    fn mode(w: i32, h: i32, hz: i32) -> ModeKey {
        ModeKey {
            w,
            h,
            refresh_mhz: hz * 1000,
            interlaced: false,
        }
    }

    /// A 4K high-refresh monitor's modes, as a connector lists them.
    fn monitor() -> Vec<ModeKey> {
        vec![
            mode(3840, 2160, 144),
            mode(3840, 2160, 120),
            mode(3840, 2160, 60),
            mode(2560, 1440, 165),
            mode(2560, 1440, 144),
            mode(1920, 1080, 60),
            ModeKey {
                interlaced: true,
                ..mode(1920, 1080, 60)
            },
            // Another timing of a mode already listed.
            mode(3840, 2160, 60),
        ]
    }

    #[test]
    fn the_preferred_mode_falls_back_to_lower_refresh_then_smaller_sizes() {
        assert_eq!(fallback_order(0, &monitor()), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_configured_mode_falls_back_to_nothing_heavier() {
        // 4K at 60 Hz: never 4K faster, nor larger.
        assert_eq!(fallback_order(2, &monitor()), [2, 3, 4, 5]);
        assert_eq!(fallback_order(4, &monitor()), [4, 5]);
    }

    #[test]
    fn a_lone_mode_has_nothing_to_fall_back_to() {
        assert_eq!(fallback_order(0, &[mode(1920, 1080, 60)]), [0]);
        assert_eq!(
            fallback_order(5, &[mode(1920, 1080, 60)]),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn a_mode_no_longer_listed_falls_back_to_the_lighter_ones_listed() {
        // The link now carries no 4K: from 4K at 144 Hz, the 1440p modes.
        let after: Vec<ModeKey> = monitor().into_iter().skip(3).take(3).collect();
        assert_eq!(
            fallback_for_unlisted(mode(3840, 2160, 144), &after),
            [0, 1, 2]
        );
        // Still listed (another timing of it): from there, as usual.
        assert_eq!(
            fallback_for_unlisted(mode(2560, 1440, 144), &after),
            fallback_order(1, &after)
        );
        // Nothing lighter left.
        assert!(fallback_for_unlisted(mode(640, 480, 60), &after).is_empty());
    }

    #[test]
    fn fallbacks_are_capped() {
        let modes: Vec<ModeKey> = (0..20).map(|i| mode(3840 - i * 100, 2160, 60)).collect();
        assert_eq!(
            fallback_order(0, &modes),
            (0..MAX_MODE_ATTEMPTS).collect::<Vec<_>>()
        );
    }

    /// A VR headset gets no CRTC, so a monitor plugged after it isn't left
    /// without one; a disconnected connector isn't asked about (no ioctls).
    #[test]
    fn only_connected_desktop_connectors_take_a_crtc() {
        assert!(wants_crtc(true, || false));
        assert!(!wants_crtc(true, || true), "a non-desktop connector");
        assert!(
            !wants_crtc(false, || panic!("read for a disconnected connector")),
            "a disconnected connector"
        );
    }

    /// A burst of udev change events makes one connector scan: of the GPU
    /// they're all of, or of every GPU if they're of more than one.
    #[test]
    fn udev_change_events_make_one_scan() {
        let mut pending = PendingScans::default();
        assert_eq!(pending.take(), None, "nothing to scan");
        assert!(pending.mark(1), "the first schedules the scan");
        assert!(!pending.mark(1) && !pending.mark(1), "the others don't");
        assert_eq!(pending.take(), Some((Some(1), 3)));
        assert_eq!(pending.take(), None, "scanned");

        assert!(pending.mark(1));
        assert!(!pending.mark(2));
        assert_eq!(pending.take(), Some((None, 2)), "every GPU");
        assert!(pending.mark(2), "a new burst schedules a new scan");
    }

    /// A mode change that fails is tried again after the others, if one of
    /// them worked: two outputs on a shared link, the first going up only
    /// once the second went down.
    #[test]
    fn a_mode_change_that_failed_is_tried_again_after_the_others() {
        let mut down = false;
        let mut tries = Vec::new();
        let failed = with_retry_after_others(&["up", "down"], |output, again| {
            tries.push((output, again));
            match output {
                "up" if !down => Err("no bandwidth"),
                "down" => {
                    down = true;
                    Ok(())
                }
                _ => Ok(()),
            }
        });
        assert!(failed.is_empty());
        assert_eq!(tries, [("up", false), ("down", false), ("up", true)]);

        // One that fails again fails for good, with its last error.
        let failed = with_retry_after_others(&[1, 2], |n, again| match (n, again) {
            (1, false) => Err("first"),
            (1, true) => Err("again"),
            _ => Ok(()),
        });
        assert_eq!(failed, [(1, "again")]);

        // With none that worked, nothing is tried twice.
        let mut tries = 0;
        let failed = with_retry_after_others(&[1, 2], |_, _| {
            tries += 1;
            Err(())
        });
        assert_eq!((failed.len(), tries), (2, 2));
        let none: [u8; 0] = [];
        assert!(with_retry_after_others(&none, |_, _| Err(())).is_empty());
    }

    fn interlaced(w: i32, h: i32, hz: i32) -> ModeKey {
        ModeKey {
            interlaced: true,
            ..mode(w, h, hz)
        }
    }

    fn spec(width: i32, height: i32, hz: Option<f64>) -> Option<crate::config::ModeSpec> {
        Some(crate::config::ModeSpec {
            width,
            height,
            refresh_hz: hz,
        })
    }

    /// A TV that marks 1080i preferred gets 1080p at the same rate, and a
    /// mode spec that both match gets the progressive one; an interlaced
    /// mode is taken only when nothing progressive will do.
    #[test]
    fn progressive_modes_are_picked_over_interlaced_ones() {
        let tv = [
            interlaced(1920, 1080, 60),
            mode(1920, 1080, 50),
            mode(1920, 1080, 60),
            mode(1280, 720, 60),
            interlaced(1920, 1080, 50),
        ];
        assert_eq!(pick_index("HDMI-A-1", &tv, Some(0), None), Some(2));
        let at_59_94 = ModeKey {
            refresh_mhz: 59_940,
            ..mode(1920, 1080, 60)
        };
        assert_eq!(
            progressive_stand_in(0, &[at_59_94, at_59_94]),
            None,
            "a progressive mode stands in for nothing"
        );
        assert_eq!(
            progressive_stand_in(
                0,
                &[interlaced(1920, 1080, 60), mode(1920, 1080, 120), at_59_94]
            ),
            Some(2),
            "not one faster than the interlaced mode"
        );
        // Its 50 Hz gets 1080p50.
        assert_eq!(pick_index("HDMI-A-1", &tv, Some(4), None), Some(1));
        // No preferred mode: the first progressive one.
        assert_eq!(pick_index("HDMI-A-1", &tv, None, None), Some(1));
        // A spec both match: the progressive one.
        assert_eq!(
            pick_index("HDMI-A-1", &tv, Some(0), spec(1920, 1080, Some(60.0))),
            Some(2)
        );
        assert_eq!(
            pick_index("HDMI-A-1", &tv, Some(0), spec(1920, 1080, None)),
            Some(2)
        );
        // A size only interlaced, preferred or asked for: that one.
        let old = [interlaced(1920, 1080, 60), mode(1280, 720, 60)];
        assert_eq!(pick_index("HDMI-A-1", &old, Some(0), None), Some(0));
        assert_eq!(
            pick_index("HDMI-A-1", &old, None, spec(1920, 1080, None)),
            Some(0)
        );
        // Nothing progressive at all: the first.
        assert_eq!(
            pick_index("HDMI-A-1", &[interlaced(1920, 1080, 60)], None, None),
            Some(0)
        );
        assert_eq!(pick_index("HDMI-A-1", &[], None, None), None);
        // A progressive preferred mode stays.
        assert_eq!(pick_index("DP-1", &monitor(), Some(0), None), Some(0));
    }

    /// After an interlaced mode that didn't come on, the progressive mode
    /// of its size and rate is tried first: Smithay counts both as 60 Hz.
    #[test]
    fn an_interlaced_mode_falls_back_to_the_progressive_one_of_its_rate() {
        let tv = [
            interlaced(1920, 1080, 60),
            mode(1920, 1080, 50),
            mode(1920, 1080, 60),
            mode(1280, 720, 60),
        ];
        assert_eq!(fallback_order(0, &tv), [0, 2, 1, 3]);
        // A progressive mode still falls back to nothing as fast.
        assert_eq!(fallback_order(2, &tv), [2, 1, 3]);
    }
}
