# How Pila is made

Most of Pila's code is written with AI coding assistants. The README mentions this up front, and
every commit an assistant worked on carries a `Co-Authored-By` trailer.

I know how that sounds in open source. Maintainers regularly get generated pull requests and bug
reports that were never tested and get dumped on them to review in their free time, and plenty of
projects now ban AI contributions because of it. A new project that admits it was built with AI is
easy to dismiss before anyone even opens the code.

I don't think AI assistance automatically leads to bad software. Unverified code does, and that was
already true long before AI. This page explains who makes the decisions in Pila, how changes are
verified, and what has gone wrong so far. You can check all of it directly against the repository.

## Why Pila

I started Pila because I wanted a classic floating desktop with overlapping windows that works well
with layer-shell desktop shells. Most layer-shell setups target tiling compositors, and the
stacking compositors I tried didn't fit what I wanted ([What sets Pila apart](WHY-PILA.md) has the
comparison).

From the start, I designed the project to rely on automated tests and measurements rather than
trusting anyone to catch every bug by reading code. What needs to be verified before a change is
trusted is decided up front, and the sections below explain how that works.

## Who decides

I do. Scope, technology choices, architecture, protocol support, the security model, performance
budgets, and testing standards are all my decisions, most of them written down in
[CLAUDE.md](../CLAUDE.md). I review what goes into the repository and take responsibility for it.

In practice, my review looks like this: I read the code that can't be verified solely from the
outside: input handling, session locking, sandbox protocol filtering, and the DRM/KMS backend. For
everything else, I read the tests first, because code passing a weak or wrong test proves nothing.
Visual changes and anything involving real hardware aren't committed until I've tested them myself.
If I don't like an implementation an assistant wrote, I throw it out and have it redone.

## What the AI does

AI assistants write most of the Rust code, tests, and documentation following my instructions.
They also translate what I write into English, including this page.

The assistants run inside a dev container, without root, where Pila opens nested as a window on my
desktop. Inside the container, they can build the project, run the test suite, launch real Wayland
clients against Pila, and inspect logs. They can't see the screen or access bare-metal hardware, so
anything visual and everything in the DRM/KMS backend comes back to me to test.

The exact instructions they follow live in the repo: [CLAUDE.md](../CLAUDE.md),
[tests/CLAUDE.md](../tests/CLAUDE.md), [scripts/CLAUDE.md](../scripts/CLAUDE.md) and
[settings/CLAUDE.md](../settings/CLAUDE.md), with
[AGENTS.md](../AGENTS.md) inlining the first for assistants that read that file instead, so there
is one set of rules whichever assistant does the work. Human contributors follow the same rules.
They are written down in detail because an assistant follows explicit rules well, but won't pick
up unwritten conventions on its own.

## How changes are verified

Generated code can look clean and still be subtly broken, so I don't want correctness to depend on
anyone's gut feeling, mine included. Everything below is standard engineering discipline; when code
lands quickly, skipping any of it isn't an option.

### Integration tests

Every feature gets integration tests. Each test launches a real Pila instance on a headless
backend, connects real clients (a synthetic Wayland client, plus Xwayland for X11 tests), injects
input, and verifies state through a control socket. There are over 1,500 integration tests across
51 files and over 400 unit tests, plus the settings app's own, all run in CI on every push to `main` and every pull request.
[tests/FEATURES.md](../tests/FEATURES.md) maps every feature to its tests (or explains why it can't
be automated, such as bare-metal hardware or visual checks), and a test fails if that inventory ever falls
out of sync with the suite.

### Bugs

Every bug fix starts with a failing test that reproduces the problem, and that test stays in the
suite permanently. If testing uncovers a bug that requires a behavior decision, it stays checked in
as `#[ignore = "bug: ..."]` until I decide how it should behave.

### Invariants

Some bugs have no obvious visual symptom, so the test suite checks them continuously:

- **On-demand per-output redraws:** Under test, Pila panics if an output's rendered content changes
  without a corresponding redraw request (`PILA_HEADLESS_CHECK_REDRAWS`).
- **No stuck input, no lost windows:** Under test, Pila panics (`PILA_HEADLESS_CHECK_INVARIANTS`)
  if a popup grab outlives its menu, if keyboard focus remains on a layer surface that doesn't
  accept keyboard input, if anything other than the lock screen holds the keyboard or pointer while
  locked, if a window is tracked in two places at once (for example, on screen and minimized) or
  nowhere, if a regular window ends up above an always-on-top window, if any window ends up
  above an X11 menu, or if Pila and its backend disagree on whether a monitor is off.
- **Session lock isolation:** While locked, any code path that tries to deliver input to anything
  other than a lock surface panics in debug builds.
- **No stale doc references:** A test fails if the documentation references a source file or symbol
  that no longer exists.
- **Random sequences:** `tests/random_sequences.rs` (with `proptest`) runs random sequences of
  window management (windows opening, closing, unmapping and mapping again, every action a binding
  can run, apps asking to be maximized, fullscreen or minimized, apps dying, monitors plugged and
  unplugged down to none, the session locked and unlocked, the pointer moving and clicking, menus
  opened with a grab) and checks the invariants after every step. A failing sequence is shrunk to
  the shortest one that still fails and kept, replayed first on every run. Its first hunts found
  four bugs that no hand-written test had covered, and the weekly long hunts have found five more
  since: an app disconnected for opening a menu while another app's menu was open, a window that
  mapped itself again mid-resize behind Pila's back, a resize dragged past the window's opposite
  edge asking for a negative size, a session lock never confirmed with no monitor connected, and a
  window menu left showing stale entries.
- **Compatibility:** `tests/compat.rs` maintains a config file containing every key Pila accepts,
  every action's name, and the fields of `pila msg`'s answers and events, so a change that breaks
  user configs or scripts is made on purpose, with a `CHANGELOG.md` note, never by accident.

### Performance

Pila should never miss a monitor refresh while there is something new to draw, at any refresh rate,
and its average CPU time per frame should stay under 4 ms (a quarter of a 60 Hz frame).
`frame_stats.rs` logs frame counts, mean and worst CPU times, GPU times, missed refreshes per
output, and (on bare metal) end-to-end latency from redraw request to scanout. On bare metal, missed
refreshes are measured exactly from DRM vblank sequences.

`scripts/check` runs a release build through real programs (terminals, `xterm`, a launcher, a bar,
a 4K wallpaper, screenshots, screen sharing, blur, workspace switches, the overview, fullscreen
apps, including one that uploads its frames from shared memory, and, when it's installed, the
Noctalia shell) and fails on any missed refresh or
budget violation, including a client upload or capture copy over 8 ms. Changes touching rendering,
input, or the event loop go through it before being committed.

Latest bare-metal numbers (AMD Renoir laptop):
- **Laptop screen only** (2026-12-01, 0.10.1 codebase): every check passed; 0 missed or late
  refreshes across 7,603 frames; peak 5-second average CPU time of 1.04 ms/frame (3.15 ms worst
  single frame); GPU time 0.53 ms average and 5.32 ms worst.
- **With an external monitor, on AC power** (2026-11-17, 0.6.1 codebase): 0 missed or late
  refreshes across 6,350 frames; peak 5-second average CPU time of 1.23 ms/frame (3.6 ms worst
  single frame); GPU time at most 1.6 ms average and 4.8 ms worst.
- **Laptop screen only, on battery** (2026-11-17; everything runs roughly twice as slow): 0 missed
  refreshes across 5,246 frames; peak average CPU time of 2.0 ms/frame (7.6 ms worst single frame).
- **Exiting direct scanout:** dropped from 11.7 ms (on 2026-11-12) to 0.06 ms (see
  *Late frames on real hardware* below).

### Real hardware

Because the DRM/KMS backend can't run in the dev container, I run `scripts/check` on a spare TTY of
my development laptop, which also runs Pila as my daily login session. Testers have reported Pila
working on Intel GPUs (including an Intel NUC on Arch), an AMD Radeon RX 6800 XT, a laptop
with integrated AMD Radeon Vega graphics on Fedora, one NVIDIA GTX 1060, NixOS, Debian with
SDDM, LightDM, and started from a login script with no display manager;
[TESTERS.md](TESTERS.md) lists who tested what and what their reports changed. A rented cloud GPU
(an NVIDIA Tesla T4) ran the test suite, the real apps and the DRM backend on both NVIDIA's driver
and nouveau with NVK, rendering for a virtual `vkms` display; it has no monitors or input of its
own, so it complements testers rather than replacing them. What still needs
testing, as the README tracks it: newer NVIDIA cards, dual-GPU laptops and outputs on a second GPU,
non-systemd systems, high refresh rates, 4K displays, and mixed monitor scaling.

### CI

Every push to `main` and every pull request runs `cargo fmt`, `clippy -D warnings`, a `--locked`
release build, the tests (split in two halves across two runners), real apps (`foot`, `kitty`,
`weston-terminal`, GTK 4, `xterm`, `fcitx5`, the window switcher, the overview, Noctalia, and Pila's
settings app) driven with real input by `scripts/apps`, an AUR package build (the same way users
build it), a `.deb` and `.rpm` build, a staged install, `shellcheck`, and the settings app's `fmt`,
`clippy`, tests and packages. Each release's `.deb` and `.rpm` packages are
built and installed in clean Ubuntu, Debian, and Fedora containers
before they reach the package repositories. Weekly, and whenever dependencies change, CI also
builds on Debian, Ubuntu, Fedora, Alpine (musl), and Nix, checks the minimum supported Rust
version, and runs `cargo audit`. Also weekly, the `cargo-fuzz` targets (the config parser, EDID,
gamma ramps, IPC requests, saved app shortcuts, sessions and screen shares, command lines,
screen-share formats, and Wayland protocol streams) run for
a few minutes each, mutation testing checks that the tests catch changed code, the unit tests and
the screen sharing, capture, X11, surface protocol, rendering, config reload and IPC tests run under
AddressSanitizer, the DRM/KMS backend runs on the kernel's `vkms` virtual display driver (also on
every change to it), and thousands of random window-management sequences run against the
invariants (see above).

### Documentation

[docs/ARCHITECTURE.md](ARCHITECTURE.md) documents each subsystem's flows and invariants, and
changes update the relevant section in the same commit. I rely on it just as much as the AI does:
nobody holds over 75,000 lines of code in their head.

## About the speed

The first commit was on 2026-10-31. Less than two weeks later, Pila was a daily-driver alpha with
roughly 36,000 lines of Rust and 20,000 lines of tests. A month in, at 0.9.11, it was about 1,000
commits, 63,000 lines of Rust and 36,000 lines of integration tests. Five weeks in, at 0.12.0
(2026-12-06), it's nearly 1,500 commits, about 77,000 lines of Rust and 52,000 lines of
integration tests. Nobody writes that by hand in five weeks, and I'm not pretending I did.

Speed only helps if verification keeps up with it. Every change still has to pass the test suite,
stay within the frame budget, and (when it touches rendering) be tested on real hardware.

As I understand the term, "vibe coding" means accepting AI output because it looks like it works.
I've laid out how changes get into Pila above. I don't think the label fits, though you're better
off judging that from the repository than from my word.

## What went wrong

The AI makes mistakes, and so do I. All of these are in the git history.

### A client could crash Pila

Region screen capture used client-supplied coordinates without bounds checking: negative sizes
tripped an assertion in Smithay, and values near `i32::MAX` could overflow. Auditing every
client-supplied number caught the issue. Invalid regions now fail the capture cleanly and are
covered by tests. A follow-up pass removed every unchecked `unwrap` and `expect` past startup
unless backed by an explicit local invariant, since a panic in a compositor brings down the entire
session; clippy now rejects new ones, and each one left is marked with the invariant it holds.

### A missing library caused a panic

A NixOS tester (issue #1) hit a panic when `libEGL` couldn't be loaded. Everything worked on my
laptop and in CI, so it took someone on another distro to find it. Pila now checks for `libEGL` at
startup, prints which library is missing and how to fix it, and has a test that runs without the
library present.

### Docs drifted from the code

After a few days of rapid development, a doc review caught the manual and man page describing
outdated behavior and comments pointing to removed functions. Fixing them manually once wouldn't
hold, so we added tests that fail whenever docs reference nonexistent code symbols or omit default
keybindings.

### Manual review caught gaps in test coverage

An early review of animations and window rules turned up bugs that no test caught because nothing
was checking for them: closing windows fading out over the newly switched workspace, X11 windows
maximized by a rule opening without animation, and rules running twice per window. We added
scenarios to `scripts/check` and verified the fixes both nested and on bare metal.

### Late frames on real hardware

While updating the benchmark numbers for this page, three consecutive `scripts/check` runs dropped
one frame each out of roughly 1,900, even though the previous day had been clean. None of this
reproduced in the container because it has no real vblank. I enabled per-frame logging and re-ran
both with two monitors and with the external monitor unplugged. My initial guess was wrong; the
traces pointed to three separate issues:

- **Cold driver setup:** The first window of a session triggered one-time GPU driver setup during
  its first frame, doubling frame time (2.6 ms vs. 1.3 ms). Warming up the draw paths at startup
  brought that frame down to 1.4 ms.
- **Direct scanout format mismatch:** Leaving fullscreen direct scanout stalled Pila's event loop
  for 11–14 ms with two monitors (vs. 0.3 ms with one). Smithay placed the client buffer on the
  primary plane as opaque `XRGB8888`, while Pila rendered its own frames as `ARGB8888`. Switching
  pixel formats made `amdgpu` treat it as a plane reset and acquire a global lock waiting for every
  monitor's pending page flip. Switching Pila's framebuffers to `XRGB8888` brought the dual-monitor
  transition down to 0.06 ms.
- **Battery power:** Unplugging the external monitor also unplugged USB-C charging. On battery,
  frame costs roughly doubled and the heaviest frame (opening a window) missed its deadline. That
  wasn't a bug in Pila, but it clarified that the 4 ms budget applies on AC power.

After fixing the first two, the dual-monitor run came back completely clean (see the numbers
above). Whenever possible, each fix came with a regression check; bare-metal timing can only be
verified by running `scripts/check` on real hardware.

### Late rendering

Version 0.6.1 introduced late rendering: drawing each frame as close to the monitor refresh as
safely possible rather than right after the previous vblank, so recent client commits still make
that refresh. On my laptop, redraw-to-scanout latency dropped from 25.8 ms to 21.3 ms on the
internal screen and from 28.5 ms to 21.7 ms on the external monitor; on 0.10.1 (2026-12-01, laptop
screen, on AC power) it was 22.8 ms against 27.5 ms without it. Getting there took about
fifteen TTY runs of `scripts/check`, half of which failed, and what shipped was not the first
version that passed:

- The first version computed its safety margin from each monitor's recent worst frame plus the
  other monitor's worst. That passed with two monitors, but trimming the other monitor's part to
  save 1–2 ms caused late frames in two out of three runs whenever an app started up on the same
  GPU, which Pila's own frame history couldn't predict.
- On the laptop screen alone on battery, even the original margin failed: the second monitor's
  margin had been masking GPU contention from apps launching, maximizing, closing, or animating.
- The real fix was behavioral rather than a magic constant: only hold frames when nothing on screen
  is opening, closing, resizing, or animating; never shrink the margin below half a refresh; and
  release a held frame immediately if the scene stops being steady. The final bug was a frame held
  just before a window opened that stayed delayed even after the new window entered it.
- Along the way, we found an unrelated bug: blurred windows discarded their cached backdrop when
  switching workspaces and rebuilt it upon returning, which on battery was enough to miss a
  refresh.

Every piece that could be unit- or integration-tested got a test; timing itself still relies on
`scripts/check`. Frame statistics now log GPU time and per-frame latency, and `pila-check` prints
them so testers can see whether the margin holds on their hardware.

### A docs rewrite that lost things

On 2026-11-29, a pass over all the documentation for clarity (`a46e675`) broke dense paragraphs into
lists and sections. Every test still passed: the doc test only checks that the files and symbols the
docs name exist, and they all still did. Reading the diff turned up what no test could: invariants
and the reasons for them dropped from ARCHITECTURE.md, and a few statements that had become wrong
(what the capture indicator shows in waybar, which environment variables Pila exports, when an
edited idle setting applies). The next commit (`61244ca`) put them back. Rewording docs is held to
the same review as code, because a sentence can lose its meaning without losing any of its names.

## Other projects' rules

Pila accepts AI-assisted contributions as long as the pull request says so and the author
understands and stands behind the code. Other projects set different policies, and I respect them:
Smithay doesn't allow AI-written text in issues or pull requests, so anything I post there I write
by hand.

## Check it yourself

```bash
cargo test
scripts/check --nested    # or scripts/check from a TTY on real hardware
scripts/coverage
cargo test --manifest-path settings/Cargo.toml   # the settings app, after cargo build
scripts/coverage --settings
```

If something doesn't hold up, open an issue, regardless of who or what wrote the code.
