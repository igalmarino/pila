<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/igalmarino/pila/main/docs/logo/pila-logo-dark.svg">
    <img src="https://raw.githubusercontent.com/igalmarino/pila/main/docs/logo/pila-logo.svg" alt="Pila" width="420">
  </picture>
</p>

# Pila

[![CI](https://github.com/igalmarino/pila/actions/workflows/ci.yml/badge.svg)](https://github.com/igalmarino/pila/actions/workflows/ci.yml)

A stacking (floating, not tiling) Wayland compositor written in Rust using [Smithay](https://github.com/Smithay/smithay).
Windows float, overlap, and have title bars, much like a traditional desktop.

**Who it's for:** People who like modular layer-shell tools (waybar, fuzzel, mako, swaylock, or a
full desktop shell such as Noctalia, which has a preset of its own) but prefer overlapping windows
over tiling. Pila handles windows, title bars, the window switcher, and the overview, while leaving
the bar, launcher, notifications, wallpaper, and lock screen to standard Wayland tools. Everything
is configured in a single TOML file that reloads on save.

![Pila in about a minute: snapping to halves and quarters, blur behind a translucent terminal, the overview with live window previews, pila msg events and scripting, a configuration applied on save and a broken one refused, the protocols a sandboxed app can't see, and bare-metal frame figures](https://raw.githubusercontent.com/igalmarino/pila/main/docs/demo.webp)

## Get started

**1. Install `pila-desktop`:** Pila, its settings app, and a terminal, bar, launcher, and the other
tools of a desktop. (`pila` installs only the compositor.)

**Debian 13 and Ubuntu 26.04** (x86_64; if `curl` is missing, `sudo apt install curl` first):

```bash
sudo curl --create-dirs -fsSLo /etc/apt/keyrings/pila.asc https://igalmarino.github.io/pila/pila.asc
printf 'Types: deb\nURIs: https://igalmarino.github.io/pila/deb\nSuites: stable\nComponents: main\nSigned-By: /etc/apt/keyrings/pila.asc\n' \
  | sudo tee /etc/apt/sources.list.d/pila.sources
sudo apt update && sudo apt install pila-desktop
```

**Fedora 45** (x86_64; `dnf` asks to import the signing key, whose fingerprint is in the
[install guide](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md#debian-ubuntu-and-fedora)):

```bash
sudo curl -fsSLo /etc/yum.repos.d/pila.repo https://igalmarino.github.io/pila/rpm/pila.repo
sudo dnf install pila-desktop
```

**Arch Linux**, from the AUR (`yay` or another helper;
[without one](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md#arch-linux-aur)):

```bash
yay -S pila-git pila-settings-git pila-desktop
```

**Nix**, with flakes enabled (on NixOS, the login session goes in the
[system configuration](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md#nix-and-nixos)):

```bash
nix profile install github:igalmarino/pila/v1.0.0-beta.1#pila-desktop
```

Any other distro: [from source](#from-source).

**2. Try it without risk.** Run `pila` in a terminal on your current desktop. It opens in a window
and leaves your desktop as it is. There, Mod is **Alt**:

| Keys | Action |
| - | - |
| `Mod+Return` | Terminal |
| `Mod+D` | Launcher |
| `Mod+Shift+/` | The other shortcuts |
| `Mod+Shift+E`, then Enter | Quit |

**3. Use it for real.** Log out and pick *Pila* at the login screen (on GDM, with the gear icon on
the password screen). Now Mod is **Super**. Your other desktops stay there to go back to. Pila does not
require systemd; logind, elogind, and seatd all work. More in
[Logging in](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md#logging-in).

**4. Leave, or remove it.** `Super+Shift+E`, then Enter, goes back to the login screen. If the
screen stops responding, press `Ctrl+Alt+F3`, log in, and run `pkill pila`
([Getting out](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md#getting-out)).
To remove Pila, see [Uninstalling](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md#uninstalling).

Next: the [user manual](https://github.com/igalmarino/pila/blob/main/docs/MANUAL.md). Your settings
are in `~/.config/pila/config.toml`, applied as you save it.

### From source

With the [build requirements](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md#building-from-source)
installed (Rust 1.89 or newer and a few libraries):

```bash
git clone https://github.com/igalmarino/pila.git
cd pila
cargo run --release    # builds Pila and opens it in a window
```

This runs the compositor alone; the tools it starts are
[your distro's packages](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md#packages-for-a-full-session).
To log in to it, install it with
[`scripts/install`](https://github.com/igalmarino/pila/blob/main/docs/INSTALL.md#installing-with-scriptsinstall).

## Compared to labwc

labwc is the other floating compositor built around these tools. It follows Openbox
closely, with XML configuration applied by `labwc --reconfigure`. Pila applies its TOML on save and
refuses a broken edit, keeping the running configuration. It adds an overview of every window with
live previews, built-in background blur, and `pila msg`, an IPC socket for querying state,
subscribing to events, and running actions from scripts. More in
[What sets Pila apart](https://github.com/igalmarino/pila/blob/main/docs/WHY-PILA.md#where-it-fits).

If you use labwc now, [Coming from labwc](https://github.com/igalmarino/pila/blob/main/docs/FROM-LABWC.md)
has where each setting, shortcut, and window rule goes, and what has no equivalent.

## Status

Pila is in **beta**, on the way to 1.0. It's usable day to day, though development happens on a single
machine: an AMD laptop with an external monitor running Arch Linux. Testers have also reported it
working on Intel GPUs, Debian, Fedora, NixOS, and one NVIDIA card (a GTX 1060). On a rented cloud NVIDIA
Tesla T4 (Turing), the test suite passes with both NVIDIA's driver and nouveau with Mesa's NVK.

Known gaps include touchscreens and drawing tablets. Multi-GPU output support (monitors wired to a
second GPU) is disabled by default and has only been tested with a virtual display (`vkms`) fed by
the cloud T4, not on a real dual-GPU machine yet. On a 4K monitor with an integrated GPU, a
fullscreen app that draws in shared memory (`foot`) can make it miss some refreshes. Config keys and
`pila msg` can still change before 1.0, each change noted in the
[changelog](https://github.com/igalmarino/pila/blob/main/CHANGELOG.md) with how to adapt. See the
[roadmap](https://github.com/igalmarino/pila/blob/main/docs/ROADMAP.md) for what's planned next.

## Help test Pila

The biggest unknown right now is hardware diversity. Most wanted:

- **NVIDIA** cards from Turing (GTX 16, RTX 20) on, driving a real monitor.
- **Laptops with two GPUs,** and monitors wired to the second one.
- **Systems without systemd** (Void, Alpine; elogind or seatd).
- **Monitors above 60 Hz,** or with different scales.

What has been tested so far, and the rest of the list, is in
[issue #1](https://github.com/igalmarino/pila/issues/1).

1. [Install it and try it in a window](#get-started) first.
2. On bare metal, switch to a spare TTY (`Ctrl+Alt+F3`), log in, and run `pila-check`. It drives
   real programs for about two minutes and prints `PASS` or `FAIL` for each check along with frame
   times.
3. Submit a [test report](https://github.com/igalmarino/pila/issues/new?template=test_report.yml)
   (even if everything works cleanly) or a [bug report](#reporting-bugs).

The people who have tested Pila so far, and what their reports changed, are listed in
[TESTERS.md](https://github.com/igalmarino/pila/blob/main/docs/TESTERS.md).

## Documentation

- [User manual](https://github.com/igalmarino/pila/blob/main/docs/MANUAL.md) (also `man pila`):
  using and configuring Pila, by hand or with its
  [settings app](https://github.com/igalmarino/pila/blob/main/docs/MANUAL.md#the-settings-app) (a preview).
- [`config.example.toml`](https://github.com/igalmarino/pila/blob/main/config.example.toml): every
  configuration option and the default keybindings.
- [What sets Pila apart](https://github.com/igalmarino/pila/blob/main/docs/WHY-PILA.md): full
  feature list, design choices, and how Pila compares to other compositors.
- [`pila msg`](https://github.com/igalmarino/pila/blob/main/docs/IPC.md): IPC and scripting.
- [Testers](https://github.com/igalmarino/pila/blob/main/docs/TESTERS.md): who has tested Pila,
  and on what.
- [CHANGELOG](https://github.com/igalmarino/pila/blob/main/CHANGELOG.md).

## Reporting bugs

Open an [issue](https://github.com/igalmarino/pila/issues/new/choose) and attach `pila-report.txt`,
generated by running `pila-report`. It collects the Pila version, GPU and monitor info, and the end
of the log (redacting your username, hostname, and home directory) and doesn't upload anything
automatically. Still, look it over before posting. See the manual's
[Troubleshooting](https://github.com/igalmarino/pila/blob/main/docs/MANUAL.md#troubleshooting)
section for more details.

For questions and ideas, use [Discussions](https://github.com/igalmarino/pila/discussions).

## Use of AI

Pila is built with AI assistance: AI coding assistants help write code, tests, documentation, and
changelog entries, and translate my notes into English. Commits they contribute to carry a
`Co-Authored-By` trailer, and their instructions are public in
[CLAUDE.md](https://github.com/igalmarino/pila/blob/main/CLAUDE.md).

The engineering decisions (technology, architecture, security, testing, and scope) are mine. I review
what gets merged and take responsibility for it, and every feature has integration tests that run
in CI on every push. When contributing to other projects, I follow their rules on AI. For details on
how this workflow works and what has gone wrong along the way, see
[How Pila is made](https://github.com/igalmarino/pila/blob/main/docs/HOW-PILA-IS-MADE.md).

Contributions made with AI assistance are welcome under the same terms: mention it in the pull
request, and only submit code you understand and can stand behind.

## Contributing

See [CONTRIBUTING.md](https://github.com/igalmarino/pila/blob/main/CONTRIBUTING.md).

## License

GPL-3.0-or-later. See [LICENSE](https://github.com/igalmarino/pila/blob/main/LICENSE).
