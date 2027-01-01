# scripts/check

`scripts/check` drives a real Pila instance with real programs—a terminal, `xterm`, `fuzzel`,
`grim`, and `waybar` (when installed)—over a 4K gradient wallpaper (`swaybg` + `python3`, when both are installed), then
judges the resulting log.

## Scenarios and checks

The workload exercises opening and closing windows, minimizing and maximizing, workspace switches,
opening and closing the overview, a launcher, a single screenshot, a live capture stream, a blurred
window, a fullscreen window, and—when the main terminal is `kitty`—a fullscreen `foot` window (which
uses shared-memory buffers uploaded to the GPU on each commit). Its `memory` scenario repeats one
cycle 13 times (a terminal opened, the overview opened and closed over it, a `grim` screenshot, the
terminal closed) and samples what Pila holds after cycles 3, 8 and 13 (`memory_sample`: `RssAnon`,
open files, and GPU memory from the kernel's DRM fdinfo, `drm-total-*` or the older `drm-memory-*`,
each DRM client once).

`scripts/check` prints `PASS` or `FAIL` for each check and exits `1` on any failure:
- All scenarios finished without a panic.
- Animations ran (`starts` on `pila::animation`).
- A terminal (`kitty` or `foot`) ran the window scenarios.
- The `blur` scenario's window rule gave the translucent window a backdrop (`blur: allocated`), and
  the `overview` scenario's overview glided open and closed.
- `swaybg`'s layer surface mapped, and `waybar`'s surfaces followed their layer rule (given a session
  bus where there's none; if it quits by itself, an `INFO` line has its last words).
- When `noctalia` is installed (the `noctalia` scenario: sealed off from a Noctalia of the session
  with its own `HOME` and runtime directory, its bar up, a notification, the control center and
  launcher opened and closed), its surfaces followed the preset's `noctalia-*` layer rule.
- `grim` captured an image, and the capture stream received frames.
- Memory: Pila's open files and GPU memory don't grow in both halves of the `memory` cycles (a
  leak does; a cache warming or the allocator keeping freed memory grows once). GPU memory may
  grow by up to 8 MiB a half, under a 1080p window's texture.
- Bare metal: monitors were identified from EDID.
- Frame statistics met the performance budget (on a GPU: under software rendering, llvmpipe, missed
  refreshes and CPU per frame are only reported, as `INFO`):
  - No missed refreshes (including late-shown frames).
  - Average CPU time per frame within 4 ms for outputs and (averaged overall) for captures.
  - Each client shm commit upload (`uploads`) and each event-loop capture read-back copy (`copies`)
    within 8 ms (half a 60 Hz refresh period, matching `render-late`'s margin, because both run on
    the event loop).
  - Bare metal: if a night-light client set gamma, non-blocking gamma commits stayed within budget.

Additional `INFO` lines report unjudged metrics:
- Blocking gamma commits (after a modeset, or on drivers without `GAMMA_LUT`).
- First frames after an output setup (excluded from the frame budget).
- Whether secondary-GPU outputs fell back to CPU copies.
- Idle redraw counts per output (`idle`, at most one per refresh on bare metal).
- GPU frame times per output (`gpu_avg_ms`, `gpu_max_ms`, when native fences are available).
- Bare metal: the KMS commit's share of each frame's CPU time per output (`queue_avg_ms`,
  `queue_max_ms`).
- Bare metal: per-output latency (leaving out intervals that tore, whose frames show at once),
  late-rendered frame counts, margins, and spare time before vblank.
- Event-loop post-frame housekeeping (`loop`): full-housekeeping frequency and CPU time.
- Pila's anonymous memory over the `memory` cycles (the allocator keeps memory freed, so it can
  grow without a leak), and when GPU memory couldn't be read (software rendering, an older kernel).
- Bare metal: direct scanout frame counts (`direct`) and torn frame counts (`torn`, via fullscreen
  `vkcube` with vsync off when installed).

## Options and installation

- `scripts/check --nested`: in a window of the current session (log `pila-check.log`); plain, from
  a TTY (log `pila-tty.log`).
- `scripts/check [...] <config.toml>`: the base config. On a TTY the default is the user's own,
  nested none (a relative `XDG_CONFIG_HOME` is ignored, as Pila ignores it). Its `[animations]`,
  rules, `workspaces`, `render-late`, `autostart` and capture permissions are left out (the checks
  expect animations on, their own rules, four workspaces and captures unasked), and so are its
  included files': the files Pila finds (`pila --check-config` with `RUST_LOG=pila::config=info`
  logs them, in order) are filtered the same way into copies the made config includes. The filter
  (`leave_out`) goes by TOML's spellings: quoted or spaced headers, dotted keys
  (`animations.enabled`) and inline tables or arrays at the top, values over several lines. With
  `--vrr`, an included file's `[[output]]` sections move into the made config (its own would replace
  that file's whole list); `outputs` finds them, and the ones it asks adaptive sync of, with the same
  scanner (`toml_functions`), so a spaced or quoted header counts too. A base Pila refuses stops it with Pila's error (exit 2), and so does the
  config it makes from it (exit 1): Pila would run on its defaults, the example's autostart among
  them. From a TTY in a checkout, where `scripts/tty` asks about a stale build only later, the
  refusal also names `target/release/pila` when it's older than the sources (`stale-build`): a key
  added since it was built may then be the cause.
- `scripts/check --judge <log>`: re-judge an existing log without running Pila.
- `scripts/check --vrr` (bare metal): requests adaptive sync on every monitor and verifies that VRR
  activates where supported, that Pila reports variable refresh (`refresh reported to clients` on
  `pila::frames`), and that VRR persists after `wlopm` powers monitors off and back on. (Visual
  confirmation of variable refresh remains manual.)
- `PILA_BIN`: run a specific `pila` binary. Otherwise `target/release/pila`, refused if
  `scripts/stale-build` finds a file it's built from newer than it (the code, `config.example.toml`,
  `po/`, `resources/`); `scripts/tty`, `scripts/apps` and `scripts/demo-video` ask it too, and
  `scripts/apps` asks `--settings` of `settings/target/release/pila-settings` (unless
  `PILA_SETTINGS_BIN` names one) when it runs the settings app.
- `PILA_CHECK_RENDER_LATE=false`: disable late rendering to compare latency.
- `PILA_CHECK_RUST_LOG`: append extra `RUST_LOG` directives (for example,
  `smithay::backend::drm::compositor=trace` to inspect direct scanout decisions).
- Installed as `pila-check` (via `scripts/install` and distro packages): detects whether it lives
  outside a `scripts/` directory, runs the `pila` binary next to it directly on bare metal (without
  `scripts/tty`), loads its helpers from `share/pila/check`, and writes logs to
  `~/.local/state/pila`.

`scripts/check` does not replace behavioral integration tests (`scripts/toplevel-action`,
`scripts/workspace-action`, and `scripts/capture-stream` are tiny stdlib Python helpers for
taskbar, pager, and capture actions; their Wayland wire, `scripts/wayland_wire.py`, installed
beside them, is `scripts/demo-record`'s and `scripts/sandbox-socket`'s too). Add a new scenario (a `mark "name begin/end"` block checked
with `section`, `has`, and `lacks`) only for bare-metal-only behavior or features that add
rendering load; visual checks stay with the user.

# scripts/apps

`scripts/apps [gtk4|settings|foot|kitty|weston-terminal|xterm|switcher|overview|fcitx5-foot|fcitx5-gtk4|noctalia ...]`
runs real applications one at a time inside a sealed headless Pila (temporary `HOME`, runtime
directory, and private D-Bus session bus, on one 1920x1080 output with
`PILA_HEADLESS_CHECK_INVARIANTS`) and drives them with real input over the control socket. Results
are saved in `pila-apps/<app>/`, and logs are checked for panics and protocol-error disconnects.

It catches behaviors that the synthetic test client doesn't exhibit (for instance, GTK 4 requesting
to leave fullscreen when a header-bar drag starts; once found, reproduce such bugs in an integration
test using the GTK-like helpers in `tests/common/client.rs`). Run it after changing grabs,
decorations, fill states, or input; CI also runs it on every push (`ci.yml`'s *Real apps* job,
uploading `pila-apps/` on failure). A behavior that only real apps show gets a step. Written in
stdlib Python; its control-socket client, `scripts/pila_control.py` (not installed), is
`scripts/demo-scenes`' too: a request Pila refuses (`ok: false`) or leaves unanswered stops the
run.
`PILA_APPS_RUST_LOG` sets the `RUST_LOG` of the Pila it runs (default
`info,pila=debug,pila::frames=info`), as `PILA_TEST_LOG` does for the tests.

- **Window drag/click checks (`gtk4`, `settings`, `foot`, `kitty`, `weston-terminal`, `xterm`):**
  `settings` is Pila's settings app (`settings/target/release/pila-settings`, or
  `PILA_SETTINGS_BIN`; skipped where it isn't built), whose libadwaita split view has a header bar
  over each pane. Verifies
  title-bar drags (Pila's or the app's own) and `Mod` + drags move windows by the exact pointer
  delta, clicks on the title bar don't move the window, and dragging a maximized or snapped window
  restores its size under the pointer—leaving no active grab, keyboard focus on the window, and no
  open popups.
- **`switcher` (`run_switcher`):** launches three `foot` windows (`--app-id switch-a` …) and checks
  `switcher_view` state: quick `Super+Tab` doesn't show the overlay; holding `Super` + `Tab` shows
  centered live-preview tiles (`switcher.png`) while keeping keyboard focus on the target; tapping
  `Tab` advances; releasing `Super` closes it on the selected window; and holding `Alt+Tab` and
  clicking the last tile switches to the least recent window and leaves no grab. Run after changing
  `switcher.rs` or `switcher_view.rs`.
- **`overview` (`run_overview`):** launches two `foot` windows and GTK 4's widget factory (when
  installed) with animations enabled and checks `overview` state: `Super+w` spreads windows without
  overlap below the workspace thumbnail strip (`overview.png`); clicking a window focuses it cleanly;
  reopening and dragging a window onto workspace 2's thumbnail moves it there while keeping the
  overview open; `Escape` closes it; and pushing the pointer into the top-left hot corner toggles
  it. Run after changing `overview.rs` or its input paths.
- **`fcitx5-foot` and `fcitx5-gtk4` (`run_ime`):** skipped if `fcitx5` or Rime's `luna_pinyin` is
  missing. Starts `fcitx5` in the sealed `HOME` with only `luna_pinyin` (deploying all Rime schemas
  takes minutes; readiness is detected via `last_build_time` in `user.yaml`) and blur enabled
  (`blurred` theme copy). Drives `foot` (writing typed text to a file) or GTK Demo's text field
  (read via clipboard), verifying: `fcitx5` attaches and takes keyboard focus; typing `nihao` shows
  the candidate popup beside the text cursor on screen (including GTK's zero-width cursor rectangle,
  which Smithay preserves since 54cf9c10) with a blurred backdrop (`blur.entries`; skipped if
  `fcitx5`'s code lacks `ext-background-effect`, as Ubuntu 24.04's 5.1.7 does); `Space` commits
  `你好`; `Super+f` still makes the window fullscreen; and in GTK a context menu opens and closes on `Escape` without
  leaving a grab. Container CJK fonts (`wqy-microhei`, `noto-fonts-cjk`) keep `candidates.png`
  readable. Run after changing `input_method.rs`, keyboard input, grabs, popup rendering/blur, or
  the Smithay rev.
- **`noctalia` (`run_noctalia`):** skipped if `noctalia` is missing. Runs Noctalia on two outputs
  with `resources/noctalia.toml` plus `[permissions] enforce = true` (and an allow rule for `grim`,
  which takes the screenshots), with its template for Pila's colors enabled in its config
  (`resources/noctalia-template.toml`, written next to the config for the preset's `include`), and
  checks, mostly through the preset's bindings: `pila msg colors` leaves the example's colors for
  its palette's and follows its `theme-mode-toggle` (the workload finds `pila` as
  `PILA_APPS_BIN`); its bar and wallpaper on every output; `Super+d` gives its launcher the keyboard and `Escape` takes it back;
  `Super+s` opens its control center; `Super+comma` opens its settings window with Pila's title
  bar, whose maximize button maximizes it; `notify-send` shows its notification; its
  `clipboard-copy` reads back with `wl-paste`; its `workspace-switch` moves Pila's workspace;
  `Super+Ctrl+s` saves a PNG and `Super+l` locks (last: PAM can't unlock), neither with a capture
  prompt; Noctalia killed while locked leaves the session locked, and `Super+l` starts it again,
  its lock screen taking the lock over; and the judge finds Pila's layer animation off by rule for every `noctalia-*` surface.
  Run after changing the preset, layer rules, decorations, capture permissions, `include` or the
  config reload.

# scripts/demo-video

`scripts/demo-video` records captioned demo videos on a sealed headless Pila (one 1920x1080 output
at scale 1.5, default looks, UTC, spawning `swaybg`, `waybar`, and `mako` via the control socket's
`spawn` so they receive Pila's `tool-configs` and wallpaper). The scenes show Pila's technical side:
snapping, blur, the overview and `Mod+Tab` with live previews (`weston-simple-egl` draws all the
time, then closes so it doesn't weigh on the WebP), `pila msg` (a translucent terminal follows
`subscribe` from the start; a shell queries and scripts), a config saved and applied then a broken
one refused with Pila's notification, `pila --check-config`, the globals a sandboxed client doesn't
see (`wayland-info` through a `scripts/sandbox-socket` socket, `wayland-flatpak`), and a card of
bare-metal frame figures (`PERF`, from a `scripts/check` TTY run: update it with new figures), in the
full video only: the README's would go on showing them after newer runs.

- `scripts/demo-scenes` plays scripted scenes using control-socket input and `wtype`, waiting on
  Pila's state rather than fixed sleeps. (Add helpers in `demo-scenes` when a new wait or input kind
  is needed—never sleeps.) Length doesn't matter: scenes aren't cut to fit the WebP.
- `scripts/demo-record` captures the output at a constant 60 fps (`ext-image-copy-capture`, placing
  each frame at its presentation timestamp and repeating idle ticks) into lossless
  `pila-demo/master.mkv`.
- `ffmpeg` captions and encodes `pila-demo.mp4` (all scenes, 1080p60) and `pila-demo-short.mp4`
  (short scenes, 720p, under 10 MB; neither MP4 is committed—upload them as GitHub release
  attachments and check links while logged out, since unlinked attachments stay private).
- `docs/demo.webp` (committed; kept under 5 MB so GitHub's image proxy accepts it: the encoder
  lowers its target PSNR from 40 dB in 2 dB steps, down to 32, until it fits) is an animated
  1280 px, 24 fps WebP of the short cut, used because GitHub READMEs don't autoplay or loop videos.
  It is encoded directly with `libwebp`'s animation encoder via `ctypes` (`encode_webp`) rather than
  ffmpeg's `libwebp_anim`, because `libwebp` 1.6 skips blocks that changed less than a
  quality-derived threshold from the previous source frame, leaving stale artifacts during slow
  fades; keeping `quality = 100` with a target PSNR and sharp YUV avoids this while keeping colored
  text crisp.
- `--shots` skips recording and saves one screenshot per scene (`pila-demo/shots/`) for quick
  iteration; `--encode` re-encodes the last recording. The script fails on timeouts, failed config
  reloads, or panics, and reports missed refreshes from `pila::frames`. Re-record when visuals,
  default tools, or scenes change, and review the output before publishing to verify no personal
  data appears.

# scripts/install

`scripts/install` builds the release binary with the host's `cargo` if there is one (after
checking system build dependencies with `check_build_deps`—keep in sync with `docs/INSTALL.md`),
else in the container (`--container` forces it; `--no-build` reuses an existing binary), and installs everything listed in `install_files` (see
`docs/INSTALL.md`), including `resources/session/` (`pila-session`, `wayland-sessions` entry, and,
where there's systemd, the user units). It builds `pila-settings` (`settings/`) too where GTK 4
and libadwaita's development files are, and installs `settings_files` once it's built (a staged
install for `pila`'s package is made before it's built: `packages.yml`). `scripts/uninstall` removes those files. Both scripts source
`scripts/install-paths` (`PREFIX`, `BINDIR`, `DATADIR`, `SYSCONFDIR`, `SYSTEMDUSERUNITDIR`,
`DESTDIR`, and the `install_files`, `settings_files` and `removed_files` lists).

# scripts/report

`scripts/report [file]` (default `pila-report.txt`; installed as `pila-report`) gathers what a bug
or test report needs: Pila's version, the system, each GPU and its driver (from `/sys` and
`pci.ids`, no `lspci`), the monitors, whether the config is valid (`pila --check-config`) and the
end of the log. The home directory, user name and host name are taken out, and nothing is sent.
A `pila-tty.log` where it runs counts only if it's the user's own file, not a link; the report is
written to a new private file and moved into place.
`tests/cli.rs` tests it (`PILA_REPORT_SYSFS` and `PILA_REPORT_PCI_IDS` stand in for `/sys` and
`pci.ids`).

# scripts/layer-namespaces

`scripts/layer-namespaces [config]` runs like `scripts/tty` (the user, on the host) and lists the
namespaces of the layer surfaces the user's tools open, for writing `[[layer-rule]]` sections. In a session
that's running, `pila msg layers` lists those shown now.

# scripts/third-party-licenses

`scripts/third-party-licenses` writes `resources/licenses/pila.txt` and `pila-settings.txt`, which
the packages install: each crate built into the program (for the architectures packaged, build
and proc-macro crates included), its license and authors, then each license's text with the crates
under it. It runs `cargo-about`, the version it names (`about_version`; another writes other
files, and Arch's is older: the dev container installs it from crates.io, and
`packaging::the_dev_container_has_the_cargo_about_the_license_script_asks_for` checks they agree),
with `resources/licenses/about.toml` (the licenses accepted, all
compatible with GPL-3.0-or-later, in the order one is picked; `about.hbs`, the layout). Run it
after a lock file changes: `packaging::the_license_files_list_the_crates_built_in` compares the
files' lists with `cargo tree`. A crate shipping no license file gets the license's standard text;
its authors are in the list. One that names no authors either, under a license asking to keep its
copyright notice, gets its repository's file instead, at the crate's commit (a `clarify` in
`about.toml`, with the file's checksum: the run fails when a new version changes it). The run's
warning about a clarified crate the other lock doesn't have is expected.
