# Roadmap

This is Pila's roadmap: what's planned next, what is waiting on hardware testers or upstream
projects, and what is explicitly out of scope. It is updated with each release; see
[CHANGELOG.md](https://github.com/igalmarino/pila/blob/main/CHANGELOG.md) for completed work.

Last updated for **0.15.0** (2026-12-09). Pila is currently alpha and usable day to day on its
development machine (covering window management, Xwayland, workspaces, snapping, rules, input
methods, screen capture, browser tabs dragged out into windows, desktop shells and tools like
waybar, its own text in Spanish and Simplified Chinese, and bare-metal rendering with direct
scanout), backed by over 2,000 tests (and the settings app's own) and real-app checks. What
remains is mostly hardware testing and protocols Pila doesn't implement yet.

## Now: the next release

0.13.0 brought **Pila Settings** (`pila-settings`), the [settings app](MANUAL.md#the-settings-app),
with its packages and `pila-desktop` pulling it in, and a security pass (programs' keys ignored on
the lock screen, included config files and the IPC socket kept to their owner, no X11 display in an
unsafe `/tmp/.X11-unix`); 0.14.0 gave the app a search, and a pass of tests over both; 0.15.0 was
mostly fixes, to the settings app's saves and the login session's logging among them. The next
release renames what read ambiguously (config keys and the snapping action, whose old names are
still read, with a warning, and an IPC field, whose old name is gone) and has packages for the
latest release of each distro alone
([CHANGELOG](https://github.com/igalmarino/pila/blob/main/CHANGELOG.md)). Pila Settings is still a
preview: Pila checks everything it writes, and its pages are tested as a person uses them. Its
Spanish and Simplified Chinese are first drafts: a native speaker's review of the Chinese is
welcome, as Pila's own had ([discussion #19](https://github.com/igalmarino/pila/discussions/19)).

There are no small CI-testable items queued right now. What the test suite still doesn't cover
(`scripts/coverage`: 88.5 % of Pila's lines, 92.7 % of the settings app's with `--settings`) is
mostly the bare-metal backend—which requires a TTY session—and GPU error paths that need a
failing driver.

## Next

User-requested features get priority here.

- **More built-in desktop portals**
  ([discussion #12](https://github.com/igalmarino/pila/discussions/12)): Screen sharing has been
  built into Pila since 0.9.0, followed by single-window sharing, app screenshots, the color
  picker, and global shortcuts in 0.9.1. Next up, if apps need it: the `RemoteDesktop` portal,
  its input through libei.

## Waiting for hardware and testers

Pila is developed on a single AMD laptop with an external monitor. These items are either
implemented or ready to work on once someone can test them on real hardware; comment on
[issue #1](https://github.com/igalmarino/pila/issues/1) if you can help. What has been tested so
far, and by whom, is in [TESTERS.md](TESTERS.md).

- **Monitors on a second GPU** (`other-gpus = true`, disabled by default): Untested on a real
  dual-GPU machine (a cloud NVIDIA T4 rendering for a virtual `vkms` display works, with frames
  copied through memory). Once basic multi-GPU is verified, with a tester: client buffers scanned
  out directly on secondary-GPU outputs (a scanout tranche in their dmabuf feedback), no cursor
  plane on USB DisplayLink monitors (`evdi`), and, as a later step, rendering on the GPU that drives
  the monitor instead of copying frames from the primary one ([MULTI_GPU.md](MULTI_GPU.md)).
- **A primary GPU that comes late or goes away:** a machine whose only display device at startup
  is `simpledrm` (the GPU's driver loads later), or whose rendering GPU is removed. Pila would wait
  for a GPU that can render without blocking, or exit cleanly so the session restarts.
- **NVIDIA** beyond the tested GTX 1060 and a cloud Tesla T4 (Turing: NVIDIA's driver and
  nouveau with NVK), on real monitors, as well as hybrid-graphics laptops.
- **Built but never run on hardware that takes these paths** (the development machine's doesn't):
  waiting for the render where KMS can't take its fence (NVIDIA drivers before 560.35.03,
  legacy KMS; asked for on [issue #1](https://github.com/igalmarino/pila/issues/1); legacy KMS
  runs weekly on `vkms` in CI, with a software renderer), the reset
  of a monitor another session left in HDR, a panel mounted sideways or upside down turned
  upright, and the `[input.trackpoint]` settings.
- **Touchscreens** (`wl_touch`): Currently, touch events only count as idle-resetting activity.
- **Drawing tablets** (`tablet-v2`).
- **VR headsets** (`wp-drm-lease-v1`): Only if there is user demand.

## Bare metal, with a symptom or a TTY session

The bare-metal backend (`src/udev/`) can only be tested on real hardware from a TTY, so changes
there wait for a reported problem or a session set aside for testing them. Four are being watched:

- **Two refreshes missed once in a `scripts/check` run, not repeated in the next:** before 0.11.2,
  a frame held to render late was drawn 0.6 ms before its vblank while the session's first
  screenshot took 5.6 ms of CPU, and a workspace switch asked for 4.06 ms before a vblank missed it
  by its render and commit. If either comes back, those scenarios get a look with
  `RUST_LOG=pila::frames=trace`.
- **One refresh missed as Noctalia's blurred panel closed (after 0.11.2, one in 4,394 frames):**
  the frame was asked for 4.57 ms before the vblank, just past the 4 ms that counts as in time,
  and drawn at once, but showed one refresh late: with up to 1.5 ms of CPU and 2.1 ms of GPU per
  frame then, it could be ready only a few tenths of a millisecond before the vblank began. If it
  comes back, the `noctalia` scenario gets a look with `RUST_LOG=pila::frames=trace`.
- **One refresh missed as the overview opens or closes on two monitors (before 0.12.0, in two of
  four `scripts/check` runs):** the first frame of the overview's animation, drawn on both monitors
  at once, waited 14 to 16 ms in its KMS commit for the other monitor's flip, as a change of
  planes makes the driver (amdgpu) wait for every monitor's. Whether it does depends on how the
  two monitors' refreshes line up at that moment. A fix needs to know which plane the overview
  changes (`drm.debug` on a TTY).
- **Display devices without a real vblank:** a device that reports each page flip
  done the moment it's queued (seen on a CI runner's boot GPU next to vkms) lets Pila redraw as
  fast as it can while something changes, about 2,000 frames a second, and clients' frame
  callbacks follow. Real monitors aren't affected. The fix would detect flips completing well
  inside a refresh period and pace that device by a timer at its mode's rate: an exception to
  frames paced by vblank, so it waits for a device to test it on.

## Under consideration

Behaviors and features that could reasonably go either way. Each remains as it is unless users ask
for a change.

- **Screen sharing while locked:** An approved monitor share keeps streaming while the session is
  locked, showing the lock screen and pointer. Pausing it instead would be a small change if users
  prefer the other side to see nothing.
- **Screen readers** (accessibility): Orca works in GTK and Qt apps over AT-SPI, but on Wayland
  its own commands need the compositor's keyboard, which Pila doesn't offer yet. In order:
  - `org.freedesktop.a11y.KeyboardMonitor` on `org.freedesktop.a11y.Manager`, as mutter, KWin,
    niri and cosmic-comp serve it, so Orca can watch keys and grab its own.
    - Only the owner of `org.gnome.Orca.KeyboardMonitor` may use it, as cosmic-comp checks.
      Otherwise any unsandboxed program could log every key typed.
    - Nothing goes out while the session is locked.
    - Decided off the event loop's path: the signal leaves on a bus thread.
    - Served in a login session only, not nested.
    - Possibly also `PointerLocator`, for what's under the pointer.
  - Pila's own panels announced through AccessKit: first the share picker and capture prompt
    (consent must be heard), then the quit dialog, the switcher's selection and workspace
    switches. `accesskit_unix` uses zbus 5 where Pila uses zbus 6, so this waits on that cost or on
    AccessKit moving.
  - A default `Super+Alt+S` toggling Orca, as GNOME and niri bind it.
- **Screen magnifier** (accessibility): zooming an output around the pointer, with hit testing
  mapped through the zoom.
- **Push-to-talk keys for X11 apps:** forwarding chosen keys to X11 apps without focus (Discord or
  Mumble under Xwayland). It would be off by default and limited to apps the user names, since it
  lets an app see keys typed elsewhere.

## Waiting for other projects

- **`xdg-session-management` in `wayland-protocols`:** Once a crate release includes the generated
  module, Pila will drop its local scanner bindings (`src/session_protocol.rs`).
- **Standard replacements for wlroots protocols:** Each accepted wlroots protocol (layer shell,
  screencopy, foreign toplevel management, gamma control, output management and power, virtual
  keyboard, and input method) will be replaced by its `ext-` successor once available in
  `wayland-protocols` and Smithay (screencopy, whose successor Pila already has, once the tools that
  use it move to that one).
- **Upstreaming Smithay fork patches:** Once Smithay merges the fixes Pila currently carries (the
  list is in `Cargo.toml`: among them async page flips, reserving X displays separately from
  Xwayland, striped shared-memory uploads with preallocated pixel unpack buffers, and `xdg-foreign`
  surface lookup), Pila will switch back to upstream Smithay.
- **Direct scanout of OpenGL apps on AMD GPUs:** On AMD Renoir with Mesa 26.3.1 (`radeonsi`),
  fullscreen OpenGL apps (such as `kitty` or `weston-simple-egl`) keep a render-only compressed
  (DCC) buffer layout that the display engine cannot scan out, even after Pila advertises
  scanout-compatible formats via dmabuf feedback, forcing composited fallback. Pila logs these
  rejections under `pila::frames` (`direct scanout refused`, `dmabuf feedback`).
- **Post-close frame stall after torn fullscreen games on AMD APUs:** When a fullscreen game with
  vsync off (`vkcube`) exits on bare-metal `amdgpu`, Pila's next frame stalls for ~2.4 ms on the
  GPU copy engine (`sdma0`) while the kernel migrates or clears the game's memory and page tables
  wait (measured across 8 traces; the frame itself takes ~1 ms). At peak GPU clocks the stall
  halves, and with vsync enabled it doesn't happen. Roughly once in ten closes, it lands right
  before vblank and drops a refresh. This happens inside the driver, outside Pila's control.
- **Maintained font parser in `cosmic-text`:** `cargo audit` flags `ttf-parser` (pulled in by
  `cosmic-text`) as unmaintained (`RUSTSEC-2026-0192`, no security vulnerability). Pila will pick
  up the replacement in a future `cosmic-text` release.

## Not planned

- **Built-in desktop shell components:** Pila will not ship its own bar, launcher, on-screen
  display, wallpaper daemon, idle daemon, or screenshot tool. Standard tools (`waybar`, `fuzzel`,
  `swayosd`, `swaybg`, `swayidle`, `grim`, `slurp`) handle those well. Pila only draws what belongs
  in the compositor, such as title bars, the window switcher, and the overview.
- **Vendor protocols:** KDE, GNOME, and Hyprland protocols won't be added even if Smithay supports
  them, except KDE's server-side decorations, the only ones GTK knows (wlroots protocols are accepted only under the policy in
  [CONTRIBUTING.md](https://github.com/igalmarino/pila/blob/main/CONTRIBUTING.md)). Features
  without a standard protocol go through Pila's config and `pila msg`. GNOME's private D-Bus
  interfaces (Mutter's `ScreenCast` and `DisplayConfig`, GNOME Shell's `Screenshot`) are also out
  of scope.
- **Builds without X11 support:** Setting `[xwayland] enabled = false` and leaving Xwayland
  uninstalled already gives a completely X11-free session, and Pila's X11 code is pure Rust with no
  X library dependencies.
- **Breaking config or IPC changes without notice:** Config keys, actions, and `pila msg` requests
  and fields can be renamed or removed when a better design calls for it (0.10.0 removed two
  capture-permission requests), but never silently: each such change gets a `(breaking)` entry in
  `CHANGELOG.md` with how to adapt, and IPC changes bump `protocol` (see *Compatibility* in
  [CONTRIBUTING.md](https://github.com/igalmarino/pila/blob/main/CONTRIBUTING.md) and *Stability
  guarantees* in [IPC.md](IPC.md)).
