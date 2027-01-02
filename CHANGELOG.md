# Changelog

## Unreleased

- **Changed (breaking):** two fields of `pila msg --json` have a name of their own, and the IPC
  `protocol` is now 4:
  - A capture's `protocol` (in `captures`, its events and `last`) is now `source`, as in
    `idle-inhibitors`: `protocol` is the IPC's version, in the same answer.
  - A workspace's `windows`, a number, is now `window_count`: everywhere else `windows` is a list.

  A script reading `.captures[].protocol` or `.workspaces[].windows` reads the new names instead.
- **Changed (breaking):** `[permissions]` is now `[capture]` and `[[permission]]` is
  `[[capture-rule]]`, as `[[window-rule]]` and `[[layer-rule]]`: they're about screen capture alone.
  The keys in them (`enforce`, `indicator` and `tray`; `executable` and `access`) are the same. Pila
  still reads the old names, with a warning to rename them, but not both in one file; Pila Settings
  writes the new name in the old one's place.
- **Changed (breaking):** in `[colors]`, `icon` and `icon-inactive` are now `text` and
  `text-inactive`: they color titles and the panels' text as well as the buttons, and `icon` in
  `button-layout` is an app's icon. Pila still reads the old names, with a warning to rename them;
  Pila Settings writes the new name in the old one's place. `pila msg --json colors` gives `text`
  and `text_inactive`, no longer `icon` and `icon_inactive`. Noctalia's template has the new names: a colors file it wrote before keeps
  working, and is written with them at its next palette change.
- **Removed (breaking):** `[idle]` (`monitors-off`) and `[wallpaper]` (`image` and `fit`), which did
  nothing but warn. A config with either is now an error, as with any unknown name: Pila starts with
  the defaults until it's taken out. `pila --check-config` names it. swayidle turns the monitors off
  and swaybg draws the wallpaper, both from `autostart`:
  `"swayidle -w timeout 900 'pila msg action power-off-monitors'"` and
  `"swaybg -i ~/Pictures/wallpaper.jpg -m fill"`.
- **Changed (breaking):** an action and its argument are separated by a space alone. A dash also
  worked for some of them, without being documented: write `focus-output next`, `move-to-output prev`,
  `workspace 3`, `workspace back`, `move-to-workspace 2` and `snap-toward left` instead of
  `focus-output-next`, `move-to-output-prev`, `workspace-3`, `workspace-back`, `move-to-workspace-2`
  and `snap-toward-left`, which are now errors. `workspace-next`, `workspace-prev`,
  `move-to-workspace-next` and `move-to-workspace-prev`, which the configs Pila wrote have, are still
  read; new configs have them with a space.
- **Arch:** `pila-desktop` now also installs Xwayland, the desktop portals, PipeWire, and `xdg-utils`,
  so X11 apps, screen sharing, file choosers, and links work without adding packages by hand, as
  they already did on Debian and Fedora.
- **Fixed:** On a monitor with a fractional scale, a bright line a pixel tall could show between a
  title bar and its window, depending on where the window was; with
  `rounded-corners = "all"`, the bottom corners' last row could stay square, and the blur behind a
  window could end a pixel past it or short of it.
- **Fixed:** `scripts/check`, when Pila didn't start (run from a graphical session, for one), judged
  the log an earlier run had left as if it were the new one's. It now says so and stops.

## 1.0.0-beta.1 (2027-01-01)

The first beta of 1.0: mostly fixes, to windows and input, monitors, X11 apps, screen sharing and
Pila Settings. New: app icons in title bars, opacity for bars and panels, the color picker and the
region to share worked from the keyboard, and `pila msg layers`.

To adapt when updating (each is a `(breaking)` entry below, with the details):

- `[animations] speed` is now `slowness`, and `[cursor] hide-after-inactive-ms` is
  `hide-after-inactive`. The old names are still read, with a warning.
- In `[[window-rule]]`, `size`, `position`, `always-on-top` and `all-workspaces` are now
  `open-size`, `open-position`, `open-always-on-top` and `open-on-all-workspaces`. The old names are
  still read, with a warning.
- The action `snap left` (and `right`, `up`, `down`) is now `snap-toward left`. The old one is still
  read, with a warning.
- Scripts reading `.shares` from `pila msg --json screen-shares` read `.target` instead.
- `pila -c CMD` runs `CMD` after the config file's own `autostart`, no longer instead of it.
- The packages need Ubuntu 26.04, Debian 13 or Fedora 45.

Known: on a 4K monitor with an integrated GPU, a fullscreen app that draws in shared memory (`foot`)
can still make it miss some refreshes. Touchscreens, drawing tablets and monitors on a second GPU
are still to come or to be tested on real hardware.

- **Fixed:** windows and input:
  - A popover opened from a menu's item could be refused, when its app asked for it just after the
    menu closed: Rename in Nautilus's context menu did nothing the first time, and left Nautilus
    not answering clicks (#98). The same for a popover opened from a panel's menu.
  - A window maximized, made fullscreen or snapped (by a key, a taskbar or its app) while it was
    being dragged went on with the pointer at that size, out of place. It now stays there until
    the pointer moves some way, then comes back at its size under it, as when a maximized window
    is dragged. Done while it was being resized, it could end up at the resize's size, or
    displaced: it now stays maximized or snapped.
  - The screen could lock or turn off during a video: an app that inhibited idling twice for one
    window and gave one back was taken as inhibiting no more.
  - With the monitors turned off by idling and then unplugged, the next key or click was lost
    though the screen left was on.
  - A keyboard layout with a typo, saved while an on-screen keyboard was in use, left the real
    keyboard on that program's keymap.
  - Two monitors turned off and on again, or unplugged and plugged in together, could swap windows:
    those of the first to go came back on the second. Each now goes back to its own.
  - Switching workspace with the button still held on a window that had just closed itself or been
    minimized left the keyboard on no window. It now goes to one on that workspace.
  - A window being resized while another monitor was unplugged, turned off or rearranged could
    jump in size by a monitor's width, and one being moved, put back with Escape, end up off the
    screen. The drag now ends there, the window as it was.
  - After closing a panel of Pila's from the keyboard (the quit question, the shortcuts, the
    window switcher, the color picker, a question to share), the first click or scroll was lost if
    the pointer hadn't moved since.
  - `Mod+Tab` given up with Escape while the desktop was shown (`Mod+H`) left `Mod+H` unable to
    bring the windows back.
  - A dialog opened by a minimized window couldn't be minimized.
  - A window's minimized dialog stayed on its monitor when the window was sent to another. It now
    goes along, and comes back there.
  - A window on all workspaces (`Mod+P`) sent to the workspace shown (`Mod+Shift+` its number)
    stayed on all of them. It's now on that one alone, as when it's sent to any other.
  - Escape while dragging a window out of fullscreen forgot the half of the screen it was snapped
    to before.
  - A lock screen that gave up as it was starting, before the screen was locked, left it locked and
    black with nothing to unlock it. The session now goes back to unlocked.
  - On the lock screen, a scroll or modifier tap bound with `allow-when-locked = true` did nothing;
    and a lock screen that crashed couldn't be started again by a binding whose command does more
    than run it (`spawn playerctl pause; swaylock`).
  - A binding to a digit of the keypad (`Mod+KP_1`) never ran with Num Lock on.
  - A click on the border of a snapped window, or a resize given up with Escape, left it no longer
    snapped, so restoring it didn't bring it back to its size.
  - Dragged to the edge between two monitors, a window hardly ever snapped: the pointer had to be
    dropped within 2 pixels of it, with nothing to stop it there. It's now 24 on either side.
  - A window that can't be as small as half the screen, snapped to the right or bottom, went off
    the screen's edge. It now stays on it, over the other half.
  - A dialog minimized with the desktop (`Mod+H`) didn't come back with its window when that one
    was restored; a dialog opened by a minimized window was hidden as `Mod+Tab` passed over the
    window; and a window's minimized dialog stayed on all workspaces when the window no longer was.
  - With two monitors unplugged one after the other, the minimized windows of the first came back
    on the second.
  - Dragging a window in the overview to the hot corner's corner closed the overview, and the drag
    with it.
  - A menu opened at the very edge of a monitor could open on the one beside it.
  - A window unsnapped by a key while its border was held went back to the snapped size as the
    button was let go, and one snapped by a key while it was dragged at the screen's edge was
    unsnapped as it was dropped. Each now stays as the key left it.
  - The preview of a window that can't be as small as half the screen, dragged to the right or
    bottom edge, wasn't where the window landed.
  - A minimized dialog whose window was sent to another monitor could go back to a monitor unplugged
    before, once plugged in again, apart from its window.

- **Fixed:** what Pila draws:
  - The window switcher didn't fit a screen less than 1040 pixels wide (1080p at scale 2): its
    first and last windows were cut. It now shows as many to a row, and as many rows, as fit.
  - In the overview, a window closing faded out full size over the others; and a dialog on
    another monitor than its window's wasn't kept up to date over it.
  - The picture that follows the pointer in a drag and drop was missing, or left behind, on the
    next monitor where it reached onto it.
  - The window menu could open over a dialog of Pila's, the question to share the screen
    included, and couldn't be used or closed.
  - Going to another tab of the share dialog and back quickly could leave the other's text.
  - An app drawing at another scale than its monitor's (one without fractional scaling at 150%, or
    a preview in the switcher or the overview) could leave faint traces where something had just
    changed, such as around a terminal's cursor that moved.
  - With two monitors showing the same, the cursor made bigger by shaking it stayed big on one.
  - A fullscreen app that draws in shared memory (foot) could make a 4K monitor miss refreshes with
    one slow copy (16 ms), when the parts it said had changed overlapped.

- **Fixed:** apps that draw in shared memory (foot, some GTK 3 and Qt 5 apps) made a 4K monitor miss
  more refreshes than they had to: the GPU was sent their picture only with the frame that shows it,
  instead of as soon as the app was done. An app that redraws a whole 4K screen all the time can
  still miss some on an integrated GPU.

- **Fixed:** apps, through the portal:
  - The question to share the screen or take a screenshot, the color picker and the panel for an
    app's shortcuts stayed on the screen, taking every key and click, until answered, though the
    app that asked had given up or closed. They now go with it.
  - Two shortcuts of apps could be given the same keys, and only one of them worked. The second
    is now left for you to set.
  - A region to share couldn't reach the last row and column of pixels of the screen.
  - The color picker gave the color of a pixel beside the pointer's on a scaled monitor.
  - The color picker's crosshair was invisible with the cursor hidden (`hide-when-typing`,
    `hide-after-inactive`), even when moved with the arrows.
  - An app sharing the screen that connected again to a share showed no pointer until it changed
    shape.
  - After xdg-desktop-portal restarted or crashed, a share it had going went on with no one to stop
    it, a question stayed on the screen, and apps' shortcuts kept their keys from being given again.

- **Fixed:** monitors:
  - A display tool (`wdisplays`, `kanshi`) that applied the monitors with the laptop's lid closed
    left its screen off once the lid was opened.
  - Opening the lid could swap the screen and the monitor beside it, now and then.
  - With the monitors turned off by idling, one that failed to come on at the first key or move of
    the pointer stayed dark: the next press now tries again.
  - Turning a monitor off, or one failing to come on, could leave the others black until something
    changed on them, where the bandwidth was short; and a graphics card that failed to resume after
    a switch of virtual terminal was tried again without the reset it needs.
  - Each monitor's serial number was written to Pila's log, and so to a log attached to a bug
    report. It no longer is; logs kept from earlier versions still have it.
  - Quitting Pila on bare metal logged an error, `Failed to restore previous state`, though nothing
    was wrong.

- **Fixed:** X11 apps:
  - Xwayland crashing just as the primary monitor changed (or as it started) could end the whole
    session, not only the X11 apps.
  - Xwayland dying just as it started could freeze Pila for good, or be started again with no app
    asking for it.
  - Xwayland hanging, without dying, while Pila waited for it froze Pila for good. Pila now ends it
    after a few seconds: only the X11 apps are lost, and the next one starts it again.
  - Two Pilas starting at once could take the same X display after an X server had crashed, and one
    of them refused its X11 apps.
  - LibreOffice's menus, context menus and drop-down lists closed as they opened.
  - A window its app (or `wmctrl`) made extremely large closed every X11 app.
  - A maximized or snapped window whose app dropped or asked for the title bar left a gap or went
    past the screen's edge.
  - An app changing its window's opacity didn't show until something else did, and one going back
    to opaque stayed see-through.
  - Pasting a large text or image copied in an X11 app into a Wayland one cut it short, or hung.
  - What `xclip` or another X11 program copied as it started Xwayland was lost, and
    `wl-copy --clear` didn't clear what an X11 app had copied for the other X11 apps.
  - An app setting the focus itself (Java's, among others) got the keys while another window showed
    as focused, and clicking that one didn't bring them back. One that insists is left with it
    after a few times.
  - A window an app turned from a menu into a plain one before showing it (Wine), or the other way
    round, opened with the wrong size or place.
  - Titles with a dash or other characters past Latin-1 were blank in LibreOffice and older apps.
  - An open window asking to stay off taskbars didn't leave them, and one asking to be on top and on
    all workspaces at once was only on top.

- **Fixed:** what an app copied just as another window opened and took the keyboard was lost, with
  nothing told to the app (`wl-copy` run by a terminal as it starts, with wl-clipboard 2.2).

- **Fixed:** the config was no longer reloaded as it changed once its directory was replaced (a
  backup put back, a dotfiles link pointed elsewhere).

- **Fixed:** on systems whose session bus is dbus-broker, a program could send Pila a D-Bus message
  that ended screen sharing, and apps keeping the screen on, until the next login (fixed in zbus
  6.9).

- **Security:** zbus 6.12, for two flaws in the D-Bus library Pila uses: one message could cut a
  program off from D-Bus or use up its memory (RUSTSEC-2026-0740), and a service, as
  Pila's portal is (screen sharing, screenshots), could stop answering until the next login
  (RUSTSEC-2026-0752).

- **Fixed:** Pila quit, and the session with it, when a sandboxed app (Flatpak) connected while Pila
  had run out of file descriptors. The app is now turned away, as any other is.

- **Fixed:** a screen locker that died with the pointer over it filled the log with an error.

- **Fixed:** the recording of a window minimized right after a frame of it could stop there, its next
  frame waiting until something else changed on the screen.
- **Fixed:** a screen recorder that gave up a frame while Pila was copying it (paused, or changing
  its buffers) could get no other until something moved on the screen, or miss what had changed;
  and one that ended a capture with a frame still waiting was never told that none would come.

- **Fixed:** a screenshot or recording of a rotated monitor through wlr-screencopy (an older
  `grim`, `wf-recorder`) came out turned the wrong way, or stretched.

- **Fixed:** a `~/.config/waybar/style.css` of your own, with no waybar config beside it, was ignored
  for Pila's; it now restyles Pila's bar.

- **Fixed:** on Debian and Ubuntu (whose awk is mawk), Pila's lines reached the system log late, in
  blocks, and the last ones before a crash not at all; `pila.log` had them.

- **Fixed:** Pila Settings:
  - Changing a monitor's scale, resolution or rotation left a gap beside it, or put it over the
    next one, where they had been arranged. Those beside it now follow.
  - Two monitors with the same make, model and serial number (some makers don't number them) got
    each other's settings. They are now told apart by their connectors.
  - Changing one of two monitors that share a section (two of the same model, named by it) changed
    the other too.
  - Entering and leaving a number's field rounded a value with more decimals than it shows.
  - With `config.toml`, or a file it includes, a link to a file kept elsewhere (dotfiles), a change
    made to it in an editor wasn't noticed, and a rule or display changed next could be another one.
  - Changing a shortcut moved its line to the end of `[bindings]`, and its comments to the next
    one or away; setting a display's value back to its default deleted the comment above it.
  - Window rules and outputs written inline (`window-rule = [{ ... }]`) weren't shown, and a rule
    added was lost without a word or, for those of an included file, replaced them all.

- **Fixed:** with two monitors side by side, a window dragged to the edge they share could snap to
  a half of the other monitor, the one most of the window was on. It now snaps on the monitor the
  pointer is on.

- **Fixed:** an X11 window minimized or covered by one kept on top just after it opened could stay
  under another X11 window for X while Pila showed it on top, so its clicks went to the window
  below; and X11 taskbars and pagers (`_NET_CLIENT_LIST`) listed each X11 window twice. Found by
  the random window management tests, which now mix X11 apps in.

- **Changed:** the panels' text reads better (WCAG's 4.5:1): the accent (`[colors] snap-preview`,
  which also colors the drag-snap overlay) is now a lighter blue, `#6b9be64d`, with dark text on
  it, and the dimmed text (`icon-inactive`, also an unfocused title's) is lighter, `#90939a`.
  The `config.toml` Pila wrote on first start sets the old values, which stay: to take the new
  ones, change or delete those two lines in `[colors]`. With an accent that light text reads
  better on, text on it stays light.

- **Changed:** `Mod` + left drag and the keyboard (`Mod+Shift+Up`) take a window past the top of the
  screen, or under a top bar, as past the other edges (#97). Dragged by its title bar it still
  stops there, where it can be grabbed again.
- **Changed (breaking):** the Debian, Ubuntu and Fedora packages and repositories support the latest
  release of each distro alone: Ubuntu 26.04 LTS, Debian 13 and Fedora 45. On Ubuntu 24.04, apt
  holds the new `pila` back (it needs glibc 2.41), and on Fedora 44 dnf refuses it (glibc 2.44):
  upgrade the distro, or stay on 0.15.0, which the repositories keep for two more releases. When a
  distro ships a new release, the next Pila release moves to it.

- **Changed (breaking):** `[animations] speed` is now `slowness`, which says which way it goes
  (2.0 makes animations twice as slow), and `[cursor] hide-after-inactive-ms` is now
  `hide-after-inactive`, in milliseconds as before. Pila still reads the old names, with a warning
  to rename them; Pila Settings writes the new name in the old one's place.

- **Changed (breaking):** the `[[window-rule]]` keys that act only when a window opens all start
  with `open-`, as `open-maximized` does: `size` is now `open-size`, `position` is
  `open-position`, `always-on-top` is `open-always-on-top` and `all-workspaces` is
  `open-on-all-workspaces`. The old names are still read, with a warning to rename them.

- **Changed (breaking):** the action `snap <left|right|up|down>` (the default Mod+arrows) is now
  `snap-toward <left|right|up|down>`, apart from `snap-left`, `snap-top` and the others, which snap
  straight to a half or a quarter. `snap left` is still read, with a warning to rename it.

- **Changed (breaking):** in `pila msg --json screen-shares`, what a share shares is in `target`,
  as in `captures`, no longer in `shares`; the IPC `protocol` is now 3. A script reading
  `.shares` reads `.target` instead.

- **Changed:** GTK apps without a header bar of their own (Thunar, Xarchiver, ...) now get Pila's
  title bar on Wayland, with its minimize and maximize buttons, instead of drawing one that
  `title-bar = false` couldn't hide (#87). Apps with buttons in their header bar keep it. A GTK
  window that asked for no title bar at all (a splash screen, a launcher) gets Pila's too, as Pila
  can't tell them apart: a `title-bar = false` rule takes it off.

- **Changed:** a three-finger swipe up (`swipe-3-up`) now runs `snap-toward up`, as `Mod+Up` does,
  rather than `maximize`: it maximizes a floating window, but a second swipe no longer restores it,
  and on a window snapped to a half it snaps to the top quarter. To keep the old swipe, set
  `"swipe-3-up" = "maximize"` under `[gestures]`.

- **Changed:** `restore` (a three-finger swipe down by default) on a window with no snap or
  maximize to undo brings back the window minimized last on the workspace, focused (but not over a
  fullscreen window).

- **Changed:** dragging a window to the left or right edge snaps it to a quarter anywhere in the top
  or bottom quarter of the screen's height, no longer only within a few pixels of the corner; the
  half in between is as easy to hit. Dragging it to the bottom edge snaps it to the bottom half, so
  a window dropped low never ends up under a bottom bar, out of reach.

- **Added:** apps' icons in title bars: `icon` in `button-layout`, at either end, as in
  `"icon:minimize,maximize,close"` (discussion #95). It's the one the app sets for its window
  (xdg-toplevel-icon), else its desktop entry's, from the theme `icon-theme` names. The default
  layout has none; one copied from GNOME that already had `icon`, which Pila left out, now shows it.

- **Added:** the color picker and a region to share or take work from the keyboard alone. In the
  color picker the arrows move the pointer 10 pixels (one with Ctrl) and Enter or Space picks the
  color under it. Selecting a region, the first arrow puts a rectangle in the middle of the
  monitor under the pointer; the arrows move it, Shift+arrows resize it and Enter shares it. An
  arrow held goes on, at the keyboard's repeat rate.

- **Added:** `pila-check` (`scripts/check`) checks Pila's memory: it opens a window, the overview
  and a screenshot again and again, and fails if Pila's open files or GPU memory (read from the
  kernel's DRM fdinfo) keep growing; its other memory is shown. The run now takes about two minutes.

- **Added:** an X11 app can put its window on all workspaces through `_NET_WM_DESKTOP`, before
  mapping it or later (`wmctrl -t -1`), as it already could through `_NET_WM_STATE_STICKY`.

- **Added:** Pila repeats a held key itself for apps that let it (those binding `wl_seat` 10):
  the repeat follows `[keyboard] repeat-delay` and `repeat-rate` whatever toolkit the app uses,
  and stops when the window loses the keyboard. Older apps repeat keys themselves, as before, and
  so does an input method holding the keyboard (fcitx5). A modifier pressed while a key repeats
  no longer stops it, a binding's with `repeat = true` included: only another key that repeats
  does, as in apps.

- **Fixed:** an unfocused window asking for attention has its title in the focused window's text
  color (`[colors] icon`): in the dimmed one, on the amber bar, it could hardly be read (1.6:1;
  4.7:1 now with the default colors).

- **Fixed:** login screens describe the Pila session in Spanish and Simplified Chinese too, as
  Pila's own text is.

- **Fixed:** `pila-check` (`scripts/check`) stops with Pila's error when `pila --check-config`
  refuses its base config (yours, or the one given; a keymap xkbcommon can't build too), instead of
  running and judging Pila on its defaults.

- **Fixed:** `pila-check` (`scripts/check`) no longer blames Pila for what the system lacks: with
  no GPU (Mesa's software rendering, as in a container or a virtual machine), missed refreshes and
  the CPU time per frame are reported, not failed; and waybar 0.9 (Ubuntu 24.04's), which quits
  without a D-Bus session bus, gets one. If waybar quits all the same, its error is shown.

- **Fixed:** `pila-check` (`scripts/check`) keeps the files the base config includes (by a
  relative path, `include = ["colors.toml"]`, it lost them), without what it leaves out of the base
  (animations, rules, capture permissions, `workspaces`, `render-late`, `autostart`); with `--vrr`,
  the monitors an included file sets keep their settings. A relative `XDG_CONFIG_HOME` is ignored,
  as Pila ignores it. What it leaves out goes however it's written (`animations.enabled = false`,
  an inline `window-rule = [...]`, a quoted header), and a multi-line string holding a line like a
  header no longer makes it refuse the config it makes. With `--vrr`, a monitor's `[[ output ]]`
  spaced or quoted asks for adaptive sync and keeps its settings too.

- **Fixed:** Pila Settings finds the files `include` names as Pila does: with `HOME` empty or not
  an absolute path, `~/` in an `include` no longer led it to a file Pila doesn't read.

- **Fixed:** an app's global shortcuts (the desktop portal's) reach it again after Pila once failed
  to start the thread that sends them, rather than never for the rest of the session.

- **Fixed:** Pila Settings shows a name, command or message holding words in braces (`{file}`)
  as it is: in a text with several parts filled in, such words were taken for a later part's
  place and replaced.

- **Fixed:** Pila Settings, adding a rule for a bar, launcher or notifications, says to find its
  namespace with `pila msg layers`, not with a script the packages don't install.

- **Fixed:** Pila Settings, at the size it first opens at, cut short its own name and a title of the
  Rules page in Spanish. It's now called "Ajustes de Pila" there.

- **Added:** `opacity` in `[[layer-rule]]`, as in `[[window-rule]]`: a bar, dock or panel (its menus
  too) drawn see-through, its blur behind it left as it is. Pila Settings has it on its Rules page.

- **Added:** `pila msg layers` lists the layer surfaces shown (bars, launchers, notifications,
  wallpapers) with their namespace, which `[[layer-rule]]` matches, their layer, monitor, place,
  reserved room and how they take the keyboard; `pila msg subscribe layers` follows them.

- **Fixed:** screen sharing with PipeWire 1.4 (Debian 13): an app that fell behind, held every
  frame and caught up never got the last change made meanwhile, while the screen stayed still.

- **Fixed:** screen sharing with PipeWire 1.0 (Ubuntu 24.04): now and then an app got no picture at
  all until something changed on the screen, and a shared window or monitor that changed size went
  on showing its old size. Ubuntu 24.04 is supported again, built from source: there are still no
  packages for it.

- **Fixed:** with rounded corners (the default), what Pila draws see-through was much fainter than
  its color says: the drag-snap overlay (`snap-preview`, about three times stronger now), the
  bell's flash, which hardly showed on windows with a title bar, and the title bars of windows with
  an `opacity`. If the overlay is too strong for you, lower the last two digits of `snap-preview`.

- **Fixed:** text copied in a Wayland app couldn't be pasted in a remote computer through FreeRDP
  (`xfreerdp3`). An X11 app that asks for the clipboard while no X11 window has the keyboard is
  still refused, but is now told of it again once one does
  ([#85](https://github.com/igalmarino/pila/issues/85)).

- **Fixed:** a config file an earlier Pila wrote, whose `autostart` is that version's example list,
  no longer notifies at every login that a program of it isn't installed (such as `pila-bar`, gone
  since 0.8): those are defaults, skipped silently when missing, as the current example's are.

- **Changed (breaking):** `pila -c CMD` runs `CMD` after the config file's own `autostart`, no
  longer instead of it, so a greeter or kiosk can keep an idle daemon next to its program. A file
  that leaves `autostart` out, or has the example's list unchanged (this release's or an earlier
  one's, as a file an earlier Pila wrote holds it), still runs `CMD` alone (the example's list
  applies only without `-c`). To run `CMD` alone with a file that sets `autostart`, use another file, or set
  `autostart = []` in it.

- **Smithay updated** (28 commits to `ac5991e`, fork rebased; 0.15.0's pin kept by the fork's
  `claude/smithay-rev-a8bee57b` branch): a bar or panel anchored to two opposite edges keeps the size it
  asked for, centered between them, instead of stretching across; a drag between
  X11 and Wayland apps no longer runs code for an X11 window manager that's gone; a DRM cursor
  buffer write is bounded (the fix Smithay's 0.7.1 release carries). The fork drops its
  subsurface patch (now Smithay's).

- **Added:** the packages install the licenses of the Rust crates built into Pila and its settings
  app, as MIT and Apache-2.0 ask of a binary: `/usr/share/licenses/pila/third-party.txt` and
  `/usr/share/licenses/pila-settings/third-party.txt` (`scripts/install` too, under its `PREFIX`).

- **Changed:** the config file is read as TOML 1.1, as Pila Settings already read it: an inline
  table may span lines and end with a comma (`gestures = { ... }` over several lines). Every
  other dependency is updated to its latest compatible version as well.

## 0.15.0 (2026-12-09)

- **Fixed:** with `other-gpus` on, a monitor on a second device that renders with the main GPU (a
  DisplayLink dock, a display-only device) stayed set up after the device was unplugged, and
  turning `other-gpus` off again didn't take it away.

- **Fixed:** a title bar, label or overview caption drawn while Pila was loading a fallback font
  (for CJK or emoji text) held the frame until the font was ready; it's drawn a frame later now.

- **Fixed:** a program's output starting `<0>` (or any `<N>`) reached the journal as an emergency
  (or that level) of the system's; every line Pila's session logs now carries its own level, info
  for a program's. Stopping the session also ended its loggers along with Pila, losing what Pila
  logged as it ended, and the display manager's stop made the session exit with the signal's status.

- **Changed:** `pila-settings --config FILE` opens a window of its own on that file; while another
  Pila Settings ran, it showed that one's window, on its file, instead.

- **Fixed:** Pila Settings checked a change with the session's `PILA_MOD`, `PILA_TERMINAL` and
  `PILA_LAUNCHER` in force, so a file Pila would refuse without them was saved; and a `pila` that
  never answered the check held every later save. The check is of the file alone now, and gives up
  after 10 s.

- **Fixed:** Pila Settings closed right after a change (before it's saved, 400 ms later) lost it;
  it now saves it first, and shows the window again if Pila refuses it. A change made after
  dropping refused ones while a save was under way was lost too.

- **Fixed:** an `[environment]` variable whose name systemd doesn't take (`my-var`) made
  `systemd --user` refuse the whole session environment, `WAYLAND_DISPLAY` included, so the portals
  it starts couldn't find Pila; it's now left out for systemd alone.

- **Fixed:** a `pila msg` subscriber that's done sending (a script's here-document, `socat -u`) was
  disconnected at once instead of getting its events.

- **Changed (breaking):** a binding whose key is Alt's, Super's or Ctrl's own key (`"Alt_L"`,
  `"Ctrl+Super_R"`) is a config error naming the tap to bind instead; such a binding never fired.
  With its own modifier alone it's that tap, either side (`"Alt+Alt_R"` is `"Alt"`).
- **Fixed:** `terminal = ""` is no terminal, as `launcher = ""` is no launcher: Mod+Return does
  nothing, instead of running an empty command.

- **Fixed:** a pointer locked by a subsurface (a game's or a browser's drawing area inside its
  window) didn't follow the app's cursor hint, and an app couldn't warp the pointer onto one.

- **Fixed:** a window minimized in the middle of a drag to an output's top edge was maximized
  when the drag ended, and came back maximized.

- **Fixed:** a window dragged to another workspace (Mod+number during the drag) left its
  dialogs behind on the workspace it came from; they come along now, as when it's sent there.

- **Fixed:** an app's `org.freedesktop.ScreenSaver` inhibit stayed for good if the session bus
  went away (its daemon restarted or gone): the monitors never turned off or locked by idling.

- **Fixed:** an app could open a grabbing menu with no input of the user's behind it, from a
  window that wasn't focused, and take the keyboard (and the clipboard's offers) from the focused
  window, a launcher or Pila's own panels. A menu's grab now needs a key or click the app got
  since it had the keyboard, or a click on it; other menus are dismissed.

- **Added:** Pila Settings lists the screen shares apps remembered (Remember in the share picker)
  on its Rules page, each with a button that forgets it, so its app asks again.

- **Fixed:** Pila Settings opened too large for a small screen (taller than 1920×1080 at scale
  1.5); it now opens smaller, made to fit the monitors, and at the size it had when last closed
  (maximized, if it was).

## 0.14.0 (2026-12-09)

- **Added:** Pila Settings has a search (Ctrl+F, or the button above its pages): it lists the rows
  of every page, shortcuts and monitors included, whose title, group or tooltip holds the words
  typed, and picking one shows that row on its page. A keyboard layout's variant list says
  "Variant" in its tooltip, so searching "variant" finds it.

- **Changed:** in Pila Settings, "Add a layout" lists every keyboard layout's variants too
  ("English (intl., with AltGr dead keys)"), so one is added in one step, and a layout's list of
  variants says "Variant" under the layout's name.

- **Fixed:** Pila no longer quits when it has run out of file descriptors (the limit reached)
  as a screen capture, the capture's tray icon, the screen-sharing portal or work off the event
  loop starts: it does without the thread or icon, and copies captures on the event loop.

- **Fixed:** an app's global shortcuts pressed while PipeWire was still loading, right after
  Pila started, didn't reach the app: the portal answered, but the shortcut's press, its
  release and a change of its keys weren't sent.

- **Fixed:** in Pila Settings, a setting set back to its default no longer takes the comment
  lines above it out of the file (the file's own first comment, above its first key, too): they
  stay above what came after it.

- **Fixed:** in Pila Settings, a long list's search (keyboard layouts and their variants, actions,
  cursor themes) finds a word anywhere in an item, not only at its start: "altgr" finds US's
  "English (intl., with AltGr dead keys)". With libadwaita 1.6 or newer; 1.5 still matches the start.

- **Fixed:** in Pila Settings, moving a keyboard layout up or taking one out after choosing a
  layout's variant wrote the layouts without the variant; choosing a second layout's variant lost
  the first's.

## 0.13.0 (2026-12-08)

- **Changed (breaking):** an included config file is read only if it's a regular file of yours
  (or root's) that no one else can write to (your own group may): it can bind commands and set
  `autostart` as your config does. Otherwise the config fails to load and names the file: Pila
  starts with the defaults ("Invalid config, using the defaults"), and a reload keeps the config
  it had. After updating, `pila --check-config` names such a file: make it yours and not writable
  by others (`chmod o-w FILE`), or copy it into your config directory. A FIFO no longer hangs the
  reload.

- **Added:** Pila Settings (`pila-settings`), an app to change Pila's config file in a window
  (GTK 4 and libadwaita): looks, keyboard layouts and pointing devices, displays (arranged by
  dragging; a risky change goes back unless kept), shortcuts (keys taken as they're pressed) and
  rules. It edits the file in place, keeping its comments, and writes a change only once
  `pila --check-config` takes it; Pila's live reload applies it. In English, Spanish and
  Simplified Chinese. A package of its own (`pila-settings`, `pila-settings-git` in the AUR, the
  flake's `pila-settings`), which `pila-desktop` now pulls in; `scripts/install` builds it where
  GTK 4 and libadwaita are. **A preview:** what it writes is checked by Pila before it's saved,
  but its Displays, Rules and Keyboard pages have no tests of their own yet; keep a copy of your
  config, and report what goes wrong.

- **Added:** `pila msg config` names the config file Pila reads (`path`), so a program can edit
  the file in use.

- **Changed:** each "Config reloaded" notification (or "not reloaded", or "with a warning")
  replaces the one before on screen rather than piling up.

- **Fixed:** a screen share whose negotiated format held a malformed choice could crash Pila.

- **Fixed:** showing the desktop left on screen a dialog whose window was minimized, and X11
  windows each transient for the other.

- **Fixed:** an X11 window on another workspace asking to be on all of them now shows on the
  workspace shown, rather than only once its own was shown again.

- **Fixed:** resizing a window from its top or left edge could leave it grown from the wrong
  corner when the app drew a frame at its old size before taking the last one.

- **Fixed:** showing the windows again after show-desktop gave the keyboard to the window focused
  before even if it had unmapped itself meanwhile.

- **Fixed:** a window that minimized itself while Mod+Tab was on it kept the keyboard when Mod was
  let go, typing into a window not shown.

- **Fixed:** Pila crashed, ending the session, when Xwayland died while a Wayland app's drag was
  over an X11 window.

- **Fixed:** `pila-report` run in a directory someone else filled could put a file a
  `pila-tty.log` link there pointed to in the report, or write through a link in its file's
  place; it takes only your own `pila-tty.log`, and writes its file anew.

- **Fixed:** an included config file that's a symlink didn't apply when the file it points to
  changed, only when the link did.

- **Fixed:** a screenshot of every output failed when the outputs were laid out far apart; it's
  taken scaled down to fit, as a window larger than the screen is.

- **Fixed:** the share picker didn't show when outputs were laid out far apart, their tiles too
  small for their names.

- **Fixed:** apps outside a sandbox could open global shortcuts sessions without end; together
  they may hold 64 now.

- **Fixed:** a program run from memory (`memfd_create`) could pick a name matching a
  `[[permission]]` rule such as `executable = "*/grim"` and capture the screen unasked; it's now
  an unknown program, always asked.

- **Fixed:** a script sending thousands of `pila msg` requests at once held Pila for a frame or
  more while it answered them all; Pila now answers a few at a time between frames. The IPC socket
  also turns away a client of another user.

- **Fixed:** an app with a remembered screen share could start it again and again, with no one
  asked, each one a stream Pila drew; an app now shares at most 4 things at a time, all apps 16.

- **Fixed:** Pila put its X11 socket in `/tmp/.X11-unix` even when that was a symlink, or
  writable by others without the sticky bit, where another user could replace the socket; it now
  starts no X11 display then and logs why. Only a warning was logged when the directory belonged to
  another user; that also means no X11 display now.

- **Fixed:** an X11 app could take the clipboard while the screen was locked, and a Wayland app
  pasting after the unlock got what it put there; it can't while locked.

- **Changed:** while the screen is locked, keys from programs (`wtype`, on-screen keyboards, an
  input method) are ignored: they could type into the lock screen's password field, run the
  bindings allowed there or wake the monitors. Only your own keyboard types on the lock screen; an
  on-screen keyboard can't unlock it.

- **Fixed:** a Pila killed while saving a state file (remembered shares, app shortcuts, sessions,
  monitor settings) left a temporary file in `~/.local/state/pila` for good, as did an older
  Pila's failed save (`.json.tmp`); Pila removes them at startup.

## 0.12.1 (2026-12-07)

- **Added:** `pila -c CMD --quit-with-command` quits when `CMD` exits, with its exit status:
  for a kiosk, or a greeter run as Pila's only program.

- **Added:** `button-layout` places the title bar buttons: at the left end, the right end or
  both, in any order, or fewer of them (`"close,minimize,maximize:"`, `":close"`), in the
  format of GNOME's `button-layout`.

- **Fixed:** a monitor turned off and on again by a display tool (`wlr-randr --output eDP-1
  --off`, then `--on`) came back on top of the monitor right of it, showing the same part of
  the desktop; it comes back where it was.

- **Fixed:** an X11 app's drag cancelled with Escape over a Wayland window still dropped there
  when the button was released (the window then read the data from the app that had cancelled);
  the drag ends at Escape now.

- **Fixed:** an X11 app setting absurd `_GTK_FRAME_EXTENTS` (a shadow wider than any window)
  had its window placed wrongly, and ended a debug build of Pila; its shadow is kept within X's
  sizes now.

- **Fixed:** on bare metal, captures of a monitor (screenshots, recordings, screen sharing)
  showed the capture light at the top of the screen, and a shared region's outline or the hot
  corner's ripple when there were any: what the screen alone shows. They're drawn without them.

- **Fixed:** on bare metal, taking `adaptive-sync` out of an `[[output]]` section left adaptive
  sync on until Pila restarted; it goes off, as at startup.

- **Fixed:** a monitor asked to come on (wlopm, a bar's button) while you were on another VT,
  which then couldn't when you came back, was still reported on to the tool that asked and to
  `pila msg`; it's reported off.

- **Fixed:** a device tagged `ID_INPUT_POINTINGSTICK=0` by a udev rule or hwdb entry (saying it
  isn't one) took `[input.trackpoint]` all the same.

- **Fixed:** a monitor whose EDID has a second, empty name or serial descriptor lost the first
  one's: it was named by its product code (in `[[output]]` names, `pila msg outputs`).

- **Fixed:** the Noctalia preset let only `/usr/bin/noctalia` capture without a prompt; Nix's
  package, in its store, is allowed too.

- **Fixed:** a sandboxed app making session after session (xdg-session-management) could push
  every other app's saved windows out of the 256 sessions Pila keeps. Its own go first now, and
  it keeps 32 at most.

- **Fixed:** an `[[output]]` `mode` with a refresh of `inf` or `NaN` picked a mode of that size at
  random; it's an error now, as a refresh of 0 is.

- **Fixed:** a `PILA_MOD` Pila couldn't read made it start with Alt as Mod on bare metal, instead
  of the defaults' Super (the error is still told).

- **Fixed:** a binding your config file sets in table form, for a key an included file binds too,
  kept the included one's `repeat` and `allow-when-locked` (a spawn of yours could run on the lock
  screen). Each binding now comes whole from one file.

- **Fixed:** a config reload that changed only `[keyboard]`'s key repeat made a new keymap,
  which turned Caps Lock (and Num Lock, without `numlock = true`) off and sent every app the
  keymap again; it changes the repeat alone now.

- **Fixed:** `[keyboard]`'s `repeat-delay` and `repeat-rate` took any number: a negative one
  went to apps as is, and a huge rate made a held binding with `repeat` run as fast as Pila
  could. They're checked now: 0 to 10000 ms, and 0 to 1000 a second.

- **Fixed:** with an empty `autostart` and a session bus that didn't answer, Pila never told
  systemd the session was ready (`graphical-session.target` waited); it does after the export's
  timeout, as with startup programs.

- **Fixed:** a `pila msg subscribe` naming an event kind more than once got its state and each
  of its changes once per name; it gets them once.

- **Fixed:** two Pilas sharing the state directory (a TTY run beside the login session) saving
  the same file at once (remembered shares, app shortcuts) could fail or lose a save, and a save
  that failed left a `.json.tmp` file behind.

- **Fixed:** with the overview open on monitors of different scales, each one's frame threw
  away the titles the other had drawn, which were then drawn again on its next frame.

- **Fixed:** an app calling `org.freedesktop.ScreenSaver`'s `SimulateUserActivity` kept a locked
  screen awake; it counts only while unlocked now. Apps together hold at most 256 idle
  inhibitors over D-Bus, and an inhibitor's app name and reason are kept to 256 characters.

- **Fixed:** a remembered screen share was restored for an app that now asked for another kind
  of source (an output for one asking for windows only), and one remembered until revoked,
  restored by an app asking to keep it only while it runs, stayed on disk.

- **Fixed:** an app could queue screen-share and screenshot requests without end, each one
  another picker to dismiss before the screen was usable again. An app with a request waiting
  (other than the one shown) is refused another, and at most 8 wait in all.

- **Fixed:** every window closing during Mod+Tab left an empty switcher shown until Mod was
  released.

- **Fixed:** a window that a rule draws without a title bar (`title-bar = false`), dragged out
  of maximized or fullscreen with Mod, came back with its top below the pointer, which then held
  it from outside.

- **Fixed:** a click outside the window menu that closed it still sent its release, without the
  press, to the window under the pointer.

- **Fixed:** a resize whose button release got lost (nested, released over the host's own title
  bar) went on following the pointer after the button was pressed again; it ends there now, as a
  move does.

- **Fixed:** a window that asked to start minimized and that a rule (or its launch) opened on
  another workspace appeared on that workspace instead of starting minimized.

- **Fixed:** a window maximized, made fullscreen or restored without the focus (by its app, a
  taskbar or `pila msg`) was told it was the active window, and the focused one that it wasn't.

- **Fixed:** an app locking the pointer while you dragged its window (Mod+drag) was told it
  had the pointer locked while the pointer moved the window.

- **Fixed:** a held binding with `repeat` kept running behind a modal panel that opened meanwhile
  (the quit dialog, a capture prompt), and touchpad swipes switched windows or workspaces behind
  one, or behind the window menu.

- **Fixed:** while the quit dialog, the capture prompt or another of Pila's modal panels is
  shown, a program's virtual keyboard can no longer hold modifiers down (a held Ctrl kept
  Escape from closing the quit dialog), and an input method's keys no longer reach the window
  behind the panel, the window menu or the overview.

- **Fixed:** a color picked while a screen-share request waited for the color picker was the
  color of the dimmed screen behind the share picker, which opened before the pixel was read.

- **Fixed:** display tools (wlr-randr, kanshi, wdisplays) applying a configuration got the new
  heads' `done` before `succeeded`, and on a failed one a `done` for each step of applying and
  undoing it; a configuration applied twice is now the protocol's error even when the first
  changed the monitors.

- **Fixed:** when an app moved the pointer itself (pointer-warp: SDL 3 games, apps putting it on
  a default button), the cursor Pila draws (every cursor on a TTY session) stayed where it was
  until the next frame.

- **Fixed:** a window asking to open fullscreen on a given monitor (mpv's `--fs-screen`, SDL
  games) first appeared on the pointer's monitor at the other one's size, until it redrew.

- **Fixed:** a panel's menu opened while an input method was active, closed by focusing another
  window, could keep the pointer until the panel destroyed it: the next click went to it.

- **Fixed:** a window its app unmapped while you resized it from a top or left edge, then mapped
  again, jumped back on each redraw to where that resize had anchored it.

- **Fixed:** a window larger than 16384 pixels on a side (a client can make one up to 32768
  logical pixels) is captured, shared or screenshotted scaled down to fit, instead of at a size
  whose frame overflowed (a crash in a debug build, a failed share otherwise) or took gigabytes.

- **Fixed:** an X11 app that made two of its minimized windows each other's parent
  (`WM_TRANSIENT_FOR`) could hang Pila when one of their children was restored.

## 0.12.0 (2026-12-06)

- **Added:** the overview shows each window's title under it, the selected one's on the accent
  color; a click on a title picks its window.
- **Added:** typing in the overview finds a window: only those whose title or app id contains the
  text stay, the first one selected for Enter; the text shows above them, and Escape clears it
  before closing the overview.
- **Added:** an X11 taskbar or `wmctrl -c` can close an X11 window (`_NET_CLOSE_WINDOW`): the app is
  asked, as with the close button.
- **Added:** a window you can't see for 3 seconds (covered by another, minimized, on another
  workspace) is told it's suspended (xdg_toplevel's `suspended` state), so browsers and GTK 4
  apps stop drawing, animating and decoding video in it, which saves battery; it's told at once
  when it shows again. A window being shared or recorded, or previewed by the switcher, isn't.
- **Added:** a window whose app doesn't answer says "(not responding)" in its title bar (and in
  `pila msg windows`, a new `not_responding` field): Pila asks the app when you close or focus
  one of its windows (xdg_wm_base's ping, X11's `_NET_WM_PING`), and an app that doesn't answer
  within 5 seconds is marked until it does. Force close ends it; Pila never does by itself.
- **Added:** Escape cancels `Mod+Tab` (the window you started from keeps the focus), and the
  arrow keys step through it while `Mod` is held.
- **Added:** `move-to-workspace <n> follow` moves the focused window to a workspace and goes there
  with it, and `workspace back` goes to the workspace shown before (again, and you're back: one key
  flips between the last two); `move-to-workspace back` sends the window there. No default keys:
  bind them in `[bindings]`.
- **Added:** "Force close" in the window menu, and the `force-close` action (no default key), end
  the app of a window that's hung and ignores Close: a Wayland app is disconnected, an X11 app's
  connection to X closed (as `xkill` does), without touching the other X11 apps. Unsaved work in
  it is lost.
- **Added:** X11 apps learn what panels leave of the screen (`_NET_WORKAREA`), kept up to date as
  panels and monitors change: Wine, Qt and Java apps maximize and place their menus clear of a
  panel instead of under it.
- **Added:** `close-button-position` in `[overview]` puts the overview's close button on a
  window's `top-left` corner, or above the middle of its top edge (`top-center`, clear of the
  title), instead of its `top-right` corner.
- **Added:** when the hot corner opens or closes the overview, a ring in the accent color grows
  from the corner and fades, showing where it fired (`hot-corner` in `[animations]`, 1 s;
  `false` turns it off).
- **Added:** X11 apps can make their windows always on top, show them on all workspaces, ask for
  attention, and bring a window of their own to the front while one of theirs has the focus
  (`_NET_WM_STATE`, `_NET_ACTIVE_WINDOW`); otherwise the window is marked urgent.
- **Added:** `wl_fixes`, so clients can destroy their registry objects.
- **Added:** X11 apps see a primary monitor (RandR), where Wine and games go full screen:
  `primary = true` in an `[[output]]` section, else the leftmost monitor.
- **Added:** XSETTINGS for X11 apps (GTK on X): the cursor theme and size, a new one as soon as
  it's saved, and 96 DPI.
- **Added:** what display tools (`wlr-randr`, `wdisplays`, a shell's settings) set is kept for the
  monitors connected: it comes back after a restart and when the same monitors are connected again.
- **Changed:** in the overview an arrow key held goes on from window to window, and when the
  selected window closes the selection moves to the nearest one instead of to none.
- **Changed:** in the overview only the left button picks a window, closes one or goes to a
  workspace; a middle or right click on them does nothing.
- **Changed:** what Xwayland writes to its error output (why it failed to start, a missing
  driver) now goes to Pila's log, a flood of it only so fast.
- **Changed:** a modal dialog no longer has a place of its own in the overview, nor an entry of
  its own in Mod+Tab: it's drawn over its window's place, and the two are one entry, both leading
  to the dialog as before.
- **Changed:** on bare metal, a burst of monitor hotplug events (a dock, some drivers) probes the
  monitors once instead of once per event, each probe a pause of the desktop while the monitors'
  EDIDs are read.
- **Changed:** a program's screenshots of one monitor (wlr-screencopy) are taken one at a time: a
  frame asked for while another of that program's waits for the monitor fails. Many regions asked
  for at once used to make every refresh draw them all.
- **Changed:** an X11 window no longer takes the keyboard as it opens when its app had no input
  since your last in the focused X11 window, or asks not to be focused (`_NET_WM_USER_TIME`): a late
  popup of Steam, a chat app or Wine opens just below the window you're in, marked urgent, instead
  of taking what you type (and minimizing a game). Utility windows and toolbars open unfocused;
  docks, desktop windows and notifications never take the keyboard; an app bringing its window to
  the front with a request older than your last input only marks it urgent. A window rule's
  `open-focused = true` keeps the old behavior for an app.
- **Changed:** monitors placed left of or above 0,0 (`[[output]] position = [-1920, 0]`, or by a
  display tool) are shifted, all together, so the layout starts at 0,0: X11 apps on such a monitor
  got no clicks, as X's screen starts there. Tools (`wlr-randr`, `pila msg outputs`) see the
  shifted positions. Windows, and now the pointer too, stay where they were on a monitor that
  moves.
- **Changed:** Wine's menus and tooltips no longer take the keyboard as they open, even from a
  Wayland window: an X11 override-redirect window set on another window (`WM_TRANSIENT_FOR`) or
  whose app asks not to be focused (`_NET_WM_USER_TIME` 0) leaves the keyboard where it is.
  Launchers like dmenu, with neither, still get it.
- **Changed:** a window kept on top no longer covers a fullscreen window that has the focus (a
  game, a video): on that monitor it goes below it until the fullscreen window loses the focus or
  leaves fullscreen. Any X11 app can ask to be kept on top (`_NET_WM_STATE_ABOVE`), which put it
  over a game.
- **Changed:** an X11 window opens where its app asks, if it gives a place (`xterm -geometry
  +100+50`), and an app moving its own floating window (Wine, a game going to the top-left corner)
  moves it: all X11 windows were centered and their own moves ignored, so a borderless game of
  the monitor's size ended up below the panel, cut. Pila's title bar is kept on the monitor;
  maximized, fullscreen and snapped windows stay where Pila put them.
- **Changed:** closing a dialog gives the focus back to its window, as other desktops do, even
  when another window was focused in between (a look at a terminal before confirming a Save As),
  instead of to that other window; a file chooser a portal opens for an app (a browser's Save As)
  too.
- **Changed:** a window alone on its monitor in the overview is shown smaller (at most 80 % of the
  room each way), leaving the screen less crowded.
- **Changed:** the journal (and syslog) gets each line of Pila's log at its level, so
  `journalctl -t pila -b -p warning` lists only warnings and errors.
- **Changed:** dialogs open centered over the window they belong to, on its monitor, instead of
  in the middle of the monitor under the pointer.
- **Changed:** resizing an X11 window that supports it (Steam, Electron, Java and Wine apps) goes
  at the pace it draws, one size at a time, without edges showing a size it hasn't drawn yet.
- **Changed:** an app opens on the workspace it was launched from, even if you went to another
  while it started.
- **Changed:** windows a monitor's unplugging moved to another go back where they were when it's
  plugged in again (or the lid opened), unless moved meanwhile.
- **Improved:** an X11 window with resize increments (xterm, urxvt, Emacs: their character cells)
  is resized by whole steps from its base size, with the pointer and the keyboard, so it no
  longer ends with a partial cell at its edge.
- **Improved:** the Noctalia preset's `Mod+L` starts Noctalia again first if it isn't running, so
  after a crash while locked (the session left black) `Mod+L` brings its lock screen back. A
  config copied from the preset keeps the old binding: copy the new `"Mod+L"` line from
  `resources/noctalia.toml` (`/usr/share/doc/pila/noctalia.toml`).
- **Improved:** the frame statistics (`RUST_LOG=pila::frames=debug`) and `scripts/check` on bare
  metal give the KMS commit's part of each frame's CPU time (`queue_avg_ms`, `queue_max_ms`), to
  tell a slow frame's time in the driver from Pila's own.
- **Improved:** a lock screen that crashed, leaving the session locked and black, can be started
  again with its binding (`Mod+L` for `swaylock`): once the locker is gone, the spawn binding of
  its program runs on the lock screen, and only that one.
- **Improved:** a monitor that freezes because its graphics driver lost a frame's vblank is said
  in the log ("page flip timed out"), once, instead of nothing.
- **Fixed:** an app placing a subsurface above or below itself (`wl_subsurface.place_above` with
  its own surface) crashed Pila, ending the session; it now gets a protocol error.
- **Fixed:** a capture of a monitor that's turned off with ext-image-copy-capture (`grim`, a
  lock screen's background taken from a sleep hook after the monitors went off) waited for a frame
  that never came; it now gets what the monitor would show, and a window on such a monitor shared
  goes on at the share's pace instead of once a second.
- **Fixed:** an X11 window minimized when its app hid it (a tray app's window closed to the tray)
  came back minimized when the app showed it again; it now shows. Pila now removes the states it
  wrote to the window (minimized, kept on top, on all workspaces, urgent) when its app withdraws
  it, as the window manager standard asks.
- **Fixed:** X11 menus, tooltips and combo lists that go through the window manager (Java apps,
  JetBrains IDEs) got a title bar and the keyboard, showed in Mod+Tab, the overview and
  taskbars, and one open over a fullscreen window brought the panels and the hot corner back over
  it; they're now treated as popups.
- **Fixed:** a window that opened maximized or fullscreen while no monitor was connected opened
  floating; it now fills the next monitor connected.
- **Fixed:** a screen locker started with no monitor connected could wait forever to be told the
  session was locked (`swaylock -f` never went to the background); it's now told at once.
- **Fixed:** the window menu could go on showing Maximize after its window was maximized meanwhile
  (by its app, with the window minimized), until something else redrew it.
- **Fixed:** in the overview, a window dropped on a thumbnail of another monitor's strip went to
  that workspace on its own monitor, or nowhere for the active workspace; it now goes to that
  monitor.
- **Fixed:** the overview's workspace thumbnails of a monitor unplugged, or of workspaces a reload
  took away, stayed in GPU memory for the rest of the session.
- **Fixed:** an app on a monitor turned off (`power-off-monitors` when idle, or `wlopm --off`)
  got no frame callbacks until it came back, so one that draws in step with them (EGL's swap)
  froze; it now gets one about once a second, as a covered window does.
- **Fixed:** a snapped window that went fullscreen and back came back floating at its old size;
  it now goes back to its half or quarter.
- **Fixed:** a virtual keyboard whose keymap file was shorter than the size it gave crashed Pila
  (SIGBUS); the keymap is now read, not mapped.
- **Fixed:** an input method that grabbed the keyboard again and released its first grab lost the
  new one too; and a key repeat setting changed while it holds the keyboard now reaches it.
- **Fixed:** on bare metal, losing the seat (seatd or logind gone) ends Pila cleanly instead of
  with a panic.
- **Fixed:** an X11 window's opaque region is read only up to 256 rectangles, so an app can't make
  Pila read a huge property.
- **Fixed:** with several X11 menus or tooltips open at once, Pila kept restacking them and
  redrawing without end (a busy loop until they closed).
- **Fixed:** when the event loop fails (the seat lost, with seatd or logind gone), Pila still saves
  the windows' sessions, stops Xwayland and leaves the monitors' gamma as it found it before exiting,
  instead of exiting at once.
- **Fixed:** on bare metal, unplugging a dock whose monitors hang off one DisplayPort port (MST)
  removes its monitors: they used to stay as outputs nothing showed on, with windows and the
  pointer left on them, and their CRTCs kept, so plugging the dock back could leave a monitor
  without one.
- **Fixed:** on bare metal, a VR headset plugged in no longer takes one of the GPU's display
  pipes (CRTCs) a monitor plugged after it would need; and a monitor left without one (more
  monitors than the GPU can drive) says so in the log instead of staying dark in silence, and
  comes on once another monitor frees one.
- **Fixed:** on bare metal, switching to another VT just as a frame failed no longer lets Pila
  take the display back from there a moment later (its retry took DRM master even with the
  session away), which could leave a text console or a greeter on that VT without a screen.
- **Fixed:** on bare metal, a GPU that couldn't be taken back when you returned to Pila's VT (DRM
  master not granted at once) is tried again, sooner then less often, until it comes back; the
  screen used to stay black for good, with no way back but switching VTs again.
- **Fixed:** on bare metal, color settings an HDR session on another VT (a game in gamescope,
  another desktop) leaves on a monitor are put back when you return to Pila, as they already
  were when a monitor connects: Pila no longer looks washed out until the monitor is replugged.
- **Fixed:** on bare metal, a frame still on its way to a monitor when you return to Pila's VT
  can no longer freeze that monitor.
- **Fixed:** on bare metal, changing the modes of two monitors at once (`[[output]]` or a display
  tool) no longer depends on their order: one going up that only fits once the other went down (a
  dock sharing one link) is tried again after the others instead of failing.
- **Fixed:** on bare metal, a TV that prefers an interlaced mode (1080i) gets the progressive mode
  of that resolution (1080p at the same rate), and a `mode` in `[[output]]` that both match picks
  the progressive one; if an interlaced mode doesn't come on, 1080p60 is tried next instead of
  being skipped for 1080p50.
- **Fixed:** on bare metal, Pila no longer fails to start right after login when the greeter's
  session hasn't quite let go of the GPU, or still holds the display (DRM master) as the GPU is
  handed over, as seatd and logind may do: the GPU is opened again for up to 5 seconds until it
  comes with the display.
- **Fixed:** an X11 app that stops taking a large clipboard it asked for (a hung app pasting) no
  longer makes Pila hold all of it in memory: Pila reads the copying app's data only as fast as
  the X11 app takes it.
- **Fixed:** a window going on and off the screen as it is (fullscreen video, games, on bare
  metal) is no longer sent the same table of buffer formats again each time, a new file
  descriptor in the app each time, which an app that keeps them runs out of.
- **Fixed:** a click on another window while a menu is open closes the menu and focuses and
  raises that window; it used to get the click but leave the keyboard on the window of the menu
  (or the panel's), so what you typed next, a password in a dialog that had just opened, went
  there.
- **Fixed:** a panel or launcher that stops taking the keyboard (a bar that takes it only while
  its menu is open, such as Noctalia's tray menu) gives it back to a window at once; what you
  typed used to go to the panel until you clicked a window. And a Top-layer surface that takes
  the keyboard as it opens no longer takes it from a focused Overlay one (a launcher).
- **Fixed:** a taskbar using the first version of wlr-foreign-toplevel-management is no longer
  sent the fullscreen state, which that version doesn't have.
- **Fixed:** a display tool that still listed a monitor you unplugged could keep it disabled (and
  saved so) for when it's plugged in again, by naming it in a configuration; Pila now ignores
  monitors that are gone.
- **Fixed:** an app that reports a text cursor far off and huge (text-input-v3) no longer misplaces
  the input method's candidate window by an overflow, or ends a debug build of Pila.
- **Fixed:** a night-light tool that writes its gamma ramps to a file without going back to its
  start, or sends the same file again, sets them instead of being disconnected
  (wlr-gamma-control's `invalid_gamma`).
- **Fixed:** a screenshot of a monitor that's turned off (wlr-screencopy), such as a lock screen
  taking its blurred background from a sleep hook after the monitors went off, no longer waits
  forever: it gets what the monitor would show (a program copying it over and over, once a
  second).
- **Fixed:** a tool that still held a monitor you disabled (with a display tool or `[[output]]`)
  could take its gamma or, on bare metal, turn it back on outside the layout; requests naming a
  disabled monitor now fail as for an unplugged one.
- **Fixed:** an app can no longer freeze the desktop with a surface tree no app needs: more than
  32 levels of subsurfaces, or more than 256 in a window, is now a protocol error (a thousand
  levels used to stop Pila for seconds).
- **Fixed:** a window with Pila's title bar that opens as large as the screen allows (Qt apps,
  kitty) no longer ends with its bottom edge under the screen's: the room it's told it has leaves
  space for the title bar.
- **Fixed:** a config that turns every monitor off, or a closed lid while the external monitor
  fails to come on, no longer leaves the screen black with no way back but another VT: the
  leftmost monitor (or the one that was on) stays on, and a notification says why.
- **Fixed:** on bare metal, a monitor that connects before it lists its modes is set up once it
  does, instead of staying black until it's unplugged; and a different monitor behind a KVM switch
  or a dock that keeps the port connected is set up as that monitor (its modes, its `[[output]]`
  section), as is a monitor whose current mode goes away.
- **Fixed:** on bare metal, a fullscreen game or video shown without compositing (direct scanout)
  whose frame the kernel refuses is drawn again at once, composited, instead of freezing for
  100 ms or more (longer each time it happened again).
- **Fixed:** an X11 window Pila raises without focusing it (one behind that its app maximizes) is
  raised for X too: X kept it below, and handed drags and pointer queries to the window it thought
  was on top.
- **Fixed:** a virtual keyboard that holds a modifier (`wtype -M ctrl`) and goes away, ended or
  killed, no longer leaves that modifier held for every key you type after.
- **Fixed:** an input method (fcitx5) that crashes, or lets go of the keyboard, between handing
  a key back to the app and releasing it no longer leaves the key repeating in the app.
- **Fixed:** an X11 window you minimize or send to another workspace no longer takes the
  pointer's hover, tooltips, scrolling and drops over the X11 window that was under it: X kept it
  at its place in its stacking order; it now goes below every X11 window on screen.
- **Fixed:** closing an X11 dialog whose window doesn't take the keyboard (`WM_HINTS` input
  False) gives the focus to the window you were in before; it used to leave no window focused.
- **Fixed:** an X11 window that opens fullscreen or maximized at a place its app gives (a game set
  to the second monitor, an app restoring a maximized window there) fills the monitor that place
  is on, not the pointer's, and goes back to that place and size when restored.
- **Fixed:** an IPC client (`pila msg`) turned away when Pila is out of file descriptors is
  always logged: one taken with the very last descriptor used to be closed without a word.
- **Fixed:** an app opening a menu while another app's menu is open is no longer disconnected
  (a protocol error that wasn't its own): its menu is dismissed. A window its app hides while
  it's being resized no longer comes back by itself when the resize ends.
- **Fixed:** an input method (fcitx5) echoing a modifier after it was let go can no longer leave
  it held: a Super echoed late made the next key a Super binding (`Mod+Tab` that wouldn't end,
  a stuck Ctrl). The next key typed or click, or the input method quitting, lets go what only
  the input method holds; the keys it hands back keep its modifiers (a quick Ctrl+a it answers
  late is still Ctrl+a).
- **Fixed:** minimizing a modal dialog minimizes the window it belongs to with it, and they come
  back together: the window used to stay on screen, taking the focus while the app ignored it
  (a dialog that isn't modal is still minimized alone). Bringing back a dialog that was minimized
  with its window (`Mod+Tab`, a taskbar) brings that window back too.
- **Fixed:** windows move along with their monitor when the monitors are rearranged (one plugged
  in whose saved place is to the left of the others, a scale changed on the monitor beside it),
  minimized ones and those on other workspaces too; they used to stay where the monitor had been,
  on another monitor or off every one. A window whose title bar ends up past the edge of a monitor
  that got smaller is brought back onto it.
- **Fixed:** a fullscreen window that stays smaller than the monitor (a game of a fixed size, or
  at a lower resolution) is centered on black, as the protocol asks, instead of sitting in the
  top-left corner with the desktop showing around it; a click on the black no longer reaches the
  windows below.
- **Fixed:** the windows `Mod+Tab` only passes over no longer lose their urgency, and no longer
  end up reshuffled in the stacking order: the one you switch to is on top and the rest stay as
  they were (the window you came from used to end up buried under the ones passed over).
- **Fixed:** a Wayland window that asks to be minimized before it first shows (an app set to
  start minimized, as a torrent client or an editor can be) opens minimized, without taking the
  focus; it used to open normally.
- **Fixed:** the window menu of a window of a fixed size (a dialog) no longer offers Maximize,
  which did nothing; its title bar already had no maximize button.
- **Fixed:** moving a window from the keyboard (`Mod+Shift+arrows`) stops where a move with the
  pointer does: its title bar no longer goes under a top bar or past the top of the screen, and
  the window no longer leaves every monitor.
- **Fixed:** a window whose maximum size is below its minimum is treated as being of its minimum
  size everywhere: a resize with the pointer gave it its maximum, restoring it from maximized its
  minimum, and it kept its maximize button.
- **Fixed:** a window with Pila's title bar can no longer be resized narrower than the bar's
  buttons, with the pointer or the keyboard: they were drawn outside the window, and minimize
  couldn't be clicked.
- **Fixed:** resizing a window from the keyboard (`Mod+Ctrl+arrows`) keeps within its minimum and
  maximum size, as a resize with the pointer does: shrinking past the minimum made the next grow
  do nothing for a few presses, and a dialog of a fixed size could be resized.
- **Fixed:** an X11 launcher's popup that takes the keyboard (a second dmenu-like window over the
  first) gives the keyboard back to the launcher still open when it closes, instead of to the
  window under both, so typing in the launcher goes on.
- **Fixed:** a window title (or app id) of several kilobytes, which X11 apps may set, no longer
  disconnects a taskbar built on an older libwayland (waybar): Pila cuts titles and app ids to
  1 KiB everywhere it shows or sends them.
- **Fixed:** an X11 window's always on top, on all workspaces and urgency now go back to the app:
  a toggle (`wmctrl -b toggle,above`, a player's "always on top" button) turns them off again
  instead of only on, and the app shows what Pila's window menu or binding set. Set before the
  window opens (`mpv --ontop`, an urgency hint), they now hold from the start.
- **Fixed:** a display tool that sends every monitor's adaptive sync as it is (wlr-randr 0.3,
  as Debian and Ubuntu package it, with `--scale` or `--mode`) had every change refused on a
  monitor without adaptive sync ("no adaptive sync"): turning it off there is now no refusal,
  only turning it on.
- **Fixed:** the same keys bound twice in one file, written two ways (`"Mod+L"` and `"Super+L"`
  with `mod = "Super"`) to do different things, are a config warning (and `pila --check-config`'s):
  one replaced the other with nothing said, so editing the line that lost changed nothing.
- **Fixed:** an X11 app's splash screen no longer takes the keyboard from the window being typed
  in, nor shows in Mod+Tab or on the taskbar; an X11 window asking to stay off the taskbar
  (`_NET_WM_STATE_SKIP_TASKBAR`) is no longer listed there.
- **Fixed:** text or files dragged from a Wayland app can be dropped on an X11 app, and from one
  X11 app on another: such drags went nowhere.
- **Fixed:** a drag and drop whose app quits (or crashes) mid-drag ends there: the window under
  it no longer waits for data nobody can send, until the button is released.
- **Fixed:** unplugging the monitor of a window being resized by its edge no longer makes it a
  thousand pixels wide (the pointer's jump to another monitor counted as a drag): the resize, or a
  move, ends there.
- **Fixed:** a menu closed by Pila (a new window, a workspace switch) or whose window was closed
  under it no longer leaves the pointer grabbed until the app gets to destroy the menu, which made
  the next click go to it; a menu a minimized window opens takes no grab.
- **Fixed:** unplugging a monitor while locked, with a button held on its lock screen, no longer
  keeps sending the pointer there.
- **Fixed:** a monitor turned off by `power-off-monitors` (or the idle timeout) that drops off and
  comes back while off, as many DisplayPort monitors do, stays off until input instead of lighting
  up by itself.
- **Fixed:** an app sharing the screen of a monitor at a fractional or doubled scale with the
  pointer sent apart (browsers) draws it at the right size, its tip where it points, instead of
  too big or off by a few pixels.
- **Fixed:** a screen share sends no more frames than the app asks for (OBS or a browser at 30 fps
  on a 144 Hz monitor got one per refresh, each read back for nothing), and a shared window that's
  minimized draws at the refresh rate instead of as fast as it can. A change made while the app
  was behind (holding every frame) is sent once it catches up, instead of only with the next
  change.
- **Fixed:** a window whose minimum size grew while it was maximized comes back at least that
  big, inside the screen, instead of at its old size spilling past the edge.
- **Fixed:** a window mostly on a monitor that's unplugged, with a sliver of it on another, is
  moved whole onto that one instead of being left almost off screen (and goes back when the
  monitor does).
- **Fixed:** a game holding the pointer in its window that leaves fullscreen (Alt+Enter) with the
  pointer outside its new size gets the pointer back inside, instead of letting it roam free while
  the game believes it's held.
- **Fixed:** an X11 dialog with no window of its own app as parent (Qt and Java set it on a hidden
  window of the app) belongs to the app's main window: it stays above it, and a modal one takes
  the focus when that window is clicked, instead of being buried under it.
- **Fixed:** an X11 window that takes no keyboard input (xclock, conky) no longer takes the focus
  from the window you're typing in when it opens or is clicked; it's only raised, and it's no
  longer listed in Mod+Tab.
- **Fixed:** a window of a fixed size (a dialog that can't be resized, from Qt, Java or Wine) is no
  longer maximized or snapped, which moved it to a corner at the same size; its title bar has no
  maximize button and its edges don't resize. It still goes fullscreen.
- **Fixed:** a window's menu near a panel (a bar at the bottom) opens away from it, as from the
  screen's edge, instead of under it.
- **Fixed:** the menus and tooltips of a panel on the bottom layer (waybar's own default) open
  above the windows instead of behind them, and take the clicks on them.
- **Fixed:** running out of file descriptors (a client holding thousands of them) no longer ends
  the session: apps that connect meanwhile are turned away, and `pila msg` no longer makes Pila
  spin and flood its log.
- **Fixed:** Pila starts when the login environment sets an `XKB_DEFAULT_*` variable to a layout,
  variant or rules file that doesn't exist (it fell back to a keymap built from the same values and
  crashed); it uses the US layout and says so.
- **Fixed:** what changes under a pointer that doesn't move gets it at once, as if it had moved: a
  window opening, closing, coming back or rising there (focused from a taskbar, restored), growing
  over it (fullscreen) or losing its title bar, a panel or notification showing up over it. The
  next click or scroll goes to what's on top there, no longer to what was there before.
- **Fixed:** a quick right click away from the window menu, which closes it and reaches the app
  under the pointer, no longer leaves the button held for that app (and the pointer stuck on it).
- **Fixed:** an X11 app resizing its own window while it's fullscreen, maximized or snapped (a game
  changing resolution) no longer leaves it smaller and still marked fullscreen.
- **Fixed:** a window that inhibits shortcuts (a virtual machine, a remote desktop) gets
  `Mod`+click and `Mod`+drag, which no longer move or resize it.
- **Fixed:** a menu of a window across two monitors stays on the monitor it opens on.
- **Fixed:** a pointer a game confines reaches the edge of its area and slides along it, instead
  of stopping short of it.
- **Fixed:** an app asking twice for the same resize (Steam) no longer keeps a resize from the top
  or left edge from moving the window as it grows.
- **Fixed:** a double click on a title bar the app draws itself (Qt) works: an app asking to move
  its window on the press keeps the pointer until it moves.
- **Fixed:** X11 windows that draw their own shadow (GTK on X11) fill the half or the screen they're
  snapped or maximized to, and their menus open where they should.
- **Fixed:** on bare metal, a frame that failed to draw is followed by one of the whole screen,
  leaving nothing stale; and a monitor unplugged or turned off with a display tool gives the
  others back the compression a mode too large for the link had taken from them.
- **Fixed:** X11 windows that set no cursor of their own show the cursor theme's arrow instead of
  X's.
- **Fixed:** `pila.log` no longer ends with a note that it reached its size limit when it didn't.
- **Fixed:** on bare metal, a degamma table or color matrix another session (KWin, gamescope)
  left on a monitor no longer tints Pila's colors.
- **Fixed:** an X11 app taking fullscreen off a window that isn't fullscreen (a floating or
  snapped one) no longer moves it to two thirds of the screen, centered.
- **Fixed:** an X11 window opening maximized, whose window rule says `open-fullscreen`, opens
  fullscreen, as a Wayland window does; it stayed maximized only.
- **Fixed:** a window recorded with the cursor (ext-image-copy-capture) while it's minimized or
  on another workspace no longer shows a cursor where the pointer is on the screen.
- **Fixed:** the panel where you confirm an app's global shortcuts fits on a narrow monitor (such
  as 1366 px wide at scale 2) instead of running past its edges with Save cut off.
- **Fixed:** an app bringing its window to the front during Mod+Tab (xdg-activation, X11's
  `_NET_ACTIVE_WINDOW`) ends the switch, as a taskbar does; on releasing Mod, the switcher's pick
  took the focus back.
- **Fixed:** the hot corner stays off over a fullscreen window with a window kept on top above it
  (a picture in picture), as the panels stay hidden.
- **Fixed:** an X11 window unmaximized and made fullscreen in quick succession (as Wine games do)
  comes back from fullscreen at its own size, not the size of the whole screen.
- **Fixed:** an X11 window placing itself across two monitors whose tops differ keeps its title
  bar on the monitor it's mostly on, not above that monitor's top edge.
- **Fixed:** nested, apps can draw into every shm format the GPU reads (10-bit, half float), as
  on bare metal, not only the two every compositor must offer.
- **Fixed:** the window switcher's and the shortcuts cheatsheet's 1 px border no longer lets the
  pointer through to the window below.
- **Security (portal):** the panel where you confirm an app's global shortcuts doesn't take Save
  (Enter or a click) for half a second after it appears, as the capture prompt's Allow and the
  share picker's Share: an Enter typed into an app as the panel pops up no longer gives the app
  keys that work in every window.
- **Fixed:** `focus-output` focuses the regular window on top of the other monitor, not a window
  kept on top above it (a picture in picture), as lowering a window already did.
- **Fixed:** a window going back to a monitor plugged in again keeps its place among the others,
  instead of coming up above the windows you used while that monitor was away.
- **Fixed:** on bare metal, a session whose only monitor is off in the config (`enabled = false`,
  or a setting kept from `wlr-randr`) starts with that monitor on and says why, instead of with no
  screen at all; when the config would turn every monitor off, the built-in screen is the one that
  stays on, else the leftmost, and the notification says so also when a monitor is unplugged.
- **Fixed:** an X11 window restored by its app (a tray icon raising it) while you're on another
  workspace brings you to its workspace, as a taskbar's restore does, instead of coming onto the
  one shown; while the screen is locked it stays minimized.
- **Fixed:** moving the pointer over the window menu's items redraws only the monitor the menu is
  on, not every monitor.
- **Fixed:** a window menu opened while another was open (an app asking for it again, or
  `window-menu` run meanwhile) closed at once, leaving none; it now takes the old one's place.
- **Fixed:** a screen share frame that failed to copy into a multi-plane buffer (a GPU format with
  more than one plane) is marked empty on every plane, not on the first alone, so apps keep the
  last frame instead of reading the others.
- **Changed:** `[environment]` warns about every variable it can't change, as it did for
  `WAYLAND_DISPLAY` and the others Pila sets: the activation token (`XDG_ACTIVATION_TOKEN`,
  `DESKTOP_STARTUP_ID`), `XCURSOR_THEME` and `XCURSOR_SIZE` when `[cursor]` sets them, and those Pila
  takes out of what it starts (other compositors' sockets such as `SWAYSOCK`, `NOTIFY_SOCKET`).
  They were dropped without a word.
- **Changed:** the quit dialog's and the capture prompt's lines under their title sit where the
  other panels' do (the quit dialog 6 px higher and as much shorter, the prompt's 2 px higher).
- **Security (portal):** the portal Pila serves answers xdg-desktop-portal alone: another program
  on the session bus can no longer ask it directly for global shortcuts in another app's name, nor
  close an app's screen share.

## 0.11.2 (2026-12-03)

- **Fixed:** a drag started in kitty (a tab dragged out, for one) could make its window
  vanish: Pila answered a drag only at the pointer's next move, kitty took the silence for a
  drag the compositor ignored and cancelled it, and Pila closed its connection for ending a drag
  object still in use. A drag now gets its pointer leave and drag enter as it starts.
- **Added:** the window under the pointer in the overview shows a close button on its top-right
  corner; a click there closes it (as `close` does) and the overview stays open.
- **Changed:** the overview's workspace thumbnails show the part of each monitor panels leave
  free, so a maximized window fills its thumbnail instead of leaving a strip of wallpaper where
  the bar is.
- **Fixed:** the overview's outline around the selected window takes the window's own corners
  (square around a maximized one), so its corners no longer poke out past the outline's.
- **Fixed:** a window blocked out of captures (`block-out-from = "capture"`) no longer shows
  in a screen cast or screenshot taken while the share picker is open: its preview in the
  picker's list is a black box there, as it is in the switcher.
- **Fixed:** a blocked window's menus are black in captures where they are, also for apps whose
  menus don't set a window geometry.
- **Fixed:** a drag started in an app with a blocked window no longer shows its icon (often a
  thumbnail of what's dragged) in captures.
- **Fixed:** a window on another workspace that closed or was unmapped while the overview was
  open stayed in that workspace's thumbnail until something else redrew it.
- **Fixed:** switching workspace while a blocked window was still fading out after closing
  showed it in captures for the length of the slide.

## 0.11.1 (2026-12-02)

- **Added:** `PILA_DEBUG_DAMAGE=1` tints red what each frame redraws, and the
  `profile-with-tracy` build feature profiles Pila with Tracy (for developers).
- **Added:** `block-out-from = "capture"` in a `[[window-rule]]` or `[[layer-rule]]` shows a
  window (its menus too) or a layer surface as a black box in every capture: screen shares,
  recordings, screenshots, the color picker. It shows on the screen as usual.
- **Fixed:** a monitor left in HDR by another session (a game in gamescope, another desktop) no
  longer looks washed out: Pila resets its HDR metadata and colorspace.
- **Added:** a built-in panel mounted sideways or upside down (handhelds, tablets) is turned
  upright as the kernel reports it, unless `[[output]] transform` says otherwise.
- **Added:** closing a laptop's lid with an external monitor on turns the built-in screen off and
  moves its windows to the monitor; opening it turns the screen back on.
- **Added:** `[cursor] hide-when-typing` hides the cursor when a window gets a key, and
  `hide-after-inactive-ms` after a while without pointer input, until the pointer is used. Both
  are off by default.
- **Added:** more libinput settings: `left-handed`, `disable-while-trackpointing`,
  `disable-on-external-mouse`, `scroll-method` and `scroll-button`, and an `[input.trackpoint]`
  section for pointing sticks. `scroll-factor` scales scrolling, nested too: a wheel's by
  `[input.mouse]`, a touchpad's by `[input.touchpad]`, a held button's by `[input.trackpoint]`.
- **Added:** programs Pila starts get an activation token (`XDG_ACTIVATION_TOKEN`,
  `DESKTOP_STARTUP_ID`): launching an app that's already running and only shows its window again
  (a chat app, a music player) brings that window to the front, from another workspace or
  minimized too, instead of leaving it behind.
- **Added:** `Mod+Escape` (`toggle-shortcuts-inhibit`) takes Pila's keys back from a window that
  inhibits shortcuts or grabs the keyboard (a VM, a remote desktop) without leaving it, and gives
  them back to it when pressed again.
- **Added:** `allow-when-locked = true` lets a `spawn` binding run on the lock screen. The default
  volume, brightness and media keys have it.
- **Added:** the `reload-config` action reads the config file again at once, for a script that
  changed it (`pila msg action reload-config`), without waiting for the save to settle.
- **Changed:** `pila --check-config` shows the line a mistake is on, with a caret under where it
  is, in the config file or a file it includes.
- **Fixed:** an app that stops reading for a moment while events pile up for it (a fast mouse's
  motions over a window that's busy) is no longer disconnected once 4 KiB wait: up to a megabyte
  waits for it.
- **Added:** Pila tells service managers other than systemd that the session is ready, by the
  descriptor in `NOTIFY_FD` (dinit's `ready-notification = pipevar:NOTIFY_FD`).
- **Added:** `pila msg config` says whether the config file is the one in use and, if it isn't,
  why (it couldn't be read at startup, or the last save couldn't be reloaded), with its warnings;
  `subscribe config` follows it. A bar can show a broken config without a notification daemon.
- **Fixed:** under systemd, an app the kernel kills for running out of memory no longer stops
  `pila.service`, and the whole session with it (`OOMPolicy=continue`).
- **Fixed:** on bare metal without in-fences in KMS (legacy KMS, NVIDIA drivers before 560.35.03), a
  frame waits for its render to finish before it's shown, a refresh period at most, instead of
  possibly being scanned out half drawn.
- **Fixed:** a binding to `switch-layout`, `power-off-monitors` or `power-on-monitors` works on the
  lock screen, as `pila msg` already did: the layout a password is typed in can be switched there.
- **Fixed:** a GTK app asking to move its window with the press of a drag it started no longer
  turns the drag into a window move.
- **Fixed:** Pila quits cleanly on SIGHUP (a login session ending without systemd): Xwayland,
  the IPC socket and the monitors' gamma were left as they were.
- **Changed:** the Noctalia preset sets `gaps = 12`, around maximized and snapped windows as
  around Noctalia's bar.

## 0.11.0 (2026-12-02)

- **Added:** `title-bar = true` in a `[[window-rule]]` puts Pila's title bar, with its buttons and
  resize border, on a window that draws its own decorations, for an app whose window can't
  otherwise be resized or maximized with the mouse. An app that asked to draw its own is told
  Pila draws them, and gets its own back when the rule goes.
- **Added:** Noctalia is supported as a whole desktop shell: a preset to copy to
  `~/.config/pila/config.toml`, installed as `/usr/share/doc/pila/noctalia.toml`, starts it in
  place of the default tools, binds its launcher, lock screen, screenshots, control center,
  clipboard history, settings and on-screen display keys, turns Pila's layer animations off for
  its panels, gives its settings window Pila's title bar, and lets it capture unasked under
  `[permissions] enforce = true` (its lock screen takes a picture as it locks). The cheatsheet
  shows its lock key. "Using Noctalia" in the manual covers screen-off, logout and what it doesn't
  do on Pila yet.
- **Added:** `include` merges other files under the config, such as the `[colors]` a theming tool
  writes: tables key by key, the config file's values winning. Saving an included file reloads
  quietly (no "Config reloaded" notification, only problems are shown). A warning says when the
  config file sets everything an included file sets in a table or key (as the generated
  `config.toml`, which sets every default, does for `[colors]`).
- **Added:** Pila's title bars, switcher and panels can follow Noctalia's palette: a Noctalia
  template, installed as `/usr/share/pila/noctalia-template.toml` (`/usr/local/share/pila` by
  `scripts/install`), writes Pila's `[colors]` each
  time its palette changes, and the Noctalia preset includes it. The manual also shows how to make
  Noctalia's keyboard-layout widget switch the layout on Pila.
- **Fixed:** With `[permissions] enforce = true`, the capture prompt stays up while the program
  that asked is still connected, even if it gives up its request: a shell that times out a
  screenshot after a second took the prompt away before it could be answered. The answer counts
  for its next request (the screenshot taken again). The prompt closes once that program quits.
- **Fixed:** A capture prompt closed by a `deny` rule reloaded no longer counts as the user's Deny:
  once the rule is gone, the program is asked again on the same connection.
- **Fixed:** A window maximized, snapped or moved by a key right after a resize from its left or top
  edge, before the app had drawn the resize's last size, no longer ends up shifted sideways (or
  up) by that resize.

## 0.10.2 (2026-12-02)

- **Changed:** The share and screenshot picker is one size whatever it offers, on either tab
  (smaller only on a monitor too small for it).
  Screens draws the monitors as they're laid out, each with its live preview and its name and
  resolution on it, with All screens and Region as buttons under them; Windows is a list of rows,
  a small live preview and the title each. The mouse wheel moves the selection, and no longer
  scrolls the window behind any of Pila's modal panels.
- **Changed:** App screenshots through the portal always show Pila's picker, even when the
  portal's permission store would let the app take one without asking: any program on the session
  bus could ask Pila's portal backend directly for the whole screen, past `[[permission]]` deny
  rules. With more than one monitor, the picker offers **All screens**, the whole layout as it
  was taken without asking before (tools such as Flameshot ask for it).
- **Fixed:** With `render-gpu = "auto"` on a machine whose firmware framebuffer (`simpledrm`)
  doesn't say it's the boot display, such as a cloud VM with a GPU that has no connectors, Pila
  renders on that GPU again rather than on the CPU for the framebuffer (0.10.1 picked the
  framebuffer).
- **Fixed:** The share picker's Share and Remember (Enter, space, `R`, their buttons) only work half
  a second after it appears, as the capture prompt's Allow does: keys typed into an app as the
  picker popped up could share the screen. Both, and the prompt's Allow, look dimmed until they
  work.
- **Fixed:** A monitor unplugged while the share picker is open is no longer offered (nor All
  screens, with one monitor left): a selection on it, where Enter took nothing and the app was told
  the user cancelled, moves to a screen still there, the picker, if it was on that monitor, to
  another one, and a region being dragged on it goes.
- **Fixed:** A saved config that denies both the program a capture prompt asks about and one
  waiting its turn no longer brings up the second prompt, whose Allow let that program capture.
- **Fixed:** A cursor theme or size changed by a config reload is drawn as soon as it's read:
  until the pointer moved or something redrew, the built-in arrow stayed.
- **Fixed:** An app's global shortcuts are bounded: descriptions are cut to 200 characters, and
  more than 64 shortcuts at once, or an id longer than 256 bytes, are refused, and so is a 17th
  session of an app with the same app id (a sandboxed one's). An app could make the shortcuts
  panel copy megabytes of text on every frame.
- **Fixed:** A captured window moved to another monitor stays one capture: it was listed as ended
  and started again (`pila msg captures`' `last`, a second entry for a second, a new tray Stop),
  and a portal window share's Stop held from before the move stopped nothing.

## 0.10.1 (2026-12-01)

- **Fixed:** With `render-gpu = "auto"` on a system with no boot GPU, such as a system on a chip
  whose display controller and GPU are separate cards, Pila picks the card with connectors again
  (0.10.0 picked the GPU, which drives no screen, leaving every monitor off). Cards are also
  weighed in the order of their numbers.
- **Changed:** The Spanish translation says "Mouse" rather than "Ratón".
- **Fixed:** A window dragged by its only tab (`xdg-toplevel-drag`) keeps its dialogs above it.

## 0.10.0 (2026-11-30)

- **Added:** Tabs dragged out of a window become windows of their own that follow the pointer
  until the drop, and a window dragged by its tab moves with it, in apps that use the
  `xdg-toplevel-drag` protocol (such as browsers).
- **Removed (breaking):** `pila msg capture-permissions` and `pila msg forget-capture-permission`,
  and with them the `capture_permissions` answer; the IPC `protocol` is now `2`. An Allow in the
  capture prompt still lasts until you log out. **Migration:** to take one back sooner, or to
  refuse a program every time, add a rule; a saved config applies it at once and stops the
  program's captures:

  ```toml
  [[permission]]
  executable = "/usr/bin/wf-recorder"
  access = "deny"
  ```

  Scripts that check `protocol == 1` for the other requests can accept `2`: nothing else changed.
- **Added:** Pila's own text (its panels, the window menu, its notifications and its tray icon)
  follows your language, from `LANG`, `LC_MESSAGES` or `LANGUAGE` (an `[environment]` one counts,
  and a reload applies it). Spanish and Simplified Chinese are the first translations; they're
  gettext catalogs in `po/`, embedded in the binary (CONTRIBUTING.md, *Translations*).
- **Changed:** Pila's panels grow to fit longer text in another language: the dialogs, the share
  picker, the window menu, the banners and each column of the shortcuts cheatsheet. In English
  they're as before.
- **Changed:** `pila-check` ends with the link to a test report and the command that gathers
  the system details for it, whether the checks passed or not.
- **Added:** `render-gpu` chooses the GPU Pila renders on (`"auto"` by default, or a device such
  as `/dev/dri/by-path/pci-0000:01:00.0-card`), taking effect at the next start.
- **Fixed:** A boot display that can't render (such as `simpledrm` on a virtual machine's display,
  or before a GPU's driver takes over) is no longer chosen as the GPU to render on when a GPU that
  can render is present, which left Pila drawing on the CPU.
- **Added:** `Mod+L` locks the screen with `swaylock` by default, in Pila's colors like the
  idle lock (`swaylock -f`; bind it to another locker in `[bindings]`).
- **Fixed:** With monitors of different resolutions, an open overview no longer redraws every
  workspace thumbnail on every frame; a monitor's thumbnails are redrawn only when what they show
  changes.
- **Fixed:** A window that opens while the screen is locked no longer ends up above windows kept
  always on top once unlocked.
- **Fixed:** Unplugging the monitor under the pointer while the screen is locked now gives the
  pointer to the lock screen of the monitor it moves to, instead of leaving it on the unplugged
  monitor's lock surface.
- **Changed:** The default `swayidle` line now locks the screen after 15 minutes of inactivity
  (was 5) and turns the monitors off after 20 (was 10). Configs with their own `autostart` keep
  their timings.
- **Fixed:** Moving a window can no longer push its title bar underneath a top bar (or past the
  monitor's top edge), where the mouse could not grab it again; the window now stops at the bar's
  edge while the pointer continues freely.
- **Added:** A `window-menu` action opens the focused window's menu from the keyboard, bound to
  `Alt+space` by default (regardless of `mod`), matching other desktops.
- **Added:** `Alt+F4` now closes the focused window by default regardless of `mod`, matching other
  desktops (`Mod+Shift+Q` still works as well).
- **Added:** Pressing Escape while moving or resizing a window cancels the drag and returns the
  window to its previous position and state (re-maximizing or re-snapping it if the drag had
  pulled it out).
- **Added:** Middle-clicking a Pila title bar lowers the window behind the others; if it was
  focused, focus moves to the window now on top, skipping always-on-top ones (a
  picture-in-picture video) unless only those are left.
- **Added:** Double-clicking a Pila title bar maximizes or restores the window, matching other
  desktops.
- **Fixed:** Title bar buttons (minimize, maximize, close) now trigger on mouse release over the
  button rather than on press, so dragging off cancels the click. While held over the button, it
  renders pressed (darker background, icon shifted down 1 px).
- **Fixed:** Reducing `workspaces` on a config reload while on a removed workspace now keeps focus
  on the window moving to the last remaining workspace instead of switching focus to a window
  already there, and avoids sliding on-screen windows out and back in.
- **Fixed:** Copying a client's shared-memory buffer to the GPU no longer waits indefinitely for the
  previous copy to finish (introduced in 0.9.10); after 4 ms it falls back to striped uploads so an
  unresponsive GPU cannot freeze Pila.

## 0.9.11 (2026-11-28)

- **Fixed:** A client's shared-memory buffer larger than all the monitors together (any app could
  commit one of a gigabyte or more) no longer leaves the GPU buffers that large copies go through
  (new in 0.9.10) at its size until Pila exits: copies that large go straight to the GPU, as they
  did before, and each of those two buffers grows at most to a window across every monitor (on
  a fractional scale, drawn at the whole scale above it, as apps without fractional scaling
  draw). Unplugging or disabling a monitor makes them smaller again.
- **Fixed:** On a monitor with a fractional scale, an app without fractional scaling that draws
  in shared memory (GTK 3 and Qt 5 apps, which draw at the whole scale above it) no longer makes
  Pila take twice as long over each copy as its window is made larger (up to 13 ms a step on a
  2560x1440 monitor at 1.25), nor over its first whole-screen pictures, which could miss a
  refresh: those GPU buffers are made ahead at the size such apps draw at, and one that still
  has to grow (a window across two monitors) doubles instead of growing at every copy.
- **Fixed:** A monitor coming back on in a lighter mode, or the nested window shrunk very small,
  now sizes those GPU buffers for it too; several monitors found at once size them once, and
  applying monitor settings that don't change them no longer waits for the GPU.

## 0.9.10 (2026-11-28)

- **Fixed:** A whole-screen picture from shared memory (swaybg's wallpaper, at startup or when
  it changes) no longer holds Pila for 10 to 20 ms on AMD's radeonsi, which could miss a
  refresh: large copies to the GPU go through buffers made ahead, as monitors are set up. The
  first copy of a 2560x1440 wallpaper takes under 3 ms.
- **Fixed:** Reducing `workspaces` in a reload while on a workspace that goes no longer loses
  its windows: they come to the last workspace left, on screen, where they used to stay
  unmapped on the workspace gone, out of reach.
- **Fixed:** A minimized window restored from a taskbar (wlr-foreign-toplevel's
  `unset_minimized`) comes back on its own workspace, which is shown, and takes the focus, as
  when it's activated; it used to appear on the workspace you were on, without the focus.
- **Fixed:** An app that asks to keep the screen on over D-Bus (`org.freedesktop.ScreenSaver`'s
  `Inhibit`) and leaves the bus right away no longer keeps it on for good: its leaving could be
  seen before its call, leaving a cookie no one would give back. An app now holds at most 32
  such inhibitors at once; the next is refused.
- **Fixed:** The screen could still be kept on by such an app gone right away when another app
  asked to keep it on at the same moment: the second request reported the first app's request,
  not yet checked, and nothing took it back once it was dropped.
- **Fixed:** The config's watch follows a symlinked config pointed to a file elsewhere (stow,
  home-manager): edits to the new file reload it, where only the first target was watched.
  Changes lost because too many came at once (an inotify queue overflow) now reload as well, and
  a watch that can no longer read its events stops with one warning instead of spinning and
  filling the log.

## 0.9.9 (2026-11-27)

- **Changed (breaking):** Direct screen capture permissions are kept in one place, the
  configuration. The capture prompt no longer has **Remember**: Allow lasts until you log out, as
  it did without it, and `~/.local/state/pila/capture-permissions.json` is no longer read or
  written. With two stores, a rule and a remembered answer could disagree; now the `[[permission]]`
  rules are the only thing that lasts, and the prompt says so. **Migration:** for each program you
  had remembered (`pila msg capture-permissions` on 0.9.8 listed them, or see that file), add a
  rule, then delete the file:

  ```toml
  [[permission]]
  executable = "/usr/bin/wf-recorder"
  access = "allow"
  ```

  `pila msg capture-permissions` and `forget-capture-permission` work as before, for what was
  allowed in the prompt; `persistent` is now always `false`. Portal screen sharing keeps its own
  Remember (the portal's standard mechanism).
- **New:** A capture indicator. While a program captures the screen, through the portal or
  directly (`grim`, `wf-recorder`), a small accent square lights the middle of the top edge of the
  monitor being captured, on the screen only, never in the capture (`[permissions] indicator =
  false` turns it off). An icon in the system tray (waybar's, or any bar's that hosts
  StatusNotifierItems) shows it too, while something captures: its tooltip says who captures what,
  and its menu stops a capture; a program stopped can't capture again until it restarts
  (`[permissions] tray = false` turns it off). `pila msg captures` lists who captures what, and
  `pila msg --waybar captures` follows it as a waybar custom module.
- **New:** `pila msg captures` also names the capture that ended last, and how long ago (`last`,
  with `ended` in Unix seconds, in the JSON answer and the `captures` event), so a screenshot over
  before you could look at the indicator can still be told apart.
- **New:** `pila msg idle-inhibitors` lists the apps keeping the screen on now: those that asked
  over D-Bus (`org.freedesktop.ScreenSaver`), with the reason they gave, and the visible windows
  with a Wayland idle inhibitor. Handy to find a forgotten browser tab keeping the session awake.
- **New:** Apps calling `org.freedesktop.ScreenSaver`'s `SimulateUserActivity` (remote desktops,
  some players) now count as user activity, as input does, and `GetActive` answers whether the
  session is locked; both used to fail as unknown methods.
- **Changed:** The quit dialog's and the capture prompt's buttons are the size of the other
  dialogs' (the share picker's and the app shortcuts panel's): one size for every dialog.
- **Fixed:** Maximizing or snapping a window across two monitors of different sizes could send it
  to the first monitor when its middle fell beside the shorter one; it now goes to the monitor it
  is mostly on.
- **Fixed:** A window title cut short ("…") on a narrow window stayed cut once the window was
  widened or maximized, until the title changed.
- **Fixed:** The capture prompt's question was cut short ("…") for programs with names as long as
  `wf-recorder`. It now reads "Allow wf-recorder to capture your screen?" (the line below still
  says it can see any window), and the prompt is a little wider, so it fits whole for names as
  long as `gpu-screen-recorder`.
- **Fixed:** Editing `[colors]` while the share picker, the color picker, the apps' shortcuts panel or
  the region guide was open left their text in the old colors until they were opened again.
- **Fixed:** When another program already owned `org.freedesktop.ScreenSaver`, Pila left its
  interface registered on its own D-Bus connection anyway; it now removes it.
- **Fixed:** A commit an app timed (wp-commit-timing) for just before a refresh, on a still
  screen, could be shown a refresh late: Pila woke too early to draw the frame for it and then
  drew nothing. It now draws that frame in time for the first refresh at or after the moment asked.
- **Fixed:** The outline of a shared screen region stayed where it was when its monitor moved (a
  config reload, a display tool), while the stream followed the monitor; it follows too now.
- **Fixed:** The portal kept every screen-sharing session an app ever created, and starting one
  the app had already closed showed the share picker for it. A closed session is now forgotten,
  and starting it fails.
- **Changed:** A wrong `rounded-corners` value is reported with the line it's on, as other
  settings' are.
- **Changed:** A new default wallpaper: the plain `background` with a small pile of three bars in
  the bottom-right corner (halfway to `hover`, `hover`, and the `snap-preview` accent on top), in
  place of the outlined window stack. Still drawn from `[colors]`.

## 0.9.8 (2026-11-26)

- **New:** Mod+Shift+E asks before quitting, in a dialog (Enter, Mod+Shift+E again or Quit to
  quit; Esc or Cancel to stay): the new `confirm-quit` action, now its default. `quit` still
  quits at once, for `pila msg action quit` and logout menus; a config that binds
  `"Mod+Shift+E" = "quit"` keeps doing so.
- **New:** Direct screen capture permissions (`[permissions] enforce = true`, off by default):
  programs capturing through wlr-screencopy or ext-image-copy-capture (grim, wf-recorder) are
  allowed or denied by `[[permission]]` rules on their executable path, or asked with a prompt
  (Allow, Deny, Remember); `pila msg capture-permissions` lists what's allowed and
  `pila msg forget-capture-permission <id>` (or `all`) revokes it. Portal sharing is unchanged.
- **New:** Apps that ask over D-Bus to keep the screen on (`org.freedesktop.ScreenSaver`'s
  `Inhibit`, as Firefox, Chromium, mpv and call apps do, and Flatpaks through the portal) now
  keep swayidle from locking the session and turning the monitors off, as apps using the Wayland
  idle-inhibit protocol already did. Pila's log names each app that asks.
- **Changed:** Pila's panels no longer show key hints (the welcome screen, the quit dialog, the
  capture prompt, the share picker, the app shortcuts panel, the shortcuts cheatsheet, the color
  picker and region banners), for a cleaner look. The keys work as before and are in the
  manual. The cheatsheet is shorter, without its footer.
- **Fixed:** A program could answer Pila's screen share picker or global shortcuts panel by
  typing on a virtual keyboard (as `wtype` does), sharing the screen with itself or confirming
  its own shortcuts. Keys from virtual keyboards now answer none of Pila's prompts; the
  keyboard and the pointer still do.
- **Fixed:** `pila msg forget-screen-share` answered "forgot 0" before Pila had read the
  remembered shares (it does once it serves the portal), and those read after were back; it now
  fails, saying why.
- **Fixed:** A remembered screen share forgotten right after one was remembered (or app
  shortcuts changed twice in quick succession) could be back after a restart: two saves of the
  same file could finish in the wrong order, or write the same temporary file at once. Saves
  are now written in the order they were made.
- **Fixed:** With `hot-corner-delay` set, the overview could open after the pointer had left the
  corner by a jump rather than a move (`focus-output`, or the corner's monitor unplugged).
- **Fixed:** The hot corner, a swipe or `pila msg` could open the overview behind the screen
  share picker or the global shortcuts panel.
- **Fixed:** A monitor asked to power on while Pila's session was on another VT, and then off
  again (swayidle's timers keep running there), still came on when the session came back.
- **Fixed:** A monitor whose DisplayPort link went bad and that couldn't be turned back on stayed
  off for good; it now comes back with input or `power-on-monitors`, and power clients are told
  it's off.
- **Fixed:** A monitor set up again on a CRTC with another gamma size lost its night light
  (wlsunset) until the client set its ramps again on its own; the client is now told at once,
  so it does.
- **Fixed:** wf-recorder could quit while recording (with an mp4 file) when another capture
  started, such as a portal share's picker or grim: a second frame copied in the same refresh
  was presented at the same time as the first, which the recorder refused. Captures now get one
  frame per refresh of their output.
- **Fixed:** A window restored from full screen or maximized next to another monitor could leave
  a strip of its shadow on that monitor until something else redrew it (since 0.9.7): stretched
  with the window, the shadow reached further than the monitors asked to redraw.

## 0.9.7 (2026-11-24)

- **New:** The overview's hot corner can be any corner of the screen (`[overview]
  hot-corner-position`), and made harder to hit by accident: `hot-corner-pressure` asks for the
  pointer to be pushed that many logical pixels past the corner (with a mouse or touchpad), and
  `hot-corner-delay` for it to stay there that many milliseconds. By default it's still the
  top-left corner, at once.
- **Fixed:** A monitor whose DisplayPort link went bad (after a resume, or through a dock) while
  Pila's session was on another VT could be left off; it's now set up again when the session is
  back. And when the link could no longer carry the monitor's mode, the monitor stayed off: it
  now comes on with a lighter mode, and windows and panels follow it.
- **Fixed:** A monitor powered on (`pila msg action power-on-monitors`, `wlopm`) while Pila's
  session was on another VT stayed off; it now comes on when the session is back.
- **Smithay updated** (10 commits to `54cf9c10`, fork rebased; 0.9.6's pin preserved as tag
  `rev-afdce320`): drops the fork's zero-width text-cursor patch (now upstream) and stops
  re-broadcasting unchanged selections.
- **Fixed:** A newly allocated 1440p shm buffer (such as `swaybg`'s first wallpaper on a 2560×1440
  monitor) could still spike to ~15 ms on AMD APUs (`radeonsi`) with 128 KiB strips and a cold
  upload path. Pila now warms up `glTexSubImage2D` at renderer startup and uploads shm buffers in
  64 KiB strips, keeping 1440p uploads under 8 ms (and logs any upload over 8 ms as `slow upload`).
- **Improved:** Lowered CPU overhead in the event loop (`after_frames`), per-frame scene building,
  and multi-monitor redraws: housekeeping skips animation stepping, slide-pool trimming, capture
  timing, and hidden-surface scans when nothing needs them; focus changes, animations, fill states,
  and unknown-role surface commits only redraw affected outputs; `Pila::scene` caches decomposed
  blur regions per surface and skips full hit-testing when the pointer isn't over any title bar.

## 0.9.6 (2026-11-24)

- **New:** Screen sharing can be remembered for an app. When an app asks the portal to remember its
  share (Kooha and OBS do), the share picker shows a **Remember** toggle (`R`, or a click; off by
  default). With it on, the app gets the same monitor, region or window again next time without the
  picker; if that isn't there, the picker asks again. `pila msg screen-shares` lists what's
  remembered and `pila msg forget-screen-share <id>` (or `all`) revokes it. Grants meant to last
  are kept in `~/.local/state/pila/screen-shares.json`.
- **Fixed:** Recording a shared region in full-screen mode failed in Kooha (a missing GStreamer
  plugin, it said) when the region had an odd width or height in pixels, which video encoders such
  as x264 refuse. A region is now shared with even sides: one rounded down loses its last column
  or row, and the guide shows the size shared.
- **Fixed:** A share picker, color picker or app shortcuts panel opened in Pila's first moment
  (an app started with the session asking right away) could stay without its text until it was
  opened again, and the shortcuts cheatsheet could take the keys without showing. They now get
  their text as soon as the fonts have loaded.
- **Fixed:** A config with a NUL character (`"\u0000"`) in a key of a binding or in `[keyboard]`
  crashed Pila at startup, on a reload, and `pila --check-config`; such a file is now refused
  with a message. So is a NUL in a key remembered in `app-shortcuts.json`, which crashed Pila
  when the app asked for its shortcuts.
- **Fixed:** A key written by its code (`Ctrl+0x41`) in a binding, or in an app's global shortcut,
  never fired when it named a capital letter. It now stands for the key, as its name does.

## 0.9.5 (2026-11-23)

- **Security (lock screen and screen sharing):** If two apps asked to share the screen at once,
  locking the session showed the second request behind the lock screen, where Enter or a click
  shared the screen (or took a screenshot) without the user seeing what was asked. Locking now
  cancels every pending request, Pila's panels take no input while locked, and nothing is shared
  while locked.
- **Security (screen sharing):** An app receiving a screen share could crash Pila, and with it the
  session, by shrinking a shared-memory buffer (`SIGBUS`). The buffers are now sealed at their size.
- **Fixed:** Locking while `Mod+Tab` was held left the switcher open underneath, and a click on the
  lock screen could activate a window. Locking now ends the switch.
- **Fixed:** Every screenshot (`grim`, the portal's) and the first frame of every screen share
  into shared memory held Pila up to 9 ms at 1920x1080, which could make a monitor miss a
  refresh. The pixels are now written into the app's buffer on a thread of their own.
- **Fixed:** A blur region made of very many rectangles cost several milliseconds of CPU on every
  frame; past 64 rectangles it's now blurred as its bounding box.
- **Fixed:** Nested subsurfaces could be placed past Pila's 32768 px limit by moving a parent back
  without applying it.
- **Fixed:** With `gaps`, the shadow of a maximized window that reached the next monitor wasn't
  redrawn there, appearing late and staying behind after the window closed.
- **Fixed:** Taskbars using `ext-foreign-toplevel-list` didn't get title or app id changes from
  minimized windows or windows on other workspaces.
- **Fixed:** Windows brought onto the current workspace by lowering `workspaces` were stacked above
  always-on-top windows.
- **Fixed:** Games running through Xwayland that lock the pointer could make it jump when
  unlocking (Pila ignored their pointer position hint).
- **Fixed:** The share picker read desktop entries outside the data directories for app ids
  containing a path, and could block on a FIFO.
- **Fixed:** `pila-session` didn't remove `XAUTHORITY` from the systemd user environment when the
  session ended.
- **Fixed:** Two screenshots saved at the same moment (two apps asking) could write over each
  other, so an app got another's picture. Each is now its own file, readable by the user alone.
- **Fixed:** A remembered global shortcut read back from `app-shortcuts.json` was bound even if no
  app could be given that key (a plain letter); such an entry is now dropped and the app is asked
  again.
- **Fixed:** A share or screenshot asked while the color picker or an app's shortcuts panel was
  open showed its panel over it; it now waits for the other to close. The color picker no longer
  opens over the shortcuts panel.
- **Fixed:** An X11 menu or tooltip could end up below a window opened or raised while it was
  shown.
- **Fixed:** Maximizing on an output too short for `gaps` and a title bar asked the window for a
  negative height.
- **Fixed:** A window held (pressed or dragged) in the overview that closed meanwhile stayed held.
- **Fixed:** Session restore accepted a toplevel renamed to nothing, created sessions past its cap
  when all were in use by several apps, and restored sizes from `sessions.json` that no window
  could have (a negative one crashed debug builds).
- **Fixed:** The bell's flash redrew every monitor instead of the ringing window's.
- **Fixed:** `pila msg --json` passed DEL and C1 control characters from window titles to the
  terminal as they were; they're now escaped.

## 0.9.4 (2026-11-23)

- **Share a screen region:** The share picker now includes **Region** after the monitor list for
  both screen sharing and app screenshots. Picking it hides the panel and turns the pointer into a
  crosshair: drag a rectangle on a monitor (with a top banner showing its size) and release to
  share it, or press Escape to return to the picker. The app sees it as a fixed monitor of that
  size showing whatever appears inside the area. While active, a thin accent-colored outline marks
  the shared region on screen without appearing in the stream.
- **Tabbed share picker:** When an app supports window sharing (and for all screenshots), the
  picker splits into two tabs, **Screens** (monitors and region) and **Windows**, instead of showing
  everything at once. Switch tabs with `Tab`, `Shift+Tab`, or a click; each tab remembers its
  selection and the panel stays centered without jumping.
- **Fixed:** GStreamer-based recorders (such as Kooha) recorded 0-second clips during screen
  sharing; Pila's PipeWire frames now include presentation timestamps (`SPA_META_Header`).
- **Fixed:** The AUR `pila-git` package failed to link under `makepkg`'s default LTO flag
  (undefined `spa_*` symbols); LTO is now disabled in its `PKGBUILD`.

## 0.9.3 (2026-11-22)

- **Fixed:** Launching Pila without `XDG_RUNTIME_DIR` (e.g., via `sudo` or outside a login
  session) crashed with a backtrace; it now prints a clear error explaining what is missing and
  how to launch it.
- **Fixed:** `scripts/tty` failed with `"Permission denied"` writing `pila.portal` when Pila was
  also installed system-wide.
- **X11 app names in the share picker:** The share picker now identifies X11 apps (such as Chrome,
  Discord, or OBS running under Xwayland) by their requesting window, matching Wayland apps.

## 0.9.2 (2026-11-22)

- **Restored `.deb` and `.rpm` packages:** 0.9.1's packages failed to build due to a packaging
  error left over from dropping `xdg-desktop-portal-wlr`. 0.9.2 is identical to 0.9.1 with working
  packages (see 0.9.1 below for changes). CI now builds distro packages on every change to catch
  this before releases.

## 0.9.1 (2026-11-22)

- **Single-window screen sharing:** Apps that support window sharing (browsers, video calls, OBS)
  now see all windows in Pila's share picker below the monitors (ordered by recent use, including
  minimized and other-workspace windows) as live previews. Shared windows stream at their own size,
  keep updating while covered, minimized, or on another workspace, pause updates while locked, and
  end cleanly when closed. `xdg-desktop-portal-wlr` is no longer needed to share individual
  windows.
- **Built-in app screenshots:** Portal screenshot requests (browsers, Flatpaks) are now handled by
  Pila. Apps permitted to capture without prompting receive all monitors laid out together;
  otherwise, the picker lets you choose a monitor or a single window (even covered or minimized)
  and click **Take**. Screenshots omit the pointer and are stored in
  `$XDG_RUNTIME_DIR/pila-screenshots` (last 10 kept). If you maintain your own `pila-portals.conf`,
  set `org.freedesktop.impl.portal.Screenshot=pila`.
- **Unsandboxed app names in the share picker:** Apps outside a sandbox that provide a parent
  window handle now show their actual app name instead of `"An app asks to share a screen"`.
- **Dropped `xdg-desktop-portal-wlr`:** With screen sharing, window sharing, and app screenshots
  built into Pila, packages no longer recommend `xdg-desktop-portal-wlr` and Pila no longer
  installs `/etc/xdg/xdg-desktop-portal-wlr/pila` (`scripts/tty` stops writing
  `~/.config/xdg-desktop-portal-wlr/pila`, leaving any existing file alone). You can still opt back
  in via your own `pila-portals.conf`.
- **App global shortcuts:** Apps requesting global shortcuts via the desktop portal (push-to-talk,
  recorder hotkeys) now work across all windows. On first request, a panel lets you confirm or
  rebind each shortcut (Backspace unbinds; keys used by Pila or another app are rejected) and
  persists your choices per app. Bound keys go only to that app and are disabled while locked. If
  you maintain your own `pila-portals.conf`, add
  `org.freedesktop.impl.portal.GlobalShortcuts=pila`.
- **Screen color picker:** Portal color picker requests (GTK color chooser, GIMP, Inkscape) switch
  the pointer to a crosshair with a top banner; click any pixel to sample or press Escape to
  cancel without leaking clicks to apps.
- **Upfront build-dependency checks in `scripts/install`:** Checks for `pkg-config`, required
  `-dev`/`-devel` libraries, and `libclang` before invoking Cargo, listing missing dependencies
  clearly instead of failing deep inside `bindgen`.

## 0.9.0 (2026-11-22)

- **Built-in screen sharing:** Browsers, OBS, and video call apps now share screens directly
  through Pila's own `xdg-desktop-portal` backend (`pila.portal`) over PipeWire, replacing
  `xdg-desktop-portal-wlr` for screen casts. When requested, a modal picker names the app and
  displays live monitor previews (click or arrows, Share/Enter, Cancel/Escape; locking cancels the
  prompt). Frames render directly into client dmabufs when supported (~0.2 ms CPU/frame at 1080p),
  falling back to shm read-back, and adapt to monitor rotation or scaling. Pila now depends on
  `libpipewire` (and `libclang` at build time).
- **Unified panel styling:** The window menu now matches the window switcher, shortcuts
  cheatsheet, and share picker (shared background, border, rounded corners, accent hover highlight,
  consistent title layout, and footer key hints). The cheatsheet and welcome screen dim all
  monitors while visible, matching the share picker.
- **Fixed:** The window menu now renders above the shortcuts cheatsheet if both are open (e.g., via
  `pila msg action show-shortcuts`).
- **Capture copy budgets in `pila-check`:** `pila-check` now checks shm capture read-backs
  (`copies` in frame stats, ≤ 8 ms each), since they run on the event loop like shm uploads.

## 0.8.3 (2026-11-22)

- **Gaps:** Added `gaps` (logical pixels, default `0`) to leave space around maximized and snapped
  windows and between snapped halves/quarters. When non-zero, maximized windows keep their shadow
  and rounded corners; fullscreen windows still cover the full monitor.
- **Snapped windows respect new bars:** Snapped windows now reposition below newly opened or
  resized bars (such as `waybar` starting after an app opens at login), matching maximized windows.
  Refitting a maximized window to a bar no longer raises it above other windows.
- **Striped shm uploads:** CPU-drawn client buffers (`foot`, `swaybg`, software Xwayland apps) now
  upload to the GPU in strips instead of all at once. On AMD, full-frame 1080p uploads previously
  spiked to 10–22 ms about a third of the time, dropping a frame when opening fullscreen `foot`;
  striped uploads stay under 5 ms (`pila-check` now enforces an 8 ms cap).
- **Direct-scanout diagnostics:** `pila::frames` now logs why a fullscreen buffer was rejected for
  direct scanout (format, modifier, and whether scanout dmabuf feedback was sent). On AMD with
  Mesa 26.3, OpenGL apps keep a compressed layout the display engine rejects (tracked in
  `docs/ROADMAP.md`).

## 0.8.2 (2026-11-21)

- **Security (no abstract X11 sockets):** Xwayland previously listened on an abstract Unix socket
  with no filesystem permissions, allowing sandboxed Flatpak apps (with network access but no X11
  permission) or other local users to access X11 clipboards and inject keystrokes. Pila now binds
  only the filesystem socket in `/tmp/.X11-unix`.
- **Security (Xwayland cookie auth):** Xwayland now runs with `-auth`. Pila generates a
  per-session user-only `XAUTHORITY` cookie in `$XDG_RUNTIME_DIR` and passes it to child processes
  and the TTY D-Bus session bus, rejecting unauthorized X11 connections.
- **Security (no focus stealing on hover):** Apps could previously mint an `xdg-activation` token
  from a mere pointer-enter serial and steal keyboard focus while hovering. Only a click qualifies
  now, and only until keyboard focus moves elsewhere.
- **Blur behind app menus:** Added window-rule options `popup-blur` (`true`/`false`) and
  `popup-corner-radius` to blur behind menus and popups that don't request blur themselves (such as
  GTK menus), following their rounded corners and popover shapes while skipping client-side
  shadows. Works alongside `opacity`.
- **Faster shm uploads:** CPU-rendered buffers (`swaybg`, `foot`, software Xwayland apps) now
  upload to the GPU on commit instead of mid-frame, dropping the initial wallpaper frame from up to
  19 ms to under 4 ms and cutting fullscreen `foot` scrolling overhead roughly in half at 1440p.
  Tracked under `uploads` in `pila::frames` and verified by `pila-check`.
- **For packagers (`zbus` 6):** Upgraded `zbus`, dropping unmaintained `zvariant`/`zbus_names`
  versions flagged by `cargo audit` (`RUSTSEC-2026-0370`–`0372`) and removing 14 build crates. No
  new system libraries.

## 0.8.1 (2026-11-20)

- **Overview:** Added the `overview` action (`Mod+W`, top-left hot corner via
  `[overview] hot-corner`, or four-finger swipe up; `overview open` / `overview close` for explicit
  control). Spreads workspace windows (including minimized ones) live across their monitors without
  overlap over a dimmed wallpaper while keeping bars visible, with a live top workspace strip for
  switching workspaces or dragging windows between them. Animated via `[animations] overview`
  (250 ms).
- **Fixed:** Exiting a fullscreen tearing game on bare metal caused frame stats (`scripts/check`
  and `pila::frames`) to falsely count the torn vblanks as missed refreshes.

## 0.8.0 (2026-11-20)

- **GTK-style rounded top corners by default:** Server-side decorated windows now default to 8 px
  rounded top corners and square bottom corners (`corner-radius = 8`, `rounded-corners = "top"`).
  Use `rounded-corners = "all"` for all four corners or `corner-radius = 0` for square windows
  (existing configs generated by earlier versions explicitly set `corner-radius = 0`; delete that
  line to adopt the new default). Blur behind all-rounded apps (like libadwaita) rounds all four
  corners automatically.
- **Built-in wallpaper for `swaybg`:** The default `autostart` now runs `swaybg` with a minimalist
  wallpaper generated from `[colors]` (regenerated on color changes, scaled with `-m fit`). Replace
  with `swaybg -i FILE -m fill` for your own image, or add `"swaybg"` to existing custom
  `autostart` lists. Included in `pila-desktop`.
- **Welcome overlay and shortcuts cheatsheet:** First-run setups now show a brief welcome overlay
  listing essential shortcuts as keycaps reflecting your active bindings (dismissed by any key or
  click, while still executing pressed shortcuts). Press `Mod+?` (`Mod+Shift+slash`, action
  `show-shortcuts`) anytime for the full categorized cheatsheet.
- **`pila-desktop` metapackage:** Added `pila-desktop` (APT, DNF, AUR, Nix) bundling Pila with all
  default desktop tools, while `pila` itself now recommends only core session packages (Xwayland,
  portals, `xdg-utils`). On Debian/Fedora, install `pila-desktop` to keep those tools on upgrade.
  Missing programs from the default `autostart` are now skipped quietly instead of notifying.
- **Default idle locking and monitor power-off:** Default `autostart` now runs `swayidle` to lock
  with `swaylock` after 5 minutes idle and before sleep, and power off monitors after 10 minutes
  (waking on any input; inhibited by visible video playback). Included in `pila-desktop`.
- **Replaced bundled tools with standard Wayland tools:** Removed `pila-launcher` and `pila-bar`;
  defaults are now `fuzzel` and `waybar`. `scripts/install` and `scripts/uninstall` clean up old
  binaries, and configs still referencing them receive a missing-program notification.
- **Matching default tool themes (`tool-configs`):** Unmodified default tools (`waybar`, `mako`,
  `fuzzel`, `swaylock`, `swaybg`) automatically load Pila-generated configs from
  `$XDG_RUNTIME_DIR/pila-tools` matching `[colors]`, the title bar font, and 8 px popup corners
  whenever you have no config of your own, leaving `~/.config` untouched. `waybar` displays app
  icons and Font Awesome symbols when available (`pila-desktop` includes it), and `fuzzel` scales
  consistently across mixed-DPI monitors. Disable with `tool-configs = false`. `mako` joins the
  default `autostart`.
- **System sans-serif font:** Title bars and the window switcher now use fontconfig's `sans-serif`
  (`fc-match sans-serif`) instead of hardcoding Open Sans.
- **Fewer external dependencies:** Pila now sends notifications directly over D-Bus (dropping
  `notify-send`), `pila-report` identifies GPUs from `/sys` and `pci.ids` (dropping `lspci`), and
  TTY sessions export environment variables directly over D-Bus (dropping
  `dbus-update-activation-environment`).
- **Missing-program notifications:** When a bound key, terminal, launcher, or custom `autostart`
  command fails because a binary isn't installed, Pila now shows a one-time notification naming
  the missing program.
- **Default volume, brightness, and media keys:** Bound by default to `wpctl`, `brightnessctl`, and
  `playerctl` (with key repeat enabled for volume and brightness), included in `pila-desktop`.
- **Visual window switcher:** Holding `Mod+Tab` or `Alt+Tab` briefly now opens a centered window
  switcher with live previews (including videos, minimized windows, and other-monitor windows),
  titles, and click-to-select, while quick taps still switch immediately without flashing the UI.
  Rendered directly by Pila with matching rounded corners and no external tools or screen capture.
- **Window switcher over IPC:** Added `pila msg switch` and the `switch` subscription event
  (`pila msg subscribe switch`), exposing the active switcher window list (most recently used
  first), current selection, and `null` when idle for external switchers.
- **`pila msg colors`:** Lists active `[colors]` values, and `pila msg subscribe colors` streams
  changes on config reload so external bars and launchers can match Pila's theme.
- **Fixed:** Nested Pila previously stayed alive after its host compositor exited or crashed,
  printing `Io error: Broken pipe` in a loop. It now exits cleanly with `"lost the host compositor"`.
- **Signed APT and DNF repositories:** `.deb` and `.rpm` packages are now published in signed
  repositories on GitHub Pages for automatic upgrades on Debian, Ubuntu, and Fedora. `.rpm` builds
  now target the oldest supported Fedora release (44, glibc 2.43) so a single package covers all
  supported Fedora versions.

## 0.7.1 (2026-11-18)

- **Step-by-step half and quarter snapping:** `Mod` + arrow keys now use the new
  `snap <left|right|up|down>` action: `Mod+Left` snaps to the left half, `Mod+Up`/`Mod+Down` narrow
  a half into its top or bottom quarter, `Mod+Right` shifts a quarter across, opposite vertical
  arrows expand back to a half, pressing toward an already-snapped edge restores, and `Mod+Up` from
  a top quarter maximizes. On floating windows, arrows keep their previous half/maximize/restore
  behavior. Existing generated configs keep their old bindings (see the manual to restore the old
  mapping).
- **Systemd user session integration:** On systemd systems, `pila-session` now runs Pila as
  `pila.service` bound to `graphical-session.target`, starting enabled graphical user services and
  XDG autostart entries (`~/.config/autostart`) once Pila is ready, stopping them on exit, and
  cleaning up exported env vars afterward. Second concurrent sessions are refused. Set
  `PILA_NO_SYSTEMD=1` to bypass systemd; non-systemd systems are unchanged. Units install to
  `/usr/lib/systemd/user` (`SYSTEMDUSERUNITDIR` in `scripts/install`).
- **`[environment]` section:** Configure environment variables for everything Pila launches
  (`NAME = "value"` to set, `NAME = false` to unset; applied on save to newly launched apps and
  exported to D-Bus and `systemd --user` on TTYs). Pila-managed variables (`WAYLAND_DISPLAY`,
  `DISPLAY`, etc.) cannot be overridden and trigger a warning. Ships Wayland-first defaults for Qt
  (`QT_QPA_PLATFORM = "wayland;xcb"`), Electron (`ELECTRON_OZONE_PLATFORM_HINT = "auto"`), older
  Firefox (`MOZ_ENABLE_WAYLAND = "1"`), and Java X11 (`_JAVA_AWT_WM_NONREPARENTING = "1"`).

## 0.7.0 (2026-11-18)

- **`pila-launcher`:** Added a built-in app launcher (written in `iced`, software-rendered) listing
  installed `.desktop` apps with icons and live search, staying warm in the background after first
  launch, supporting `fcitx5`, and opening terminal apps in `kitty` (or `--terminal`). Set as the
  default `launcher` (`Mod+D` and tapping `Mod`).
- **`pila-bar`:** Added a built-in top/bottom bar (`iced`, layer-shell + `ext-workspace`) showing
  workspaces (click/scroll to switch) and a localized clock (`--bottom`, `--clock FORMAT`). Set as
  the default `autostart`.
- **Larger title bar text:** Increased title bar font size from 13 to 14 logical pixels to match
  `pila-launcher` and `pila-bar`.
- **No auto-opened terminal at login:** Default startup now launches `pila-bar` instead of a
  terminal (use `Mod+Return` or add a terminal to `autostart`). Set `launcher = ""` and
  `autostart = []` to disable both.
- **Defaults moved to `config.example.toml`:** All defaults now live as active lines in
  `config.example.toml` (embedded in Pila) rather than hardcoded in Rust. Omitted keys fall back to
  the embedded example, while first-run configs copy the example so existing choices stay stable
  across upgrades.
- **`default-bindings = false`:** Disables all built-in bindings and gestures so only config-defined
  ones apply (for custom setups or `greetd` greeter sessions; VT switching remains active).
  Requested in discussion #6.
- **Cursor theme and size in config:** Added `theme` and `size` under `[cursor]` (taking precedence
  over `XCURSOR_THEME`/`XCURSOR_SIZE`), live-reloaded and exported to launched apps. Requested in
  discussion #7.
- **X11 launchers (`dmenu`) receive keyboard focus:** Non-menu override-redirect X11 windows that
  take input now receive keyboard focus even over Wayland windows and restore focus on close, while
  X11 menus and tooltips keep their non-focusing behavior. Reported in issue #5.
- **Removed shell-specific guides and helpers:** Removed `scripts/shells`, shell-specific manual
  guides, and the old screenshot/demo scripts in favor of a generic full-desktop-shell guide.
  `scripts/check` now uses `waybar` for its layer-rule check.

## 0.6.1 (2026-11-17)

- **Lower display latency on TTYs (`render-late`):** In steady scenes, Pila now delays drawing each
  frame until just before the upcoming vblank (based on recent CPU/GPU frame times, floored at half
  a refresh period), letting late client commits and pointer motion hit the next refresh. Pauses
  during animations, brief post-open/resize settling, tearing, and VRR, and backs off for 2 s if a
  frame misses. Cut redraw-to-vblank latency on the AMD test laptop from 25.8 to 21.3 ms (internal)
  and 28.5 to 21.7 ms (external) with zero dropped refreshes. Disable with `render-late = false`.
- **GPU frame timing and latency stats:** `RUST_LOG=pila::frames=debug` now measures per-frame GPU
  time via native fences without blocking (`gpu_avg_ms`, `gpu_max_ms`, trace-level per-frame logs),
  plus TTY display latency and late-render margins (`pila-check` reports them; pass
  `PILA_CHECK_RENDER_LATE=false` to compare). Also fixed double-counting frames in `pila-check` when
  GPU lines are present and false missed-refresh counts under late-rendering nested hosts.
- **Smithay updated** (1 commit to `33323a9`, fork rebased; 0.6.0's pin preserved as tag
  `rev-12a26c10`): NUL-terminates keymaps for pre-v7 `wl_keyboard` clients such as Xwayland.
- **Window coordinates in IPC events:** `pila msg subscribe` `windows` events now include `x`, `y`,
  `width`, and `height` matching `pila msg windows`. Dragged/resized windows emit a single update on
  release rather than per frame.
- **`pila msg minimize <id>`:** Minimizes a window by ID (`pila msg focus <id>` restores it),
  refused while locked.
- **Per-output and unfocused window rules:** Added `open-on-output` (matching connector or
  `"Make Model"`, falling back to the pointer's monitor) and `open-focused = false`. Nested Pila now
  sets app ID `pila` so rules can route dev instances out of the way.
- **Cached blur backdrops for hidden windows:** Minimized and other-workspace blurred windows now
  keep their backdrop textures until closed instead of reallocating on return (fixing a dropped
  frame on battery).
- **Reduced blur texture churn during resizes:** Blur backdrops now allocate with growth headroom
  and shrink only below half capacity, cutting allocations during resizing animations (e.g., 6 down
  to 3 when opening a shell control center).

## 0.6.0 (2026-11-16)

- **Screen tearing for games (`wp-tearing-control`):** Fullscreen games with vsync off (Vulkan
  immediate present mode) can now present via async page flips on TTYs when supported by the driver.
  Disable with `tearing = false`. Counted separately as `torn` in frame stats and exercised with
  `vkcube` in `pila-check`.
- **On-demand Xwayland with optional idle shutdown:** Pila reserves the X display at startup (so
  `DISPLAY` is set immediately without blocking startup apps) and launches Xwayland only when the
  first X11 client connects. Optional `[xwayland] idle-timeout = <seconds>` shuts Xwayland down when
  no X11 clients remain. Xwayland also now inherits Pila's full environment (such as `MESA_*` and
  `__GLX_VENDOR_LIBRARY_NAME`).
- **Disable X11 completely:** `[xwayland] enabled = false` skips reserving an X display and leaves
  `DISPLAY` unset (live-reloaded; active X11 apps keep running until closed).
- **X11 keyboard grabs (`xwayland-keyboard-grab`):** X11 VMs and remote desktops that grab the
  keyboard now receive Pila's shortcuts while focused (matching Wayland's
  `keyboard-shortcuts-inhibit`; `quit` and clicking another window still escape).
- **Per-surface opacity (`wp-alpha-modifier`):** Supports compositor-applied surface alpha for video
  players and overlays across rendering, capture, and blur.
- **Pointer warping (`wp-pointer-warp`):** Allows the focused client under the pointer (such as SDL
  3 games) to warp the pointer within its own surface (blocked while locked).
- **Popup blur:** Menus and input-method candidate windows requesting `ext-background-effect` now
  receive blur over both windows and panels (`blur = false` rules still block them).
- **Top/bottom half snapping:** Added `snap-top` and `snap-bottom` actions (unbound by default;
  repeating the same side restores).
- **Desktop tool compatibility guide:** Added tested, partially supported, and unsupported bar/shell
  details plus a `waybar` config to the manual (*Building your desktop*).
- **Paced pointer resizing:** Resize drags now keep at most one unacknowledged configure in flight
  per window so slower apps (browsers, Electron) receive the latest size without building a backlog.
- **Fixed:** Destroying an `xdg-decoration` object now permanently keeps client-side decorations
  even if the window is unmapped and remapped later.
- **Fixed (IME):** Candidate popups opened from a GTK popover text field can now be clicked without
  dismissing the popover (regression since 0.5.8).
- **For packagers:** Xwayland is now an optional dependency (`optdepends` in `pila-git`, Recommends
  in `.deb`/`.rpm`, `withXwayland ? true` in Nix). Pila's Smithay fork (`github.com/igalmarino/smithay`,
  branch `pila`, based on 2026-11-14 `main`) now includes X display reservation (PR #2269) and async
  page flips (PR #1948); earlier pins remain tagged (`rev-b8f524b3`, `rev-64a43022`).

## 0.5.9 (2026-11-15)

- **Fixed:** X11 windows setting `_NET_WM_WINDOW_OPACITY` (such as terminals or `picom-trans`) no
  longer lose transparency when `corner-radius` is enabled (regression since 0.2.0).
- **Modal X11 dialogs:** `_NET_WM_STATE_MODAL` dialogs now redirect focus away from their parent
  window, matching Wayland's `xdg-dialog`.
- **Fixed:** Automatic monitor placement next to a fractionally scaled display no longer overlapped
  by 1 logical pixel (e.g., 1280 px at 1.5x spans 854 px, not 853).
- **Fixed:** The headless backend now chooses the preferred output mode (matching bare metal)
  instead of always picking the highest refresh rate.

## 0.5.8 (2026-11-15)

- **Input methods (IME):** Added `input-method-v2` and `text-input-v3` support for `fcitx5` and
  other CJK input methods across GTK, Qt 6.7+, `foot`, `kitty`, Chromium/Electron (with
  `--enable-wayland-ime`), and launchers. Candidate popups position below/above the text cursor,
  Pila's keybindings take priority, menus work while IME holds the keyboard, and input methods are
  disabled on the lock screen. Requested in discussion #2.
- **For packagers:** Switched temporarily to Pila's Smithay fork (`github.com/igalmarino/smithay`,
  branch `pila`) carrying a fix so zero-width GTK text-cursor rectangles aren't dropped.

## 0.5.7 (2026-11-14)

- **Fixed (GTK 4):** Opening a dropdown or menu a second time no longer froze GTK 4 apps. GTK
  destroys a hidden popover's popup and reuses the same surface for the next one, which Pila had
  misread as an unmap commit and never configured, leaving a stuck grab. Reported in HandBrake and
  a text editor (regression since 0.4.2).
- **Repeatable keybindings:** Bindings written in table form with `repeat = true` (e.g.,
  `"XF86AudioRaiseVolume" = { action = "spawn wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%+", repeat = true }`)
  now repeat while held using `[keyboard]`'s `repeat-delay` and `repeat-rate` (for keys only, not
  wheel notches or modifier taps). Plain string bindings still trigger once per press.
- **Startup Num Lock:** Added `numlock = true` under `[keyboard]`, applied at startup and restored
  after reloading a new keymap.
- **Mouse-wheel binding cooldown:** Added `[input] wheel-binding-cooldown` (default 150 ms; `0`
  disables) so a fast wheel flick switches one workspace instead of several, dropping intermediate
  notches rather than forwarding them to apps.
- **Duplicate `[[output]]` warning:** Defining two `[[output]]` blocks for the same monitor (where
  only the first applied) now prints a warning in `pila --check-config` and notifies on startup and
  reload.

## 0.5.6 (2026-11-14)

- **Fixed double rounded corners on GTK apps:** Global `corner-radius` now skips apps that draw
  their own client-side shadows and corners (per-app window rules still override this). Reported by
  a tester.
- **Fixed stuck keyboard focus after panel menus:** Closing a dock or panel menu by clicking empty
  desktop now ends its keyboard grab and returns focus to a window instead of leaving focus on a
  non-keyboard panel. Caught by the new input-invariant checks.
- **Fixed quick unmaximize-to-fullscreen restore size:** Going fullscreen before an app committed
  its unmaximized size now remembers the requested unmaximized size rather than the old maximized
  one.
- **Fixed snapped window drag offset:** Dragging a snapped window out of its half now stays
  properly aligned under the pointer (including GTK client-side title bar drags; regression since
  0.5.4).
- **Fixed no-op taskbar state requests:** Requesting unmaximize or exit-fullscreen via
  `wlr-foreign-toplevel` on a window not in that state no longer moves it to the default two-thirds
  centered rectangle.

## 0.5.5 (2026-11-14)

- **Fixed GTK 4 title bar drag jumps:** GTK 4 sends `unset_fullscreen` when starting a title bar
  drag even on non-fullscreen windows; no-op fill-state requests now leave window geometry
  unchanged (still sending a configure per protocol).
- **Auto-generated starter config:** On first launch without `~/.config/pila/config.toml` (or
  `$XDG_CONFIG_HOME/pila/config.toml`, unless `--config` is passed), Pila writes a starter config
  from `config.example.toml` without overwriting existing files or symlinks.
- **Fixed lost click after dock/panel menus:** Ended finished popup grabs immediately instead of
  consuming the next input event, and restored keyboard focus to windows after non-keyboard panel
  menus close.
- **Fixed per-monitor taskbars for hidden windows:** Minimized and other-workspace windows now
  keep reporting their target monitor to taskbars instead of disappearing from per-monitor lists.

## 0.5.4 (2026-11-14)

- **Mouse-wheel keybindings:** `Mod` + mouse wheel now switches workspaces (`Mod+Shift` + wheel
  moves the focused window). Any binding can use `WheelScrollUp`, `WheelScrollDown`,
  `WheelScrollLeft`, or `WheelScrollRight` (unbind with `"none"` to pass scrolls back to apps).
- **Drag threshold before restoring filled windows:** Clicking the title bar (or `Mod` + clicking)
  on a maximized, fullscreen, or snapped window no longer immediately restores it until the pointer
  moves a few pixels.

## 0.5.3 (2026-11-13)

- **Eliminated AMD direct-scanout stalls:** Switched Pila's DRM swapchain from `ARGB8888` to opaque
  `XRGB8888` to match primary-plane client buffers, eliminating `amdgpu`'s 11 to 14 ms global plane
  reset stall when entering or leaving direct scanout on dual-monitor setups.
- **Improved `pila-check` portability:** Fixed automatic exit when Pila runs as Nix's
  `.pila-wrapped` and added a fallback when Python lacks `os.memfd_create` (both found during an
  NVIDIA GTX 1060 NixOS test run where everything else passed).

## 0.5.2 (2026-11-12)

- **Installed `pila-check`:** Distro packages, Nix, and `scripts/install` now install
  `scripts/check` as `pila-check` (helpers in `share/pila/check`, logs in `~/.local/state/pila`) so
  testers can benchmark hardware without cloning the repo.
- **Project logo and session icon:** Added the stacked-window Pila logo (`docs/logo/`) to the
  README, manual, and `hicolor` icon theme (`Icon=pila` in `pila.desktop`).
- **Reduced CPU usage during mouse motion, resizes, and focus switches:** Batched event-loop
  housekeeping per iteration (avoiding 1000 Hz mouse overhead), cached title textures across resizes
  and focus toggles, skipped redundant redraws for client-handled gestures and unchanged cursors,
  and limited blurred/animated rendering to intersecting outputs. Added `loop` stats to
  `pila::frames`.
- **Warm-up at startup:** Pre-compiled shaders and warmed up window draw paths on renderer creation
  so the first opened window matches subsequent frame times (1.4 ms vs. 2.6 ms on AMD).
  `pila::frames` now logs `others_pending` on direct-scanout transitions.
- **Clearer binding error messages:** Unknown actions in `[bindings]` and `[gestures]` now print
  the key combo as written in the config file.
- **Added `docs/HOW-PILA-IS-MADE.md`:** Documented Pila's AI-assisted workflow, decision ownership,
  verification practices, and past bugs (linked from README).
- **Added *Looks* section to the manual:** Dedicated guide for colors, corners, shadows,
  animations, blur, and opacity.

## 0.5.1 (2026-11-11)

- **Shake-to-find cursor:** Rapidly shaking the mouse or touchpad temporarily magnifies the cursor
  up to 3x using sharp larger cursor-theme images (also works on the lock screen; configurable via
  `[cursor] shake-to-find` and `shake-magnification`).
- **Pre-allocated workspace slide textures:** Pooled two output-sized textures per monitor between
  switches (when workspace animations are enabled) so the first frame of a slide never drops a
  refresh.
- **Direct scanout:** Fullscreen games and videos covering a primary-GPU monitor on a TTY now scan
  out directly without compositing (`direct-scanout = false` disables).
- **Fixed cross-monitor redraws from maximized/fullscreen windows:** Removed unused shadow margins
  from maximized and fullscreen damage rects so they stop waking adjacent monitors.
- **Experimental multi-GPU support (`other-gpus = true`):** Renders secondary-GPU outputs on the
  primary GPU and copies frames across, including GPU hotplug. Disabled by default until tested on
  real dual-GPU hardware (`pila-report` lists GPUs and secondary outputs).
- **Fixed delayed X11 window display:** Redrew immediately when Xwayland associates a `wl_surface`
  after mapping so new X11 windows don't appear blank until the next unrelated redraw.
- **Smithay updated** (10 commits to `3a08ff9`): Fixed ICCCM `UnmapNotify` withdrawal, X11
  reparenting unmap loops, and debug crashes on negative client damage sizes.

## 0.5.0 (2026-11-10)

- **Tap `Mod` alone for the launcher:** Pressing and releasing `Mod` (Super on a TTY) without any
  other key, click, scroll, or gesture opens the launcher. Disable with `"Mod" = "none"` or bind
  any standalone modifier (`"Super"`, `"Alt"`, `"Ctrl"`).
- **Default `Alt+Tab`:** Bound `Alt+Tab` and `Alt+Shift+Tab` to window switching regardless of
  `mod` (unbind with `"none"` to pass them to apps).
- **MRU fallback focus:** Closing a window, dismissing a launcher, or unlocking now focuses the
  most recently used window instead of the topmost window (preventing always-on-top windows from
  taking focus).
- **Raised open-file descriptor limit:** Pila now raises its own soft `RLIMIT_NOFILE` to the hard
  limit at startup for busy sessions while restoring the original limit for spawned child programs.
- **Fixed screencopy bounds crash:** `wlr-screencopy` regions with negative sizes or coordinates
  beyond 32,768 px now fail cleanly instead of panicking in debug builds.
- **Session lock hardening:** Enforced lock-screen isolation directly at keyboard and pointer focus
  types (catching a lingering pointer motion on lock), ignored pre-lock activation tokens while
  locked, and cancelled in-progress touchpad swipes on lock.
- **Fixed X11 popup-grab crash:** Prevented crashes when a popup grab targeted an X11 window whose
  Wayland surface wasn't associated yet.
- **IPC output power fixes:** Emitted `outputs` subscription events even when all monitors are off
  (no frames drawing), and marked powered-off monitors `[off]` in plain-text `pila msg outputs`.
- **Per-output redraws and idle throttling:** Moving the pointer or updating an app on one monitor
  no longer redraws other monitors or rebuilds their window lists, cutting multi-monitor CPU usage
  significantly. Added bare-metal idle-redraw throttling and `late` refresh tracking in
  `pila::frames`.
- **Per-scale title bar texture cache:** Mixed-DPI multi-monitor setups no longer re-rasterize
  title bars on every frame.
- **Immediate title redraw on font load:** Windows opened before fonts finished loading now show
  their titles immediately once loaded.
- **Cleaner gamma warnings:** Suppressed expected startup modeset gamma-duration warnings so
  warnings only fire for slow runtime client gamma updates.
- **Automatic crash backtraces:** Crashes now log `"pila crashed"` with a full backtrace without
  requiring `RUST_BACKTRACE` (AUR package is no longer stripped so function names appear).
- **Clearer MSRV check in AUR `PKGBUILD`:** Explicitly reports when Rust is older than 1.89.
- **Tester improvements:** `scripts/check` now enforces its own workspace count and stops cleanly
  on failed steps; `pila --version` accurately reports `-dirty`; `pila::frames` and `scripts/check`
  report `idle` redraw counts.

## 0.4.2 (2026-11-09)

- **Client geometry bounds (`MAX_EXTENT`):** Surface sizes, buffers, viewports, subsurfaces, window
  geometry, layer surfaces, and popups exceeding 32,768 px now disconnect the offending client with
  a protocol error instead of overflowing layout or rendering math.
- **Bounded monitor positions (±1,000,000):** `wlr-output-management` and `[[output]]` reject
  out-of-range monitor coordinates, and setting a head property twice now raises `already_set` per
  protocol.
- **IPC event subscriptions:** Added `pila msg subscribe` (`windows`, `workspaces`, `outputs`) so
  bars and scripts receive live updates without polling (`docs/IPC.md`).
- **Keyboard layout IPC and action:** Added `pila msg keyboard`, `pila msg subscribe keyboard`, and
  the `switch-layout <n|next|prev>` action.
- **Exported `PILA_SOCKET` to D-Bus/systemd:** Login sessions now export `PILA_SOCKET` alongside
  `WAYLAND_DISPLAY` for user-service shells.
- **Monitor power actions:** Added `power-off-monitors` (wakes on any input, consuming the waking
  key/click) and `power-on-monitors`, allowed via `pila msg` while locked, plus `power` in
  `pila msg outputs`.
- **Manual updates:** Documented shell idle/logout integration via `pila msg` and a custom Waybar
  keyboard layout module.

## 0.4.1 (2026-11-08)

- **Live hidden window shares:** Covered, minimized, and other-workspace captured windows now
  receive frame callbacks at the capture client's pace instead of throttling to 1 fps or freezing.
- **Non-blocking night light (`GAMMA_LUT`):** Gamma changes now submit as non-blocking atomic
  commits (~2 ms on AMD) instead of blocking the event loop for a full 16.7 ms refresh (legacy
  drivers fall back to the ioctl). Changes requested while on another VT now apply on return.
- **Resilient startup without Xwayland:** Xwayland crashing at startup no longer hangs session
  startup.
- **Per-output DRM error recovery, mode fallback, and DisplayPort retraining:** Failing outputs
  back off independently; modes exceeding link bandwidth fall back to lower refresh rates or
  resolutions; bad DisplayPort `link-status` outputs retrain automatically.
- **Screen capture optimizations and fixes:** Reused the DRM compositor's rendered frame on bare
  metal (unrotated monitors) and pooled offscreen textures; added presentation timestamps for OBS
  A/V sync; fixed stalled failed copies, off-screen window scale changes, invalid dmabuf error
  codes, and writing into destroyed client frames.
- **Adaptive sync fixes:** Advertised variable refresh rate in presentation feedback and restored
  VRR after monitor power cycling (`wlopm`/idle).
- **Documented secondary-GPU limitation:** Noted dual-GPU laptop outputs in the README and marked
  them in `pila-report`.
- **Fixed `pila-report` redaction:** Matched usernames on word boundaries so usernames like `dev`
  don't redact `/dev/dri/card1`.
- **Naming convention:** Standardized on "Pila" in prose (keeping `pila` for commands, packages,
  and paths).
- **CI and testing:** Added capture streaming, `--vrr`, gamma/capture frame budgets, and unknown
  flag rejection to `scripts/check`, plus a `vkms.yml` workflow testing DRM hotplug in CI.

## 0.4.0 (2026-11-08)

- **Moved to Smithay's `main` branch:** Switched from Smithay 0.7.0 (June 2025) to a pinned commit
  on Smithay `main` so upstream fixes land immediately.
- **Fixed Quickshell disconnects:** Destroying a layer/lock surface role before a null-buffer
  commit no longer triggers a protocol error.
- **Virtual keyboards (`wtype`, OSKs):** Virtual keyboard input now triggers bindings, counts as
  idle activity, and swaps in custom keymaps cleanly, restoring your physical keymap afterward.
- **Window menu:** Right-clicking any title bar (server-side or client-side) opens a window menu
  (minimize, maximize, always on top, all workspaces, close).
- **Urgency indicator:** Urgent windows (`xdg-activation` without serial, X11 `WM_HINTS`) show an
  amber title bar (`[colors] bar-urgent`) and flag their workspace until focused.
- **Dynamic title rules:** Window rules matching `title` now re-evaluate as window titles change.
- **Focus and activation fixes:** Clicking notifications/panels can activate apps; on-demand layer
  surfaces receive keyboard focus on map; stripped foreign compositor env vars (`SWAYSOCK`,
  `HYPRLAND_INSTANCE_SIGNATURE`, etc.) from child processes; logged protocol-error disconnects with
  PID and error.
- **Desktop shell verification:** Tested two Quickshell desktop shells feature by feature on
  headless Pila.
- **Drag-and-drop icons:** Rendered client drag icons following the pointer.
- **Surface lifecycle and X11 fixes:** Remapped layer surfaces and windows now show properly with
  decorations preserved; X11 apps can start minimized (`WM_HINTS`); X11 windows with
  `_GTK_FRAME_EXTENTS` measure geometry excluding client-side shadows.

## 0.3.1 (2026-11-07)

- **Clearer config error notifications:** Displayed `line N, column M: <reason>` instead of
  truncated parser headers, and noted `[bindings]` when bindings are placed outside it.
- **Improved `config.example.toml`:** Kept table headers active above commented examples so
  uncommenting lines lands in the right table; documented keyboard `model`, `[input.mouse]`,
  `scale` range, and `Mod` + drag.
- **Packaging fixes:** Stopped running EGL tests inside `pila-git`'s `PKGBUILD`; added `bash`
  dependency; recommended `wl-clipboard`; downgraded `swaylock` and `pciutils` to Suggests in
  `.deb`/`.rpm` (optional in AUR).
- **`pila-report` fixes:** Reported `wl-copy` availability and restricted username redaction to
  whole words.

Since 0.3.0, a tester confirmed Pila running from LightDM inside an Arch VM.

## 0.3.0 (2026-11-06)

- **Removed `disable-internal-display`:** Configs containing it are now invalid; use
  `enabled = false` inside the internal panel's `[[output]]` block instead (automatically
  re-enables if no other monitor remains).
- **Window shadows:** Enabled drop shadows by default (`[shadow]`, per-app `shadow` rule; skipped
  on maximized, fullscreen, and CSD-shadow windows).
- **Custom `[colors]`:** Live-reloaded colors for title bars, buttons, background, and snap
  previews.
- **Window and monitor management:** Added always-on-top (`Mod+T`), sticky all-workspaces
  (`Mod+P`), quarter-corner drag snapping and `snap-top-left`..`snap-bottom-right` actions, show
  desktop (`Mod+H`), and cross-monitor focus/move (`Mod+O`, `Mod+Shift+O`).
- **`pila msg` IPC:** Added CLI and Unix socket IPC (`docs/IPC.md`) for querying windows, outputs,
  and workspaces (text/JSON) and running actions (refused while locked).
- **Fixed:** `scripts/check` no longer counts resting outputs as missing refreshes while another
  monitor animates.

## 0.2.3 (2026-11-06)

- **Window background blur:** Added `ext-background-effect` and `[[window-rule]]` `blur` support
  behind translucent windows, following rounded corners, animations, and workspace slides.
- **Link opening (`xdg-utils`):** Added `xdg-utils` as a recommended package and reported
  `xdg-open` status in `pila-report`.
- **Notifications and logging:** Notified on invalid configs at startup too, increased error
  notification timeout from 3 s to 10 s, recommended `libnotify`, flushed session logs immediately
  for `tail -f`, and reliably reported the active GPU in `pila-report`.
- **Docs and tests:** Clarified that rule `opacity` only lowers alpha, and hardened timing-sensitive
  tests on slower machines.

## 0.2.2 (2026-11-06)

- **`.deb` and `.rpm` packages:** Attached Debian 13+/Ubuntu 24.04+ and Fedora packages to every
  release (verified headless on clean installs).
- **Nix flake:** Added `flake.nix` (`nix run github:igalmarino/pila`, NixOS session support, and
  `nix develop`), verified on NixOS via `nix run`.
- **`pila-report`:** Added diagnostic report generator redacting home dir, username, and hostname.
- **Fixes:** Reported missing `libEGL.so.1` cleanly instead of crashing, and fixed an intermittent
  test flake under load.

## 0.2.1 (2026-11-05)

- **New protocols:** `xdg-session-management` (restore window geometry/state across restarts),
  `xdg-dialog` (modal dialogs), `xdg-toplevel-tag`, `wp-fifo`, `wp-commit-timing`,
  `linux-drm-syncobj`, and implicit dmabuf render synchronization.
- **Windows and monitors:** Transient family stacking and workspace tracking; EDID make/model/serial
  matching in `[[output]]`; restoring monitors hotplugged while on another VT.
- **Security and reliability:** Filtered `ext-workspace`, `keyboard-shortcuts-inhibit`, and
  `ext-idle-notify` from sandboxes; bounded session storage; private log directory; Xwayland
  auto-restart (capped at 3/min) with clean signal mask; graceful output config failure; safe
  hotplug global retirement; isolated `scripts/tty` session state.
- **Blur and polish:** Fixed fractional-scale blur artifacts, scale changes, region captures, and
  overlapping blur; freed memory on disabled outputs; loaded cursor themes on a thread; made GPU
  capture waits non-blocking; added `scripts/layer-namespaces`.
- **Fixes:** Scoped fullscreen panel hiding to its own output; fixed pointer hits on popups over
  title bars; fixed closing a window mid-`Mod+Tab`; kept focus off X11 menus.

## 0.2.0 (2026-11-05)

- **Animations:** Added configurable `[animations]` for window open/close, minimize, maximize,
  fullscreen, snap, layer popups, and horizontal workspace slides.
- **Window and layer rules:** Added `[[window-rule]]` (`app-id`, `title`, wildcards) and
  `[[layer-rule]]` (`namespace`) for animations, workspace, fill state, geometry, title bar,
  corner radius, opacity, and blur.
- **Frame pacing and diagnostics:** Eliminated bare-metal animation stutter and first-animation
  hitches; added `RUST_LOG=pila::frames=debug` stats; added `pila --check-config`; added optional
  `corner-radius`; filtered privileged protocols from Flatpak sandboxes via `wp-security-context`.
- **Workspaces:** Configurable shared workspaces (`workspaces`, default 4) with `Mod+1..9`,
  `Mod+Page_Up/Down`, four-finger swipes, and `ext-workspace`.
- **Built-in display toggle:** Added `disable-internal-display = true` (replaced in 0.3.0 by
  `[[output]] enabled = false`).
- **Testing infrastructure:** Added `--backend headless`, automated integration suite in CI,
  `tests/FEATURES.md`, and `scripts/check`.
- **Fixes:** Cleared blocked signals for child processes; notified on invalid XKB layouts; throttled
  hidden surfaces; fixed null-buffer unmap/remap, closed-window capture cleanup, initial
  maximized/fullscreen sizes, exclusive layers over fullscreen, minimized window active state,
  pointer constraints with menus/focus loss, symlinked config reloads, D-Bus/gamma hangs, fontless
  startup, missing X11 socket dir, refreshless modes, and a 50 MiB session log cap.

## 0.1.0 (2026-11-04)

Initial public release: a stacking Wayland compositor for early testing.

- **Windows:** Server-side title bars and resize borders alongside client-side decorations;
  `Mod` + drag move/resize; maximize, fullscreen, half-screen snapping, keyboard move/resize/center,
  minimize, and `Mod+Tab` recent-use switching.
- **Monitors:** Multi-monitor hotplug, per-monitor mode, position, rotation, adaptive sync,
  fractional scaling, `wlr-output-management`, and `wlr-output-power-management`.
- **X11:** Xwayland support with bidirectional clipboard and primary selection sharing.
- **Desktop protocols:** Layer shell, session lock, idle notify/inhibit, `ext-data-control`,
  `ext-image-copy-capture`, `wlr-screencopy`, `ext-foreign-toplevel-list`,
  `wlr-foreign-toplevel-management`, `wlr-gamma-control`, `ext-background-effect`,
  `xdg-system-bell`, `xdg-activation`, `xdg-foreign`, pointer constraints/relative/gestures,
  `keyboard-shortcuts-inhibit`, virtual keyboard, viewporter, fractional scale, and presentation
  time.
- **Input and config:** Keyboard layout/repeat, libinput touchpad/mouse settings, three-finger
  swipes, customizable `[bindings]`, live-reloaded TOML config, login session wrapper
  (`scripts/install`), and Arch AUR packaging (`packaging/aur/pila-git`).
