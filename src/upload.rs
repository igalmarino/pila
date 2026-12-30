//! Clients' shm buffers uploaded when they're committed, not in the frame that
//! shows them (see "Uploads" in docs/ARCHITECTURE.md).
//!
//! A buffer in shared memory reaches the GPU as a copy the CPU makes
//! (`GlesRenderer::import_shm_buffer`: `glTexImage2D`, `glTexSubImage2D` of its
//! damage). Smithay makes it when the frame's elements are built, so a frame
//! showing a whole-screen picture (swaybg's, a fullscreen foot scrolling) pays
//! milliseconds for it on top of its own work, and on bare metal a frame held to
//! be drawn close to its vblank (`udev/render_late.rs`) may miss it. Made at the
//! commit instead, which comes early in the period, the copy is done when the
//! frame is built and finds the texture there (Smithay keeps it per renderer:
//! the one `Backend::renderer` lends is the one frames build their elements
//! with). Its time is counted apart, `uploads` on `pila::frames`.
//!
//! The GPU then copies the picture into the texture, and is sent that work at
//! once (`glFlush`): left queued, it started only as the frame was submitted.
//! On an Intel UHD 730 at 4K that was some 8 ms later, and a fullscreen foot's
//! 33 MB, 17 to 18 ms of GPU there, missed one refresh in three.
//!
//! Only for what a frame would upload anyway: a surface shown on an output
//! (not a minimized window, nor one on another workspace; while locked, only
//! a lock surface), once between frames (a client committing faster than the
//! outputs refresh leaves the rest to the frame, as before: Smithay gives the
//! frame the damage since the last commit uploaded).

use std::cell::Cell;
use std::time::Instant;

use smithay::backend::renderer::{
    buffer_type,
    gles::GlesTexture,
    utils::{import_surface_tree, RendererSurfaceStateUserData},
    BufferType, ContextId, Renderer,
};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::compositor::{
    is_sync_subsurface, with_states, with_surface_tree_downward, TraversalAction,
};

use crate::{sync::Locked, Pila};

/// The frame (`Pila::frames_drawn`) after which a surface's buffer was last
/// uploaded at its commit: one upload per surface between frames.
#[derive(Default)]
struct UploadedAfter(Cell<Option<u64>>);

impl Pila {
    /// Upload the shm buffers `surface`'s commit brought, if a frame will
    /// show them (see the module docs). Called from the commit handler.
    pub fn upload_committed(&mut self, surface: &WlSurface) {
        // A sync subsurface's state applies with its parent's commit.
        if is_sync_subsurface(surface) {
            return;
        }
        if self.is_locked() && !self.is_lock_surface(surface) {
            return;
        }
        if self
            .surface_outputs(surface)
            .is_none_or(|outputs| outputs.is_empty())
        {
            return;
        }
        let frame = self.frames_drawn;
        let uploaded = with_states(surface, |states| {
            states
                .data_map
                .get::<UploadedAfter>()
                .is_some_and(|after| after.0.get() == Some(frame))
        });
        if uploaded {
            return;
        }
        // Most clients' buffers are dmabufs: no renderer asked for them.
        if !needs_upload(surface, None) {
            return;
        }
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        let Some(mut renderer) = backend.renderer() else {
            return;
        };
        if !needs_upload(surface, Some(&renderer.context_id())) {
            return;
        }
        let size = with_states(surface, |states| {
            states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|s| s.locked().buffer_size())
                .map(|sz| (sz.w, sz.h))
        });
        let started = Instant::now();
        if let Err(err) = import_surface_tree(&mut *renderer, surface) {
            // The frame tries again.
            tracing::debug!(%err, "a committed buffer couldn't be uploaded");
        }
        // The driver only queues the GPU's part of the copy (its fences don't
        // submit it): sent now, or it starts with the frame's own work.
        let flushed = renderer.with_context(|gl| {
            // SAFETY: a plain flush in the renderer's current context.
            unsafe { gl.Flush() };
        });
        if let Err(err) = flushed {
            tracing::debug!(%err, "an upload couldn't be sent to the GPU ahead of the frame");
        }
        let cpu = started.elapsed();
        drop(renderer);
        with_states(surface, |states| {
            states
                .data_map
                .get_or_insert(UploadedAfter::default)
                .0
                .set(Some(frame));
        });
        self.early_uploads += 1;
        self.record_upload(cpu, size);
    }

    /// Make room in the renderer for uploads of a whole-screen buffer
    /// (Smithay's `GlesRenderer::reserve_shm_uploads`), so its commit finds
    /// the room ready (swaybg's first picture, a window made fullscreen)
    /// instead of paying for it on the event loop: the largest output's
    /// pixels at 4 bytes each, as clients draw them. On a fractional scale
    /// that's at the integer scale above it, which clients without
    /// fractional-scale-v1 draw at (`scale::buffer_scale`; GTK 3's and
    /// Qt 5's, in shared memory): 2.56 times the pixels at 1.25. That room
    /// is kept whether such a client runs or not, the price of none of them
    /// paying for it later: a copy that has to grow its buffer takes about
    /// twice as long (11 to 13 ms against 5 to 6 for a 4096x2304 buffer on
    /// a Renoir APU), and with the room at the output's own pixels each
    /// step of such a client's window made larger did ("Uploads" in
    /// docs/ARCHITECTURE.md has the measurements).
    ///
    /// Uploads past the room still go through the buffers, which grow for
    /// them by doubling (a window across outputs, a format of 8 bytes a
    /// pixel), up to a limit: every output's pixels together, as drawn, at
    /// 8 bytes each. Larger ones, which no window on screen needs, are
    /// copied without the buffers rather than leave them that large for
    /// good. Room and limit are each buffer's: the two together hold twice
    /// them.
    ///
    /// Called whenever the outputs may have changed: asking again for the
    /// room that's there costs nothing, and a buffer short of it (new, or
    /// emptied by an upload whose memory couldn't be had) or past the limit
    /// (fewer outputs, a lower scale) is made the room's size.
    pub fn reserve_uploads(&mut self) {
        // Each output's pixels as a client told only its integer scale
        // draws them: its logical size times that scale, each way. No fewer
        // than its own, which a client told its fractional scale draws.
        let drawn: Vec<usize> = self
            .space
            .outputs()
            .filter_map(|output| {
                let size = self.space.output_geometry(output)?.size;
                let scale = crate::scale::buffer_scale(crate::scale::output_scale(output)) as usize;
                Some(size.w.max(0) as usize * scale * size.h.max(0) as usize * scale)
            })
            .collect();
        let Some(largest) = drawn.iter().max() else {
            return;
        };
        let bytes = largest * 4;
        let limit = drawn.iter().sum::<usize>() * 8;
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        let Some(mut renderer) = backend.renderer() else {
            return;
        };
        let made = renderer.shm_upload_buffers_made();
        let started = Instant::now();
        match renderer.reserve_shm_uploads(bytes, limit) {
            Ok(reserved) => tracing::debug!(
                target: "pila::frames",
                bytes,
                limit,
                reserved,
                made = renderer.shm_upload_buffers_made() - made,
                cpu_ms = started.elapsed().as_secs_f64() * 1000.0,
                "room for uploads"
            ),
            Err(err) => tracing::warn!(%err, "no room made for uploads"),
        }
    }
}

/// Whether a surface of `surface`'s tree shows an shm buffer that has no
/// texture yet on the renderer of `context` (any shm buffer, with `None`).
fn needs_upload(surface: &WlSurface, context: Option<&ContextId<GlesTexture>>) -> bool {
    let needed = Cell::new(false);
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| {
            if needed.get() {
                return;
            }
            let Some(state) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                return;
            };
            let state = state.locked();
            needed.set(
                state
                    .buffer()
                    .is_some_and(|buffer| matches!(buffer_type(buffer), Some(BufferType::Shm)))
                    && context.is_none_or(|context| {
                        state.texture::<GlesTexture>(context.clone()).is_none()
                    }),
            );
        },
        |_, _, _| !needed.get(),
    );
    needed.get()
}
