//! wlr-screencopy: one-shot copies of an output, or a region of it, into a
//! client buffer. What screenshot tools and shells built before
//! ext-image-copy-capture use (a shell's region and fullscreen screenshots,
//! a blurred lock screen); to be dropped once they move to the standard
//! protocol, which `capture.rs` implements.
//!
//! A frame names its output and region at creation; pila answers with the
//! buffer it accepts (shm, and a dma-buf on the renderer's device), and the
//! client asks for the copy with `copy`, or `copy_with_damage` to wait until
//! something in the region changed since that manager's last copy of it.
//! Copies are rendered from the scene like `capture.rs`'s, by `copy_frame`,
//! after the output's next frame (`Pila::after_frames`), plain ones or those
//! waiting for damage alike. A region is in the output's logical
//! coordinates, copied at the output's scale.

use crate::render::Canvas;
use crate::sync::Locked;
use std::{collections::HashMap, sync::Mutex, time::Instant};

use smithay::{
    backend::renderer::{buffer_type, BufferType},
    output::{Output, WeakOutput},
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self as frame, Flags, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self as manager, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            backend::ClientId,
            backend::ObjectId,
            protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::{Logical, Physical, Rectangle, Size, Transform},
    wayland::{dmabuf::get_dmabuf, shm::with_buffer_contents},
};
use tracing::debug;

use crate::{
    capture,
    render::{self, PilaRenderElement},
    scale::output_scale,
    Pila,
};

const VERSION: u32 = 3;

/// The shm format advertised (the protocol allows one).
const SHM_FORMAT: wl_shm::Format = wl_shm::Format::Xrgb8888;

/// A frame's target and progress.
pub struct FrameState {
    /// The manager it was created from (damage is tracked per manager).
    manager: ZwlrScreencopyManagerV1,
    output: WeakOutput,
    /// Output-local, logical.
    region: Rectangle<i32, Logical>,
    /// The region in physical pixels: the buffer size.
    size: Size<i32, Physical>,
    overlay_cursor: bool,
    /// The buffer `copy` gave: set once, a frame copies once.
    buffer: Option<WlBuffer>,
    with_damage: bool,
}

/// A frame's user data; `None` for one that failed at creation.
pub type FrameData = Mutex<Option<FrameState>>;

/// What a frame copies, as a capture target: its region of its output
/// (the whole output is one too: `capture_indicator.rs` tells).
pub(crate) fn frame_target(frame: &ZwlrScreencopyFrameV1) -> Option<capture::Target> {
    let data = frame.data::<FrameData>()?.locked();
    let state = data.as_ref()?;
    Some(capture::Target::Region(state.output.clone(), state.region))
}

/// The output a frame copies, while it's there.
fn frame_output(frame: &ZwlrScreencopyFrameV1) -> Option<Output> {
    frame
        .data::<FrameData>()?
        .locked()
        .as_ref()?
        .output
        .upgrade()
}

/// What distinguishes the damage trackers of `copy_with_damage`: the
/// manager (each client sees changes since *its* last copy), the output and
/// the region (as x, y, w, h: `Rectangle` isn't hashable).
pub type TrackerKey = (ObjectId, String, (i32, i32, i32, i32), u64, Transform);

/// What a frame's presentation time is kept by, the next frame waiting for a
/// later refresh: the manager, the output and the region (x, y, w, h).
pub type PresentedKey = (ObjectId, String, (i32, i32, i32, i32));

/// What's kept for the regions a manager copies, at most: a client copying
/// region after region (a color picker following the pointer) would
/// otherwise add one for each, for as long as the manager lives.
const MAX_REGIONS: usize = 16;

/// Room for `key` in `map`, whose keys start with their manager: a new one
/// past `MAX_REGIONS` of its manager drops the others (a region copied again
/// starts over: all damaged, not held for the next refresh).
fn make_room<K: Eq + std::hash::Hash, V>(
    map: &mut HashMap<K, V>,
    key: &K,
    manager: impl Fn(&K) -> &ObjectId,
) {
    if map.contains_key(key) {
        return;
    }
    let id = manager(key).clone();
    let of_manager = map.keys().filter(|&k| *manager(k) == id).count();
    if of_manager >= MAX_REGIONS {
        map.retain(|k, _| *manager(k) != id);
    }
}

/// Create the global. Called once from `Pila::new`.
pub fn init_global(dh: &DisplayHandle) {
    dh.create_global::<Pila, ZwlrScreencopyManagerV1, ()>(VERSION, ());
}

/// The region in physical pixels at the output's scale, upright; a whole
/// output is exactly its mode size (in its orientation), like `capture.rs`.
fn upright_size(
    output: &Output,
    region: Rectangle<i32, Logical>,
    logical: Size<i32, Logical>,
) -> Option<Size<i32, Physical>> {
    if region == Rectangle::from_size(logical) {
        return capture::output_pixels(output);
    }
    Some(
        region
            .size
            .to_f64()
            .to_physical(output_scale(output))
            .to_i32_round(),
    )
}

/// A copy's buffer: the region as the output scans it out, turned with it
/// (`wl_output`'s transform, which clients undo: grim, wf-recorder).
fn buffer_size(
    output: &Output,
    region: Rectangle<i32, Logical>,
    logical: Size<i32, Logical>,
) -> Option<Size<i32, Physical>> {
    let size = upright_size(output, region, logical)?;
    Some(output.current_transform().invert().transform_size(size))
}

/// Whether `buffer` is one this frame accepts: the advertised size, and a
/// format `copy_frame` can write.
fn buffer_matches(buffer: &WlBuffer, size: Size<i32, Physical>) -> bool {
    match buffer_type(buffer) {
        Some(BufferType::Shm) => with_buffer_contents(buffer, |_, _, data| {
            data.width == size.w
                && data.height == size.h
                && data.stride >= size.w * 4
                && capture::SHM_FORMATS.contains(&data.format)
        })
        .unwrap_or(false),
        Some(BufferType::Dma) => get_dmabuf(buffer).is_ok_and(|d| {
            use smithay::backend::allocator::Buffer as _;
            let s = d.size();
            (s.w, s.h) == (size.w, size.h) && capture::DMABUF_FORMATS.contains(&d.format().code)
        }),
        _ => false,
    }
}

impl Pila {
    /// The state of a new frame for `output` (the whole of it, or `region`),
    /// or `None` if it can't be captured.
    fn screencopy_frame_state(
        &self,
        manager: &ZwlrScreencopyManagerV1,
        output: &WlOutput,
        overlay_cursor: bool,
        region: Option<Rectangle<i32, Logical>>,
    ) -> Option<FrameState> {
        let output = self.live_output(output)?;
        let geo = self.space.output_geometry(&output)?;
        let full = Rectangle::from_size(geo.size);
        let region = match region {
            Some(region) => region
                .intersection(full)
                .filter(|r| r.size.w > 0 && r.size.h > 0)?,
            None => full,
        };
        let size = buffer_size(&output, region, geo.size)?;
        Some(FrameState {
            manager: manager.clone(),
            output: output.downgrade(),
            region,
            size,
            overlay_cursor,
            buffer: None,
            with_damage: false,
        })
    }

    /// Tell a new frame's client which buffers it takes.
    fn announce_screencopy_buffers(
        &self,
        frame: &ZwlrScreencopyFrameV1,
        size: Size<i32, Physical>,
    ) {
        let (w, h) = (size.w as u32, size.h as u32);
        frame.buffer(SHM_FORMAT, w, h, w * 4);
        if frame.version() >= 3 {
            if self.capture.dmabuf.is_some() {
                frame.linux_dmabuf(capture::DMABUF_FORMATS[1] as u32, w, h);
            }
            frame.buffer_done();
        }
    }

    /// Copy every frame whose client asked for it: all of them, or (with
    /// damage) the ones whose region changed since that client's last copy,
    /// one per refresh. Called from `after_frames`.
    /// `input`: the scene of this pass, built by the first copy that needs it
    /// (shared with the captures, `after_frames`).
    pub fn process_screencopies(&mut self, input: &mut Option<crate::render::FrameInput>) {
        if self.capture.screencopies.is_empty() {
            return;
        }
        let frames = std::mem::take(&mut self.capture.screencopies);
        for frame in frames {
            let done = self.process_screencopy(&frame, input);
            if let Some(started) = self.capture.building.take() {
                self.record_capture(started.elapsed());
            }
            if !done {
                self.capture.screencopies.push(frame);
            }
        }
    }

    /// Copy one frame; `false` if it's still waiting for its output's next
    /// refresh or for a change.
    fn process_screencopy(
        &mut self,
        frame: &ZwlrScreencopyFrameV1,
        input: &mut Option<crate::render::FrameInput>,
    ) -> bool {
        let Some(data) = frame.data::<FrameData>() else {
            return true;
        };
        let (manager, output, region, size, overlay_cursor, buffer, with_damage) = {
            let state = data.locked();
            let Some(state) = state.as_ref() else {
                return true;
            };
            let Some(buffer) = state.buffer.clone() else {
                return true;
            };
            (
                state.manager.clone(),
                state.output.clone(),
                state.region,
                state.size,
                state.overlay_cursor,
                buffer,
                state.with_damage,
            )
        };
        let geometry = output
            .upgrade()
            .and_then(|o| self.space.output_geometry(&o).map(|geo| (o, geo)));
        let Some((output, geo)) = geometry else {
            frame.failed();
            return true;
        };
        // The output changed mode, scale or rotation since the frame was set up.
        if buffer_size(&output, region, geo.size) != Some(size) {
            frame.failed();
            return true;
        }
        // A frame per refresh: another output drawing or another capture
        // (`capture_due`: a portal share starting, an ext frame) would copy
        // a second frame presented at the same time as the last, which stops
        // recorders (#17). It waits for its output's next frame, before its
        // damage is taken.
        let presented_key = (
            manager.id(),
            output.name(),
            (region.loc.x, region.loc.y, region.size.w, region.size.h),
        );
        let last = self
            .capture
            .screencopy_presented
            .get(&presented_key)
            .copied();
        let shown = if self.output_off(&output) {
            // Off, it has no next frame to wait for: copied now, but at most
            // once a second, as surfaces shown nowhere get their frames
            // (`schedule_hidden_frames` wakes for the next): a client copying
            // in a loop would otherwise have Pila render as fast as it asks.
            let now: std::time::Duration = self.presented_at(Some(&output)).into();
            if last.is_some_and(|last| now < last + crate::frame::HIDDEN_FRAME_THROTTLE) {
                self.hidden_frames_dirty = true;
                return false;
            }
            last.map_or(now, |last| {
                now.max(last + crate::frame_stats::refresh_period(&output))
            })
        } else {
            let Some(shown) = self.next_presentation(Some(&output), last) else {
                return false;
            };
            shown
        };

        // Everything taken from `self` before borrowing the renderer.
        self.capture.building = Some(Instant::now());
        let input = &*input.get_or_insert_with(|| self.capture_input());
        let origin = geo.loc + region.loc;
        let scale = output_scale(&output);
        let transform = output.current_transform();
        let upright = transform.transform_size(size);
        let clear = render::clear_color(&input.scene);
        let with_pointer = overlay_cursor
            && self.pointer_shown(
                crate::capture::Shown::Area(Rectangle::new(origin, region.size)),
                input.pointer,
            );

        let Pila {
            backend,
            blur,
            capture,
            cursor_theme,
            ..
        } = self;
        let Some(backend) = backend.as_mut() else {
            frame.failed();
            return true;
        };
        let Some(mut renderer) = backend.renderer() else {
            frame.failed();
            return true;
        };
        let renderer = &mut *renderer;
        let canvas = Canvas { origin, scale };
        let mut elements: Vec<PilaRenderElement> = Vec::new();
        if with_pointer {
            elements = render::pointer_elements(renderer, input, cursor_theme, canvas);
        }
        elements.extend(render::output_elements(
            renderer,
            blur,
            &input.scene,
            &output.name(),
            geo,
            canvas,
        ));

        let mut damage = Vec::new();
        let key = (
            manager.id(),
            output.name(),
            (region.loc.x, region.loc.y, region.size.w, region.size.h),
            // A tracker keeps its scale, and the size stays for another one;
            // turned, every pixel is elsewhere in the buffer.
            scale.x.to_bits(),
            transform,
        );
        if with_damage {
            make_room(&mut capture.screencopy_trackers, &key, |k| &k.0);
            let tracker = capture
                .screencopy_trackers
                .entry(key.clone())
                .or_insert_with(|| capture::CaptureTracker::new(upright, scale));
            match tracker.damage(&elements, clear, "screencopy") {
                capture::Damage::Rects(rects) => {
                    let turned = transform.invert();
                    damage = rects
                        .into_iter()
                        .map(|rect| turned.transform_rect_in(rect, &upright))
                        .collect();
                }
                capture::Damage::Unchanged => return false,
                capture::Damage::Unknown => {
                    frame.failed();
                    return true;
                }
            }
        }

        let source = capture::Source::Elements {
            elements: &elements,
            clear,
            transform,
        };
        let copied = match capture::copy_frame(renderer, &buffer, capture, size, scale, source) {
            Ok(copied) => copied,
            Err(err) => {
                // The tracker saw changes that were never delivered: the
                // next frame starts over with a new one, all damaged.
                capture.screencopy_trackers.remove(&key);
                err.log("screencopy");
                frame.failed();
                return true;
            }
        };
        make_room(
            &mut self.capture.screencopy_presented,
            &presented_key,
            |k| &k.0,
        );
        self.capture
            .screencopy_presented
            .insert(presented_key, shown);
        let (hi, lo, nanos) = capture::split_timestamp(shown);
        let frame = frame.clone();
        let wanted = frame.clone();
        self.when_copied(
            copied,
            move || wanted.is_alive(),
            move |state, result| {
                if let Err(err) = result {
                    state.capture.screencopy_trackers.remove(&key);
                    // The next one may wait already.
                    state.capture_due = true;
                    err.log("screencopy");
                    frame.failed();
                    return;
                }
                // Rows come out top-down for both buffer kinds (`copy_frame`).
                frame.flags(Flags::empty());
                for rect in damage {
                    frame.damage(
                        rect.loc.x as u32,
                        rect.loc.y as u32,
                        rect.size.w as u32,
                        rect.size.h as u32,
                    );
                }
                frame.ready(hi, lo, nanos);
            },
        );
        true
    }

    /// Queue a screencopy frame whose permission was granted (`permissions.rs`).
    pub(crate) fn enqueue_screencopy(&mut self, resource: &ZwlrScreencopyFrameV1) {
        if !resource.is_alive() {
            return;
        }
        let output = resource.data::<FrameData>().and_then(|data| {
            data.locked()
                .as_ref()?
                .output
                .upgrade()
                .filter(|output| self.space.output_geometry(output).is_some())
        });
        let Some(output) = output else {
            resource.failed();
            return;
        };
        // One frame of a client's per output waits at a time: each region
        // keeps its own pace (`PresentedKey`), so many regions asked at once
        // would each be rendered at every refresh.
        let waiting = self.capture.screencopies.iter().any(|frame| {
            frame.id().same_client_as(&resource.id())
                && frame_output(frame).as_ref() == Some(&output)
        });
        if waiting {
            debug!(
                output = output.name(),
                "screencopy: a frame of this client's waits already"
            );
            resource.failed();
            return;
        }
        self.capture.screencopies.push(resource.clone());
        self.capture_indicator_changed();
        if self.output_off(&output) {
            // No frame comes: copied in this iteration's `after_frames`,
            // what the output would show (a lock screen's background taken
            // from a sleep hook, the monitors off already).
            self.capture_due = true;
            return;
        }
        // Copied after the next frame (`after_frames`): at most once per
        // refresh however fast a client asks, as with damage. Its output's
        // frame, which may well have nothing new (`redraw::Content::Maybe`).
        self.request_redraw_as(&output, crate::redraw::Content::Maybe);
    }

    /// Whether a frame waits on an output that's off, copied once a second
    /// (`process_screencopy`, `schedule_hidden_frames`).
    pub(crate) fn screencopy_waits_on_an_output_off(&self) -> bool {
        self.capture
            .screencopies
            .iter()
            .any(|frame| frame_output(frame).is_some_and(|output| self.output_off(&output)))
    }

    /// Fail the pending frames of an output that went away.
    pub fn fail_screencopies_of(&mut self, output: &Output) {
        self.capture.screencopies.retain(|frame| {
            let gone = frame_output(frame).as_ref() == Some(output);
            if gone {
                frame.failed();
            }
            !gone
        });
        self.capture
            .screencopy_trackers
            .retain(|(_, name, ..), _| name != output.name().as_str());
        self.capture
            .screencopy_presented
            .retain(|(_, name, _), _| name != output.name().as_str());
    }
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Pila {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    crate::clients::privileged_global!();
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Pila {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwlrScreencopyManagerV1,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let (frame, overlay_cursor, output, region) = match request {
            manager::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => (frame, overlay_cursor, output, None),
            manager::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => {
                // A client's rectangle: a negative size or a place past the
                // limit fails the frame (the protocol has no error for it).
                let within = crate::surface_limits::position_ok(x.into(), y.into())
                    && crate::surface_limits::size_ok(width, height);
                if !within {
                    debug!(x, y, width, height, "screencopy: a region past the limit");
                    data_init.init(frame, Mutex::new(None)).failed();
                    return;
                }
                let region = Rectangle::new((x, y).into(), (width, height).into());
                (frame, overlay_cursor, output, Some(region))
            }
            _ => return,
        };
        let frame_state =
            state.screencopy_frame_state(resource, &output, overlay_cursor != 0, region);
        let size = frame_state.as_ref().map(|s| s.size);
        let frame = data_init.init(frame, Mutex::new(frame_state));
        match size {
            Some(size) => state.announce_screencopy_buffers(&frame, size),
            None => frame.failed(),
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, resource: &ZwlrScreencopyManagerV1, _: &()) {
        state
            .capture
            .screencopy_trackers
            .retain(|(m, ..), _| *m != resource.id());
        state
            .capture
            .screencopy_presented
            .retain(|(m, ..), _| *m != resource.id());
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for Pila {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &ZwlrScreencopyFrameV1,
        request: frame::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (buffer, with_damage) = match request {
            frame::Request::Copy { buffer } => (buffer, false),
            frame::Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        let output = {
            let mut frame_state = data.locked();
            let Some(frame_state) = frame_state.as_mut() else {
                // Failed at creation; nothing to copy into.
                return;
            };
            if frame_state.buffer.is_some() {
                resource.post_error(frame::Error::AlreadyUsed, "copy sent twice");
                return;
            }
            if !buffer_matches(&buffer, frame_state.size) {
                resource.post_error(
                    frame::Error::InvalidBuffer,
                    "the buffer doesn't match the advertised size or formats",
                );
                return;
            }
            frame_state.buffer = Some(buffer);
            frame_state.with_damage = with_damage;
            // An output unplugged since the frame was set up has no frame of its
            // own to come: fail now (`fail_screencopies_of` only fails the copies
            // already waiting when it goes).
            frame_state
                .output
                .upgrade()
                .filter(|output| state.space.output_geometry(output).is_some())
        };
        if output.is_none() {
            resource.failed();
            return;
        }
        state.authorize_capture(
            client,
            crate::permissions::PendingCapture::Screencopy(resource.clone()),
        );
    }

    fn destroyed(state: &mut Self, _: ClientId, resource: &ZwlrScreencopyFrameV1, _: &FrameData) {
        state.capture.screencopies.retain(|f| f != resource);
        state.cancel_pending_screencopy(resource);
    }
}
