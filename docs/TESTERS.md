# Testers

Pila is developed on a single machine, so everything known about how it runs elsewhere comes from
the people below. They ran it on their own hardware and setups, sent logs and `pila-check` runs,
and asked for what was missing. Thank you.

| Tester | Hardware and setup | What their reports led to |
|---|---|---|
| [1Hung1](https://github.com/1Hung1) | Intel GPU; NixOS, and Debian with SDDM | The first run of Pila outside the development machine; the Nix flake and `libEGL` linked into the binary; `PILA_BIN` to run `pila-check` against any build; the first login session on Debian ([issue #1](https://github.com/igalmarino/pila/issues/1)) |
| [qinohe](https://github.com/qinohe) | Intel NUC 10 (Core i7-10710U), Arch Linux; an Arch VM with LightDM | `pila-git` built from the PKGBUILD; Pila started from a login script, with no display manager; Alt+Tab among the default bindings; focus for dmenu-style launchers ([#5](https://github.com/igalmarino/pila/issues/5)); snapping to the top and bottom halves ([#4](https://github.com/igalmarino/pila/discussions/4)) |
| Tavo (Telegram) | NVIDIA GTX 1060, NixOS | The first NVIDIA report; `pila-check` fixes for Nix's wrapped binary and Python builds lacking `os.memfd_create` (0.5.3) |
| cristoalv (Telegram) | AMD Radeon RX 6800 XT | The manual's list of desktop tools that work on Pila, and its waybar setup (`ext/workspaces`) |
| [ffs-akl](https://github.com/ffs-akl) | Arch Linux (AUR), 1080p at 150% scale; a greetd login screen (hyprlogin) run on Pila | Input methods ([#2](https://github.com/igalmarino/pila/discussions/2)); optional Xwayland ([#3](https://github.com/igalmarino/pila/discussions/3)); `default-bindings = false` and the `[environment]` section ([#6](https://github.com/igalmarino/pila/discussions/6)); cursor theme and size ([#7](https://github.com/igalmarino/pila/discussions/7)); blur on popups ([#8](https://github.com/igalmarino/pila/discussions/8)); rounded window corners ([#11](https://github.com/igalmarino/pila/discussions/11)); the built-in ScreenCast portal, tested with Kooha ([#12](https://github.com/igalmarino/pila/discussions/12), [#14](https://github.com/igalmarino/pila/discussions/14), [#15](https://github.com/igalmarino/pila/discussions/15), [#17](https://github.com/igalmarino/pila/discussions/17)); building with LTO ([#13](https://github.com/igalmarino/pila/discussions/13)); hot-corner settings ([#16](https://github.com/igalmarino/pila/discussions/16)); translations of Pila's own text, and the review of the Simplified Chinese one ([#19](https://github.com/igalmarino/pila/discussions/19)); fewer `pila msg` commands ([#20](https://github.com/igalmarino/pila/discussions/20)); a capture prompt that outlives the request its program gave up on ([#21](https://github.com/igalmarino/pila/discussions/21)); the overview's rounded outline, usable-area thumbnails and close button ([#22](https://github.com/igalmarino/pila/discussions/22)); the hot corner's ripple ([#23](https://github.com/igalmarino/pila/discussions/23)); rules for windows without an app id ([#28](https://github.com/igalmarino/pila/discussions/28)); `-c` run next to the config's `autostart` ([#31](https://github.com/igalmarino/pila/discussions/31)); `pila msg layers` ([#33](https://github.com/igalmarino/pila/discussions/33)); `opacity` in layer rules ([#34](https://github.com/igalmarino/pila/discussions/34)); larger areas to snap to quarters, and snapping at the bottom edge ([#42](https://github.com/igalmarino/pila/discussions/42)); app icons in title bars ([#95](https://github.com/igalmarino/pila/discussions/95)); popovers opened from a menu, such as Nautilus's Rename ([#98](https://github.com/igalmarino/pila/issues/98)) |
| [hjtgh](https://github.com/hjtgh) | Laptop with AMD Radeon Vega (integrated), Fedora 45 | Title-bar buttons that act on release, and only over the button pressed ([#18](https://github.com/igalmarino/pila/issues/18)) |
| [Arclover524](https://github.com/Arclover524) | Not stated | Title-bar buttons placed at either end of the bar (`button-layout`, [#29](https://github.com/igalmarino/pila/discussions/29)) |

## Joining

Hardware Pila hasn't met yet is the most useful: newer NVIDIA cards, dual-GPU laptops and outputs
on a second GPU, systems without systemd, high refresh rates, 4K displays, and mixed monitor
scaling. Run `pila-check` from a spare TTY
and send a [test report](https://github.com/igalmarino/pila/issues/new?template=test_report.yml),
even when everything passes, or comment on [issue #1](https://github.com/igalmarino/pila/issues/1).
Tell us in the report if you'd like to be listed here.
