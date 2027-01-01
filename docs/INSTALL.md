# Installing Pila

Pila runs natively on a Linux TTY (using DRM/KMS, libinput, and logind, elogind, or seatd; systemd
is not required) or nested inside a window on an existing Wayland or X11 desktop. Once Pila is
running, see the [user manual](MANUAL.md) for usage and configuration.

Install a package for your distro, [try it nested](#try-it-nested-first), then
[log in to it](#logging-in). Other distros [build it from source](#building-from-source).

- Packages
  - [Debian, Ubuntu, and Fedora](#debian-ubuntu-and-fedora)
  - [Arch Linux (AUR)](#arch-linux-aur)
  - [Nix and NixOS](#nix-and-nixos)
- [Try it nested first](#try-it-nested-first)
- [Logging in](#logging-in)
- [Getting out](#getting-out)
- [Uninstalling](#uninstalling)
- [Packages for a full session](#packages-for-a-full-session)
- [Building from source](#building-from-source)
- [Installing with `scripts/install`](#installing-with-scriptsinstall)
- [Running manually on a TTY](#running-manually-on-a-tty)

Every package comes in two sizes: `pila-desktop` is Pila, its
[settings app](MANUAL.md#the-settings-app) and the
[default session tools](#packages-for-a-full-session) (terminal, bar, launcher, ...); `pila` is the
compositor only, and `pila-settings` adds the settings app. New to Pila? Take `pila-desktop`.

## Debian, Ubuntu, and Fedora

Signed x86_64 repositories are available for the latest release of each distro: **Ubuntu 26.04
LTS**, **Debian 13**, and **Fedora 45**. Add the repository once; updates then arrive through normal
`apt upgrade` or `dnf upgrade`.

**Debian and Ubuntu** (`curl` may not be installed yet: `sudo apt install curl`):

```bash
sudo curl --create-dirs -fsSLo /etc/apt/keyrings/pila.asc https://igalmarino.github.io/pila/pila.asc
printf 'Types: deb\nURIs: https://igalmarino.github.io/pila/deb\nSuites: stable\nComponents: main\nSigned-By: /etc/apt/keyrings/pila.asc\n' \
  | sudo tee /etc/apt/sources.list.d/pila.sources
sudo apt update && sudo apt install pila-desktop    # or: pila
```

**Fedora** (`dnf` will prompt to import the signing key on first install; verify its fingerprint
against the one below):

```bash
sudo curl -fsSLo /etc/yum.repos.d/pila.repo https://igalmarino.github.io/pila/rpm/pila.repo
sudo dnf install pila-desktop    # or: pila
```

Then [try it nested](#try-it-nested-first) or [log in](#logging-in).

**Signing key.** Repositories and packages are signed with
[`packaging/pila.asc`](../packaging/pila.asc), fingerprint
`67A0 F1D1 96AE C2CB B156 0ECA 2413 E5C5 5410 73F3`.

**Older releases of a distro.** Only the releases above are supported:
- When a distro ships a new release, the next Pila release moves to it, and the previous one stops
  getting updates. Upgrade the distro to get newer versions of Pila.
- On Ubuntu 24.04 and Fedora 44, the last Pila release that installs is 0.15.0. It stays available
  while the repositories have it: they keep the last three releases.
- On Ubuntu 24.04, newer versions also [build from source](#building-from-source).

**Without the repository.** Standalone `.deb` and `.rpm` packages are attached to every
[GitHub release](https://github.com/igalmarino/pila/releases) since 0.2.2 but 0.9.1. Install them
with `sudo apt install ./pila_*.deb` or `sudo dnf install ./pila-*.rpm`; they don't receive
automatic updates.

These packages install the same files as `scripts/install` under `/usr`. Every release package is
tested on a clean system (installed, started headless, and re-verified after publishing with
`pila-desktop`). Testers have confirmed a full login session on Debian with SDDM, and Pila
running on Fedora 45. Ubuntu still needs real-world testing—please
[report](../README.md#help-test-pila) how it behaves.

## Arch Linux (AUR)

Three packages in the AUR, for the whole desktop:
- [`pila-git`](https://aur.archlinux.org/packages/pila-git), the compositor, builds `main` from
  GitHub.
- [`pila-settings-git`](https://aur.archlinux.org/packages/pila-settings-git) builds Pila's
  [settings app](MANUAL.md#the-settings-app) from the same commit.
- [`pila-desktop`](https://aur.archlinux.org/packages/pila-desktop) pulls in the other two and the
  [default session tools](#packages-for-a-full-session), from the official Arch repos.

With an AUR helper, such as `yay`:

```bash
yay -S pila-git pila-settings-git pila-desktop    # the compositor alone: pila-git
```

Without one, install `base-devel` and `git`, then build each of the three in that order:

```bash
git clone https://aur.archlinux.org/pila-git.git    # then pila-settings-git, pila-desktop
cd pila-git
less PKGBUILD    # review before building
makepkg -si
```

Then [try it nested](#try-it-nested-first) or [log in](#logging-in).

If you previously installed Pila manually with `scripts/install`, run `scripts/uninstall` first so
you don't end up with duplicate installs. To update later without a helper, run
`git pull && makepkg -si` in each directory.

`pila-git` installs the same files as `scripts/install` with `PREFIX=/usr`, plus `README.md`,
`config.example.toml`, `noctalia.toml`, `MANUAL.md`, and `IPC.md` in `/usr/share/doc/pila`. You can
also build directly from `packaging/aur/pila-git` in a source checkout.

For maintainers publishing AUR updates: regenerate `.SRCINFO`
(`makepkg --printsrcinfo > .SRCINFO`) and commit both files in `packaging/aur/<pkg>/`. The
`aur.yml` workflow validates them and publishes after maintainer approval. Because the packages track
`main`, their `PKGBUILD`s only need updating when dependencies or installed files change, and at
each release, when `pila-git`, `pila-settings-git` and `pila-desktop` all take its `pkgver`.

## Nix and NixOS

This repository provides a Nix flake. Enable [flakes](https://wiki.nixos.org/wiki/Flakes) and ensure
graphics drivers are enabled on NixOS (`hardware.graphics.enable = true`).

```bash
nix run github:igalmarino/pila/v1.0.0-beta.1                             # try nested or from a TTY
nix profile install github:igalmarino/pila/v1.0.0-beta.1#pila-desktop    # or: #pila
```

`v1.0.0-beta.1` is the tag of the latest [release](https://github.com/igalmarino/pila/releases).
**Without a tag** (`github:igalmarino/pila`), the flake follows `main`, the development branch, as
the AUR packages do. A tag stays on its release: to update, [remove](#uninstalling) the package from
the profile and install the new tag.

The outputs are `pila-desktop`, `pila` (the default), and `pila-settings`.

**Login session on NixOS.** A profile doesn't add Pila to the login screen; the system configuration
does. (On another distro, use its package or [`scripts/install`](#installing-with-scriptsinstall)
for that.) Add the flake input (`inputs.pila.url = "github:igalmarino/pila/v1.0.0-beta.1";`) and the
following to your NixOS configuration, then [log in](#logging-in):

```nix
{ inputs, pkgs, ... }:
let
  pila = inputs.pila.packages.${pkgs.stdenv.hostPlatform.system}.pila-desktop; # or .pila
in
{
  environment.systemPackages = [ pila ];
  services.displayManager.sessionPackages = [ pila ];
  # Required for swaylock (included in pila-desktop) to unlock the screen.
  security.pam.services.swaylock = { };
  # Desktop portals (screen sharing, screenshots, global shortcuts, file chooser).
  xdg.portal = {
    enable = true;
    extraPortals = [
      pila
      pkgs.xdg-desktop-portal-gtk
    ];
    configPackages = [ pila ];
  };
}
```

From a local checkout, `nix develop` drops you into a dev shell with everything needed to run
`cargo build --release` for Pila (not the settings app, whose GTK 4 and libadwaita it lacks).
Don't use `scripts/install` on NixOS, as it installs to FHS paths that NixOS display managers don't
read.

`nix run` has been verified on NixOS, while the full login session config above hasn't been tested
yet. Please [report](../README.md#help-test-pila) your results.

## Try it nested first

The safest way to try Pila is to run it from a terminal on your current desktop:

```bash
pila
```

It opens inside a normal window, and your desktop stays as it is. Pila writes only its own config
file, `~/.config/pila/config.toml`, if there's none yet. It also starts the default `autostart`
tools that are installed (`swaybg`, `waybar`, `mako`, `swayidle`), inside that window. From a source
checkout, `cargo run --release` builds and runs it the same way.

When running nested, Mod is **Alt** (so your host desktop keeps Super):
- `Mod+Return` opens a terminal, and `Mod+D` the launcher.
- `Mod+Shift+/` shows the other shortcuts.
- `Mod+Shift+E` quits after a confirmation (Enter); closing the window quits too.

Sharing the screen through Pila needs a [login session](#logging-in).

## Logging in

The `.deb`, `.rpm`, and AUR packages and [`scripts/install`](#installing-with-scriptsinstall) add a
*Pila* session to the login screen. On NixOS, the [system configuration](#nix-and-nixos) does; a Nix
profile doesn't.

1. Log out of your current desktop.
2. Select *Pila* at your display manager (on GDM, click the gear icon on the password screen).
3. Log in. Mod is now **Super**: `Super+Return` opens a terminal, and `Super+Shift+/` shows the
   shortcuts.

Without a display manager, log in on a TTY and run `pila-session`.

The session integrates with your user D-Bus session (and `systemd --user` if available), so portals,
PipeWire, and PAM-unlocked keyrings work normally.
Under systemd, Pila runs as `pila.service` bound to `graphical-session.target`, starting your user
services and XDG autostart entries automatically and stopping them on exit. Without a per-user bus
(for example, elogind or seatd without systemd), `pila-session` starts one with `dbus-run-session`.

Logs go to `~/.local/state/pila/pila.log` (or `$XDG_STATE_HOME/pila/pila.log`; the previous run is
saved as `pila.log.old`), and are also mirrored to the systemd journal (`journalctl -t pila -b`) or
syslog via `logger`, each line at its level (`journalctl -t pila -b -p warning` for the warnings
and errors).

Your other desktops stay installed: pick another one at the login screen whenever you want.

## Getting out

On a TTY or in a login session, Mod is **Super**:

- **Super+Shift+E** quits Pila after a confirmation dialog (press Enter to confirm) and returns to
  your display manager or TTY.
- **Ctrl+Alt+F1..F12** switches to another virtual terminal, where you can log in and run
  `pkill pila` if the screen ever stops responding.
- If the Pila login session fails to start, pick your usual desktop at the login screen and inspect
  the log (see [Reporting bugs](../README.md#reporting-bugs)).
  [Uninstalling](#uninstalling) Pila removes the session entry.

## Uninstalling

Log out of Pila first. These commands remove Pila and the tools `pila-desktop` brought that nothing
else needs; read the list each one shows before accepting.

**Debian and Ubuntu**, then the repository and its key:

```bash
sudo apt purge pila-desktop pila-settings pila && sudo apt autoremove
sudo rm /etc/apt/sources.list.d/pila.sources /etc/apt/keyrings/pila.asc
sudo apt update
```

**Fedora**, then the repository and its key:

```bash
sudo dnf remove pila-desktop pila-settings pila
sudo rm /etc/yum.repos.d/pila.repo
sudo rpmkeys --erase 67a0f1d196aec2cbb1560eca2413e5c5541073f3
```

**Arch** (leave out the packages you didn't install):

```bash
sudo pacman -Rns pila-desktop pila-settings-git pila-git
```

**Nix:** `nix profile remove pila-desktop` (`nix profile list` shows the name it has). On NixOS,
take Pila's lines out of the configuration and its flake input, and rebuild.

**From source:** `scripts/uninstall`, with the same `PREFIX` and `SYSCONFDIR` as the install.

**What stays** is yours, in your home directory. Delete it if you don't plan to come back:
- `~/.config/pila`: your configuration.
- `~/.local/state/pila`: logs, and what Pila remembers (windows' places, monitor settings, screen
  shares and apps' shortcuts).
- `~/.local/state/pila-settings`: the settings app's window size.

The default tools keep nothing of Pila's in `~/.config`.

## Packages for a full session

Pila is just a compositor. Its default configuration launches standard Wayland tools and quietly
skips any that aren't installed, so you only need to install the ones you want. The `pila-desktop`
metapackage (APT, DNF, AUR, Nix flake) installs all of them together, with Pila's
[settings app](MANUAL.md#the-settings-app) (`pila-settings`), and owns no files of its own, so
removing `pila-desktop` or swapping out individual tools won't disturb Pila.

Default tools (package names are similar across most distros):

- `kitty`: default terminal (change via `terminal`; Pila also auto-detects `foot`, `alacritty`, and
  others if `kitty` isn't installed)
- `waybar`, `fuzzel`, `mako`: default bar, launcher, and notification daemon (plus Font Awesome for
  icons in Pila's default waybar config)
- `swayidle`, `swaylock`: automatic screen locking, idle monitor power-off, and lock-before-sleep
  (unnecessary if you use a desktop shell with its own idle/lock handling)
- `wireplumber` (`wpctl`), `brightnessctl`, `playerctl`: volume, brightness, and media key bindings
- `grim`, `slurp`, `wl-clipboard`: screenshot keybindings
- `swaybg`: wallpaper rendering (without it, Pila displays the solid `[colors] background`)

Recommended session packages. On Debian and Fedora, the `pila` package itself recommends them, so they
come with it. On Arch, `pila-desktop` installs them, and they're optional dependencies of `pila-git`.
On NixOS, the [system configuration](#nix-and-nixos) brings them:

- `xdg-desktop-portal` and `pipewire`: screen sharing, app screenshots, and global shortcuts
- `xdg-desktop-portal-gtk`: file chooser and general desktop portal dialogs
- `xdg-utils`: provides `xdg-open` so apps like `kitty` can open links and files
- `Xwayland`: support for X11 applications

To install all of these manually without `pila-desktop`:

```bash
# Arch
sudo pacman -S swaybg kitty waybar fuzzel mako otf-font-awesome swayidle swaylock wireplumber brightnessctl playerctl grim slurp wl-clipboard xorg-xwayland xdg-desktop-portal xdg-desktop-portal-gtk pipewire xdg-utils

# Debian, Ubuntu
sudo apt install swaybg kitty waybar fuzzel mako-notifier fonts-font-awesome swayidle swaylock wireplumber brightnessctl playerctl grim slurp wl-clipboard xwayland xdg-desktop-portal xdg-desktop-portal-gtk pipewire xdg-utils

# Fedora
sudo dnf install swaybg kitty waybar fuzzel mako fontawesome-6-free-fonts swayidle swaylock wireplumber brightnessctl playerctl grim slurp wl-clipboard xorg-x11-server-Xwayland xdg-desktop-portal xdg-desktop-portal-gtk pipewire xdg-utils
```

**Ubuntu 24.04 (from source):** its `fuzzel` (1.9.2) exits at options it doesn't know, and the config
Pila generates for it has some, so `Mod+D` opens nothing. With a config of your own, even an empty
one, Pila leaves its own out (see [`tool-configs`](MANUAL.md#building-your-desktop)) and the launcher
opens, in `fuzzel`'s own colors:

```bash
mkdir -p ~/.config/fuzzel && touch ~/.config/fuzzel/fuzzel.ini
```

`fuzzel` 1.11 and newer only warn about them and need none of this.

For customizing or replacing these tools with your own setup or a full desktop shell, see
[Building your desktop](MANUAL.md#building-your-desktop) in the user manual.

**Noctalia instead.** Noctalia (Arch: `noctalia`) can take the place of all these tools as one
desktop shell: install it with `pila` alone and copy the preset the packages install,
`/usr/share/doc/pila/noctalia.toml` (`resources/noctalia.toml` in a source checkout), to `~/.config/pila/config.toml` (see "Using Noctalia" in the
manual). Pila's title bars and panels then take Noctalia's colors once its template,
`/usr/share/pila/noctalia-template.toml` (`/usr/local/share/pila` from `scripts/install`), is
enabled in Noctalia's config, as the manual shows.

## Building from source

Pila requires **Rust 1.89 or newer** (install via [rustup](https://rustup.rs) if your distro ships
an older version). Build dependencies are a C compiler (`gcc`), `pkg-config`, `libclang` (needed
to generate PipeWire bindings at build time), and the development headers for `libseat`, `libinput`, `libudev`, `gbm`
(Mesa), `xkbcommon`, and `libpipewire`. At runtime, Pila loads EGL (Mesa) and optionally launches
`Xwayland` for X11 apps.

Package names on common distros (names may vary slightly between releases):

| Distro | Packages |
| - | - |
| Arch | `seatd libinput systemd-libs mesa libxkbcommon libpipewire clang xorg-xwayland pkgconf` |
| Debian, Ubuntu | `libseat-dev libinput-dev libudev-dev libgbm-dev libxkbcommon-dev libpipewire-0.3-dev libclang-dev libegl1 xwayland pkg-config` |
| Fedora | `libseat-devel libinput-devel systemd-devel mesa-libgbm-devel libxkbcommon-devel pipewire-devel clang-devel mesa-libEGL xorg-x11-server-Xwayland pkgconf-pkg-config` |
| openSUSE | `seatd-devel libinput-devel libudev-devel libgbm-devel libxkbcommon-devel pipewire-devel clang-devel Mesa-libEGL1 xwayland pkg-config` |
| Void | `libseat-devel libinput-devel eudev-libudev-devel libgbm-devel libxkbcommon-devel pipewire-devel clang mesa xorg-server-xwayland pkg-config` |
| Alpine | `libseat-dev libinput-dev eudev-dev mesa-dev libxkbcommon-dev pipewire-dev clang-dev xwayland pkgconf` |

The settings app, [`pila-settings`](MANUAL.md#the-settings-app) (`settings/`, a cargo workspace of
its own), needs **Rust 1.92 or newer** and GTK 4 (4.10 or newer) and libadwaita (1.5 or newer)
with their development files: `gtk4 libadwaita` on Arch, `libgtk-4-dev libadwaita-1-dev` on
Debian and Ubuntu, `gtk4-devel libadwaita-devel` on Fedora. Build it with
`cargo build --release --manifest-path settings/Cargo.toml`; `scripts/install` builds it when
they're there, and installs Pila alone otherwise.

Build with `cargo build --release`, or run `scripts/install` to build and install everything.
For a build without network access (a distro's build system), each release has
`pila-<version>-vendor.tar.xz`: extracted in the source tree, it holds every crate Pila builds from (not the
settings app's, which has its own `settings/Cargo.lock`) and the `.cargo/config.toml` that uses them, so `cargo build --release --offline --locked` works.
`scripts/install` checks for these dependencies before compiling and prints any missing ones (set
`LIBCLANG_PATH` if your `libclang` lives in a non-standard directory).

## Installing with `scripts/install`

From a source checkout (run on the host, not inside the dev container):

```bash
scripts/install                # build release binary and install to /usr/local
PREFIX=/usr scripts/install    # for display managers that only search /usr/share
```

This installs:
- `pila`, `pila-session`, `pila-report`, and `pila-check` in `$PREFIX/bin` (with `pila-check`
  helpers in `$PREFIX/share/pila/check`)
- the `pila(1)` man page
- the Wayland session entry in `$PREFIX/share/wayland-sessions/pila.desktop`, and Pila's icon
- the systemd user units used when running under systemd (`pila.service` and
  `pila-shutdown.target` in `$PREFIX/lib/systemd/user`, or `SYSTEMDUSERUNITDIR`)
- Pila's desktop portal backend (`$PREFIX/share/xdg-desktop-portal/portals/pila.portal` and
  `$SYSCONFDIR/xdg/xdg-desktop-portal/pila-portals.conf`)
- Noctalia's template for Pila's colors, `$PREFIX/share/pila/noctalia-template.toml` (see "Using
  Noctalia" in the manual)
- the licenses of the Rust crates built into Pila, `$PREFIX/share/licenses/pila/third-party.txt`
- `pila-settings`, its desktop entry, `pila-settings(1)` and its crates' licenses
  (`$PREFIX/share/licenses/pila-settings/third-party.txt`), when the settings app was built (GTK 4
  and libadwaita present)

`PREFIX` defaults to `/usr/local` and `SYSCONFDIR` defaults to `/etc`; set `DESTDIR` to stage files
for packaging (see `scripts/install-paths`). GDM searches `/usr/local`, whereas LightDM and some
SDDM setups require `PREFIX=/usr`.

`scripts/install` uses the host's `cargo` by default, falling back to the dev container
(`--container`) if none is found. Note that a container-built binary links against Arch's libraries
and may fail on distros with an older glibc. Pass `--no-build` to install an existing
`target/release` binary. Before copying files, the script verifies the binary runs on your host and
warns if another Pila session entry (such as a distro package) is already installed.

Use `scripts/install` when developing from your working tree; use a distro package or the AUR for
published versions, and avoid keeping both installed at once.

After installing, [log in](#logging-in). After rebuilding Pila, re-run `scripts/install` and log out
and back in. `scripts/uninstall` (with the same `PREFIX`/`SYSCONFDIR` variables) removes all
installed files.

## Running manually on a TTY

Switch to a spare TTY (`Ctrl+Alt+F3`) and run from a source checkout:

```bash
scripts/tty                        # release build with ~/.config/pila/config.toml
scripts/tty my-test.toml           # custom config file (--debug first for the debug build)
```

This lets you test a new build or config while your main desktop stays running on another VT.
`scripts/tty` creates an isolated D-Bus session via `dbus-run-session` so portals don't interfere
with your other session. Logs go to `pila-tty.log` (previous run in `pila-tty.log.old`). Switch
TTYs with `Ctrl+Alt+F1..F12` and quit with `Mod+Shift+E`.
