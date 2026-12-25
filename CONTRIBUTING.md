# Contributing to Pila

Bug reports, testing on different hardware and distros, and code patches are all welcome. To report
a bug, open an issue using the bug report template, which asks for the details that help most (Pila
version, GPU and distro, how Pila was launched, and logs). AI-assisted contributions are welcome
too; see [Use of AI](README.md#use-of-ai) for the guidelines.

## Conventions

- **English everywhere:** Code, comments, docs, log messages, and commit messages are all in
  English.
- **Standard protocols first:** Prefer Wayland core and official `wayland-protocols`. wlroots
  protocols are accepted only when no standard equivalent exists yet and a desktop tool needs them;
  other vendor protocols (KDE, GNOME, Hyprland, etc.) are not added, except KDE's server-side
  decorations, the only ones GTK knows. See the protocol policy in
  [`CLAUDE.md`](CLAUDE.md).
- **No distro assumptions:** Code and host-side scripts must work on any Linux distribution,
  without assuming systemd (elogind and seatd are supported), and with configurable install paths.
- **Checks before submitting:** Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and
  `cargo test`. Clippy rejects `unwrap` and `expect` outside tests (since a panic ends the
  session); any `expect` relying on a local invariant must carry
  `#[expect(clippy::expect_used, reason = "...")]`. Changes under `settings/` also run `cargo fmt`,
  `clippy` and `cargo test` with `--manifest-path settings/Cargo.toml`, after a root `cargo build`
  ([`settings/CLAUDE.md`](settings/CLAUDE.md)), and a new config key or action also goes in
  `settings/`, whose tests fail otherwise. On every push to `main` and every pull
  request, CI runs these checks (splitting the test suite in two with `cargo nextest`; with
  `--locked`, so `Cargo.lock`, `fuzz/Cargo.lock` and `settings/Cargo.lock` must be up to date), the
  same for the settings app with its packages, checks the fuzz targets build, `scripts/apps` (real
  apps driven with real input), an AUR package build, the `.deb` and `.rpm` packages, a staged
  install, and `shellcheck` on all scripts (and a parse of the Python ones). Weekly, CI also runs
  the fuzz targets, 2,000 random window-management sequences and 2,000 with X11 apps among them
  (`tests/random_sequences.rs`),
  mutation testing, the unit tests and the screen sharing, capture, X11, surface protocol,
  rendering, config reload and IPC tests under AddressSanitizer, and the DRM/KMS backend on `vkms`
  (atomic and legacy; also on every change to `src/udev/`); distro (64-bit ARM
  too), Nix and MSRV builds, the screen sharing tests on the oldest PipeWires supported (Ubuntu
  24.04's and Debian 13's) and `cargo audit` run weekly and whenever dependencies, Nix files,
  `scripts/install`, `resources/`, or the screen sharing code change. Each release's `.deb` and `.rpm` packages are installed in clean Ubuntu, Debian, and
  Fedora containers before they reach the package repositories.
- **Testing:** Every new feature needs integration tests (`tests/*.rs` on a headless Pila; add new
  tests to `tests/FEATURES.md`), plus unit tests for pure logic. Visual behavior is checked nested
  (`cargo run`), and DRM/KMS behavior on a TTY (`scripts/tty`). `scripts/check` runs a smoke and
  performance workload with real programs (`--nested` in the dev container, or plain on a TTY); add
  a scenario there only for bare-metal-only behavior or features that add rendering load.
- **Regression tests first:** Bug fixes should start with a failing test that reproduces the bug
  (or explain why it can't be automated, such as bare-metal or purely visual bugs). Keep the test
  in the suite.
- **Small commits and synced docs:** Keep commits small, with each one building and passing tests.
  Every setting's default lives as an active line in `config.example.toml` and nowhere else in code
  (verified by a test). Keep `config.example.toml`, `docs/MANUAL.md`, `docs/pila.1`, and `USAGE` in
  `src/main.rs` in sync when adding settings, bindings, or flags (tests check bindings and flags).

## Translations

Pila's own text (panels, window menu, notifications, tray icon) is translated with gettext
catalogs, `po/<language>.po`, named as locales name the language (`es`, `pt_BR`). They are embedded
in the binary, so nothing is installed for them. `po/pila.pot` is the template: the texts the code
marks (`i18n::tr`, `i18n::tr_with`, `i18n::tr_later` on a literal), written again with
`PILA_UPDATE_POT=1 cargo test --lib i18n` after changing one (a test fails until it is).

- **A new language:** `msginit -i po/pila.pot -l <language> -o po/<language>.po`, translate it
  (Poedit or any `.po` editor), and add it to `CATALOGS` in `src/i18n.rs`. The login screen's
  entry, `resources/session/pila.desktop`, gets its `Comment[<language>]` (a test fails until it
  has).
- **After the template changes:** `msgmerge -U po/<language>.po po/pila.pot`. Texts the code no
  longer has become obsolete (`#~`); a test fails on any left as live entries.
- **Length:** panels grow to fit a translation (English's sizes are their least), so translate
  naturally rather than to a length; buttons and the share picker's tabs keep their size, so keep
  their labels short.
- **Placeholders:** keep each `{name}` as it is, in the order the language needs (a test checks a
  translation has the same ones).
- **Review:** a machine translation is a fine first draft, but a language ships only after someone
  who speaks it has checked it in context, on the real panels (`LANG=<language>.UTF-8 cargo run`
  nested): short labels go wrong easily out of context.
  Reviewers are credited in [`docs/TESTERS.md`](docs/TESTERS.md).

The settings app has catalogs of its own, `settings/po/<language>.po`, from
`settings/po/pila-settings.pot` (written with `PILA_UPDATE_POT=1 cargo test --manifest-path
settings/Cargo.toml -p pila-settings i18n`; its `CATALOGS` is in `settings/app/src/i18n.rs`). The
same rules hold, but a catalog there translates every text (a test fails otherwise), the app's
entry, `resources/settings/io.github.igalmarino.pila.Settings.desktop`, gets its `Comment` and
`Keywords` in the language, and its
context is the app's window: `LANG=<language>.UTF-8 settings/target/debug/pila-settings`.

## Compatibility

Config keys, actions and `pila msg` requests and fields can change when a better design calls for
it, but never by accident:

- **Adding** a config key, value form, action, or IPC field: add new keys and actions to
  `tests/fixtures/every-key.toml` (`tests/compat.rs` fails otherwise), then write
  `tests/fixtures/compat-snapshot.txt` again with `PILA_UPDATE_COMPAT=1 cargo test --test compat`.
- **Renaming, removing or changing what one does** breaks configs and scripts that use it.
  Note it under Unreleased in `CHANGELOG.md` as a `**Removed (breaking):**` or
  `**Changed (breaking):**` entry naming it, with how to adapt, and bump `protocol` for IPC
  changes (`docs/IPC.md`, *Stability guarantees*). Keeping an old name working (a serde `alias`,
  a second spelling in `Action::parse`) is optional.
- **Changing a default** in `config.example.toml` reaches only new configs: the `config.toml`
  Pila writes on first start spells out every default, so an existing one keeps the old value.
  The `CHANGELOG.md` entry names the keys and their new values, so users can change or delete
  those lines.
- `tests/fixtures/every-key.toml` and the field lists in `tests/compat.rs` hold what Pila takes
  now: a break takes its line out in the same commit. `compat-snapshot.txt` holds what they held
  last, and `compat::nothing_relied_on_goes_without_a_breaking_note` fails on anything gone from
  it that no `(breaking)` entry under Unreleased names; then the update writes it again.

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for the internals: the `Pila` state struct,
backends, render loop, and how protocols and features are wired up.

## Fuzzing

`fuzz/` contains [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) targets for untrusted input
paths. It's a separate nightly-only workspace, invisible to normal builds. Because Pila is split
into a library (`src/lib.rs`) and a binary (`src/main.rs`), fuzz targets call internal parsers
directly.

| Target | Input exercised |
|---|---|
| `ipc_request` | A line of `pila msg` IPC input (`ipc::parse_request`) |
| `config` | A TOML config file with `PILA_*` overrides (`Config::from_toml`, including rules) |
| `edid` | Monitor EDID bytes (`edid::parse`) |
| `gamma_ramp` | A client gamma ramp from a file or open pipe (`gamma_control::read_ramp`) |
| `app_shortcuts` | Saved `app-shortcuts.json` files and their shortcut triggers, app-requested preferred triggers (parsed, serialized, and round-tripped), and desktop-entry app IDs (ensuring no path traversal) |
| `sessions` | Saved `sessions.json` files (`session_management::parse_sessions`) and fitting restored window geometries to an output |
| `screen_grants` | Saved `screen-shares.json` files (`screen_grants::parse_store`), saved and read back the same |
| `programs` | Binding and `autostart` command lines (`missing_program::programs`), with no word the shell would expand |
| `pod_modifiers` | A screen share's negotiated format as SPA pod bytes (`screencast_buffers::format_modifiers`, `unsafe` libspa parsing, under AddressSanitizer) |
| `protocol` | Wayland request sequences (surfaces, buffers, scales, offsets, subsurfaces, viewports, windows, popups, regions, blur regions, window menus after a click) against a running headless Pila |

```sh
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz
cargo +nightly fuzz list
cargo +nightly fuzz run -O config -- -max_total_time=300
# `protocol` runs target/debug/pila (or $PILA_BIN), so build it first:
cargo build && cargo +nightly fuzz run -O protocol -- -max_total_time=300
```

Crash inputs are saved to `fuzz/artifacts/<target>/`. Replay with
`cargo +nightly fuzz run -O <target> <artifact>` and minimize with `cargo +nightly fuzz tmin`. Turn
every crash into a regression test (or an `#[ignore = "bug: ..."]` test if the root cause is
upstream) before fixing it. Note that the `protocol` target only tracks coverage in the fuzzer
process itself rather than the Pila subprocess, so it explores more slowly; give it extra time. The
`Fuzz` workflow (`.github/workflows/fuzz.yml`) runs every target for a few minutes every week, or by
hand with `gh workflow run fuzz.yml`, and saves any crash artifacts.

## Mutation testing

[cargo-mutants](https://mutants.rs) checks the tests themselves: it changes the code one way at a
time (a condition flipped, a function returning a constant) and runs the tests, each of which
changes must make one fail. It runs where a missing test would let something through unseen: what
Pila hides or refuses. Each file in `.cargo/mutants/` says what it examines, the tests it runs and
what it leaves out, with the reason:

- `block-out.toml`: what hides windows from captures (`block_out.rs`), whose tests must hold on
  every way a window is drawn;
- `lock.toml`: the session lock and the focus types that enforce it (`session_lock.rs`,
  `focus.rs`);
- `sandbox.toml`: which clients see the privileged protocols (`clients.rs`).

The dev container has it; elsewhere `cargo install cargo-mutants --locked`.

```sh
cargo mutants --config .cargo/mutants/lock.toml --list   # the changes it would make
cargo mutants --config .cargo/mutants/lock.toml -j 4     # every one, four at a time
```

Always with `--config`: without one it takes the whole crate (some 10,000 changes).

A change no test noticed is listed in `mutants.out/missed.txt`: write the test that would catch it,
or exclude it in its file with the reason. A test that hangs rather than fails (a read with no
timeout) makes every such change take the whole timeout: tests wait with `TIMEOUT`. The `Fuzz`
workflow's `Mutants` jobs run each file weekly, in shards, and upload `mutants.out/` when one
survives.

## Profiling

Frame times come from `RUST_LOG=pila::frames=debug` and `scripts/check` (see
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), "Frame statistics"). Two tools go further:

- **Tracy:** `cargo build --release --features profile-with-tracy` builds Pila with profiling scopes,
  its own and Smithay's, and GPU spans of its rendering; connect the
  [Tracy](https://github.com/wolfpld/tracy) profiler (of the protocol version the `tracy-client-sys`
  crate in `Cargo.lock` speaks) while it runs. Without the feature the scopes compile to nothing.
- **Damage:** `PILA_DEBUG_DAMAGE=1` tints red what each frame redraws, until the next frame, on
  every backend: what lights up while nothing moves, or lights up more than what moves, redraws
  more than it should.

## Development environment

Pila is developed inside a Docker dev container on Linux, run from within Pila or any other Wayland
desktop, with AI coding assistants inside the container.

- **Image:** Arch Linux with stable Rust (`rust-analyzer`, `clippy`, `rustfmt`), `mold`, `gdb`, and
  all build dependencies (winit, DRM/KMS, libinput, PipeWire; GTK 4 and libadwaita for the settings
  app).
- **Nested rendering:** The host Wayland socket and `/dev/dri` are passed into the container so
  Pila opens as a nested window on your desktop. The login session log is mounted read-only at
  `/run/host-pila`.
- **Included tools:** Test clients (`foot`, `weston-terminal`, `weston-simple-egl`, `wayland-info`,
  `gtk4-widget-factory`, `xterm`) and desktop tools (`kitty`, `fuzzel`, `waybar`, `swaybg`, `mako`,
  `swaylock`, `wl-clipboard`, `grim`, `slurp`, `wtype`, `wlr-randr`, `wlopm`, `wlsunset`, `fcitx5`, `noctalia`).
- **AI coding assistants:** Command-line AI coding assistants, installed natively, with their
  logins, settings and history kept in volumes that persist across container rebuilds
  (`.devcontainer/` lists which).

The container connects to whichever desktop session you invoke `scripts/dev` from: run it inside
Pila and nested Pila opens there; run it inside GNOME and it opens on GNOME. Bare-metal changes are
tested on a spare VT with `scripts/tty`, or installed via `scripts/install` and tested in a new
login session (which also ends any running container session). See
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for architectural details.

### 1. Host setup

#### Docker

Install Docker from your distro (`docker docker-buildx` on Arch; `docker.io docker-buildx` on Debian
and Ubuntu; `moby-engine` or Docker's repo on Fedora), start the service, and add your user to the
`docker` group:

```bash
sudo systemctl enable --now docker.socket   # systemd; e.g. OpenRC: rc-update add docker
sudo usermod -aG docker "$USER"             # log out and back in afterward
```

Use standard (rootful) Docker. Rootless Docker remaps UIDs and prevents the container from
connecting to your host Wayland socket. Keep in mind that `docker` group membership is effectively
root-equivalent on the host.

#### GPU check

```bash
ls -l /dev/dri
```

Look for `renderD128` with mode `crw-rw-rw-` (the default on most systemd distros). If it's
`crw-rw----` owned by group `render`, add `"--group-add=<GID>"` (check with `getent group render`)
to `runArgs` in `.devcontainer/devcontainer.json`. Intel and AMD GPUs work out of the box through
Mesa. Proprietary NVIDIA requires `nvidia-container-toolkit` and `--gpus=all` in `runArgs`.

#### The Dev Containers CLI

`scripts/dev` uses the Dev Containers CLI (`npm`), which requires Node.js and npm from your distro
(`nodejs npm` on Arch, Debian, Ubuntu, and Fedora):

```bash
npm config set prefix ~/.local     # avoid sudo for global installs; ensure ~/.local/bin is in PATH
npm install -g @devcontainers/cli
```

You can edit files on the host with any editor. Open-source VS Code builds (`Code - OSS`) can't
install Microsoft's *Dev Containers* extension, so the container is driven from the terminal.

### 2. Start the container

Always launch from inside your graphical session so `WAYLAND_DISPLAY` and `XDG_RUNTIME_DIR` are
set:

```bash
scripts/dev up           # initial build takes a few minutes
scripts/dev shell        # open a shell in the container
scripts/dev <assistant>  # start an AI coding assistant installed in the container
scripts/dev cargo build
```

Startup should print `OK: host Wayland socket mounted` and `OK: GPU render node available`.

### 3. Smoke test

Inside the container:

```bash
wayland-info | head        # talks to the host session through the mounted socket
eglinfo -B                 # should list your GPU, not llvmpipe
weston-simple-egl          # opens a spinning triangle window on your desktop
cargo run                  # opens a nested Pila window
```

### 4. AI coding assistants

Start the assistant inside the container (`scripts/dev <assistant>`, or from `scripts/dev shell`)
and sign in. If browser authentication finishes without the terminal noticing, paste the code shown
in the browser into the prompt.

`CLAUDE.md` documents the project context, constraints, and commands. Assistants that read
`AGENTS.md` instead get the same file, inlined; a test keeps the two under 24,000 bytes, the
largest rule file one of them reads in full. Routine commands (`cargo build`, `check`, `clippy`,
`fmt` and `test`; `git status`, `diff` and `log`) are safe to pre-approve in your assistant's
permission settings.

The container runs as a non-root user, but has unrestricted network access. An assistant allowed to
run without asking permission can edit any file in your checkout and connect to any network host,
so only do that on trusted code and commit frequently.

### Container configuration

| Goal | How |
|---|---|
| Add system packages | Edit the `pacman` line in `.devcontainer/Dockerfile`, then run `scripts/dev rebuild` |
| Enable passwordless sudo | Set the `FULL_SUDO` build arg in `devcontainer.json` (gives container processes root access) |

By default, the `dev` user has no `sudo` privileges.

### Troubleshooting

- **`Cannot connect to Wayland display` / missing socket:** The host compositor restarted (after a
  logout or Pila restart), replacing its Wayland socket. Run any `scripts/dev` command from the
  active session to recreate the link (`scripts/link-wayland`).
- **A tool in the container can't access a host protocol:** When the host is Pila, the mounted
  socket is sandboxed with `wp-security-context` (just like Flatpak), hiding screen capture,
  virtual keyboards, layer shell, and other privileged protocols so container processes can't read
  your screen or inject input. Nested Pila doesn't need those host protocols, and clients running
  inside nested Pila still see all of nested Pila's protocols. If you need direct access to the
  host socket, run with `PILA_DEV_PRIVILEGED=1` (e.g. `PILA_DEV_PRIVILEGED=1 scripts/dev shell`),
  which mounts the unsandboxed session socket instead.
- **Nested Pila opens on the wrong desktop:** The container attaches to whichever session last ran
  `scripts/dev`. Run `scripts/dev` from a terminal in the target session.
- **Nested Pila steals focus or covers your work:** On a Pila host, add a window rule for app ID
  `pila` with `open-on-output` and `open-focused = false` (see *Window and layer rules* in
  `docs/MANUAL.md`).
- **`Permission denied` on the Wayland socket:** Your host UID doesn't match the container user's
  UID. Compare `id -u` on the host and inside the container, and make sure you aren't using rootless
  Docker.
- **`eglinfo` reports `llvmpipe`:** `/dev/dri` isn't mounted into the container, or (on NVIDIA)
  `nvidia-container-toolkit` isn't configured.
- **Super shortcuts go to GNOME:** When running nested under GNOME, GNOME intercepts Super. Nested
  Pila defaults to Alt as Mod for this reason.
