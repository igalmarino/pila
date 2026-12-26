# Tests

Unit tests cover pure logic (such as title-bar/border hit math in `decoration.rs` and config
parsing, including `example_config_is_valid` for `config.example.toml`).

Integration tests (`tests/*.rs`, harness in `tests/common/`) each launch an isolated headless Pila
instance (`--backend headless`; see *Backends* in `docs/ARCHITECTURE.md`) in parallel:

- **`TestPila`:** Starts Pila in private runtime, config, and state directories with a minimal test
  config (animations, shadows, and shake-to-find off, square corners, US layout, and empty
  `autostart` unless the test configures `[animations]`, `[shadow]`, `[cursor]`, top-level
  `corner-radius`, `[keyboard]`, or `autostart`, so the default `waybar` doesn't skew `children`
  counts). Strips host display, keymap, cursor theme (named cursors fall back to the built-in
  arrow), Pila's overrides (`PILA_MOD`, `PILA_TERMINAL`, `PILA_LAUNCHER`), locale
  (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`: Pila's text stays English unless a test sets `LANG`),
  `NOTIFY_SOCKET` and `DBUS_SESSION_BUS_ADDRESS`, and returns only after fonts finish loading (since font
  loading triggers a full redraw). Input and state queries go through the control socket; tests wait
  for conditions via polling (`wait`, `wait_window`, `settle`) rather than fixed sleeps, and check
  that something does *not* happen with `stays`.
- **`Client` (`tests/common/client.rs`):** A synthetic Wayland client running on its own thread that
  acknowledges configures, draws solid-color buffers at the configured size, and records configures
  and input events. Includes GTK 4-style helpers: `csd_shadow` draws a client-side shadow around the
  window geometry, and `gtk_drag` mimics a GTK header-bar drag (crossing a threshold, calling
  `unset_fullscreen`, then starting a `move`). Use these helpers when real client behavior matters.
- **Diagnostics and environment overrides:** Failed tests dump state and Pila's log. Useful env
  vars: `PILA_TEST_LOG` sets Pila's `RUST_LOG`, `PILA_TEST_KEEP=1` preserves failed test
  directories, and `PILA_HEADLESS_DEVICE=software` forces `llvmpipe` rendering (matching CI). Any
  unexpected Pila panic fails the test unless the test explicitly triggers a crash (control socket
  `panic` after `TestPila::expect_crash`). Pila runs without `RUST_BACKTRACE` (it captures crash
  backtraces itself); `Options::soft_file_limit` lowers the soft open-file limit for testing.
- **Automated invariant checks:** The harness enables two continuous checks:
  - `PILA_HEADLESS_CHECK_REDRAWS=1`: panics (`"changed and no redraw was asked for it"`) if an
    output's rendered pixels change without a matching redraw request (`headless.rs`,
    `check_redraws`). Fix by adding the missing redraw call where state changes (`redraw.rs`).
  - `PILA_HEADLESS_CHECK_INVARIANTS=1`: panics (`"invariant broken"`) if any invariant stays
    violated for 500 ms (`headless.rs`, `broken_invariant`): a popup grab outliving its popup,
    keyboard focus on a non-interactive layer surface, keyboard or pointer focus on anything other
    than a lock surface while locked, a window tracked in two places at once (space, parked,
    minimized, unmapped) or one focused before in none of the first three, or a regular window stacked above an
    always-on-top window (but an active fullscreen window, above those on its output:
    `Pila::kept_on_top`) or X11 menu, or an output whose off flag (`output_power::is_off`)
    disagrees with its backend.

- **X's stacking order (`x11.rs`, `wait_x_stacking_agrees`):** X11 tests compare X's own stacking
  of the X11 windows on screen (`QueryTree` of the root, a managed window by its frame) with
  Pila's (`x11_window` ids in the state), after whatever changes it.

- **Random sequences (`random_sequences.rs`, `proptest`):** Random steps of window management
  (windows opened, some maximized or fullscreen from the start, closed, unmapped, minimized and
  focused; every binding's action; apps asking for fill states; clients dying; outputs plugged
  and unplugged; lock and unlock; the pointer moved and its buttons pressed and released, with
  Mod or not; menus opened with a grab), each followed
  by the control socket's `invariants` (`broken_invariant` now, not after its grace) and checks
  that Pila manages exactly the windows the apps have mapped. A second test mixes in an X11
  app's windows and menus (through Xwayland: `common::x11`, which `x11.rs` uses too) and checks
  after each step that X stacks them as Pila does; its steps come on top of the first test's,
  which `step(false)` generates unchanged so the seeds kept stay the sequences they were saved
  for. A failing sequence is shrunk to the
  shortest that still fails and kept in `random_sequences.regressions`, which is replayed first
  on every run: commit it. Each bug found that way also gets a test of its own, written from the
  shrunk sequence, in its subsystem's file and in `FEATURES.md`. A normal run tries a few cases;
  `PROPTEST_CASES=500 cargo test --test random_sequences` hunts longer, and the weekly `Fuzz`
  workflow runs 2,000 of each (its artifact on a failure is the regressions file with the new seed); the
  fuzz targets (`fuzz/`) call the library, and CI checks on every push that they still build. A
  new kind of step (a new action, a new way to change a window) goes into `Step` or `ACTIONS`; a
  step that turns out to be invalid (a test bug, not Pila's) is fixed in the test.

`tests/FEATURES.md` maps every feature to its tests (or explains why it cannot be automated).
`features_inventory_is_complete` fails if any listed test disappears or any integration test is
unlisted. Known bugs are checked in as `#[ignore = "bug: ..."]` tests and listed at the end of
`tests/FEATURES.md`.

## Subtle pitfalls

- **Files of a test's own:** `TempDir` (`tests/common/mod.rs`) makes a directory no other test has and
  removes it, whether the test passes or fails; make it before the `TestPila` that uses it. A name
  without the process's ID isn't unique: nextest runs each test in a process of its own. Data only read
  goes in `tests/fixtures/`.
- **`Client::wait` deadlocks:** `wait` closures run while holding the client's internal lock. Read
  only the `Shared` state passed to the closure; never call methods on `Client` inside it.
- **Cross-socket ordering races:** Control-socket input (`move_by`, `press`, …) and Wayland client
  requests (acks, commits) arrive over separate sockets with no guaranteed relative order. Whenever
  injected input depends on earlier client requests, synchronize first with
  `pila.settle(); client.roundtrip();`. Slower CI runners trigger these races even when local runs
  pass.
- **Protocol error tests:** Call `Client::expect_error` before sending the invalid request
  (`wait_error` enforces this). It stops the client thread from sending further writes; otherwise, a
  write after Pila closes the socket fails before `wayland-backend` reads the pending protocol error.

## Documentation and coverage checks

- `docs_names::the_docs_name_only_code_that_exists` fails if `docs/ARCHITECTURE.md`,
  `docs/MULTI_GPU.md`, any `CLAUDE.md`, `CONTRIBUTING.md`, or a `src/` comment references a removed
  file or Pila symbol (`module::item`, `Type::method`) in backticks. Keep docs updated when
  renaming. An item after a module or a file must be in that module's (or file's) code, but one
  after a type anywhere in the codebase, not strictly on that type, so grep when removing a common
  field name.
- `scripts/coverage [--html]` reports per-file line coverage (instrumented build in
  `target/coverage`; requires `llvm-profdata` and `llvm-cov`, preferring rustup's `llvm-tools`,
  which match `rustc`; other LLVM tools of a different major version only get a warning).
  `--settings` measures the settings app's workspace instead (`target/coverage/settings`), its
  tests running a plain build of `pila`.
