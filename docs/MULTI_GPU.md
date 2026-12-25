# Multi-GPU architecture and rollout plan

This document tracks Pila's transition from single-GPU rendering (`udev/`, where the seat's primary
GPU both renders and scans out) to Smithay's `GpuManager` and `MultiRenderer`, enabling monitors
connected to secondary GPUs (such as a hybrid laptop's HDMI port wired to a discrete GPU or a dock
with its own GPU).

**Current status:** Steps 1 and 2 are implemented (step 2 is gated behind `other-gpus = true`, off
by default), and step 3 is implemented for primary-GPU outputs. Multi-GPU output support has not yet
been tested on real dual-GPU hardware. Read alongside `docs/ARCHITECTURE.md` (*Bare metal*,
*Render loop*, *Screen capture*, *Blur*, *Rounded corners*, *Shadows*).

## Starting point (before step 1)

- `GlesRenderer` appeared 96 times across 12 files: `render.rs` (38), `rounded.rs` (14),
  `capture.rs` (11), `blur.rs` (9), `winit.rs` (5), `udev/mod.rs`, `headless.rs`, and `backend.rs`
  (4 each), `decoration.rs` (3), `window_menu.rs` (2), and `udev/outputs.rs` and `udev/draw.rs`
  (1 each).
- `PilaRenderElement` (`render.rs`) is generated with `render_elements!` over `GlesRenderer`: client
  surfaces, solid colors, memory buffers (title bars and window menu),
  `TextureRenderElement<GlesTexture>` (animation snapshots and blurred backdrops), and Pila's custom
  elements.
- Three subsystems use GL APIs beyond Smithay's generic `Renderer` traits:
  - `rounded.rs`: custom shaders (`compile_custom_texture_shader`, `compile_custom_pixel_shader`)
    drawn through `GlesFrame` (`render_texture_from_to` with `GlesTexProgram`,
    `render_pixel_shader_to`) by `RoundedSurface`, `RoundedSolid`, and `ShadowElement`.
  - `blur.rs`: custom shaders, offscreen `GlesTexture`s, and raw GL calls through
    `GlesRenderer::with_context` (wrap modes and filters).
  - `capture.rs`: EGL dmabuf render formats, binding client dmabufs, `ExportMem` read-backs into
    shared memory, and bare-metal blitting of the freshly composited DRM frame
    (`blit_frame_result`, `GlesTarget`).
- `udev/mod.rs` owned a single `GbmDevice`, `GlesRenderer`, and `DrmOutputManager` with outputs
  keyed by CRTC; dmabuf feedback, capture dmabuf targets, and `linux-drm-syncobj` all pointed at
  that one device.
- `Backend::renderer()` handed out that single renderer for dmabuf test-imports, captures, blur,
  and animation snapshots.

## Target architecture

Following Smithay's multigpu design, **all rendering happens on the primary GPU; secondary GPUs only
scan out.** For any output on a secondary GPU, `GpuManager::renderer(&primary, &target, format)`
returns a `MultiRenderer` that renders on the primary GPU and copies the finished frame to a buffer
the target GPU can scan out. Rendering on the GPU that drives the monitor instead, which saves the
copy, is a possible later step (listed in [ROADMAP.md](ROADMAP.md)) that waits for a dual-GPU
tester.

- `UdevData` owns a `GpuManager<GpuApi>` (`udev/gpus.rs`: Smithay's
  `GbmGlesBackend<GlesRenderer, DrmDeviceFd>`, wrapped) plus per-device
  (`DrmNode`) `DrmOutputManager`, GBM device, and connector scanner. Outputs are keyed by
  `(DrmNode, crtc::Handle)`.
- Offscreen work (blur, animation snapshots, screen captures, `render::warm_up`) borrows the
  primary GPU's `GlesRenderer` via `GpuManager::single_renderer(&primary)` (followed by `as_mut()`),
  exposed outside the backend through `Backend::renderer`'s `RendererRef`. All offscreen textures
  remain `GlesTexture`s on the primary GPU.
- Primary-GPU outputs render directly on that `GlesRenderer`. Secondary-GPU outputs render through a
  `MultiRenderer` for `(primary, target)` using a thin wrapper element (below).
- The nested (`winit`) and headless backends keep a plain `GlesRenderer`.

## Wrapper element instead of generic render code

Because all rendering stays on the primary GPU, every element Pila builds for the primary's
`GlesRenderer` can draw onto a `MultiRenderer` frame directly: Smithay implements `AsMut` on both
`MultiFrame` and `MultiRenderer`, exposing the inner `GlesFrame` via `frame.as_mut()`.

A single wrapper, `PrimaryGpuElement` (`udev/`), wraps a `PilaRenderElement` and implements
`RenderElement<MultiRenderer>` by delegating to that `GlesFrame` (mapping errors to
`MultiError::Render`). Its `underlying_storage` returns `None`, so secondary outputs never attempt
direct scanout. This keeps `render.rs`, `rounded.rs`, `blur.rs`, `capture.rs`, `decoration.rs`,
`window_menu.rs`, and the nested/headless backends concrete on `GlesRenderer`, avoiding roughly a
hundred generic-parameter changes across a dozen files for no practical gain.

The trade-off is borrowing ergonomics: the primary `GlesRenderer` must live inside `GpuManager`
(so client-imported textures belong to the same GL context used to draw frames), and `GpuManager`
only lends it out via a `MultiRenderer` guard (`single_renderer(&primary)` + `as_mut()`).
Consequently, `Backend::renderer()` returns `Option<RendererRef>`—a guard that dereferences to
`GlesRenderer` and holds that borrow on bare metal (returning `None` if `GpuManager` cannot lend
it).

## Implementation steps

Each step keeps the test suite green and preserves `scripts/check --nested` frame budgets.

1. **`GpuManager` with a single GPU (done):** `udev/` creates a
   `GpuManager<GpuApi>` (`udev/gpus.rs`, over Smithay's `GbmGlesBackend`) holding the primary GPU
   and borrows its renderer through `RendererRef`. The primary GPU is the one `render-gpu` names, else the boot
   GPU if it can render (has a render node), else the first card that can; with no boot GPU (a
   system on a chip), the first card with connectors that can also render, else the first with
   connectors that isn't a firmware framebuffer
   (`simpledrm` and the like, by their driver: `FIRMWARE_DRIVERS`), else the first that can render
   (`udev/primary.rs`). Rendering behavior on single-GPU bare metal is unchanged,
   verified with `scripts/check` on a TTY and `vkms.yml`.
2. **Secondary GPUs (done, behind `other-gpus = true`):**
   - Each GPU's DRM device and connector scanner live in a `GpuDevice` inside `UdevData::devices`,
     and outputs are keyed by `OutputId` (device node + CRTC) across gamma, output power, failure
     recovery, and vblank handling (`frame_finish`).
   - With `other-gpus = true` (`udev/secondary.rs`, re-evaluated on config reload via
     `apply_other_gpus`), Pila opens every GPU on the seat and scans its connectors
     (`scan_connectors`). `UdevEvent::Added` and `UdevEvent::Removed` hotplug GPUs (unplugging
     their outputs cleanly), and VT switches pause and resume every device.
   - Display devices are keyed by their primary node and GPUs in the `GpuManager` by render node:
     one render node may serve several display devices (a system on a chip's display controller),
     and leaves the manager only when none uses it (`UdevData::release_render_node`), also when
     adding a GPU fails partway.
   - Secondary-GPU outputs render via `GpuManager::renderer(&primary, &target, format)` and
     `PrimaryGpuElement`. Any cross-GPU copy overhead is included in that output's own frame
     statistics, and `scripts/check` logs whether Smithay used a dmabuf import or fell back to a
     CPU copy.
   - Exercised in CI (`vkms.yml`) with two `vkms` devices to verify device management and secondary
     outputs (though `vkms` does not test real hardware GPU-to-GPU copies).
3. **Client dmabuf feedback and scanout (partial):**
   - Per-surface dmabuf feedback (`DmabufFeedbackBuilder` with a scanout tranche) lets fullscreen
     clients allocate scanout-compatible buffers. This is implemented for primary-GPU outputs
     (`docs/ARCHITECTURE.md`, *Direct scanout*; `OutputSurface::scanout_feedback`;
     `dmabuf_imported` tags imported dmabufs with the primary device for Smithay's
     `GbmFramebufferExporter`).
   - Secondary-GPU outputs do not yet attempt direct scanout (`PrimaryGpuElement` returns `None`
     from `underlying_storage`). Remaining work: decide whether secondary outputs should scan out
     cross-GPU client buffers and advertise a matching scanout tranche.
   - `linux-drm-syncobj` remains on the primary GPU. Screen captures also stay on the primary GPU:
     the composited-frame blit (`take_composited`) runs only on primary outputs, while secondary
     outputs render captures from the scene.

## Risks and trade-offs

- **Frame budget:** Secondary outputs incur a cross-GPU copy (a dmabuf import on the target GPU, or
  a CPU copy if formats/modifiers don't match). Because the copy happens inside Smithay's
  `render_frame`, it cannot be timed separately: CPU copy time counts toward that output's 4 ms
  CPU budget, and GPU copy time is included in its `gpu_*` fence metrics.
- **Formats and modifiers:** Cross-GPU dmabuf import requires a format and modifier supported by
  both devices. Without a match, Smithay logs `"Falling back to cpu-copy"` (at `info`) and copies
  through system memory, which is too slow for 4K at 60 Hz. `scripts/check` reports which path was
  used.
- **Software renderers:** `llvmpipe` crashes if it tries to sample a dmabuf imported from another
  device (Mesa maps it as a dumb buffer, which the kernel rejects, triggering a shader segfault
  observed in `vkms.yml` with two `vkms` devices). Smithay excludes software renderers from dmabuf
  imports only via `EGL_MESA_device_software`, which `kms_swrast` does not report. `udev/gpus.rs`
  additionally detects software renderers by GL renderer name and forces memory copies (worth
  reporting upstream to Smithay).
- **Explicit sync across devices:** Copy synchronization relies on Smithay's internal fences;
  Pila's `wait_for_client_rendering` (implicit fences and syncobj acquire points) targets the
  primary GPU only.
- **Drivers and power management:** Proprietary NVIDIA GBM behavior on either side of a hardware
  copy (single-GPU NVIDIA has been confirmed on a tester's GTX 1060; a cloud Tesla T4 as the
  primary GPU, below) and waking a sleeping discrete GPU under runtime PM both need real-hardware
  validation. NVIDIA's driver renders to no linear buffer (EGL lists `LINEAR` as external-only and
  GBM won't allocate one to render to), so a copy from it needs a tiled modifier the other GPU can
  import. Hybrid laptops are the primary target, while
  the development machine (AMD Renoir) has only a single GPU.
- **Vblank pacing:** Each output already paces itself on its own vblanks, and a secondary output's
  vblank naturally waits for its copy to finish. `idle_wait` and `late_refreshes` are already
  per-output and carry over cleanly.

## What cannot be tested locally

- The dev container has no seat, and the headless backend has only one renderer, so real multi-GPU
  paths cannot be verified there. Step 1 is verified with `scripts/check` on a single-GPU TTY;
  real hardware validation of steps 2 and 3 requires testers with dual-GPU machines and displays on
  both GPUs.
- CI (`vkms.yml`) covers part of step 2 by hotplugging a second virtual `vkms` GPU via configfs,
  exercising device lifecycle and secondary outputs (rendering on `llvmpipe`, copying through
  memory, and scanning out on `vkms`), but not hardware dmabuf copies between physical GPUs.
- A rented cloud GPU (EC2 g4dn: an NVIDIA Tesla T4 with no connectors, Ubuntu 26.04) ran step 2
  with a hardware primary: the T4 rendering, with NVIDIA's driver (595) and with nouveau and Mesa's
  NVK (zink), for a `vkms` device made through configfs after boot, with `other-gpus = true`.
  Outputs came up, a second connector plugged in and out while running, and `scripts/check`'s
  functional checks passed. Frames reached `vkms` through memory (it can't import the T4's
  buffers), so its frame times don't stand for a real hybrid laptop. The VM's boot framebuffer
  (`simpledrm` on its VGA device, `card0`) was unbound for the run: Smithay's `primary_gpu` takes
  the boot VGA device's card even when it can't render. Pila now chooses for itself
  (`udev/primary.rs`): the boot GPU only if it has a render node, else the first card that has
  one, or the one `render-gpu` names. With no boot GPU, a card with connectors goes
  first (one that can also render before a display alone): a system on a chip's GPU (panfrost, etnaviv) is a card with no connectors, and its
  display controller one with no render node. A firmware framebuffer is passed over there too,
  by its driver, since the VM's `simpledrm` showed no `boot_vga`.
