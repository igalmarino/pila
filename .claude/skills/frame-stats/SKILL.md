---
name: frame-stats
description: What Pila's frame statistics log (RUST_LOG=pila::frames=debug, frame_stats.rs) and scripts/check report mean - idle, direct, torn, late, missed refreshes, GPU time, render-late latency, captures, copies, loop, uploads. Use when measuring a change to rendering, input or the event loop, or reading pila-check.log, pila-tty.log or a user's frame numbers.
---

# Frame statistics

The performance budget and rules live in `CLAUDE.md` (*Performance pillar*). This guide explains
how to read the metrics logged by `RUST_LOG=pila::frames=debug` (`frame_stats.rs`) and summarized
by `scripts/check`.

## Per-output frame lines (every 5 s)

- **`frames`, CPU average/max, and slow frames:** Drawn frames per output, their mean and worst
  CPU time, plus an individual log line for any frame exceeding half the refresh period. Use
  `RUST_LOG=pila::frames=trace` to log every individual frame.
- **First frame after setup:** The first frame after an output is connected, powered on, mode-set,
  or restored after a VT switch includes swapchain/modeset setup; it is logged separately and
  excluded from the budget.
- **`idle`:** Redraw passes that found nothing new to present, along with their summed CPU time (`idle_cpu_ms`)
  (`scripts/check` reports them per output).
- **Missed and `late` refreshes:** Vblanks skipped while an animation runs, plus (on bare metal)
  any frame requested in time that presented a vblank late (`late`), animated or not. On bare
  metal this is measured directly from DRM vblank sequences; in nested mode it is estimated from
  gaps over 1.5 refresh periods (since the host controls presentation).
- **`gpu_frames`, `gpu_avg_ms`, `gpu_max_ms`:** The frames timed and their GPU time, from frame submission until its native fence signals
  (non-blocking; unavailable on software renderers). A frame over half the period logs
  `slow frame on the GPU`. Reported per output by `scripts/check` as
  informational—the 4 ms budget applies to CPU time.
- **`queue_avg_ms`, `queue_max_ms` (bare metal):** The frame's KMS commit (Smithay's
  `queue_frame`, the page flip's ioctl), part of its CPU time: a slow frame with a big `queue` lost
  its time in the driver, not in Pila (some drivers make the commit wait). Reported per output by
  `scripts/check`, not judged; zero nested and headless.
- **`direct` (bare metal):** Frames presented directly from a client buffer on the primary plane
  without compositing. Rejections and format changes log separately when state changes:
  `direct scanout refused` (format and modifier) and `dmabuf feedback` (`scanout` tranche changes).
- **`torn` (bare metal):** Asynchronous page flips for fullscreen apps with vsync disabled (such as
  `vkcube`); torn frames never count as missed refreshes.
- **Late rendering (`render-late`, `udev/render_late.rs`, bare metal):** In steady scenes, Pila
  holds frames and renders later in the period (half a period before the vblank at the latest). Logs
  and `scripts/check` report held frame counts (`held`), margins (`margin_avg_ms`, `margin_max_ms`),
  spare time before vblank (`spare_frames`, `spare_avg_ms`, `spare_min_ms`), and end-to-end latency
  (`latency_frames`, `latency_avg_ms`, `latency_max_ms`: redraw request to presenting vblank;
  `scripts/check` leaves out the 5-second intervals that tore, whose frames show at once and would
  pull the average to near zero). Run `PILA_CHECK_RENDER_LATE=false scripts/check` to compare
  against immediate rendering.

## Separate subsystem lines

- **`captures`:** Screen-capture frames rendered after outputs (`scripts/check` exercises this via
  `scripts/capture-stream`); held to the same 4 ms average CPU budget.
- **`loop`:** Event-loop post-frame housekeeping (`after_frames`: taskbars, IPC, `Space` updates),
  paced by events rather than frames.
- **`uploads` (`upload.rs`):** Client shared-memory buffers uploaded to the GPU on commit rather
  than mid-frame. One over 8 ms also logs `slow upload` with the buffer's `width` and `height`;
  `room for uploads` logs the buffers reserved for them (`Pila::reserve_uploads`).
- **`gamma` (bare metal, `udev/gamma.rs`):** One line per gamma change: the `ms` it held the event
  loop and `how` (a commit, which doesn't wait, or the blocking ioctl). `scripts/check` holds the
  commits to its budget and only reports the ioctls.
- **`connector scan` (bare metal, `udev/outputs.rs::scan_connectors`):** One line per scan (the udev change
  events of a GPU read in one loop iteration, startup, the session back; more than one event is
  said first: `udev change events, one connector scan`, `events`): `probe_ms` is the kernel
  probing every connector (EDID over DDC), `total_ms` adds setting outputs up or dropping them.
  It runs on the event loop: a probe of more than a couple of ms, or bursts of scans, delay frames
  due meanwhile.
- **`copies` (`Pila::when_copied`):** Event-loop time spent finishing GPU read-backs into shared
  memory (mapping read-backs and writing portal-share buffers; regular capture buffers and
  screenshots are written off-loop on `copy_thread.rs`, keeping event-loop time around ~0.05 ms).

`scripts/check` enforces an **8 ms** per-event ceiling on both `uploads` and `copies` (half a 60 Hz
refresh period, matching `render-late`'s margin) because both run on the event loop and can delay
frames due at the same time.
