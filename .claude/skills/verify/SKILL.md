---
name: verify
description: How to see a change work in a running Pila without a screen - a headless Pila driven by real clients, pila msg and its control socket, and scripts/check --nested under it. Use when verifying a change at runtime (not by running the test suite).
---

# Verifying a change in a running Pila

The tests (`tests/CLAUDE.md`) are CI's evidence. To see a change work yourself, run the real
`pila` binary and drive it the way a user or a tool would.

## A headless Pila to drive

```sh
S=$(mktemp -d -t pila-verify.XXXXXX); mkdir -m 700 "$S/run"; printf 'autostart = []\n' >"$S/config.toml"
env -u WAYLAND_DISPLAY -u DISPLAY XDG_RUNTIME_DIR="$S/run" setsid timeout 900 \
  target/debug/pila --backend headless --headless-outputs A:1280x800,B:1280x800 \
  --config "$S/config.toml" -c "env > $S/env" >"$S/pila.log" 2>&1 &
```

- Clients: `XDG_RUNTIME_DIR=$S/run WAYLAND_DISPLAY=<from $S/env> GDK_BACKEND=wayland`, no
  `DISPLAY`. `pila msg` reads `PILA_SOCKET` (also in `$S/env`).
- Input and screenshots: the control socket, `$S/run/<WAYLAND_DISPLAY>.control`, one JSON
  line per request (`src/test_control.rs`): `{"cmd":"move","x":..,"y":..}`,
  `{"cmd":"button","button":"left","state":"press|release|click"}`,
  `{"cmd":"key","key":"Escape","state":"press|release|tap"}`, `{"cmd":"state"}` (focus, grabs),
  `{"cmd":"pixels","x":..,"y":..,"w":..,"h":..}` (`rgba`: a list of bytes, row by row; write
  a PNG and look at it). Each answer is one JSON line; read it whole (`state` is long).
- Stop it by its pid when done; it's yours.

## Clients worth having

A Debian/Ubuntu container may lack them (`apt-get install`): `fuzzel` (`--layer=overlay|top`,
namespace `launcher`), `swaybg`, `mako-notifier`, and `gtk-layer-shell-examples`'
`gtk-layer-demo` (`-l LAYER -k on-demand`, namespace `demo`): its "Popup menu" button opens a
grabbing popup with a nested one, for focus and popup-grab paths on layer surfaces.

## Startup and autostart

- The example's autostart programs that aren't installed are skipped silently, so "nothing
  ran" proves nothing: put stub scripts named `swaybg`, `waybar`, `mako`, `swayidle` first in
  `PATH`, each touching a marker file, and run a control without `-c` first.
- Check a config with `pila --check-config --config FILE` before using it: an invalid one
  falls back to the defaults (the log says `invalid config; using defaults`).
- A key the main file sets hides the same key in an included file (`--check-config` warns):
  to see an include's `autostart` run, leave the key out of the main file.
- Commands run in Pila's working directory: a stray argument in a test command (`touch x ]`)
  leaves files in the checkout.
- To watch an animation frame by frame: `[animations] slowness = 4` and `grim` in a loop from a
  script run with `-c`.

## scripts/check under the headless Pila

`scripts/check --nested [BASE.toml]` runs with `WAYLAND_DISPLAY` pointing at the headless
Pila (software EGL works). Its generated config is in its `mktemp -d` directory,
`/tmp/tmp.*/config.toml`, while it runs (copy it then; the directory goes at exit; keep
your own directories out of `/tmp/tmp.*`, as above); `pila-check.log` has Pila's log. Without a
terminal (kitty or foot) the window scenarios fail: expected here.
