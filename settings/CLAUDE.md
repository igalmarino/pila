# pila-settings

Pila's settings app: GTK 4 and libadwaita (gtk4-rs with `v4_10`, libadwaita-rs with `v1_5`: the
API the app needs, which every release it's packaged for has (the oldest, Debian 13: GTK 4.18,
libadwaita 1.7, the ceiling for newer API)), editing the user's config file in place. The one desktop program Pila ships of
its own (CLAUDE.md, "Commands"). A cargo workspace of its own with its own `Cargo.lock` (and `rust-version`), so GTK stays out of the compositor's build:

- `model/` (`pila-settings-model`, no GTK): what the app knows and tests. `schema.rs` (every key a
  page shows, and `[keyboard] model`, which has no row: kind, range, label, page), `document.rs`
  (the file as `toml_edit`, with what an `include` and the example set: `Config::get` says where a
  value comes from; the files an `include` names are found by Pila's own `src/config/paths.rs`, and
  a key by its old name through its `src/config/renamed.rs`, both included with `#[path]`),
  `save.rs`, `ipc.rs`, `window_size.rs` (the window's first size and the one kept), `xkb.rs`,
  `keyboard.rs` (`[keyboard]`'s lists), `cursors.rs`, `outputs.rs` (wlr-output-management, as a
  client; a `mode` is read and picked by Pila's own `src/config/mode.rs`, included with `#[path]`),
  `actions.rs`, `bindings.rs`.
- `app/` (`pila-settings`): a library (`lib.rs`) the binary (`main.rs`: arguments, the
  application) runs: `store.rs` (the one `Config`, its changes, saving), `rows.rs` (a row per kind
  of key), a module per page (`pages.rs` for Looks and the pointing devices, `keyboard_page.rs`,
  `displays_page.rs`, `shortcuts_page.rs`, `rules_page.rs`; `rebuilt.rs` builds the last three again
  as what they list changes; `monitors.rs` watches what the Displays and Rules pages list), `window.rs` (the sidebar, the banner)
  with `search.rs` (the rows of the pages as shown, searched), `i18n.rs`.

It doesn't link the `pila` library (Smithay, PipeWire): its contract with Pila is
`pila --check-config`, `pila msg` (the config's `path`, `windows`, `screen-shares` and
`forget-screen-share`) and the
protocols Pila serves, held by tests against Pila itself.

## Commands

```sh
cargo build                                   # at the root first: the tests run its pila
cargo fmt --check --manifest-path settings/Cargo.toml
cargo clippy --all-targets --manifest-path settings/Cargo.toml -- -D warnings
cargo test --manifest-path settings/Cargo.toml
cargo build --manifest-path settings/Cargo.toml && cargo run -- -c settings/target/debug/pila-settings
```

The dev container needs libadwaita (`.devcontainer/Dockerfile`; `scripts/dev rebuild`). The tests
take `pila` from `PILA_BIN`, else the root's `target/debug/pila`. `scripts/apps settings` drives
its window with real input on a headless Pila (CI's *Real apps* job); a page's looks stay with the
user: screenshots of it on a headless Pila (grim) first, then the user runs it in the session.

## Rules

- **No defaults of its own:** a value the file leaves out is the example's
  (`document::EXAMPLE`, `config.example.toml` embedded), as for Pila; a row's "back to the
  default" takes the key out of the file (`Store::reset`), and a shortcut set back to what the
  default does loses its line (`bindings::Change`).
- **Pila decides:** every change is written only once `pila --check-config` takes the whole file
  (`save::save`, a temporary file beside it, then `rename`); what it refuses stays unsaved and
  shown. Nothing reimplements Pila's validation.
- **Contract tests** (`model/tests/contract.rs`): every key Pila takes is in `schema.rs` or listed
  as left to the file; every value a row offers is taken and one step past it refused; every
  action offered is one; the same combos are the same keys; every layout and option offered makes
  a keymap. A key, action or range added to Pila fails here until the app has it.
  `model/tests/outputs.rs` checks the `[[output]]` the app writes is the one a headless Pila
  applies to that monitor, `model/tests/ipc.rs` the `pila msg` requests it makes (a headless Pila
  from `model/tests/common/`). Its tests aren't in `tests/FEATURES.md`, whose inventory covers
  Pila's crate alone: a page's case in `pages.rs` is its record. Its man page is
  `docs/pila-settings.1`: keep it in step with `main.rs`'s usage (`app/tests/cli.rs` compares
  their options and variables).
- **Page tests** (`app/tests/pages.rs`, a `main` of its own: GTK on the main thread, pointed at a
  headless Pila before it starts): each case builds a page on a config file of its own, changes
  its rows as a person would (a choice picked, a switch turned, a button pressed, a dialog
  answered) and checks what the file then says. A page's new behavior gets a case there; widgets
  are found by their titles, labels and tooltips, as shown in English.
- **The file stays the user's:** comments, order and `include` lines stay; a key or table taken
  out leaves the comments above it (`Config::reset`). Arrays of tables are reached by place,
  `["window-rule", "[1]", "app-id"]` (`document::at`); changing an included file's array writes
  the file's own copy (`Config::array_mut`).
- **Text:** through `tr`, `tr_with` or `tr_later`, whole sentences (but where a language puts its
  own word between pieces, as a list's separator, which a `// Translators:` comment above its
  statement explains: the template carries it as `#.`, and a note on no marked text fails; the
  extraction is Pila's `src/i18n/extract.rs`, and the choice of a catalog and its reading are
  Pila's `src/i18n/locale.rs`, both included with `#[path]`: `package-settings.nix` builds from
  the latter too); the model's texts (key labels, actions) are listed
  by the template test. `PILA_UPDATE_POT=1 cargo test --manifest-path settings/Cargo.toml -p
  pila-settings i18n` writes `settings/po/pila-settings.pot`; its `es.po` and `zh_CN.po` must
  translate every text (a test fails otherwise), in the terms of Pila's own catalogs.
- **Version and packages:** its version is Pila's (`tests/packaging.rs`). Its files are
  `scripts/install-paths`' `settings_files`, a package of its own in each format (the `release`
  skill).
