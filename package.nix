# Pila as a Nix package: what scripts/install installs, from the flake
# (flake.nix). Pila loads libEGL and libwayland-client at runtime, so they're
# linked by force to be found outside the standard library paths, as nixpkgs
# does for niri.
{
  lib,
  rustPlatform,
  makeWrapper,
  pkg-config,
  libgbm,
  libglvnd,
  libinput,
  libxkbcommon,
  pipewire,
  seatd,
  systemdLibs,
  wayland,
  xwayland,
  # X11 apps (Xwayland on Pila's PATH); false: none, as with
  # `[xwayland] enabled = false`.
  withXwayland ? true,
  # The commit it's built from, for `pila --version`.
  commit ? null,
}:

let
  version = (lib.importTOML ./Cargo.toml).package.version;
  rustFlags = toString (
    map (arg: "-C link-arg=" + arg) [
      "-Wl,--push-state,--no-as-needed"
      "-lEGL"
      "-lwayland-client"
      "-Wl,--pop-state"
    ]
  );
in
rustPlatform.buildRustPackage {
  pname = "pila";
  inherit version;

  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./Cargo.lock
      ./Cargo.toml
      ./README.md
      ./build.rs
      ./config.example.toml
      ./docs/IPC.md
      ./docs/MANUAL.md
      ./docs/pila.1
      ./po
      ./resources
      ./scripts/capture-stream
      ./scripts/check
      ./scripts/report
      ./scripts/toplevel-action
      ./scripts/wayland_wire.py
      ./scripts/workspace-action
      ./src
    ];
  };

  cargoLock = {
    lockFile = ./Cargo.lock;
    # Smithay is a git dependency (its main branch, as niri and cosmic-comp
    # use it); Cargo.lock pins its commit, which builtins.fetchGit fetches.
    allowBuiltinFetchGit = true;
  };

  nativeBuildInputs = [
    makeWrapper
    pkg-config
    # The PipeWire bindings are generated at build time.
    rustPlatform.bindgenHook
  ];

  buildInputs = [
    libgbm
    libglvnd
    libinput
    libxkbcommon
    pipewire
    seatd
    systemdLibs
    wayland
  ];

  env = {
    RUSTFLAGS = rustFlags;
  }
  // lib.optionalAttrs (commit != null) { PILA_BUILD_COMMIT = commit; };

  # The integration tests need a GPU or a software renderer's vendor files, and
  # Xwayland: CI runs them outside Nix's sandbox.
  doCheck = false;

  postInstall = ''
    install -Dm755 resources/session/pila-session $out/bin/pila-session
    install -Dm755 scripts/report $out/bin/pila-report
    # pila-check finds its helpers in share/pila/check next to its bin.
    install -Dm755 scripts/check $out/bin/pila-check
    install -Dm644 scripts/toplevel-action scripts/workspace-action scripts/capture-stream \
      scripts/wayland_wire.py -t $out/share/pila/check
    install -Dm644 resources/session/pila.desktop $out/share/wayland-sessions/pila.desktop
    substituteInPlace $out/share/wayland-sessions/pila.desktop \
      --replace-fail '@BINDIR@' "$out/bin"
    # For NixOS's `systemd.packages`; without them pila-session runs pila itself.
    install -Dm644 resources/session/pila.service resources/session/pila-shutdown.target \
      -t $out/lib/systemd/user
    substituteInPlace $out/lib/systemd/user/pila.service \
      --replace-fail '@BINDIR@' "$out/bin"
    install -Dm644 resources/icons/pila.svg $out/share/icons/hicolor/scalable/apps/pila.svg
    install -Dm644 resources/noctalia-template.toml $out/share/pila/noctalia-template.toml
    install -Dm644 resources/portals/pila.portal -t $out/share/xdg-desktop-portal/portals
    install -Dm644 resources/xdg/xdg-desktop-portal/pila-portals.conf \
      -t $out/share/xdg-desktop-portal
    install -Dm644 README.md config.example.toml resources/noctalia.toml docs/MANUAL.md docs/IPC.md \
      -t $out/share/doc/pila
    install -Dm644 docs/pila.1 -t $out/share/man/man1
    install -Dm644 resources/licenses/pila.txt $out/share/licenses/pila/third-party.txt
  ''
  + lib.optionalString withXwayland ''
    # After the user's own, if they have one.
    wrapProgram $out/bin/pila --suffix PATH : ${lib.makeBinPath [ xwayland ]}
  '';

  passthru = {
    # For `services.displayManager.sessionPackages`.
    providedSessions = [ "pila" ];
    # For the flake's devShell.
    inherit rustFlags;
  };

  meta = {
    description = "A stacking Wayland compositor built on Smithay";
    homepage = "https://github.com/igalmarino/pila";
    license = lib.licenses.gpl3Plus;
    mainProgram = "pila";
    platforms = lib.platforms.linux;
  };
}
