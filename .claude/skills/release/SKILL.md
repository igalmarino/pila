---
name: release
description: How to cut a Pila release and maintain its packages (the Arch PKGBUILD, .SRCINFO and AUR; the .deb and .rpm; the Nix flake). Use when releasing a version, bumping pkgver, changing packaging/, flake.nix or package.nix, adding a file to scripts/install-paths' install_files, or linking a new system library.
---

# Releases

Git inside the dev container has no push credentials: the user pushes `main` from the host, while
tags and GitHub releases are created with the authenticated `gh` CLI.

## Release steps

0. **Pre-release checks:** Cut a release only when the user asks for one: it reaches everyone's
   machines through the APT and DNF repositories and the AUR. Run `gh workflow run compat.yml`
   and wait for it to pass (it does not run on every push). Verify CI is green on the target commit (including the *Real apps* job
   running `scripts/apps`), and obtain bare-metal `scripts/check` numbers from the user on a TTY.
1. **Version bump commit (`Release X`):** Update `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock`,
   `fuzz/Cargo.lock`, `settings/Cargo.toml` and `settings/Cargo.lock` (pila-settings has Pila's
   version: `tests/packaging.rs` checks), and the tag the Nix commands pin in `README.md` and
   `docs/INSTALL.md` (checked there too). Refresh only Pila's crates in the other locks with
   `cargo metadata --format-version 1 --manifest-path fuzz/Cargo.toml >/dev/null` (and
   `settings/Cargo.toml`), since `cargo update -p pila` may bump other crates too. Run
   `scripts/third-party-licenses` if a lock's other crates changed ("Third-party licenses" below). Have the user push `main`, then verify the
   commit SHA on GitHub (`gh api repos/igalmarino/pila/commits/main --jq .sha`).
   A pre-release is `1.0.0-beta.1` in every manifest and in the tag; `scripts/package-version` spells
   it for the .deb and .rpm (`1.0.0~beta.1`), and the `pkgver`s drop the hyphen (`1.0.0beta.1`), so
   each package manager sorts it before 1.0.0. Published as a normal GitHub release it reaches the
   APT and DNF repositories; marked as a pre-release there, `repos.yml` leaves it out: the user's call.
2. **Annotated tag `vX`:** Create an annotated tag pointing to `<sha>` with message `pila X` (the
   tag must match `v` + `Cargo.toml`'s version, which `packages.yml` checks):
   - `gh api repos/igalmarino/pila/git/tags -f tag=vX -f message="pila X" -f object=<sha> -f type=commit --jq .sha`
   - `gh api repos/igalmarino/pila/git/refs -f ref=refs/tags/vX -f sha=<tag-object-sha>`
3. **GitHub release:** Extract the version's changelog section into a file in the scratchpad (not the repo root):
   `awk '/^## X /{on=1;next} /^## /{if(on)exit} on' CHANGELOG.md > <scratchpad>/notes.md`, then
   run `gh release create vX --verify-tag --title "pila X" --notes-file <scratchpad>/notes.md`.
   - Publishing triggers `packages.yml`, which builds, clean-install-tests, and attaches the `.deb`
     and `.rpm` packages with their `SHA256SUMS`, plus `pila-<version>-vendor.tar.xz` and its
     `.sha256` (`cargo vendor`'s crates and `.cargo/config.toml`, for offline distro builds).
     Confirm it passes.
   - Its completion triggers `repos.yml`, which rebuilds and verifies the APT and DNF repositories
     (its `verify` jobs retry while GitHub Pages' cache refreshes). Confirm it passes too.
4. **AUR `pkgver` bump (`pila-git: pkgver for vX`):** Update `PKGBUILD` and `.SRCINFO` of
   `pila-git`, `pila-settings-git` and `pila-desktop` (the same `pkgver`, `pkgrel=1`;
   all three keep `epoch=1`: `packaging::the_aur_packages_have_one_version`). Compute
   `pkgver` as `X.r<commits>.g<7-char-hash>` (`X` without a pre-release's hyphen) using the commit (`vX^{commit}`), **not** the
   annotated tag object (`git rev-list --count <sha>`).
5. **AUR publish approval:** Pushing the `pkgver` commit starts `aur.yml`, which pauses for manual
   approval in the `aur` GitHub environment.
   - For a release `pkgver` commit, approve it automatically once the `.SRCINFO` check passes
     (per the user's standing instruction since 2026-11-14): fetch the environment ID via
     `gh api repos/igalmarino/pila/actions/runs/<run>/pending_deployments`, approve via
     `gh api -X POST .../pending_deployments -F 'environment_ids[]=<id>' -f state=approved`, and
     confirm the AUR reflects the new `pkgver`
     (`https://aur.archlinux.org/rpc/v5/info?arg[]=pila-git`).
   - Any other `PKGBUILD` change still requires the user's approval: the `.SRCINFO` check shows
     the files agree, not that the package builds or runs on someone's machine.
   - The Nix flake (`flake.nix`) reads its version from `Cargo.toml` automatically.

# Third-party licenses

The packages install the licenses of the Rust crates built into each program:
`resources/licenses/pila.txt` (`install_files`, in `/usr/share/licenses/pila/third-party.txt`) and
`resources/licenses/pila-settings.txt` (`settings_files`). They're generated, and committed, by
`scripts/third-party-licenses` (cargo-about, with `resources/licenses/about.toml` and
`about.hbs`): run it whenever `Cargo.lock` or `settings/Cargo.lock` changes, which
`packaging::the_license_files_list_the_crates_built_in` checks. A new dependency under a license
`about.toml` doesn't accept stops the script: accept it there only if it's compatible with
GPL-3.0-or-later. A new crate published without its license file and naming no authors gets a
`clarify` there too (`harfrust`'s is the model), so its copyright notice is kept.

# `pila-settings` package

Pila's settings app (`settings/`, a cargo workspace of its own, GTK 4 and libadwaita) is a package
of its own, so that `pila` pulls in no GTK; `pila-desktop` depends on it. Its files are
`scripts/install-paths`' `settings_files` (which `scripts/install` installs when it's built), and
each package lists them: `packaging/aur/pila-settings-git/PKGBUILD`, `packaging/nfpm-settings.yaml`
(built by `packages.yml` after `pila`'s stage, and by CI's `settings` job), `package-settings.nix`
(the flake's `pila-settings`). `tests/packaging.rs` checks they agree. Keep its `depends` aligned
with `readelf -d settings/target/release/pila-settings`.

# `pila-desktop` metapackage

`pila-desktop` owns no files; it pulls in `pila`, `pila-settings` and the standard desktop tools referenced by
`config.example.toml`'s defaults (terminal, bar, launcher, notifications, idle/lock, and the
programs the default bindings run: media, brightness, screenshots), keeping `pila` itself compositor-only. When a default tool changes, update all four places
together:

1. `packaging/aur/pila-desktop/PKGBUILD` (its `pkgver` is the release's: between releases, bump
   `pkgrel`)
2. `packaging/nfpm-desktop.yaml` (built and install-tested by `packages.yml` using the release
   version)
3. `flake.nix`'s `pila-desktop` package (built by `compat.yml`)
4. `docs/INSTALL.md` (*Packages for a full session*)

What apps expect of a session (Xwayland, the portals, PipeWire, xdg-utils: `SESSION` in
`tests/packaging.rs`) is in the PKGBUILD's `depends` and `docs/INSTALL.md`'s commands alone: pacman
installs no optional dependency, while apt and dnf install what `pila` recommends
(`packaging/nfpm.yaml`), and NixOS has its own options.

`tests/packaging.rs` checks the four agree (by Arch name: a tool another distro names differently
goes in its `arch_name`).

# Arch package (AUR)

`packaging/aur/pila-git` holds `PKGBUILD` and `.SRCINFO` (test locally with `makepkg -f`).
`aur.yml` publishes all directories under `packaging/aur/` (including `pila-desktop`) under one
approval.

- `package()` runs `scripts/install --no-build` with `PREFIX=/usr DESTDIR=...`, so new entries in
  `install_files` are picked up automatically. Documentation files in `share/doc/pila` are
  installed separately: update `package()`, `packages.yml`'s Package step, `ci.yml`'s Packages
  build, and `package.nix`'s `postInstall` together.
- Keep `depends` aligned with dynamically linked libraries (`readelf -d`) and the package table in
  `docs/INSTALL.md`.
- Always regenerate `.SRCINFO` (`makepkg --printsrcinfo > .SRCINFO`) after editing `PKGBUILD`.
- Pushing any change to a `PKGBUILD` or `.SRCINFO` under `packaging/aur/` (even a comment) triggers `aur.yml`, which validates
  `.SRCINFO` and publishes with `AUR_SSH_KEY` once approved.

# Debian and Fedora packages

`packaging/nfpm.yaml` defines the `.deb` and `.rpm` packages built from `scripts/install`'s
`PREFIX=/usr` staging tree (run on every release by `packages.yml` and on every push by CI's
Packages build; `nfpm`'s version and checksum live in `.github/actions/nfpm/action.yml`). Add any new directory from
`install_files` to `contents`, and any newly linked library to `depends` (with Debian and Fedora
package names).

Only the latest release of each distro is supported: Debian's stable (13), Ubuntu's latest LTS
(26.04; not its interim releases) and Fedora's latest (45). Ubuntu's LTS before it (24.04) is
supported built from source alone, with no packages: cloud sessions run on it, and `compat.yml`
builds Pila and runs its `portal` tests there, on the oldest PipeWire supported (1.0). No code,
test or package works around older libraries than those. The `.deb` is built on the supported release with the oldest glibc
(`debian:trixie`, older than Ubuntu 26.04's) and the `.rpm` on `fedora:45`, each requiring its
build system's `glibc` (`libc6 (>= 2.41)`, `glibc >= 2.44`).

When a distro ships a new release (Fedora 46 around April 2027, Debian 14, Ubuntu 28.04 in April
2028; `compat.yml`'s `fedora:latest` job builds on a new Fedora first), the next Pila release moves
to it at once, the old one dropped:
- the build image (`packages.yml`'s `build`) if it's the deb's oldest glibc or Fedora;
- the install tests (`packages.yml`'s `test`, `repos.yml`'s `verify`) and `compat.yml`'s
  images (its `portal` tests run on the oldest PipeWires supported: Ubuntu 24.04's and Debian 13's);
- the `glibc` dependency in `nfpm.yaml` and `nfpm-settings.yaml`, with their comments;
- the releases named in `docs/INSTALL.md`, `packaging/repo-index.html`, `settings/CLAUDE.md`
  and `settings/app/Cargo.toml` (the oldest GTK and libadwaita), and the bug report template's
  example;
- a `Changed (breaking)` entry in `CHANGELOG.md` saying which release is dropped.

# APT and DNF repositories

`repos.yml` (triggered after `packages.yml`, or manually via `gh workflow run repos.yml`) downloads
`.deb`, `.rpm`, and `SHA256SUMS` for the last three releases, signs the RPMs and repository
metadata (`apt-ftparchive`, `createrepo_c`), and deploys to GitHub Pages
(`https://igalmarino.github.io/pila/`: `deb/`, `rpm/` with `packaging/pila.repo`, `pila.asc`, and `index.html` from
`packaging/repo-index.html`). Nothing generated is committed to git.

The Ed25519 signing key (`67A0F1D196AEC2CBB1560ECA2413E5C5541073F3`, expires 2031-11-17) has its
private half in the `repos` environment secret `REPO_SIGNING_KEY` (and the user's backup) and its
public half in `packaging/pila.asc` (verified by the workflow). Rotating or extending the key
requires updating `packaging/pila.asc`, the secret, and the fingerprint in `docs/INSTALL.md` and
`packaging/repo-index.html`.

# Nix package

`flake.nix` and `package.nix` install the same files as `scripts/install`: mirror any additions to
`install_files` there, and add new system library dependencies to `package.nix`'s `buildInputs`.
`flake.lock` pins `nixpkgs`. Because Nix is not installed in the dev container, `compat.yml`'s Nix
job validates the build and runs Pila from it.
