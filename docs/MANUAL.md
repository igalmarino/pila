<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/igalmarino/pila/main/docs/logo/pila-logo-dark.svg">
    <img src="https://raw.githubusercontent.com/igalmarino/pila/main/docs/logo/pila-logo.svg" alt="Pila" width="420">
  </picture>
</p>

# Pila user manual

Pila is a stacking Wayland compositor: windows float, overlap, and move freely, just like on a
traditional desktop. Pila handles windows, title bars, shadows, the window switcher, the overview,
monitors, and input devices. Everything else (the bar, launcher, notifications, wallpaper, and lock
screen) is handled by separate Wayland programs (`waybar`, `fuzzel`, `mako`, `swaybg`, `swayidle`,
and `swaylock` by default when installed). The `pila-desktop` package installs all of these
together with Pila's [settings app](#the-settings-app), while `pila` installs only the compositor.
Full layer-shell desktop shells work too, and [Noctalia](#building-your-desktop) has a preset of its
own.

This manual covers daily usage and configuration. For a full list of options, see
[`config.example.toml`](https://github.com/igalmarino/pila/blob/main/config.example.toml) (also
installed in `/usr/share/doc/pila` by distro packages). For CLI flags, run `man pila`. For
installation instructions, see
[INSTALL.md](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md).

- [Starting and leaving Pila](#starting-and-leaving-pila)
- [The Mod key and default bindings](#the-mod-key-and-default-bindings)
- [Windows](#windows)
- [Looks](#looks)
- [Workspaces](#workspaces)
- [Monitors](#monitors)
- [Keyboard, mouse, and touchpad](#keyboard-mouse-and-touchpad)
- [Input methods (Chinese, Japanese, Korean, ...)](#input-methods-chinese-japanese-korean-)
- [Language](#language)
- [The configuration file](#the-configuration-file)
- [The settings app](#the-settings-app)
- [Building your desktop](#building-your-desktop)
- [Screenshots and screen sharing](#screenshots-and-screen-sharing)
- [Portals, polkit, and the keyring](#portals-polkit-and-the-keyring)
- [Locking the screen and idling](#locking-the-screen-and-idling)
- [Games and X11 apps](#games-and-x11-apps)
- [Window and layer rules](#window-and-layer-rules)
- [Scripting with `pila msg`](#scripting-with-pila-msg)
- [Troubleshooting](#troubleshooting)

## Starting and leaving Pila

- **From your display manager:** Choose *Pila* in the session menu (on GDM, click the gear icon on
  the password screen). This is the standard way to run Pila.
- **From a TTY:** Log in on a virtual console and run `pila-session`. This starts Pila the same way
  a login manager does and writes logs to `~/.local/state/pila/pila.log`.
- **Nested:** Run `pila` from inside another desktop to open it in a normal window. Nothing else on
  your system changes, making it a safe way to test config edits. In nested mode, Mod defaults to
  **Alt** (so your host desktop keeps Super), and the host desktop remains in charge of your mouse,
  touchpad, and monitor settings.

At startup, Pila runs the commands in `autostart` (by default: wallpaper, `waybar`, `mako`, and
`swayidle`). No terminal opens automatically; press `Mod+Return` whenever you want one. On the very
first run, when Pila creates your default config file, it displays a short welcome overlay with
essential shortcuts (terminal, launcher, window switching, close, and quit). Any key press or click
dismisses it, and if you press a bound shortcut like `Mod+Return`, the shortcut still runs. Press
**Mod+Shift+/** (`Mod+?`) at any time to open a cheatsheet of the common shortcuts, with
the keys you have them bound to.

**One program only (a kiosk, a greeter):** `pila -c CMD` runs `CMD` after your config file's
`autostart` (an idle daemon to turn the monitors off, say); a file that leaves `autostart` out, or
keeps the example's list as it is (this release's or an earlier one's: a file Pila wrote), runs
`CMD` alone, without the default list. Add `--quit-with-command` and Pila quits when `CMD` exits, with its exit status (128 plus the signal
number if a signal ended it; 127 if it can't start), as a login manager's greeter session or a
kiosk script expects.
Without it, Pila keeps running after `CMD` ends. A `[[window-rule]]` can open it maximized or
fullscreen and without a title bar; an app that sets no app ID is matched with `app-id = ""`.

**Under systemd:** `pila-session` starts Pila as the user service `pila.service`, tied to
`graphical-session.target` just like GNOME and KDE. Once Pila is ready, systemd starts your enabled
graphical user services (`WantedBy=graphical-session.target`) along with XDG autostart entries from
`~/.config/autostart` and `/etc/xdg/autostart` (respecting `OnlyShowIn`), and stops them when Pila
exits. Avoid listing the same program in both XDG autostart and Pila's `autostart`, or it will
launch twice. Under systemd, logs are also available via `journalctl -t pila -b`, and starting
a second Pila session while one is running is prevented. Set `PILA_NO_SYSTEMD=1` to run Pila
directly instead of through systemd, matching non-systemd behavior.

**Exiting:** Press **Mod+Shift+E** to quit Pila and return to the display manager or TTY. A
confirmation dialog opens first (press Enter, press `Mod+Shift+E` again, or click **Quit** to exit;
press Escape or click **Cancel** to stay). To quit immediately without asking, bind `quit` instead
of `confirm-quit`, or run `pila msg action quit`. If the screen ever freezes, press
**Ctrl+Alt+F1** through **F12** to switch to another TTY, log in, and run `pkill pila`.

## The Mod key and default bindings

Most shortcuts use the **Mod** key, which defaults to **Super** (the Windows/Command key) on a TTY
or login session, and **Alt** when running nested. Set `mod` in your config to `super`, `alt`, or
`ctrl` to override this.

| Keys | Action |
|---|---|
| `Mod+Return` | Open a terminal (`terminal`, or auto-detect `kitty`, `foot`, `alacritty`, etc.) |
| `Mod+D` | Open the launcher (`launcher`, default `fuzzel`) |
| `Mod` | Tap and release alone (with no other key, click, scroll, or gesture) to open the launcher |
| `Mod+Tab`, `Mod+J` | Switch to the previously focused window; hold `Mod` and tap again to step further back |
| `Mod+Shift+Tab` | Switch windows in reverse order |
| `Alt+Tab`, `Alt+Shift+Tab` | Same as `Mod+Tab` / `Mod+Shift+Tab`, regardless of what `mod` is set to |
| `Mod+W` | Toggle the overview (spreads workspace windows out; select with clicks or arrow keys + Enter; type to filter; Escape closes) |
| `Mod+M` | Toggle maximize |
| `Mod+N` | Minimize the focused window |
| `Mod+F` | Toggle fullscreen |
| `Mod+Left`, `Mod+Right` | Snap to the left or right half (or move a quarter-snapped window to the adjacent quarter); pressing again toward the same edge restores |
| `Mod+Up` | Maximize a floating window or top quarter; snap a half to its top quarter; expand a bottom quarter back to a half |
| `Mod+Down` | Restore a maximized window or bottom quarter; snap a half to its bottom quarter; expand a top quarter back to a half |
| `Mod+Shift+Left`, `Mod+Shift+Right`, `Mod+Shift+Up`, `Mod+Shift+Down` | Move the focused window by 40 px |
| `Mod+Ctrl+Right`, `Mod+Ctrl+Down` | Grow window width / height |
| `Mod+Ctrl+Left`, `Mod+Ctrl+Up` | Shrink window width / height |
| `Mod+C` | Center the focused window |
| `Mod+T` | Toggle always-on-top |
| `Mod+P` | Toggle visible on all workspaces (sticky) |
| `Mod+H` | Minimize all windows on the current workspace (show desktop); press again to restore |
| `Mod+L` | Lock the screen (requires `swaylock`) |
| `Mod+O` | Move pointer and focus to the next monitor |
| `Mod+Shift+O` | Move the focused window to the next monitor |
| `Mod+1` to `Mod+9` | Switch to workspace 1–9 (as many as `workspaces`: 4 by default) |
| `Mod+Shift+1` to `Mod+Shift+9` | Move the focused window to workspace 1–9 (likewise) |
| `Mod+Page_Down`, `Mod+Page_Up` | Next / previous workspace |
| `Mod+Shift+Page_Down`, `Mod+Shift+Page_Up` | Move the focused window to the next / previous workspace |
| `Mod+WheelScrollDown`, `Mod+WheelScrollUp` | Next / previous workspace with the mouse wheel (cooldown prevents overshooting on fast spins) |
| `Mod+Shift+WheelScrollDown`, `Mod+Shift+WheelScrollUp` | Move the focused window to the next / previous workspace |
| `Mod+Shift+S` | Capture a selected screen region to the clipboard (requires `grim`, `slurp`, `wl-clipboard`) |
| `Mod+Ctrl+S` | Save a screenshot of the monitor under the pointer to `~/Pictures` (requires `grim`) |
| `XF86AudioRaiseVolume`, `XF86AudioLowerVolume` | Adjust volume ±5% (capped at 100%, repeats while held; requires `wpctl`) |
| `XF86AudioMute`, `XF86AudioMicMute` | Toggle speaker or microphone mute (requires `wpctl`) |
| `XF86MonBrightnessUp`, `XF86MonBrightnessDown` | Adjust screen brightness ±5% (repeats while held, won't turn backlight completely off; requires `brightnessctl`) |
| `XF86AudioPlay`, `XF86AudioPause`, `XF86AudioNext`, `XF86AudioPrev`, `XF86AudioStop` | Control media playback (requires `playerctl`) |
| `Mod+Shift+Q`, `Alt+F4` | Close the focused window (`Alt+F4` regardless of what `mod` is set to) |
| `Alt+space` | Open the focused window's menu (`window-menu`), regardless of what `mod` is set to |
| `Mod+Shift+E` | Quit Pila, after asking (`confirm-quit`; `quit` doesn't ask) |
| `Mod+Shift+slash` | `Mod+?`: toggle the shortcuts cheatsheet (any key or click dismisses it) |
| `Mod+Escape` | Take Pila's keys back from a window that inhibits shortcuts (a VM, a remote desktop), or give them back to it (`toggle-shortcuts-inhibit`) |
| `Mod` + left drag | Move a window from anywhere inside it |
| `Mod` + right drag | Resize a window from its nearest corner |
| `Ctrl+Alt+F1` to `F12` | Switch to another virtual terminal (bare metal only) |

**Volume, brightness, and media keys:** By default these call `wpctl` (PipeWire/WirePlumber),
`brightnessctl`, and `playerctl`. If a tool isn't installed, the key does nothing and Pila shows a
one-time notification telling you which program is missing. On PulseAudio, rebind the volume keys to
`pactl`. Pila doesn't draw an on-screen volume/brightness indicator itself; if you want one, rebind
the keys to a tool like `swayosd` (e.g., `swayosd-client --output-volume raise`).

Every binding except the two `Mod` drags (which follow the `mod` option) and VT switching can be
rebound or disabled under `[bindings]` (see [The configuration file](#the-configuration-file)).
Touchpad gestures are covered in [Keyboard, mouse, and touchpad](#keyboard-mouse-and-touchpad).

## Windows

**Mouse controls.** Apps that accept server-side decorations get a Pila title bar with minimize,
maximize, and close buttons (no maximize button, nor resize edges, on a window of a fixed size,
such as some dialogs: those can't be maximized or snapped either). Drag the title bar to move, double-click it to maximize or restore,
middle-click it to send the window behind the others (the focus goes to the window below,
not to an always-on-top one), and drag any edge or corner to resize. Press
Escape during a move or resize to cancel and put the window back where it was. Apps that draw their
own title bars (most GNOME apps, browsers) keep their native behavior. `Mod` + left drag moves any window
from anywhere inside it, and `Mod` + right drag resizes from the nearest corner. Dragged by its title bar, a
window stops below the top of the screen (or a top bar), where the title bar can be grabbed again; with
`Mod` it goes past any edge. Right-clicking any
title bar (Pila's or an app's own), or pressing `Alt+space`, opens the window menu (minimize,
maximize, always on top, all workspaces, force close, close); navigate it with Up/Down/Enter and
close it with Escape or by clicking outside.

**Tabs dragged out.** In apps that use the `xdg-toplevel-drag` protocol (such as browsers), a tab
dragged out of its window becomes a window of its own that follows the pointer, and drops back
into a window under it; a window dragged by its only tab moves the same way.

**Snapping.** Drag a window to the left or right screen edge to snap it to that half; along those
edges, the top or bottom quarter of the screen's height snaps it to that quarter instead. Drag it to
the bottom edge to snap it to the bottom half (so it never ends up under a bottom bar), to the top
edge to maximize it, or near a corner along either of them for that corner's quarter. A translucent preview highlights the
target area before you release the button. At an edge between two monitors, where the pointer isn't
stopped, a window snaps from a little further away, on the pointer's side.

With the keyboard, `Mod` + arrow keys (`snap-toward <left|right|up|down>`) step smoothly between states:
- `Mod+Left` snaps to the left half; pressing `Mod+Up` or `Mod+Down` then narrows it to the top or
  bottom quarter.
- `Mod+Right` shifts a left quarter over to the right quarter; pressing the opposite vertical arrow
  expands a quarter back into a half.
- `Mod+Up` maximizes a floating window or a top quarter; `Mod+Down` restores a maximized window or
  a bottom quarter.
- Snapped windows remember their floating size and position. Restore them by pressing the left or right
  arrow toward the side they're already against, pressing `Mod+Down` past the bottom, running `restore`,
  or simply dragging the window away.

Direct snap actions also exist if you prefer fixed bindings: `snap-left`, `snap-right`, `snap-top`,
`snap-bottom` (handy on vertical monitors), `snap-top-left`, `snap-top-right`, `snap-bottom-left`,
and `snap-bottom-right` (repeating the same action restores). For simpler halves-and-maximize arrow
bindings (`restore` on a window neither snapped nor maximized brings back the window minimized last):

```toml
[bindings]
"Mod+Left" = "snap-left"
"Mod+Right" = "snap-right"
"Mod+Up" = "maximize"
"Mod+Down" = "restore"
```

**Maximize and fullscreen.** `Mod+M` and `Mod+Up` maximize the focused window (filling the monitor
while leaving space for panels); `Mod+F` toggles fullscreen. Press `Mod+M` or `Mod+F` again to
restore (or `Mod+Down` from maximized). By default,
maximized and fullscreen windows have square corners and no shadow. A fullscreen window that
stays smaller than the monitor (a game at a lower resolution) is centered on black.

**Gaps.** Setting `gaps` adds spacing (in logical pixels) around maximized windows and around and
between snapped halves and quarters. When `gaps` is non-zero, maximized windows keep their rounded
corners and shadow like floating windows; fullscreen windows still cover the full monitor. Default
is `0`:

```toml
gaps = 12
```

**Keyboard movement and resizing.** `Mod+Shift` + arrows moves the focused window, `Mod+Ctrl` +
arrows resizes it (right/down grow, left/up shrink), and `Mod+C` centers it. A window can be moved
past any edge of the screen, but not off it.

**Switching windows.** A quick `Mod+Tab` toggles between the two most recently used windows. Hold
`Mod` and tap `Tab` repeatedly to cycle further back; each window raises as you reach it, and
releasing `Mod` confirms the selection. Hold `Mod` for a moment to bring up the visual window
switcher centered on the monitor, showing live previews (videos keep playing) and titles in
most-recently-used order. You can also click any preview directly. `Mod+Shift+Tab` cycles in
reverse, and the arrow keys step either way while `Mod` is held. Press Escape to cancel: the window
you started from keeps the focus. The windows you only passed over go back where they were in the
stacking order, and one asking for your attention still does.

`Alt+Tab` and `Alt+Shift+Tab` mirror `Mod+Tab` and `Mod+Shift+Tab` regardless of your `mod`
setting, matching other desktops. Because Pila intercepts them, apps won't see `Alt+Tab` unless you
unbind them with `"Alt+Tab" = "none"` and `"Alt+Shift+Tab" = "none"` under `[bindings]`.

**The overview.** Open the overview with `Mod+W`, a four-finger swipe up, or by pushing the pointer
into the top-left corner of the screen (the hot corner; disabled over fullscreen windows and while a
button is held). It spreads all windows on the active workspace (including minimized
ones) across their respective monitors as live previews, scaled down so none overlap, over a dimmed
wallpaper while keeping your bar visible. A dialog that blocks its window (a modal one, such as a
save dialog) is shown over that window's preview rather than on its own, and picking the window
takes you to the dialog; in `Mod+Tab` too the two are one entry.

- Click a window (with the left button), or select it with the arrow keys (or pointer) and press
  Enter, to focus it. An arrow held goes on from window to window; when the selected window
  closes, the selection moves to the one nearest to it.
- Each window's title shows under it (its app id if it has none); clicking the title picks the
  window too.
- Type to find a window: only those whose title or app id contains the text (whatever the case)
  stay, the first one selected, and the text shows above them. Backspace takes a character back,
  Enter picks the selected window, and Escape clears the text (a second Escape closes the
  overview). Space picks the selected window until you've typed something; then it's part of the
  text.
- The window under the pointer shows a close button on its top-right corner (`close-button-position`
  in `[overview]` moves it to the `top-left` corner, or above the middle of the top edge with
  `top-center`, clear of the title): a click there asks the app to close it, as `Mod+Shift+Q` does
  (it may ask about unsaved work first), and the overview stays open.
- Close the overview with Escape, `Mod+W`, the hot corner, a four-finger swipe down, or by clicking
  empty space.
- Configure the hot corner under `[overview]`:
  - `hot-corner = false` disables it.
  - `hot-corner-position` chooses which corner triggers the overview (`top-left`, `top-right`,
    `bottom-left`, or `bottom-right`). On multi-monitor layouts, only an outer corner of the whole
    desktop layout counts.
  - `hot-corner-pressure` requires pushing the pointer a given distance (in logical pixels, e.g.
    `100`) past the corner edge with a mouse or touchpad, preventing accidental triggers.
  - `hot-corner-delay` requires holding the pointer in the corner for a given time (in
    milliseconds, e.g. `250`). When both pressure and delay are set, the delay timer starts as soon
    as the pointer enters the corner—so if pushing past the pressure threshold takes longer than the
    delay, the overview opens the moment the threshold is met.
  - When it opens or closes the overview, a ring in the accent color grows from the corner and
    fades (`hot-corner` under `[animations]`; `false` turns it off). It's drawn on the screen
    alone, never in screenshots or screencasts.
- Other keybindings close the overview and run normally, except going to a workspace (`Mod+1`–`Mod+9`,
  etc.), moving the focused window to one (`Mod+Shift+1`–`Mod+Shift+9`, etc.), and `switch-layout`,
  which keep the overview open.
- When you have more than one workspace, a live workspace strip appears at the top of each monitor
  with the active workspace highlighted in the accent color. Each thumbnail shows the part of the
  monitor your panels leave free (they aren't drawn in it), so a maximized window fills it. Click a workspace to switch to it, or
  drag any window onto a workspace thumbnail to move it there, on that thumbnail's monitor
  (dropping it anywhere else returns it to its spot).

**Urgent windows.** When a background app requests attention (for example, a new chat message or
completed download), its title bar turns amber (`[colors] bar-urgent`) and compatible bars flag its
workspace. Focusing the window clears the urgent state.

**Minimizing.** `Mod+N` or the title bar minimize button hides a window. Restore it through
`Mod+Tab`, the overview, your taskbar, or a three-finger swipe down (`restore`: when the focused
window isn't snapped or maximized, the window minimized last, unless a fullscreen window has the
focus or covers the monitor it would come back on). `Mod+H` minimizes all windows on the current workspace
(show desktop); press `Mod+H` again to restore them.

**Always on top and all workspaces.** `Mod+T` keeps a window above all others, but for a fullscreen
window that has the focus (a game, a video): on its monitor, windows kept on top go below it until
it loses the focus or leaves fullscreen, so neither a picture-in-picture video nor an X11 app asking
to stay above covers it. `Mod+P` pins a window to every workspace. Both toggle off when pressed again and can also
be set via window rules.

**Closing windows.** `Mod+Shift+Q`, `Alt+F4`, or the close button sends a close request, giving the
app a chance to prompt about unsaved work. An app that's hung and ignores it can be ended with
"Force close" in the window menu, or the `force-close` action (no default key). Pila asks an app
whether it's still there when you close or focus one of its windows; one that doesn't answer
within 5 seconds says "(not responding)" in its title bar until it does. A window you can't see
for 3 seconds (covered, minimized, on another workspace) is told it's suspended, so browsers and
GTK 4 apps stop drawing and playing video in it until it shows again, which saves battery; one
being shared or recorded keeps drawing. Like `Alt+Tab`,
`Alt+F4` and `Alt+space` (the window menu) work regardless of your `mod` setting, so apps won't see
them unless you unbind them with `"Alt+F4" = "none"` or `"Alt+space" = "none"` under `[bindings]`.

**Session restore.** Apps supporting `xdg-session-management` automatically get their previous
window positions, sizes, and maximized/fullscreen states back when reopened, even after Pila
restarts. State is stored in `~/.local/state/pila/sessions.json`. Nested instances and secondary
Pila sessions keep this state in memory only.

## Looks

Everything Pila renders itself (title bars, shadows, rounded corners, and animations) is configured
in `config.toml` and updates live when you save.

**Title bars and colors.** The `[colors]` section styles Pila's title bars: focused (`bar`),
unfocused (`bar-inactive`), and urgent (`bar-urgent`); title text and button icons (`text`, also
an urgent window's, and `text-inactive`); button hover states (`hover`, `hover-icon`, `close-hover`, `close-hover-icon`);
the fallback desktop `background`; and the drag-snap highlight (`snap-preview`, which supports
alpha as `#rrggbbaa`). Client-side decorated apps keep their own colors. Pila's window switcher,
overview, and portal panels automatically inherit `[colors]`, and external tools can read them via
`pila msg colors`. In the panels, `text-inactive` is the dimmed text and `snap-preview`, opaque,
the accent that marks what's selected; what's written on the accent is `hover-icon`, or dark on a
light accent, whichever reads better.

**Title bar buttons.** `button-layout` sets which buttons Pila's title bars have and at which end,
in the format of GNOME's own `button-layout` setting: the names at the left end, a colon, the names
at the right end. The default, `":minimize,maximize,close"`, puts all three at the right;
`"close,minimize,maximize:"` puts them at the left, as on macOS, and `":close"` keeps only close.
The buttons are `minimize`, `maximize` and `close`, each at most once; GNOME's `appmenu`,
`menu` and `spacer` are left out, so a value copied from GNOME works. The title stays centered,
clear of the buttons at either end. This only places Pila's own buttons: apps that draw their own
title bars (GTK) follow their toolkit's setting.

**App icons in title bars.** Add `icon` to `button-layout` to show each window's app icon, at the end
you put it: `"icon:minimize,maximize,close"` has it at the left. It isn't a button: the bar is dragged
by it, and its right click opens the window menu. A window narrower than the buttons and the icon
together shows none. The icon is the one the app sets for its window (xdg-toplevel-icon), else its
desktop entry's, else the theme's generic one; X11 apps' own window icons (`_NET_WM_ICON`) aren't
read. `icon-theme` names the theme they come from, by its directory in `~/.local/share/icons` or
`/usr/share/icons` (`"Adwaita"` by default); what it lacks comes from the themes it inherits, then
from the apps' own icons.

**Wallpaper.** Pila delegates wallpaper rendering to `swaybg` (or your desktop shell). By default,
`autostart` runs bare `swaybg` and Pila passes it a generated minimalist wallpaper matching your
`[colors]`: solid `background` with a small pile of three bars in the bottom-right corner, the top
one in `snap-preview`. It regenerates automatically whenever `[colors]` changes (applied on
the next `swaybg` start) and scales cleanly to any aspect ratio (`-m fit`).

To use your own image, replace `"swaybg"` in `autostart` with a `swaybg` command specifying `-i`
and a scaling mode (`fill`, `fit`, `stretch`, `center`, or `tile`):

```toml
autostart = [
    "swaybg -i ~/Pictures/wallpaper.jpg -m fill",
    "waybar",
    "mako",
    "swayidle -w timeout 900 'swaylock -f' timeout 1200 'pila msg action power-off-monitors' before-sleep 'swaylock -f'",
]
```

Because `autostart` only runs at login, apply a new wallpaper immediately by running `pkill swaybg`
and starting it again (`swaybg -i FILE -m fill &`). Without `swaybg`, Pila displays `[colors]
background`. Legacy configs containing `[wallpaper]` still load with a warning showing the
equivalent `swaybg` command.

**Rounded corners.** By default, Pila rounds the top two corners by 8 logical pixels and leaves the
bottom corners square, matching GTK windows. Set `corner-radius` from `0` (square) to `64` (clamped
to half the window's shorter side, or the 28 px title bar height when decorated), and set
`rounded-corners = "all"` to round all four corners instead of `"top"`. Maximized and fullscreen
windows stay square (unless `gaps` is set), and apps that draw their own shadows (such as GTK)
handle their own rounding so they don't get double corners. You can override the radius per app in
a window rule. Shadows, background blur, bell flashes, and snap previews all follow the window's
corner shape.

**Shadows.** Windows cast a drop shadow that is darker under the focused window. Maximized windows
(with `gaps = 0`), fullscreen windows, and apps that draw their own shadows (GTK) don't get an
extra Pila shadow. Configure `[shadow]` with `enabled`, `size` (0–64), `offset`, `color`, and
`inactive-color` (`#rrggbbaa`), or override per app with a window rule's `shadow` field.

**Animations.** Opening, closing, minimizing, maximizing, snapping, fullscreen transitions, layer
surfaces (launchers/notifications), workspace slides, the overview, and the hot corner's ripple all
have short animations configured under `[animations]`:

```toml
[animations]
slowness = 2.0          # scale all durations (0.25 to 4; 2.0 = twice as slow)
window-close = false    # disable closing animation
workspace = 150         # workspace slide duration in ms (1 to 1000)
# enabled = false       # disable all animations
```

Each kind has its duration in milliseconds, or `false` to turn it off: `window-open`,
`window-close`, `minimize` (and restoring), `maximize` (also fullscreen and snapping), `layer`
(launchers and notifications), `workspace`, `overview`, and `hot-corner` (its ripple).

Window and layer rules can disable animations for specific apps or shells (`animations = false`, or
per kind: `animations = { open = false }`, with `close`, `minimize`, and `maximize` too). If you run a desktop shell that animates its own panels, disable
Pila's layer animations for it (see [Building your desktop](#building-your-desktop)).

**Blur and transparency.** Apps that request background blur via `ext-background-effect` (such as
certain terminals, shell panels, and `fcitx5`'s candidate window) get blurred automatically,
including behind their popups and menus. In window or layer rules:
- `blur = true` forces blur behind a window (including its title bar) or panel that doesn't request
  it; `blur = false` blocks blur requests for that window and its popups.
- `popup-blur = true` (window rules only, as `popup-corner-radius`) forces blur behind menus and
  popups that don't request it (such as GTK menus), matching the menu's rounded corners and popover
  arrows when provided. Otherwise, set `popup-corner-radius` to match its rounding.
  `popup-blur = false` blocks popup blur requests.
- Panel blur applies to panels drawn above windows (`top` and `overlay` layers).
- `opacity` (`0.1` to `1.0`) makes an entire window and its menus translucent.

See [Window and layer rules](#window-and-layer-rules) for examples.

**System bell.** When an app rings the system bell (`xdg-system-bell`), Pila briefly flashes its
window; no sound is played.

## Workspaces

Pila starts with 4 workspaces by default (configurable from 1 to 32 via `workspaces`). Workspaces
span all monitors, so switching workspaces updates every monitor together. Windows pinned with
`Mod+P` remain visible across all workspaces.

- `Mod+1`–`Mod+9` switch workspaces; `Mod+Shift+1`–`Mod+Shift+9` move the focused window. Pila only
  grabs digits up to your configured workspace count; unused digits pass through to apps.
- `Mod+Page_Down` / `Mod+Page_Up` step to the next or previous workspace (stopping at the ends).
  `Mod` + mouse wheel does the same, and `Mod+Shift` + wheel moves the focused window. Scroll
  notches within 150 ms of the last switch are ignored so a fast flick advances one workspace at a
  time; adjust this with `[input] wheel-binding-cooldown` (`0` to `1000` ms, or `0` to disable).
- On a touchpad, swipe left or right with four fingers to switch workspaces.
- Bars and pagers supporting `ext-workspace` (like waybar's `ext/workspaces` module) display and
  switch workspaces directly.

Use a window rule's `open-on-workspace` option to assign specific apps to a workspace automatically.
An app opens on the workspace it was launched from even if you've gone to another while it starts
(through the launcher or a binding, within a minute; most GTK, Qt and X11 apps), without taking
you back there.

## Monitors

Pila detects all connected monitors and supports hotplugging while running. Unconfigured monitors
use their preferred mode at scale `1`, placed to the right of existing outputs (a TV that prefers
an interlaced mode, such as 1080i, gets the progressive mode of that resolution, and a `mode` in
`[[output]]` picks a progressive mode when there is one). If a preferred mode fails (for instance,
two 4K displays exceeding a dock's bandwidth), Pila automatically falls back to lower refresh rates
at the same resolution, then smaller resolutions, logging the mode chosen.

Use `[[output]]` blocks in `config.toml` to configure resolution and refresh rate (`mode`), scaling
(including fractional scales like `1.25`), `position`, rotation (`transform`; without it, a panel
mounted sideways or upside down, as in handhelds and tablets, is turned upright as the kernel
reports it), variable refresh rate (`adaptive-sync`), which monitor X11 apps take as primary
(`primary = true`; games and Wine go full screen there; without it, the leftmost), or to disable a
monitor (`enabled = false`; a config that would turn every monitor off keeps the built-in screen on, else the
leftmost monitor, and tells you so). Match monitors either by
connector (`eDP-1`, `DP-1`, `HDMI-A-1`) or by make, model, and optional serial number so settings
follow the display regardless of which port it's plugged into. Run `wlr-randr` or check Pila's log
to see connected monitor names, makes, and models.

Positions are relative: a monitor may go left of or above `[0, 0]` (`position = [-1920, 0]`), and
Pila shifts the whole layout so that its top-left corner is at 0,0, which is what tools such as
`wlr-randr` and `pila msg outputs` then report (X11 apps need it to get clicks there). Windows and
the pointer stay where they were on their monitor.

Runtime tools (`wlr-randr`, `wdisplays`, a shell's display settings) can adjust monitors on the fly.
Their changes are kept for the monitors connected at the time, in `~/.local/state/pila/outputs.json`:
they come back after a restart and whenever the same monitors are connected again (a dock's
monitors one way, the laptop alone another); a set of monitors never adjusted keeps what's set.
Nested and secondary instances keep them in memory only. Editing a monitor's `[[output]]` block in
`config.toml` drops what tools set for it.

**Unplugging a monitor.** Its windows move to a monitor still connected, and go back where they
were, maximized ones maximized, when it's plugged in again (or the lid opened); a window you moved
meanwhile stays where you put it. When the monitors are rearranged (one plugged in to the left of
another, a scale changed), windows move along with their monitor, and one whose title bar would end
up past the edge of a monitor that got smaller is brought back onto it.

**Closing a laptop's lid.** With an external monitor on, closing the lid turns the built-in screen
(`eDP`, `LVDS` or `DSI`) off and moves its windows to the monitor; opening it turns the screen back
on. Plugging a monitor in with the lid closed does the same, and unplugging the last one brings the
built-in screen back. Without a monitor, the lid leaves the screen alone: whether the laptop
suspends is the system's setting (logind's `HandleLidSwitch` and `HandleLidSwitchDocked`).

**Monitors on a second GPU (experimental).** On dual-GPU laptops, HDMI or DisplayPort ports are
often wired to the discrete GPU, and some docks contain their own GPU. Pila leaves secondary-GPU
outputs disabled by default because they haven't yet been tested on real multi-GPU hardware. Set
`other-gpus = true` to enable them. Pila renders on the primary GPU and copies frames to the
secondary GPU for scanout. Toggling this takes effect immediately on save, and `pila-report` lists
which GPUs and outputs are active. Test reports on multi-GPU setups are very welcome.

**Which GPU renders.** With `render-gpu = "auto"` (the default), Pila renders on the GPU the
firmware booted with, passing over a boot display that can't render (such as `simpledrm` while the
GPU's driver hasn't taken over), else on the first GPU that can. With no boot GPU, as on a system on
a chip, it uses a card with connectors: the first that can also render, else the first that only
drives displays, which the GPU renders for (not a firmware framebuffer such as `simpledrm`, if a GPU
can render). The log's `using GPU` line says which and why. To render on another one, such as a
laptop's discrete GPU, name its device, preferably by its stable path from `ls -l /dev/dri/by-path`:
`render-gpu = "/dev/dri/by-path/pci-0000:01:00.0-card"`. It takes effect at the next start.

**Switching monitors:** `Mod+O` moves pointer and focus to the next monitor; `Mod+Shift+O` moves
the focused window there, preserving its relative placement, maximized state, or snapped side.

**Monitor power:** By default, `swayidle` turns monitors off after 20 minutes of inactivity (see
[Locking the screen and idling](#locking-the-screen-and-idling)). To turn monitors off manually, run
`pila msg action power-off-monitors` (or bind it to a key). Any key press, click, or pointer
movement wakes them, and that waking key or click is consumed so it won't accidentally trigger
anything. `power-off-monitors` also works while the screen is locked, from `pila msg` or a binding.
`pila msg action power-on-monitors` wakes monitors from a script. `wlopm --off '*'` and
`wlopm --on '*'` work too, though input doesn't wake monitors powered off via `wlopm`: they stay off
until `wlopm` or `power-on-monitors` turns them back on. `pila msg outputs` tags powered-off
monitors with `[off]`.

## Keyboard, mouse, and touchpad

**Keyboard layout.** Configure XKB `layout`, `variant`, `model`, and `options` under `[keyboard]`
(on systemd distros, `localectl list-x11-keymap-layouts` lists available layouts). Left empty,
they come from the `XKB_DEFAULT_LAYOUT`, `XKB_DEFAULT_VARIANT`, `XKB_DEFAULT_MODEL`, and
`XKB_DEFAULT_OPTIONS` environment variables, or xkbcommon's defaults. Example with two layouts and a toggle key:

```toml
[keyboard]
layout = "us,es"
options = "grp:alt_shift_toggle"
```

You can also switch layouts via keybindings or IPC using `switch-layout next`, `switch-layout prev`,
or a 1-based index matching `layout` (`pila msg action switch-layout next`). Query active layouts
with `pila msg keyboard` or stream changes with `pila msg subscribe keyboard`.

`repeat-delay` (0 to 10000 ms) and `repeat-rate` (0 to 1000 a second, 0 for no repeat) control key repeat timing. Pila repeats a held key itself for apps that let it
(those binding `wl_seat` 10); older apps repeat it themselves, at the same delay and rate. Setting `numlock = true` enables Num
Lock at startup and re-enables it whenever a reloaded `[keyboard]` section loads a new keymap. Run
`pila --check-config` to catch invalid XKB layout names before saving.

**Mouse, touchpad and trackpoint.** `[input.touchpad]`, `[input.mouse]` and `[input.trackpoint]`
(pointing sticks) configure natural scrolling (`natural-scroll`), pointer speed and acceleration
profile (`accel-speed`, -1.0 to 1.0; `accel-profile`, `"adaptive"` or `"flat"`), tap-to-click
(`tap`, on by default for touchpads), `disable-while-typing`, `disable-while-trackpointing` (the
touchpad ignored while the trackpoint is used), `disable-on-external-mouse` (the touchpad off while
a mouse is plugged in), the clickpad's `click-method` (`"clickfinger"` or `"button-areas"`),
middle-click emulation (`middle-emulation`), swapped buttons (`left-handed`), how the device
scrolls (`scroll-method`: `"two-finger"`, `"edge"`, `"on-button-down"` or `"no-scroll"`) and the
button `on-button-down` scrolls with (`scroll-button`, a Linux input event code: 274 is the middle
button, 275 and 276 the side ones). Omitted options keep libinput's device defaults; these apply
on a TTY, where Pila reads the devices itself.

`scroll-factor` (above 0, up to 10) multiplies how far a scroll goes, nested too. It goes by how
the scroll is made rather than by device: a wheel's by `[input.mouse]`, fingers' by
`[input.touchpad]`, and a held button's (`on-button-down`, as trackpoints scroll) by
`[input.trackpoint]`. Mouse wheel bindings work with modifiers (such as `Mod` + wheel for
workspaces, controlled by `wheel-binding-cooldown`) and count the wheel's notches as they come.

**Touchpad gestures.** Default swipes handled by Pila:

| Gesture | Action |
|---|---|
| `swipe-3-left`, `swipe-3-right` | Switch windows (like `Mod+Tab` / `Mod+Shift+Tab`); keep swiping to step further |
| `swipe-3-up` | Snap toward the top (`snap-toward up`), as `Mod+Up` does |
| `swipe-3-down` | Restore a snapped or maximized window, else bring back the window minimized last (not over a fullscreen window) |
| `swipe-4-left`, `swipe-4-right` | Next / previous workspace |
| `swipe-4-up`, `swipe-4-down` | Open / close the overview |

Customize 3-, 4-, and 5-finger swipes under `[gestures]` with any bindable action. Pinch gestures
and unbound finger counts pass straight through to apps.

**Cursor theme and shake-to-find.** Shake the mouse (or wiggle a finger back and forth quickly on a
touchpad) to temporarily enlarge the cursor up to 3x so you can spot it on large or multi-monitor
setups. Straight lines and circles won't trigger it. Configure or disable under `[cursor]`:

```toml
[cursor]
shake-magnification = 2.0   # 1.5 to 5
# shake-to-find = false     # disable cursor magnification
```

**Hiding the cursor.** `hide-when-typing = true` hides the cursor when a window gets a key (not
a modifier alone), and `hide-after-inactive` hides it after that many milliseconds without pointer input (0,
the default, never does). Both are off by default; moving the pointer, clicking or scrolling
shows it again, as the app under it last set it. A hidden cursor isn't in screen captures either.

Set `theme` and `size` under `[cursor]` to override `XCURSOR_THEME` and `XCURSOR_SIZE` (defaults:
`"default"` and `24`). Changes apply immediately on save and are exported as `XCURSOR_THEME` and
`XCURSOR_SIZE` to newly launched apps (already-running X11 and legacy Wayland apps keep their old
cursor until restarted, except over X11 windows that set no cursor of their own, which show the new
one at once, and X11 apps that read XSETTINGS (GTK on X), which get the new theme and size there,
while `cursor-shape` clients like GTK 4, Qt, `foot`, and `kitty` update automatically). XSETTINGS
also tells X11 apps to draw at 96 DPI (`Xft/DPI`), the scale Xwayland runs at. Pila picks larger bitmap sizes from the cursor theme while magnifying so the
pointer stays sharp. `[animations] slowness` scales the grow/shrink animation (instant when animations
are off).

Note: the pointing devices' libinput options and touchpad gestures only apply on bare metal (login
session or TTY); in nested mode, the host desktop handles the devices. `scroll-factor`,
`wheel-binding-cooldown` and the `[keyboard]` settings apply in both.

## Input methods (Chinese, Japanese, Korean, ...)

Pila supports Wayland input methods speaking `input-method-v2` (such as `fcitx5`) for typing CJK
and other complex scripts. Launch your input method from `autostart`:

```toml
autostart = ["fcitx5 -d", "waybar", "kitty"]
```

Native Wayland apps (GTK 3/4, Qt 6.7+, `foot`, `kitty`) talk to it automatically via
`text-input-v3` with no extra setup. Do **not** set `GTK_IM_MODULE` or `QT_IM_MODULE`, as those tell
toolkits to bypass Pila and talk directly to `fcitx5` over D-Bus.

- **Chromium and Electron apps:** nothing to do since Chromium 136 (Electron 36); pass
  `--enable-wayland-ime --wayland-text-input-version=3` to older ones.
- **X11 apps (via Xwayland):** use XIM by adding `XMODIFIERS = "@im=fcitx"` under `[environment]`
  (see [Building your desktop](#building-your-desktop)) or in your login environment.

Pila's keybindings always take priority over the input method. Candidate popups position themselves
below the text cursor (or above if space is tight), staying clear of panels. Input methods are
automatically disabled on the lock screen so passwords never pass through them.

## Language

Pila's own text (its panels, such as the share picker and the shortcuts cheatsheet, the window
menu, its notifications and its tray icon) follows your locale, as other programs do: the first of
`LC_ALL`, `LC_MESSAGES` and `LANG` that is set, with `LANGUAGE`'s list of fallbacks before it
(unless the locale is `C`). A variable set under `[environment]` counts too, and a reload that
changes it applies at once, so one line sets the language of Pila and of the apps it starts:

```toml
[environment]
LANGUAGE = "es"
```

`LANGUAGE` is ignored while the locale is `C` or unset (as gettext does): set `LANG` there instead,
such as `LANG = "es_ES.UTF-8"`. Pila is translated into Spanish (`es`) and Simplified Chinese
(`zh_CN`); text without a translation shows in English. The log, `pila msg` and the command line
stay in English. Translations are welcome: see
[Translations](https://github.com/igalmarino/pila/blob/main/CONTRIBUTING.md#translations).

## The configuration file

Pila reads `~/.config/pila/config.toml` (or `$XDG_CONFIG_HOME/pila/config.toml`). On first launch,
if no config file exists, Pila copies the built-in `config.example.toml` there. Every uncommented
line in `config.example.toml` is an active default; commented lines are examples or machine-specific
settings (`mod`, `terminal`, `[keyboard]`); uncomment a line to enable it.

Because Pila embeds `config.example.toml` as its fallback, any option you delete or omit from your
config automatically uses the current default. Options you explicitly keep stay fixed across
upgrades, while omitted ones pick up any future default improvements.

Upgrading Pila never overwrites your config file. To compare your config against the latest example
(installed in `/usr/share/doc/pila` by distro packages) or reset it:

```bash
diff ~/.config/pila/config.toml /usr/share/doc/pila/config.example.toml
cp /usr/share/doc/pila/config.example.toml ~/.config/pila/config.toml
```

**Live reload:** Saving `config.toml` applies every change immediately except `autostart` (which
only runs at startup) and `render-gpu` (read at the next start). If your saved file has a syntax or value error, Pila keeps the active config
and shows a notification (and log entry) with the line number and reason. If the config is invalid
at startup, Pila falls back to defaults and notifies you. Valid files with likely mistakes (such as
two `[[output]]` blocks with the same `name`, where only the first applies, or the same keys bound
twice under different spellings, such as `"Mod+L"` and `"Super+L"` with `mod = "Super"`, where only
one applies) load with a warning notification.

**Renamed keys:** a config written for an older Pila may use names that have changed since. Pila
still reads them, with a warning to rename them:

| Old name | New name |
|---|---|
| `[animations] speed` | `slowness` |
| `[colors] icon`, `icon-inactive` | `text`, `text-inactive` |
| `[cursor] hide-after-inactive-ms` | `hide-after-inactive` |
| `[[window-rule]] size` | `open-size` |
| `[[window-rule]] position` | `open-position` |
| `[[window-rule]] always-on-top` | `open-always-on-top` |
| `[[window-rule]] all-workspaces` | `open-on-all-workspaces` |
| the action `snap <left\|right\|up\|down>` | `snap-toward <left\|right\|up\|down>` |

Run `pila --check-config` to validate your config and XKB keymap without launching Pila; it
shows the line of a mistake with a caret under where it is.
`pila msg config` says whether the file is the one in use, and why not; a bar can follow it with
`pila msg --json subscribe config` (see [IPC.md](IPC.md)), which doesn't need a notification
daemon.

**Including other files:** `include` (at the top, before any `[table]`) lists files merged under
your config, such as the `[colors]` a theming tool writes (Noctalia's: see
[Using Noctalia](#building-your-desktop)):

```toml
include = ["noctalia-colors.toml", "~/.config/pila/keys.toml"]
```

Relative paths start from the config file's directory. Tables merge key by key, and your own file's
values win over an included file's (a later included file's over an earlier one's); anything else,
such as `autostart` or the `[[window-rule]]` list, comes whole from one file, and so does each
binding in `[bindings]` (none of an included file's `repeat` or `allow-when-locked` stays on yours). The `config.toml` Pila
writes on first start sets every default, `[colors]` included: delete or comment out the keys you
want an included file to set, or yours stay (Pila warns when your file sets everything an included
file sets in a table or key, which then changes nothing). A missing file is
skipped, and an included file can't include others. An included file is trusted like your own
config (it can bind commands and set `autostart`), so Pila reads it only if it's a regular file of
yours (or root's) that no one else can write to (your own group may); otherwise the config fails
to load, naming the file. Saving an included file reloads too, without
the "Config reloaded" notification (errors and warnings are still shown), so a tool
can rewrite it as often as it likes. `pila --check-config` checks included files as well.

**Keybindings:** Add, replace, or remove bindings under `[bindings]`:

```toml
[bindings]
"Mod+Shift+Return" = "spawn foot -e htop"
"XF86AudioRaiseVolume" = { action = "spawn pactl set-sink-volume @DEFAULT_SINK@ +5%", repeat = true, allow-when-locked = true }
"XF86AudioPlay" = "none"  # pass key through to apps instead
"Mod+J" = "none"          # remove a default binding
```

- Set `default-bindings = false` at the top of the file (before any `[table]`) to disable all
  built-in bindings and gestures so only your own apply, which is useful for custom layouts or running Pila
  as a `greetd` greeter compositor. (Note that the generated starter config already copies the
  defaults into its own `[bindings]` and `[gestures]` tables, so delete unwanted lines directly
  there. `Ctrl+Alt+F1..F12` VT switching is always available.)
- Bindings normally trigger once per key press. Use `{ action = "...", repeat = true }` to repeat
  while held (using `[keyboard]`'s `repeat-delay` and `repeat-rate`). Repeat applies only to
  regular keys, not scroll notches or modifier taps.
- A `spawn` binding with `allow-when-locked = true` also runs on the lock screen, as the default
  volume, brightness and media keys do: `"XF86AudioMute" = { action = "spawn wpctl set-mute
  @DEFAULT_AUDIO_SINK@ toggle", allow-when-locked = true }`. `allow-when-locked` is for `spawn`
  bindings only (Pila refuses it on others, which would act on what the lock hides), a scroll's or
  a modifier tap's included;
  `switch-layout`, `power-off-monitors` and `power-on-monitors` run while locked without it.
- Key names use XKB keysyms (`Return`, `Tab`, `q`, `F5`, `XF86AudioMute`), or mouse wheel
  directions (`WheelScrollUp`, `WheelScrollDown`, `WheelScrollLeft`, `WheelScrollRight`, governed
  by `[input] wheel-binding-cooldown` and never triggered by touchpad scrolling).
- A modifier alone (`"Mod"`, `"Super"`, `"Alt"`, `"Ctrl"`) is a tap: it runs when that key is
  pressed and released with no other key, click, scroll, or gesture in between, as the default
  `"Mod" = "launcher"` does. A modifier's own key as a binding's key (`"Alt_L"`, `"Ctrl+Super_R"`)
  never fires, so Pila refuses it: bind the tap instead.
- Modifiers (`Mod`, `Shift`, `Ctrl`, `Alt`, `Super`) must match exactly.
- `spawn` runs its command through `sh` with `PILA_OUTPUT` set to the monitor under the pointer.
  Every action is listed under [Actions](#actions) below.

The environment variables `PILA_MOD`, `PILA_TERMINAL`, and `PILA_LAUNCHER` override `mod`,
`terminal`, and `launcher`.

### Actions

A binding, a gesture, or `pila msg action` runs one of these; `none` removes a binding. Window
actions act on the focused window.

Programs and session:

- `spawn <command>`: run `<command>` through `sh`, with `PILA_OUTPUT` set to the monitor under
  the pointer and an activation token in `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID`: an app
  that is already running and gets the launch handed over (a single-instance app) brings its window
  to the front.
- `terminal`: open the terminal (`terminal`, or the first one found: `kitty`, `foot`, ...;
  nothing with `terminal = ""`).
- `launcher`: open the launcher (`launcher`, default `fuzzel`).
- `show-shortcuts`: toggle the shortcuts cheatsheet.
- `reload-config`: read the config file again now, as saving it does (`pila msg action
  reload-config` from a script that changed it; `pila msg config` then says whether it's in use).
- `toggle-shortcuts-inhibit`: take Pila's keys back from the focused window that inhibits
  shortcuts or grabs the keyboard, or give them back to it. It runs even while that window has
  the keys.
- `switch-layout <n|next|prev>`: switch to the `n`th keyboard layout of `[keyboard] layout`
  (counting from 1), or the next or previous one (wrapping around); works while locked, to type
  the password in another layout.
- `power-off-monitors`: turn every monitor off until any input; works while locked.
- `power-on-monitors`: turn the monitors back on; works while locked.
- `confirm-quit`: quit Pila after asking.
- `quit`: quit Pila at once.

Windows:

- `close`: ask the focused window to close.
- `force-close`: end the focused window's app, for one that's hung and doesn't answer `close`
  (unsaved work is lost): a Wayland app is disconnected, an X11 one's connection to X closed,
  as `xkill` does.
- `window-menu`: open the focused window's menu.
- `cycle-focus`, `cycle-focus-back`: switch windows, most recent first or in reverse (hold the
  modifier and press again to step further).
- `minimize`, `maximize` (toggles), `fullscreen` (toggles).
- `snap-left`, `snap-right`, `snap-top`, `snap-bottom`: snap to a half.
- `snap-top-left`, `snap-top-right`, `snap-bottom-left`, `snap-bottom-right`: snap to a quarter.
- `snap-toward <left|right|up|down>`: step through halves, quarters, maximize and restore, as
  `Mod+Arrow` does.
- `restore`: undo a snap or a maximize; on a window with neither, bring back the window minimized
  last on the workspace (but not over a fullscreen window, such as a game).
- `move-left`, `move-right`, `move-up`, `move-down`: move the window 40 px.
- `grow-width`, `shrink-width`, `grow-height`, `shrink-height`: resize the window by 40 px.
- `center`: center the window on its monitor.
- `toggle-always-on-top`: keep the window above the others, or stop.
- `toggle-all-workspaces`: show the window on every workspace, or on the current one only.
- `show-desktop`: minimize every window on the workspace; again to bring them back.

Overview, workspaces, and monitors:

- `overview`: toggle the overview. `overview <open|close>` only opens or only closes it.
- `workspace <n|next|prev|back>`: switch to workspace `n`, or the next or previous one (stopping
  at the ends; `workspace-next` and `workspace-prev` work too), or `back` to the one shown
  before this one: again, and you're back, so one key flips between the last two.
- `move-to-workspace <n|next|prev|back> [follow]`: move the focused window there, staying on this
  workspace (`move-to-workspace-next` and `move-to-workspace-prev` work too); with `follow`, go
  there along with it, as in `"Mod+Ctrl+2" = "move-to-workspace 2 follow"`. A window on all
  workspaces is on that one alone from then on.
- `focus-output <next|prev>`: move the pointer and focus to the next or previous monitor
  (wrapping around).
- `move-to-output <next|prev>`: move the focused window to the next or previous monitor
  (wrapping around).

## The settings app

`pila-settings` (**Pila Settings** in a launcher) changes Pila's config file in a window: GTK 4 and
libadwaita, in English, Spanish or Simplified Chinese as the locale asks. It comes in the
`pila-settings` package (`pila-settings-git` in the AUR), which `pila-desktop` pulls in;
`scripts/install` builds and installs it where GTK 4 and libadwaita's development files are.

It's a **preview**: Pila checks everything it writes before it's saved, but some of its
pages are tested less than Pila itself. Keep a copy of your config, and report what goes wrong.

It edits the file Pila reads (`pila msg config` names it; `--config FILE` for another) in place:
comments, the order of sections and `include` lines stay as they are. Each change is checked with
`pila --check-config` before it's written, and Pila's live reload applies it; a change Pila refuses
isn't saved, and the window says why. "Back to the default" on a row takes the key out of the
file, so the default applies again and follows future defaults. A value an included file sets
says so; changing it writes your config file's own value, which wins.

- **Looks:** colors, corners, gaps, title bar buttons, workspaces, shadows, animations, the pointer
  and the overview (its hot corner and close button).
- **Keyboard and mouse:** keyboard layouts with their variants (the first is used at start; "Add a
  layout" lists each variant too, as "English (intl., with AltGr dead keys)", and a layout's
  "Variant" list changes it later), the options to switch between them and for Caps Lock, Compose
  and the third level (AltGr), key repeat, Num Lock, and the touchpad, mouse and trackpoint (bare
  metal only, but for the scroll speed and the pause between wheel shortcuts, as for the config).
- **Displays:** each monitor connected: resolution and refresh rate, scale, rotation, variable
  refresh rate, the main monitor for X11 apps, and an arrangement to drag monitors into place. The
  app writes an `[[output]]` section for the monitor (by make, model and serial number, so it
  follows the monitor to another port; by connector without a serial, or when another monitor
  connected has the same one). A change of resolution, refresh rate, scale or rotation, or a monitor
  turned on or off, goes back after 15 seconds unless you keep it. Nested, Pila's window is one
  monitor whose scale alone applies.
- **Shortcuts:** every binding in effect (the defaults, an included file's, your own), said in
  words. Change one's keys by pressing them (Pila's own shortcuts too, while the dialog listens, but
  for those that quit Pila or give it its keys back: `Mod+Shift+E` and `Mod+Escape` by default), its
  action, or the command it runs; remove one, turn a default back on, or add one. A default removed
  is written as `"none"`. The touchpad's swipes are at the end.
- **Rules:** [window rules](#window-and-layer-rules) (a new one starts from the app id of an open
  window), rules for bars, launchers and notifications, which programs may capture the screen
  (`[permissions]`, `[[permission]]`), and the [screen shares apps remembered](#screenshots-and-screen-sharing),
  each with a button that forgets it (those are Pila's, not the config's).

The window opens at the size it had when you last closed it (maximized, if it was), made smaller
if your monitors are now; the size is kept in `~/.local/state/pila-settings/window.json`.

To find a setting without knowing its page, search (the button above the pages, or Ctrl+F): it
lists the rows of every page whose title, group or tooltip holds each word you type, case and
accents aside ("repeat rate", "trackpoint", "close the window" for its shortcut, "scale" for each
monitor's, "variant" for each keyboard layout's variant). Picking one shows its page with that row focused.

Keys the app has no row for (`autostart`, `[environment]`, `[xwayland]`, ...) stay in the file as
they are: edit those in a text editor, as before. `man pila-settings` lists its options.

## Building your desktop

Pila launches everything in `autostart` once ready (including X11 apps, which trigger Xwayland
automatically). The default `autostart` runs `swaybg`, `waybar`, `mako`, and `swayidle`, with no
terminal. Set `autostart = []` to start nothing. Missing programs from the default `autostart` are
skipped quietly (logged once) so bare `pila` works cleanly without `pila-desktop`; missing programs
from your own custom commands trigger a notification.

**Standard tools, easily swapped.** Pila does not ship its own bar, launcher, or OSD. Everything is
configured through `config.toml` and can be replaced freely:

| Default | Setting | Alternatives |
|---|---|---|
| `fuzzel` | `launcher` | `wofi --show drun`, `rofi -show drun`, etc. |
| `swaybg`, `waybar`, `mako` | `autostart` | Custom `swaybg -i FILE -m fill`, another bar, or another notification daemon |
| `wpctl`, `brightnessctl`, `playerctl` | Volume/brightness/media `[bindings]` | `pactl`, `swayosd-client`, etc. |
| `grim`, `slurp`, `wl-copy` | `Mod+Shift+S` and `Mod+Ctrl+S` | Any Wayland screenshot tool |

**Matching default tool themes (`tool-configs`).** When you run the default commands unmodified
(`waybar`, `mako`, `fuzzel`, `swaybg`, and `swaylock` inside `swayidle` and on `Mod+L`) and don't already have
your own config for a tool, Pila generates matching configs on the fly in
`$XDG_RUNTIME_DIR/pila-tools` (cleared on logout). They inherit your `[colors]`, system sans-serif
font (`fc-match sans-serif`), and 8 px rounded corners for floating popups (while keeping `waybar`
square along the screen edge). Pila's `waybar` config displays workspaces and a taskbar (each window's icon
and title) on the left, and tray, volume (click to mute), battery, and clock on the right, using Font Awesome icons
when installed (`pila-desktop` includes it) and plain text labels otherwise.

Because Pila passes these configs via command-line flags (`waybar -c ...`, `mako -c ...`,
`fuzzel --config=...`, etc.) without touching `~/.config`, your existing configs and other desktop
sessions remain unaffected. To customize a generated config, copy it into `~/.config` (for example,
`cp -r $XDG_RUNTIME_DIR/pila-tools/waybar ~/.config/`) and edit it there; Pila automatically defers
to your config on the next launch (a `~/.config/waybar/style.css` alone restyles Pila's `waybar`).
Changing `[colors]` regenerates the files for the next time each
tool starts. Set `tool-configs = false` to let every tool use its own upstream defaults.

User bindings override defaults for the same keys; `"Key" = "none"` removes a default, and
`default-bindings = false` clears all of them. Under systemd, you can also run tools as user
services (`systemctl --user enable waybar.service` instead of listing `waybar` in `autostart`) so
systemd restarts them on crash and stops them at logout.

**Environment variables.** Set environment variables for all programs Pila launches (`autostart`,
bindings, terminal, launcher) under `[environment]`, or set a variable to `false` to unset it:

```toml
[environment]
LANGUAGE = "zh_CN:zh_Hans:zh"
XMODIFIERS = "@im=fcitx"
QT_QPA_PLATFORMTHEME = false
```

Changes apply to programs started after saving. On a TTY, `[environment]` is also exported to the
D-Bus session bus and `systemd --user` so portals and D-Bus-activated apps receive them. Variables
managed by Pila itself (`WAYLAND_DISPLAY`, `DISPLAY`, `XAUTHORITY`, `XDG_CURRENT_DESKTOP`,
`XDG_SESSION_TYPE`, `PILA_SOCKET`, `PILA_OUTPUT`, the activation token's `XDG_ACTIVATION_TOKEN` and
`DESKTOP_STARTUP_ID`, plus `XCURSOR_THEME`/`XCURSOR_SIZE` when set under `[cursor]`) and those it
removes (other compositors' sockets such as `SWAYSOCK`, the service manager's `NOTIFY_SOCKET` and
`NOTIFY_FD`) cannot be changed here and trigger a warning if listed. Pila itself reads only the
language variables ([Language](#language)) and `PATH` (to find the programs it runs) from
`[environment]`.

By default, `[environment]` nudges Wayland-capable apps onto Wayland (falling back to Xwayland):
`QT_QPA_PLATFORM = "wayland;xcb"`, `ELECTRON_OZONE_PLATFORM_HINT = "auto"`,
`MOZ_ENABLE_WAYLAND = "1"`, and `_JAVA_AWT_WM_NONREPARENTING = "1"`. Override any of these with your
own value (e.g., `QT_QPA_PLATFORM = "xcb"` to force Qt onto X11), or set to `false` to drop it.
Electron 38 and newer no longer read theirs: they use Wayland by themselves, and
`--ozone-platform=x11` forces X11. `GDK_BACKEND` and `SDL_VIDEODRIVER` are intentionally left unset:
GTK already defaults to Wayland, and older bundled SDL libraries in some games fail to launch with
`SDL_VIDEODRIVER = "wayland,x11"`.

**Using a full desktop shell.** If you prefer an all-in-one layer-shell desktop (bar, launcher,
notifications, wallpaper, lock screen), put it in `autostart` instead of `waybar` and point
`launcher` to its launcher command. If the shell animates its own panels, disable Pila's layer
animations for its namespace:

```toml
[[layer-rule]]
namespace = "my-shell-*"
animations = false
```

A few shell tips:
- Some shells call `wlr-randr --off` without a monitor name on idle, which fails. Configure their
  idle command to run `pila msg action power-off-monitors` instead, with no resume command needed
  (any input wakes the monitors).
- Logout buttons using `loginctl terminate-session` work under systemd/elogind; elsewhere, point
  logout to `pila msg action quit`.
- Shell widgets tied to another compositor's proprietary IPC (such as an overview or layout
  indicator) won't work until the shell adds Pila support, though Pila's own bindings and
  `pila msg` still work.

**Using Noctalia.** [Noctalia](https://github.com/noctalia-dev/noctalia) is supported as a whole
desktop shell: its bar, launcher, notifications, wallpaper, on-screen display, lock screen and idle
actions take the place of the default tools. Install it (Arch: `noctalia`), copy the preset Pila
ships, and log in again:

```sh
cp /usr/share/doc/pila/noctalia.toml ~/.config/pila/config.toml
```

The preset (`resources/noctalia.toml` in the source tree) holds only what changes; everything else
comes from Pila's defaults, and your own settings go below it. It:
- starts `noctalia` alone in `autostart` (no `waybar`, `mako`, `swaybg` or `swayidle`: a second
  notification daemon couldn't serve notifications) and makes `Mod+D` and a tap of `Mod` open
  Noctalia's launcher;
- binds `Mod+L` to Noctalia's lock screen (starting Noctalia again first if it crashed: after a
  crash while locked, `Mod+L` brings its lock screen back), `Mod+Shift+S` and `Mod+Ctrl+S` to its region and
  full-screen screenshots, `Mod+S` to its control center, `Mod+V` to its clipboard history,
  `Mod+,` to its settings, and the volume, microphone, brightness and media keys to `noctalia msg`,
  for its on-screen display (unlike Pila's defaults, these don't work on the lock screen: add
  `allow-when-locked = true` to each for that);
- turns Pila's layer animations off for `noctalia-*` (Noctalia animates its own panels);
- gives Noctalia's settings window (`dev.noctalia.Noctalia`) Pila's title bar with `title-bar =
  true`, for its resize edges and maximize button (it draws a header of its own without them);
- lets `/usr/bin/noctalia` (and Nix's, `/nix/store/*/bin/noctalia`) capture without asking when `[permissions] enforce = true`: its lock
  screen takes a picture of the desktop each time the session locks, and a prompt would come up
  just then. Without that rule, a Noctalia screenshot reports that it failed while Pila's prompt
  waits for your answer; once you allow it, take the screenshot again (see Prompts, under
  [Screenshots and screen sharing](#screenshots-and-screen-sharing));
- includes `noctalia-colors.toml` (`include`), where Noctalia's template writes Pila's colors;
- sets `gaps = 12`, space around maximized and snapped windows like that around Noctalia's bar.

Pila's title bars, window switcher and panels take Noctalia's palette once you enable its template
for Pila in Noctalia's own config (`~/.config/noctalia/config.toml`). Packages install it in
`/usr/share/pila`; `scripts/install` in `/usr/local/share/pila` unless given another `PREFIX`, so
write that path instead there:

```toml
[theme.templates.user.pila]
input_path = "/usr/share/pila/noctalia-template.toml"
output_path = "$XDG_CONFIG_HOME/pila/noctalia-colors.toml"
```

Noctalia then writes Pila's `[colors]` each time its palette changes (a new wallpaper, another
scheme, dark or light), and Pila applies them as they're written. A key you set under `[colors]` in
your own config wins over Noctalia's: if you started from the `config.toml` Pila writes on first
start rather than the preset, add the `include` line and delete or comment out its `[colors]`
values, which are all set.

Its keyboard-layout widget shows the layout, but a click can't switch it by itself on Pila; make
the click run Pila's action, in Noctalia's config:

```toml
[widget.keyboard_layout.actions]
left = "exec pila msg action switch-layout next"
```

There must be layouts to switch between: more than one in `[keyboard]` (`layout = "us,es"`, say;
`pila msg keyboard` lists them).

Noctalia's idle lock and screen-off are off until you turn them on in its settings. Before Noctalia
5.7.0, its own `screen_off` action runs `wlr-randr --off` with no monitor name, which fails; there,
use a command behavior in Noctalia's config instead (any input wakes the monitors;
`power-on-monitors` covers resuming without input):

```toml
[idle.behavior.screen-off]
timeout = 660
action = "command"
command = "pila msg action power-off-monitors"
resume_command = "pila msg action power-on-monitors"
```

Noctalia's session menu logs out with `loginctl terminate-session`, which ends Pila's session
under systemd or elogind. What Noctalia doesn't do on Pila yet, since it treats Pila as a generic
compositor: its workspace widget doesn't mark occupied workspaces, and it has no overview of its
own (Pila's is `Mod+W`).

**Minimal separate-tools example:**

```toml
launcher = "fuzzel"
autostart = [
    "waybar",
    "mako",
    "swayidle -w timeout 900 'swaylock -f' timeout 1200 'pila msg action power-off-monitors' before-sleep 'swaylock -f'",
]
```

**Window switcher:** Built into Pila. Holding `Mod+Tab` or `Alt+Tab` shows live previews styled with
your `[colors]`, while a quick tap switches immediately without flashing the overlay. External
switchers can also follow switcher state via `pila msg subscribe switch`.

**Tool compatibility:**
- **Tested and working:** `waybar` (with `ext/workspaces` and `wlr/taskbar`), `fuzzel`, `swaybg`,
  `mako`, `swaylock`, `swayidle`, `wlsunset`, `grim`, `slurp`, `wl-clipboard`, `wtype`,
  `wlr-randr`, `wlopm`, `fcitx5`, and Noctalia (with its preset). Most are covered by automated
  tests or `scripts/check`.
- **Expected to work (untested):** standard `ext-data-control` clipboard managers and `screencopy`
  recorders like `wf-recorder`.
- **Partial support:** `ironbar` shows windows and the clock, but its `workspaces` module targets
  specific compositors (sway, Hyprland, niri) and its `clipboard` module requires legacy
  `wlr-data-control`. `nwg-panel` shows its clock and controls without taskbar/workspaces.
- **Not supported:** Tools tied to another compositor's private IPC (`dwlb`, `HyprPanel`, waybar's
  `sway/*` and `hyprland/*` modules) and X11 bars (`polybar`). If a tool using standard Wayland
  protocols fails on Pila, please [open an issue](https://github.com/igalmarino/pila/issues).

**Custom Waybar example:** If you write your own `~/.config/waybar/config.jsonc`, use
`ext/workspaces` and `wlr/taskbar`:

```jsonc
{
    "layer": "top",
    "modules-left": ["ext/workspaces", "wlr/taskbar"],
    "modules-right": ["clock"],
    "ext/workspaces": {
        "format": "{name}",
        "on-click": "activate",
        "sort-by-id": true
    },
    "wlr/taskbar": {
        "format": "{icon} {title}",
        "on-click": "activate",
        "on-click-middle": "close"
    }
}
```

Highlight the active workspace in `~/.config/waybar/style.css`:

```css
#workspaces button.active { background: #4a7bd0; }
```

For things without a Wayland protocol (like keyboard layout), subscribe via `pila msg`:

```json
"custom/layout": {
    "exec": "pila msg --json subscribe keyboard | jq --unbuffered -r '.layouts[]? | select(.active) | .name'",
    "on-click": "pila msg action switch-layout next"
}
```

**Environment and notifications:** Programs Pila launches inherit `XDG_CURRENT_DESKTOP=pila` and
`PILA_SOCKET`. Install `xdg-utils` so terminals like `kitty` can open links with `xdg-open`. Pila
sends its own notifications (such as config errors) directly over D-Bus to whatever notification
daemon is running; without a daemon, messages are only written to the log.

## Screenshots and screen sharing

**Manual screenshots:** `Mod+Shift+S` selects a region with `slurp` and copies a PNG to the
clipboard (`grim`, `slurp`, `wl-clipboard`). `Mod+Ctrl+S` saves the monitor under the pointer to
`~/Pictures/screenshot-YYYYMMDD-HHMMSS.png` (`grim`). Standalone `grim` commands and shell
screenshot tools also work normally.

**App screenshots (portal):** When a browser, Flatpak, or other app requests a screenshot through
`xdg-desktop-portal`, Pila handles it directly and always asks, even when the portal's permission
store would let the app capture without prompting: it opens its picker panel with two tabs,
**Screens** (a monitor, **All screens** with more than one monitor, stitched in their current
layout, or a custom region) and **Windows** (a single window, even if covered or minimized). Switch tabs with `Tab` or a click, choose with
clicks, the arrow keys or the mouse wheel, then click **Take** (or press Enter) or **Cancel** (Escape). The cursor is
omitted. Images are saved under `$XDG_RUNTIME_DIR/pila-screenshots` (last 10 kept until logout) and
handed to the app.

**App global shortcuts (portal):** Apps requesting global shortcuts through the portal (such as
push-to-talk in voice chat or start/stop in a recorder) work regardless of which window is focused.
On first request, Pila opens a panel showing the app's suggested keys. Pick an entry with arrows or
clicks and press your desired shortcut (using Ctrl, Alt, or Super, or a non-typing key like F1–F12
or a media key), or press Backspace to leave it unbound, then click **Save** (Enter) or **Cancel**
(Escape). Save takes effect only half a second after the panel appears, so an Enter typed into an
app as it pops up doesn't confirm it. Keys already bound by Pila or another app are rejected. Choices are saved in
`~/.local/state/pila/app-shortcuts.json` (and can be edited later if the app offers a configure
button). Bound keys go exclusively to that app, not to the focused window, and are ignored while
locked or while an app inhibits shortcuts.

**Screen color picker (portal):** When an app (GTK color chooser, GIMP, Inkscape) asks the portal
to pick a color, the pointer turns into a crosshair with a top banner. Click any pixel to sample it
or press Escape to cancel; apps receive no clicks or keys while picking. From the keyboard, the
arrows move the pointer 10 pixels (one with `Ctrl`), on and on while held, and `Enter` or `Space`
samples the pixel under it.

**Screen sharing (portal):** Browsers, OBS, and video call apps share the screen through
`xdg-desktop-portal`, which routes directly to Pila's built-in PipeWire backend (no
`xdg-desktop-portal-wlr` needed). When an app asks to share, Pila shows a modal picker naming the
app with live previews across two tabs, the panel the same size whatever it offers:

- **Screens:** Draws the monitors as they're laid out, each with its name and resolution
  (defaulting to the one under the pointer), with a **Region** button under them to share a
  custom rectangle. Choosing **Region** hides the picker and turns the pointer into a
  crosshair; drag a rectangle on a monitor (a top banner shows its dimensions in pixels, rounded
  down to even numbers, as video encoders need them) and release to start sharing, or press
  Escape to return to the picker. From the keyboard, the first arrow puts a rectangle in the
  middle of the monitor under the pointer; the arrows move it 10 pixels (one with `Ctrl`),
  `Shift`+arrows resize it (held, an arrow goes on), and `Enter` shares it. While active, a thin accent-colored outline marks the shared
  region on screen without appearing in the stream.
- **Windows** (when the app supports window sharing): Lists all windows, a row each with a small
  live preview and the title, in most-recently-used order, including minimized windows and those on other workspaces. A shared window streams at its
  own size and keeps updating while covered, minimized, or on another workspace; closing the window
  ends the share.

Switch tabs with `Tab` or a click (each tab remembers its selection), pick with arrows, clicks or
the mouse wheel, and confirm with **Share** (Enter) or **Cancel** (Escape). **Share** (and **Take**,
and **Remember** below) only become active half a second after the picker appears, and look dimmed
until then, so keys typed into an app as it pops up can't share the screen. Nothing streams until
you confirm, locking the screen cancels an open picker and pauses updates to active window shares,
and the cursor is included according to the app's request. A sandboxed app with a picker already
waiting (for a share or a screenshot) can't queue another, and at most 8 wait in all: past that, its
requests fail. Requires `xdg-desktop-portal`, `pipewire`, and a session D-Bus bus (set up by your
login manager or `pila-session`; not available in nested mode).

**Remembering a share:** When an app asks the portal to remember its share (recorders such as Kooha
and OBS do), the picker shows a **Remember** toggle below the monitors or windows, off by default
(press `R` or click it). When enabled, future share requests from that app automatically reuse the
same monitor, region, or window (matched by app ID and title) without showing the picker again. If
the remembered target is no longer available (for example, a monitor was unplugged or the window was
closed), the picker reopens with **Remember** enabled; turning it off forgets the saved grant.
Remembered shares never start while the screen is locked. An app shares at most 4 things at a time
(apps outside a sandbox count as one; 16 for all apps together); a share past that fails, until one
of its others ends. Persistent grants are saved in `~/.local/state/pila/screen-shares.json`, while
per-run grants stay in memory. List saved grants with `pila msg screen-shares`, and revoke them with
`pila msg forget-screen-share <id>` (or `all`), or on the Rules page of [the settings
app](#the-settings-app).

**Direct screen capture permissions:** Unsandboxed Wayland tools such as `grim`, `wf-recorder`, and
screen lockers that blur a screenshot capture the screen directly via `wlr-screencopy` or
`ext-image-copy-capture` without going through the desktop portal. (Sandboxed apps, such as
Flatpaks, never see these protocols, but [X11 apps aren't sandboxed](#games-and-x11-apps).) By
default, any unsandboxed program is allowed. To require confirmation before an unlisted program
captures the screen, enable `[permissions]` and add `[[permission]]` rules for tools you trust:

```toml
[permissions]
enforce = true

[[permission]]
executable = "/usr/bin/grim"
access = "allow"

[[permission]]
executable = "/usr/bin/wf-recorder"
access = "allow"
```

- **Rules:** Each `[[permission]]` rule matches a client's executable path using `*` wildcards.
  Rules are evaluated in order and the last matching rule wins (`access` is `"allow"`, `"ask"`, or
  `"deny"`). Your config file is the only place permissions persist across sessions; saving edits
  reloads and re-evaluates rules immediately, including for programs previously allowed via the
  prompt.
- **Prompts:** When an unlisted program (or one matched by `access = "ask"`) tries to capture, Pila
  shows a modal prompt displaying its name and executable path:
  - Press `Enter` or click **Allow** to grant access until you log out or Pila restarts (even if the
    program exits and starts again). Once allowed, the program can capture the screen or any window,
    regardless of which it asked for first. **Allow** only becomes active half a second after the
    prompt appears, and looks dimmed until then, so an `Enter` press typed into another app won't accidentally confirm it.
  - Press `Esc` or click **Deny** to refuse it. A denied client isn't prompted again until it
    reconnects.
  - Keys from virtual keyboards (`wtype`, on-screen keyboards) are ignored by all Pila prompts so a
    program cannot approve its own capture; answer using a physical keyboard or pointer.
  - A program that stops waiting for its capture before you answer doesn't take the prompt away:
    it stays while the program is running, and closes by itself once it exits. The capture it was
    waiting for is gone, though, and it may report that it failed (a Noctalia screenshot gives up
    after a second). After **Allow**, take it again: that one and every later one go through
    without a prompt. After **Deny**, its next attempt is refused without one.
  - While the screen is locked, programs that would prompt are automatically denied.
- **Changing your mind:** An Allow lasts until you log out. To take it back sooner, or to refuse a
  program every time, add a `"deny"` rule for it: a saved config takes effect at once, stopping its
  captures. Enabling `enforce = true` while captures are already running immediately stops any
  capture that isn't permitted by a rule or grant. Portal screen sharing and
  screenshots are unaffected and always use Pila's picker.

*Security note:* Because Pila checks the client's executable path (`/proc/<pid>/exe`), this feature
guards against unexpected programs rather than a determined attacker. **Executable-path rules do not
protect against malicious code already running as your user:** such a process could impersonate an
allowed binary using a private mount namespace or `LD_PRELOAD`, edit `config.toml` directly, or
`exec` an allowed binary over its existing Wayland connection (the path is inspected when the client
first captures). Note also that interpreters share one executable path across all scripts (allowing
`python3` allows every Python script), and on NixOS store paths change on upgrade (use a wildcard
such as `/nix/store/*-grim-*/bin/grim`). A program upgraded while running retains its original path.

**Capture indicator:** Whenever anything captures the screen—through the portal (browsers, OBS,
Kooha) or directly (`grim`, `wf-recorder`), regardless of whether `[permissions] enforce` is
enabled—Pila makes it visible in three ways:

- **Screen indicator:** A small accent-colored square appears at the top-center edge of each
  captured monitor (for a captured window, the monitor it is on). It is rendered only on screen and
  never appears in the capture itself. One-shot screenshots light the indicator for about a second.
  Disable it with `indicator = false` under `[permissions]`. Note that while it shows, a fullscreen
  game or video on that monitor is composited: no direct scanout, no tearing.
- **System tray icon:** An accent-colored square appears in the system tray (waybar's `tray` module
  or any bar hosting `StatusNotifierItem`s) only while a capture is active. Hover to see which
  program is capturing what, and open its menu to **Stop** any capture. Stopping a portal share
  notifies the app as if the monitor were unplugged; stopping a direct capture terminates it and
  blocks that client from capturing again until it restarts (so a recorder won't immediately retry).
  Disable it with `tray = false` under `[permissions]` (requires a session D-Bus bus).
- **IPC and custom Waybar module:** `pila msg captures` lists all active captures (program, target,
  and protocol) along with the most recently ended capture and how long ago it finished, so even a
  brief screenshot can still be identified afterward. To show active captures in a custom Waybar
  module instead of the tray icon (displaying `●` and the app's name, or the number of apps when
  several capture, full details in the tooltip, and hiding itself when idle; style it in your
  `style.css` as `#custom-pila-captures.capturing`), add:

```jsonc
"modules-right": ["custom/pila-captures", ...],
"custom/pila-captures": {
    "exec": "pila msg --waybar captures",
    "return-type": "json",
    "escape": true,
    "restart-interval": 5
}
```

Screenshots taken through Pila's own portal picker are not listed as captures.

## Portals, polkit, and the keyring

Desktop apps expect three session services that full desktop environments start automatically:
desktop portals (file chooser, etc.), a polkit authentication agent (administrator password
prompts), and a keyring (saved passwords). Apart from its own screen-sharing, screenshot, and
global-shortcut portals, Pila doesn't implement these; standard tools provide them. On a TTY, Pila exports `WAYLAND_DISPLAY`, `DISPLAY`, `XAUTHORITY`,
`XDG_CURRENT_DESKTOP=pila`, `XDG_SESSION_TYPE`, `PILA_SOCKET`, and `[environment]` to D-Bus and
`systemd --user` automatically, so you don't need `dbus-update-activation-environment` in
`autostart`.

**Portals.** `xdg-desktop-portal` selects backends via `pila-portals.conf` (matched by
`XDG_CURRENT_DESKTOP`). Pila's default `/etc/xdg/xdg-desktop-portal/pila-portals.conf` routes
`ScreenCast`, `Screenshot`, and `GlobalShortcuts` to Pila and everything else (like the file
chooser) to `xdg-desktop-portal-gtk`. If you prefer GNOME's file chooser, install
`xdg-desktop-portal-gnome` and Nautilus and create `~/.config/xdg-desktop-portal/pila-portals.conf`.
Because a user file replaces the system file completely, keep the three `pila` lines intact:

```ini
[preferred]
default=gnome;gtk
org.freedesktop.impl.portal.ScreenCast=pila
org.freedesktop.impl.portal.Screenshot=pila
org.freedesktop.impl.portal.GlobalShortcuts=pila
# These require GNOME Shell when using the GNOME backend.
org.freedesktop.impl.portal.Access=gtk
org.freedesktop.impl.portal.Notification=gtk
org.freedesktop.impl.portal.Inhibit=gtk
```

Log out and back in, or run `systemctl --user restart xdg-desktop-portal`.
- **Qt apps:** set `QT_QPA_PLATFORMTHEME = "xdgdesktopportal"` under `[environment]` to use the
  portal file chooser.
- **Firefox:** set `widget.use-xdg-desktop-portal.file-picker` to `1` in `about:config`.
- **Dark mode (GTK 4):** run `gsettings set org.gnome.desktop.interface color-scheme prefer-dark`
  (read by both GTK and GNOME portal backends).

**Polkit agent.** Apps requiring privilege elevation (`pkexec`, disk utilities, software managers)
need a running polkit agent; `pila-desktop` doesn't install one, so without one `pkexec` fails
immediately. Install one, such as `mate-polkit`, and add it to `autostart` (remember that defining
`autostart` replaces the default list, so keep the default tools you want):

```toml
autostart = [
    "swaybg",
    "waybar",
    "mako",
    "swayidle -w timeout 900 'swaylock -f' timeout 1200 'pila msg action power-off-monitors' before-sleep 'swaylock -f'",
    "/usr/libexec/polkit-mate-authentication-agent-1",
]
```

That's its path on Debian, Ubuntu, and Fedora; on Arch, it's
`/usr/lib/mate-polkit/polkit-mate-authentication-agent-1`. `lxqt-policykit-agent` and `polkit-gnome`
work too, though you should only run one agent at a time.

**Keyring.** Apps that store passwords over `libsecret` (browsers, mail clients, Git) use a Secret
Service provider such as GNOME Keyring or KeePassXC (with Secret Service enabled). To unlock GNOME
Keyring automatically at login, ensure your display manager's PAM config (e.g., `/etc/pam.d/greetd`)
includes `auth optional pam_gnome_keyring.so` and `session optional pam_gnome_keyring.so auto_start`.
It normally starts via D-Bus activation; if not, add
`gnome-keyring-daemon --start --components=secrets` to `autostart`.

## Locking the screen and idling

Any lock screen implementing `ext-session-lock` works (`swaylock`, or a desktop shell's built-in
locker). `Mod+L` locks the screen with `swaylock` by default; bind it to another locker in
`[bindings]` if you use one. While locked, only the lock screen receives keyboard and pointer
input and Pila's bindings are disabled, but for `switch-layout`, `power-off-monitors`,
`power-on-monitors` and `spawn` bindings with `allow-when-locked = true` (the default volume,
brightness and media keys; `Ctrl+Alt+F1..F12` VT switching still works too). Only your own
keyboard types there: keys from programs (`wtype`, on-screen keyboards, an input method) are
ignored while locked, so no program can type into the password field, run a binding or wake the
monitors. An on-screen keyboard can't unlock the screen for that reason.

Idle timeouts are handled by `swayidle`, which the default `autostart` runs to lock the screen with
`swaylock` after 15 minutes of inactivity and before system sleep, and to power off monitors after
20 minutes. Any input wakes the monitors (consuming that first key or click).

Apps can keep the session awake in two ways:
- **Wayland (`idle-inhibit`):** used by `mpv` and other video players; keeps the session awake while
  the app's window is visible (on the current workspace and not minimized).
- **D-Bus (`org.freedesktop.ScreenSaver`):** used by Firefox, Chromium, video-call apps, and Flatpaks
  via the portal; keeps the session awake regardless of where the window is. Apps calling
  `SimulateUserActivity` over D-Bus also reset the idle timer just like real input, while the screen
  is unlocked (it doesn't keep a locked screen awake).

Run `pila msg idle-inhibitors` to see which apps are currently keeping the screen awake (handy for
spotting a forgotten browser tab playing video); Pila also logs each request made over D-Bus (`an app
inhibits idling`). Note that inhibiting is up to the app—a web page rendering video on its own may
not request it.

To change idle timings or disable automatic locking, edit the `swayidle` entry in `autostart`
(`autostart` runs once, at login: changes take effect on the next login, or restart `swayidle`
yourself with the new arguments):

```toml
autostart = [
    "swaybg",
    "waybar",
    "mako",
    # Lock after 5 minutes, turn monitors off after 10, lock before sleep.
    "swayidle -w timeout 300 'swaylock -f' timeout 600 'pila msg action power-off-monitors' before-sleep 'swaylock -f'",
]
```

See `man swayidle` for additional hooks (`idlehint`, logind `lock`/`unlock`). `before-sleep`
requires logind (systemd or elogind), while inactivity timeouts work anywhere. If your desktop
shell manages idle and locking itself, simply omit `swayidle` from `autostart`. You can also use
`wlopm --off '*'` with a matching `resume 'wlopm --on "*"'` hook instead of
`pila msg action power-off-monitors`. Legacy configs containing `[idle] monitors-off` still load
with a warning pointing to the equivalent `swayidle` line.

**If the lock screen crashes:** For security, the session remains locked, black. Press the binding
that starts that locker (`Mod+L` for `swaylock`): a binding whose command runs the program that
held the lock runs then, and only it, so a new lock screen takes over (one that runs a script of
yours isn't recognized: name the program in the binding). Otherwise switch to an
unused TTY (`Ctrl+Alt+F3`, or another free VT), log in, and launch a new locker on Pila's display, for example:
`WAYLAND_DISPLAY=wayland-1 swaylock` (check `ls $XDG_RUNTIME_DIR` for the socket name). Unlocking
it restores your session.

## Games and X11 apps

**Xwayland:** X11 apps (legacy programs, Steam, many games) run via Xwayland, started automatically
on demand when the first X11 client connects. `DISPLAY` is always exported, but no X server runs
until needed. Access is authenticated with a per-session cookie in `XAUTHORITY` (stored under
`$XDG_RUNTIME_DIR`, readable only by your user; Flatpak apps with X11 permission receive it through
Flatpak). Clipboard sharing works both ways between Wayland and X11, and games can lock or confine
the pointer. If Xwayland hangs and Pila with it, Pila ends it after a few seconds: the X11 apps open
are lost, Wayland ones go on, and the next X11 app starts it again.

**X11 apps aren't sandboxed:** X11 has no boundary between apps. Any X11 app, a Flatpak with X11
permission included, can read the clipboard at any time (whatever app copied it), see the keys typed
into other X11 windows and capture their contents. The limits Pila puts on sandboxed apps hold only
over Wayland. To keep X11 apps out altogether, disable Xwayland (below).

Once launched, Xwayland normally stays running until Pila exits. To shut it down automatically when
no X11 clients remain (restarting if another opens later):

```toml
[xwayland]
idle-timeout = 10   # seconds
```

Note that background X11 daemons (settings daemons, XIM) keep Xwayland alive, and shutting Xwayland
down resets X-server state such as `xrdb`, `setxkbmap`, or `xmodmap`, so leave `idle-timeout` unset if
your startup scripts rely on those.

To disable X11 completely (no `DISPLAY`, no `XAUTHORITY`, encouraging dual-backend apps to use
Wayland):

```toml
[xwayland]
enabled = false
```

If disabled via live reload while X11 apps are already open, Xwayland stays alive until they close
(with `idle-timeout`) or Pila exits, while newly launched apps won't see `DISPLAY`. Leaving
Xwayland uninstalled has the same effect.

**Keyboard grabs and shortcuts inhibition:** Fullscreen VMs, remote desktops, and apps using
`keyboard-shortcuts-inhibit` or `XGrabKeyboard` receive Pila's keybindings, `Mod`+click and
touchpad gestures while focused (except `quit`, `confirm-quit` and `toggle-shortcuts-inhibit`, so
`Mod+Shift+E` and `Mod+Escape` still work). `Mod+Escape` gives Pila its keys back while the window stays
focused, until it's pressed again or the app asks again; clicking another window always releases
focus.

**X11 launchers:** Launchers like `dmenu` (`launcher = "dmenu_run"`) receive keyboard focus when
opened (even over Wayland windows) and return focus on close, while X11 menus and tooltips don't
steal focus, nor do Wine's, which look like a launcher to X but are set on a window or ask not to
be focused.

**X11 window requests:** An X11 app can make its window always on top, show it on all workspaces,
or ask for attention (`_NET_WM_STATE`), as Pila's own actions do. It can also put its window on all
workspaces through `_NET_WM_DESKTOP` (as `wmctrl -t -1` does); a single workspace asked that way
is ignored, and the window stays where it is. An app bringing one of its windows
to the front (`_NET_ACTIVE_WINDOW`) gets it only while one of its windows has the focus, and not
for a request older than your last input there; otherwise the window is marked urgent, as a Wayland
app's request without user input is. A taskbar or `wmctrl -c` closing an X11 window
(`_NET_CLOSE_WINDOW`) asks the app as the close button does.

**X11 focus stealing:** An X11 window that opens without your asking (a popup that took long to come
while you went on typing in another X11 window, or one its app opens in the background) doesn't take
the keyboard: it opens just below the window you're in, marked urgent. Pila tells by the time of the
app's last input, which most X11 toolkits and Wine give (`_NET_WM_USER_TIME`); a window whose app
gives none (`xterm`) takes the focus as any window does. Palettes and toolbars open unfocused on top,
and docks, desktop windows and notifications never take the keyboard. A window rule's
`open-focused = true` lets an app's windows take the focus whatever their time.

**X11 window places:** An X11 window opens where its app asks if it gives a place
(`xterm -geometry +100+50`), else centered like any window; an app moving its own floating window
(Wine, a game going to the top-left corner) moves it. A window with Pila's title bar is kept low
enough for the bar to stay on its monitor; a borderless window of the monitor's size covers it,
panels included. Maximized, fullscreen and snapped windows stay where Pila put them. X11 apps also
learn what panels leave of the screen (`_NET_WORKAREA`), so Wine, Qt and Java apps maximize and
open their menus clear of them.

**Steam game rule example:** Disable window animations for Steam games:

```toml
[[window-rule]]
app-id = "steam_app_*"
animations = false
```

**Variable refresh rate (VRR):** Set `adaptive-sync = true` inside an `[[output]]` block on
monitors that support it.

**Direct scanout:** On a TTY (primary-GPU monitors), when a fullscreen game or video is the sole
visible surface on a monitor, Pila hands its buffer directly to the display hardware without
compositing, saving GPU work and battery. If a fullscreen app flickers or shows wrong colors, set
`direct-scanout = false` (applies immediately on save).

**Screen tearing:** Games with vsync disabled (or Vulkan immediate present mode) can present frames
immediately instead of waiting for vblank: lower latency, at the price of tearing. Pila allows
tearing on a TTY while the game is fullscreen and nothing else on that monitor changes (moving the
pointer over it reverts to vsync). Games with vsync enabled never tear. Set `tearing = false` to
disable tearing globally.

**Late rendering:** On a TTY, Pila delays compositing each frame until later in the refresh period
(at the latest, half a period before the next refresh), rather than drawing right after the previous
one, so recent app frames and pointer motion make it onto the screen one refresh sooner. The safety
margin adapts dynamically to recent CPU and GPU frame times; if a frame misses anyway, Pila
temporarily falls back to immediate drawing on that monitor for two seconds. Late rendering pauses
automatically during animations, briefly after a window or layer opens or a window resizes, and
during tearing or adaptive sync. Set `render-late = false` to disable it.

## Window and layer rules

Rules customize individual windows or layer surfaces. A `[[window-rule]]` matches by `app-id`,
`title`, or `tag` (the app's xdg-toplevel-tag; supporting `*` wildcards) and can override: `animations`, `open-on-workspace`,
`open-on-output`, `open-focused`, `open-size`, `open-position`, `open-maximized`, `open-fullscreen`,
`open-always-on-top`, `open-on-all-workspaces`, `title-bar`, `corner-radius`, `opacity`, `blur`, `popup-blur`,
`popup-corner-radius`, `shadow`, and `block-out-from`. An app that sets no app ID (some toolkits leave
it to the app, and not every app sets one: `pila msg windows` shows it empty) is matched by
`app-id = ""`, which matches only such windows. Rules re-evaluate whenever a window's title or app ID changes
(such as a browser switching tabs) and when the config is reloaded, except for the `open-*` keys,
which act when the window opens. A `[[layer-rule]]` matches bars, launchers, and notifications
by `namespace` and controls `animations`, `blur`, `opacity` (0.1 to 1.0, its menus too; the blur
behind stays), and `block-out-from`. `pila msg layers` lists the
namespaces of the layer surfaces shown now: open the panel or launcher you want a rule for, then
run it.

`block-out-from = "capture"` keeps a window (its menus too) or a layer surface out of every
capture: screen shares, recordings, screenshots, the color picker and the share picker's previews
show a black box where it is, and a capture of that window alone is black. It shows on the screen
as usual. Use it for a password manager, or for notifications during a screen share:

```toml
[[window-rule]]
app-id = "org.keepassxc.KeePassXC"
block-out-from = "capture"

[[layer-rule]]
namespace = "notifications"
block-out-from = "capture"
```

`title-bar = false` hides Pila's title bar; `title-bar = true` puts it on a window that draws its
own decorations, for an app whose window can't be resized or maximized with the mouse otherwise
(its own header then sits below Pila's bar). A header bar with an app's own buttons in it (most
GNOME apps) is part of the app, and stays with `title-bar = false`. A GTK app that wants a window
with no title bar at all (a splash screen, a launcher) can't tell Pila so on Wayland, and gets one:
`title-bar = false` takes it off.

```toml
[[window-rule]]
app-id = "kitty"
opacity = 0.95
blur = true

[[window-rule]]
app-id = "thunderbird"
open-on-workspace = 3
```

By default, new windows open centered on the monitor under the pointer, and dialogs centered over
the window they belong to (on its monitor and workspace); closing a dialog focuses that window
again. `open-on-output` targets a specific
monitor by connector (`eDP-1`) or make/model (`"Make Model"`, same as `[[output]]`), falling back
to the pointer's monitor if unavailable. `open-focused = false` opens a window without stealing
keyboard focus. Combining both is useful for keeping background or development windows (such as a
nested Pila instance, whose app ID is `pila`) out of your way:

```toml
[[window-rule]]
app-id = "pila"
open-on-output = "eDP-1"
open-focused = false
```

Run `pila msg windows` to inspect every window's `app_id` and `title`. See `config.example.toml`
for all rule fields.

## Scripting with `pila msg`

`pila msg` queries a running Pila instance and executes any bindable action:

```bash
pila msg windows                          # list all windows with ID, app ID, title, and workspace
pila msg focused                          # show the focused window
pila msg workspaces                       # list workspaces, how many windows each has, the active one
pila msg layers                           # list bars, launchers, notifications by namespace
pila msg --json outputs | jq              # inspect monitors as JSON
pila msg action workspace 2               # run any [bindings] action
pila msg focus <id>                       # focus a window by ID
pila msg close <id>                       # close a window by ID
pila msg minimize <id>                    # minimize a window (focus restores it)
pila msg switch                           # inspect active Mod+Tab switcher state
pila msg screen-shares                    # list remembered app screen shares
pila msg forget-screen-share <id>         # revoke one remembered share (or `all`)
pila msg captures                         # list active screen captures and the most recent one
pila msg idle-inhibitors                  # list apps currently keeping the screen awake
pila msg --json subscribe                 # stream every change: windows, workspaces, outputs, ...
pila msg version                          # show Pila's version
```

Always pass `--json` in scripts; plain-text formatting is for human reading and may change. Bars and
daemons should use `subscribe` instead of polling. Full socket and schema details are in
[IPC.md](https://github.com/igalmarino/pila/blob/main/docs/IPC.md).

## Troubleshooting

**Logs:** Session logs are written to `~/.local/state/pila/pila.log` (or
`$XDG_STATE_HOME/pila/pila.log`), with the previous run in `pila.log.old`. Under systemd, logs also
go to the journal (`journalctl -t pila -b`), each line at its level, so `journalctl -t pila -b -p
warning` lists only the warnings and errors. For verbose logging, start with `RUST_LOG=debug`
(e.g., `RUST_LOG=debug pila-session` on a TTY, or `RUST_LOG=debug scripts/tty` from source).
`PILA_DEBUG_DAMAGE=1` tints red what each frame redraws.

**`pila-report`:** Generates `pila-report.txt` containing the Pila version, OS/GPU/monitor info,
config validation result, and the tail of the log (redacting your username, hostname, and home
directory). Nothing is uploaded automatically; inspect the file before attaching it to a bug report.

**`pila-check`:** Runs a hardware smoke test and frame-time benchmark of about two minutes on
a spare TTY (`Ctrl+Alt+F3`) without disturbing your running session. It launches Pila with your monitors and
input config, runs real programs through windows, workspaces, captures, blur, and fullscreen,
checks that Pila's open files and GPU memory don't keep growing, exits automatically, and prints `PASS`/`FAIL` along with CPU/GPU frame times and display latency. Logs go
to `~/.local/state/pila/pila-tty.log` (with `--nested`, `pila-check.log` there). It ends with the link to a test report, which is worth
sending even when everything passed. Run `pila-check --nested` to test inside a window,
`PILA_CHECK_RENDER_LATE=false pila-check` to compare with late rendering disabled, or
`pila-check --help` for all options. If Pila refuses your config, `pila-check` says why and stops,
rather than testing Pila's defaults.

| Problem | What to check |
|---|---|
| Pila session won't start | Log into another desktop session and check `~/.local/state/pila/pila.log`. Run `pila --check-config` to rule out config errors. |
| Notification says the config is invalid | Fix the reported line and save again, or run `pila --check-config`. Remember that keybindings must be under `[bindings]`. |
| Config edits don't take effect | The saved file has an error, so Pila kept the last valid config. `pila msg config` or `pila --check-config` shows the exact line and error (notifications require a running notification daemon). |
| Holding volume or brightness keys only steps once | Use table syntax with `repeat = true`: `"XF86AudioRaiseVolume" = { action = "spawn wpctl set-volume -l 1 @DEFAULT_AUDIO_SINK@ 5%+", repeat = true, allow-when-locked = true }` (the defaults already repeat; a binding of yours replaces the whole default, so keep `allow-when-locked = true` to use it on the lock screen). |
| Volume, brightness, or media keys do nothing | Defaults use `wpctl` (`wireplumber`), `brightnessctl`, and `playerctl`. Install them or rebind the keys (e.g., `pactl` on PulseAudio). Media keys require an MPRIS-compatible player. Pila shows a one-time notification when a bound program is missing (default `autostart` tools are skipped quietly). |
| `Mod+Shift+S` or `Mod+Ctrl+S` does nothing | Install `grim` (plus `slurp` and `wl-clipboard` for region capture). Pila notifies you of a missing `wl-copy`, or of `grim` on `Mod+Ctrl+S`; in the `Mod+Shift+S` pipeline a missing `grim` or `slurp` shows only in the log. |
| Clicking links in the terminal does nothing | Install `xdg-utils` (provides `xdg-open`). |
| No notifications from Pila | Make sure a notification daemon (such as `mako`) is running on the session bus; Pila logs once if none is found. |
| Administrator password prompts fail (`pkexec` exits immediately) | Start a polkit authentication agent from `autostart` (see [Portals, polkit, and the keyring](#portals-polkit-and-the-keyring)). |
| Screen sharing or app screenshots fail, or no picker appears | Install `xdg-desktop-portal` and `pipewire`, and launch via your login manager or `pila-session` (not nested). If you have a custom `~/.config/xdg-desktop-portal/pila-portals.conf`, ensure it sets `ScreenCast=pila`, `Screenshot=pila`, and `GlobalShortcuts=pila` (not `wlr`). |
| Desktop shell fails to turn off monitors on idle | Some shells run `wlr-randr --off` without an output name. Use `pila msg action power-off-monitors` instead. |
| X11 apps won't start | Install `Xwayland`; check the log for startup errors. If it says the X11 socket directory isn't root's or yours, fix `/tmp/.X11-unix` (owned by root, mode `1777`, not a symlink). |
| Title bars show no text | Install at least one TrueType or OpenType font. |
| Stuck on a locked screen after locker crashed | See [Locking the screen and idling](#locking-the-screen-and-idling). |
| `Mod+D` or tapping `Mod` does nothing | `launcher` is empty (`""`) or the configured launcher (`fuzzel` by default) isn't installed (Pila shows a one-time notification naming it). |
| No bar or terminal at login | Pila only launches programs in `autostart` and never auto-opens a terminal (`Mod+Return` opens one). Install `waybar` or add your preferred bar/terminal to `autostart`. |
| App needs `Mod` + mouse wheel | Unbind it with `"Mod+WheelScrollDown" = "none"` and `"Mod+WheelScrollUp" = "none"` under `[bindings]` (in nested mode, `Mod` is `Alt`). |
| Tapping `Mod` opens the launcher unexpectedly | Disable it with `"Mod" = "none"` under `[bindings]` (in nested mode, `Mod` is `Alt`). |
| Everything is slow on an NVIDIA GPU with nouveau, and the log's `GL Renderer` line says `llvmpipe` | Pila is drawing on the CPU. Install the GPU firmware (package `linux-firmware`) and Mesa's Vulkan drivers: since Mesa 25.1, OpenGL on Turing (GTX 16 / RTX 20) and newer runs on top of NVK, Mesa's Vulkan driver for NVIDIA. |
| Fullscreen window flickers or has wrong colors | Set `direct-scanout = false` (applies on save) and report the issue with `pila-report.txt`. |
| Screen froze | Switch to a free TTY (`Ctrl+Alt+F3`), log in, run `pkill pila`, and report the bug with the log. |
| Pila crashed back to the login screen | Report the bug with `pila.log.old` or `pila-report.txt` (look for the `"pila crashed"` line and backtrace). |

Report bugs on [GitHub Issues](https://github.com/igalmarino/pila/issues) (attaching
`pila-report.txt` or logs). Questions and feature ideas belong in
[Discussions](https://github.com/igalmarino/pila/discussions).
