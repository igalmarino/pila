# IPC

`pila msg` queries a running Pila instance for windows, layer surfaces, monitors, workspaces,
keyboard layouts, colors, and whether the config file is in use, and runs compositor actions. External programs can also talk directly to the underlying
Unix socket.

## `pila msg`

```
pila msg [--json] windows                    List all windows across all workspaces
pila msg [--json] layers                     List the layer surfaces shown (bars, launchers, ...)
pila msg [--json] outputs                    List enabled monitors
pila msg [--json] workspaces                 List workspaces
pila msg [--json] keyboard                   List keyboard layouts and the active one
pila msg [--json] colors                     Show current [colors] values
pila msg [--json] config                     Show whether the config file is in use, and its warnings
pila msg [--json] switch                     Show active Mod+Tab switcher state
pila msg [--json] focused                    Show the focused window
pila msg [--json] version                    Show Pila's version
pila msg [--json] subscribe [EVENTS]         Stream events as they happen until Pila exits
pila msg action <action>                     Run an action (same syntax as [bindings])
pila msg focus <id>                          Focus a window on any workspace
pila msg close <id>                          Ask a window to close
pila msg minimize <id>                       Minimize a window (use focus to restore it)
pila msg [--json] screen-shares              List remembered app screen shares
pila msg forget-screen-share <id>|all        Forget one remembered screen share, or all of them
pila msg [--json] idle-inhibitors            List apps currently keeping the screen awake
pila msg [--json] captures                   List active screen captures and the most recent one
pila msg --waybar captures                   Stream active captures as a Waybar custom module
```

Examples:

```bash
pila msg action workspace 2
pila msg --json windows | jq
pila msg --json subscribe workspaces
```

Without `--json`, output is formatted for human reading and may change between releases. Scripts
should always pass `--json`.

**Exit codes:**
- `0`: success
- `1`: Pila refused the request (reason printed to stderr)
- `2`: invalid command-line arguments
- `3`: could not connect to Pila, or (`subscribe`) lost it without the connection being closed

## The socket

Pila listens on a Unix stream socket accessible only to your user (mode `0600`); a client running
as another user (root aside) is disconnected at once. Programs launched
by Pila receive the path in `PILA_SOCKET`. Login sessions also export `PILA_SOCKET` to the D-Bus
session bus (and `systemd --user` when present) so user services can find it. Otherwise, the path
is `$XDG_RUNTIME_DIR/pila-<WAYLAND_DISPLAY>.sock`.

The protocol is newline-delimited JSON: each request is one line of JSON and receives one JSON
response line in order. A single connection can send multiple requests.

```
→ {"request": "action", "action": "workspace 2"}
← {"ok": true}
→ {"request": "nothing"}
← {"ok": false, "error": "unknown request \"nothing\""}
```

**Limits:** Requests are capped at 64 KiB, up to 32 concurrent clients are accepted, and clients
that leave more than 1 MiB of unread responses buffered are disconnected.

## Stability guarantees

Query responses include a `protocol` integer (currently `4`). New requests and fields may be added
at any time, so clients should ignore unknown fields. Removing a request or a field, or changing its
meaning, will increment `protocol` (each in `CHANGELOG.md`, with how to adapt). `protocol` 2 removed `capture-permissions` and `forget-capture-permission`; 3 renamed `screen-shares`' `shares` to `target`, as in `captures`; 4 renamed a capture's `protocol` to `source`, as in `idle-inhibitors`, a workspace's `windows` to `window_count`, and the colors `icon` and `icon_inactive` to `text` and `text_inactive`. Available actions match those documented in `config.example.toml`.

## Requests

| `request` | Parameters | Response fields (besides `ok`) |
|---|---|---|
| `version` | — | `protocol`, `version` |
| `windows` | — | `protocol`, `windows` (mapped windows back to front, followed by minimized and other-workspace windows) |
| `layers` | — | `protocol`, `layers` (layer surfaces shown, monitor by monitor, front to back) |
| `outputs` | — | `protocol`, `outputs` |
| `workspaces` | — | `protocol`, `workspaces` |
| `keyboard` | — | `protocol`, `layouts` |
| `colors` | — | `protocol`, `colors` |
| `config` | — | `protocol`, `config` |
| `switch` | — | `protocol`, `switch` (active window-switch state, or `null`) |
| `focused` | — | `protocol`, `window` (focused window object, or `null`) |
| `subscribe` | `events`: array of `windows`, `workspaces`, `outputs`, `keyboard`, `colors`, `switch`, `captures`, `config`, `layers` (all of them when left out; an empty array is refused; one named again counts once) | `protocol`, followed by event lines (see below) |
| `action` | `action`: string, as in `[bindings]` | — |
| `focus` | `id` | — |
| `close` | `id` | — |
| `minimize` | `id` | — (succeeds even if already minimized; `focus` restores it) |
| `screen-shares` | — | `protocol`, `screen_shares` |
| `forget-screen-share` | `id`, or `all`: `true` | With `all`, `forgotten` (count). Fails for an unknown `id`, or if called before Pila has finished loading saved shares at portal startup |
| `idle-inhibitors` | — | `protocol`, `idle_inhibitors` |
| `captures` | — | `protocol`, `captures`, `last` |

While the session is locked, `action`, `focus`, `close`, and `minimize` are refused (including
`quit`). Read-only queries continue to work, as does `forget-screen-share` (since it only revokes access). The only actions allowed while locked
are `power-off-monitors`, `power-on-monitors`, and `switch-layout`, so idle daemons can turn off
monitors after locking and lock screens can switch keyboard layouts. Note that `spawn` actions run
commands as your user, which any process running under your account can already do.

### Object schemas

**Window:**
- `id`: string unique for the window's lifetime (matches `ext-foreign-toplevel-list`)
- `app_id`, `title`: strings set by the application (may contain arbitrary characters, including
  terminal escapes; plain-text `pila msg` output replaces control characters, and `--json` escapes
  DEL and C1 control characters as `\u` sequences in addition to JSON's standard escaping below
  U+0020)
- `workspace`: 1-based workspace index
- `output`: monitor name, or `null` if off-screen
- `focused`: boolean
- `x`, `y`, `width`, `height`: logical pixels excluding the title bar (for off-screen windows, the
  geometry they will restore to)
- `minimized`, `maximized`, `fullscreen`, `always_on_top`, `all_workspaces`, `urgent`,
  `not_responding` (its app didn't answer a ping within 5 s), `x11`: booleans
- `snapped`: `"left"`, `"right"`, `"top"`, `"bottom"`, `"top-left"`, `"top-right"`,
  `"bottom-left"`, `"bottom-right"`, or `null`

**Layer surface** (a bar, launcher, notification, wallpaper or shell panel of wlr-layer-shell):
- `namespace`: string set by the application, which `[[layer-rule]]` matches (escaped as a
  window's `title` is)
- `layer`: `"overlay"`, `"top"`, `"bottom"`, or `"background"`
- `output`: monitor name
- `x`, `y`, `width`, `height`: logical pixels, in the same space as windows and outputs
- `exclusive_zone`: the room it reserves at its edge (`0`: none, keeping out of others' room;
  `-1`: none, drawn over others' room too)
- `keyboard_interactivity`: `"none"`, `"exclusive"` (takes all keyboard input while shown, as a
  launcher does), or `"on-demand"` (gets it when clicked)
- `focused`: `true` if it has the keyboard focus, or one of its popups (a bar's menu) has it

Only surfaces that are shown (that have drawn something) are listed: for each monitor, from front
(Overlay) to back (Background), and within a layer in the order they're drawn, the newest in front.
A surface that has drawn is listed even while something hides it: a fullscreen window over a Top
one, or the lock screen over all of them.

**Output:**
- `name`, `make`, `model`: strings
- `x`, `y`, `width`, `height`: logical pixels
- `refresh`: refresh rate in mHz, or `null`
- `scale`: number
- `transform`: same values as `[[output]]`
- `focused`: `true` if the pointer is on this monitor
- `power`: `true` if the display is powered on (`false` after `power-off-monitors` or `wlopm`)

Only enabled monitors are included (monitors with `enabled = false` or disabled via output
management are omitted). Powered-off monitors remain listed with `"power": false`.

**Workspace:**
- `index`: 1-based index
- `active`: boolean
- `window_count`: how many windows it has, including minimized windows (a window on all
  workspaces counts toward the active workspace)

**Keyboard layout:**
- `index`: 1-based index matching the order in `[keyboard]` `layout`
- `name`: XKB layout name (for example, `"English (US)"`)
- `active`: boolean

Even while a virtual keyboard (`wtype` or an on-screen keyboard) temporarily uses its own keymap,
these entries still reflect the physical keyboard. Use `switch-layout <n|next|prev>` to change the
active layout.

**Colors:**
An object containing every `[colors]` key with underscores instead of hyphens (`bar`,
`bar_inactive`, `bar_urgent`, `text`, `text_inactive`, `hover`, `hover_icon`, `close_hover`,
`close_hover_icon`, `background`, `snap_preview`), formatted as `#rrggbb` (or `#rrggbbaa` when
translucent). Values reflect the active config, falling back to defaults for omitted keys. Useful
for bars or launchers that want to match Pila's theme.

**Config (`config`):**
Which file Pila reads and whether it's the one in use, for a bar to show a broken config without
depending on a notification daemon, and for a settings app to edit the file in use:
- `path`: the config file Pila reads (`--config`'s, else the default one), or `null` when Pila has
  no config path (no config directory) or its path isn't UTF-8.
- `error`: why the file isn't in use, or `null` if it is. A file that couldn't be read at startup leaves Pila on
  the defaults; one that couldn't be reloaded leaves the running config in use. Both stay until the
  file is read again successfully.
- `warnings`: array of the in-use config's warnings (mistakes Pila can tell but that don't stop it
  from being read, such as an `[[output]]` named twice).

**Window switch (`switch`):**
While `Mod+Tab`, `Alt+Tab`, or a window-switching swipe is active, an object with:
- `windows`: array of window IDs in most-recently-used order (including minimized windows)
- `selected`: ID of the currently highlighted window
- `output`: name of the monitor the pointer was on when switching started, or `null`

Returns `null` when no window switch is in progress. Pila handles the switching logic and renders
its own switcher UI; this field exists for external tools that also want to display switcher state.
Sending a `focus` request ends the active switch on that window.

**Screen share (`screen-shares`):**
A remembered screen share that an app can reuse without reopening the picker (see *Screenshots and
screen sharing* in [MANUAL.md](MANUAL.md)), sorted by app name:
- `id`: grant identifier passed to `forget-screen-share` (treat as secret; shared only with the
  portal)
- `app`: display name shown in the picker
- `app_id`: portal application ID (empty if not provided by the portal)
- `target`: target object with `kind` set to:
  - `"output"`, with `output` (monitor name)
  - `"region"`, with `output`, `x`, `y`, `width`, `height` (logical pixels relative to the
    monitor's top-left corner)
  - `"window"`, with `app_id` and `title`
- `persistent`: `true` if saved to disk until revoked, or `false` if kept only while the app runs

**Idle inhibitor (`idle-inhibitors`):**
An app or surface currently preventing idle timeouts (`swayidle` will neither lock nor power off
monitors). Entries are ordered with D-Bus inhibitors first (in request order), followed by visible
Wayland windows and layer surfaces sorted by `app`. Inhibitors are still listed while the session is
locked, even though they have no effect during lock.
- `source`: `"dbus"` (`org.freedesktop.ScreenSaver.Inhibit`) or `"wayland"` (`idle-inhibit`)
- `app`: application name reported over D-Bus, or the Wayland window's `app_id` / layer surface's
  `namespace`
- `reason`: human-readable reason string for `"dbus"`, or `null` for `"wayland"`

**Capture (`captures`):**
A program currently capturing the screen—or one that finished less than a second ago, so one-shot
screenshots still show up briefly. Active captures come first (portal shares, then direct captures),
then those that ended less than a second ago; a program capturing multiple targets appears once per target.
- `app`: picker display name for `"portal"`, or executable name for direct captures (shown as
  `process <pid>` until Pila finishes reading `/proc/<pid>/exe`)
- `source`: how it captures: `"portal"`, `"ext-image-copy-capture"`, or `"wlr-screencopy"`
- `target`: target object with `kind` set to:
  - `"output"`, with `output` (monitor name)
  - `"region"`, with `output`, `x`, `y`, `width`, `height` (logical pixels relative to the
    monitor's top-left corner)
  - `"window"`, with `id` (same as in `windows`), `app_id`, and `output` (monitor name, or `null`)

`last` holds the most recently ended capture in the same format plus `ended` (Unix timestamp in
seconds), or `null` if no capture has ended yet. Only the single most recent capture is kept in
memory, allowing brief screenshots to be identified after they finish.

`pila msg --waybar captures` subscribes to `captures` and prints a JSON line suitable for a Waybar
custom module (`"return-type": "json"`) initially and on every change:
- `text`: empty when nothing is capturing (hiding the module), or `● <app>` (one app) / `● <n>` (`<n>` distinct apps)
- `tooltip`: one line per active capture
- `class`: `"capturing"` or `"idle"`

## Events

After a `subscribe` request succeeds, Pila immediately sends one snapshot event for each subscribed
category, followed by a new event whenever that category changes:

```
→ {"request": "subscribe", "events": ["workspaces"]}
← {"ok": true, "protocol": 4}
← {"event": "workspaces", "workspaces": [{"index": 1, "active": true, "window_count": 0}, ...]}
← {"event": "workspaces", "workspaces": [{"index": 1, "active": false, ...}, {"index": 2, "active": true, ...}, ...]}
```

Each event carries the full current state in the same shape as the matching query (`layers`
events carry `layers`, `keyboard`
events carry `layouts`, `colors` events carry `colors`, `switch` events carry `switch` or
`null`, `captures` events carry `captures` and `last`, and `config` events carry `config`), so subscribers can simply replace their cached
state.

Timing details:
- `switch` events fire immediately on each step.
- `colors` events fire when a reloaded configuration changes colors.
- `config` events fire when the config file is read again and whether it's in use, or its
  warnings, changed.
- `captures` events fire as soon as a capture starts or a program's name is read, and a second
  after a capture ends.
- While a window is being dragged or resized with the pointer (for example by its title bar, by
  an edge, with `Mod`, or carried by an app's drag, such as a browser window dragged by its tab),
  events keep its pre-drag `x`, `y`, `width`, and `height` and emit a single update when the drag
  ends (avoiding per-frame chatter). A window that opens during the drag, such as a tab dragged
  out of a browser, is held where it first appeared.
  Querying `windows` directly still returns the live coordinates.
- Most events are sent once changes settle on screen (matching when taskbars are notified);
  `keyboard` events fire immediately, and monitor power events fire even when all monitors are off.

A subscribed connection can still send regular requests (responses carry `ok`, while events carry
`event`). Calling `subscribe` again replaces the active event filter. Subscribers that let more
than 1 MiB of events pile up unread are disconnected.
