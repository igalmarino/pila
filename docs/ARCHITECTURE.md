# Pila's architecture

How Pila is put together: its flows and invariants, a section per subsystem. Policies and
commands are in [CLAUDE.md](../CLAUDE.md), setup in [CONTRIBUTING.md](../CONTRIBUTING.md).
A change to a flow or invariant updates its section in the same commit.

The crate is a library (`src/lib.rs`: every module, `Pila`, `version()`) and the `pila`
command (`src/main.rs`: arguments, `USAGE`, `--check-config`, the panic hook, `main`); the
library is what the fuzz targets (`fuzz/`, cargo-fuzz, a workspace of its own on nightly; see
CONTRIBUTING.md) call: `ipc::parse_request`, `Config::from_toml`, `edid::parse`,
`gamma_control::read_ramp`, `app_shortcuts`' trigger and store parsing (with `desktop_entry::app_name`),
`session_management::parse_sessions`, `screen_grants::parse_store`, `missing_program::programs`,
`screencast_buffers::format_modifiers` (a share's SPA pod, under ASan) and `placement::fit_in_area`,
and a headless Pila for the protocol target.

Structure follows Smithay's `smallvil`. One state struct, `Pila` (`src/state.rs`),
implements every Smithay handler trait. Its fields are grouped by subsystem where they go together: Smithay's
protocol states (`Protocols`), Xwayland (`xwayland::XwaylandState`), screen capture
(`capture::Captures`), outputs beyond the `Space` (`output_management::Outputs`), windows
off the `Space` and their history (`Windows`), Pila's own input state (`InputState`). As in smallvil
and anvil, the calloop event loop's data is the state struct itself (`EventLoop<'static, Pila>`);
unlike smallvil (but like anvil), it keeps the loop's handle (`Pila::loop_handle`), which Smithay
modules that schedule their own timers (e.g. idle-notify) require. `state.rs` keeps `Pila`, focus,
popup grabs, starting a move or resize, outputs, `run_action` and `after_frames`; the rest of window
management has a module each: `placement.rs` (where windows go), `fill.rs` (maximize and
fullscreen), `scene.rs` (the scene and hit testing), `redraw.rs` (mapping, unmapping and raising),
`stacking.rs`, `spawn.rs` (starting programs), `clients.rs` (clients and privileges); each feature
beyond it has its own module (named in the flows below).

Key flows and invariants:

- **Configuration** (`config/`: `mod.rs` parses the file, `bindings.rs`, `input.rs`, `look.rs`
  and `outputs.rs` its sections, `mode.rs` a monitor's `mode` (which pila-settings includes too),
  `paths.rs` the files a config names, `renamed.rs` the keys renamed (`config::RENAMED`, which
  pila-settings includes too), `tests.rs` the tests that parse whole files): Reads `~/.config/pila/config.toml` (or `--config`), documented
  in `config.example.toml`. On first launch without `--config`, if no file or symlink exists at the
  default path, `main` writes `config.example.toml` there via `config::create_default_file` before
  starting the event loop (failures are logged only).

  - *Tool configs and wallpaper:* When `tool-configs` is enabled, `tool_configs::prepare_for_session`
    writes `waybar`, `fuzzel`, `mako`, and `swaylock` configs from `resources/tools/` into
    `$XDG_RUNTIME_DIR/pila-tools` (`Pila::tool_configs_dir`), atomically renaming from per-write
    temp files (`partial_path`; made new, 0600, and removed if the write fails) so concurrent
    readers never see half-written files. `@key@`
    placeholders are filled from `[colors]` (`tool_configs::fill`), and reloads that change colors
    rewrite them sequentially on a background thread (`tool_configs::rewrite_in_background`; one
    overtaken by a newer reload's is skipped) for the next tool start. A reload that turns
    `tool-configs` on writes them then, off the event loop (`off_loop`); a tool started before
    that's done runs as written. Text matches the title bar's sans-serif font at `text::FONT_SIZE` px, and
    `waybar` uses Font Awesome icons when a matching font file exists under fontconfig's default
    directories (`icon_font_installed`). Pila also generates `swaybg`'s wallpaper (`wallpaper.rs`:
    `background` with a 3-bar stack in the bottom-right corner using a mid-tone between
    `background` and `hover`, `hover`, and the accent, rendered on a 1920x1080 grid at 4K as an
    `Up`-filtered PNG in ~11 ms release, paid at startup and on the background rewrite thread).
    Because `swaybg` reads no user config file, bare `swaybg` always receives
    `-i ... -m fit -c <background>` (fitting any aspect ratio without cropping the corner mark).
    `Pila::spawn` injects CLI config flags (`tool_configs::with_configs`) into unmodified example
    commands (`config::is_example_command` for `launcher`, `autostart` and `[bindings]` spawns,
    including `swaylock` inside `swayidle` and the `Mod+L` lock key) whenever `tool_configs::user_has_any` finds no user config (each argument on its own: a `style.css` alone keeps `waybar -c`; checked at
    every spawn, for the tools the command names only, so copying a config into `~/.config` takes over immediately).
  - *Parsing and defaults:* `Config::from_toml` is pure and unit-tested (`PILA_*` env vars override
    it). `Config::load` falls back to the defaults on startup errors (parsed again without the
    `PILA_*` overrides if one of them is what's wrong, with the backend's Mod), notifying once a daemon has had
    time to start (`spawn::notify_after_startup`). All defaults live strictly as active lines in
    `config.example.toml` (`config::EXAMPLE`), never in code: `Config::parse_with` parses both the
    user file and the example into all-optional `ConfigFile` structs (preserving user line numbers
    in errors) and fills omitted fields via `or_example!` (animation `true` expands to the example's
    duration). Missing defaults fail via `config::need`, verified by
    `every_default_comes_from_the_example`. Only machine-dependent values (`mod`, `terminal`,
    keymap, and omitted libinput device options) are resolved dynamically. Bindings and gestures
    merge in order: example defaults, workspace digits, then user overrides (`default-bindings =
    false` keeps only user entries). Valid files with likely mistakes (such as duplicate
    `[[output]]` entries, where `Config::output` uses the first) record `Config::warnings`, printed
    by `--check-config` and shown in notifications.
  - *Includes:* `include` names files merged under the config (`config::with_includes`, called by
    `Config::read`): each is checked as a `ConfigFile` on its own first, so an error names the
    file and line, then the `toml::Table`s merge (`config::merge_tables`: tables key by key, the
    config file over the includes, a later include over an earlier one; arrays whole, and each
    `[bindings]` entry whole, its flags with its action) and the
    result goes through `Config::from_file` like a single file. Paths are relative to the config's
    directory or `~/` (`config::resolve_include`, in `config/paths.rs`, which pila-settings
    includes too, so that it reads the same files); a missing one is skipped, but its
    directory watched (`Config::include_paths`; a link's target's too, `watch_includes`, so a
    theme tool's output linked in applies as it's written); an included file with `include` is an error, as
    is one that isn't a regular file, belongs to a user other than you or root, or others may write in
    (`config::read_include`, opened without blocking and checked by `fstat`: a FIFO would hang the
    reload; `config::trusted_include`; the user's own group may write, for a umask of 002). A top-level entry of an
    included file the config file sets all of (`config::overridden`: the generated config sets
    every default) is a `Config::warnings` entry, since it can change nothing; so is a key any of
    the files names by its old name (`config::old_names`: serde's `alias` reads it; each file's
    renamed keys take their new names before the merge, `config::new_names`, so an include's old
    name and the config file's new one are one key, the later file's), and an action
    written by its old name (`config::old_action`; `Action::parse` reads it, `renamed_action`; the four
    with a dash for the space that Pila's own configs had, with no warning: `config::spaced_action`). Noctalia's template
    (`resources/noctalia-template.toml`, installed in `/usr/share/pila`) writes `[colors]` for
    the Noctalia preset's `include`.
  - *Live reload and notifications:* `config_reload.rs` watches the config directory via `inotify`
    with a 250 ms settle timer before calling `Config::read`; invalid edits keep the active config
    and notify. Symlink targets' parent directories are watched too (`ConfigWatch::follow_target`,
    updated when the symlink changes for `stow`/`home-manager`), as is the directory the config's
    own is in, so that another put in its place (deleted and made again, a link pointed elsewhere)
    is watched instead (`ConfigWatch::follow_dir`), `IN_Q_OVERFLOW` triggers a reload,
    and permanent read errors stop the watch once (`on_ready`) so the level-triggered fd cannot
    spin. Included files' directories are watched too (`ConfigWatch::watch_includes`, from
    `Config::include_paths`, which reads `include` even from an otherwise invalid file), and
    synced after every reload attempt; the watch lives in `Pila::config_watch` with its own dup of
    the inotify fd for that. A reload only included files asked for (`schedule_config_reload`'s
    `loud` false) sends no "Config reloaded" notification, only errors and warnings: a theming
    tool rewrites them on its own. Notifications (`send_notification`, also logged) go over D-Bus via `Notifier::send`
    (`notifications.rs`) on a dedicated thread using `[environment]`'s `DBUS_SESSION_BUS_ADDRESS`
    (or Pila's), logging once if no bus/daemon is present and retrying on later notifications. A
    reload's notification, good or bad, replaces the last reload's on screen (`Replace::ConfigReload`,
    the daemon's `replaces_id`): a settings app saving at each change leaves one, not a pile.
  - *Applying changes:* `apply_config` updates keyboard (`set_xkb_config`, re-enabling Num Lock via
    `state::lock_num_lock` since a new keymap resets locks; a change of key repeat alone,
    `KeyboardConfig::same_keymap`, keeps the keymap and its locks and only changes the repeat), rules (`refresh_rule_props`),
    workspace count (`apply_workspace_count`), `[input]` on connected devices
    (`UdevData::apply_input_config`), and `[[output]]` (`Pila::apply_outputs` →
    `backend::apply_output_config` with `use_mode`, a new mode starting the output's `CrtcState`
    over (a powered-off output's waits, gamma with it, for the CRTC to come back); nested applies only `scale`; then `fit_to_outputs`, and `Pila::outputs.overrides`
    layered on top; editing a monitor's section clears its runtime override). Settings read on
    demand (bindings, Mod, terminal) need no reload hook; `autostart` never re-runs. A new setting must either be read when used
    or be re-applied there. Keep synced:
    actions (`NAMED_ACTIONS`, `ACTIONS_WITH_ARGUMENT`, `config.example.toml`), `USAGE` in
    `main.rs`, `docs/MANUAL.md`, and `docs/pila.1` (all checked by tests).
- **Keybindings** (`input.rs`): Intercepted inside the keyboard filter closure, which matches key
  presses against `Config::bindings` with exact modifiers (ignoring Caps/Num Lock; keys without Mod
  such as media keys are allowed). Intercepted keycodes go into `suppressed_keys` so their releases
  are not forwarded to clients. The filter returns what it took the key for (`Taken`:
  a binding, a key for a modal panel, the window menu, Mod+Tab, a drag or the overview, or one
  that only hides the cheatsheet), and
  `on_keyboard` acts on it in one `match` once the key is handled.

  - *Key repeat:* Pila repeats held keys (Smithay's compositor-side repeat, turned on in
    `Pila::new`): a client binding `wl_seat` 10 is told a rate of 0 and gets `repeated` key
    events from Pila; older ones get the real rate and repeat keys themselves, and
    an input method's grab, whose `repeat_info` has no such 0, repeats them itself. One calloop
    timer (`start_repeat`, with an `input::Repeated`) at `repeat-delay` then `1 / repeat-rate` s
    (none at rate 0) repeats a key sent to the client and that the keymap repeats
    (`KeyboardHandle::input_repeat`, through the grab; while locked straight to the lock surface,
    as `forward_key` does: `repeat_key`), a binding with `repeat = true`
    (`config::Binding::repeat`, parsed via `config::BindingFile`), a key the overview took, or an
    arrow in a modal panel it moves something in (`panel_arrows_move`: the color picker's pointer,
    the region selected; `Repeated::PanelArrow`, given to `modal_panel_key` again with the
    modifiers held at that tick, as an app's repeat reads them).
    Each tick re-checks what its press went through: for a binding the lock, window menu, modal
    panel (`modal_panel_open`) and inhibitor; for the overview's key that it's still open and not
    locked; for a panel's arrow that the arrows still move something there (not a share picker
    that waited for the color picker) and not locked; for a client's that no window menu, modal panel or overview took the keys since.
    Releasing the key, pressing another key that repeats (xkb repeats the last of those; a
    modifier pressed changes what the key types), `release_all_keys`, or for a client's key a
    focus change (`stop_client_repeat`, from `focus_changed`: the lock's too) cancels it
    (`stop_repeat`; `InputState::repeat_firing`, a `RepeatFiring`, handles self-cancellation).
  - *Lone-modifier taps:* A bare modifier binding (`"Mod" = "launcher"`) is never matched on press
    (`Config::binding_for` skips `tap_sym` keysyms); instead, press arms `InputState::mod_tap`. Any other key
    press, pointer button, scroll, gesture, touch, or `release_all_keys` disarms it. If still armed
    on release, `tap_action` runs after forwarding the release to the client (which already saw the
    press).
  - *Scroll-wheel bindings:* `on_pointer_axis` forwards scrolls (`value120` 120 + 15 px for wheels,
    pixel deltas + stop for touchpads) after checking `wheel_bindings` (`Trigger::Wheel`). Wheel
    `value120` accumulates in `InputState::wheel_v120` (reversing resets it) to support hi-res
    wheels, capped at `WHEEL_STEPS_PER_EVENT` notches (a huge value must not spin the loop). Each notch triggers once unless within `wheel-binding-cooldown` on that axis
    (`InputState::wheel_ran`, an `Instant`, not the event's time), suppressing the bound axis from the client and obeying
    lock/menu/inhibitor filters: `Pila::may_run`, one for keys, wheels and taps.
  - *Priority and filters:* The filter runs before any input method's keyboard grab so Pila's keys
    never reach the IME. A keypad digit is looked up by its own name first (`KP_7`), whatever Num
    Lock makes of it. Before normal bindings, waking powered-off monitors consumes the key,
    `Ctrl+Alt+F<N>` (`XF86_Switch_VT_<N>`) runs `Action::ChangeVt` (allowed while locked), an open
    modal panel (`Pila::modal_panel_open`) captures all presses (`ModalKey` →
    `Pila::modal_panel_key`; pointer presses through `Pila::modal_panel_press`), an open window
    menu captures all presses, during Mod+Tab Escape and the arrows go to the switch
    (`Taken::Switch`), and Escape cancels an active move/resize (`Pila::cancel_drag`). Opening a modal panel
    closes transient panels (`Pila::close_transient_panels`: switcher, cheatsheet, overview, window
    menu); closing one reveals queued share or capture prompts (`Pila::show_waiting_panels`).
    Normal bindings do not run while locked (but `Action::runs_while_locked`'s and spawns with
    `allow-when-locked`: see "Session lock"), while the focused surface (or its menu's parent) holds
    a `shortcuts_inhibited` inhibitor (granted to all non-sandboxed clients), or while a focused
    X11 window holds an `XGrabKeyboard` grab (`xwayland::has_keyboard_grab`, without taking
    Smithay's single keyboard grab away from an input method); nor does a Mod+click start a move
    or resize then (`pointer_button`). `Quit` and `ConfirmQuit`
    (`Action::quits`) bypass shortcuts inhibitors (and in debug builds bypass lock, with
    `ConfirmQuit` quitting immediately), and so does `ToggleShortcutsInhibit`
    (`Action::escapes_inhibitor`): `Pila::toggle_shortcuts_inhibit` inactivates the focused
    surface's inhibitor, or activates it again, and for an X11 grab flips whether it holds Pila's
    keys (`xwayland::toggle_keyboard_grab`); a new inhibitor or grab holds them at once.
- **Keyboard layouts** (`keyboard_layout.rs`, `[keyboard] layout`): `keyboard_layouts` gives
  the layout names and the one in use, for `pila msg keyboard` and its events;
  `switch_layout` (`switch-layout`, which runs while locked) steps with wrap-around or picks a
  number (one past the last does nothing). While a virtual keyboard's keymap stands in, the
  physical keyboard's count: its names as the virtual one took over and the layout saved to come
  back to (`saved_layout`, kept with the rest of what the swap resets), which a switch changes
  instead.
- **Virtual keyboards** (`virtual_keyboard.rs`, zwp_virtual_keyboard_v1): Smithay hands
  their events in like a device's, and they are keyboards: keys go through
  `process_input_event` (bindings, `suppressed_keys`, idle activity) with the device's own
  `KeyboardSource` (`on_keyboard`), so a virtual release never releases a key the user holds.
  A device's keymap replaces the seat's while it types (`activate_virtual_keymap`;
  `InputState::virtual_keymap` says whose); the next physical key or the device going away
  brings the configured one back (`restore_configured_keymap`) from its saved text
  (`InputState::configured_keymap`, no recompile), with the layout and Caps/Num Lock from
  before. A device with no keymap, or the configured one, doesn't swap: the held and latched
  modifiers it sets with `modifiers` that weren't already (the masks are absolute) are let go as
  it goes (`InputState::virtual_modifiers`; its locks stay), else a killed `wtype -M ctrl` would
  leave Control held. `apply_keyboard_config` puts the configured keymap back first if a virtual one stands in (a config xkbcommon
  refuses keeps the user's, not the virtual one), then drops the saved one (`configured_keymap`). The input method's own (the client holding the keyboard grab,
  `InputMethodHandle::keyboard_grab_client`) is the exception: what it types are keys it
  hands back, and they go straight to the focus (`forward_input_method_key`; see "Input
  methods"). The ones it handed back pressed are kept (`InputState::handed_back_keys`):
  their release goes the same way after it let go of the keyboard, or died (Smithay releases a
  destroyed device's keys), else the app would repeat the key forever; not if a keyboard still
  holds the key, whose own release reaches the focus. The modifiers it sends echo those of the
  keys it got, maybe after their release, and go with the keys it hands back then (a quick Ctrl+a it answers late is still Ctrl+a); the
  held ones no physical key holds (`InputState::echoed_modifiers`) are let go by the next
  physical key or button press (`Pila::release_echoed_modifiers`: an echo of Super late would
  otherwise leave Super held, and Mod+Tab not ending; a Ctrl, a Ctrl+click) or as its keyboard
  goes, and its next key brings them back, as if each keyboard
  had its own modifiers. Pila's modal panels (the capture permission prompt, the share picker, the global
  shortcuts panel, the color picker, the quit dialog) take a virtual keyboard's keys and
  do nothing with them (`on_keyboard`'s `from_program`): a program mustn't allow its own
  capture or confirm its own shortcuts. Nor does a virtual keyboard's `modifiers` count while
  one is shown (a held Ctrl would make its Escape not plain, or go into a shortcut being
  recorded), and an input method hands back no new press while one, the window menu or the
  overview takes the keys (it would go past them to the window behind); a release whose press
  it didn't hand back goes nowhere. The pointer still answers them. While locked, no virtual
  keyboard or input method presses a key (`process_virtual_keyboard_event`: none reaches the
  lock surface, runs an `allow-when-locked` binding, wakes the monitors or switches VT), and
  its `modifiers` only let go of what the keyboard holds (`only_lets_go`): the release of a key
  or a modifier it held before the lock still goes, else it would stay held.
- **Input methods** (`input_method.rs`, text-input-v3 and input-method-v2, both Smithay's):
  text-input is for every client, input-method only for privileged ones (it reads everything
  typed). Smithay follows the keyboard focus: `KeyboardTarget` of a `WlSurface` (which
  `focus::KeyboardFocus` delegates to) moves the text input's focus with it, sends `enter`/
  `leave` while there's an input method, and deactivates it on leaving; an app's `enable`
  activates it. The input method usually grabs the keyboard while active
  (`InputMethodKeyboardGrab`, a `KeyboardGrab`): `on_keyboard` runs Pila's filter (bindings,
  `suppressed_keys`) first, so the input method never sees Pila's keys, then forwards through
  the grab. What it doesn't use it hands back through a virtual keyboard of its own: those keys
  go to the focus past the grab (`input_forward_bypassing_grab`), with no filter and not
  through Smithay's tracking of held keys, which would drop a key the physical keyboard still
  holds (through the grab they would loop back to it). Its candidate window (an
  `input_popup_surface`) is tracked by the `PopupManager` as `PopupKind::InputMethod`, so
  it's drawn, hit and redrawn with its window's or layer surface's popups. Its parent is the
  surface with the keyboard: a window's, a layer surface's, or a popup of either (a popover
  with a text field), in whose root's tree it's kept (and dismissed from: `dismiss_popup`
  looks the root up). Its location is in the parent surface's coordinates, as the text
  cursor's: `parent_geometry` gives the parent's own geometry (a window's, a popup's; none
  for a layer surface), which the drawing takes off (`render.rs` draws popups from their
  root's geometry). `place_popup` puts it below the text cursor (one with no width, as
  GTK sends, counts: Smithay drops only one with neither width nor height), above if it doesn't fit,
  slid sideways to stay in its room (`popup_bounds`): the output the text cursor is on (a
  window may span two), without the panels drawn above windows, which would cover it
  (`output_area`, usable, unless a fullscreen window covers the top layer:
  `top_layer_covered`); all of the output for a layer surface's. It's placed
  (`place_input_method_popup`) on creation, when the app moves its text cursor, and on each of
  its commits, as its size changes with what's typed. Smithay moves it onto the text cursor
  before telling Pila, so where Pila last put it is kept in its surface's data (`PlacedAt`,
  cleared when it's dismissed: Smithay shows it again without a parent to dismiss first);
  moving it from there is a change of Pila's own, redrawn at once (`Content::Sure`) where it
  was and where it goes. A new one gets its output's scale before its first buffer, as a
  window does. With no text field (the input method deactivated: Smithay takes its parent
  away) it shows nowhere, whatever its client draws (`surface_outputs`). Grabs: see "Pointer
  grabs". The lock screen never gets the input method: while locked, keys go to the focus
  past its grab (`Pila::forward_key`, which `on_keyboard` and `release_all_keys` forward
  with), and a lock surface given the keyboard loses the text input at once
  (`KeyboardTarget::enter` of `KeyboardFocus`), so the input method neither activates there
  nor sees what's typed.
- **Drag and drop** (`handlers/mod.rs`): a client's `start_drag` reaches `dnd_requested`
  (`handlers/mod.rs`), which runs Smithay's `DnDGrab` on the pointer or touch point that
  started it; Smithay's default would cancel every drag. Only once the grab is set does it take
  the icon and a carried window, and it re-picks the pointer's focus through the grab at once
  (`refresh_pointer_focus`): the window the drag left gets its pointer leave and the surface
  under it the drag's enter before the client's next roundtrip, not at the pointer's next move.
  kitty waits for that around a `wl_display.sync` and cancels a drag that sends nothing by
  then. Its icon (`Pila::dnd_icon`) is
  `Scene::dnd_icon`, drawn by `output_elements` at the pointer plus its offset (moved by the
  icon's `buffer_delta`, `handle_dnd_icon_commit`) above the scene (windows, layers), behind Pila's own panels (the window menu, a modal panel, the
  cheatsheet, the switcher, the overview's front) and the cursor, given frame
  callbacks with the cursor (`frame::other_trees`), redrawn as the pointer moves on every output
  it reaches (`Pila::pointer_outputs`), and dropped
  by `DndGrabHandler::dropped`/`cancelled`. Smithay never sends the source
  `wl_data_source.target`. Nor does it end a drag whose source is destroyed (its app died): the
  pointer drag's Wayland source is kept (`Pila::dnd_source`) and `after_frames` cancels the drag
  once it's gone (`cancel_orphaned_drag`): the target hears it leave instead of being offered
  data nobody can send until the release.
  X11 apps drag through Smithay's window manager (XDND), which
  speaks for them: a drag over an X11 window goes to its `X11Surface` (`focus::DndOffer`, the
  pointer focus's `DndFocus`), not to its surface, Xwayland passing no Wayland drag on; and an
  X11 app owning `XdndSelection` with the left button held starts a `DnDGrab` itself (not
  through `dnd_requested`: no icon), its XDND messages answered by a proxy window over all of
  X's, hidden while the pointer is over an X11 window so that X carries a drag between X11
  apps itself. The app's `XdndLeave` reaching the proxy while it's shown (Escape over a
  Wayland window) is a cancel: Smithay (Pila's fork) unsets that `DnDGrab`, so the window hears
  the drag leave and the release drops nothing.
- **Windows carried by a drag** (`toplevel_drag.rs`, xdg-toplevel-drag-v1, Pila's own on the
  `wayland-protocols` bindings): a client makes a drag object for a data source and attaches
  one of its toplevels with the pointer's offset on it (a browser's tab dragged out as a new
  window, or a whole window dragged by its only tab). `dnd_requested` starts it
  (`toplevel_drag_started`, the `Source` downcast to its `WlDataSource`); a window mapped then
  is picked up (`pick_up`: out of a fill state or snap with `restore_for_drag`, raised with its
  dialogs above it by `keep_transients_above`, which ends in `keep_on_top`), and one attached
  before its first commit is placed under the pointer by `place_new_window` (`toplevel_drag_place`, no open animation)
  while the drag is ongoing (mapped before it starts, it opens where windows do and the start
  picks it up). Once its drag has ended the object is inert (`Phase::Ended`): an attach is
  ignored, or the client could open a window under the pointer whenever it liked. Each pointer motion moves it
  after the grab's (`toplevel_drag_motion`, `move_window`: in place in the stack; out of a fill
  state or snap first, if it was given one meanwhile), its title bar
  kept reachable as a move keeps it (`reachable_location`, shared with the move grab), and
  `end_dnd` leaves it where it is (`toplevel_drag_ended`), with no snapping. Always under the
  pointer, it's never the drop target: `window_under` passes over it while the drag lasts (the
  one place `Pila::under` and the scene's order differ). Its `Window` is kept once mapped: one
  taken off the `Space` (unmapped, minimized) is detached at the next motion, and its next
  mapping is a new `Window` the drag doesn't place. `grabbed_window` counts it (it comes along
  to another workspace, isn't sent away, and IPC settles it as a move), but Escape is the
  app's (`pointer_grab_window`, Pila's own move or resize only). Errors: a second drag object
  for one source, another toplevel attached while one still is (the same one again only
  changes the offset), destroyed during its drag. The offset is clamped to `MAX_EXTENT`. Not
  `is_privileged` (a client moves only its own windows); pointer drags only (no touch).
- **Backends** (`backend.rs`): `Pila::backend` is a `Backend` enum, `Winit` (nested,
  `winit.rs`), `Udev` (DRM/KMS + libinput + libseat on a TTY, `udev/`) or `Headless`
  (tests, `headless.rs`), chosen by `--backend` or by whether `WAYLAND_DISPLAY`/`DISPLAY`
  is set. `main` checks first that `libEGL.so.1` can be loaded (`missing_library`), since
  Smithay panics if it can't. At startup, udev opens the primary GPU again while it's busy or
  refused, or opens without DRM master (`udev::is_master`, as libdrm's `drmIsMaster`: the fd is
  closed first, as one that never was master can't take it), for up to 5 s, then as it comes
  (`udev::open_device_at_startup`, `open_as_master`: a greeter's session may still hold it),
  blocking, as nothing else runs yet. As Pila quits, it clears its outputs and pauses the GPUs
  (`UdevData`'s `Drop`), so Smithay doesn't try to put back the display state it found: by then
  the seat is closed, and the kernel would refuse the commit anyway. Code outside the backends uses `Backend`'s methods (renderer for dmabuf
  imports, `queue_redraw`/`queue_redraw_output`, `draws_cursor`, `cursor_changed`, LEDs, VT switch) rather than matching. All
  feed the same `scene()`, `render.rs`, `frame.rs` and `post_render`. `Pila::new`
  hard-codes a keyboard and pointer for all. Each renderer, when created, goes through
  `render::renderer_ready` (every backend): wl_shm offers the
  formats it reads, captures get its dmabuf formats (`capture::DmabufTarget`), and
  `render::warm_up` runs (the rounded-corner and blur shaders, a draw into an offscreen texture of
  what a window is made of: a solid, a rounded one, a texture uploaded from memory, blended, and
  an `ImportMem::update_memory` subimage transfer so the driver's shm upload path starts warm),
  so the first frame or shm commit that needs them doesn't pay for it: a driver builds what a kind
  of draw needs when it's first made, not when its shader is compiled, which more than doubled the
  first frame of the first window opened. Headless keeps a render feedback and a scanout one, built
  as udev's (`udev::outputs::scanout_feedback`), which the control socket's `dmabuf_feedback` tells
  every window's surfaces (`headless::set_surface_feedback`), as bare metal does as they go on and
  off a plane.
- **Panics** (`sync.rs`, `main::log_panics`): past startup a panic ends the session, so the code has no
  `unwrap`/`expect` that rests on more than a local, stated invariant: mutexes go through
  `sync::Locked::locked` (a poisoned one only follows a panic that already ended Pila), user
  data through `get_or_insert`, the rest through `let`-`else` (with a log where it means
  something went wrong). A panic, on any backend, is logged as "pila
  crashed" with its location, the version and a backtrace, captured whatever `RUST_BACKTRACE`
  says (`main::log_panics`): a login session doesn't set it, and a tester's first report should
  say where it happened.
- **Off the event loop** (`off_loop.rs`, `channel.rs`): work off the event loop in general (a
  thread, its result back through a channel) is `Pila::off_loop`. Its channels, and every other
  one made past startup (the copy thread's, the tray's, the portal's in `start_portal`), come from
  `channel::channel`, which fails out of file descriptors where calloop's panics (clippy turns
  calloop's away); the caller does without, as without the thread.
- **Headless (tests)** (`headless.rs`): virtual outputs (`--headless-outputs NAME:WxH[@HZ][/fixed][=MAKE/MODEL[/SERIAL]],...`;
  each also offers 1024x768 and 1920x1080, and can do adaptive sync but a `/fixed` one) rendered into offscreen textures on a render node
  or Mesa's software device, each paced by a timer at its refresh rate (at most one redraw
  per period, `HeadlessOutput::last_render`) while a redraw is asked for it. One that's off or
  disabled isn't drawn, and what was asked for it is dropped there (`prepare`), as bare metal
  drops it for an output without a CRTC: kept, its last frame never moving on, it would bring
  the timer back at once forever; the pass still runs, and confirms a pending lock with every
  output off. `[[output]]` applies in full (`headless::apply_output_config`, with
  wlr-output-management's overrides), gamma, power and adaptive sync (on every virtual output
  but a `/fixed` one, reported back on its head as udev does) are kept in memory (power as bare metal
  has it: off while disabled, on once enabled again). Mod defaults
  to Super and nothing starts without `-c`/autostart. The control socket
  (`test_control.rs`, `$XDG_RUNTIME_DIR/<WAYLAND_DISPLAY>.control`, the user's alone (0600, as the IPC
  socket), JSON lines; its
  commands are in the module doc) injects `TestInput` events through
  `process_input_event` (pointer moves are relative motion), reads pixels of the last
  frame, adds/removes outputs, answers `invariants` with what `broken_invariant` finds now (for
  a test to check after each step: `tests/random_sequences.rs`, random sequences of window
  management shrunk to the shortest that fails), and answers `state` with `Pila::state_json`
  (`introspect.rs`: windows with geometry, stacking, workspace, fill/snap state,
  decorations and rule props; focus, Mod+Tab, layers, outputs, pointer, lock,
  animations). A new feature exposes there what its tests need to check. With `PILA_HEADLESS_CHECK_REDRAWS=1` (set by the
  test harness) each output has a second damage tracker that follows what's drawn
  (`check_redraws`): on each render pass and every 50 ms, an output no redraw was asked for
  that has damage anyway is suspect, and Pila panics if no request explains it within 20 ms (a
  request may come later in the same iteration). Not while animating or a lock is pending, while
  an animation whose time is up is still held (`Pila::animations_held`: `step_animations` hasn't
  asked for its last frame yet), nor while an idle callback of `defer_redraws`
  hasn't run (`Pila::deferred_redraw_idles`): those redraws are asked for,
  not yet queued. The state counts both too: such an animation as `running`, such a redraw as
  `redraw_pending`, so a test's `settle` doesn't stop before them. With
  `PILA_HEADLESS_CHECK_INVARIANTS=1` (also set by the harness), every 50 ms
  `broken_invariant` checks that input can't get stuck: no popup grab (pointer or keyboard; an
  input method's keyboard grab isn't one) outlives every menu (its candidate window isn't
  one), and the keyboard isn't on a layer surface that takes none; while locked, the keyboard
  and the pointer are on a lock surface or nothing; each window is in one place only (the
  `Space`, `parked`, `minimized` or `unmapped`), one in the focus history in one of the first
  three; the windows kept on top are above the others, X11 menus above all
  (`Pila::keep_on_top`); and each output's off flag agrees with its backend (`stale_power`). One broken for 500 ms (a client may be slow to destroy a dismissed
  menu) is a panic. A new kind of grab, focus or place for a window Pila takes gets its
  invariant there.
- **Nested-only** (`winit.rs`): named cursor shapes are drawn by the host (`apply_cursor`),
  but while the cursor is magnified (`shake_cursor.rs`) Pila draws them from its own theme
  and hides the host's; client cursor surfaces are drawn by Pila (`cursor.rs`). Smithay's winit
  backend doesn't pass on that the pointer left the window (winit's `PointerLeft`, which it takes
  for touch alone), so a drawn cursor lingers at the edge. Keys held when the host takes focus away
  (e.g. GNOME's Alt+Tab) never get a release (Smithay's winit backend drops winit's synthetic ones),
  so `WinitEvent::Focus(false)` calls `Pila::release_all_keys`. A resize to no width or height (the
  host collapsing the window) is ignored: the output keeps its size (and `input::clamp_into` keeps
  the pointer on one of none anyway). The dmabuf global is created in `winit::init_dmabuf`. Input is
  absolute motion only, mapped onto the single output; relative motion is derived from it. When the
  host's connection fails (the host session ended or crashed), winit ends its loop and Smithay's
  source removes itself without an event; `winit::HostWindow` wraps it and turns that end into
  `Nested::Ended`, which stops the loop, and `main` then fails ("lost the host compositor",
  `winit::host_lost`). Without it Pila ran on with no window while winit's thread watching the
  host's socket spun on the dead connection, printing `Io error: Broken pipe` nonstop.
- **Cursor** (`cursor.rs`): a client's cursor surface (`wl_pointer.set_cursor`) is drawn at
  `surface_position` (pointer minus hotspot, on top as `Kind::Cursor`) and gets frame callbacks
  like any surface; `handle_commit` moves the hotspot with the buffer's offset on every commit.
  Named shapes (cursor-shape, Pila's own grab cursors) come from `CursorTheme` (one,
  `Pila::cursor_theme`, for every backend and capture) where Pila draws them: bare metal always,
  nested and headless only magnified; `Pila::frame_input` leaves `FrameInput::named_cursor` empty
  where the host draws it (`Backend::draws_cursor`). The theme and size are `[cursor]`'s, else
  `XCURSOR_THEME`'s and `XCURSOR_SIZE`'s (`CursorTheme::load`); set in the config, `session_env`
  hands them to what Pila starts and `export_environment` to the session bus, and a reload that
  changes them loads a new `CursorTheme` and exports them again (`apply_config`). A thread reads the xcursor theme at
  startup, every shape at every nominal size up to `LARGEST_IMAGE` times the size, and
  until then the built-in arrow stands in (one buffer, kept: a new one each frame would be
  damage), so no frame reads a file; when it's done it pings `Pila::cursor_loaded`, which redraws
  the pointer's outputs (a reload's own redraw comes before the theme is read) and gives X the
  theme's arrow for windows that set no cursor (`set_x11_default_cursor`, also when the window
  manager starts), with XSETTINGS (`set_xsettings`: `Gtk/CursorThemeName`,
  `Gtk/CursorThemeSize`, and `Xft/DPI` at 96, Xwayland's scale being 1). `get` picks the image for a buffer scale, `get_magnified`
  the smallest at least as large as a magnified cursor shows.
- **Shake to find** (`shake_cursor.rs`, `[cursor]`): every pointer motion that moves Pila's
  pointer (`Pila::pointer_motion`, not a locked pointer nor a warp) goes to `ShakeDetector`,
  which keeps the last second of motion as the points where it turned (a move less than a
  right angle off the last stretch moves its end instead) and calls it a shake when the way
  travelled is over 4 times the diagonal of its box and the box is at least 60 px across. A
  shake starts or continues `Phase::Growing` (1 to `shake-magnification` over 500 ms of
  shaking, frozen at the last shake: frames come from the motion, which redraws the cursor);
  a calloop timer `HOLD_MS` after the last shake starts `Phase::Shrinking`, an `Animation`
  that `step_animations` steps and `animating` counts, on the pointer's outputs (more than one if
  they're mirrored: `Pila::pointer_outputs`), locked or not.
  `[animations]` `slowness` scales all three, and with animations off growing and shrinking are
  instant. `Pila::cursor_magnification` is the factor (`None` at rest), taken into
  `FrameInput::magnification`: `render::pointer_elements` draws a named cursor from
  `get_magnified` at the theme's size times it and a client's surface through
  `RescaleRenderElement`, both around the hotspot, which stays at the pointer (hit testing
  doesn't change). Starting and ending the magnification calls `Backend::cursor_changed`
  (nested, who draws a named shape changes). A bigger cursor than the cursor plane is
  composed (Smithay falls back by itself). Turning it off in a reload puts the cursor back at
  once (`reset_shake_cursor`).
- **Cursor hiding** (`cursor_hide.rs`, `[cursor] hide-when-typing`, `hide-after-inactive`):
  a key press forwarded to a client that isn't a modifier alone (`on_keyboard`'s `typed`) calls
  `Pila::cursor_typed`; pointer motion, buttons, scrolling and a gesture's begin call
  `Pila::cursor_pointer_input` in `process_input_event`, before their handlers look at the
  cursor. Hiding swaps `Pila::cursor_status` for `Hidden` and keeps the old one in
  `CursorHide::saved`, so the renderer, captures' cursor metadata, shake to find and the
  nested host (`Backend::cursor_changed`) see a hidden cursor with no check of their own;
  `SeatHandler::cursor_image` stores what clients and grabs set meanwhile there instead
  (before its same-cursor shortcut), and pointer input puts it back. The inactivity timer is
  armed at the start (`main`) and by pointer input when there's none, not reset by each
  motion; `apply_config` replaces it when the time changed (`CursorHide::timer` keeps the
  time it was armed for): when it fires it hides the cursor or waits for what's left since
  `last_pointer_input`.
- **Monitors** (`edid.rs`, `Pila::outputs.monitors` by output name): on a connector connecting,
  `udev/` reads its `EDID` property and `edid::parse` takes make (the PNP code), model
  and serial from the base block; a missing or invalid one leaves "Unknown". Make and model go to
  `wl_output` and `xdg-output` through `PhysicalProperties`, and with the serial to
  wlr-output-management in `output_heads`. An `[[output]]` section may name the monitor instead of
  the connector (`Config::output`: the monitor, then its model, then the connector); only that one
  section applies. `Pila::output_section` returns it under the output's name, since
  `Outputs::overrides` and `is_internal` go by the connector. Set before the output's settings
  are read, removed when it goes. Serials aren't logged: `Monitor`'s `Debug` leaves it out, a saved
  set's key (`monitor_set_key`) isn't written there, and `Output::new` isn't given it, as Smithay
  logs what it gets (an error in the config still quotes a section's name). Headless outputs get a
  monitor from their spec.
- **Windows when outputs change** (`windows_return.rs`; every backend, wlr-output-management's
  changes too): an output removed runs `Pila::output_removed` (`fixup_windows`, which first moves
  windows along with an output that moved since they were last fit to the outputs,
  `Outputs::places`: another plugged in to its left, a scale changed on one beside it, the layout
  shifted to start at 0,0; off the `Space` too, and their restored places, and the pointer with its
  output; then a title bar left outside the usable area of an output that moved or shrank comes back
  in, `Pila::follow_outputs`, as a connected output does too; the gone output's windows (off the
  `Space` too, at the place they come back to) noted to go back when an output of that name comes
  again, if not moved meanwhile, where they are in the stack (`Pila::bring_windows_back`, from
  `refresh_output_heads`), one still where another output that went before left it keeping the note
  of that one (`note_windows_leaving`: every monitor powered off, one after the other), and so one off
  the `Space`, which was put nowhere since (one sent to another output, a minimized dialog going
  with its window, loses the note: `windows_return::sent_elsewhere`); a window mostly on it is moved whole even with a sliver on another
  output, `windows_return::just_left`; a window's move or resize ends first
  (`end_move_or_resize`) if the pointer must jump to a remaining output, or an output moved in the
  layout, which the grab would take for a drag; then the pointer's focus refreshed:
  the pointer put back on a remaining output keeps its focus otherwise, on what was under it there,
  a lock surface just dropped while locked).
- **Bare metal (udev):** `udev/mod.rs` owns the seat session, `UdevData`, and per-GPU `GpuDevice`
  entries in `UdevData::devices` (outputs keyed by `OutputId`: device node + CRTC). Submodules:
  `outputs.rs` (connectors/outputs), `draw.rs` (frames/vblanks), `render_late.rs` (frames drawn
  late in the period), `recovery.rs` (DRM failures), `gpus.rs` (the GPUs' APIs), `primary.rs`
  (which GPU renders), `secondary.rs` (`other-gpus`), `input.rs`, and `gamma.rs`.

  - *GPUs and multi-GPU:* Pila renders on the seat's primary GPU, chosen at startup by
    `primary.rs` (`render-gpu`'s card, else the boot GPU if it has a render node, else the first
    card that has one: a boot display that can't render, such as simpledrm, is passed over; with
    no boot GPU, as on a system on a chip, the first card with connectors that can also
    render, else the first with connectors that isn't a firmware framebuffer, which a render-only
    GPU draws for through Mesa's kmsro, else the first that can render), owned by `UdevData::gpus`
    (`GpuManager`) and lent per use via `primary_renderer` (outside the backend, `Backend::renderer`
    returns `Option<RendererRef>`). When `other-gpus = true` (`secondary.rs`, `docs/MULTI_GPU.md`;
    off by default and toggled live via `apply_other_gpus`), secondary GPUs open at startup, on
    `UdevEvent::Added`, and after VT resume (`add_gpu`; dropped on `Removed` or `other-gpus = false`
    with outputs unplugged, any display device but the one Pila started on, told by its own DRM
    events and not its render node, which a DisplayLink or KMS-only device shares with the
    primary: `is_primary_device`; its render node leaves the GPU manager, unless another device shares it, and its
    "no renderer" warning is logged again if it comes back failing: `UdevData::release_render_node`;
    a GPU whose renderer or DRM event source can't be made as it's added, `try_add_gpu`, is taken
    out the same way, and a renderer the manager can't lend is logged once per GPU). Secondary
    outputs are set up with their own GPU's renderer (`setup_renderer`) and draw via a
    `MultiRenderer` from the primary (`draw_renderer`; both `OutputRenderer`), wrapping elements in
    `PrimaryGpuElement` (never direct scanout; captures draw from the scene). Copies use dmabuf
    import or fall back to CPU memory—and always use CPU memory for software renderers (`gpus.rs`'s
    `draws_in_software` checks `GL_RENDERER` in addition to Smithay's EGL software check so
    `llvmpipe` on KMS doesn't segfault). Connector
    collisions across GPUs get suffixed by `unique_name`. Outputs follow `[[output]]` or stack left
    to right using rounded-up logical widths matching `Space::output_geometry`. Named cursors come
    from `cursor::CursorTheme` (loaded on a startup thread; built-in arrow until ready).
  - *Vblank pacing and idle throttling:* Redraw requests mark `OutputSurface::ask_redraw` and
    schedule one idle `render_all`. An output with a frame in flight waits for `frame_finish` (which
    also delivers kernel-timestamped presentation feedback; stray vblanks with no commit in
    flight (`CrtcState::in_flight`, an `InFlight` carrying a `Commit`: a frame or a gamma ramp)
    are ignored, and so is one stamped before the commit in flight, `InFlight::at`
    by the kernel's monotonic clock (`draw::flip_predates_commit`, 1 ms of slack, not for a torn
    flip): an event of the CRTC's setup before it was cleared and set up again, read only after the
    new setup queued its frame, since Smithay's event names only the CRTC; checked only for the first
    event after a reset that found a commit in flight, `OutputSurface::stale_flip` (kept across an output
    set up again on its CRTC, `UdevData::stale_flips`), since one dropped
    wrongly freezes the output). A vblank a driver lost leaves the output frozen for good: a redraw asked
    for over a second after the commit (`InFlight::since`) logs it once a commit
    (`draw::flip_overdue`; no timer). If a redraw produces nothing to present, `draw::idle_until`
    (`CrtcState::idle_until`, woken by `schedule_idle_redraw`) throttles subsequent potentially-empty
    redraws (`draw::idle_wait`) until half a period before the next vblank, capping loops of empty
    client commits (`redraw::brings_content`) or hidden-cursor motion to 1/refresh. Requests carry
    `redraw::Content` (`OutputSurface::redraw`): compositor changes (`Sure`) never wait (up to
    `SURE_STREAK` consecutive empty redraws); new client content (`Client`) gets one immediate try
    per wait before consecutive empty redraws (`idle_streak`) also wait. Pending locks never wait,
    and outputs that cannot draw right now (`draw::prepare`) arm no wait.
  - *Late rendering (`render-late`, `udev/render_late.rs`, `draw::hold_late`):* On steady scenes,
    `CrtcState::render_at` + `schedule_late_render` hold each frame until its safety margin before
    the next vblank so mid-frame commits and pointer motion land one refresh sooner. Margin = worst
    recent readiness (`RenderTiming`: `prepare` to max of commit queued and GPU fence via
    `Pila::watch_gpu` → `Backend::gpu_done`, tracking direct-scanout and composited frames
    separately) + other outputs' worst + `render_late::SLACK`, floored at half a period
    (`MIN_MARGIN_DIVISOR`). Disabled until measured, after unfenced composited frames, with vblanks
    older than 1 s, after torn frames (`CrtcState::torn`), under adaptive sync, on the first frame
    after a modeset, while a lock waits, during animations, or for 300 ms after a window or
    layer appears or a window is drawn at a new size (`Pila::start_settling` from `animate_open`,
    `layer_committed`, and `geometry_committed`'s `DrawnSize` → `render_late::settling`). Leaving
    steady state releases held frames immediately (`render_late::still_held`); a late/missed held
    frame (`Commit::Frame`'s `held`) backs off late rendering on that output for 2 s. Held frames
    count as in-flight for `back_to_back` missed-refresh checks.
  - *Failure recovery, CRTC lifecycle, and link retraining:* DRM render/queue failures isolate only
    the failing output with exponential backoff (but a direct scanout frame's commit, drawn again
    at once composited: *Direct scanout*) (`recovery.rs`: 100 ms doubling to 10 s, logged at
    1st/2nd/4th… failure, acquiring DRM master before retry, but neither while the session is on
    another VT, where master would take the screen from the session there:
    `recovery::retry_step`; reset on success, `ActivateSession`, or power-on). What a failure does depends on the kernel's errno (`recovery::Fault`,
    `recovery::action`): EBUSY waits a refresh period for its first 4 in a row, not 100 ms; EACCES
    or EPERM (no DRM master: the moment between a VT switch and the session's pause reaching Pila,
    after which nothing is drawn until `ActivateSession`) is a debug line the first time, a warning
    from the second; ENODEV (the device or connector gone) parks the output, no retry, until its
    CRTC starts over (`Recovery::park`; udev's event removes it meanwhile); anything else (EINVAL,
    ENOSPC, ENOMEM, a renderer failure) backs off, but a direct scanout frame's commit (above;
    its EBUSY retries like any other's).
    A failed render or queue resets the swapchain's buffer ages, as Smithay already
    counted the frame in its damage tracker (a failed render) or its swapchain (a failed queue), so the retry draws whole. Per-CRTC runtime state (`CrtcState`) always resets wholesale via `CrtcState::default`
    on `OutputSurface::crtc_cleared`, `crtc_set_up`, and `ActivateSession` (there
    `CrtcState::reset_with`: a frame Smithay still has on its way, its page flip event not read
    yet, stays in flight, else the next frame would be queued behind it and freeze; and on a
    mode change, `CrtcState::remodeled`: whatever commit is on its way, a gamma ramp's still taken for
    one, not counted as a frame shown). CRTC setup
    (`enable_output`, `set_output_power`) uses `initialize_with_fallback` (up to 8 tries along
    `fallback_order`: lower refresh, then smaller modes, never interlaced, but after an interlaced
    mode the progressive one of its size and rate; the mode itself from `pick_mode`, progressive
    over interlaced, `pick_index`, as some TVs prefer 1080i and some drivers refuse it;
    `output_power.rs` follows with `Pila::fit_to_outputs`), whereas explicit `apply_output_config` mode changes fail directly
    without fallback, all of them before the outputs are placed, one that failed tried once more
    after the others if any worked (`outputs::with_retry_after_others`: on a link two outputs
    share, one going up may fit only once the other went down). When a mode didn't fit the link's
    bandwidth, Smithay may have taken the other outputs' modifiers (compression) away; an output
    powered off, disabled or disconnected frees bandwidth and gives them back
    (`udev::restore_modifiers`). After each connector scan with the session active,
    `retrain_bad_links` detects kernel `link-status = Bad` DisplayPort links, re-reads modes, and
    resets the link via atomic `ALLOW_MODESET` (or power-cycles with `initialize_with_fallback` /
    `fallback_for_unlisted` and `Pila::fit_to_outputs`; outputs that fail to come back stay off as `off_until_input`).
  - *Sessions, VT switches, and hotplug:* Session locks confirm only once every output that's
    powered on has shown a locked frame (at once with none on: `draw::lock_shown`). `PauseSession`
    releases held keys; `ActivateSession` (`udev::session_activated`) takes DRM master, resets
    devices (`activate(true)`: every connector off in one modeset, since another compositor may have
    left them on other CRTCs; a device whose `activate` fails, DRM master not granted, is marked
    `GpuDevice::needs_activate` and activated again by a retry of its own, keyed by the device, not
    an output (it may have none, or lose the one it had while away), with a frame failure's backoff,
    `GpuDevice::activation` and `UdevData::retry_activation`; a frame of one of its outputs failing
    meanwhile tries too, `recovery::RetryStep::Activate`; its outputs then start over as below and
    `scan_connectors` and `apply_outputs` run for it), resets `CrtcState` (`UdevData::start_over`),
    puts back the color settings another session may have left (`reset_color_properties`, as at
    connection), reapplies gamma (`reapply_gamma`, dropping mismatched sizes via `ramp_fits` and
    notifying `Pila::gamma_control_lost`), powers on outputs requested while away
    (`power_on_when_active`, tracked by `output_power`), rescans connectors, opens secondary GPUs
    (`apply_other_gpus`), and reapplies outputs. The connector scanner (`smithay-drm-extras`, from
    Smithay's tree at its rev: it also reports connectors gone from the device's list, as an MST
    dock's are when unplugged) reports connectors connected or disconnected, and of those that
    stayed connected only a changed mode list (`DrmScanEvent::Changed`, left to what follows). Its
    CRTCs come from `outputs::DesktopCrtcMapper`: Smithay's `SimpleCrtcMapper` shown only connected
    connectors that aren't `non-desktop`, so a VR headset doesn't take a CRTC a monitor needs; a
    connector connected without a CRTC (more monitors than CRTCs) is a warning, and no output. After
    the scan, Pila looks at those that stayed connected (`rescan_connected`, session active): one
    that connected with no modes or no CRTC (no output was made) gets its output once it lists some
    or a CRTC is freed; on one with an output, another monitor
    (its EDID, `edid::Monitor`) or the current mode gone sets the output up again
    (`disconnect_connector`, without `keep_a_screen_on` in between, then `connector_connected`, as a KVM switch or a dock that keeps the
    connector connected needs), and a changed list that keeps the mode is taken
    (`outputs::rescanned`); a scan that read no modes or no EDID changes nothing, and an output with
    a bad link is left to `retrain_bad_links`. Removed outputs
    run `Pila::output_removed` (see *Windows when outputs change*) and retire `wl_output` globals via
    `clients::retire_global` (disabled immediately, destroyed 10 s later). `keep_a_screen_on`
    turns one output back on if none is (`output_management::output_to_keep`: the internal panel,
    `is_internal`: eDP/LVDS/DSI, else the leftmost; the next if its CRTC can't be set up), at the
    end of `scan_connectors` (startup and hotplug) and in `connector_disconnected` before the gone
    output is unmapped, so its windows move there. `apply_output_config` (both backends) never
    leaves none on either: with every output off in the config `output_to_keep` stays on, and on udev one isn't turned
    off while no other is on (those it turns on failed, a lid closed over an external monitor
    whose modeset fails); either way the user gets a notification (`Pila::no_output_left_on`). A closed lid (libinput's lid switch, `InputEvent::SwitchToggle`:
    `Pila::set_lid_closed`, then `apply_outputs`) turns internal panels off while a non-internal
    output is connected and configured on: `Pila::effective_output_config` applies
    `Pila::lid_rule` on top of `configured_output_config`, so every path that applies outputs
    follows it, and `scan_connectors` (headless: `remove_output`) re-applies outputs while the
    lid is closed, for a monitor plugged or unplugged. Undocked, the lid changes nothing: logind
    suspends or not (`HandleLidSwitch`).
    `fullscreen_request` honors the requested output (`set_fill_state_on`).
  - *Input, gestures, and transforms:* Libinput devices receive keyboard LEDs and
    `[input.touchpad]`/`[input.mouse]`/`[input.trackpoint]` settings (`configure_pointer`;
    `pointer_config` picks the section: touchpads by tap capability, trackpoints by udev's
    `ID_INPUT_POINTINGSTICK=1`, `is_pointing_stick`). `scroll-factor` isn't libinput's:
    `Pila::on_pointer_axis` multiplies what clients get (value and `value120`, not wheel bindings'
    notches) by `InputConfig::scroll_factor`, chosen by the axis source, so it holds on every
    backend. Relative pointer motion uses `pointer_motion` and clamps to outputs. Touchpad gestures
    (`gestures.rs`) forward via pointer-gestures except swipes whose finger count is bound in
    `[gestures]` (`Pila::input.swipe`: locked direction, thresholded trigger, continuous stepping
    for window switching; not taken when locked or shortcuts-inhibited at its begin, and one taken
    runs nothing while locked or behind a modal panel or the window menu, `run_swipe`; begin/end
    redraw all outputs, updates only on action steps via `on_gesture_swipe_update`). Output rotation
    uses `Output` transforms (Smithay rotates rendered frames and swaps `Space` logical dimensions;
    clients draw upright). Touchscreens are not yet implemented.
- **Render loop** (`render.rs`, `frame.rs`; `winit::redraw`): collects `Pila::scene()` (`scene.rs`; windows front to back with
  their title bars) and the cursor *before* borrowing the backend (`Pila::frame_input`; built
  once per pass and shared by the outputs drawn in it, `udev/draw.rs::render_all` and
  `headless.rs`'s, after each one's commit timers applied, its cost counted in the first
  output's frame; and once for the captures and screencopies of an `after_frames`). An
  output's elements leave out the windows and layer surfaces that don't touch it
  (`SceneWindow::bounds`, from `window_visual_rect`; an animating one by where its effect draws
  it, `effect_rect`; a sliding one never), builds elements with
  `render.rs` (backend-neutral, but on `GlesRenderer`: `PilaRenderElement` is concrete,
  since Pila's custom shaders need `GlesFrame`), and renders them: nested and headless
  through the damage tracker's `render_output` directly, bare metal through its `DrmOutput`
  (`render_frame`, `queue_frame`; where KMS can't wait for the render itself, no in-fences on
  legacy KMS or older NVIDIA drivers, `udev/draw.rs::wait_for_render` waits for it first, a
  refresh period at most). Smithay's `space::render_output` isn't used because it can't
  interleave title bars with windows. Afterwards `frame.rs` (backend-neutral) records each
  drawn surface's primary output from the render states, sends presentation-time feedback
  once the frame is submitted, and sends frame callbacks only to surfaces whose primary
  output it is and to the windows previewed live on it, hidden ones too (by the switcher, the share
  picker and the overview's workspace thumbnails; other surfaces shown nowhere: once a second, `HIDDEN_FRAME_THROTTLE`, so a
  covered animating client doesn't spin; `schedule_hidden_frames`, from `after_frames`,
  checks only when `Pila::hidden_frames_dirty` is set — by a hidden surface committing with
  pending callbacks, by `update_primary_outputs` when a surface loses its primary output, by
  `map_window`, by a screencopy waiting on an output that's off, or when the previous timer fires —
  and asks for a redraw after that second while
  such a surface waits, since nothing else may redraw; a surface whose primary output is
  turned off counts as shown nowhere (`output_power::is_off`, `frames_from`: a flag in the
  output's user data, for where no `Pila` is at hand, written by the backend wherever its
  power changes, `output_power::set_off`, so it says what `Pila::output_off` says: on bare
  metal `OutputSurface::power_changed`, as its CRTC is set up or cleared by power, enable or
  disable, or a power-on waiting for the session fails), and with every
  output off the timer sends those callbacks itself (`send_hidden_frames`), nothing being
  drawn; a captured window's hidden surfaces,
  off-space ones included, get theirs from its capture instead: see "Screen capture"); frame
  callback times and feedback both use `Pila::clock` (CLOCK_MONOTONIC). Once per event-loop
  iteration, however many outputs were drawn, `Pila::after_frames` (`state.rs`, from
  `main.rs`'s `event_loop.run` callback, a flush after it) tells the idle notifier of the
  iteration's input (once: each call re-arms every timer), saves sessions, sends keyboard
  layout and window-switch events, updates the capture indicator, draws the cheatsheet's content
  once it can, cancels an orphaned drag and refreshes the window menu, then, when an output was
  drawn, `Pila::housekeeping` is set or a capture is due: applies the commits fifo unblocked
  (skipped when none were signaled), updates suspensions, captures, screencopies, screencasts and
  the share picker's previews (only when an output was drawn or `capture_due` and
  `Captures::has_work`, a screencast is streaming or the share picker is open; see "Redraws are
  on demand, per output"), `space.refresh()`, taskbar updates, IPC events, idle inhibitors,
  `popups.cleanup()`, animations (skipped when nothing is animating), the overview's layout
  (`overview_laid_out`), hidden surfaces' frames (when dirty) and slide textures
  (`prepare_slide_textures`, skipped when `SlidePool` already matches the outputs); else only
  the IPC events already due (`send_ipc_events_due`). Buffer age (for partial repaints) needs
  the window's EGL surface made current first (`winit::make_surface_current`); Smithay's `bind`
  is lazy, and querying without it fails with `EGL_BAD_SURFACE` every animated frame.
- **Scene and hit testing** (`scene.rs`): `Pila::scene` collects the layer surfaces and mapped
  windows front to back, with what drawing their title bars needs, up front so that a backend
  renders without borrowing `Pila` (`frame_input` adds the cursor). `Pila::under` is the hit
  testing that must agree with it: layer surfaces above the windows, the popups of the layer
  surfaces below them (drawn above the windows too, `render::lower_layer_popups`, so a bottom
  panel's menu opens over a maximized window; with the surface while it animates, and with it
  under the overview), the windows (`window_under`, giving a `Hit`: a client surface or a part
  Pila draws or handles, such as its title bar or the black around a fullscreen window), then the layer surfaces below; while locked, only the lock surface of the
  output under the point (`Under::Lock`). `surface_under` is the client surface for pointer
  focus, `None` over Pila's decorations. Nothing is hit over the switcher or the cheatsheet
  (`switcher_view_covers`, `shortcuts_view_covers`), and only the upper layers while the
  overview is open. The modal panels sit above both: `modal_panel` names
  the one shown (share picker, color picker, apps' shortcuts, capture permission, quit dialog),
  which takes all input (`modal_panel_key`, `modal_panel_press`); opening one closes what of
  Pila's own would sit under it (`close_transient_panels`: the switcher, the cheatsheet, the
  overview, a window menu), and closing it shows a share or capture permission asked meanwhile
  (`show_waiting_panels`).
- **Pointer focus** (`pointer_focus.rs`; `refresh_pointer_focus` is in `session_lock.rs`): Smithay re-picks the pointer's focus only on a
  motion, so what changes under a pointer that doesn't move must re-pick it, or the app under
  it isn't told (no enter, no leave) and the next click or scroll goes to what was there before.
  A change to the `Space`'s windows (`map_window`, `move_window`, `unmap_window`,
  `raise_window`; the first two not while the window is asked for a size it hasn't drawn yet, `resizing`: at
  its new place and old size it would leave a pointer it covers again a frame later), a window's
  commit with a first buffer, a new extent or a title bar come or gone (`window_shape_committed`),
  an X11 window's surface associated (it may be mapped before) and a layer surface shown, hidden, moved or destroyed
  (`handle_layer_commit`, `remove_layer`), and a panel of Pila's come over the pointer or gone (a modal one, the
  cheatsheet, the switcher: `panel_covers`, compared every iteration by `panel_over_pointer_changed`, so no
  panel does it itself) set `Pila::pointer_focus_stale`; `after_frames` then
  runs `refresh_stale_pointer_focus` (the redraws it asks for held back: `defer_redraws`) once per iteration, which re-picks the focus
  (`refresh_pointer_focus`, a motion where the pointer is) only if what it entered isn't what's on
  top under it now, and waits while the pointer is grabbed (the grab picks the focus; checked
  again once it ends). What changes the scene without the `Space` (locking, unlocking and a lock
  surface's first content, the overview opening and closing, a menu's grab ended by its app,
  a drag starting, the window menu closed by a press elsewhere, an output unplugged) calls
  `refresh_pointer_focus` itself, at once. A confined or locked pointer its surface shrank away
  from (a game leaving fullscreen) isn't let out by a re-pick: `refresh_pointer_focus` moves it
  back into the surface first (`pull_into_constraint`), as the next motion would. `pointer.entered` in the tests' state is the focus
  clients were told, beside `pointer.focus`, what's under the pointer; the sweeps
  `windows::the_still_pointer_follows_windows_coming_going_and_rising_under_it`,
  `windows::the_still_pointer_follows_menus_drags_title_bars_and_outputs_under_it`,
  `windows::the_still_pointer_follows_pilas_panels_over_it` and
  `x11::the_still_pointer_follows_x11_windows_coming_and_going_under_it` check every path.
- **Redraws are on demand, per output** (`redraw.rs`): nothing redraws an output but a
  request for it. `queue_redraw_output` asks one output for something new to show
  (`request_redraw_as` with another `redraw::Content`, see "Bare metal"), `queue_redraw_rect` the outputs a
  global rectangle overlaps, `queue_redraw_window` those a window's frame, title bar, shadow
  margin and popups touch (`window_visual_rect`; no margin for a window that fills its output,
  `Pila::fills_output`, which has no shadow and reaches its output's edges: each of its frames
  would redraw the outputs next to it; maximized inside `gaps` it has the margin, its shadow
  reaching the next output), `queue_redraw_pointer` those of where the
  pointer was and is, and those a drag's icon reaches from there (`pointer_outputs`). `queue_redraw` asks every output, for what's global: the config,
  outputs, the lock, workspaces, a key Pila acts on, a click, a gesture's begin and end.
  `focus_changed` redraws only the window losing focus (`Pila::last_focused`) and the one
  gaining it (every output while the overview is open); starting a window or layer animation
  and its steps (`animation_outputs`) redraw only the outputs it shows on. Who asks: a commit
  asks for its surface's outputs before and after it (`redraw_committed`; `surface_outputs`
  resolves a subsurface, popup, window, layer, lock, cursor or drag-icon surface; a surface
  unknown both before and after has no role and redraws nothing, one newly placed redraws where
  it shows now, and one that became unknown falls back to every output); every change to the `Space`'s windows goes through `map_window`/`unmap_window`/
  `raise_window`/`move_window`, which redraw where the window was and is (a test reads the sources for a
  direct `space.map_element`, which moves a window and redraws nothing); input asks in
  `process_input_event` (a key or scroll a client gets is the client's to show); a destroyed
  surface or popup, a layer surface removed, a title, a lock, an output powered on ask for
  theirs. `after_frames`' housekeeping (`space.refresh`, taskbar, IPC events, animations) runs
  after any client dispatch or input (`Pila::housekeeping`) even when no output was drawn: the
  change may show nowhere (a minimized window's title). The pointer moving is the exception: it
  comes up to a thousand times a second and changes little of that, so it asks only when the
  keyboard focus or the output under the pointer changed (`Pila::motion_watch`); a window it
  moves draws a frame, which does the rest. Captures run only when an output was
  drawn or `Pila::capture_due` (a commit that shows on no output, a hidden window's that may be
  captured; a capture client asking for a frame), not with every dispatch. State changed outside a client
  dispatch or input (timers, `insert_idle` callbacks) must ask for its redraws. The headless
  check (`PILA_HEADLESS_CHECK_REDRAWS`, every integration test) panics on an output that
  changed with none asked. Clients are flushed after every event-loop iteration (`main.rs`),
  not only on redraw. calloop doesn't wake the loop for pending idle callbacks: they run after
  the next event, however late. So a redraw request pings `Pila::wake` (bare metal, the
  redraw itself is an idle `render_all`), and anything else inserting an idle callback
  outside an event source (e.g. from `after_frames`, the `event_loop.run` callback) must
  ping it too. Redraws requested from `after_frames` are held back into an
  idle callback plus the ping (`defer_redraws`): nested, the winit source has already checked for redraw
  requests by then. Smithay calls `cursor_image` with the pointer locked, so its redraw
  (where the pointer is) goes through an idle callback too; the same named or hidden cursor
  again (some clients set it on every motion) asks for none (a surface may bring a new hotspot).
- **Direct scanout** (`udev/draw.rs::frame_flags`; bare metal, `direct-scanout`, on by
  default): a frame that would be one client's buffer and nothing else (a fullscreen video or
  game, a maximized window with no title bar on an output with no bar, a wallpaper alone; the
  cursor on its own plane) goes to the screen as that buffer, on the primary plane, and nothing
  is drawn. Smithay's `DrmCompositor` decides, frame by frame: the last element left once those
  hidden behind opaque ones are dropped, opaque and covering the output (or anything, on a black
  clear color: the lock screen's surface), with nothing drawn above it; it tries the buffer on
  the kernel (an atomic test) and draws the frame if it's refused. It only takes a client's
  dmabuf that names the output's GPU, which `dmabuf_imported` sets to the primary's
  (`Backend::dmabuf_node`) unless the client named one; outputs on another GPU never do (their
  elements have no `underlying_storage` either). The frame flags allow the primary plane,
  whatever the buffer's format, and the cursor plane; not overlay planes (what they take
  differs by driver, and they'd be for a window among others, which saves little). A capture
  of such a frame draws the buffer (Smithay's `blit_frame_result`); with the capture light on
  that output, drawn above it, the frame is composited. So that the client's buffer
  is one the plane takes, a surface an output showed as it is, or tried to and was refused, is
  told that output's formats first (per-surface dmabuf feedback: `OutputSurface::scanout_feedback`,
  the primary plane's formats among those the renderer reads, as a scanout tranche, worked out
  each time its CRTC comes up, enabled or powered on: `udev::outputs::crtc_came_up`;
  `frame::send_dmabuf_feedback` after each frame, sent when it changes), and the usual ones
  again once it's drawn among other things. Such frames are counted
  apart in the frame statistics (`direct`) and an output starting or stopping them is logged
  (`direct scanout`, `pila::frames`, with the time that frame's render and commit took and
  `others_pending`, the device's other outputs with a commit on its way, and the format and modifier
  of the client's buffer and of the swapchain (`OutputSurface::client_format`, `swapchain_format`)).
  Why one isn't is logged too, each when it changes: an output enabled with or without scanout
  formats for clients (`direct scanout formats for clients`), a client's buffer Smithay tried and
  couldn't show (`direct scanout refused`, `draw::refused_scanout`: its format and modifier, and
  `ScanoutFailed` when GBM or the kernel refused it, as amdgpu does a buffer whose DCC isn't
  displayable), and a surface told the plane's formats or back to the renderer's (`dmabuf
  feedback`, `scanout`). With Mesa 26.3 (radeonsi) EGL clients (kitty, weston-simple-egl) keep
  their render-only DCC modifier after a scanout tranche, so they're drawn, not shown as they
  are.
  A direct scanout frame whose commit fails (ENOSPC, ENOMEM: Smithay marks the buffer as refused
  for the plane only on EINVAL, and would try it again) isn't left to the failure backoff
  (`recovery.rs`), which froze a game 100 ms and more: the output is drawn again at once,
  composited, and stays composited until the element that was scanned out shows another commit
  (`CrtcState::failed_scanout`, `draw::scanout_still_failed`; the client's next buffer, or the
  window gone); a composited frame that fails too waits as usual. Logged at the 1st, 2nd, 4th…
  (`direct scanout frame failed; drawing it composited at once`).
  The swapchain is opaque (`COLOR_FORMATS`: XRGB8888 first) because Smithay adds a client's buffer
  shown on the primary plane as the opaque variant of its format (ARGB8888 as XRGB8888): with an
  ARGB8888 swapchain the plane's framebuffer changed format at every switch between the two, and
  amdgpu (`should_reset_plane`) resets a plane whose framebuffer changes format, and a reset waits
  for every CRTC's flip (`amdgpu_dm_atomic_check`, `do_aquire_global_lock`): 11 to 14 ms with the
  event loop held on Renoir, leaving direct scanout with another monitor's flip pending. The
  kernel's atomic debugging showed the reset ("Disabling/Enabling DRM plane") at both switches and
  at Smithay's test of the client's buffer; the buffers themselves had the same format, modifier,
  tiling metadata, size and alpha (the log's `client` and `swapchain` are the buffers' formats, not
  the framebuffers'). With the opaque swapchain the same switch takes 0.06 ms with
  `others_pending=1` (two monitors, Renoir). Bare metal only: `scripts/check`'s fullscreen scenario
  reports the count on a TTY.
- **Tearing** (`tearing.rs`, wp-tearing-control-v1; bare metal, `tearing`, on by default): a
  surface's presentation hint is double-buffered surface state (`TearingHint`, applied on
  commit; destroying the object goes back to vsync on the next commit; a second object for a
  surface is `tearing_control_exists`). `Scene::tears` decides per output: not locked, no
  workspace slide, window menu, switcher, cheatsheet, overview, modal panel or drag icon; over the
  output no layer surface above the windows, snap preview, hot corner ripple, window or layer
  surface fading out, shared region's outline or capture light; and the window in front there is fullscreen over all
  of it, not animating, and `SceneWindow::tearing` (its main surface asks, and the config allows
  it). `udev/draw.rs::draw` passes `PresentationMode::Async` to `render_frame` then, and Smithay's `DrmCompositor` (Pila's fork:
  Smithay's pull request #1948) flips asynchronously only when nothing but the primary plane
  changed in a way the last flip shows the plane took (the pointer moving over the game is a
  normal flip), and goes back to a normal flip, until the plane changes, when the driver refuses
  one; a composited frame tears too, not only direct scanout. In `frame_finish` a torn frame
  (`with_pending_frame`'s mode) misses no refresh and isn't late, its presentation feedback has
  no `Vsync`, and it leaves `last_vblank_time`, the grid the next vblank is reckoned from, as it
  was (so a frame asked for while a torn one was in flight is due as if none had been, not a
  period after that vblank: `draw::in_flight_shown`); the frame statistics count it apart (`torn`). The headless backend can't tear: the state
  tells what the DRM backend would ask (`tears` per output).
- **Frame statistics** (`frame_stats.rs`, `RUST_LOG=pila::frames=debug`): every backend calls
  `Pila::record_frame` with a frame's CPU time and, on bare metal, what else is known of it
  (`frame_stats::Drawn`; logged per output every 5 s: frames, average and worst, missed
  refreshes; each frame over half the period on its own); winit and udev also call
  `record_shown` with the refreshes missed (and on bare metal what the vblank showed: late,
  torn, latency; `frame_stats::Shown`). Bare metal counts them from the DRM sequence of
  the vblanks that showed frames while an animation runs and the output has a frame on its
  way (`missed_refreshes`, `back_to_back`: an output resting while another animates misses
  nothing); nested
  estimates them from gaps over 1.5 periods (`NestedPacing`: a frame within half a period of the
  last takes the next refresh, and the gap after it counts from the frame before, less that one;
  a host that renders late draws the first frame after a pause at once and the next late). Screen captures are recorded apart
  (`record_capture`, a `captures` line), the blit into them subtracted from the output's
  frame. Clients' shm buffers copied at their commits ("Uploads") are recorded
  apart too (`record_upload`, an `uploads` line: how many, average and worst CPU), and so
  are captures' copies into shm finished once the GPU is done (`record_copy`, a `copies` line:
  the event loop's part, mapping the read-back and writing a portal share's buffer; a capture
  client's buffer and a screenshot are written on the copy thread, not counted). The first frame after an output is set up (`CrtcState::first_frame`: swapchain
  and modeset) is logged on its own and not counted. A redraw that found nothing new on an output
  (no frame queued: a commit with no new picture, the pointer moving with no cursor drawn) is counted
  apart, `idle` and its summed CPU `idle_cpu_ms` (`record_idle_frame`, udev and headless), and a
  frame that was a client's buffer as it is in `frames` and apart, `direct`
  (`Drawn::direct`, udev); an
  output with only those still reports. On bare metal a frame with something new asked for in
  time for a vblank (`frame_stats::IN_TIME`, 4 ms or half a period, before it; with a frame in
  flight, the vblank after the one that really showed it: one shown late doesn't make the next
  late) but shown at a later one counts its refreshes as missed,
  animation or not, and is counted `late` (`late_refreshes`, from `CrtcState::request`, the
  first such request since the last redraw (one that finds nothing drops it); not with adaptive sync, nor for the first frame
  after a modeset). Each late frame is logged with what made it late: held back, by the wait
  after a redraw with nothing new or to be drawn late (`held`), drawn late (`drawn_after_ms`) or
  shown late after being drawn in time (`shown_after_ms`: the GPU, the commit). The event loop's own
  work after each iteration (`Pila::after_frames`, captures left out), which runs as often as input
  and clients bring events, not once per frame, is a `loop` line (`record_loop`): iterations, those
  that did all of the housekeeping, and its CPU time, summed and worst; `state_json` has the totals
  (`event_loop`). The GPU's part of a frame is timed apart, every backend alike: the frame's
  sync point, if the renderer gives it a native fence (`GpuFrame::new`, the swapchain's on bare
  metal; none for direct scanout, nor on software rendering, logged once), is watched by an
  event source (`Pila::watch_gpu`), and once ready its signal time, the kernel's stamp read with
  `SYNC_IOC_FILE_INFO` (`fence_signaled_at`), less the time the frame was submitted is its GPU
  time (`gpu_frames`, `gpu_avg_ms`, `gpu_max_ms`; one over half the period is logged on its own,
  and every frame's at trace level, `GPU done`):
  its own GPU work and whatever the GPU had queued before it. A fence older than the frame, or
  the one measured last (Smithay hands back the last frame's when the primary plane had nothing
  to draw), is an earlier frame's and measures nothing (`gpu_time`). Headless waits for the GPU
  anyway (its CPU time includes it), nested never does, and bare metal only where KMS can't take
  the render's fence (`udev/draw.rs::wait_for_render`, in its CPU time too). On bare metal the
  report also has the frames held to render late (`held`), how far before their vblank (`margin_*`,
  `render_late::Hold`) and how long before it they were ready (`spare_*`: from `RenderTiming`'s
  `queued` for a client's buffer, else its `gpu_done` through `Backend::gpu_done`; zero for one
  ready after it), and the frames' latency, from the first
  redraw asked for with something new (`CrtcState::request`) to the vblank that showed it
  (`latency_frames`, `latency_avg_ms`, `latency_max_ms`), and the part of the frames' CPU time
  their KMS commit took (`queue_avg_ms`, `queue_max_ms`: `queue_frame`, timed in `udev/draw.rs`
  after any wait for the render, `Drawn::queue`). Each connector scan on bare metal
  (`udev::scan_connectors`, run on the event loop after udev change events of a GPU, where the
  kernel probes every connector, an EDID read over DDC for each monitor) is logged with its time,
  `connector scan`: `probe_ms`, the kernel's probe, and `total_ms`, with the outputs set up or
  dropped. The change events read in one loop iteration, those that came during the last scan
  included, make one scan, from an idle callback (`udev::PendingScans`, `scan_pending`); more
  than one is logged first, `udev change events, one connector scan` (`events`). `scripts/check`
  judges these lines and reports the idle redraws per output, the GPU time and latency per output
  and the loop's work.
- **Profiling and the damage overlay** (`debug_damage.rs`, `profile-with-tracy`): the Cargo
  feature `profile-with-tracy` turns `#[profiling::function]` scopes (scene, elements, each
  backend's draw, `after_frames`, captures), Smithay's own and its GPU spans into Tracy zones,
  `main` starting the client and `post_render` marking a frame per output drawn; without it they
  compile to nothing. `PILA_DEBUG_DAMAGE=1` puts in front of each frame's elements, on every
  backend, red tints over the damage those elements bring (`debug_damage::add`), measured by a
  tracker of its own per output on the elements without the tints; it asks for no redraw, so a
  tint stays until that output's next frame. Captures and the headless redraw check never see it.
- **Pointer grabs** (`grabs/move_grab.rs`, `grabs/resize_grab.rs`, `grabs/button_grab.rs`): Mod+drag installs the
  move/resize grab *before* the press is
  forwarded, so the client never sees that click. Move/resize grabs show their own cursor
  via `Pila::set_cursor`, which must be called *after* `set_grab` (`Focus::Clear` resets the
  cursor), and reset it in `PointerGrab::unset`. A press of the button that started a move or
  resize, once the pointer has moved (`moved`), ends it: its release was lost (nested, released
  over the host's own title bar); both ask `grabs::start_button_done`. The `PointerGrab`
  methods these three grabs only pass on to the pointer (relative motion, axis, frame, gestures)
  and `start_data` come from the macro `grabs::pass_on_to_pointer`, written once. A resize
  keeps one configure in flight for an xdg window: a motion while the app hasn't acked the last one only sets the pending size, and
  its ack sends it (`XdgShellHandler::ack_configure` → `Pila::resize_acked`); the configure that
  ends the resize goes regardless, but not to a toplevel its app unmapped meanwhile (it must commit
  again first, as a new window, and an app answering would map itself again). An X11 window that takes `_NET_WM_SYNC_REQUEST` gets the same
  (`xwayland::configure_shown_synced`, Smithay's `configure_with_sync`: the newer size buffered,
  X's commits held until the app has drawn), and moves only once it has drawn
  (`sync_request_acked` or its timeout → `x11_resize_drawn`, from X's last configure): moving it
  before would tell X its place, a plain configure, which drops the sync. One without it is
  configured and moved at each motion. Client-requested move/resize goes through
  `check_grab` (`handlers/xdg_shell.rs`), which requires a live implicit grab on that
  client's surface, and not a drag's (`Pila::dnd_serial`: GTK asks to move with the press its
  drag started from, GTK issue 7113). A move an xdg client asks for keeps its pointer focus until
  the pointer moves (`MoveStart::Client`, `MoveSurfaceGrab::keeps_pointer`): an app asking on the
  press (Qt's title bars) still gets the release of a click, and its double click works. No move
  or resize starts while one runs
  (`moving_or_resizing`): an app asking twice for the same one (Steam) would end the first, and
  the client would be told it's not resizing any more. A left press on a title bar's drag area starts a move, but the second of a
  double click (`input::TitleBarPress`: the same window's bar, within GTK's 400 ms and 5 px;
  any other press in between breaks it, `InputState::title_bar_press` being taken at every press)
  maximizes or restores instead. A middle press on a title bar lowers the window with its family
  (`Pila::lower_family`, ending in `keep_on_top`), focusing nothing first; if it had the focus,
  the regular window now on top takes it, skipping always-on-top ones unless only those are left
  (a picture-in-picture video shouldn't get the next key), and those that take no input. A move by the title bar keeps the window's top (its title bar's, if Pila draws
  one) inside the usable area of the output the pointer is on (`output_area`), so a top bar's
  exclusive zone never hides the bar the window is grabbed by; past it the pointer goes on alone,
  and onto another output the window follows. A Mod + drag isn't held back
  (`MoveSurfaceGrab::by_title_bar`): what holds the window stays under the pointer, on the
  screen, and the next one takes it from there. Escape during a move or resize (the keyboard filter, while
  `pointer_grab_window` is one: an app's drag leaves Escape to the app) sets
  `InputState::cancel_drag` and sends a motion where the pointer is
  (`Pila::cancel_drag`: a grab only hears the pointer); the grab then puts the window back
  (`MoveSurfaceGrab::origin`: its place, filled or snapped again with what it goes back to,
  on the output it filled, `MoveOrigin::output`, unless that's gone, and the side it had before
  fullscreen, `snap_under_fullscreen`; a
  resize asks for its first size, and snaps a window again that was, `Pila::snap_again`) and ignores the rest of the drag until the release, which ends
  it as usual. A window filled or snapped meanwhile (a binding, a taskbar, its app; `snap::is_placed`)
  is moved from then on as one that was from the start (`MoveSurfaceGrab::restore_on_drag`), and
  a resize leaves it alone: nothing more of the drag, nor its end, sizes or places it
  (`resize_grab::Drag`), nor of one unsnapped (`resize_grab::placed_otherwise`, told by
  `place_rect`). Dropped at an edge, a window filled or snapped meanwhile isn't snapped again. A left press on a title bar button (minimize, maximize, close) holds it
  with `TitleButtonGrab` (`grabs/button_grab.rs`, `InputState::held_title_button`): the
  button acts on the release only if the pointer is still on it (`Pila::title_button_at`),
  from an idle callback (minimizing moves the pointer's focus, which the grab holds), and
  meanwhile it's drawn sunk (`SceneTitleBar::pressed`: `decoration::sunken`, the close
  button's red darker, another's a well darker than the bar; the icon a pixel lower) only while the pointer is on it, and no other
  button lights up (`Pila::scene_windows`). Popup grabs (menus, `XdgShellHandler::grab`) use Smithay's
  `PopupKeyboardGrab` and, for the pointer, `MenuPointerGrab` (`grabs/menu_grab.rs`): Smithay's
  `PopupPointerGrab` but over an input method's candidate window, which gets the pointer and
  its clicks without dismissing the menu (a text field in a popover types through it); they are the only keyboard grabs Pila takes, but
  not the only ones there are: an input method's holds the keyboard while it's active (see
  "Input methods"), so a menu's is told apart by its type (`Pila::keyboard_popup_grab`,
  `Pila::pointer_popup_grab`), and Pila only ends a menu's. A menu opened while an input
  method holds the keyboard takes the pointer only (a device has one grab, and Smithay can't
  give the input method's back): the keyboard stays on the window, and the input method
  passes on the keys it doesn't use. That menu is marked pointer-only
  (`MenuGrab::pointer_only`, with its grab in `InputState::menu_grab`), as it may be another surface's than
  the keyboard's (a panel's). Another app asking for a menu grab while a menu's holds
  the input has its menu dismissed (it can't answer a fresh press: the open menu has every
  input; Smithay's topmost-popup error is for an app's own menus). Smithay checks no grab's serial, so Pila
  does: a grab must answer the user's input to that app (`Pila::serial_from_users_input`, shared
  with xdg-activation's tokens): a serial since the app got the keyboard from another
  (`InputState::keyboard_client`, kept by `Pila::keyboard_entered` as every focus enters: the
  keyboard going from the app's menu back to its window is no news, so the click that picked an
  item still opens a popover once the menu closed, as Nautilus's Rename), or a press on it newer
  than the keyboard's last move (a panel's menu), `InputState::keyboard_moved`. A menu's end giving
  the keyboard back isn't such a move (`end_finished_popup_grab` puts the serial back): the click on
  an item of a panel's menu still opens a popover, until the user clicks elsewhere or changes
  window. Else any app with a window shown could take the keyboard, and the
  clipboard's offers with it, whenever it liked. Behind a modal panel, the overview or an
  exclusive layer (a launcher) no menu takes a grab. A popup grab ignores focus changes, so `focus_window` dismisses it first
  (`dismiss_popup_grab`, which closes a pointer-only menu through its grab and leaves the
  focused surface's popups alone, and never closes the input method's candidate window), and
  `focused_window` resolves a focused popup to its window. A menu asking for a grab on a
  window that shows nowhere (minimized, on another workspace) is dismissed instead: nothing
  could end that grab by a click outside it. Dismissing ends the menu's grab
  whole (`InputState::menu_grab`, the last grab taken, ungrabbed), pointer's included: it
  would otherwise last until the app destroyed its menus, and one slow to (or that never
  does) kept the pointer grabbed with no menu left.
  Smithay ends a popup grab only at the next input event and spends it (a motion that ends
  the pointer grab moves nothing), so after a popup or a toplevel is destroyed
  `end_finished_popup_grab` (idle, after the request: the app may destroy the window and keep
  its menu's objects) ends a finished grab at once: the manager's cleanup, a motion
  where the pointer is (passed on if a menu is still open), then a fresh pointer focus. Once
  the pointer's grab is over, there or by a click outside the menu (`pointer_button` calls it
  then, when the button ended a menu's pointer grab), it ends the keyboard's grab too, and
  gives the keyboard to the most recent window if it's on nothing, on a layer surface that
  takes none, or a menu of one (a dock's), or on a menu that's gone; still on a menu of a
  window (its keyboard grab was gone first: an input method took the keyboard and let it go),
  to that window. A press that ended a menu's grab is delivered to what's under it (Smithay's
  grab passes it on), but the click-to-focus step before it was skipped (the pointer was
  grabbed), so `pointer_button` then focuses and raises the window under the pointer, if one
  is: the keys go where you clicked, not to the menu's window.
- **Window lifecycle** (`handlers/xdg_shell.rs`, `placement.rs`): `new_toplevel` pushes the window onto `Pila::windows.unmapped` (not the
  space). A client unmapping it (a null-buffer commit, `unmap_if_buffer_removed`) takes it
  out of the space, taskbars (`remove_foreign_toplevel`, which also stops its capture
  sessions), Mod+Tab and focus, and puts a new `Window` for the toplevel in `unmapped`:
  it maps again like a new window. Smithay resets the toplevel's state in that very commit
  (xdg-shell discards title, app id and decoration mode on unmap), so the unmapping commit
  never answers as an initial commit: the client's next one does, and the decoration mode
  it had (`ChosenDecoration`) goes out again with that configure, since a decoration object
  outlives the unmap and its client doesn't ask again. A destroyed decoration object
  (`XdgDecorationHandler::decoration_destroyed`, called by Smithay on the commit that applies
  it, the mode already dropped) forgets it: the client draws its own from then on. One asked for
  through KDE's protocol before the surface was a toplevel waits there too (see "Decorations").
  `handle_xdg_commit` sends the initial configure, then on the first commit with a
  buffer moves it into `space` via `place_new_window` (`placement.rs`; centered on the pointer's output;
  a window with a transient parent placed (a dialog) centered over the parent's frame on the
  parent's output, kept in its usable area (`centered_over`), unless a rule's output or its
  session places it; or
  where its session restores it, see "Session management"; fullscreen asked for before it
  maps on an output the app named (`FullscreenOn`, set by `fullscreen_request` then): on that
  output, unless a rule's says otherwise; cascaded by `CASCADE_STEP` if the spot is taken). Moving a window goes through `place_window`, which places it in the
  `Space` if it's there, else where it comes back to when shown again (minimized, on another
  workspace). Lookups that must find unmapped windows
  use `window_for_surface`, which searches both.
- **Client rendering** (`handlers/compositor.rs`, `wait_for_client_rendering`): a
  pre-commit hook on every surface blocks a commit whose new dmabuf the client's GPU is
  still writing (`Dmabuf::generate_blocker`, polling its implicit fence). The commit applies
  when the fence signals (`blocker_cleared`, whose commits ask for their redraws), so a slow client delays
  its own frame and never Pila's. Commits of one surface still apply in order. With
  linux-drm-syncobj (explicit sync; offered where the backend has a DRM device whose kernel
  has `syncobj_eventfd`: bare metal and headless with a GPU, not nested) a commit's acquire
  point takes the place of the fence, and Smithay signals the release point when the buffer
  is dropped. Pila keeps no buffer of its own: animation snapshots are textures.
- **Uploads** (`upload.rs`, `Pila::upload_committed`, called on commit before `redraw_committed`):
  Shared-memory (`shm`) buffers reach the GPU via CPU copies (`glTexImage2D` / `glTexSubImage2D`).
  Doing these copies inside a frame (`import_surface`) blew the frame budget on AMD Renoir
  (`swaybg`'s first buffer took 11–19 ms, fullscreen `foot` scrolling at 2560x1440 took ~3 ms vs.
  `kitty`'s 1 ms dmabuf) and ate into `udev/render_late.rs`'s safety margin.

  - *Early commit-time upload:* `upload_committed` imports shm buffers at commit time via
    `import_surface_tree` on the primary `GlesRenderer` lent by `Backend::renderer` (so Smithay's
    per-renderer texture cache reuses them during the frame). Uploads run only when a surface has an
    unimported shm buffer (`needs_upload`), is visible on an output (`surface_outputs`; only lock
    surfaces while locked; sync subsurfaces wait for their parent), and at most once between frames
    (`UploadedAfter` tracked via `Pila::frames_drawn` from `post_render`; faster committers fall
    back to `damage_since` at frame time). Dmabufs require no copy.
  - *GPU's part sent at once:* the upload ends in a `glFlush`. Drivers queue the copy into the
    texture, and a fence alone doesn't submit it (Mesa's are deferred), so it would start only with
    the frame's own work: some 8 ms later on an Intel UHD 730 at 4K, where a fullscreen `foot`'s
    33 MB (17 to 18 ms of GPU) then missed one refresh in three.
  - *Preallocated pixel unpack buffers:* In Pila's Smithay fork (`shm_upload`), copies ≥ 256 KiB
    alternate across two preallocated GLES 3 pixel unpack buffers, each fenced by its previous
    upload (waiting at most 4 ms before falling back to unfenced 64 KiB strips so a stalled GPU
    never hangs the loop). Pre-touching pages drops a 2560x1440 Renoir upload from 6.5–22 ms down to
    ~2.4–3.5 ms. `Pila::reserve_uploads` (`room for uploads` on `pila::frames`, `made`) sizes both
    buffers ahead of time to the largest output at 4 B/px—at the rounded-up integer scale on
    fractional-scale outputs (e.g. 2.56x pixels at 1.25, 75 MB vs. 29 MB for 2560x1440) so shm apps
    without `fractional-scale-v1` (GTK 3, Qt 5) don't trigger ~11–13 ms mid-resize reallocations.
    That room is kept whether such a client runs or not (12 ms to make against 5), the price of none
    paying for it later: a copy that has to grow its buffer makes it anew, pages touched, on the
    event loop, about twice a copy's time (11 to 13 ms against 5 to 6 for a 4096x2304 buffer,
    headless on a Renoir APU on mains); with the room at the output's own pixels, as 0.9.10 made it,
    each step of such a client's window made larger did (5 to 13 ms a commit against 3 to 6, the
    larger ones past the 8 ms `scripts/check` gives a copy).
  - *Growth and bounds:* Larger uploads (multi-monitor windows, 8 B/px formats) double buffer size
    (so uploads that get larger one after the other grow each buffer a few times at most, not each
    time) up to a cap of all outputs combined at 8 B/px; anything larger uploads in strips so a malicious
    client cannot pin giant buffers. Damage whose rectangles overlap (foot's) can add up to more than its
    buffer: the whole buffer is copied then, once, within the room made for it. `reserve_uploads` runs on connector scans (`scan_connectors`),
    output layout/mode/scale changes (`Pila::fit_to_outputs`), and nested resize settle
    (`RESIZE_SETTLE` in `winit.rs`), doing nothing when existing buffers already fit within
    `[room, limit]` (exposed in `state_json` as `upload_room` and `upload_buffers_made`). When no
    outputs remain, buffers are retained. `record_upload` logs `uploads` lines on `pila::frames`
    (and any copy over 8 ms on its own as `slow upload`; `scripts/check` fails on an `uploads` line
    whose `cpu_max_ms` is over 8), and `state_json`
    tracks `early_uploads`. Headless frames synchronize on the GPU, so the GPU side of the copy
    still shows up in the first frame drawing those textures.
- **Surface limits** (`surface_limits.rs`): no size or place a client gives a surface goes past
  `MAX_EXTENT` (32768 logical px; buffers in pixels), so no sum of a position and a size
  overflows, in Pila's layout and drawing or in Smithay's (bounding boxes, popup placement).
  The first pre-commit hook on every surface (`check_commit`) walks its whole tree from the
  root, since a parent's commit applies its synchronized subsurfaces' positions: each
  subsurface's place relative to the root (and how far it may be on the way, each level
  counting the farther of its applied and pending place: a commit may apply a child's place
  and not its parent's), buffer sizes and offsets, viewport destinations,
  xdg window geometry, layer-shell sizes, margins and exclusive zones. What's past the limit
  is a `wl_surface` protocol error (`invalid_size`, logged; none for Xwayland, which is every X11
  app's one client: that window isn't drawn and the others go on), and is cleared or reset in the
  pending state, so the commit that still applies before the client is gone is within it;
  xdg min/max sizes are clamped silently (a large maximum can mean "none"). Popup
  positioners apply at `new_popup`/`reposition_request`, not at a commit, and are checked
  there (`check_positioner`). Input and opaque regions aren't errors (`INT32_MAX` is a common
  "everything"). Smithay builds a layer surface's `Size` from the u32 it gets, and past
  `i32::MAX` its debug assertion panics before Pila sees it (debug builds only; release
  builds reach the check). A new request carrying a client's size or position gets a check
  here. Outside surfaces: a screencopy region past the limit fails its frame (`position_ok`,
  `size_ok`); a text cursor (text-input-v3, which allows any rectangle) is clamped into the
  limits before it places a candidate window (`clamp_rect`, from
  `Pila::place_input_method_popup`);
  points that only get added to others (a cursor's hotspot, where an app asks for
  its window menu, a drag icon's accumulated offset) go through Smithay's `Point` arithmetic,
  which saturates, and are tested far off (`tests/surface_limits.rs`). Surface trees are
  limited too, when a subsurface is made (`check_new_subsurface`, from
  `CompositorHandler::new_subsurface`): `MAX_SUBSURFACE_DEPTH` levels and `MAX_SUBSURFACES` in a
  tree, past which the client gets the same protocol error. Applying a commit down a chain of
  synchronized subsurfaces takes Smithay time that grows with its depth's cube, and each commit
  of a tree takes Pila's commit handling time that grows with its count's square: a thousand
  levels froze the desktop for seconds.
- **Content update pacing** (`commit_pacing.rs`, wp-fifo): Smithay blocks a commit waiting
  on a barrier; Pila signals barriers. A commit that sets one registers its surface
  (`commit_paced`), `post_render` signals those shown on the output just drawn, and
  `after_frames` applies what that unblocked (its commits' redraws deferred, `defer_redraws`). So a client gets at most
  one content update per refresh. A barrier a frame didn't signal in a second is signaled by a
  timer (`signal_old_barriers`) wherever the surface is, so hidden clients and clients on an
  output turned off carry on, once a second. No damage means no flip: a commit that changes
  nothing frees its barrier at the next redraw, which finds nothing to show; after one such
  redraw the next waits (bare metal: until half a period before the vblank, `draw::idle_wait`),
  so a looping client still gets about one update per refresh.
  wp-commit-timing: `hold_commit_until_timestamp` (pre-commit hook; Smithay's unmanaged mode)
  blocks a commit with a timestamp and arms one timer for the earliest deadline, half a period
  before it (a whole period ahead, the frame would be for an earlier refresh), which asks the
  surface's outputs for a redraw (`Content::Maybe`). Before building that frame
  `signal_commit_timers` applies what will be due when it shows (`Backend::next_frame_time`:
  the next vblank from the kernel's timestamps, headless from its last redraw the same way,
  nested a period from now).
  At the deadline itself anything left applies whether a frame came or not.
- **Stacking order** (`redraw.rs`, `stacking.rs`) is the `Space` element order (back to front); raising =
  `Pila::raise_window` (`redraw.rs`: `raise_element` plus its redraw), ending in `keep_on_top`.
  X's own stacking of the X11 windows follows it: `raise_window` and `map_window` (which raises
  too) raise an X11 window in X as well (`x11_window_raised`), else X would find another window
  under the pointer than the one shown there (drag and drop between X11 apps, its pointer
  queries). A window taken off screen (minimized, parked) stays mapped in X: it goes below
  every X11 window shown (`x11_window_hidden`), else X would hand it the pointer's events over
  those it covered there, and `raise_window` leaves it there (a family raised can hold a
  dialog minimized alone); back on screen, `x11_window_shown` undoes it. Tests compare X's order (`QueryTree` of the root) with Pila's.
  `focus_window` both raises (with its family, see "Transient windows") and sets keyboard
  focus, then flushes pending configures.
- **Transient windows** (`transients.rs`): a window set on another (`xdg_toplevel.set_parent`,
  xdg-foreign, X11's `WM_TRANSIENT_FOR`) forms a family with it. `focus_window` raises the
  whole family (`raise_family`), each window before its children, so a child is always above
  its parent, even with the parent focused. `map_window` raises the window it moves
  (Smithay's `map_element` does, whatever its `activate`), so whatever moves a mapped window
  calls `keep_transients_above` after it. Minimizing hides
  the descendants too, marked to come back with the parent (`show_window`); one minimized
  alone stays minimized. `move_focused_to_workspace` parks the family, a child opens on its
  parent's workspace unless a rule says otherwise. A window the pointer carries to another
  workspace brings its transient family, as `move_window_to_workspace` does (*Workspaces*). X11 can make cycles, so walks don't assume a tree.
  An X11 window set on one that isn't managed (its group's never-mapped leader, as Qt and Java
  do for dialogs without a parent, or the root) is a group transient: a child of the windows of
  its `WM_HINTS` `window_group` that aren't transient themselves (`transient_parent` takes the
  first). A modal child on screen (xdg-dialog, or X11's `_NET_WM_STATE_MODAL`: read from X by
  `X11Surface::is_modal`, set before mapping or through `x11_modal_request`, which tells X)
  takes the focus whenever its parent would get it: `focus_window` starts with `focus_redirect`,
  and a child turning modal while its parent has the focus takes it (`modal_changed`), so clicks, Mod+Tab,
  activation and taskbars all agree. The pointer still reaches the parent: the client blocks
  its own widgets.
- **Window switching** (`switcher.rs`): `focus_window` moves the window to the front of
  `Pila::windows.focus_history` (most recent first) unless a Mod+Tab is in progress (`Pila::windows.switch`,
  a snapshot of that order, `switch_order`: a modal dialog is its `modal_root`'s entry, in the
  place of whichever of the two had the focus last). `cycle-focus`/`cycle-focus-back` step through the snapshot;
  the switch ends (`end_switch`, which records the choice, and focuses it only if it's still on
  the space: one that minimized itself meanwhile isn't) when Ctrl/Alt/Super are all
  released (checked after every key in `on_keyboard`), on a click, when a switching swipe
  lifts, on a workspace switch or move, on any activation (`activate_window`: xdg-activation, a taskbar,
  IPC, the overview, an X11 request), when the session locks, the overview opens or a modal panel
  does (`close_transient_panels`), after a `pila msg` action that left one open (`ipc_action`: no
  modifier to release), and in `release_all_keys`. The windows only passed over leave no trace: `focus_changed` keeps their
  urgency while switching (`end_switch` clears the pick's), and `end_switch` puts the stacking
  order the switch started from back (`Switch::stacking`) with the pick on top; a minimized
  window shown while picked is minimized again in its place among the minimized
  (`show_pick`, `minimize_again`; when the pick closes too), so `restore` still brings back the
  one minimized last, and the desktop is still shown if it was (`ShownPick::desktop`): `show-desktop`
  still brings its windows back. Escape cancels
  (`cancel_switch`: that order, and the focus back on `Switch::before`); the arrows step, as Tab
  and Shift+Tab. Unmapped windows are dropped with `forget_window`; the last one going ends the
  switch (`forget_in_switch`). Whenever the focus has
  to go somewhere else (the focused window closed, unmapped, minimized or left the workspace, a
  launcher that held the keyboard went away, the session unlocked) it goes through
  `focus_recent_window`: the most recent window on screen in that history, the top one only if
  none is. Never the top one first: an always-on-top window always is. A focused dialog that
  closes or unmaps (Wayland or X11) gives it to its window instead, if that one is on screen,
  though another was focused since (`focus_after_closing`, with `closing_parent` looked up
  before it went: its `transient_parent`, else the one `remember_parent` kept when it last got
  the focus, for a portal's dialog whose xdg-foreign link the portal ends before closing it). Every change to a switch
  (`cycle_focus`, `end_switch`, `cancel_switch`, `forget_in_switch`) calls `Pila::switch_changed`, and the IPC's
  `switch` subscribers get it at the end of that loop iteration (`send_switch_events`, called
  every iteration: a switch can end where it started, with nothing to draw): its windows' ids,
  the pick's and the output the pointer was on when it started (`Switch::output`), for a
  program that shows it; Pila shows it itself too ("Switcher").
- **Minimize** (`minimize.rs`): a minimized window is unmapped from the `Space` and kept
  in `Pila::windows.minimized` with its location (X11 ones get `_NET_WM_STATE_HIDDEN`, and go
  below the shown ones in X: "Stacking order").
  `window_for_surface`/`window_for_x11` search it too, and destroyed windows are removed
  (`forget_off_space`). The switch order includes minimized windows: a minimized pick is shown
  (`show_window`) while selected, hidden again (`hide_window_but`: not what was on the
  screen before it, a dialog it opened since it was minimized) when the switch moves on, and stays
  when the switch ends. Taskbars, xdg-activation, `pila msg focus` and an X11 app's NormalState
  request (all `activate_window`: on the window's workspace, nothing while locked), the
  `restore` action with no snap or maximize to undo, but on a fullscreen window
  (`Pila::restore_last_minimized`: the last minimized on the active workspace, through
  `activate_window` too; none onto an output a fullscreen window covers, `fullscreen_on_top`,
  whatever has the focus) and show desktop bring them
  back too. A window that asks to be minimized before it maps is marked (`minimize::minimize_at_map`)
  and maps minimized, without the focus, as an X11 one in IconicState does (`placement.rs`); one
  opening on another workspace (a rule's, its parent's, its launch's) is minimized with that
  workspace as its own, where restoring it brings it.
  A window's children go with it (`hide_window`, marked `went_with_parent`) and come back with
  it; showing such a child shows the parent it went with (`minimized_root`; the switch shows and
  hides that one). Minimizing a modal dialog minimizes the window it blocks, up through modal
  dialogs of modal dialogs (`transients::modal_root`): that window left on screen would take the
  focus and the app would ignore its keys. One whose window is minimized already goes on its own
  (`modal_root_where`), marked `went_with_parent`.
- **Workspaces** (`workspaces.rs`, `config.workspaces` of them, spanning all outputs): the
  `Space` holds only the active workspace's windows, those on all workspaces (`stacking.rs`) and
  X11 override-redirect ones;
  the others' are parked in `Workspaces::parked` (back to front, workspace and location in
  user data, X11 ones marked hidden: `_NET_WM_STATE_HIDDEN`). Minimized windows remember their workspace too, so
  "off the `Space`" means `off_space_windows()` (parked + minimized): lookups by surface,
  X11 surface or identifier and taskbar listeners chain it, and destroyed windows are
  dropped from both (`forget_off_space`); both keep location and workspace in the same
  user-data record (`workspaces::leave_space`/`space_location`). Invariant: a window in the `Space` is on the
  active workspace. `switch_workspace` (refused while locked) ends Mod+Tab and popup grabs,
  swaps the windows (the window the pointer holds, `grabbed_window`: Pila's move or resize, or a window an app's
  drag carries, comes along with its transient family, unless it left the screen meanwhile
  (`grabs::window_left`); other pointer grabs, a plain DnD or a held click, are left alone), focuses the most recent one of its own there
  (`focus_arriving_window`; without one, what `focus_recent_window` finds, such as one on all
  workspaces; never one that takes no input: else none) and refreshes pointer focus. The workspace it leaves becomes
  `Workspaces::previous`, which `workspace back` (`WorkspaceTarget::Back`, `workspaces::resolve`)
  goes to, so twice comes back. `move-to-workspace <n> follow` moves the window
  (`move_window_to_workspace`, which focuses the most recent window left) and then switches
  there, where the window, the most recent, takes the focus again. Mod+Tab only lists the active workspace; activating a window elsewhere
  (taskbar, xdg-activation) switches first (`reveal_workspace_of`). ext-workspace
  (`ext_workspace.rs`, on the `wayland-protocols` bindings): one group with every
  output, workspaces "1".."N", only `activate`, applied on `commit`; diffed by
  `refresh_workspaces` (after a switch, a count change, a window's urgency (`set_urgent`;
  `Urgent` is a workspace state), from `refresh_output_heads` and
  on a client's `wl_output` bind via `OutputHandler::output_bound`). Fewer workspaces after a
  reload (`apply_workspace_count`): the windows of those gone move to the last one left; if
  the active one went, that one is shown first, so the windows on screen are parked and come
  along with the rest, with no slide (`show_workspace`'s `slide`: they're back on screen at
  once), and the window that had the focus keeps it, over the one the last workspace had most
  recent.
- **Layer shell** (`layers.rs`, `handlers/layer_shell.rs`): layer surfaces live in each
  output's `LayerMap`, not the `Space`. Front to back: Overlay, Top, windows, Bottom,
  Background; a fullscreen window on top of an output's windows also covers that output's Top
  (`top_layer_covered`, `upper_layers`, `lower_layers`), unless a
  mapped Top surface takes the keyboard exclusively (`takes_keyboard`). All pointer
  hit testing goes through `Pila::under` (layers and windows in that order; `window_under`
  is windows only), and `Pila::scene` renders the same order (both in `scene.rs`, see "Scene
  and hit testing"). Placement, maximize and
  toplevel bounds use `usable_geometry_at` (the output minus exclusive zones; the bounds less
  Pila's title bar once its decoration is server-side, `UsableBounds` in `set_decoration_mode`,
  so a window that fills them keeps its bottom edge on the screen); fullscreen
  uses the whole output. When the zone or output size changes, `refit_to_usable_area` (`fill.rs`) re-applies
  fill states and snapped windows' halves and quarters (`refit_snapped`), without raising them
  (`Pila::move_window`: Smithay's `map_element` always raises, `relocate_element` doesn't);
  hidden ones (minimized, another workspace) are fit as they come back. A mapped Top/Overlay surface with exclusive keyboard interactivity
  (`exclusive_layer`) keeps keyboard focus: `focus_window` then only raises. A Top/Overlay
  surface with on-demand interactivity gets the keyboard when it maps
  (`takes_keyboard_on_map`, `MapChange::Mapped`), as on COSMIC, but a Top one leaves it to an
  Overlay surface that has it (`focused_layer`); else on a click. A focused layer surface
  that commits without a buffer, or with no keyboard interactivity (a bar that took it on
  demand while its menu was open: the menu's close hands the keyboard back to the bar before
  the bar drops it), gives the keyboard to the most recent window (`handle_layer_commit`);
  a menu of it still grabbing keeps it until it closes. Popups may
  have a layer-surface root (`unconstrain_popup`, popup `grab`); a window's are kept on the output
  their anchor point is on (a window may be across two; one past its anchor rectangle's right or
  bottom edge counts as on its last pixel, or a menu at an output's edge would be the next one's), else the one it's mostly on, clear of
  exclusive zones unless the window is fullscreen (a layer surface's use the whole output). Smithay resets a layer
  surface's or popup's role in the commit that unmaps it (null buffer); that commit is never
  answered as an initial commit (`state::commit_map_change` says `MapChange::Unmapped`): a
  layer surface's next commit
  is its new initial one, and a popup can't map again (its parent is gone). A destroyed
  popup's surface starts unmapped (`state::forget_mapped`, in `popup_destroyed`): GTK 4
  opens its next popover on the same surface, and the null commit after the destroy is no
  popup's commit any more, so without it that popover's initial commit read as a hiding one
  and got no configure, while its grab held the app's input.
- **Panels** (`panel.rs`): what Pila's own panels share, so that they look alike (the switcher,
  the cheatsheet and welcome, the share picker, the window menu; the overview takes its dim and
  accent from it). `panel::frame` draws a panel's background (`bar-inactive`, opaque) and its
  `BORDER` of `hover`, with the windows' corners (`panel::rounding`: `corner-radius`,
  `rounded-corners`; `render::solid_element`, the border's radius a pixel bigger to follow the
  curve; square where the shaders didn't compile), its buffers kept in `FrameBuffers`. What's
  selected sits on the accent (`panel::accent`, `snap-preview` made opaque), its text in
  `panel::on_accent`: `hover-icon`, or the panel's `bar-inactive` on a light accent, whichever
  contrasts more (`panel::contrast`, WCAG's ratio). With the default colors the panels' texts
  reach 4.5:1 and the accent 3:1 against the panel (`panels_read_with_the_default_colors`). The cheatsheet and welcome, the share picker and the dialogs below dim every output
  with `DIM` (`panel::dim`), so it redraws them all when it shows or goes. The dialogs that ask
  one question (the quit dialog, the capture prompt, the apps' shortcuts) are drawn alike by
  `panel::modal_elements` from their `ModalBuffers`, centered (`panel::centered`) with their two
  buttons in the bottom right corner (`panel::footer_buttons`, `panel::buttons`,
  `panel::button_labels`, as the share picker's); the color picker and the region guide are
  banners at the top of their output (`panel::banner_rect`, `panel::banner`). One type scale
  (`TITLE`, `WELCOME_TITLE`, `BODY`, `NOTE`, `SECTION`, `KEY`); a panel with a title
  has `PADDING` around its content, its title in the same place (`panel::title`) and a footer at
  its bottom (`panel::footer`: a note at the right; the cheatsheet has none), `FOOTER` under its content, and its
  dimmed lines under the title are `panel::note`s. No panel shows
  key hints: their keys are in the manual. Sizes are designed for English
  and grow for a longer language: `Pila::measure_panel_texts` measures every
  translation in the type scale's fonts on a thread (`text::measure`, the fonts
  locked one text at a time) when the fonts come and when the language changes,
  into a table `text::width` reads (empty in English: nothing measured, nothing
  grows); a text a layout asks for that isn't there (an app's or program's name
  in a title) is asked for by `text::width` and measured from the next
  `Pila::draw_panel_text` (`measure_missing_texts`; if its thread can't start,
  `text::give_back` lets the next draw ask again); each result redraws and
  draws the panels' text again. Layouts stay pure functions of what they're
  given: the dialogs and the share picker take a `grow` that `panel::fit`
  finds from their items (`panel::overflow`: the widest line across the panel,
  starting in its left half and ending at its padding, so not a button's
  label), within their output; the window menu's width is its widest label's
  (`window_menu::width`), a banner's its line's (`panel::banner_width`; the
  region guide's its first line's, as the one with the size changes while
  dragging), and the cheatsheet widens each column for its keys
  (`panel::caps_width`) and what they do (`shortcuts_view::Extra`). Buttons
  and tabs keep their size. The switcher and
  the window menu have no title, and tighter room of their own. Texts and keycaps are `Item`s
  drawn by `draw_text` on a thread into one image the size of the panel (`TextKey` says what it
  shows, the keycaps in `key_caps`), shown as one texture by `ContentImage`. Every such panel
  asks for it through `Pila::draw_panel_text` (skipped when drawn or on its way; the panel keeps
  what's pending and takes the image; going back to what's drawn forgets what's pending,
  `panel::to_draw`), except the region guide, which draws one at a time; the
  switcher, the window menu and the overview draw their labels one by one instead
  (`panel::label`, cached per key). A
  draw that finds no fonts yet (`NoText::NoFonts`) is asked again when they come
  (`Pila::draw_panels_text`, from the fonts' ping in `main.rs`, and on a config reload), or at
  once if they came while it was on its way; one that fails with them (`NoText::Failed`) stays
  pending, not asked again until what it says changes.
- **Switcher** (`switcher_view.rs`): Pila's own window switcher, drawn by Pila, that only shows
  the switch `switcher.rs` does (see "Window switching"). `Pila::switch_changed` (and
  `cycle_focus` once the switch is in place) call `switcher_view_changed`: a new switch arms a
  `DELAY` timer (150 ms: a quick tap, there and back, shows nothing), past which it's shown; a
  step or a window gone redraws the panel where it was and where it is (`redraw_switcher_view`),
  and the end hides it and drops its textures. The panel (`switcher_layout`, from the switch as
  it is) is centered on the switch's output: tiles of `COLUMNS` to a row, `ROWS` rows shown, or as many as
  fit on it (`Grid::fitting`)
  (`first_shown` keeps the selected one's in view), each a preview over the window's title (or
  its app id), the selected one on the accent color (`[colors] snap-preview`, opaque), on
  `bar-inactive` with a `hover` border, with the windows' corners (`SceneSwitcher::rounding`:
  `RoundedSolid`, the border's a pixel wider; the tiles square). `Scene::switcher`
  (`SceneSwitcher`) is drawn on its output in front of everything but the window menu, a modal panel, the cheatsheet and the cursor
  (`render::output_elements`), and in captures. A preview is the window's surfaces (no title
  bar, no popups) drawn into an `OffscreenWindow` of its own the size of its place, scaled to
  fit as a whole (`RescaleRenderElement`: a surface element scales only its place) and never
  grown: that texture's own damage tracker redraws only what the window changed, and the output
  sees one texture per tile. What's drawn at another size than its texture's is smoothed, so a pixel
  changed shows past its place: `resampled.rs` grows its damage by that much (a surface's, on an
  output of another scale than its client draws at, too). Live: while it's shown its windows get frame callbacks from its
  output (`frame::send_frames`), minimized ones and those elsewhere included, and a commit of
  one redraws its tile (`switcher_view_committed`; a window on another output wouldn't redraw
  this one). Titles are rasterized once per text, scale and state (`text::render_title`) and
  kept, with the textures and solid buffers, in `Buffers` while it's shown. `Pila::under` hits
  nothing over the panel, so no client gets the pointer there; a press on a tile
  (`switcher_view_window_at`, in `pointer_button` before a click ends the switch) activates
  that window, which ends the switch on it, and the press and its release go nowhere else. The
  state dump has it (`switcher_view_json`) for the tests; `scripts/apps switcher` drives it with
  real apps on a headless Pila.
- **Overview** (`overview.rs`, `overview` action, `Mod+W`): While `Pila::overview` is open, the
  active workspace's windows (excluding override-redirect windows, managed X11 popups,
  `xwayland::is_managed_popup`, and modal dialogs with a parent, `goes_with_parent`; including minimized ones) are
  laid out per output (`Pila::overview_slots` places each on `window_output`, or where a minimized
  window restores; a modal dialog is drawn over its `modal_root`'s slot, `overview_riders` and
  `rider_place`, with nothing to pick of its own, and left out while that window is dragged) inside the usable area minus `MARGIN` and the workspace strip (`strip`, pure;
  shown when `workspaces > 1`), arranged in rows at one shared downscale (`arrange`, pure; a
  window alone takes at most `LONE_SHARE` of the area each way). Slots recompute on demand so
  opening, closing, resizing, or minimizing windows needs no special bookkeeping; `overview_laid_out` (in `after_frames`) redraws changed outputs (`defer_redraws`)
  and clears stale selections or held/dragged windows.

  - *Rendering and workspace strip:* `Pila::scene` attaches a `WindowEffect` (`FrameMap`) mapping
    each window onto its overview slot (`overview_scene_windows`; minimized windows built via
    `scene_window_at`), preserving title bars, corners, and shadows and pacing frame callbacks on
    the slot's output (`frame::send_frames`). `overview_elements` draws the dimming and accent
    selection outline (`snap-preview`; its corners the selected window's own, from
    `Pila::window_roundings`, shrunk with it) above lower layers while keeping upper panels visible
    (and preventing fullscreen windows from hiding `Top` via `top_layer_covered`).
    `overview_front_elements` draws the close button of the window under the pointer
    (`Open::pointed`, kept while the pointer is on the button, which reaches past the window; none
    while one is dragged; where `[overview] close-button-position` says, `close_rect`) in front of the windows, behind Pila's panels; `overview_press` closes
    the window on a press there (`Pila::request_close`). Commits on shown
    windows redraw their output (`overview_committed`; a modal dialog's, the one its window's
    place is on). Animations' snapshots (`Scene::ghosts`: a window closing) aren't drawn: they're where
    the windows are on the desktop, full size. The top workspace strip
    (`Pila::overview_strip`, `scene_thumbs`, `render::draw_thumbnail`) renders live per-workspace
    thumbnails of each output's usable area (`SceneThumb::area`: what panels leave, which
    thumbnails don't draw, so a maximized window fills its thumbnail; `strip` gives them its shape)
    into cached textures (`Overview::thumbnails`, kept between openings but dropped for an output
    removed or workspaces a reload took away, `Pila::drop_thumbnails_gone`; each with its own damage tracker,
    over a background of its output's own: `Buffers::thumb_backgrounds`, as one sized to each
    output in turn changes on every pass with outputs of different sizes; receiving frame callbacks and redrawing on commits via `overview_committed`, and when a window leaves: `Pila::forget_window`), with the active
    workspace bordered in the accent color and the hovered one in `hover`.
  - *Input and dragging:* `Pila::under` hits only upper layers while open. Only the left button
    picks, drags, closes or switches workspaces; another on those does nothing. `pointer_button` routes
    presses to `overview_press` (a close button closes its window; thumbnail clicks switch
    workspace; window presses start a `Press`;
    panel clicks pass to panels; empty space closes) and releases to `overview_release` (picks the
    window via `activate_window`, or—after exceeding `DRAG_THRESHOLD` via `overview_drag`—drops
    it onto a workspace thumbnail using `move_window_to_output` for the thumbnail's output and
    `move_window_to_workspace`, carrying its transient family and keeping minimized windows
    minimized (on their output); dropping elsewhere snaps back). Dragged windows
    shrink toward `DRAGGED_MAX` over `SHRINK_DISTANCE` (`dragged_rect`). Keyboard input goes to
    `overview_key` (Escape, arrows via `step`, Enter), repeated while held, all but Escape, as a
    binding with `repeat = true` is (`input::Repeated`); a selected window that goes away leaves the selection
    on the one whose place was nearest (`overview_laid_out`). What a key types (no Ctrl, Alt or
    Super) goes into `Open::filter`: `overview_slots` keeps only the windows whose title or app id
    contains it, whatever the case (`matches`), the first one selected (`set_overview_filter`);
    Backspace takes a character back, Space is typed once there's text (it picks before), and
    Escape empties it before it closes. While there's text, each output's windows' area leaves its
    top to a field showing it (`Pila::overview_field`, `under_field`), drawn in the panels' look
    with `panel::frame` and `panel::label`. Each window's title (`switcher_view::caption`) is
    drawn under its place in the gap before the next row (`caption_rect`, `caption_elements`: a
    square pill of the panels' look sized to the text, its buffer kept by window, the selected one's on the accent; fading in
    with the overview; none for a window dragged); a press there is a press on the window
    (`overview_slot_at`), and a title or app id changed redraws it (`overview_committed`, from
    `title_changed`, `app_id_changed` and X11's `property_notify`, as a minimized window has no place on the `Space`). Other bindings close the overview before
    running except `Action::keeps_overview` (overview, workspace switches, moves to workspace,
    keyboard layout). Workspace switches while open skip workspace slides (`show_workspace`).
  - *Hot corner and animations:* `hot_corner.rs` (`Pila::hot_corner` from `pointer_motion`)
    toggles the overview once per visit (`HotCorner`) when entering an outer layout corner
    (`[overview] hot-corner-position`). `hot-corner-pressure` accumulates relative motion clamped
    by `clamp_to_outputs` (`pushed`; absolute pointers never push); `hot-corner-delay` waits in the
    corner via a timer cancelled on exit. Disabled during pointer grabs (`is_grabbed`), held
    buttons (a window dragged in the overview takes no grab: its press is in
    `InputState::suppressed_buttons`), fullscreen windows (they don't keep it from closing an open
    overview), lock, color/region pickers, or `hot-corner = false`, and never
    opens behind any modal panel (`Pila::modal_panel`, `ModalPanel`, `SceneModal`). Four-finger
    swipes up/down bind `overview open`/`overview close`. Opening and closing glide via
    `[animations] overview` (`Overview::glide`, `overview_shown`, `Overview::closing`,
    `end_finished_overview`, `overview_closed`), counted in `animating`/`animations_held` and
    stopped by `drop_animations`. Closing, it's closed to input at once while the windows glide
    back; closed, every window not animating lets go of the texture it was drawn into
    (`overview_closed`: a modal dialog drawn over its window's place, one a filter left out). The lock closes it, and it doesn't open while locked. Exposed in state dump via `overview_json`.
    A toggle by the hot corner that took effect (the overview's open state changed: a modal panel
    may still refuse it) starts a ripple (`Ripple`, `[animations] hot-corner`): an accent ring
    growing from the corner and fading, `SceneRipple` in `Scene::ripple`, drawn by a pixel shader
    (`ripple_element`, compiled in `render::warm_up`) among `render::screen_elements`, so on the
    screen alone, never in a capture or while locked. It's an animation like the others
    (`rippling` in `animating`, `ripple_held` in `animations_held`, `drop_ripple` in
    `drop_animations`), but redraws only its output (`step_ripple`), its square repainted each frame;
    unplugging that output drops it (`drop_ripple_on`), as no frame there would end it.
- **Shortcuts cheatsheet** (`shortcuts_view.rs`): a panel Pila draws with the bindings as
  they're bound: a fixed list of actions looked up in `config.bindings` (`keys_for`: the
  combination to name first, or a run of numbers or arrows as one key, `merged`), an unbound one
  left out; `combo_caps` names the keys with Mod resolved, one keycap each; Mod's drags come
  from `mod_key`. Two layouts (`Heading`): the welcome, the few keys to get going
  (`welcome_rows`), centered under a large title, shown by `main.rs` when
  `config::create_default_file` has just written the config (the first run); and the full
  cheatsheet, `show-shortcuts` (Mod+? by default), in titled sections over two columns
  (`sections`, `columns`), which toggles it. Its output is the one under the pointer when it was
  shown (the first before there's one), and it's centered there (`scene_shortcuts`, computed
  for each scene, so a changed binding shows at once; `panel_size` from the rows, wider by `Extra`: what a longer language's texts measure past their room), shrunk
  as a whole where it's bigger than its monitor with `FIT_MARGIN` around it (`fit`: its content
  is drawn at its layout size, `SceneShortcuts::layout_size`, and shown at the panel's, its
  corners shrunk with it). The
  keyboard filter hides it on any press but a modifier's: a binding still runs (it's hidden
  after the filter, unless the binding is `show-shortcuts`, which hides it itself), any other
  key is suppressed; a Mod tap's action hides it too. A press hides it, and on the panel is
  suppressed (`pointer_button`); `Pila::under` hits nothing over it. The lock hides it, and it's
  never shown while locked. `Scene::shortcuts` is drawn by `render::output_elements` in front of
  the switcher, behind the window menu, and keeps a frame from tearing. Its content (text in
  sizes and weights, `text::render_text`, and keycaps, anti-aliased rounded rects with the text
  blended over them) is one image the size of the panel, drawn on a thread
  (`Pila::draw_shortcuts_text`: ~30 lines shaped and uploaded one by one cost a 7 ms frame; as
  one image drawn off the loop, 2 ms), asked for from `after_frames` only while it has none and
  could (`shortcuts_need_content`: an output coming after it's shown; the fonts' coming asks
  through `Pila::draw_panels_text`, as for every panel; rebuilding
  the key on every turn of the loop cost 18 µs a turn) and by a reload (`draw_panels_text` too;
  `shortcuts_config_changed` makes its background and border anew so that a change of corners
  alone is drawn); one that fails with the fonts loaded isn't asked again until it
  changes. The panel is drawn only once its content is there, never empty. Its background and
  border are the panels' (`panel::frame`), and while its content is there it dims every output
  (`shortcuts_view::elements` is called for each; `redraw_shortcuts_view` redraws them all);
  the welcome's footer says where the settings are (`notes`); the cheatsheet has no footer,
  `PADDING` under its last row. The image
  and the solid buffers are kept in `Buffers` while it's shown. The state dump has it
  (`shortcuts_view_json`: its rows, keys joined by "+", and sections).
- **Quit dialog** (`quit_dialog.rs`): `confirm-quit` (Mod+Shift+E by default) asks before
  quitting; `quit` never does (`pila msg action quit`, a logout menu's, SIGTERM). `ask_quit`
  shows it on the output under the pointer, unless locked or another modal panel is open
  (`modal_panel_open`, which counts it too, so none of the others opens over it: a share or
  capture permission asked meanwhile waits and shows when it's cancelled); shown already, it
  stays as it is (a repeating binding, a second `pila msg`). Opening it ends a switch and
  closes the cheatsheet, the overview and the window menu. Modal: the keyboard filter gives it
  every press (`quit_dialog_key`: Enter, or a press the bindings map to `confirm-quit`, quits;
  Escape cancels; the rest does nothing), `pointer_button` every press (Quit, Cancel; elsewhere
  nothing), `Pila::under` hits nothing, every output is dimmed, and no frame tears. Drawn as
  the capture permission prompt is (`panel.rs`: title, note, two buttons, no key hints; the
  text one image from a thread, the panel shown only once it's there), in front of Pila's
  other panels but the window menu (never up with another modal one: `ask_quit` refuses). Locking cancels it. The state dump
  has it (`quit_dialog_json`).
- **Translations** (`i18n.rs`, `po/`): Pila's own text (the panels, the window menu, its
  notifications, the tray icon) goes through `i18n::tr` (as it is) or `i18n::tr_with` (with
  `{name}` placeholders, so a translation can reorder them); a constant table marks its texts
  with `i18n::tr_later` and its users translate them where they're shown, which keeps state and
  comparisons on the English text. The English is the key (gettext's msgid): English has no
  catalog, and what a catalog lacks shows in English. Sentences are whole texts, never put
  together from pieces. The catalogs, `po/<language>.po`, are embedded (`CATALOGS`) and parsed
  once with `polib` when a language other than English is chosen. The language is gettext's
  choice (`LC_ALL`, `LC_MESSAGES`, `LANG`, then `LANGUAGE`'s list before it unless the locale is
  C; `en` ends the search, as English is built in: `i18n/locale.rs`, which pila-settings
  includes too, as it does the reading of a `.po` file) over the variables as Pila's programs get them
  (`Config::variable`: `[environment]` first), made in `Pila::new` before anything shows text and
  again by a reload that changes `[environment]` (first in `apply_config`, so the tray's texts
  have it; a change redraws every output). The active catalog is a global (an atomic index), as
  the tray's D-Bus thread reads it too; `tr` returns a `&'static str` from the parsed catalogs.
  Panels grow for a language's longer texts (*Panels*).
  The log, `pila msg`, the command line and a config error's details stay in English. Tests:
  `po/pila.pot` is exactly the texts the code marks (`i18n/extract.rs`, which pila-settings'
  template test includes too: the marked literals of `src/` outside comments and test modules,
  each with the `// Translators:` comment above its statement as `#.`), each catalog has
  only those (an obsolete one fails until merged) with the same placeholders, the desktop entries
  (the session's, pila-settings') have a comment and keywords in each catalog's language; the test harness
  runs Pila with `LANG=C.UTF-8` and no `LANGUAGE`/`LC_*`, so English.
- **Simple protocols** (viewporter, fractional-scale, data-control, xdg-foreign, …) live in
  `handlers/protocols.rs`: globals are created in `init_globals`, and only state a handler
  must return is kept (`Pila::globals`). Every Smithay protocol dispatches through its
  user data (`Dispatch2`, one `delegate_dispatch2!(Pila)` in `state.rs`); Pila's own
  protocols implement `Dispatch` on `Pila` with user data of their own. A Smithay global
  that can't take a filter but must be hidden from sandboxed clients is re-created with
  `clients::Privileged` as its data (`hide_from_sandboxes`: keyboard-shortcuts-inhibit,
  idle-notify).
- **Clients** (`clients.rs`, `ClientState`): what Pila sends a client that isn't reading waits for
  it up to a megabyte past its socket's room (`main.rs`, `MAX_CLIENT_BUFFER`; the `Display`'s
  default is 4 KiB) before the client is disconnected: a client stalled for a moment while a fast
  mouse's motions pile up keeps its connection. Each keeps its security context (sandboxed or not) and its
  process id, read from the socket's peer credentials when it connects (`SO_PEERCRED`, no file
  I/O). A client disconnected for a protocol error is logged as a warning with its pid and the
  error (`ClientData::disconnected`), often the only trace of why a shell went away; a normal
  disconnect is a debug line. Its executable's path (`/proc/<pid>/exe`, for capture
  permissions) is read once, off the event loop (`ClientState::executable`). `is_privileged`
  says whether a client may use the privileged protocols: any but a sandboxed one (Xwayland is
  trusted); Pila's own globals take it as `can_view` through `privileged_global!`, and Smithay's
  that take no filter are re-created with `Privileged` as their data (`hide_from_sandboxes`, see
  "Simple protocols"). `retire_global` takes a global away without a protocol error for a client
  binding it right then: clients are told at once, and it's destroyed `GLOBAL_RETIRE_DELAY`
  (10 s) later.
- **Animations** (`animation.rs`, `[animations]` / `config::AnimationsConfig`): Short, subtle
  animations governed by `enabled`, `slowness`, and per-kind durations (`Animation` values sampled
  once per `scene()` on `Pila::clock`), visual only (input always sees real geometry).

  - *Window and layer transitions:* Windows animate on open (`animate_open` from `place_new_window`,
    excluding X11 override-redirect), close (`animate_close`), minimize (`animate_minimize` from
    `hide_window` before unmapping), and restore (`animate_restore` from `show_window`), styled via
    `Style` (`Open`, `Minimize`, `Layer`). Re-starting an animation picks up from the current state
    (`appear`/`disappear`). Transient layer surfaces (Top/Overlay without an exclusive zone, checked
    by `animates_layer`) fade in on first buffer (`layer_committed` from `handle_layer_commit`) and
    out from a snapshot (`animate_layer_close` via `watch_layer`/`layer_destroyed`, rendered in
    `Scene::layer_ghosts`; blurred backdrops fade via `SceneLayer::alpha`). Window/layer rules can
    disable animations (`animates_window`, `animates_layer`).
  - *Geometry transitions (`Resizing`):* Maximize, fullscreen, snap, unsnap, and cross-output moves
    call `animate_geometry` (from `apply_fill_state`, `snap_window`, `unsnap_window`,
    `move_snapped_to`, `move_window_to_output`; skipped on open, refits, drags, and inside
    `without_geometry_animation` used by `restore_for_drag`). A `Resizing` holds a snapshot at the
    old rect (live window at alpha 0) until the client commits the new size (`geometry_committed`,
    using `committed_size` for X11 buffers or `RESIZE_WAIT`), then stretches both onto an
    interpolating `FrameMap` while fading out the snapshot (`resizing_bounds_at` redraws stretched
    shadow bounds). Textures always draw with full `src` (`texture_element`) so Smithay doesn't
    crop or repeat them.
  - *Workspace slides (`workspace_slide.rs`):* `start_workspace_slide` (in `show_workspace` before
    swapping windows) snapshots each output's leaving windows; `render::slide_elements` draws
    incoming windows into per-output `SlideTextures` and shifts/crops both (`slid_texture`),
    keeping carried/sticky windows in front and panels/wallpaper fixed. Slid windows pace via
    `SceneWindow::slid` (`SceneWindow::offscreen_output`, which `frame.rs` paces by). Interrupting a slide snapshots the
    running slide (`snapshot_windows`). Output-sized textures are pooled in `SlidePool`
    (`Pila::slide_pool`), preallocated off-frame (`prepare_slide_textures` in `after_frames`, two
    per output, returned via `retire_slide`, up to three on interrupted slides) so the first slide
    frame never misses a refresh. Close/minimize ghosts carry `Ghost::workspace` so they slide out
    with their workspace.
  - *Offscreen rendering, ghosts, and stepping:* Animating windows/layers (`SceneWindow::effect`,
    `SceneLayer::effect`) render into per-scale `OffscreenWindow` textures (`AnimTextures`,
    `animated_element`) only on outputs intersected by `effect_rect` (counted as
    `animation_textures` in `state_json`; paced via `WindowEffect::output`). Closing windows become
    `Ghost` snapshots (`render::snapshot_window`, `Scene::ghosts`; live window skipped via
    `is_ghost`, dropped if remapped in `geometry_committed`) captured while content exists via
    `watch_unmap` (pre-commit null-buffer hook + early destruction hook using `Surfaces::MainOnly`
    when clients die; X11 uses `unmapped_window`). Leaving the space drops active animations
    (`forget_animations`). `step_animations` (in `after_frames`) requests the next frame as
    `Content::Maybe` (it's for the next vblank, and an output whose redraw found nothing new waits
    for it; asked as a change, each such redraw would run `after_frames` and this again, as fast as
    the loop goes) on `animation_outputs` (`with_drop`, `resizing_bounds`/`last_rect`, layer
    outputs, or all outputs for slides/overview) before pruning finished animations; locking drops
    all animations. `scripts/toplevel-action` and `scripts/workspace-action` drive minimize and
    workspace animations in `scripts/check`.
- **Window and layer rules** (`rules.rs`, `[[window-rule]]` / `[[layer-rule]]`): match
  windows by app id (`foreign_toplevel::title_and_app_id`: xdg `app_id` or X11
  WM_CLASS class), title and tag (xdg-toplevel-tag, empty if it set none), layer surfaces by namespace, with `*` wildcards
  (`wildcard_match`); all of a rule's matchers must match, matching rules merge in order
  (later wins per field). The result is resolved once and kept in user data
  (`resolve_window_rules` from `place_new_window`, `resolve_layer_rules` from
  `new_layer_surface`), read by `rules::window_props`/`layer_props`, and re-resolved for
  every window and layer surface on a reload that changes the rules
  (`refresh_rule_props` from `apply_config`) and for a window whose title or app id
  changes (`rules_maybe_changed`, from `title_changed`/`app_id_changed` and X11's
  `property_notify`; it lays out again only if the result changed): never matched per frame.
  Window properties: `animations` (all or per kind), and, only when
  it opens: `open-size` and `open-maximized`/`open-fullscreen` before an xdg toplevel's
  initial configure (`apply_initial_rules` from `handle_xdg_commit`; X11: size by
  `configure`, fill after placing, in `map_window_request`), `open-position` (from the
  usable area's top-left, title bar included), `open-on-output` (`Pila::rule_output`:
  the output `Pila::output_named` finds, as `Config::output` matches sections, only if it's
  on; it beats a restored session's output, and `Pila::opening_output` gives it to
  `output_geometry_for_window` for fills before mapping and to the initial scale, sent after
  `apply_initial_rules`), `open-focused = false` (mapped and on top, not activated,
  `focus_window` skipped), `open-on-workspace` (`park`ed there,
  unfocused, no animation) and `open-always-on-top`/`open-on-all-workspaces` (`stacking.rs`) in
  `place_new_window`; live, like `animations`: `title-bar =
  false` (`decoration::bar_hidden`: no bar drawn nor laid out, the window stays SSD),
  `title-bar = true` (`decoration::bar_forced`: an xdg toplevel is SSD whatever it asked;
  one with a decoration object is told server-side and goes back to the mode it asked for
  when the rule goes, `Pila::apply_title_bar_rule`; one without draws its own decorations
  under Pila's bar),
  `corner-radius` (over the global one, in `scene_window`) and `opacity`
  (`SceneWindow::alpha`, passed to every element of the window, title bar and flash
  included; Smithay's elements drop their opaque regions below 1), `blur`,
  `popup-blur` and `popup-corner-radius` (see "Blur") and
  `shadow` (see "Shadows"). Hot paths read them
  through `rules::with_window_props` (no copy); a reload also re-fits filled windows
  (a bar shown or hidden moves them). Layer properties: `animations`,
  `blur` (`blur_rects`: `true` the whole surface, `false` none, unset the client's
  region) and `opacity` (`SceneLayer::opacity`, the alpha `single_layer_elements` draws its
  surfaces and popups at, `lower_layer_popups` too; not its backdrop's, which fades only with
  `SceneLayer::alpha`, nor a blocked-out box; `snapshot_layer` takes it, so a fade out starts
  from it). Both kinds: `block-out-from = "capture"` (see "Blocked out of captures").
  Each applied rule logs on `pila::rules` for `scripts/check`.
- **System bell** (`bell.rs`, xdg-system-bell): visual only. The ringing window (its root
  window for a subsurface or popup; the focused window when the client names none) gets a
  short `BellFlash` in its user data, which `scene()` turns into a solid element drawn just
  in front of that window and its title bar (`SceneWindow::flash`). Ringing redraws that
  window's outputs (`queue_redraw_window`), and one timer per window (put off while it rings
  again) ends it and redraws them: a flash is over once that timer fires, not once its time
  (`BellFlash::until`) is up, or it would be said to be over while still drawn. Ignored while
  locked.
- **Output scale** (`scale.rs`): per output from `[[output]]` (`Config::output`; nested
  the output is `winit`, scale only), may be fractional. Every coordinate Pila handles is
  logical; `render.rs` gets the scale per output (`scale::output_scale`). Pila's own
  textures (title bar buttons and text, xcursor images) are rasterized at the scale rounded
  up (`scale::buffer_scale`) and cached per scale. Clients get fractional-scale and
  `preferred_buffer_scale` (wl_compositor v6) after every frame (`update_surface_scales`
  from `post_render`), and before their first configure (`send_initial_scale`). A
  window's scale is that of `Pila::window_output`, the output holding most of its
  geometry: Smithay's per-frame primary output flips for a window straddling two
  outputs of different refresh rates, and a client told a new scale every frame
  redraws forever. Layer and lock surfaces use their own output. Xwayland stays at scale 1 (upscaled).
- **Screen capture** (`capture.rs`, `ext-image-capture-source` + `ext-image-copy-capture` on
  `wayland-protocols` bindings): Sources target either an output or a window (by foreign-toplevel
  identifier, using `window_output`'s scale or `window_capture_scale` when off-screen so minimizing
  or switching workspaces doesn't renegotiate buffers). A window longer than `capture::MAX_SIDE`
  (16384 px) on a side at that scale is captured at a scale that fits, so no capture's frame passes
  1 GiB or `i32` byte counts (PipeWire's params, `Buffers::add`, checked too). Sessions live in
  `Pila::capture.sessions`.

  - *Rendering and lifecycle:* Frames render from `scene()` (window sources omit title bars)
    directly into client dmabufs (advertising `Pila::capture.dmabuf` formats/modifiers; mismatched
    dmabufs checked via `dmabuf_offered` fail with `buffer_constraints` instead of `unknown`), or
    offscreen and read back into shm with GL rows flipped. Up to 4 offscreen textures stay cached by
    size and are pruned via `Captures::trim_textures` in `after_frames` once idle. Copies run in
    `after_frames` after output redraws or `capture_due`, immediately for the first frame and
    damage-gated thereafter; failed copies, and those of a frame destroyed meanwhile
    (`CopyError::Unwanted`), reset the tracker (`Session::start_over`). A session destroyed fails the
    frame it leaves waiting. Size changes
    re-send constraints and fail the frame; gone sources stop their sessions (`stop_captures_of` for
    an output, `stop_window_captures` for a window); session lock
    pauses window captures. Window captures send frame callbacks to hidden surfaces
    (`send_capture_frames`) at the capturer's rate so covered/minimized shares keep updating. Cursor
    sessions are created stopped; `paint_cursors` is honored where the pointer shows in the
    capture (`Pila::pointer_shown`, shared with screencopy's `overlay_cursor` and the portal's
    cursor modes: in the area, or over the window while it's on the screen; a minimized window's
    capture has none).
  - *Async fences and copy thread:* Where EGL can export a native GPU fence, `copy_frame`
    does (`Copied::InFlight`) and finishes in `Pila::when_copied` on a calloop source (not into
    buffers whose frame was already destroyed). Shm writes (`capture::Write::OffLoop`) go to a
    dedicated ordered `copy_thread.rs` (`copies` in state; fallback `then_later` on-loop,
    also when the thread or its channel can't be made, out of file descriptors)
    to avoid ~9 ms page-fault stalls on first client shm writes; portal screenshots use this thread
    too, while reused portal-share buffers and color-picker pixels stay `Write::OnLoop`. `Pila`'s
    `Drop` joins the thread (`CopyThread::finish`) before any field goes, so the renderer (the
    backend's) outlives it whatever the fields' order.
  - *Bare-metal blit and presentation timestamps:* On primary-GPU outputs, `Captures::take_composited`
    + `Pila::finish_composited` blit the freshly composited DRM frame
    (`RenderFrameResult::blit_frame_result` in `udev/draw.rs`, `capture::Source`) whenever output
    transform, cursor mode, and constraints match, and the frame shows nothing blocked out of
    captures nor what the screen alone shows (`Scene::shows_on_screen_only`: the capture light,
    shared regions' outlines, the hot corner's ripple; with the light on, as by default, an
    output's captures are drawn from the scene) (skipped by `process_captures` via
    `Session::composited`, time billed to captures). Presentation timestamps (`Pila::presented_at`
    via `Backend::next_frame_time` / `HeadlessData::last_render_time`) reflect actual scanout for
    A/V sync (on no output, or one that's off, with no refresh to come: the time of the copy);
    captures emit at most once per refresh (`Session::last_presented`,
    `Captures::screencopy_presented`) so duplicate timestamps don't break recorders like
    `wf-recorder`. A frame held back for that waits for its output's next frame, asked for; with none
    to come (a window just minimized), for a one-shot timer that sets `capture_due`
    (`Pila::retry_captures`), or it would wait until something else drew.
- **Screencopy** (`screencopy.rs`, `wlr-screencopy` v3): Legacy capture protocol for older clients.
  A frame is as the output scans out (grim turns it back): on a rotated one, its size, its picture and
  its damage are turned (`buffer_size`; the regions stay logical), unlike the other captures', upright.
  Frames name an output and optional logical region; Pila advertises `buffer` (shm Xrgb8888),
  `linux_dmabuf` when supported, and `buffer_done`. `copy` renders via `capture::copy_frame` after the
  next pass that draws its output or is `capture_due` (it asks for its own output's redraw, as one
  that may bring nothing), at most once per refresh. An output turned off draws no frame to
  wait for: its copy is `capture_due` at once (`Pila::output_off`; turning an output off makes
  the copies waiting on it due too), but a client's next copy of it comes a second after its
  last (`frame::HIDDEN_FRAME_THROTTLE`, woken by `schedule_hidden_frames`), as surfaces shown
  nowhere get their frames: a client copying in a loop would have Pila render as fast as it asks. `copy_with_damage` queues in `Pila::capture.screencopies` gated by per-manager
  `Captures::screencopy_trackers` (dropped on copy failure like `Session::start_over`). Those and
  `screencopy_presented` keep at most `MAX_REGIONS` regions per manager (`make_room`: a new one past
  them drops the manager's others, which start over), or a color picker copying a pixel under the
  pointer would add one per place. A mode or scale
  change fails a pending frame when it's next copied (its size checked again), a removed output's
  at once (`fail_screencopies_of`, from `output_removed`). One frame
  of a client's per output waits in the queue at a time (`enqueue_screencopy`): each region keeps
  its own pace, so regions asked at once would each be rendered every refresh; the others fail.
- **Blocked out of captures** (`block_out.rs`, rules' `block-out-from = "capture"`): the
  screen's scene is never marked. Every capture (ext-image-copy-capture, screencopy, screen
  casts, screenshots, the color picker, the share picker's previews) draws from
  `Pila::capture_input`, `frame_input` with `block_out::mark` applied: a blocked window or
  layer surface carries the black boxes it's drawn as (`SceneWindow::blocked_out`,
  `SceneLayer::blocked_out`: its frame, title bar included, and each popup's rectangle,
  `render::popup_rect`), as do its previews in the switcher and the share picker
  (`SceneTile::blocked_out`, `ScenePicker::blocked_out`: a black box, the preview textures
  shared with the screen left alone), and what would show it otherwise leaves that scene: its
  ghosts (`SceneGhost::blocked_out`), a drag's icon from its app (`Pila::dnd_icon_blocked`: the
  icon is its client's, which no rule matches) and, with any blocked window (off the `Space` too:
  one on the workspace left is in the pictures) or pictures that hold one
  (`WorkspaceSlide::holds_blocked`: a blocked ghost drawn into them outlasts its window), the
  workspace slide (drawn from the screen's textures).
  `block_out::mark` names every field of `Scene` without `..`, so a new one doesn't build until
  it's decided there, and the `a_blocked_window_is_in_no_capture_*` tests (`tests/capture.rs`)
  sweep every way a window is drawn. The boxes' `SolidColorBuffer`s live in the surface's user
  data, so a capture's damage tracker sees the same elements frame to frame. A scene marked
  so (`Scene::blocked_out`) keeps its blurred backdrops under another name than the output's
  (`blur::capture_key`) and draws the overview's thumbnails into textures of its own
  (`SceneOverview::use_capture_thumbnails`): what's behind them differs from the screen's,
  and sharing would have each pass blur and draw again what the other just did. A capture
  with nothing blocked drops them (`BlurCache::forget_captures`) and shares the screen's. A window
  captured alone is one black box (`capture::window_elements`, `block_out::alone_element`).
  An X11 override-redirect window (a menu, a tooltip; its rules resolved when it maps, as
  `refresh_rule_props` does, last, and again by `rules_maybe_changed` when a managed X11
  window's `block-out-from` changes) that matches no blocking rule itself is blocked with its
  app: the managed X11 window of the same `_NET_WM_PID` or the one it's transient for
  (`Pila::x11_app_blocks_out`, from `resolve_window_rules`).
  On bare metal, output captures aren't filled from the frame just composited while the
  screen's scene shows anything blocked out (`Pila::shows_blocked`). Debug builds check it
  against what `block_out::mark` finds in each capture's scene (`Pila::capture_input`), so the
  tests' captures sweep the bare-metal decision too.
- **Portal screen sharing** (`portal.rs`, `screencast.rs`, `share_picker.rs`): Pila implements
  `org.freedesktop.impl.portal.desktop.pila` on the session bus (`Pila::start_portal` when
  `Backend::serves_portal`: bare metal, or headless with a test bus; nested defers to the host).

  - *D-Bus and PipeWire setup:* every method of the portal's interfaces (ScreenCast, Screenshot,
    GlobalShortcuts, `Session.Close`, `Request.Close`) answers only the owner of `org.freedesktop.portal.Desktop`
    (`portal::from_frontend`, asking the bus on each call): xdg-desktop-portal knows which app
    asks and has asked its permission store; anyone else gets response 2 (`Close`: an
    `AccessDenied` error) and is shown nothing. zbus's thread handles `CreateSession` and
    `SelectSources` (stored on `Session`): an app holds at most `MAX_SCREENCAST_SESSIONS` at once
    (`MAX_UNNAMED_SCREENCAST_SESSIONS` shared by apps with no app id; `SessionSlot`, given back
    when the session is dropped), and a session at a path already served (a session of either
    interface) is refused, the one there left alone (`serve_session`). `Start` sends a
    `portal::Request` to the event loop and awaits `portal::Reply`. What asks the user (`Start`,
    `Screenshot`, `PickColor`, `BindShortcuts`: `portal::ask`) is a `Request` object on the bus
    meanwhile, at the handle the frontend gave (`OngoingRequest`, served before anything else: the
    close may come right behind, and one that comes first is lost): the frontend closes it when the
    app gives up or goes. The method answers cancelled at once, and the event loop
    (`Request::GivenUp`) drops whatever waits or is shown for a `Reply` given up
    (`Pila::drop_given_up_asks`), as if the user had cancelled it.
    Monitors and windows are advertised (`AvailableSourceTypes`, `portal::Sources`,
    `portal::SourceType`). PipeWire is warmed on the portal thread (`screencast::warm_pipewire`), after
    the connection to the bus is handed to the event loop (`portal::Request::Serving`: the
    portal answers, and Pila's signals to apps go out, while it warms), and
    connected once at startup (`portal::Request::PipeWireWarm`) (avoiding a 7 ms bare-metal stall on first share), polled non-blocking
    on the event loop (`dispatch_pipewire` queues `CastEvent`s; daemon loss calls
    `disconnect_pipewire`). Each share creates a driver stream offering BGRx up to `cast_fps`,
    answering `Start` once the node ID arrives, and pre-allocates shm read-back textures on
    `CastEvent::Negotiated` (`Captures::prepare_read_back`).
  - *Targets, frames, and metadata:* Requests queue in `ScreenCasts::waiting` for the share picker
    (or skip it via `restore_data`, see *Remembered shares*). Its Share and Remember wait
    `permissions::ALLOW_DELAY` from when its text is drawn, as the capture prompt's Allow does, so
    keys typed for an app as it pops up share nothing; Region (which only starts a drag), the
    arrows, the tabs and Cancel work at once. Until then they're veiled
    (`panel::unarmed_veil`, `ScenePicker::share_armed`), and a timer redraws the panel when the
    delay ends (`Pila::redraw_when_armed`: one redraw, no frames paced). Targets (`capture::Target`: output,
    region, or window) size via `Pila::capture_geometry` and `Pila::target_area`, rounding region
    pixels down to even numbers (`capture::region_pixels`) for video encoders like `x264`.
    `process_screencasts` in `after_frames` renders damaged frames directly into dmabufs
    (`capture::render_into_dmabuf`) or offscreen read-backs (`Captures::read_back`, finished in
    `Pila::when_copied`), waking hidden window surfaces via `Pila::send_capture_frames` and pausing
    window shares while locked. A cast sends at most one frame per refresh period of what it was
    offered at, or per the consumer's `VideoMaxFramerate` when that's lower
    (`Buffers::min_interval`, read in `param_changed`; `RATE_SLACK` early still goes): a hidden
    window's commits would otherwise bring it frame callbacks as fast as it draws. A frame held
    back, too soon or with no buffer free (the consumer holds them all), is tried again by a
    one-shot timer that sets `capture_due` (`Pila::retry_cast`, one armed per cast; with no
    buffer free a refresh later, doubling to 16), so the last change goes even if nothing else
    changes; the damage tracker keeps the changes since the frame sent. Two frames are sent again,
    whole, once per buffer (`Resends`, at the stream's rate), as the consumer may miss them: the
    first of a stream starting (with PipeWire 1.0 its consumer may not take any yet, and a still
    screen has no other), and a change held back, once it goes (a consumer that held them all may
    drop the first frames after giving them back: with Debian 13's libpipewire 1.4, one that caught
    up never got the last change without them). Only those owe them: a frame sent again that finds
    no buffer free doesn't, or a consumer falling behind again and again would get frames of a
    still screen without end. PipeWire 1.0 now and then gives Pila back a buffer the consumer still
    holds, and what goes there is lost with nothing to tell: there, an app that fell behind can
    miss the last change of a screen gone still. Cursor modes (`AvailableCursorModes`) support hidden, embedded, or
    `SPA_META_Cursor` metadata (`cursor::NamedCursor::image`, resized to the stream's scale with
    its hotspot, as an app's cursor surface is from its logical size: `CursorPixels::scaled`;
    pointer-only updates send empty
    `chunk.size = 0` corrupted buffers so consumers keep the last frame; the image goes when it
    changes, to a consumer that just connected, `Cast::cursor_sent`, and with a frame sent again). Every buffer writes
    `SPA_META_Header` (`write_header`, `pts` on `CLOCK_MONOTONIC`) so GStreamer (`pipewiresrc` /
    Kooha) doesn't record 0-second files.
  - *Buffer negotiation and lifecycle:* `screencast.rs` (`ALLOC_BUFFERS`, `format_params`) offers
    renderer dmabuf modifiers (`DmabufTarget::modifiers`, `DONT_FIXATE`) plus shm fallback; the negotiated
    format's modifiers are read alone (`format_modifiers`: the property found by libspa's bounded walk,
    its header checked, `modifier_shaped`, as libspa's deserializer panics on a choice of values of no
    size; the `pod_modifiers` fuzz target); modifier sets are
    fixated with a GBM test allocation (`screencast_buffers.rs`'s `Allocator::pick_modifier`), then backed by GBM dmabufs or
    mapped memfds. `Cast::buffers` generations discard stale in-flight copies. Output/window resizes
    renegotiate via `update_params`, holding frames back until buffers of the new size come
    (`CastEvent::Buffers`), which then ask for one (`capture_due`): PipeWire 1.0 stays streaming
    through it, with no `Streaming` state to ask; scale changes reset the damage tracker. Target loss or PipeWire
    errors end the cast and notify the app (`portal::end_session` → `Closed`). xdg-desktop-portal
    leaving the bus (restarted, crashed) closes nothing itself: Pila watches it
    (`portal::watch_frontend`) and ends what it had open (`portal::Opened`: each session, with its
    casts and shortcuts, and each request the user is being asked), as the bus going does.
- **Portal screenshots** (`screenshot.rs`, the portal's Screenshot interface beside ScreenCast,
  `portal::Request::Screenshot`): never taken unasked, whatever `interactive` and
  `permission_store_checked` say (an app's own word, or a store that let it through once):
  the request waits for the share picker as an `Ask::Screenshot` (`portal_screenshot`), and
  what's picked is taken (`take_screenshot`: an output, a region, a window alone as screen captures
  draw it, or, with more than one output, every output's layout at once, at the largest output
  scale, `screenshot_geometry`, scaled down to `capture::MAX_SIDE` if the layout is wider, as a
  window's capture, `capture::fit_max_side`; drawn in one pass, `render::layout_elements`, a blurred
  window across outputs with each one's backdrop; `Source::AllOutputs`,
  a button under the outputs, edges them all in the accent when it's selected). Never while
  locked. No pointer. Drawn offscreen and read back as RGBA (`Captures::read_back`, finished by
  `when_copied`), then encoded as a PNG and written on a thread into
  `$XDG_RUNTIME_DIR/pila-screenshots` (private, each file made anew, `create_new`, so two saved
  at once never share one; the oldest past `SCREENSHOTS_KEPT` go); the app
  gets its `file://` URI.
- **Apps' global shortcuts** (`app_shortcuts.rs`, the portal's GlobalShortcuts interface, version 2):
  each `CreateSession` is a `Session` object on the bus and an entry of `Pila::app_shortcuts`
  (its app: the app id, else the app id of the window `BindShortcuts` comes from, by its
  xdg-foreign handle); an app holding `app_shortcuts::MAX_SESSIONS` already, counted by the app
  id each was created with (none outside a sandbox: all such apps share
  `app_shortcuts::MAX_UNNAMED_SESSIONS`), has a new one refused
  (`app_shortcuts_session` answers `CreateSession`, which then stops serving it). What
  `BindShortcuts` asks is bounded on the portal's thread
  (`app_shortcuts::MAX_SHORTCUTS` and `MAX_ID` refuse it, `bounded` cuts its texts to `MAX_TEXT`
  characters), since the panel shows it every frame. `BindShortcuts` binds at once what the store confirmed before for that
  app (`Store`, `$XDG_STATE_HOME/pila/app-shortcuts.json`, read by the portal's thread at startup,
  `Request::ShortcutsStore`, and written whole by a thread at each save; a key read back that no
  app could be given, `assignable`, isn't remembered, so the app is asked again); otherwise a modal panel
  (`ask_app_shortcuts`; refused while locked or another panel asks) lists them with the keys asked
  for (`parse_trigger`, the shortcuts XDG specification's text; its key by `config::key_by_name`,
  as a binding's: case-insensitive, by code too, none with a NUL in its name, which xkbcommon
  panics on; only `assignable` ones: with Ctrl,
  Alt or Super, or a key that types nothing), none where Pila's bindings, another session
  (`keys_taken`) or a row before has them (`free_keys`, again as they're saved: another app may
  have bound them while the panel asked). The keyboard filter gives the panel every press but a modifier's
  (`app_shortcuts_key`: arrows pick, Backspace clears, Enter saves, Escape cancels, other keys
  become the selected row's, unless taken: `refused` says by whom); `pointer_button` every press
  (rows, Save, Cancel); Save, by key or click, waits `permissions::ALLOW_DELAY` from when the
  panel's text is drawn (`permissions::Arming`, as the capture prompt's Allow; veiled until then,
  `panel::veil_until_armed`); `Pila::under` hits nothing; every output is dimmed. Saving answers
  `BindShortcuts` (or, from `ConfigureShortcuts`, sends `ShortcutsChanged`) and stores the keys
  (`format_trigger`; empty for unset). A bound shortcut's press, after Pila's own bindings and
  unless the screen is locked, a client inhibits shortcuts or a panel is modal
  (`app_shortcut_for`), is suppressed and sends its session `Activated`; its release
  `Deactivated` (`held`, by keycode). Signals go out from a thread of their own, fed by a channel
  (`emit_app_shortcut`, `portal::emit_shortcut`). Closing a session drops its shortcuts.
- **Color picker** (`color_pick.rs`, the portal's `PickColor`, `portal::Request::PickColor`):
  `Pila::color_pick` holds the answer while it's on (one at a time; refused while locked or while
  another modal panel is shown, `modal_panel_open`). Modal: the keyboard filter gives it every press (Escape cancels;
  the arrows move the pointer, `input::arrow_step`, through the motion path as the mouse does,
  `nudge_pointer`, which redraws the pointer's outputs and shows a hidden cursor, as starting the picker does, repeated while held (*Key repeat*); Enter or Space picks under it as a click does),
  `pointer_button` every press (the first picks), `Pila::under` hits nothing; the pointer is a
  crosshair (`update_decoration_cursor`), the hot corner is off, and a panel at the top of the
  output under the pointer says what to do (`scene_color_pick`, in `output_elements` behind the window menu alone; it
  follows the pointer to another output, `color_pick_moved`). The color is the output's
  elements drawn into a texture of the logical pixel under the pointer (2x2 at scale 2), read back
  (`Captures::read_back`, `when_copied`), and in it the pixel the pointer is on. Locking cancels it (`SessionLockHandler::lock`).
- **Share picker** (`share_picker.rs`): the consent to share, or to take a screenshot (`Ask`:
  either kind waits in `ScreenCasts::waiting`, also while another modal panel is
  shown, each showing it when it closes, `show_waiting_panels`; `Pila::queue_ask` refuses one
  past `MAX_WAITING`, or from an app the portal names (a non-empty app id) with one of its own
  waiting already, which would otherwise
  hold the screen with picker after picker; a screenshot's panel offers
  both kinds of source, says Take). A panel on the output under the
  pointer names the app (`portal::Request::Start`'s `app`: its desktop entry's `Name`, read on
  the bus's thread, else its app id; an app with none, outside a sandbox, by the window it asks
  from, the request's `parent_window` (`portal::ParentWindow`, `window_of_parent`): an
  xdg-foreign handle, `XdgForeignState::exported_surface` of Pila's Smithay fork, or an X11
  window's id; that window's app id, then its desktop entry's name read on a thread,
  `name_share_picker_app`) and shows what it may share, live: every output, left to right,
  then, if it shares windows, every window with a foreign-toplevel identifier and a size, in
  focus order (`focus_history`; minimized and other workspaces' too). With both kinds they're on
  two tabs, Screens (the outputs, All screens and the region) and Windows (`share_picker::Tab`,
  `Shown::tab`), one shown at a time. The panel is one size whatever it offers, on either tab
  (`layout`: `WIDTH`, `ROWS` of `ROW_HEIGHT`); on an output too small for it, narrower (down to
  `MIN_WIDTH`) and with fewer rows (`rows_shown`, one at least), so the footer is always on it. On Screens the outputs are drawn as they're laid out,
  fitted in the sources' box (`laid_out`), each inset so none touches another, its label on a
  plate at its bottom (`label_plate`), All screens and Region buttons in a row under them; on
  Windows the windows are a list of rows, a small preview at the left and the title, `ROWS`
  shown, scrolled to the selected one's (`Shown::selected_window`, for `layout` to call the
  switcher's `first_shown`; the labels are drawn again as it scrolls). `Layout::tiles` are the
  places a click picks, each a `Tile` with its source (`Tile::source`, by index, so an output gone
  meanwhile just isn't there) and its `Place`; an output gone (`share_picker_output_removed`, from
  `output_removed`) leaves `Shown::sources` (All screens too, with one output left), the
  selections, by index, kept by what they select (one on it to the first screen), the panel moved
  off it, a region dragged on it dropped (`region_output_removed`), and its preview's textures go
  with the next previews' draw. Tab, Shift+Tab or a click on a tab shows the other
  (`show_share_tab`), each keeping what was selected on it (`Shown::other_selected`); the arrows
  go round the tab shown (`Shown::on_tab`), the wheel moves along it, not round
  (`share_picker_scroll`, from `input.rs`'s `on_pointer_axis` through `modal_panel_scroll`: a
  modal panel takes the wheel, as it takes presses). Only the tab shown has places, so only its
  previews are drawn and only its windows draw for the panel. The output under the pointer is
  selected first, else the window used last. A window's
  preview is the switcher's (`switcher_view::preview`, drawn with the panel); the windows shown
  get frame callbacks from the panel's output (`frame::send_frames`) and a commit of one redraws
  it (`share_picker_committed`). It's drawn as Pila's other panels are (`panel.rs`): their
  frame and title (no key hints); the selected output edged in the accent (All screens: every
  output, together), the selected button in it as Share is, the others as Cancel, the selected
  row on a veil of it (`ROW_VEIL_ALPHA`) over the list's block; buttons (and tabs, the one shown
  as Share) rounded as the cheatsheet's keys, the accent's labels in
  `panel::on_accent`. Modal: every key goes to it (`input.rs`, before the window
  menu's), every press too (its controls act, the rest does nothing), `Pila::under` hits nothing,
  and every output is dimmed under it (`share_picker::elements`, in front of everything of
  Pila's but the window menu in `render::output_elements`; never while locked). Arrows select (Tab too without tabs), Enter/Share
  shares (`Pila::start_cast`), Escape/Cancel answers cancelled; then the next request waiting
  is shown. A share whose app asks for it to be remembered (`persist_mode`) has a Remember row
  under the sources (`Shown::remember`, `Layout::remember`; R or a click toggles it, its box a
  solid that changes at once, the label constant). Opening it ends a switch and closes the cheatsheet, the overview and the window
  menu; locking cancels it and every request waiting (`SessionLockHandler::lock`), the app
  closing its session takes its request away (answered as failed), as giving up on it does
  (`drop_given_up_asks`). Its texts are one image
  drawn on a thread with the cheatsheet's code (`panel::draw_text`); the panel shows
  without them until then, and until the fonts come if it opens before them. Each preview is its output's scene (`render::scene_elements`, no
  blur backdrops) drawn small into an `OffscreenWindow` from `after_frames`
  (`Pila::update_share_previews`, with the captures' scene), over a kept background solid:
  damage only where the output changed, and the picker's output is redrawn only then.
- **Share region** (`share_region.rs`): the picker's Region (a source after the outputs, where
  monitors may be shared; a button under them) hides the panel
  (`SharePicker::region`, `Pila::start_region_select`): still the picker's, so still modal, its
  keys, presses, motion and releases come here first (`share_picker.rs`'s `share_picker_key`,
  `share_picker_press`, `share_picker_moved`, `share_picker_release`, called from `input.rs`; a press the picker took has its
  release go to it, not dropped). The pointer is a crosshair (`update_decoration_cursor`). A press
  starts a rectangle on the output under it, the motion while held moves its other corner, kept
  inside that output (`clamp`: the pointer stops on the last pixel, which counts as the edge); letting go with one at least `MIN_SIDE` either way finishes the pick
  (`Pila::finish_share_pick` with a `capture::Target::Region`, local to its output), a click leaves
  none; Enter finishes it too, Escape goes back to the panel. From the keyboard
  (`region_arrow`, not while the mouse drags): the first arrow makes a rectangle, the middle half
  of the output under the pointer, a `Drag` not held, which every path above takes as a dragged
  one; the arrows move it a step (`input::arrow_step`) and Shift+arrows its bottom right corner,
  never under `MIN_SIDE`, kept on its output, repeated while held (*Key repeat*); the guide stays on the rectangle's output while
  there's one, a drag's or the arrows'. Every output is dimmed but the
  rectangle, outlined in the accent outside it (`share_region::elements`, instead of the panel's),
  and a guide at the top of the output under the pointer (the drag's while held) says what to do
  and the rectangle's size in the stream's pixels (even, `capture::region_pixels`): its text drawn on a thread, one at a time, the
  latest asked for drawn when the one drawing is done. Only the outputs it was and is on redraw
  (`redraw_region`). The picker answered, cancelled or locked ends it (`take_share_picker`). While
  a region is shared, its outline stays on the screen: `Scene::shared_regions`, taken from the
  casts with each scene (`Pila::shared_regions`), so it follows its output as that moves; a region
  cast starting or ending redraws its output (`redraw_region_outline`); drawn by the backends
  beside the pointer (`render::screen_elements`), never by a capture; an outline over a fullscreen window keeps it from tearing (`Scene::tears`).
- **Remembered shares** (`screen_grants.rs`, the ScreenCast portal's `persist_mode` and
  `restore_data`): `SelectSources` keeps the `persist_mode` asked and the grant id in
  `restore_data` (`(suv)`: vendor `pila`, version 1, the id; `portal::restore_id`), which
  `Start` passes on (`Request::Start`'s `Share`: its `persist` and `restore`). A grant is an
  id of 128 random bits (`state_file::random_id`: a secret only xdg-desktop-portal, which keeps it
  for the app behind a token of its own, and Pila see) for an app id and what it shares
  (`screen_grants::Shared`: an output by name, a region of one, local, logical; a window by app id
  and title). Any share, restored or picked, fails in `start_cast` past `MAX_CASTS_PER_APP`
  of the app (by app id; unsandboxed apps' empty one shared) or `MAX_CASTS` in all: a restored
  one starts with no one asked, and each is a stream drawn. On `Start`, `restored_share` (never
  while locked) looks the id up among the app's
  grants, of a kind the request's `sources` offer (an output or a region for monitors, a window
  for windows), and what it shares now (`grant_target`; a region off its output isn't there) and
  starts the cast at once (`start_cast`'s `remembered`; a mode 2 grant restored for mode 1 is
  kept as mode 1 from then on, off the disk); otherwise the request waits for the picker as
  any other, the Remember toggle on if it named a grant of the app. Picked with it on,
  `new_screen_grant` makes the grant (the id asked to restore kept, so the portal's token keeps
  working) at the mode asked; with it off, the grant asked for is forgotten. The grant answered
  rides on the cast and goes back with `Start`'s answer (`portal::Started::remembered`, results
  `restore_data` and `persist_mode`); a new one is kept only then (`keep_screen_grant`, from
  `handle_cast_events`), so a share that never started leaves none. `persist_mode` 2 grants are
  saved to `$XDG_STATE_HOME/pila/screen-shares.json` (`save_store`, whole or not at all, mode
  0600, `state_file::save`: one thread writes these state files, a save after another in the order
  asked, so a revoked grant never comes back, and `main` waits for it to finish them as Pila
  exits, `state_file::flush`; each through a temporary file of its own,
  `state_file::write`, removed if the write fails, as another Pila may share the directory; those
  a Pila killed mid-save left, their process gone and a minute old, go at startup on a thread,
  `state_file::remove_orphans`; the app shortcuts save the same way), read by the portal's thread at startup
  (`Request::ScreenGrants`, merged with any made meanwhile); mode 1 grants stay in memory.
  `pila msg screen-shares` lists them, `forget-screen-share` forgets one or all (allowed while
  locked: it only takes access away; refused until the file is read).
- **Toplevel management** (`toplevel_management.rs`, wlr-foreign-toplevel-management v3):
  taskbars act on windows named by their ext-foreign-toplevel-list identifier
  (`foreign_toplevel::window_for_identifier`). Listeners are updated by diffing in
  `refresh_toplevels` (from `after_frames`, after `space.refresh()`), every window but those
  `xwayland::skips_taskbar` (closed for them if that's set later): title, app id, states
  (Activated = keyboard focus, Minimized from `minimize.rs`, Maximized/Fullscreen from
  `fill_state`; Fullscreen only to handles of version 2 or later, `state_bytes`) and the
  outputs each client's handle was told (a window off the `Space`,
  minimized or on another workspace, reports the outputs it comes back to, from
  `workspaces::space_location`: per-monitor taskbars keep it); new windows get a handle
  per manager, destroyed ones `closed` (`remove_foreign_toplevel`). Requests map onto
  `activate_window`, `minimize_window`, `request_fill_state` (`set_fill_state_on` for a fullscreen
  on an output) and
  `request_close`, and are ignored while locked; activating a window and unminimizing a
  minimized one are the same (`activate_window`), as an X11 app's NormalState request
  (`WM_CHANGE_STATE`): its workspace shown first (`reveal_workspace_of`), then the
  window restored with the focus.
- **Gamma** (`gamma_control.rs`, wlr-gamma-control): one control per output, ramps set
  through `Backend::set_gamma` (nested: fails). Destroying the control restores linear.
  `read_ramp` reads a file from its start whatever its offset, a pipe as it comes, never
  blocking.
  udev (`udev/gamma.rs`): a client's ramps wait in `OutputSurface.gamma_pending` (a newer
  change replaces them) until the CRTC is free, then go out as an atomic commit of
  `GAMMA_LUT` alone that doesn't wait, with a page-flip event (`commit_pending_gamma`, first
  thing in `draw::prepare`, before a pass's scene is built): it takes the vblank a frame would (`CrtcState::in_flight`,
  `Commit::Gamma`), and at its event `frame_finish` presents nothing, leaves `last_vblank`
  (a running animation counts the refresh missed) and draws. Smithay's DRM compositor can't
  carry `GAMMA_LUT` in a frame's commit. The legacy `set_gamma` ioctl, which atomic drivers
  serve with a blocking commit that holds the event loop a whole refresh, is left for
  drivers without `GAMMA_LUT`, a refused commit, and re-applying the ramps remembered in
  `OutputSurface.gamma` after `ActivateSession`, a mode change and a power on (modesets,
  which block anyway). Ramps set while the session is on another VT or the output is off
  are only remembered until then: without DRM master the ioctl fails, and so would the
  client's control (a night light stepping its fade then stops for good). Each logs its time and way (`pila::frames` "gamma", `how`; once in
  the plain log when a client's change goes past 4 ms, `GammaCause::Client`: the ramps put back
  after a modeset block with it, at every startup, and would spend that warning; `scripts/check`
  judges the commits).
- **Output power** (`output_power.rs`, wlr-output-power-management): off = drop the
  `OutputSurface.drm_output` (the CRTC is cleared, the monitor sleeps), on = the CRTC set up
  again with the stored connector and mode through `initialize_with_fallback`
  (`UdevData::set_output_power`; a lighter mode if that one no longer fits, followed by
  `Pila::fit_to_outputs`), with gamma and adaptive sync set again and its recovery and first
  frame reset. One asked to come on while the session was away comes on when it's back
  (`power_on_waiting`); if it can't then, its power objects, told on, hear off
  (`Pila::output_power_failed`).
  Code using `drm_output` must handle `None`; a powered-off output stays mapped and counts
  as showing the lock screen. Disabled, an output is off; enabled again, it comes on, whatever
  its power was (its power objects failed as it was disabled). Nested: fails. Clients and the actions go through
  `Pila::set_output_power` (the backend, a lighter mode's refit, power objects told).
  `power-off-monitors` remembers what it turned off (`Outputs::off_until_input`), by name: an
  output that drops off and comes back meanwhile (DisplayPort monitors do, once off) is turned
  off again as it connects (`keep_off_until_input`, from each backend's connect); any input then
  turns those back on (`wake_monitors`, from `process_input_event`; if none came on, the next
  press tries again, not each step of the pointer, as a modeset that fails takes long:
  `Outputs::wake_failed`), and a key or click that does
  (not if they're all gone: nothing was woken)
  is kept from apps (`suppressed_keys`, `InputState::suppressed_buttons`). Outputs a client turned
  off aren't woken: that client says when.
- **Output management** (`output_management.rs`, wlr-output-management v4): heads are
  `HeadInfo` snapshots (`Backend::output_heads`; nested: the window, transform `Normal`,
  only its scale may change). `refresh_output_heads` diffs against the last snapshot,
  sends the changes and `done` with a new serial, which cancels configurations in
  progress; it runs after connect/disconnect, `apply_outputs` and a nested resize. The
  places heads give are the layout's after `fixup_windows` shifts it, all outputs together, to
  start at 0,0 (`start_layout_at_origin`, before `follow_outputs` moves the windows and the
  pointer with their output): `[[output]]` and tools give relative places, and X's screen
  starts at 0,0, so an X11 window on an output at a negative x got no clicks. Outputs off
  shift too (`Backend::outputs`): one a tool turns on again with no place (`wlr-randr --on`)
  takes its old place among the others, not one another took when the layout shifted. What a tool
  applied is kept as it gave it (the saved settings below too) and comes out shifted the same
  way each time, so a tool applying the heads it reads back changes nothing. A
  configuration is checked against the snapshot (`check_output_configuration`: known
  modes only, ≥ 1 head enabled, scale 0.5..8, positions within
  ±`config::MAX_OUTPUT_POSITION`, the bound `[[output]]` is parsed with, so the backends'
  layout math can't overflow) and applied as `[[output]]`-style overrides
  in `Pila::outputs.overrides`, which `Pila::effective_output_config` layers over the file
  for `connector_connected` and `apply_output_config`. A head the client leaves off that the lid
  keeps off (`Pila::lid_keeps_off`) gets no override: the client repeats what it was told, and the lid
  opened must bring the screen back. `apply_output_config` places the outputs left to right as they
  are (`placing_order`; of two in the same place, one with a place of its own first, then one
  that's off: the screen the lid turned off gets back the place the monitor took). If the backend can't do it
  (`apply_outputs` returns false: a failed modeset) the overrides go back to what they were
  and the client gets `failed`. While it's applied (`OutputManagement::applying`) the heads
  aren't told about each step nor a rollback: once `succeeded` or `failed` is sent,
  `refresh_output_heads` sends one `done`, as the protocol orders them. A configuration used
  stays known until destroyed, so using it again is `already_used` even after the serial moved.
  Applied, they're kept for the monitors connected
  (`saved_outputs.rs`: `save_output_overrides`, keyed by each head's name, make, model and
  serial, `monitor_set_key`) in `$XDG_STATE_HOME/pila/outputs.json` (`state_file`, on its
  thread), read at startup into `Outputs::saved` by the pila that saves sessions alone
  (`Pila::load_saved_outputs`; nested and second ones keep them in memory); when the connected set changes to one saved
  (`monitor_set_changed`, first thing in `refresh_output_heads`), its settings replace the
  overrides and `apply_outputs` sets the outputs up again, which comes back to
  `refresh_output_heads`; a set with nothing saved keeps the overrides as they are. An edited
  `[[output]]` section drops its monitor from every set too (`forget_saved_outputs`, matching
  disconnected monitors by the description recorded in the set key: `saved_output_changed`; the
  override of one connected, with an EDID or not, goes by its own section alone). A head's property set twice (a mode and a custom mode
  count as one) is the protocol error `already_set`, as the protocol says. When a head's mode
  list changes, `update_head` finishes the old immutable mode objects and advertises fresh ones;
  passing a finished or foreign mode to `set_mode` is `invalid_mode` (`ModeData`: a mode knows its
  head and whether it's finished, so a configuration goes on after its manager's `stop`). A finished head (its
  output unplugged) that a client still names configures nothing (`current_head`): its override
  would keep that monitor disabled for when it comes back. Disabling a head
  (`disable_output`) clears its CRTC, removes its global and runs `output_removed`; the
  `OutputSurface` stays so the head is still listed; `enable_output` is the reverse (also
  used by `connector_connected`). Its `Output` stays too, so a client's old `wl_output` of it
  still resolves: requests naming an output (power, gamma, lock and layer surfaces, captures,
  fullscreen) go through `Pila::live_output`, which takes only one in the `Space`, and bare
  metal's `set_output_power` refuses a disabled head. Adaptive sync goes through `DrmCompositor::use_vrr`, after
  checking the connector can do it (a CRTC takes it either way); what `[[output]]` asks is kept
  in `OutputSurface::adaptive_sync` (off when the config leaves it out, on a reload too) and set
  again whenever the CRTC is set up again (powered on, enabled: `apply_vrr`), as gamma is. While it's on, `frame_finish` reports a variable
  refresh (`Refresh::Variable`) in presentation feedback. `connector_connected` also resets
  the color settings another session (HDR, KWin, gamescope) may have left on the connector
  and its CRTC (`reset_color_properties`, `color_property_reset`: `HDR_OUTPUT_METADATA`,
  `DEGAMMA_LUT` and `CTM` to none, `Colorspace` to `Default`, set only if they differ; never
  `GAMMA_LUT`, which gamma control owns; again when the session comes back from another VT,
  `UdevData::start_over`) and reads
  its `panel orientation` (`panel_orientation`, as Weston maps it) into
  `OutputSurface::panel_transform`, the transform when `[[output]]` sets none.
- **Blur** (`blur.rs`, `ext-background-effect-v1`): Client blur regions are `Cacheable` surface
  state (`BlurRegion`, behind `Arc`), decomposed into rectangles (`region_rects`) and cached per
  surface (`CachedBlurRects`, `client_blur`) until the region or size changes (regions exceeding
  `MAX_REGION_RECTS` collapse to their bounding box).

  - *Scene evaluation:* `Pila::scene` resolves blur into `SceneLayer::blur` (upper layers only) and
    `SceneWindow::blur` (`blur = true` covers geometry + title bar, not CSD shadows; fully opaque
    windows skip blur via `blur::is_opaque`, respecting `wp-alpha-modifier`). Popups go into
    `SceneWindow::popup_blur` / `SceneLayer::popup_blur` (`render::PopupBlur`, ordered via
    `PopupManager::popups_for_surface`; window rules support `popup-blur` and `popup-corner-radius`
    using `blur::popup_frame` and input-region shapes for GTK popovers; `blur = false` blocks
    popups too, unless the rule sets `popup-blur`). Windows or layers with popup blur draw popups explicitly via
    `render::popup_elements` so each backdrop sits right behind its popup.
  - *Dual-Kawase passes and caching:* Before building output elements, `render::output_elements`
    runs `BlurCache::prepare` back to front (windows before their popups, then upper layers) so
    stacked backdrops include those behind them. For each region, `render::elements_behind`
    (`Behind::WindowPopup`, `Behind::LayerPopup`, skipping bell flashes and other outputs' layers)
    renders into an offscreen texture gated by a per-region damage tracker (`BLUR_REACH` margin),
    running `BLUR_PASSES` dual-Kawase custom shader passes (`Transform::Normal`, linear filtering,
    clamped `tap` samples) only when damaged. Texture dimensions round up to `BLUR_ALLOC_STEP`
    (`blur::capacity`) and reuse existing allocations while `blur::fits` holds (growing with 50%
    headroom on expansion so animated panels/resizes don't reallocate every frame). Non-rectangular
    regions clear outside strips via `Entry::mask` (edge-aligned for fractional scales), and
    rounded window/popup corners are cut in the final pass (`Shaders::up_rounded`, `target_size`).
    Only unmasked layer backdrops are opaque; window backdrops are never opaque so covered clients
    aren't throttled to 1 fps (`frame.rs`).
  - *Lifecycle:* Entries are keyed per `(surface, output)` (`forget_output` cleans removed/off
    outputs; scale changes reallocate). `BlurCache::element` returns the `Backdrop`
    `PilaRenderElement` inside `single_window_elements` (included in animations and slides, fading
    with effects but not `opacity`). It's drawn to the pixel where its window or surface ends
    (`Covered::physical`, `rounded::physical_frame`), or the output does, its texture stretched by
    the odd pixel: that end moves with the window's position at a fractional scale, and a texture
    resized for it would be made again in a drag. Covered (`SceneWindow::covers`) and off-space
    (`Scene::hidden_windows`) windows skip preparation but retain cached entries so switching
    workspaces back doesn't reallocate (preventing dropped refreshes on battery). Shaders compile
    in `render::warm_up`; compilation failure disables blur.
- **Login session** (`resources/session/`, `sd_notify.rs`): the display manager runs
  `pila-session`. Where `systemd --user` answers and has `pila.service` (installed in
  `SYSTEMDUSERUNITDIR` by `scripts/install`), it runs Pila as that service: it
  refuses a second session while the service is active, imports the login's environment into
  the manager (libseat's logind backend finds the session by `XDG_SESSION_ID` there, the
  service being outside the session's scope; `PATH` and the locale are the services' too) and
  into D-Bus activation, then `systemctl --user --wait start pila.service` in the background,
  waited on so its trap runs: the display manager ends a session by stopping its scope, which
  holds the script and not the service, and the trap stops the service. When the service ends,
  `pila-shutdown.target` (conflicting with them) stops `graphical-session.target` and
  `graphical-session-pre.target`, and `unset-environment` takes back `SESSION_ENV`. The
  service (`Type=notify`, `BindsTo=`/`Before=graphical-session.target`,
  `Before=xdg-desktop-autostart.target`) runs `pila-session --service`, which keeps `pila.log`
  and execs Pila, so Pila is the main process; its stderr reaches the journal as the
  service's (`SyslogIdentifier=pila`). On the way to the journal (or `systemd-cat`, or a
  `logger` with `--prio-prefix`), never to `pila.log`, `priorities` (awk) puts each line's
  level in front of it as `<3>`, `<4>` or `<7>` (error, warning, debug), read from the second
  field of the tracing format, and `<6>` (info) in front of every other line, so a program's
  output starting `<0>` can't pass for a higher level. Pila sends `READY=1` (`sd_notify::ready`, once, no
  libsystemd) at the first `run_pending_startup`, after the export below or its timeout, so the
  services of the target find `WAYLAND_DISPLAY`; `session_env` keeps `NOTIFY_SOCKET` from what
  it starts. Other service managers (dinit's `pipevar:NOTIFY_FD`) get `READY=1` and a newline on
  the descriptor `NOTIFY_FD` names, then closed; `sd_notify::claim_notify_fd` makes it
  close-on-exec at startup, before anything is started, and `session_env` drops the variable. `PILA_NO_SYSTEMD`, no user manager or no unit: the wrapper runs Pila itself as
  before (and `scripts/tty`, `scripts/check` never use the service). Per-app scopes
  (`app-*.scope`) aren't done: apps run in the service's cgroup, and `OOMPolicy=continue` keeps
  the kernel's killing one that ran out of memory from stopping the service.
- **Session environment** (`spawn.rs`: `Pila::spawn`, `start_session`):
  - *Child environment:* Spawned processes receive `[environment]` (`Config::environment`, merged
    from example then user config; Pila's own process env is untouched) overridden by Pila's
    managed variables (`config::PILA_ENV`; every name Pila sets or removes is left out of
    `[environment]` with a warning, `config::pila_owns`, which debug builds check of each name
    `spawned_env` and `spawn` touch):
    `WAYLAND_DISPLAY`, reserved Xwayland `DISPLAY`/`XAUTHORITY` (unless `[xwayland] enabled =
    false`), `XDG_CURRENT_DESKTOP=pila`, `XDG_SESSION_TYPE=wayland`, `PILA_SOCKET` (`ipc.rs`), and
    `PILA_OUTPUT` and an activation token (`XDG_ACTIVATION_TOKEN`, `DESKTOP_STARTUP_ID`:
    `Pila::spawn_token`) on `spawn`; `[cursor]`'s `XCURSOR_*` win over `[environment]` too (with a
    warning only when `[cursor]` sets them). Foreign compositor markers (`OTHER_COMPOSITORS_ENV`:
    `SWAYSOCK`, `HYPRLAND_INSTANCE_SIGNATURE`, …) are stripped so shells target Pila.
  - *Bus export and portals:* On a TTY, before launching startup commands, `export_environment`
    exports `SESSION_ENV` and `spawned_env` over D-Bus via `session_bus::export`
    (`UpdateActivationEnvironment`, plus `systemd --user` `SetEnvironment` on the user bus—never on
    private `dbus-run-session` buses like `scripts/tty`; a variable systemd refuses, which would fail
    the whole batch, is left out for it alone: `systemd_takes`) on a background thread so a hung bus
    never stalls Pila. Startup commands proceed once export finishes and Pila's portal backend
    (`resources/portals/pila.portal`, `resources/xdg/xdg-desktop-portal/pila-portals.conf`;
    `scripts/tty` overrides `XDG_DESKTOP_PORTAL_DIR`) is registered (`startup_step_done`), or after
    `EXPORT_TIMEOUT`. A config reload that changes `[environment]` or the
    cursor's theme or size exports again; exports run one at a time, one overtaken by a newer one
    skipped, and only the startup's counts as a startup step.
  - *Reaping, missing tools, and limits:* Spawned children live in `Pila::children` and are reaped
    on `SIGCHLD` (`reap_children`). Under `--quit-with-command`, `-c`'s command is known by its
    process id from its spawn (`spawn::QuitWith`, set before the reap that may follow at once);
    its exit, or a failure to start it (127), stops the loop, and `main` returns its status as
    a shell gives it (`shell_status`) after the usual cleanup. Started before the loop runs (no
    bus to wait for), it may end or fail before it too: `run` forgets a `stop` made before it, so
    `main` doesn't run the loop then. A child whose `try_wait` fails is gone with its status: if
    it's the command, Pila quits with 1. The tests' `PILA_HEADLESS_SHELL` replaces `/bin/sh`
    (`Pila::shell`, set on the headless backend alone) with one that isn't there, for a command
    that can't start. Exit code 127 inspects command names (`missing_program::programs`)
    on child `PATH` and sends a one-time notification (`notify_missing_programs`,
    `Pila::missing_programs`). Unmodified default `autostart` entries, the example's or an
    earlier example's (`config::is_example_autostart`, `EARLIER_EXAMPLE_AUTOSTARTS`: every list it
    had, builds between releases included, but a lone `["waybar"]`, a list users write
    themselves), missing from `PATH` are skipped silently at startup (`Pila::autostart_installed`;
    `-c` is not filtered). `-c`'s command is spawned after the
    autostart ones (`Pila::pending_command`, the only one `--quit-with-command` quits with; that
    doesn't make their surfaces map first); with `-c`, autostart runs only when the user wrote it
    (`Config::autostart_is_example` false: the file sets a list of its own, not an example's), so
    a greeter's or kiosk's short file gets no bar or idle daemon. At startup Pila raises its soft open-file limit to the hard limit
    (`spawn::raise_file_limit`), while `session_env`'s `pre_exec` restores the original soft limit
    for children (protecting `select()` users past 1024; Xwayland keeps the raised limit), clears
    the blocked signal mask (the signal source initializes first in `main` before any threads),
    nulls stdin, and routes stdout to Pila's log. Past the limit, the Wayland and IPC sockets'
    sources (Pila's own `Generic` sources, not Smithay's `ListeningSocketSource`, which
    tries a failed `accept` again without pause) turn new connections away with a spare descriptor
    (`accept::Spare`): given up to take the pending connection and close it, then reopened, so the
    level-triggered source goes quiet with no timer. Linux fails `accept` with `EMFILE` before it
    looks at the queue, so a second `accept` finding nothing ends the loop. An IPC client taken
    with the last descriptor, leaving none for the copy its source reads, is turned away the same
    way and counted in the same log (`Spare::turned_away`). A sandbox's socket is
    accepted on by Smithay's own source, which `accept::SparedSource` wraps: the spare is given up
    while it runs, and a connection that leaves no descriptor for the next is closed.
- **Activation** (`handlers/xdg_activation.rs`, xdg-activation): a token that activates
  is issued only for a serial newer than the keyboard focus's enter to the client holding it, or
  no older than the last button press (`InputState::last_press`) to the client under the pointer,
  if that press came after the keyboard focus's last change (a clicked notification or panel,
  which take no keyboard; the pointer's enter alone doesn't count, or a window would take the
  keyboard whenever the pointer rests on it); one with no
  serial is issued too, but only marks its window urgent (`UrgentOnlyToken`, see "Urgency").
  Those cost an app nothing to ask for: at most `URGENCY_TOKENS_PER_APP` alive per app and
  `URGENCY_TOKENS` in all, kept `TOKEN_TIMEOUT` only; no token is issued for an app id longer
  than `MAX_APP_ID`.
  `spawn` makes one of Pila's own for what it starts (`Pila::spawn_token`, an external token
  with no serial and no `UrgentOnlyToken`), which activates. Tokens
  are single-use and expire after `TOKEN_TIMEOUT`. A request goes through `activate_window`,
  as a taskbar's activation, `pila msg focus` and a pick in the overview or switcher do: a Mod+Tab
  under way ends first (`end_switch`: its pick doesn't take the focus back on release), then it
  switches to the window's workspace (`reveal_workspace_of`), shows it if minimized and focuses it
  if it's mapped; while locked it does nothing (a token from before the lock), but an urgency
  token still marks.
  Every token with a serial, and Pila's own, keeps the workspace active when it was made
  (`LaunchWorkspace`; an urgency token keeps none), and is kept
  `LAUNCH_TIMEOUT` for it: a window activated before it maps (GTK and Qt do it with their launch's
  token; `OpensOnWorkspace`, even past `TOKEN_TIMEOUT`) or an X11 window whose `_NET_STARTUP_ID`
  is one (`DESKTOP_STARTUP_ID`) opens there (`Pila::launch_workspace`, read by
  `place_new_window`, after a rule's `open-on-workspace` and a parent's workspace), parked and
  unfocused if the user went elsewhere meanwhile.
- **Session management** (`session_management.rs`, xdg-session-management-v1, on bindings
  in `session_protocol.rs` until a wayland-protocols release has them): a client keeps its
  toplevels in a session (a random id it stores) and asks to restore them. For windows in
  a session in use (`SessionManagement::tracked`), `refresh_sessions` (every `after_frames`,
  before its early return) keeps their floating rect (before a snap or fill), maximized and
  fullscreen. `restore_toplevel` of a known name applies them at the initial commit
  (`begin_session_restore`, before window rules, which win) and in `place_new_window`
  (`take_session_restore`: inside the usable area, `fit_in_area`; output gone: as usual).
  Until placed, `session_output` is the window's output for its scale and fill size. Saved
  to `$XDG_STATE_HOME/pila/sessions.json` by a thread (a second after a change, and at exit,
  `finish_sessions`), at most `MAX_SESSIONS`, empty ones going first (with all in use, a new
  one is inert). A sandboxed app's sessions carry its app id (`clients::sandboxed_app`): it
  keeps at most `MAX_APP_SESSIONS`, and its own go before anyone else's, so one making session
  after session can't push the others' out. Sandboxed apps whose sandbox names none share the
  app id `""`, and so its `MAX_APP_SESSIONS` (one of them can push another's out, but not a
  named app's): they can't be told apart, and a limit per client would be one per connection,
  which an app can open again and again; nested, and in a second
  Pila on the same state (`take_sessions_lock`, a `scripts/tty` next to the login session),
  only in memory (`load_and_persist`). What a client can leave there is bounded
  (`MAX_TOPLEVELS`, `MAX_NAME_BYTES`, `MAX_CLIENT_SESSIONS`).
  Not `is_privileged`: it only touches the client's own windows. X11 windows and clients
  that don't use it open centered.
- **Foreign toplevels** (`foreign_toplevel.rs`, ext-foreign-toplevel-list, read-only): a
  window's handle is created in `place_new_window`, kept in its user data, updated as
  its title or app id is set (`title_changed`, `app_id_changed`; X11: `property_notify`; not at
  commits, as they apply as they're set), on the screen or off it
  (`window_for_surface`), and closed in `forget_window` (a toplevel destroyed, an X11
  window unmapped, Xwayland gone). Pila reads a window's title and app id only through
  `foreign_toplevel::title_and_app_id` (and its `title`, `app_id`), which cut them to 1 KiB on a
  character boundary (`MAX_NAME_BYTES`): X allows an 8 KiB title, and passed on whole a taskbar's
  message would outgrow an older libwayland's 4 KiB and disconnect it.
- **Session lock** (`session_lock.rs`, ext-session-lock): guaranteed where input reaches
  clients, not by each path. While `is_locked()`, `scene()` (`scene.rs`) holds only lock surfaces (on
  black); `Pila::under` gives only `Under::Lock` (and so `surface_under`); and the
  focus types refuse everything that isn't a lock surface (`Pila::is_lock_surface`: one or a
  subsurface of one): `KeyboardTarget for KeyboardFocus` (enter, keys, modifiers),
  `PointerTarget`/`DndFocus for PointerFocus` (enter, motion, buttons, scrolls, gestures, drags)
  and `set_keyboard_focus`, through `refused_while_locked`, which logs the attempt once per lock
  with a backtrace and panics in debug builds (the tests' builds): any path that gets there is
  a bug, but for a surface already dead (a subsurface of a locker that died, with the pointer still
  on it), refused without a word. Every input reaches clients through those types, whatever sent it (Pila or a Smithay
  grab), but for an input method's keyboard grab, which sends keys to the input method's own
  object: while locked, keys bypass it, and a lock surface never gets the text input (see
  "Input methods"); leaving is always allowed. Programs' keyboards (virtual keyboards, an input
  method's keys) press nothing while locked: their modifiers only let go of what's held
  (`process_virtual_keyboard_event`, `only_lets_go`; see "Virtual keyboards"). Above that, each path still refuses what it shouldn't do
  while locked (`focus_window`/`focus_layer` keep the keyboard on a lock surface, popup and
  move/resize grabs are refused, gestures don't run their actions, bindings and `pila msg`
  only those of `runs_while_locked` (bindings also spawns with `allow-when-locked`,
  `Binding::when_locked`, and, once the client holding the lock is gone, the spawn of its
  program, `Pila::restarts_dead_locker`, by the executable `lock` has read for its client, any
  command of a compound one; `Pila::when_locked` says it for keys, wheels and taps;
  `input.rs`'s `run_binding` spawns them itself), nor does
  `run_action` itself, save `runs_while_locked`, a VT switch and `quit`/`confirm-quit` in debug builds, `Action::quits`). `lock` ends grabs before the state changes (ending one sends its focus a motion);
  so does `drop_lock_surface` (an output gone) for a grab on the lock surface it drops (a button
  held there), before it's no longer one of the lock's.
  A lock its client destroys before it's confirmed (`lock_destroyed`) goes, and the session is
  back as `unlock` leaves it (`end_lock`); a client that dies instead leaves it locked.
  Pila's own panels (share picker, color picker, app shortcuts, capture permission prompt, quit dialog, window menu) take input before
  the focus types see it, so the focus types don't guard them: `lock` closes them, cancelling
  the portal and capture permission requests waiting first (else cancelling the shown picker would show the next one,
  the session not locked yet), the input paths skip them while locked, and `start_cast` and
  `take_screenshot` refuse while locked. The cheatsheet and the overview close too
  (`hide_shortcuts`, `close_overview`), a Mod+Tab in progress ends (`end_switch`), and the
  switcher's tiles take no click while locked.
  `tests/lock.rs::nothing_but_the_lock_gets_input_or_shows_while_locked` tries every action
  (`Action::examples`, a table a new kind of action doesn't build without), gesture,
  activation, taskbar and pager request and the window menu while locked. The lock is confirmed (`confirm_lock`)
  once every output that's on shows a full locked frame (bare metal: at its vblank,
  `maybe_confirm_lock`; nested: submitted; headless: drawn), at once with none on or none at all
  (`confirm_lock_if_nothing_shown`, when the lock comes and when an output goes or turns off: no
  frame would come to confirm it). `unlock` unlocks at once: Smithay
  calls it only for the confirmed lock's `unlock_and_destroy`, any other being a protocol
  error. A dead locker leaves the session locked;
  a new locker may take over.
- **Idle** (`idle.rs`, ext-idle-notify + idle-inhibit): every input event sets
  `Pila::input_activity`, which `after_frames` turns into one `notify_activity` per loop
  iteration (each re-arms every notification's timer: not a thousand times a second for a
  1000 Hz mouse); Smithay runs the notification timers on `loop_handle`. Idle inhibitors
  only count while their surface is part of a mapped window or layer surface and the
  session isn't locked, and as long as it has one left of those it was given
  (`IdleInhibitors`); `update_idle_inhibit` re-checks in `after_frames` (after a frame,
  a client dispatch or input). Apps also inhibit over D-Bus (`screensaver.rs`:
  `org.freedesktop.ScreenSaver`'s `Inhibit`/`UnInhibit` at `/org/freedesktop/ScreenSaver` and
  `/ScreenSaver`, served on the portal's connection, so on udev and headless only; the name is
  taken with `DO_NOT_QUEUE` (`session_bus::take_name`, as the tray takes its item's), and a
  program that has it already keeps it, the interface taken off both paths again (`withdraw`)).
  Pila's connections to the bus share `session_bus::TIMEOUT` (`session_bus::builder`), and
  follow names' owners with `session_bus::name_owner_changes`. `SimulateUserActivity` sets `input_activity`
  (`portal::Request::UserActivity`), but not while locked (an app would keep a locked screen
  awake), and `GetActive` asks the event loop whether the session is
  locked (`portal::Request::ScreenSaverActive`); the rest of the interface isn't served. A cookie counts
  wherever its app is (no surface) but not while locked; only the app that got it can give
  it back, and an app's cookies go when it leaves the bus (`NameOwnerChanged`, on a thread of
  its own), all of them when the bus itself goes away (the watch's stream ends); its leaving can be seen before a call it made just before is served, so `Inhibit`
  asks the bus whether the caller is still there once the cookie is in, and drops it if not
  (`still_on_the_bus`). Until that answer the cookie is unconfirmed (`Held.confirmed`): in, so
  the leaving finds it, but left out of what the event loop is told (`changed`, which another
  app's call may run meanwhile), so dropping it tells the event loop nothing. A connection holds at most `screensaver::MAX_PER_APP` cookies, all
  of them `screensaver::MAX_HELD`, the next refused with `LimitsExceeded`; an app name or reason
  is kept to its first 256 characters. The event loop gets the list of holders (`portal::Request::DbusInhibitors`) on
  each change. `pila msg idle-inhibitors` (`Pila::ipc_idle_inhibitors`) lists the holders and
  the visible surfaces whose inhibitor counts. A new input path
  must go through `process_input_event` (or set `input_activity`) to count as activity.
  Pila has no idle action of its own: locking and turning the monitors off are swayidle's
  (the example's `autostart`), through `power-off-monitors` (`power_off_monitors`: the next
  input wakes them, swallowed, `wake_monitors`).
- **Pointer constraints** (`pointer_constraints.rs`): a lock/confine activates only while
  the pointer is over its surface (inside its region) and that window has keyboard focus;
  `SeatHandler::focus_changed` (`release_constraint_for_focus`), `open_overview`, and
  `close_transient_panels` (opening any modal panel) release it (`release_constraint`), which makes
  Mod+Tab / clicking elsewhere / locking / the overview / modal panels escape it. One is active at a time
  (`Pila::input`'s `constrained`): another activating (a subsurface's, put under the pointer)
  deactivates the one before (`maybe_activate_constraint`). Not during one of Pila's pointer grabs (a
  move, a resize, a menu; a button held on the surface, Smithay's click grab, is none): a
  constraint asked for then activates with the first motion after it. The motion path checks the active
  constraint before moving the pointer: a confined pointer that would leave goes as far as the
  edge and slides along it (`confined_motion`: clamped into the surface, or a region of one
  rectangle, and checked with one hit test, `clamped_into`; by bisection, some sixty hit tests,
  where that's covered or the region has another shape). A
  pointer the active constraint's surface left behind (its window shrank: a game leaving
  fullscreen) is brought back to the nearest point of it on the next motion
  (`pull_into_constraint`), not left free while the client believes it's held. Nested, relative motion is derived from the host
  pointer (`Pila::input.host_pointer`); a DRM backend sends real relative motion through the same
  checks. A locked client's cursor position hint (`cursor_position_hint`) moves Pila's pointer
  there, kept within its window (found by `wl_surface()`: an X11 window has no toplevel; a
  subsurface's, a game's drawing area, within it, placed through its tree: `surface_origin`), so
  unlocking doesn't jump; Xwayland locks the pointer and hints this way for a game that hides its
  cursor (XFixes) and warps it. A client letting go of its constraint (`remove_constraint`)
  clears `Pila::input.constrained`.
- **Pointer warp** (`pointer_warp.rs`, wp-pointer-warp-v1): a client moves the pointer within
  its own surface. Refused while locked, with a serial other than the pointer's latest enter,
  while one of Pila's grabs has the pointer (`grabs::pilas_grab`: a move a client asked for on
  its press keeps the pointer on its window until it moves, and a warp would drag the window; a
  button held on the surface, Smithay's click grab, is none), unless the pointer is on that surface or a surface of its tree (a subsurface's warp is in its own coordinates), and unless the place it asks
  for is on that tree too (`surface_under`: never onto another client's surface or nothing).
  The move is `Pila::warp_pointer`'s (a binding's too): a constraint holding the pointer keeps
  it, clients get it as motion, and it isn't activity.
- **X11** (`xwayland.rs`, `focus.rs`): On-demand Xwayland.
  - *Display reservation and lifecycle:* At launch, unless Xwayland is missing or
    `[xwayland] enabled = false`, Pila reserves a display (`reserve_xwayland` via `XWaylandDisplay`
    of Pila's Smithay fork: socket file only, never an abstract socket; none if `/tmp/.X11-unix` is
    a symlink, someone else's than root's or the user's, or writable by others and not sticky:
    `ensure_x11_socket_dir`, `trusted_socket_dir`) and writes a random `MIT-MAGIC-COOKIE-1`
    `FamilyWild` entry (`xauth::Xauthority`) to `$XDG_RUNTIME_DIR/pila-xauthority-<N>` (mode `0600`,
    cleaned up in `stop_xwayland`). Spawned clients receive `DISPLAY` (`Pila::x11_display`) and
    `XAUTHORITY` (`Pila::x11_authority`) immediately; live reload toggles this via
    `xwayland_config_changed`: turned on, the display is reserved then; turned off, it's let go at
    once if Xwayland doesn't run, else only when it stops (idle or crashed: `listen_for_x11` gives
    it up instead of watching again), so its apps keep running meanwhile. While stopped,
    `listen_for_x11` polls the listening socket without accepting; the first client connection
    triggers `x11_app_connecting` (removing the watcher in an idle callback) and `spawn_xwayland`
    with `-auth`, the signals Pila blocks unblocked around the spawn (`with_signals_unblocked`: a
    blocked mask survives exec, and the idle shutdown's `SIGTERM` must reach it), its stderr a pipe a thread logs line by line, `XWAYLAND_LINES_PER_SECOND` at most
    (`xwayland_stderr`: why it failed, xkbcomp's warnings). When ready, `X11Wm` attaches and syncs buffered Wayland selections
    (`XwaylandState::clipboard`/`primary` via `wayland_selection_changed`), but one the app it
    starts for has taken already (`xclip`: `offer_selections_to_x11`), which is newer; X is asked
    and told with the server grabbed (`X11Wm::offer_selection`), or one taken in between would be
    replaced. Pila's own X clients (user times, primary output, work area, idle check, force close)
    connect with `xauth::OwnClient`, on a socket next to the cookie's file that only Xwayland holds
    open (`own_sockets` of Pila's Smithay fork), made for each start: on the apps' socket, which Pila
    holds too, a connection that Xwayland dies without taking would wait forever, freezing Pila if
    made on the event loop, and count as an app's, starting the next one. Startup failures
    (`XWaylandSource` → `xwayland_failed`) and runtime crashes (`XwmHandler::disconnected` →
    `xwayland_gone`) return to socket-watching up to `MAX_RESTARTS` within `RESTART_WINDOW`
    (`may_again`), after which `stop_xwayland` releases the display. After a crash or an idle stop (`xwayland_gone`;
    a startup failure has no windows yet and only `kill_xwayland`s)
    `forget_xwayland` unmaps the X11 windows and moves the pointer focus off them (a Wayland drag
    over one leaves it) before the window manager goes: Smithay's `xwm_state` has nothing to
    return without one.
  - *Hangs* (`x11_watchdog.rs`): the window manager's reads (Smithay's, `x11_focus.rs`'s) wait for
    X on the event loop with no limit, so an Xwayland that hangs without dying in one of them would
    freeze Pila. From when Xwayland is ready until `kill_xwayland`, a thread watches the loop
    (`Watchdog`, an event source with no events that calloop tells of each iteration): one that
    takes `STUCK_FOR` while Xwayland doesn't answer a connection of its own (`OwnClient::answers`)
    gets Xwayland killed (by pidfd), which ends the wait as a crash does. An Xwayland that answers,
    or that hangs with nothing waiting for it, is left alone. The thread sleeps while the loop does.
  - *Idle shutdown:* When `[xwayland] idle-timeout` is set, `arm_xwayland_idle_check` arms
    a check (housekeeping timer, not frame pacing) when Xwayland is ready, when the last X11 window
    closes (`unmapped_window`), on an `[xwayland]` change, and again after a check that found X
    clients. When
    it fires, a background thread queries XRes (`only_pilas_x11_clients`, authenticating via
    `xauth::OwnClient`); if no external X11 clients remain, Pila terminates the server
    (`Process::StoppedIdle` + `SIGTERM`, since a dropped Wayland client is only cleaned up at the next
    dispatch) and lets `xwayland_gone` tear down `X11Wm` cleanly (Pila's Smithay
    fork removes `X11Wm` event sources on drop so restart cycles don't leak); otherwise (a settings
    daemon, an app with no window yet) it checks again a timeout later.
  - *Primary output* (`x11_primary.rs`): RandR's primary, which Wine and games go full screen
    on, is the output an `[[output]]` marks `primary`, else the leftmost (the top one of those)
    (`Pila::x11_primary_choice`), told when the window manager starts and on every
    `refresh_output_heads` where the choice changed (`xwayland.primary_output`; reset with
    Xwayland). An `off_loop` thread connects as Pila's own X client (counted as Pila's by the
    idle check), finds the output by name and sets it; an output Pila just added that X hasn't
    made yet (Xwayland makes it once it has bound the `wl_output`) is waited for on RandR's
    events, no timer. A newer choice supersedes a waiting thread (`xwayland::LatestAsk`, `XwaylandState::primary_ask`), which
    gives up at X's next RandR event; Xwayland stopping ends it too.
  - *Work area* (`x11_workarea.rs`): the root window's `_NET_WORKAREA`, what panels leave of the
    screen (Wine, Qt's `availableGeometry` and Java maximize and place menus by it): one rectangle,
    the box around the outputs with each side brought in by the usable areas of the outputs along
    it (`x11_workarea::workarea`), added to `_NET_SUPPORTED` (GTK reads it only then). Told when
    the window manager starts, from `refit_to_usable_area` (an exclusive zone changed) and from
    `refresh_output_heads`, when it changed (`xwayland.workarea`, reset with Xwayland), by an
    `off_loop` thread connecting as Pila's own X client, as for the primary output; a newer area
    supersedes a thread that hasn't written yet (`xwayland::LatestAsk`, `XwaylandState::workarea_ask`).
  - *Windows, focus, and selections:* X11 windows live in the same `Space` (`Window::new_x11_window`),
    so generic window code must never assume `window.toplevel()` is `Some`—use `wl_surface()`,
    `fill_state`, `close_window`, `focus_target`, and branch on `x11_surface()`. A window may get
    its `wl_surface` after it's mapped, even after that surface's commit (X names it last):
    `surface_associated` then redraws everything (what it shows appears, and with a surface it counts
    as focused, so the window focused before draws its title bar unfocused) and marks the pointer
    focus stale (`pointer_focus_stale`): the window is only now under the pointer.
    Keyboard focus uses `focus::KeyboardFocus` (compare via `Pila::keyboard_focus()`). A window
    that takes no input (`xwayland::takes_no_input`: `WM_HINTS` input False and no `WM_TAKE_FOCUS`,
    xclock or conky, a splash screen, `xwayland::is_splash`, or a dock, desktop or notification by
    its `_NET_WM_WINDOW_TYPE`) is only raised by `focus_window` with its family, when clicked:
    the keyboard and the active window (Activated) stay where they were; it opens on top
    unfocused (`OnMap::Unfocused`), its family left where it is; and `focus_recent_window` passes over it,
    as `focus_after_closing` does when its dialog closes (the keyboard would stay on the dialog gone).
    A managed popup (`xwayland::is_managed_popup`: typed popup menu, tooltip, combo or dropdown
    menu but mapped through the window manager, as Java does) is treated as an override-redirect
    one would be: no title bar (`decoration::is_ssd`), never focused, off Mod+Tab, the overview and
    taskbars, above the window it's set on as a transient, and above windows kept on top
    (`keep_on_top`, as for an override-redirect menu).
    No window that takes no input is in Mod+Tab (`switch_order`) or the focus history
    (`touch_focus_history`), and `focus_recent_window` skips one there too: focusing it can't
    take the keyboard from a window minimized, parked or closed. A splash screen and a window with
    `_NET_WM_STATE_SKIP_TASKBAR` (set before mapping or asked for once open:
    `XwmHandler::skip_taskbar_changed`) are off taskbars (`xwayland::skips_taskbar`, "Toplevel
    management"), though not off ext-foreign-toplevel-list, which captures name windows by. Moving a
    managed X11 window must call `x11_window_moved`; `X11Surface::last_configure()` holds X's
    configured rect while `geometry()` excludes `_GTK_FRAME_EXTENTS` (and follows X's answer, so
    it lags a `configure`; each side at most 65535, as Pila's fork clamps them, and a shadow
    wider than the window leaves an empty rectangle, not a negative one). Pila places and sizes what a window shows: `xwayland::configure_shown`
    gives X that rect with the shadow around it, and a new shadow (GTK drops it when tiled) refits
    a filled or snapped window, or tells X where another now starts (`x11_frame_extents_changed`),
    as does a title bar its app drops or asks for (`_MOTIF_WM_HINTS`, `Pila::x11_title_bar_changed`:
    a floating window's new bar is kept on the output). An app changing
    `_NET_WM_WINDOW_OPACITY` redraws its window.
    `_NET_WM_STATE` above, sticky and demands-attention requests are always on top, all workspaces
    and urgency (above, like any always-on-top window, stays below an active fullscreen one),
    and those marks go back to X wherever they change (`stacking.rs`'s setters,
    `Pila::set_urgent`), since Smithay decides a TOGGLE from X's property, and go from it, with
    hidden (minimized), maximized, fullscreen and modal, when the app withdraws the window (`unmapped_window`, as EWMH asks: else
    a window mapped again would read them back as its app asking); set before mapping (and
    `WM_HINTS` urgency) they hold from `map_window_request`, a rule winning; the urgency hint
    acts only as it turns on or off (`Pila::x11_urgency_hint`), so hints rewritten for another
    field leave urgency from elsewhere alone; `_NET_ACTIVE_WINDOW` activates (`Pila::activate_window`, xdg-activation's) only
    while the focused window is the same app's (X has no tokens) and the request's time isn't older
    than that window's last input, else marks the window urgent. X's focus is where the keys
    Xwayland gets go, and an app can move it (`XSetInputFocus`: Java, Tk, SDL): to another managed
    window of the X client that has the keyboard, Pila's focus follows; to a menu of its own it's
    left there; anything else is put back (`XwmHandler::focus_taken`, `X11Wm::restore_focus`), or
    keys would go to a window that isn't shown focused. At most `MAX_FOCUS_RESTORES` times within
    `FOCUS_WINDOW`, whichever the apps: one that takes it again each time it loses it would go round
    with Pila forever, so it's left with it until Pila focuses another X11 window, or none.
    `_NET_WM_DESKTOP` for all
    desktops, set before mapping or asked once mapped (`space_assignment_request`), is all
    workspaces, as sticky is. One desktop isn't taken: Pila publishes no `_NET_CURRENT_DESKTOP`
    nor `_NET_NUMBER_OF_DESKTOPS` (pagers follow ext-workspace), so an app meaning the one shown
    names 0 (GTK 3 unsticking a window, Qt opening one), which would take its window to the
    first.
    `_NET_CLOSE_WINDOW` (a taskbar's
    close, `wmctrl -c`) closes the window as the user would (`request_close`: the app asked, and
    pinged), not while locked (`XwmHandler::close_window_request`).
  - *Focus stealing* (`x11_focus.rs`): X has no activation tokens, so a new X11 window's
    `_NET_WM_USER_TIME` (on the window its `_NET_WM_USER_TIME_WINDOW` names, as GTK sets it) tells
    whether it answers the input you're giving: 0 (its app asks not to be focused), or older than
    the focused X11 window's own (`x11_focus::older`, across X's wrap), and it opens unfocused just
    below the focused window and its family, urgent (`OnMap::Behind`, `Pila::open_behind`, after a
    fill state raised it). No property at all (xterm) isn't 0: focused as before; a dialog of the
    focused window's family is compared only for 0; a Wayland window focused has no X time, so only
    0 counts. Utility windows, toolbars and windows that take no input open on top unfocused
    (`OnMap::Unfocused`). A rule's
    `open-focused` wins (`map_window_request`). `x11_focus::UserTimes` is Pila's own X client,
    connected as Xwayland is ready and dropped with it (`kill_xwayland`); its reads wait on X, but
    only on a map or an activation, which Smithay's window manager handles with reads of its own
    (a busy X server answers a client at a time, each for a slice of up to 20 ms: `UserTimes::of`
    asks for both of a window's properties before waiting, and an override-redirect window's
    user time is read only when it decides, `override_redirect_takes_keyboard`).
    An app's own `ConfigureWindow`
    (`configure_request`) sets its size (within `MAX_EXTENT`) and place (a managed window's only while it's in the `Space`
    and not grabbed), never a filled or snapped one's, which X is told again; a window that gives
    a place in `WM_NORMAL_HINTS` (USPosition or PPosition) opens there (`WindowProps::app_position`,
    which a rule's `open-position` wins over); one that maps maximized or fullscreen fills the output
    that place is on, not the pointer's, and is restored to it (`place_new_window_with`). Both go
    through `x11_place_asked`: refused off every
    output, and kept low enough for Pila's title bar to stay on its output (a borderless window
    goes anywhere on it, over panels). Iconic windows map minimized
    (`place_new_window_with`). Override-redirect windows map where X places them unfocused, except
    non-menu input windows like `dmenu` (`override_redirect_takes_keyboard`), which take keyboard
    focus (outside lock/exclusive layers and focus history) and return it on `unmapped_window`: to
    another such window still mapped (a launcher's own popup closing over it, marked as it took
    the keyboard), else as a closed window does. Wine's menus and tooltips are typed NORMAL or
    DIALOG and take input, so one set on a window (`WM_TRANSIENT_FOR`) or with a
    `_NET_WM_USER_TIME` of 0 (read as the focus stealing check reads it) doesn't take the keyboard:
    a launcher has neither. Nor does one of the X client whose window has the keyboard
    (`Pila::x11_app_focused`, by the clients' ranges of ids): LibreOffice types its menus nothing
    and closes one as its window loses the keyboard. One that moves (its ConfigureNotify) is followed where it goes but not
    raised: its place in the stack stays Pila's (`keep_on_top` restacks the menus in X, and raising
    each again on the notify that brings would reorder the others, without end).
    Maximize/fullscreen requests go through `request_fill_state` (`x11_fill_request`, as a Wayland
    client's; before mapping only the flags are set, for `map_window_request`), which ends in
    `set_fill_state` (`_NET_WM_STATE` + configure); resize grabs
    configure on motion. Clipboards bridge bidirectionally (`SelectionHandler` in
    `handlers/mod.rs` + `XwmHandler`; only focused X11 apps may read, and none may take a
    selection while locked: `new_selection` refuses it). A Wayland app sets one with the keyboard,
    or as it loses it: Pila's fork of Smithay takes a copy asked for with a serial from before,
    until another app copies, but not from behind the lock (`allow_selection_after_focus`), and
    cancels the source of one refused (Smithay's own refuses any app without the keyboard). An X11
    app refused may have asked only because the selection changed hands (FreeRDP, which tells the
    remote computer what was copied), and wouldn't again: once one was (`selection_refused`), the
    next X11 window to get the keyboard has Pila take X's selections anew
    (`reoffer_refused_selections`), which tells every app watching.
- **Snapping and keyboard moves** (`snap.rs`): a snapped window fills half of its output's
  usable area (less `gaps`, from the edges and between halves: `snap::side_rect`; a maximized
  window fills `snap::gapped`, the area less `gaps` all around, through `set_fill_state_on`,
  `place_new_window` and the drag's preview, `snap_target_rect`; with `gaps` above 0 it keeps
  a floating window's shadow and rounded corners, `scene_window`'s `fills_output`; a change of
  `gaps` refits like a change of the area), gets xdg `Tiled*` states, and keeps its pre-snap rect in `SnapState`.
  Snapping is floating geometry, not a fill state (but a change of the usable area refits it,
  as `fill.rs`'s `refit_to_usable_area` does filled windows): maximizing a snapped window
  (`set_fill_state_on`) or resizing it (keyboard resizes; a drag's once its size changes, so a
  click on a border leaves it snapped) calls
  `forget_snap`. A window that can't be as small as its half is snapped at its minimum size, inside
  the area (`at_least`). Maximizing keeps the pre-snap rect as the restore geometry. Fullscreen
  from snapped stashes the side and that rect apart from `SnapState` (`SnapUnderFullscreen`,
  `keep_snap_under_fullscreen`, so refits leave it alone while `snap::map_snap_restore_geometry`
  still moves the saved pre-snap rect with output changes) and leaving
  fullscreen snaps it again to that side of its output (`snap_after_fullscreen`); maximizing
  in between drops the stash.
  `MoveSurfaceGrab` previews the edge snap target (`snap::edge_target`: a side edge's half, or
  its quarter within a quarter of the output's height of either end; the bottom edge's half;
  the top edge's maximize; a quarter within `CORNER` of a corner along the top or bottom; an edge
  counts from further away, `EDGE_SHARED`, where another output goes on past it, as nothing stops
  the pointer there;
  `Pila::snap_preview`, a solid element
  drawn just above the windows) and applies it on release, both on the output under the pointer
  (`MoveSurfaceGrab::snap`), not the one the window is mostly on (none, hanging below a bottom
  edge by its title bar); dragging a snapped or filled
  window first restores its old size under the cursor, once the pointer has moved
  `RESTORE_DISTANCE` (`restore_for_drag`; a click on its title bar or a Mod+click isn't a
  drag and leaves it as it is); a snapped one also goes down as far as the pointer did since
  the press, which a client's own drag (GTK's, after its own threshold) makes sizable. Keyboard
  move/resize/center go through `apply_rect`, which also configures X11 windows. A keyboard
  move goes past any edge, as a Mod + drag does (stopped at the top, a step to the side would pull
  down a window dragged past it), but a step that would take the window off every output isn't
  taken. A keyboard resize asks for a size within the window's
  limits, as the pointer's does (`fill::resize_size`: `fill::within_limits`, shared with
  restoring from a fill, and an X11 window's resize increments from its base size,
  `WM_NORMAL_HINTS`, so a terminal is resized by whole cells), and leaves a window of a fixed
  size alone (`fill::resizable`): a size below the minimum would stay pending, and the next
  grow show nothing. It starts from the size last asked for (`Pila::window_rect`: the xdg
  pending size, an X11 window's last configure), not the one drawn, so quick presses add up.
  `Side` also names the top and bottom halves (`snap-top`, from the keyboard only, and
  `snap-bottom`, or a drag to the bottom edge) and the four quarters (`snap-top-left`, ... or a drag near a corner: `edge_target`);
  each is tiled on the edges it touches. `snap-toward <direction>` (the default Mod+arrows,
  `Pila::snap_toward`) takes one step from where the window is (floating, maximized,
  fullscreen or snapped: `Placement`) on the grid of halves and quarters, the table being the
  pure `snap::step`; its result goes through `snap_window`, `set_fill_state` or
  `restore_window_size`, so it needs no geometry of its own.
- **Window menu** (`window_menu.rs`): opened by a right press on Pila's title bar
  (`on_decoration_press`, at the pointer rounded down, so the pointer is inside it), by the
  `window-menu` action (`open_focused_window_menu`: the focused window's, at its contents' top-left,
  with no press: its grab's start button is none) or by
  `show_window_menu` (checked like a move request, `check_grab`, or with the serial of that
  client's last press within a second, `recent_press`: GTK asks after the release of a quick
  click; its position is surface-local). Its rows are the window's as it opens (`items_for`:
  no Maximize for a window that can't be maximized, `fill::resizable`, as its title bar has no
  maximize button); their labels and marks follow its window while it's open (Restore, a
  toggle that's on), kept as drawn (`WindowMenu::shown`) and compared every iteration
  (`refresh_window_menu`, from `after_frames`): its window's state changes by many paths, some
  that redraw nothing where the menu is (the window minimized). It's `Pila::window_menu` plus a pointer grab
  (`WindowMenuGrab`): no client gets the pointer while it's open. The press that opened it,
  known by its serial, reaches the grab right after and counts for nothing; the release of
  that click runs nothing within `OPENING_CLICK` (the menu opens under the pointer); any other
  release over a row runs it. A press outside closes it, and a right one is then replayed
  (`pointer_button` from an idle callback: another title bar's menu, an app's own), with its
  release if that came meanwhile (`InputState::menu_press_replay`); any other's release reaches
  no window (it would get it without its press): the grab stays, `WindowMenuGrab::closed`,
  until the next button event, and its `unset` then leaves alone a menu opened meanwhile. Opening a menu closes one
  already open first (`open_window_menu`), and none opens over a modal panel, which it would cover
  while the panel takes the keys and clicks. Inside
  the grab the pointer is locked, so the grab ends itself through its `handle` and runs an
  item from an idle callback (with the `wake` ping); `close_window_menu` (keys,
  `forget_window`, a lock, a workspace switch, `output_removed`) ends it through the pointer. The keyboard
  filter gives it every press while open (returned as `Taken::Menu`, acted on after the
  filter in `on_keyboard`). Drawn first by
  `output_elements` from `Scene::window_menu` (in front of Pila's other panels), as they are
  (`panel::frame`, the windows' corners), the row under the pointer on the accent with its
  label in `hover-icon`; its rows are inset from its sides by `padding`, more than `PADDING`
  where the corners are round enough that a highlighted row would stick out of them. Its label
  textures (by text, scale and whether highlighted) and solid buffers are kept in
  `MenuBuffers`.
- **Force close** (`force_close.rs`, `force-close`, the window menu's "Force close"): ends the
  app of a window that doesn't answer a close request (`Pila::force_close_window`, refused while
  locked). A Wayland app is disconnected (`kill_client`); an X11 one's X client is killed by a
  connection of Pila's own, off the event loop (`XKillClient`, as `xkill` does), never Xwayland,
  which serves every X11 app. Killing a Wayland client outside a dispatch of its requests only
  marks it: its socket is closed and its objects (its windows) destroyed by the next dispatch,
  which only a client's request brings, and neither a hung app nor idle ones may send one soon.
  So the `Display` is shared (`Rc<RefCell>`) between its event source and a ping's,
  `force_close::KilledClients`, which dispatches each client killed meanwhile at once
  (`finish_killed_clients`, `dispatch_single_client`: it cleans up even with nothing to read).
- **Not responding** (`not_responding.rs`): Pila pings a window's app when the window is asked to
  close (`Pila::request_close`, every close path but the app's own) and when it's focused
  (`focus_window`): xdg_wm_base's ping, or X11's `_NET_WM_PING` for a window that takes it
  (`X11Surface::send_ping`, with a timestamp of Pila's own that's never `CurrentTime`). A window
  waits for one answer at a time (`PingState`, in its user data); a timer of `ANSWER_WITHIN` (5 s)
  marks it not responding if that ping is still unanswered, and redraws it. The mark shows in its
  title bar (`not_responding::title`, used by `decoration.rs`; the app's own title elsewhere, in
  foreign-toplevel and `title`), in `pila msg windows` and the state (`not_responding`). An answer,
  however late, clears it (`XdgShellHandler::client_pong` for every window of the app, as a
  Wayland app has one ping for them all, Smithay's `ShellClient`, so a second window asking while
  one is out takes `PingAlreadyPending` as sent; `XwmHandler::ping_acked`). Pila never ends an
  app itself: Force close does, when the user asks.
- **Suspended windows** (`suspend.rs`): a Wayland window (xdg_toplevel 6 or later) shown on no
  output for `SUSPEND_AFTER` (3 s) gets the `suspended` state, so its app can stop drawing,
  animating and decoding; shown again, it's told at once. Shown means drawn: a surface of the
  window with a primary output from the last frames (`frame::update_primary_outputs`, which an
  opaque window covering it takes away); off the `Space` (minimized, another workspace) a window
  is hidden whatever its surfaces kept. A window a capture shows (`Pila::window_captured`, the
  capture indicator's current list) and any while the switcher or the overview is open (they
  preview windows) count as shown. `Pila::update_suspensions` runs from `after_frames` once frames
  were drawn (whatever hides or shows a window redraws) and from `SuspendTimer`, set for the first
  hidden window due; it keeps since when each window has been hidden in its user data
  (`HiddenSince`) and sends a configure only when the state changes. X11 windows have no such
  state.
- **Urgency** (`urgency.rs`): a mark in a window's user data (`set_urgent`, `is_urgent`), set by
  an activation whose token had no serial (`UrgentOnlyToken`, accepted for any client in
  `token_created`), X11's `WM_HINTS` urgency hint (`property_notify` `Hints`) or
  `_NET_WM_STATE_DEMANDS_ATTENTION`, an X11 activation refused (`active_window_request`) or a
  window opened behind the focused one (`open_behind`), never
  on the focused window, and cleared when it gets the keyboard (`SeatHandler::focus_changed`,
  from the surface it's given: Smithay holds the keyboard's lock there, so asking it for the
  focus deadlocks). Shown by the title bar (`colors.bar_urgent`, its title in the focused one's `text`, to be read:
  `decoration::title_bar_colors`), ext-workspace's `urgent`
  state (`workspace_states`, one state per workspace per manager) and `pila msg`.
- **Always on top, all workspaces** (`stacking.rs`): two marks in a window's user data, from a
  rule when it opens or a binding, shared by its transient family (`mark_new_window`,
  and again in `transient_parent_changed`). `keep_on_top` puts the marked ones back above the others in their order
  (`kept_on_top`: but those on the output of the active window, if it's fullscreen and not marked,
  go below it and its family; that output is the one it fills (`fullscreen_output`), not the one
  its old size still overlaps most while it takes another's; `raise_family` activates before it keeps them on top, and leaving
  fullscreen (`set_fill_state_on`) or the focus going to no window run it again), and X11
  menus (`stacking::is_x11_menu`: override-redirect windows, menus and tooltips, and managed
  popups) above those, doing nothing if they already are
  (a change of order means damage; with no window marked, a window raised can still go over a
  menu). **Whatever raises a window has
  to end in it:** `raise_family` and `keep_transients_above` do, and so every
  `map_window` (it raises, whatever its `activate`) is followed by one of them or by
  `keep_on_top` itself (a new window's, in `place_new_window_with`: the focus that would raise
  it goes to the lock screen while locked), but X11
  override-redirect windows' (on top by design) and `unpark_active`'s (`show_workspace` ends in
  `keep_on_top`). `Pila::fullscreen_on_top` skips a marked window that isn't fullscreen itself
  and X11 menus (`stacking::is_x11_menu`), so one kept over a fullscreen window brings neither the panels (`top_layer_covered`) nor the
  hot corner back.
  A window on all workspaces is never parked: `show_workspace` leaves it in the `Space`, raises
  it after focusing, and a slide draws it fixed (`SceneSlide::carried`); `workspace_of` says the
  active one; `move-to-workspace` removes the mark, to the active one too
  (`move_window_to_workspace`: the window stays, its minimized dialogs come to that workspace). A parked window given the mark (an X11 app's
  `_NET_WM_STATE_STICKY` from another workspace) is mapped back at once
  (`Pila::unpark_all_workspaces_windows`, from `toggle_all_workspaces`). Taken off, its minimized
  dialogs get the active workspace too, or they'd stay on all. Neither is saved with a session.
- **Between outputs** (`stacking.rs`): `move_focused_to_output` keeps the window's place relative
  to the usable area (`fit_in_area`), fills the new output if it was filled, or takes the same
  side (`move_snapped_to`), and translates where it goes back to; the move animates
  (`animate_geometry`, see "Animations"). Its family goes with it, those minimized too, at the place they
  come back to (`place_window`). `focus_output` moves the pointer
  to the output's middle through `warp_pointer` (not if a client holds it) and focuses the top window
  there that takes input and isn't kept on top above the others (as `lower_family`; one that is if
  only those are there; else none). Outputs go by position, around the end.
- **Show desktop** (`Pila::show_desktop`, `minimize.rs`): minimizes the workspace's windows without
  a transient parent on the `Space` (their children go with them), then any left (X11 windows
  transient for each other, none a root; those marked `went_with_parent` where they'd have gone with
  one, so that they come back with it), and remembers those it took (`Windows::desktop_shown`); again, `show_minimized` in their
  order (each alone, without the parent `show_window` would bring back), the focus back on the one that had it if it's still on the space (else the most recent).
  `show_window` and `place_new_window` forget them, so the next press starts over.
- **Screen capture permissions** (`permissions.rs`): Opt-in (`[capture] enforce = false`)
  gating of direct Wayland capture protocols (`ext-image-copy-capture` at `CreateSession`,
  `wlr-screencopy` at `Copy`/`CopyWithDamage`; portal sharing/screenshots keep using
  `share_picker.rs` and `screen_grants.rs`). When `enforce` is off, `Pila::authorize_capture`
  approves immediately with no I/O. When on, each client's `/proc/<pid>/exe` is read once off-loop
  (stripping the kernel's ` (deleted)` suffix via `executable_path`; a program run from memory,
  `/memfd:` with any name it chose, or a target that isn't a path, has none, so it's always
  asked as an unknown program and never restarts a locker), cached in
  `ClientState::executable` (`OnceLock`), and evaluated via `permissions::evaluate` against
  `[[capture-rule]]` rules (`rules::wildcard_match`, last match wins: `allow`, `ask`, `deny`); only
  when no rule matches or the match is `ask` do the in-memory session grants count (config is
  the sole persistent store), and a connection whose executable couldn't be read has its own
  (`client_grants`, through `permissions::decision`). A capture that would need the prompt while locked is
  denied at once. Unlisted clients open a modal
  prompt (`panel.rs`, `SceneModal::CapturePermission`, blocking `Pila::under` and `Scene::tears`,
  coalescing concurrent requests from the same executable, and queuing with `share_picker`,
  `color_pick`, and `app_shortcuts`; a queued prompt is decided again by the rules and grants as it
  comes up, `show_capture_permission`). Allow (`Enter`, gated by `permissions::ALLOW_DELAY` from
  when it's seen, `permissions::Arming`, shared with the share picker and the app-shortcuts panel,
  to prevent accidental confirmation; veiled until then, `panel::veil_until_armed`, redrawn as it
  ends by `Pila::redraw_when_armed`) grants for the session and proceeds
  after the panel closes so the prompt isn't captured; Deny (`Esc`) rejects and records
  `CapturePermissions::client_denials` for the connections that asked (`Shown::asked_by`) and are
  still there. A request given up (a client that times out its frame, and asks again when the
  user tries again) leaves the prompt up while one of them is connected, its answer for the next
  request: `close_abandoned_capture_prompt`, every iteration in `after_frames` after the deferred
  commits, closes it once none is (a disconnect with requests pending cancels them through the
  `destroyed` callbacks, but one after they were given up calls nothing; connected means in
  `with_all_clients`, which a client killed outside a dispatch has already left). Locking cancels prompts
  (`cancel_capture_permissions`) and denies pending asks. Live reload
  (`permissions_config_changed`) re-evaluates prompts (the queued ones before the one shown, whose
  closing brings up the next; a rule's Deny records no `client_denials`) and stops newly disallowed sessions
  (`stop_denied_captures`; enabling `enforce` mid-capture resolves executables via
  `Pila::read_client_executable` first).
- **Capture indicator** (`capture_indicator.rs`): Tracks all active captures—portal casts
  (`ScreenCasts::shares`), allowed `ext-image-copy-capture` sessions (`Captures::capturing`), and
  pending `wlr-screencopy` frames (`screencopy::frame_target`, coalescing full-output regions to
  output targets). Direct capturers are named from `ClientState::executable` (read off-loop via
  `Pila::read_client_executable` → `capturing_program_read`; PID until ready) and deduplicated (several
  sessions of one program on one target are one capture); across updates a capture is the same by
  `Capturer::same` (client, protocol, target; a window by its identifier, `Captured::same`, so one
  moved to another output or retitled is the same capture, its light following it). Ended captures stay listed for `HOLD` (1 s; a calloop timer
  at the first hold's end wakes the loop: it changes what's shown, it paces no frame) so brief screenshots appear; the most recent ended capture remains in
  `CaptureIndicator::last` for `captures` queries/events. `Pila::update_capture_indicator` runs in
  `after_frames` only when `dirty` or non-empty, emitting `captures` IPC events, updating
  `Pila::update_tray`, and redrawing (`defer_redraws`) outputs whose accent indicator light changed
  (`[capture] indicator`: `LIGHT` = 8 logical px in `Scene::capture_lights`, drawn by
  `render::screen_elements` even while locked, excluded from captures, and blocking `Scene::tears`;
  window captures light `window_output` or `output_for_new_window`). `pila msg --waybar captures`
  (`ipc_client.rs`) formats `captures` events as Waybar custom-module JSON.
- **Capture tray icon** (`tray.rs`): Exposes a `StatusNotifierItem` (`org.kde.StatusNotifierItem`,
  with menu via `com.canonical.dbusmenu`) while any capture is listed (`[capture] tray`
  disables it). `Pila::update_tray` sends snapshots of `CaptureIndicator::shown` to the `pila-tray`
  thread (started on first capture, using `Pila::session_bus_address`), which claims
  `org.kde.StatusNotifierItem-<pid>-1`, registers with `org.kde.StatusNotifierWatcher` (re-registering
  on `NameOwnerChanged` when a bar restarts), and releases the name when idle. Clicking Stop sends
  back to `Pila::stop_capture`: portal casts end via `Pila::stop_casts`; direct capturers have
  sessions stopped, screencopies failed, and their connection added to
  `CapturePermissions::stopped` so they cannot immediately restart until reconnecting; every
  approval goes through `approve_capture`, which refuses a stopped connection's request, so one
  already waiting (its executable being read, a prompt, a reload) isn't approved after Stop.
- **IPC** (`ipc.rs`, `ipc_client.rs`; public schema in `docs/IPC.md`): Non-blocking Unix stream
  socket on the event loop, active on all backends and unlinked on exit. A client of another user
  than root or Pila's (`SO_PEERCRED`, `peer_uid`) is turned away. Each wake does at most
  `READS_PER_WAKE` reads (4 KiB each) per client, none while requests read wait, and answers at
  most `REQUESTS_PER_WAKE` (`answer_some`, by a cursor, `pending` drained once): thousands in
  one write would hold the loop for a frame. The rest go from an idle callback with a
  `Pila::wake` ping (`continue_later`), after the loop's other sources; unread replies buffer in `Client::unread` on a write source
  and disconnect past `MAX_UNREAD` or `MAX_REQUEST` (slots capped at `MAX_CLIENTS`; a client's slot frees when its last source goes). Replies build
  dedicated public JSON on demand (separate from test `state_json`). While locked, `action`,
  `focus`, `close`, and `minimize` are refused except `Action::runs_while_locked` (monitor power
  and `switch-layout`). `subscribe` registers a `Weak` client in `Pila::ipc_events` and queues
  initial snapshots in `Client::after_answer`; one done sending (its read source gone at EOF) is
  kept alive by an `Interest::EMPTY` hangup watcher (`Client::hangup`, `watch_hangup`) until the
  peer closes its socket or a write fails, freeing its slot even if no subscribed event fires. A
  client can be ended (`disconnect`) from inside its own request, by an event that request sends:
  `answer_some` looks (`Client::gone`) after each. `Pila::send_ipc_events` (in
  `after_frames` after `refresh_toplevels`, or without a frame when `Pila::ipc_events_due` is set by e.g.
  `set_output_power`) diffs and emits full snapshots (windows, workspaces, outputs, and the layer
  surfaces drawn, `ipc_layers`: per output front to back in `layers::push_layer`'s order, those with a buffer, focused when a popup of theirs is), holding `grabbed_window` geometry at
  `Subscribers::settled` until drags end. Keyboard layouts check every loop iteration via
  `send_keyboard_events` (`keyboard_layouts_are`, reading `keyboard_layout.rs`; while a virtual
  keymap is active, the physical keyboard's names and layout, `saved_layout`, remain authoritative).
  `send_colors_event` (`ipc_colors`, `hex`) fires on `apply_config` color changes, and
  `send_switch_events` runs at the end of the loop iteration the switch changed in, frame or not
  (`after_frames`). `send_config_event` (`ipc_config`: `path`, `error`, `warnings`) fires when
  `reload_config` reads the file again, if whether it's in use or its warnings changed.
- **Settings app** (`settings/`, its own cargo workspace; how to work in it: `settings/CLAUDE.md`):
  `pila-settings`, GTK 4 and libadwaita, edits the config file Pila reads (`--config`'s,
  else `pila msg config`'s `path`, else the default one) in place, as `toml_edit` (`document.rs`:
  comments and order kept, arrays of tables reached by place, `document::at`). Each change is
  applied to the one `Config` of `store.rs` and saved `SAVE_AFTER` (0.4 s) after the last, on a
  thread: `save::save` writes a temporary file beside the config (its `include`s resolve the same),
  runs `pila --check-config` on it and renames it over the config only if Pila takes it; Pila's live
  reload then applies it, its notification replacing the one before (`notifications.rs`,
  `replaces_id`). What Pila refuses stays unsaved, with Pila's reason and an undo. Defaults are the
  example's, embedded (`document::EXAMPLE`); where a value comes from (`Source`) shows on its row:
  an included file by its name, the file itself by the button that goes back to the default. The
  Displays page reads the outputs as a wlr-output-management client (`outputs::watch`, a thread,
  snapshots to the main loop) and writes `[[output]]` sections named as Pila matches them
  (`Monitor::section_name`), positions from the layout's top-left (`from_origin`, as Pila places
  them); a risky change is kept only once confirmed (15 s). The Shortcuts page merges the bindings
  as Pila does (`bindings::effective`, with `bindings::same_keys` for spellings of the same keys)
  and writes the least it can (`bindings::Change`); taking keys, the window holds
  keyboard-shortcuts-inhibit, which Pila grants (all keys but `Action::escapes_inhibitor`'s). The
  Rules page starts a rule from the app id of a window open now (`pila msg windows`, `ipc::windows`)
  and lists the screen shares apps remembered (`ipc::screen_shares`, asked each time the group is
  shown; `ipc::forget_screen_share`): Pila's state, not the file's. The window opens at the size it
  was closed at (`window_size.rs`, in `$XDG_STATE_HOME/pila-settings/window.json`, written on
  close), else `window_size::DEFAULT`, either made to fit the smallest monitor (`Size::fit`). The
  search (`search.rs`, Ctrl+F) walks the pages' live widgets for each query, not the schema: the
  hand-built pages' rows (monitors, shortcuts, rules) are found too, by their titles as shown (so in
  the user's language), their group's and their own tooltip (a layout's "Variant"), case-folded and
  without accents; a query never holds a row a refill or a reload replaced, and a hit whose row went
  since is asked again. Picking one selects its page and focuses the row, which scrolls the page to
  it. Nothing in Pila depends on the app.
- **Maximize/fullscreen** (`fill.rs`): the state lives in the toplevel's *pending* xdg state
  (`fill_state` reads it). `set_fill_state` is the single entry point; it stores the pre-fill geometry in
  the window's user data (`RestoreGeometry`: its place and the size it was last asked for,
  pending, not the one it has drawn, which may still be a filled one) and restores it on exit, at a
  size within the window's limits as they are then (a minimum that grew meanwhile), moved back into
  the usable area if that made it larger (`within_area`); a window that
  started filled (no saved geometry) is restored to two thirds of its output, centered.
  With no output at all to fill, the state is kept (pending xdg state, X11's) with no size, and
  `fixup_windows` fills it once one comes.
  A client's request (`update_fill`) and a taskbar's (`toplevel_management.rs`) go through
  `request_fill_state`, which does nothing when asked for the state the window is in (GTK 4
  unsets fullscreen as a drag on its own title bar starts: `set_fill_state` would place a
  window that isn't filled); a client still gets its configure. Fullscreen on a given
  output still goes to `set_fill_state_on`, since that may move it to another output.
  Filling and snapping take the output the window overlaps most (`placement.rs`'s
  `output_geometry_for_window`, as `window_output` for the output it draws for), not the one under its middle, which may be
  none beside a shorter output. A window that can't change size (`fill::resizable`: its
  minimum size is its maximum, xdg's or X11's `WM_NORMAL_HINTS`; a maximum below the minimum
  is raised to it in one place, `fill::consistent_limits`, which `fill::size_limits` reads them through) isn't maximized (a request
  to is answered with the state it has) or snapped, from anywhere (`set_fill_state_on`,
  `request_fill_state`, `snap_window`, a drag's edge preview), and has no maximize button
  (minimize takes its place: `decoration::title_bar_part`) or resize border; fullscreen it
  still goes. A fullscreen window that stays smaller than its output (a game of a fixed size,
  or one that changes resolution) is centered on it (`fullscreen_location`, on each commit of a
  new size, `Pila::fullscreen_committed`, and on a refit; going fullscreen it waits at the
  output's corner, for the size it's asked to take, or its next commit at that size would reach
  onto the next output for a moment) over black, as xdg-shell
  asks: `fullscreen_backdrop` is the output's rect while the window doesn't cover it, drawn
  behind the window as part of it (`SceneWindow::black`, `Pila::fullscreen_black`; on screen
  only, not in an overview's preview), in its redraw rect (`window_visual_rect`), and hit as
  the window's (`Hit::Backdrop`): a click there focuses it and reaches nothing below, and no
  client surface gets the pointer. Such a window doesn't tear (`Scene::tears` wants its frame
  over the whole output).
- **Decorations** (`decoration.rs`): Pila prefers server-side and honors client requests
  (`handlers/xdg_shell.rs`), asked through xdg-decoration or KDE's
  `org_kde_kwin_server_decoration`, the only protocol GTK knows (its default mode, server-side,
  is what makes a GTK window without a header bar of its own draw none). Both keep one mode per
  window (`Pila::decoration_requested`); KDE's object is for a surface, which GTK 4 makes before the
  toplevel: the mode then waits in `ChosenDecoration` for the initial configure
  (`Pila::kde_decoration_mode`), and releasing the object forgets it. It's answered with the mode
  asked for even when a rule overrides it: GTK 3 asks again on any other answer, without end. A GTK
  window that wants no decorations at all (`gtk_window_set_decorated`) asks for server-side like
  any other, so it gets the bar, as on KDE's own compositor; a rule takes it off. Clients that bind
  neither (weston's) draw their own, and get Pila's bar too only by a `title-bar = true` rule. A decorated window's
  `Space` location is still its geometry origin; the title bar (`TITLE_BAR_HEIGHT`) sits
  above it and an invisible resize border surrounds both. At a fractional scale the bar is drawn down
  to the pixel its window starts at (`decoration::physical_bar_height`, which
  `rounded::physical_frame` takes too, for the rounded shape and the blur): its height rounded by
  itself leaves a row of what's behind between them at some positions. Such a window (by the pending mode,
  `layout_offset`) is resized no narrower than the bar's buttons and the title's padding, nor
  lower than the bar (`decoration::min_size`, in `fill::within_limits`, which every resize goes
  through): the buttons would be drawn left of it, and minimize couldn't be clicked.
  Which buttons a bar has, and at which end, is `button-layout` (`decoration::ButtonLayout`,
  `Copy`, given to the scene's `SceneTitleBar` and to `title_bar_part`): `decoration::cells` places
  them for drawing and hit testing alike (a window that can't change size has no maximize, and
  the others at its end close up), the title is centered clear of both ends (`title_x`), and a
  button at either end is cut by the bar's rounded corner there (`Corner`).
  Hit testing goes through `Pila::under` (`scene.rs`), which for a window returns a `Hit` (client
  surface or `Decoration`) front to back; `surface_under` (pointer focus) ignores
  decorations. Layout (placement, maximize) uses the *pending* decoration mode via
  `layout_offset`; drawing and hit testing use the *committed* state (`has_title_bar`).
  Bar textures (buttons, title) are per-window `MemoryRenderBuffer`s cached by a key and
  re-rendered only when it changes, one set per buffer scale (`TitleBarBuffers::scaled`, the
  last few used: drawing a window on an output of another scale leaves the others' alone); they can't be shared between windows (element ids must
  be unique per frame). A window keeps a few looks of each (`variant`: a button focused,
  unfocused, hovered and pressed, the title focused and unfocused), so focus going back and forth
  (Mod+Tab) rasterizes nothing again. A title that fit whole is kept for any room it still fits in
  (`TitleTexture::shows`): a resize changes the room every frame, and it would be shaped and
  uploaded again each time. Titles come from `text.rs` (cosmic-text), in the system's sans-serif
  at `text::FONT_SIZE`: fonts load on a
  background thread at startup, which makes sans-serif the family `fc-match sans-serif` names
  (`text::follow_fontconfig`; cosmic-text's own is Open Sans, installed or not), the one the
  tools and GTK draw in, and until then `render_title` returns `None` and bars draw
  without text; once loaded (and warmed up: common characters shaped and rasterized on that
  thread, `text::init`) a ping asks for a redraw (`main.rs`) and the panels shown meanwhile draw
  their text (`Pila::draw_panels_text`). The tests hold the loaded fonts back with
  `PILA_HEADLESS_HOLD_FONTS=1` until the control socket's `fonts_release`
  (`text::release_held`), to open panels before them. With no fonts at all (CI's system,
  or `PILA_HEADLESS_NO_FONTS=1` for the tests; both variables read on the headless backend
  alone, `init`'s `tests`) `text::unavailable` is set and the ping asks for
  nothing but to hide a shortcuts panel shown meanwhile, which isn't shown then: it's all text.
  On the loop `render_title` never waits for the fonts: while a thread has them (a panel's text,
  `text::measure`, maybe loading a fallback font from disk) it returns `None` (a title bar keeps
  its last texture that fits) and, once that thread lets them go (`with_thread_fonts`), a ping asks for a
  redraw of every output (`text::on_fonts_free`, `main.rs`).
  The title texture is at most `MAX_TITLE_WIDTH` (8192 px) wide, however wide
  the window, and `render_with` returns `None` on sizes that overflow.
- **Rounded corners** (`rounded.rs`, `corner-radius`, default 8, and `rounded-corners`, `"top"`
  by default as GTK rounds its own windows, or `"all"`: `rounded::Corners`, whose `radii` gives
  each corner's radius, top-left first, to every shader through a vec4): `Pila::scene` gives each
  window a `Rounding` (geometry plus title bar; none when it fills its output, `Pila::fills_output`:
  fullscreen, or maximized without `gaps`; the global
  radius not for a client that draws its own shadow, `bbox` past its geometry, as for shadows,
  since it draws its own corners: a rule's radius still applies; a blur behind it still gets
  the configured radius, on all four corners whatever `rounded-corners` says (such an app,
  libadwaita's, rounds them all), `SceneWindow::backdrop_rounding`, as the corners it leaves
  clear would show a square backdrop; radius
  at most half the shorter side and, with a bar, its height). `render::single_window_elements`
  then builds the window's elements itself (`window_tree_elements`: popups first and unclipped, as
  `Window::render_elements` does, and an X11 window's own opacity, `render::own_opacity`, as
  Smithay's `X11Surface::render_elements` does) and wraps its own surface elements that reach into a
  corner in `RoundedSurface` (`rounded::clip_surfaces`), whose `draw` overrides the default texture program with one
  that fades out the corner (`input_to_geo` inverts Smithay's `build_texture_mat`, so
  keep it in step with Smithay). Elements away from the corners stay plain (direct
  scanout). Content outside the geometry (CSD shadows) is not clipped. Opaque regions
  lose the corner squares. The bar background, bell flash and snap preview are
  `RoundedSolid` (pixel shader over a `SolidColorBuffer`'s element; the bar always its top
  corners, the flash and the preview the window's); a button at either end
  of the bar is rasterized with that corner cut (`decoration.rs`'s `Corner`). `ShapeDamage` (draws nothing, in front of the window)
  damages a window whose shape changed without a commit (e.g. a reload). Shaders are
  compiled once per EGL context; on failure corners stay square.
- **Shadows** (`rounded.rs`, `[shadow]`, on by default): `Pila::scene_window` gives a window a
  `Shadow` (`SceneWindow::shadow`) from its frame and corners, stronger if it's focused. None
  for a window that fills its output (`Pila::fills_output`: fullscreen, or maximized without
  `gaps`) or an override-redirect one, or for one whose `bbox` goes
  past its geometry (the client draws its own), unless a rule's `shadow` says otherwise.
  `ShadowElement` is a pixel shader from the distance to the frame: no texture and no pass of
  its own, and clear inside the frame, so it doesn't show through a translucent window or get
  into its blur. It comes last in `single_window_elements`, so it's behind the window's backdrop
  and in the backdrop of what's in front. `content_rect` includes it: textures of animations
  and snapshots hold it. Its id and commit are in the window's user data, and the commit only
  changes with its look (`ShadowState`): moving is the damage tracker's job, and a frame only
  draws it where something over or under it changed. Never opaque, and out of hit testing.
- **App icons** (`app_icons.rs`, `icon` in `button-layout`, `icon-theme`): the icon has a cell of
  the title bar (`Cell::Icon`), square, so that it's as far from the bar's end as from its top;
  it's no part to hit: `title_bar_part` says
  `Drag` there. A bar narrower than `MIN_WIDTH_WITH_ICON` has none, so `decoration::min_size` stays
  the buttons'. `Pila::window_icon`, called as the scene is built and only if the layout has the
  icon, compares what the window's icon depends on (`Wanted`: the client's name and pixels, the app
  id, the theme) with the last lookup's, and starts another off the loop (`Pila::off_loop`) if it
  changed: one at a time per window, the icon before shown until it ends, which asks for a redraw
  (it then looks up what changed meanwhile). In order: the client's name in the theme, its pixels,
  its desktop entry's `Icon` (`desktop_entry::app_icon`: by app id, else by the file's name in
  another case or `StartupWMClass`), an icon named as the app id, `application-x-executable`. A
  name an app gives is a file's name, never a path (`desktop_entry::is_file_name`). Icons are SVG
  (`resvg`, reading no other file) or PNG, kept as one square of at most 64 pixels and averaged
  down to each scale's size (`AppIcon::scaled`), a texture per window and scale as the bar's others.
  A client's pixels (xdg-toplevel-icon-v1) are copied as it sets them, from the one buffer that
  suits best and up to 512 pixels a side, since it may destroy them then; `ClientIcon` holds them
  double-buffered.
- **Colors** (`config/look.rs`, `[colors]`, `config::Colors`, premultiplied): `Scene::colors` for the clear color,
  `SceneTitleBar::colors` for the bar. Rasterized buttons and titles are keyed by their colors,
  so a reload redraws them. The bar stays opaque, which `SceneWindow::covers` counts on.
- **Resize** (`grabs/resize_grab.rs`) uses per-surface `ResizeSurfaceState` in the surface data map;
  `Pila::finish_resize_commit` (called from `CompositorHandler::commit`) repositions the
  window when resizing from the top/left edges once the client commits the new size, and only
  while the window is still where the grab left it (`placed_at`): a fill or a move in between
  placed it on its own, and the adjustment would shift it off that place. After the grab ends,
  every commit is adjusted (`placed_at` following it) until one has acked the configure the
  resize ended with (`WaitingForLastCommit`'s `last`, against the commit's `last_acked`): a
  frame at the size before (an app animating) would otherwise take the adjustment, and the last
  size would grow from the top left. A toplevel its app unmapped during the resize gets no
  configure as the grab ends, and its state goes back to `Idle`: mapped again, it isn't placed by
  that resize. Nor is one filled, snapped or unsnapped before the grab ended (`Drag::Taken`): it
  keeps the size and place that gave it.
