//! Drawing outputs, paced by their vblanks, and confirming a session lock.

use super::*;

use smithay::{
    backend::{
        allocator::Buffer as _,
        drm::compositor::{FrameError, PrimaryPlaneElement},
        renderer::{
            element::{
                Element as _, Id, RenderElement as _, RenderElementPresentationState,
                RenderElementStates, RenderingReason, UnderlyingStorage,
            },
            gles::GlesTarget,
            utils::CommitCounter,
            PresentationMode,
        },
    },
    utils::{Rectangle, Transform},
};

use crate::capture::{copy_frame, Source};
use crate::frame_stats::GpuFrame;

use super::recovery::{self, Fault};

/// The idle callback queued by `UdevData::queue_redraw`.
pub(super) fn render_all(state: &mut Pila) {
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    data.redraw_scheduled = false;
    let ids: Vec<_> = data.outputs.keys().copied().collect();
    // One scene for every output drawn in this pass, built once each one's
    // commit timers have applied; its cost counts in the first one's frame.
    let ready: Vec<_> = ids
        .into_iter()
        .filter_map(|id| prepare(state, id))
        .collect();
    if !ready.is_empty() {
        let started = std::time::Instant::now();
        let input = state.frame_input();
        let mut scene_cpu = started.elapsed();
        for ready in ready {
            draw(state, ready, false, &input, std::mem::take(&mut scene_cpu));
        }
    }
    // With every output powered off nothing is drawn, so nothing above
    // checks the lock: a locker (swaylock -f waits for it) would wait forever.
    if state.lock_pending() {
        maybe_confirm_lock(state);
    }
}

/// Draw one output, unless it has a frame in flight (then it's drawn at the
/// next vblank) or nothing changed. `at_vblank`: called right after one, so
/// the frame is due at the next (`frame_stats.rs`).
#[profiling::function]
pub(super) fn render_output(state: &mut Pila, id: OutputId, at_vblank: bool) {
    let Some(ready) = prepare(state, id) else {
        return;
    };
    let started = std::time::Instant::now();
    let input = state.frame_input();
    let scene_cpu = started.elapsed();
    draw(state, ready, at_vblank, &input, scene_cpu);
}

/// What a frame may put on a plane of its own instead of drawing it: the
/// cursor and, with `direct-scanout`, a client's buffer that is all the
/// output shows (a fullscreen video or game), on the primary plane, whatever
/// its format. Smithay tries it on the kernel first and draws the frame if
/// it's refused. Not overlay planes: what they take differs by driver, and
/// they'd be for a window among others, which saves little.
fn frame_flags(direct_scanout: bool) -> FrameFlags {
    if direct_scanout {
        FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY
    } else {
        FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT
    }
}

/// The format and modifier of the client's dmabuf `element` shows, if it
/// shows one (logged when direct scanout starts or stops).
fn dmabuf_format(element: &PilaRenderElement, renderer: &mut GlesRenderer) -> Option<Format> {
    match element.underlying_storage(renderer)? {
        UnderlyingStorage::Wayland(buffer) => smithay::wayland::dmabuf::get_dmabuf(buffer)
            .ok()
            .map(|dmabuf| dmabuf.format()),
        UnderlyingStorage::Memory(_) | UnderlyingStorage::SolidColor(_) => None,
    }
}

/// A client's buffer Smithay tried to show as it is and couldn't, in front
/// to back order, the first one: its format and modifier (`None`: not a
/// dmabuf) and why (`ScanoutFailed`: the kernel or GBM refused it, which
/// sends the client the plane's formats, `frame::send_dmabuf_feedback`;
/// `FormatUnsupported`: not one the plane takes). Logged when it changes.
fn refused_scanout(
    elements: &[PilaRenderElement],
    states: &RenderElementStates,
    renderer: &mut GlesRenderer,
) -> Option<(Option<Format>, RenderingReason)> {
    elements.iter().find_map(|element| {
        let state = states.element_render_state(element.id().clone())?;
        match state.presentation_state {
            RenderElementPresentationState::Rendering {
                reason: Some(reason),
            } => Some((dmabuf_format(element, renderer), reason)),
            _ => None,
        }
    })
}

/// The client's buffer of a direct scanout frame whose commit failed
/// (`CrtcState::failed_scanout`): its element, and the element's commit.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FailedScanout {
    id: Id,
    commit: CommitCounter,
}

/// Whether the buffer of a direct scanout frame whose commit failed is still
/// what its element shows among `elements` (each one's id and commit): the
/// output's frames stay composited until it isn't (the client attached
/// another, or the element is gone), as Smithay would try it again, failing
/// again, unless the kernel said EINVAL (not on ENOSPC or ENOMEM, say).
fn scanout_still_failed<'a>(
    failed: &FailedScanout,
    mut elements: impl Iterator<Item = (&'a Id, CommitCounter)>,
) -> bool {
    elements.any(|(id, commit)| *id == failed.id && commit == failed.commit)
}

/// An output about to be drawn (`prepare`).
pub(super) struct Ready {
    id: OutputId,
    output: Output,
    output_geo: Rectangle<i32, smithay::utils::Logical>,
    /// When `prepare` decided to draw it (for `idle_until`).
    now: Duration,
    lock_pending: bool,
    /// The CPU time `prepare` took (its commit timers), counted in its frame.
    cpu: Duration,
}

/// How long a commit's vblank may take before it's said to be lost: many
/// refreshes, even at the slowest rate a VRR monitor goes down to.
const FLIP_TIMEOUT: Duration = Duration::from_secs(1);

/// A redraw is asked for while a commit is in flight: if its vblank is long
/// overdue, the kernel driver lost it, and the output stays frozen (no
/// frame is drawn until it comes). Said once a commit; nothing can be done.
fn flip_overdue(output: &smithay::output::Output, in_flight: &mut super::InFlight) {
    if in_flight.overdue_logged || in_flight.since.elapsed() < FLIP_TIMEOUT {
        return;
    }
    in_flight.overdue_logged = true;
    warn!(
        name = output.name(),
        waited_ms = in_flight.since.elapsed().as_millis() as u64,
        gamma = matches!(in_flight.commit, super::Commit::Gamma),
        "page flip timed out: the output stays frozen (a kernel driver bug)"
    );
}

/// Whether `id` is to be drawn now (nothing in flight, something asked for,
/// not held back: see `render_output`); if so, its commit timers applied, so
/// the scene built next has what they unblocked.
fn prepare(state: &mut Pila, id: OutputId) -> Option<Ready> {
    // A gamma change takes the CRTC first; drawing goes on at its vblank.
    if let Some(Backend::Udev(data)) = &mut state.backend {
        if commit_pending_gamma(data, id) {
            return None;
        }
    }
    let now: Duration = state.clock.now().into();
    let lock_pending = state.lock_pending();
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return None;
    };
    let active = data.session.is_active();
    let surface = data.outputs.get_mut(&id)?;
    let content = surface.redraw?;
    if let Some(in_flight) = &mut surface.crtc_state.in_flight {
        flip_overdue(&surface.output, in_flight);
    }
    if !surface.can_commit(active) {
        return None;
    }
    // An output that had nothing new to show just now waits its turn
    // (`idle_wait`), unless what's asked surely shows or a lock waits.
    let wait = idle_wait(
        surface.crtc_state.idle_until,
        now,
        content,
        surface.crtc_state.idle_streak,
        lock_pending,
    );
    if let Some(delay) = wait {
        if let Some(request) = surface.crtc_state.request.as_mut() {
            request.held = true;
        }
        data.schedule_idle_redraw(id, delay);
        return None;
    }
    if hold_late(state, id, now, lock_pending) {
        return None;
    }
    let Some(Backend::Udev(data)) = &state.backend else {
        return None;
    };
    let output = data.outputs.get(&id)?.output.clone();
    let output_geo = state.space.output_geometry(&output)?;

    let started = std::time::Instant::now();
    state.before_output_frame(&output);
    Some(Ready {
        id,
        output,
        output_geo,
        now,
        lock_pending,
        cpu: started.elapsed(),
    })
}

/// Whether `id`'s frame waits to be drawn its margin before the next vblank
/// (`render_late.rs`); if so, a timer draws it then. One held already waits
/// until its moment, and is let through from then on, or at once if the scene
/// stopped being steady meanwhile (`render_late::still_held`).
fn hold_late(state: &mut Pila, id: OutputId, now: Duration, lock_pending: bool) -> bool {
    let enabled = state.config.render_late;
    let animating = state.animating();
    let settling = render_late::settling(state.settling_since, now);
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return false;
    };
    // The worst of the other outputs' frames: one drawn first holds this one
    // up (they share the event loop and the GPU).
    let others = data
        .outputs
        .iter()
        .filter(|(other, surface)| **other != id && surface.drm_output.is_some())
        .filter_map(|(_, surface)| surface.render_timing.worst())
        .max()
        .unwrap_or_default();
    let Some(surface) = data.outputs.get_mut(&id) else {
        return false;
    };
    // A game that tears wants its frames at once; with adaptive sync the
    // flip makes the vblank; a lock waits for its frame; the first frame
    // after a modeset starts a new grid; while Pila animates, or a window or
    // layer surface that appeared or changed size settles, apps are busy on
    // the GPU as recent frames don't foretell (and an animation of Pila's
    // shows at the same vblank either way).
    let steady = enabled
        && !lock_pending
        && !surface.crtc_state.first_frame
        && !surface.crtc_state.torn
        && !surface.crtc_state.presented_variable
        && !animating
        && !settling;
    if let Some(hold) = surface.crtc_state.render_at {
        if render_late::still_held(hold, now, steady) {
            return true;
        }
        // Its moment, or let go: drawn now (and not as held if let go, since
        // it isn't drawn its margin before the vblank).
        if now < hold.at {
            surface.crtc_state.render_at = None;
        }
        return false;
    }
    if !steady {
        return false;
    }
    let period = crate::frame_stats::refresh_period(&surface.output);
    let at = surface
        .render_timing
        .margin(now, others, period)
        .and_then(|margin| render_late::render_at(surface.last_vblank_time, now, period, margin));
    let Some(hold) = at else {
        return false;
    };
    surface.crtc_state.render_at = Some(hold);
    if let Some(request) = surface.crtc_state.request.as_mut() {
        request.held = true;
    }
    data.schedule_late_render(id, hold.at);
    true
}

/// How a draw ended.
enum Outcome {
    /// Rendering or queueing the frame failed at the DRM level: at which
    /// stage, how, and what that means for recovering (`recovery.rs`).
    Failed(&'static str, String, Fault),
    /// Rendered, with nothing new to show: no frame (`frame_stats.rs`, idle).
    NothingNew,
    /// A frame is on its way; `first`: the first since the output was set up;
    /// `queue`: its KMS commit's time (`frame_stats.rs`).
    Queued { first: bool, queue: Duration },
}

/// Draw `ready` from `input` (`Pila::frame_input`, shared by the outputs of a
/// pass), whose building took `scene_cpu` (counted in this frame).
#[profiling::function]
fn draw(
    state: &mut Pila,
    ready: Ready,
    at_vblank: bool,
    input: &crate::render::FrameInput,
    scene_cpu: Duration,
) {
    let Ready {
        id,
        output,
        output_geo,
        now,
        lock_pending,
        cpu: prepare_cpu,
    } = ready;
    // This frame's CPU time: its own drawing, `prepare`'s and the scene's
    // share (`frame_stats.rs`).
    let now_instant = std::time::Instant::now();
    let started = now_instant
        .checked_sub(prepare_cpu + scene_cpu)
        .unwrap_or(now_instant);
    let scene = &input.scene;
    let pointer_here = output_geo.to_f64().contains(input.pointer);
    // Captures can't take the frame shown (`Captures::take_composited`) if
    // what rules block out of captures is on the screen (they're drawn from
    // a scene of their own, `block_out.rs`), nor what the screen alone shows
    // (the capture light, shared regions' outlines, the hot corner's ripple:
    // `render::screen_elements`), nor if it's tinted by `PILA_DEBUG_DAMAGE`
    // (`debug_damage.rs`).
    let not_for_captures = state.shows_blocked(scene)
        || scene.shows_on_screen_only(&output.name())
        || crate::debug_damage::enabled();
    let scale = crate::scale::output_scale(&output);

    let direct_scanout = state.config.direct_scanout;
    let Pila {
        backend,
        blur,
        capture,
        cursor_theme,
        clock,
        hidden_frames_dirty,
        ..
    } = state;
    let Some(Backend::Udev(data)) = backend else {
        return;
    };
    let UdevData {
        gpus,
        primary,
        outputs,
        devices,
        dmabuf_feedback,
        ..
    } = &mut **data;
    // The device's other outputs with a commit on its way: a commit that
    // switches the primary plane between the swapchain and a client's buffer
    // may wait in the kernel for theirs (seen on amdgpu leaving direct
    // scanout: the `direct scanout` log below says how many).
    let others_pending = outputs
        .iter()
        .filter(|(other, surface)| {
            **other != id && other.node == id.node && surface.crtc_state.in_flight.is_some()
        })
        .count();
    // Checked above; the commits applied since (`signal_commit_timers`)
    // can't take an output away, but nothing is lost by not counting on it.
    let Some(surface) = outputs.get_mut(&id) else {
        return;
    };
    let Some(drm_output) = surface.drm_output.as_mut() else {
        return;
    };
    let Some(render_node) = devices.get(&id.node).map(|device| device.render_node) else {
        return;
    };
    // On another GPU than the primary: rendered there, copied to this one.
    let format = drm_output.with_compositor(|compositor| compositor.format());
    let Some(mut lent) = super::draw_renderer(gpus, primary, &render_node, format) else {
        return;
    };
    // Pila's elements are built on the primary's renderer either way.
    let renderer = match &mut lent {
        OutputRenderer::Primary(lent) | OutputRenderer::Secondary(lent) => lent.as_mut(),
    };
    surface.redraw = None;
    let request = surface.crtc_state.request.take();
    // Held to be drawn now, its margin before the vblank (`render_late.rs`).
    let held = surface.crtc_state.render_at.take();
    // How long before its vblank a held frame was ready, if it is already.
    let mut spare = None;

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
    crate::debug_damage::add(&output, output_geo.size, scale, &mut elements);
    // A client's buffer whose direct scanout failed in the commit is drawn
    // until the client attaches another.
    surface.crtc_state.failed_scanout = surface.crtc_state.failed_scanout.take().filter(|failed| {
        let shown = elements.iter().map(|e| (e.id(), e.current_commit()));
        scanout_still_failed(failed, shown)
    });
    let scanout_allowed = direct_scanout && surface.crtc_state.failed_scanout.is_none();
    let flags = frame_flags(scanout_allowed);

    let cursor_wl_surface = input.cursor_wl_surface();
    // Captures filled from this frame, and the time they took.
    let mut composited = Vec::new();
    let mut capture_cpu = Duration::ZERO;
    // The frame is a client's buffer as it is, on the primary plane, and
    // which (`CrtcState::failed_scanout`, if its commit fails).
    let mut direct = false;
    let mut scanout = None;
    // What the GPU drew, to measure its time (`frame_stats.rs`).
    let mut gpu = None;
    // The render to wait for before queueing, where KMS can't (`wait_for_render`).
    let mut needs_sync = None;
    let clear = render::clear_color(scene);
    // A fullscreen game that asks for it gets its frames shown at once, torn
    // (`tearing.rs`): an asynchronous page flip, which Smithay makes only when
    // nothing but the primary plane changed, and else a normal one.
    let presentation = if scene.tears(output_geo) {
        PresentationMode::Async
    } else {
        PresentationMode::VSync
    };
    // The elements' states and whether nothing changed, or why it failed.
    let render_started = std::time::Instant::now();
    let rendered = match &mut lent {
        OutputRenderer::Primary(lent) => {
            let renderer = lent.as_mut();
            match drm_output.render_frame(renderer, &elements, clear, flags, presentation) {
                Ok(result) => {
                    direct = matches!(result.primary_element, PrimaryPlaneElement::Element(_));
                    needs_sync = render_to_wait_for(&result);
                    match &result.primary_element {
                        PrimaryPlaneElement::Swapchain(element) => {
                            surface.swapchain_format = Some(element.buffer().format());
                            gpu = GpuFrame::new(&element.sync, now, clock.now().into());
                        }
                        PrimaryPlaneElement::Element(element) => {
                            scanout = Some(FailedScanout {
                                id: element.id().clone(),
                                commit: element.current_commit(),
                            });
                            // Looked up only when the plane changes to it.
                            if !surface.direct {
                                surface.client_format = dmabuf_format(element, renderer);
                            }
                        }
                    }
                    // Why a client's buffer wasn't shown as it is: its format
                    // and modifier, once per change (a buffer the plane
                    // refuses, before and after its client is told the
                    // plane's formats).
                    let refused = if scanout_allowed && !direct {
                        refused_scanout(&elements, &result.states, renderer)
                    } else {
                        None
                    };
                    if surface.refused_scanout != refused {
                        if let Some((format, reason)) = &refused {
                            tracing::debug!(
                                target: "pila::frames",
                                output = output.name(),
                                ?format,
                                ?reason,
                                "direct scanout refused"
                            );
                        }
                        surface.refused_scanout = refused;
                    }
                    if !result.is_empty && !not_for_captures {
                        // Captures of this output take the frame just
                        // composited, blitted, rather than drawing the scene
                        // again (`Captures::take_composited`). All of it:
                        // the buffer may hold anything. (On another GPU the
                        // frame is a copy there: they're drawn from the
                        // scene, `process_captures`.)
                        let capture_started = std::time::Instant::now();
                        for job in capture.take_composited(&output, &elements, clear, pointer_here)
                        {
                            let (size, scale) = (job.size, job.scale);
                            let mut blit =
                                |renderer: &mut GlesRenderer, target: &mut GlesTarget<'_>| {
                                    result
                                        .blit_frame_result(
                                            size,
                                            Transform::Normal,
                                            scale,
                                            renderer,
                                            target,
                                            [Rectangle::from_size(size)],
                                            std::iter::empty::<Id>(),
                                        )
                                        .map_err(|err| format!("{err:?}"))
                                };
                            let source = Source::Draw(&mut blit);
                            let copied =
                                copy_frame(renderer, &job.buffer, capture, size, scale, source);
                            composited.push((job, copied));
                        }
                        capture_cpu = capture_started.elapsed();
                    }
                    Ok((result.states, result.is_empty))
                }
                Err(err) => Err((format!("{err:?}"), Fault::of_render(&err))),
            }
        }
        OutputRenderer::Secondary(lent) => {
            let elements: Vec<_> = elements
                .into_iter()
                .map(super::secondary::PrimaryGpuElement)
                .collect();
            drm_output
                .render_frame(lent, &elements, clear, flags, presentation)
                .map(|result| {
                    needs_sync = render_to_wait_for(&result);
                    if let PrimaryPlaneElement::Swapchain(element) = &result.primary_element {
                        gpu = GpuFrame::new(&element.sync, now, clock.now().into());
                    }
                    (result.states, result.is_empty)
                })
                .map_err(|err| (format!("{err:?}"), Fault::of_render(&err)))
        }
    };
    drop(lent);
    let render_time = render_started.elapsed().saturating_sub(capture_cpu);
    let outcome = match rendered {
        Ok((states, is_empty)) => {
            *hidden_frames_dirty |=
                frame::update_primary_outputs(scene, cursor_wl_surface, &output, &states);
            // The formats this output's primary plane takes, for a surface
            // it showed as it is or tried to; back to the usual ones for the
            // others, and for all with direct scanout off.
            if let Some(scanout) = &surface.scanout_feedback {
                let scanout = if direct_scanout {
                    scanout
                } else {
                    &*dmabuf_feedback
                };
                frame::send_dmabuf_feedback(
                    scene,
                    cursor_wl_surface,
                    &output,
                    &states,
                    dmabuf_feedback,
                    scanout,
                );
            }
            if is_empty {
                if scene.locked {
                    // Nothing changed: the screen already shows the locked scene.
                    surface.crtc_state.lock_frame = LockFrame::Shown;
                }
                Outcome::NothingNew
            } else {
                let feedback =
                    frame::presentation_feedback(scene, cursor_wl_surface, &output, &states);
                if let Some(sync) = &needs_sync {
                    wait_for_render(&output, sync);
                }
                let queue_started = std::time::Instant::now();
                let committed: Duration = clock.now().into();
                match drm_output.queue_frame(Some(feedback)) {
                    Ok(()) => {
                        let queue = queue_started.elapsed();
                        // The first frame after a modeset starts a new grid
                        // of vblanks: nothing to measure it against.
                        let request =
                            request
                                .filter(|_| !surface.crtc_state.first_frame)
                                .map(|r| Request {
                                    drawn: Some(now),
                                    after: in_flight_shown(
                                        surface.last_vblank_time,
                                        r.in_flight,
                                        surface.crtc_state.torn,
                                    ),
                                    ..r
                                });
                        let held_late = held.is_some();
                        surface.crtc_state.committed(
                            committed,
                            Commit::Frame {
                                held: held_late,
                                request,
                            },
                        );
                        // What it took to be ready, once its GPU work is
                        // done too (`render_late.rs`).
                        let waits = if direct {
                            render_late::Waits::Nothing
                        } else if gpu.is_some() {
                            render_late::Waits::Fence
                        } else {
                            render_late::Waits::Unknown
                        };
                        spare = surface
                            .render_timing
                            .queued(now, clock.now().into(), waits, held);
                        // Going to a client's buffer or back is a change of
                        // the plane's that the kernel checks anew, in the
                        // test Smithay makes while rendering and in the
                        // commit: where the time of such a frame goes.
                        if std::mem::replace(&mut surface.direct, direct) != direct {
                            tracing::debug!(
                                target: "pila::frames",
                                output = output.name(),
                                on = direct,
                                render_ms = render_time.as_secs_f64() * 1000.0,
                                queue_ms = queue.as_secs_f64() * 1000.0,
                                others_pending,
                                client = ?surface.client_format,
                                swapchain = ?surface.swapchain_format,
                                "direct scanout"
                            );
                        }
                        if scene.locked {
                            surface.crtc_state.lock_frame = LockFrame::Queued;
                        }
                        Outcome::Queued {
                            first: std::mem::take(&mut surface.crtc_state.first_frame),
                            queue,
                        }
                    }
                    Err(err) => {
                        // Smithay counted the swapchain slot as shown before
                        // the commit failed: with the ages as they are the
                        // retry could find nothing new to draw (a lock frame
                        // marked shown that never was). Drawn whole instead.
                        drm_output.with_compositor(|c| c.reset_buffer_ages());
                        surface.needs_redraw();
                        Outcome::Failed("queue", format!("{err:?}"), Fault::of_frame(&err))
                    }
                }
            }
        }
        Err((err, fault)) => {
            // Smithay's damage tracker kept this frame's damage before the
            // draw failed: a frame no buffer shows. Drawn whole next, as
            // the ages would otherwise leave out what changed before it.
            drm_output.with_compositor(|c| c.reset_buffer_ages());
            surface.needs_redraw();
            Outcome::Failed("render", err, fault)
        }
    };
    note_outcome(surface, &outcome, held.is_some(), now, scene.locked);
    let retry = recover(surface, &output, &outcome, direct, scanout);
    match retry {
        Some(Retry::Now) => data.schedule_render(),
        Some(Retry::After(delay)) => data.schedule_recovery(id, delay),
        None => {}
    }
    if retry == Some(Retry::Now) {
        // The idle callback runs after the next event otherwise.
        state.wake.ping();
    }
    if lock_pending {
        maybe_confirm_lock(state);
    }
    let captures = composited.len() as u32;
    for (job, copied) in composited {
        state.finish_composited(job, copied, &output);
    }
    let done = Done {
        outcome,
        captures,
        capture_cpu,
        direct,
        held,
        spare,
        gpu,
    };
    record_stats(state, &output, at_vblank, started, done);
    frame::send_frames(scene, cursor_wl_surface, &output, state.clock.now().into());
    state.post_render(&output);
}

/// What a draw's outcome leaves for the next: the lock frame, whether frames
/// follow back to back after a `held` one, and the wait of an output with
/// nothing new (`idle_wait`).
fn note_outcome(
    surface: &mut OutputSurface,
    outcome: &Outcome,
    held: bool,
    now: Duration,
    locked: bool,
) {
    if !locked {
        surface.crtc_state.lock_frame = LockFrame::None;
    }
    let queued = matches!(outcome, Outcome::Queued { .. });
    let nothing_new = matches!(outcome, Outcome::NothingNew);
    if held {
        surface.crtc_state.back_to_back =
            back_to_back_after_held(surface.crtc_state.back_to_back, queued);
    }
    let wait_over = surface
        .crtc_state
        .idle_until
        .is_none_or(|until| now >= until);
    surface.crtc_state.idle_streak =
        idle_streak(surface.crtc_state.idle_streak, outcome, wait_over);
    surface.crtc_state.idle_until = nothing_new.then(|| {
        let period = crate::frame_stats::refresh_period(&surface.output);
        idle_until(surface.last_vblank_time, now, period)
    });
}

/// When to draw an output again after a failed draw (`recover`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Retry {
    /// At once, composited.
    Now,
    /// After a wait (`Recovery::failed`).
    After(Duration),
}

/// What a draw's failure means (`recovery.rs`): logged, and when to try
/// again; a queued frame ends a run of them. `scanout`: the client's buffer
/// the frame was, if `direct`.
fn recover(
    surface: &mut OutputSurface,
    output: &Output,
    outcome: &Outcome,
    direct: bool,
    scanout: Option<FailedScanout>,
) -> Option<Retry> {
    // What to do about a failure depends on the kernel's errno
    // (`recovery::action`). Only a frame's commit fails once it's direct.
    let action = match outcome {
        Outcome::Failed(_, _, fault) => Some(recovery::action(*fault, direct)),
        _ => None,
    };
    match outcome {
        // A direct scanout frame the commit refused: drawn again at once,
        // composited, until the client attaches another buffer, rather
        // than after a wait that would freeze a game. If that fails too,
        // it waits.
        Outcome::Failed(_, err, _) if action == Some(recovery::Action::Composite) => {
            surface.crtc_state.failed_scanout = scanout;
            surface.crtc_state.scanout_failures =
                surface.crtc_state.scanout_failures.saturating_add(1);
            if surface.crtc_state.scanout_failures.is_power_of_two() {
                warn!(
                    output = output.name(),
                    err,
                    failures = surface.crtc_state.scanout_failures,
                    client = ?surface.client_format,
                    "direct scanout frame failed; drawing it composited at once"
                );
            }
            Some(Retry::Now)
        }
        // Its device is gone (ENODEV): udev says so next.
        Outcome::Failed(stage, err, _) if action == Some(recovery::Action::Leave) => {
            surface.crtc_state.recovery.park();
            if surface.crtc_state.recovery.should_log() {
                warn!(
                    output = output.name(),
                    stage, err, "frame failed: the device is gone; not drawing the output again"
                );
            }
            None
        }
        Outcome::Failed(stage, err, fault) => {
            let period = crate::frame_stats::refresh_period(output);
            let retry = surface.crtc_state.recovery.failed(*fault, period);
            let recovery = &surface.crtc_state.recovery;
            let retry_ms = retry.map(|d| d.as_secs_f64() * 1000.0);
            if recovery.should_warn() {
                warn!(
                    output = output.name(),
                    stage,
                    err,
                    ?fault,
                    failures = recovery.failures(),
                    retry_ms,
                    "frame failed; trying again later"
                );
            } else if recovery.should_log() {
                // DRM master gone with a VT switch, before the session's
                // pause got here: the retry finds the session paused.
                debug!(
                    output = output.name(),
                    stage,
                    err,
                    ?fault,
                    retry_ms,
                    "frame failed without DRM master; trying again later"
                );
            }
            retry.map(Retry::After)
        }
        Outcome::Queued { .. } => {
            let failures = surface.crtc_state.recovery.succeeded();
            if failures > 0 {
                info!(output = output.name(), failures, "output recovered");
            }
            None
        }
        Outcome::NothingNew => None,
    }
}

/// What `draw` measured of a frame, for `record_stats`.
struct Done {
    outcome: Outcome,
    /// Captures filled from the frame, and the time they took.
    captures: u32,
    capture_cpu: Duration,
    /// The frame was a client's buffer as it is.
    direct: bool,
    /// Held to be drawn its margin before the vblank (`render_late.rs`).
    held: Option<render_late::Hold>,
    /// How long before its vblank a held frame was ready, if known already.
    spare: Option<Duration>,
    /// What the GPU drew, to measure its time.
    gpu: Option<GpuFrame>,
}

/// A draw of `output` begun at `started` is done: its frame statistics
/// (`frame_stats.rs`).
fn record_stats(
    state: &mut Pila,
    output: &Output,
    at_vblank: bool,
    started: std::time::Instant,
    done: Done,
) {
    let Done {
        outcome,
        captures,
        capture_cpu,
        direct,
        held,
        spare,
        gpu,
    } = done;
    for _ in 0..captures {
        state.record_capture(capture_cpu / captures);
    }
    match outcome {
        Outcome::Queued { first, queue } => {
            // The captures are counted apart (`frame_stats.rs`).
            let cpu = started.elapsed().saturating_sub(capture_cpu);
            tracing::trace!(
                target: "pila::frames",
                output = output.name(),
                at_vblank,
                cpu_us = cpu.as_micros() as u64,
                animating = state.animating(),
                "queued"
            );
            if first {
                tracing::debug!(
                    target: "pila::frames",
                    output = output.name(),
                    cpu_ms = cpu.as_secs_f64() * 1000.0,
                    "first frame after setting the output up"
                );
                return;
            }
            if let Some(spare) = spare {
                state.record_spare(output, spare);
            }
            let frame = crate::frame_stats::Drawn {
                cpu,
                direct,
                held: held.map(|hold| hold.margin()),
                queue,
            };
            state.record_frame(output, frame);
            if let Some(gpu) = gpu {
                state.watch_gpu(output, gpu);
            }
        }
        Outcome::NothingNew => state.record_idle_frame(output, started.elapsed()),
        Outcome::Failed(..) => {}
    }
}

/// A queued frame reached the screen: send presentation feedback, and draw
/// again if something changed meanwhile.
pub(super) fn frame_finish(
    state: &mut Pila,
    id: OutputId,
    metadata: &mut Option<DrmEventMetadata>,
) {
    let now = state.clock.now();
    let animating = state.animating();
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    let Some(surface) = data.outputs.get_mut(&id) else {
        return;
    };
    // Every commit on its way sets it (a frame, `queue_frame`; a gamma
    // change): one that didn't is from before the CRTC was cleared and set
    // up again (an output turned off and on at once, `retrain_bad_links`),
    // delivered late. Taken for the new setup's, it would mark a frame not
    // yet queued as shown, or confirm a lock before its frame is.
    // One event at most is an older commit's (`OutputSurface::stale_flip`):
    // whichever this is, the next is the commit in flight's own.
    let stale_possible = std::mem::take(&mut surface.stale_flip);
    let Some(in_flight) = surface.crtc_state.in_flight.take() else {
        debug!(
            name = surface.output.name(),
            "a vblank from before the output was set up again: ignored"
        );
        return;
    };
    // The same, read only once the new setup had queued a frame: stamped
    // before that commit. Its own event is still to come. (`stamped`: the
    // kernel's vblank timestamp, when it gives a monotonic one.)
    let stamped = flip_time(metadata);
    // The frame was flipped at once, not at a vblank (`tearing.rs`): it has
    // no place on the grid of refreshes, so it misses none and isn't late.
    let torn = surface.drm_output.as_ref().is_some_and(|drm_output| {
        drm_output.with_pending_frame(|frame| {
            frame.is_some_and(|frame| frame.presentation_mode == PresentationMode::Async)
        })
    });
    if flip_predates_commit(stale_possible, stamped, in_flight.at, torn) {
        info!(
            name = surface.output.name(),
            stamped_us = stamped.map(|t| t.as_micros() as u64),
            committed_us = in_flight.at.map(|t| t.as_micros() as u64),
            "a page flip from before the commit in flight: ignored"
        );
        surface.crtc_state.in_flight = Some(in_flight);
        return;
    }
    let (held, request) = match in_flight.commit {
        Commit::Frame { held, request } => (held, request),
        // A gamma change's vblank (`gamma.rs`), not a frame's: nothing new
        // was shown, and `last_vblank` stays the last frame's, so a running
        // animation counts this refresh as missed.
        Commit::Gamma => {
            render_output(state, id, true);
            return;
        }
    };
    if surface.crtc_state.lock_frame == LockFrame::Queued {
        surface.crtc_state.lock_frame = LockFrame::Shown;
    }

    let frame_duration = crate::frame_stats::refresh_period(&surface.output);
    // The vblank's number, when the kernel gives one.
    let seq = metadata.as_ref().map(|m| m.sequence as u64);
    // While an animation runs every vblank should show a new frame: the
    // vblanks since the last frame shown, beyond one, were missed (if it's
    // still running: the pause after one ends doesn't count).
    let missed = match (surface.crtc_state.last_vblank, seq) {
        (Some(last), Some(seq)) if !torn => {
            missed_refreshes(last, seq, surface.crtc_state.back_to_back && animating)
        }
        _ => 0,
    };
    // A frame asked for in time to show at a vblank, shown at a later one
    // (`frame_stats::late_refreshes`). With adaptive sync vblanks have no
    // fixed grid to measure by.
    let shown = stamped.unwrap_or_else(|| now.into());
    let late = request
        .filter(|_| !surface.crtc_state.presented_variable && !torn)
        .map_or(0, |r| {
            crate::frame_stats::late_refreshes(r.at, r.after, r.vblank, shown, frame_duration)
        });
    // What made it late: held back by the wait, drawn late, or shown late
    // after being drawn in time (the GPU, the commit).
    if let Some(r) = request.filter(|_| late > 0) {
        let ms = |d: Duration| (d.as_secs_f64() * 1e5).round() / 100.0;
        debug!(
            target: "pila::frames",
            output = surface.output.name(),
            in_flight = r.in_flight,
            held = r.held,
            drawn_after_ms = r.drawn.map(|d| ms(d.saturating_sub(r.at))),
            shown_after_ms = ms(shown.saturating_sub(r.at)),
            period_ms = ms(frame_duration),
            "late frame: asked for, drawn, shown"
        );
    }
    // A frame held to be drawn late (`render_late.rs`) that still came late:
    // that output draws at once for a while.
    if held && (late > 0 || missed > 0) {
        surface.render_timing.showed_late(now.into());
        debug!(
            target: "pila::frames",
            output = surface.output.name(),
            "render late: a held frame came late; drawing at once for a while"
        );
    }
    surface.crtc_state.torn = torn;
    // From the first redraw asked for with something new to the vblank that
    // showed it (`frame_stats.rs`, latency).
    let latency = request.map(|r| shown.saturating_sub(r.at));
    surface.crtc_state.last_vblank = seq;
    // The time of a torn flip isn't a vblank's: the grid the next vblank is
    // reckoned from (`idle_until`, `commit_pacing`) stays the last one's.
    if !torn || surface.last_vblank_time.is_none() {
        surface.last_vblank_time = Some(stamped.unwrap_or_else(|| now.into()));
    }
    tracing::trace!(target: "pila::frames", output = surface.output.name(), ?seq, missed, torn, "shown");
    let output = surface.output.clone();
    let vsync = if torn {
        wp_presentation_feedback::Kind::empty()
    } else {
        wp_presentation_feedback::Kind::Vsync
    };
    let (time, flags) = match stamped {
        Some(time) => (
            time.into(),
            vsync
                | wp_presentation_feedback::Kind::HwClock
                | wp_presentation_feedback::Kind::HwCompletion,
        ),
        None => (now, vsync),
    };
    // Powered off meanwhile: the vblank belongs to the frame that was
    // dropped with the surface.
    let Some(drm_output) = &mut surface.drm_output else {
        return;
    };
    // With adaptive sync the period varies: clients are given the shortest,
    // the mode's (wp-presentation's "fastest rate").
    let variable = drm_output.with_compositor(|c| c.vrr_enabled());
    let refresh = if variable {
        Refresh::Variable(frame_duration)
    } else {
        Refresh::fixed(frame_duration)
    };
    if variable != surface.crtc_state.presented_variable {
        surface.crtc_state.presented_variable = variable;
        debug!(
            target: "pila::frames",
            name = surface.output.name(),
            variable,
            "refresh reported to clients"
        );
    }
    match drm_output.frame_submitted() {
        Ok(Some(mut feedback)) => {
            feedback.presented(time, refresh, seq.unwrap_or(0), flags);
        }
        Ok(None) | Err(FrameError::EmptyFrame) => {}
        Err(err) => warn!(?err, "frame submission failed"),
    }

    // A late frame during an animation is counted once.
    let missed = u32::try_from(missed).unwrap_or(u32::MAX).max(late);
    let shown = crate::frame_stats::Shown {
        missed,
        late,
        latency,
        torn,
    };
    state.record_shown(&output, shown);
    if state.lock_pending() {
        maybe_confirm_lock(state);
    }
    render_output(state, id, true);
    let animating = state.animating();
    if let Some(Backend::Udev(data)) = &mut state.backend {
        if let Some(surface) = data.outputs.get_mut(&id) {
            // A frame held to be drawn late (`render_late.rs`) is on its
            // way too.
            let on_its_way =
                surface.crtc_state.in_flight.is_some() || surface.crtc_state.render_at.is_some();
            surface.crtc_state.back_to_back = back_to_back(animating, on_its_way);
        }
    }
}

/// The kernel's timestamp of a page flip event, when it gives a monotonic one.
fn flip_time(metadata: &Option<DrmEventMetadata>) -> Option<Duration> {
    metadata.as_ref().and_then(|m| match m.time {
        DrmEventTime::Monotonic(time) if !time.is_zero() => Some(time),
        _ => None,
    })
}

/// How far before its commit a page flip's timestamp may be and still be
/// its own: none should (the flip shows at a vblank after the commit, and
/// is stamped then), but a driver stamping a vblank's start could, for a
/// commit made within it. An older commit's event is from before the CRTC
/// was set up again, a modeset and a render earlier.
const FLIP_STAMP_SLACK: Duration = Duration::from_millis(1);

/// Whether a page flip event `stamped` then (monotonic, if the kernel gave
/// a time) is from before the commit in flight, made at `committed`: an
/// event of the CRTC's setup before it was cleared and set up again
/// (`retrain_bad_links`, an output turned off and on), read only after the
/// new setup queued its frame. Smithay's event names only the CRTC. Asked
/// only while such an event may still come (`OutputSurface::stale_flip`):
/// an event dropped wrongly would leave the output frozen for good, so a
/// driver's odd timestamp can't do that at any other time.
/// Taken for the new commit's, it would show a frame that isn't yet, and
/// its own event would then be ignored. A torn flip is stamped with the
/// vblank before it, so says nothing.
fn flip_predates_commit(
    stale_possible: bool,
    stamped: Option<Duration>,
    committed: Option<Duration>,
    torn: bool,
) -> bool {
    match (stamped, committed) {
        (Some(stamped), Some(committed)) if stale_possible && !torn => {
            stamped + FLIP_STAMP_SLACK < committed
        }
        _ => false,
    }
}

/// Until when an output that rendered nothing new at `now` waits before
/// rendering again: half a period before the next vblank (`last` is one
/// it showed, if any), or the one after if that's past. So it renders at
/// most once per refresh, however often other outputs' input asks, and a
/// change that comes meanwhile is drawn in time for the vblank it would
/// have made anyway, unless it comes in the last half of the period. Not
/// frame pacing: frames with something to show are paced by vblanks.
pub(super) fn idle_until(last: Option<Duration>, now: Duration, period: Duration) -> Duration {
    let next = match last {
        Some(last) => crate::commit_pacing::next_vblank(last, now, period),
        None => now + period,
    };
    let deadline = next.saturating_sub(period / 2);
    if deadline > now {
        deadline
    } else {
        deadline + period
    }
}

/// How long a redraw of an output waits, given when its wait after a redraw
/// with nothing new ends (`idle_until`), whether what was asked brings
/// something new to show (`content`) and how many redraws in a row found
/// nothing new (`idle_streak`). `None`: draw now.
fn idle_wait(
    idle_until: Option<Duration>,
    now: Duration,
    content: crate::redraw::Content,
    idle_streak: u32,
    lock_pending: bool,
) -> Option<Duration> {
    let until = idle_until.filter(|until| now < *until)?;
    use crate::redraw::Content;
    // What's said to be new doesn't wait, as long as it turns out new: a
    // client's picture once (it may show nowhere: a second redraw in a row
    // that finds nothing means it wasn't), Pila's own change up to
    // `SURE_STREAK` times; what may bring nothing waits.
    let surely_new = match content {
        Content::Sure => idle_streak < SURE_STREAK,
        Content::Client => idle_streak <= 1,
        Content::Maybe => false,
    };
    (!surely_new && !lock_pending).then(|| until - now)
}

/// How many redraws in a row may find nothing new before even a change of
/// Pila's own waits (`idle_wait`): a bound on a loop of requests for what
/// shows elsewhere, far above what a real change meets.
const SURE_STREAK: u32 = 8;

/// The redraws in a row with nothing new after this one (`idle_wait`): one
/// more if it found nothing (the first of a new wait if the last wait was
/// over: once per refresh, something said new may skip it again), none
/// once a frame is queued.
fn idle_streak(streak: u32, outcome: &Outcome, wait_over: bool) -> u32 {
    match outcome {
        Outcome::NothingNew if wait_over => 1,
        Outcome::NothingNew => streak.saturating_add(1),
        Outcome::Queued { .. } => 0,
        Outcome::Failed(..) => streak,
    }
}

/// Whether the next frame on an output follows the one just shown with no pause
/// meant: an animation runs, and this output has a frame on its way (queued,
/// or held to be drawn late: `render_late.rs`). One that
/// has nothing new while another output animates just rests, and its idle
/// vblanks aren't missed refreshes.
fn back_to_back(animating: bool, frame_queued: bool) -> bool {
    animating && frame_queued
}

/// Whether an output is still back to back (`back_to_back`) once a frame held
/// to be drawn late (`render_late.rs`) was drawn, `queued` or not.
/// A hold isn't a frame: one that found nothing new leaves it resting.
fn back_to_back_after_held(back_to_back: bool, queued: bool) -> bool {
    back_to_back && queued
}

/// The vblank that showed the frame in flight when the one being drawn was
/// asked for, which that one is due a period after
/// (`frame_stats::late_refreshes`): `last`, the last vblank shown. Unless
/// that frame was `torn`: shown at once, at no vblank, it left `last` where
/// it was, maybe seconds before (`frame_finish`), and the frame after it is
/// due as if none had been in flight.
fn in_flight_shown(last: Option<Duration>, in_flight: bool, torn: bool) -> Option<Duration> {
    last.filter(|_| in_flight && !torn)
}

/// Refreshes missed from the vblank `last` that showed a frame to `seq` that
/// shows the next: all but one, if they were meant to be back to back.
fn missed_refreshes(last: u64, seq: u64, back_to_back: bool) -> u64 {
    if back_to_back {
        seq.saturating_sub(last + 1)
    } else {
        0
    }
}

/// Confirm a pending session lock once every output shows a locked frame.
pub(super) fn maybe_confirm_lock(state: &mut Pila) {
    let Some(Backend::Udev(data)) = &state.backend else {
        return;
    };
    let outputs = data
        .outputs
        .values()
        .map(|surface| (surface.drm_output.is_some(), surface.crtc_state.lock_frame));
    if lock_shown(outputs) {
        state.confirm_lock();
    }
}

/// Whether a pending lock can be confirmed, given each output's `(on, its
/// lock frame)`: every output that's on shows a locked frame. One that's off
/// shows nothing, locked or not; with none on, a locker would otherwise wait
/// forever.
fn lock_shown(outputs: impl IntoIterator<Item = (bool, LockFrame)>) -> bool {
    outputs
        .into_iter()
        .filter(|(on, _)| *on)
        .all(|(_, frame)| frame == LockFrame::Shown)
}

/// The render a frame's scanout must wait for when KMS can't be told to
/// (`RenderFrameResult::needs_sync`: legacy KMS, NVIDIA drivers before
/// 560.35.03, a fence that can't be exported as a sync file).
fn render_to_wait_for<B: smithay::backend::allocator::Buffer, F, E>(
    result: &smithay::backend::drm::compositor::RenderFrameResult<'_, B, F, E>,
) -> Option<smithay::backend::renderer::sync::SyncPoint>
where
    F: smithay::backend::drm::Framebuffer,
{
    match &result.primary_element {
        PrimaryPlaneElement::Swapchain(element) if result.needs_sync() => {
            Some(element.sync.clone())
        }
        _ => None,
    }
}

/// Wait for a frame's render before queueing it where KMS can't
/// (`render_to_wait_for`), as Smithay's own output manager does: else the
/// scanout may show it half drawn. A refresh period at most, so a GPU that
/// stops answering doesn't hold the event loop longer; the frame is queued
/// then, late anyway. The one wait on the event loop the performance rules
/// accept (CLAUDE.md): queueing from the fence's own event source would
/// need a fence exported as a sync file, which some of these drivers don't
/// give, and it's only there.
fn wait_for_render(output: &Output, sync: &smithay::backend::renderer::sync::SyncPoint) {
    use smithay::backend::egl::fence::EGLFence;
    let Some(fence) = sync.get::<EGLFence>() else {
        return;
    };
    let bound = crate::frame_stats::refresh_period(output);
    let started = std::time::Instant::now();
    let done = fence.client_wait(Some(bound), false).unwrap_or(false);
    let waited = started.elapsed();
    if done {
        tracing::trace!(
            target: "pila::frames",
            output = output.name(),
            wait_ms = waited.as_secs_f64() * 1000.0,
            "waited for the render to queue it"
        );
    } else {
        warn!(
            output = output.name(),
            wait_ms = waited.as_secs_f64() * 1000.0,
            "the render isn't done after a refresh period: queued anyway"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redraw::Content;

    /// A commit whose vblank is a second late is said lost, once; one just
    /// made, or none in flight, says nothing.
    #[test]
    fn a_lost_page_flip_is_logged_once() {
        let output = smithay::output::Output::new(
            "DP-1".into(),
            smithay::output::PhysicalProperties {
                size: (0, 0).into(),
                subpixel: smithay::output::Subpixel::Unknown,
                make: String::new(),
                model: String::new(),
                serial_number: String::new(),
            },
        );
        let mut in_flight = super::super::InFlight {
            since: std::time::Instant::now(),
            at: None,
            overdue_logged: false,
            commit: Commit::Gamma,
        };
        flip_overdue(&output, &mut in_flight);
        assert!(!in_flight.overdue_logged, "just made");
        in_flight.since = std::time::Instant::now() - Duration::from_secs(2);
        flip_overdue(&output, &mut in_flight);
        assert!(in_flight.overdue_logged, "two seconds late");
    }

    #[test]
    fn a_clients_buffer_takes_the_primary_plane_only_with_direct_scanout() {
        let primary =
            FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY;
        assert!(frame_flags(true).contains(FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY));
        assert!(!frame_flags(false).intersects(primary));
        // Either way the cursor has its plane, and nothing goes on an
        // overlay plane.
        for flags in [frame_flags(true), frame_flags(false)] {
            assert!(flags.contains(FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT));
            assert!(!flags.contains(FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT));
        }
    }

    /// A client's buffer whose direct scanout failed in the commit keeps the
    /// output composited while its element shows it, and only then: the
    /// client's next buffer, or the element gone, tries scanout again.
    #[test]
    fn a_buffer_whose_scanout_failed_is_drawn_until_the_client_attaches_another() {
        let (game, cursor) = (Id::new(), Id::new());
        let mut commit = CommitCounter::default();
        let failed = FailedScanout {
            id: game.clone(),
            commit,
        };
        let other = CommitCounter::default();
        assert!(scanout_still_failed(
            &failed,
            [(&cursor, other), (&game, commit)].into_iter()
        ));
        commit.increment();
        assert!(
            !scanout_still_failed(&failed, [(&cursor, other), (&game, commit)].into_iter()),
            "the client attached another buffer"
        );
        assert!(
            !scanout_still_failed(&failed, [(&cursor, other)].into_iter()),
            "the window is gone"
        );
    }

    /// A page flip event stamped before the commit in flight is an older
    /// commit's (from before the CRTC was set up again); one stamped after
    /// it, or without a time, or torn (stamped with the vblank before), is
    /// taken as the commit's own.
    #[test]
    fn a_page_flip_stamped_before_the_commit_in_flight_is_an_older_ones() {
        let ms = Duration::from_millis;
        let committed = Some(ms(10_000));
        let older = flip_predates_commit;
        assert!(older(true, Some(ms(9_950)), committed, false));
        assert!(!older(true, Some(ms(10_016)), committed, false));
        // A driver stamping the start of the vblank the commit was made in.
        let early = Some(ms(10_000) - Duration::from_micros(500));
        assert!(!older(true, early, committed, false));
        assert!(!older(true, Some(ms(9_950)), committed, true));
        assert!(!older(true, None, committed, false));
        assert!(!older(true, Some(ms(9_950)), None, false));
        // No commit was in flight when the CRTC was set up again: no older
        // event can come, so however a driver stamps it, it's the commit's.
        assert!(!older(false, Some(ms(9_950)), committed, false));
    }

    /// A frame Smithay still has on its way when the session comes back is
    /// waited for, and its page flip event taken as its own, whatever its
    /// stamp; with none on its way, nothing is waited for.
    #[test]
    fn a_frame_still_on_its_way_when_the_session_is_back_is_waited_for() {
        let now = std::time::Instant::now();
        let crtc = super::super::CrtcState::reset_with(Some(Commit::NEW_SETUP), now);
        let in_flight = crtc.in_flight.as_ref().expect("waited for");
        assert!(in_flight.since == now && in_flight.at.is_none());
        assert!(crtc.first_frame && !crtc.recovery.blocks_render());
        // Its own event: `start_over` marks no older one to come
        // (`OutputSurface::stale_flip`) for a frame Smithay still has.
        let stamped = Some(Duration::from_millis(5));
        assert!(!flip_predates_commit(false, stamped, in_flight.at, false));

        let crtc = super::super::CrtcState::reset_with(None, now);
        assert!(crtc.in_flight.is_none());
    }

    #[test]
    fn the_lock_waits_for_every_output_on_to_show_it() {
        use LockFrame::*;
        assert!(lock_shown([(true, Shown), (true, Shown)]));
        // Queued isn't shown yet, and an output not drawn yet isn't either.
        assert!(!lock_shown([(true, Shown), (true, Queued)]));
        assert!(!lock_shown([(true, None), (true, Shown)]));
        // An output that's off doesn't count, whatever it last showed.
        assert!(lock_shown([(true, Shown), (false, None)]));
        // None on (or none at all): nothing to wait for.
        assert!(lock_shown([(false, Queued)]));
        assert!(lock_shown([]));
    }

    #[test]
    fn an_output_with_nothing_new_waits_until_half_a_period_before_a_vblank() {
        let ms = Duration::from_millis;
        let period = ms(16);
        // A vblank at 100 ms: the next at 116, so until 108.
        assert_eq!(idle_until(Some(ms(100)), ms(102), period), ms(108));
        // Past 108 already: until half a period before the one after.
        assert_eq!(idle_until(Some(ms(100)), ms(110), period), ms(124));
        // Rendering right at the end of a wait waits a whole period more:
        // at most one render with nothing new per refresh.
        assert_eq!(idle_until(Some(ms(100)), ms(108), period), ms(124));
        // No vblank known yet: half a period.
        assert_eq!(idle_until(None, ms(50), period), ms(58));
    }

    #[test]
    fn a_clients_frame_after_a_redraw_with_nothing_new_isnt_held_back() {
        let ms = Duration::from_millis;
        let period = ms(16);
        // A redraw with nothing new at 110, in the second half of the period
        // before the vblank at 116: the next waits until 124.
        let until = Some(idle_until(Some(ms(100)), ms(110), period));
        // A client's new frame at 111 is drawn at once, in time for 116.
        assert_eq!(idle_wait(until, ms(111), Content::Client, 1, false), None);
        // A redraw that may bring nothing (a commit with no new picture) waits.
        assert_eq!(
            idle_wait(until, ms(111), Content::Maybe, 1, false),
            Some(ms(13))
        );
        // Nor does anything wait with a lock waiting for its frame (with a
        // frame in flight, `prepare` doesn't ask: its vblank draws it).
        assert_eq!(idle_wait(until, ms(111), Content::Maybe, 1, true), None);
    }

    #[test]
    fn redraws_said_to_bring_something_new_that_dont_wait_only_once() {
        let ms = Duration::from_millis;
        let until = Some(idle_until(Some(ms(100)), ms(110), ms(16)));
        // After one redraw with nothing new, something said new is drawn at
        // once; if that found nothing either, the next waits like the rest:
        // a client sending what shows nowhere (covered, say) in a loop of
        // fifo barriers can't make an output redraw as fast as it loops.
        assert_eq!(idle_wait(until, ms(111), Content::Client, 1, false), None);
        assert_eq!(
            idle_wait(until, ms(111), Content::Client, 2, false),
            Some(ms(13))
        );
        assert_eq!(
            idle_wait(until, ms(111), Content::Client, 5, false),
            Some(ms(13))
        );
        // The streak starts over with each wait (once per refresh), and
        // with a frame.
        let queued = Outcome::Queued {
            first: false,
            queue: Duration::ZERO,
        };
        let failed = Outcome::Failed("render", String::new(), Fault::Other);
        assert_eq!(idle_streak(5, &Outcome::NothingNew, true), 1);
        assert_eq!(idle_streak(1, &Outcome::NothingNew, false), 2);
        assert_eq!(idle_streak(5, &queued, false), 0);
        assert_eq!(idle_streak(5, &failed, false), 5);
        // A change of Pila's own (an animation starting, a window moved)
        // never waits: it shows, whatever came before.
        assert_eq!(idle_wait(until, ms(111), Content::Sure, 5, false), None);
        // Unless it keeps finding nothing (something of Pila's asking in a
        // loop for what shows elsewhere): then even it waits, so no output
        // redraws with nothing new more than a few times a refresh.
        assert_eq!(
            idle_wait(until, ms(111), Content::Sure, SURE_STREAK, false),
            Some(ms(13))
        );
    }

    #[test]
    fn an_output_at_rest_during_another_outputs_animation_misses_nothing() {
        // Its last frame showed during the animation, and nothing followed.
        assert!(!back_to_back(true, false));
        // 240 vblanks later something changes, with another animation running.
        assert_eq!(missed_refreshes(1000, 1241, back_to_back(true, false)), 0);
    }

    /// Seen on bare metal: DP-1 had a redraw held to render late while eDP-1
    /// animated, the held redraw found nothing new, and DP-1 rested for 4 s:
    /// its next frame counted 240 missed refreshes.
    #[test]
    fn a_held_redraw_that_finds_nothing_new_leaves_the_output_resting() {
        // At its vblank, with a redraw held and an animation elsewhere.
        let held = back_to_back(true, true);
        assert!(held);
        // Drawn, nothing new: no frame queued, the output rests.
        let after = back_to_back_after_held(held, false);
        assert_eq!(missed_refreshes(1000, 1241, after), 0);
        // A frame queued: it stays back to back.
        assert!(back_to_back_after_held(held, true));
    }

    #[test]
    fn a_frame_late_during_an_animation_is_missed_refreshes() {
        assert!(back_to_back(true, true));
        assert_eq!(missed_refreshes(1000, 1001, back_to_back(true, true)), 0);
        assert_eq!(missed_refreshes(1000, 1003, back_to_back(true, true)), 2);
        // With no animation the pause is meant.
        assert_eq!(missed_refreshes(1000, 1003, back_to_back(false, true)), 0);
    }

    #[test]
    fn a_frame_after_a_torn_one_isnt_late_by_the_time_the_game_tore() {
        use crate::frame_stats::late_refreshes;
        // A game tore for 167 refreshes (a TTY run, 60.01 Hz): torn frames
        // leave the last vblank shown where it was before.
        let period = Duration::from_micros(16_664);
        let before_tearing = Duration::from_secs(100);
        let vblank = before_tearing + period * 167;
        // Asked for just after a vblank, with a torn frame in flight, and
        // shown at the next vblank: in time.
        let at = vblank + Duration::from_micros(280);
        let shown = vblank + period;
        let after = in_flight_shown(Some(before_tearing), true, true);
        assert_eq!(late_refreshes(at, after, before_tearing, shown, period), 0);
        // A frame in flight that was shown at a vblank is still the one the
        // next is due after: shown a vblank later, it's late.
        let after = in_flight_shown(Some(vblank), true, false);
        assert_eq!(after, Some(vblank));
        assert_eq!(late_refreshes(at, after, vblank, shown + period, period), 1);
    }
}
