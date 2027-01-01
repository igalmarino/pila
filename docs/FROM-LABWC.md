# Coming from labwc

What you have in labwc and where it goes in Pila. Checked against the manual pages of labwc 0.20.4
(`labwc-config(5)`, `labwc-actions(5)`). Both can stay installed: each has its own entry at the
login screen and its own configuration, and Pila doesn't read labwc's.

## Configuration files

| labwc (`~/.config/labwc`) | Pila (`~/.config/pila/config.toml`) |
| - | - |
| `rc.xml` | The whole file; Pila writes a commented one on its first start |
| `autostart` (a shell script) | `autostart` (a list of commands) |
| `environment` | `[environment]`, but the keyboard layout and cursor, which have sections of their own |
| `XKB_DEFAULT_LAYOUT`, `XKB_DEFAULT_OPTIONS`, ... | `[keyboard]` (the variables work too) |
| `XCURSOR_THEME`, `XCURSOR_SIZE` | `[cursor]` (the variables work too) |
| `themerc`, `<theme>` | `[colors]`, `[shadow]`, `corner-radius`, `button-layout` |
| `<desktops number="4">` | `workspaces = 4` (numbered, without names) |
| `<core><gap>` | `gaps` (around maximized windows too) |
| `<libinput>` | `[input.touchpad]`, `[input.mouse]`, `[input.trackpoint]` |
| `kanshi`, for the monitors' layout | `[[output]]` |
| `labwc --reconfigure` | Nothing: saving applies it, and a broken edit is refused |
| `labwc --exit` | `pila msg action quit` |

`pila --check-config` checks the file without starting Pila.

## Shortcuts

Keys are written out: `W-S-t` is `"Super+Shift+T"`. `Mod` is Super in a session and Alt in a window,
so `"Mod+..."` works in both. Of labwc's defaults, `Alt+Tab`, `Alt+F4`, `Alt+Space`, `Super+Return`,
and dragging with Super and a mouse button do the same in Pila. These differ:

| Action | labwc | Pila |
| - | - | - |
| Maximize | `W-a` | `Mod+M` |
| Show the desktop | `W-d` | `Mod+H` (`Mod+D` is the launcher) |
| Snap to halves and quarters | `W-<arrow>` | `Mod+<arrow>`, where up maximizes and down restores |
| Tap Super alone | Nothing | The launcher (`"Mod" = "none"` turns it off) |

To keep labwc's two, and for a binding of your own:

```toml
[bindings]
"Mod+A" = "maximize"
"Mod+D" = "show-desktop"
"Mod+E" = "spawn thunar"
```

`Execute` is `spawn`, `ToggleOmnipresent` is `toggle-all-workspaces`, `GoToDesktop` is `workspace`,
and `SendToDesktop` is `move-to-workspace`, which doesn't follow the window unless you add `follow`.
`allowWhenLocked` is `allow-when-locked`. The full list is in the
[manual](MANUAL.md#actions).

## Autostart

Each line of the script becomes an entry, without the `&` or the redirections:

```toml
autostart = [
    "swaybg -i ~/Pictures/wallpaper.jpg -m fill",
    "waybar",
    "mako",
    "swayidle -w timeout 300 'swaylock -f' before-sleep 'swaylock -f'",
]
```

Yours replaces Pila's default list (the same four tools), so keep the ones you want. Under systemd,
Pila starts `graphical-session.target` itself: no line is needed for it.

## Window rules

Find each window's name with `pila msg windows`. Unlike labwc's, Pila's patterns tell upper from
lower case, and `*` is the only wildcard.

| labwc's `<windowRule>` | Pila's `[[window-rule]]` |
| - | - |
| `identifier`, `title` | `app-id`, `title` |
| `serverDecoration="no"` | `title-bar = false` |
| Action `Maximize`, `SetFullscreen` | `open-maximized`, `open-fullscreen` |
| Action `SendToDesktop`, `MoveToOutput` | `open-on-workspace`, `open-on-output` |
| Action `MoveTo`, `ResizeTo` | `open-position`, `open-size` |
| Action `ToggleAlwaysOnTop`, `ToggleOmnipresent` | `open-always-on-top`, `open-on-all-workspaces` |

```toml
[[window-rule]]
app-id = "mpv"
open-on-workspace = 2
open-maximized = true
```

Rules can also set opacity, blur, corners, and animations, and hide a window from screen shares
([all the fields](MANUAL.md#window-and-layer-rules)).

## No equivalent in Pila

- **Menus:** no desktop menu, `menu.xml`, or pipe menus. The launcher and the bar take their place;
  a window's own menu is there, but can't be changed.
- **Mouse bindings:** only the wheel can be bound (`"Mod+WheelScrollUp"`); buttons and title bar
  clicks are fixed.
- **Focus follows the mouse,** and raising a window on focus after a delay: Pila is click to focus.
- **Openbox themes,** and fonts per element.
- **Windows:** shading, always on bottom, snap regions, edge resistance, placement policies, and
  maximizing in one direction.
- **Rules:** `skipTaskbar`, `skipWindowSwitcher`, `fixedPosition`, `matchOnce`, and conditions
  (`If`, `ForEach`).
- **Devices:** touchscreens, drawing tablets, and a keyboard layout per window.
- **Others:** the magnifier, HDR, virtual outputs, `<margin>`, `<privilegedInterfaces>` (Pila can ask
  about [screen captures](MANUAL.md#screenshots-and-screen-sharing) alone), and the `shutdown` and
  `xinitrc` scripts.

If you need one of these, say so in [Discussions](https://github.com/igalmarino/pila/discussions).
