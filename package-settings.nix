# pila-settings, Pila's settings app (settings/, a cargo workspace of its own),
# as a Nix package of its own: Pila itself (package.nix) pulls in no GTK. The
# files are scripts/install-paths' settings_files. It checks each change with
# Pila's `--check-config` and lists the keyboard layouts xkeyboard-config
# knows: both found through the wrapper's variables, outside the FHS paths it
# looks in otherwise.
{
  lib,
  rustPlatform,
  pkg-config,
  wrapGAppsHook4,
  gtk4,
  libadwaita,
  xkeyboard_config,
  pila,
}:

rustPlatform.buildRustPackage {
  pname = "pila-settings";
  inherit (pila) version;

  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      # The model reads the defaults from Pila's example (document::EXAMPLE).
      ./config.example.toml
      # Pila's own, included by the app's i18n.rs and the model's document.rs
      # (`#[path]`).
      ./src/i18n/locale.rs
      ./src/config/paths.rs
      ./src/config/renamed.rs
      ./src/config/mode.rs
      ./docs/pila-settings.1
      ./resources/licenses/pila-settings.txt
      ./resources/settings
      ./settings/Cargo.lock
      ./settings/Cargo.toml
      ./settings/app
      ./settings/clippy.toml
      ./settings/model
      ./settings/po
    ];
  };

  cargoRoot = "settings";
  buildAndTestSubdir = "settings";
  cargoLock.lockFile = ./settings/Cargo.lock;

  nativeBuildInputs = [
    pkg-config
    wrapGAppsHook4
  ];

  buildInputs = [
    gtk4
    libadwaita
  ];

  # The tests hold the app to a pila of the same commit, and start one
  # headless: CI runs them outside Nix's sandbox.
  doCheck = false;

  preFixup = ''
    gappsWrapperArgs+=(
      --set-default PILA_BIN ${lib.getExe pila}
      --set-default XKB_CONFIG_ROOT ${xkeyboard_config}/share/X11/xkb
    )
  '';

  postInstall = ''
    install -Dm644 resources/settings/io.github.igalmarino.pila.Settings.desktop \
      -t $out/share/applications
    install -Dm644 docs/pila-settings.1 -t $out/share/man/man1
    install -Dm644 resources/licenses/pila-settings.txt \
      $out/share/licenses/pila-settings/third-party.txt
  '';

  meta = {
    description = "Pila's settings in a window: its config file, edited in place";
    homepage = "https://github.com/igalmarino/pila";
    license = lib.licenses.gpl3Plus;
    mainProgram = "pila-settings";
    platforms = lib.platforms.linux;
  };
}
