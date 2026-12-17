//! The config keys Pila renamed and still reads by their old names (serde's
//! `alias` on each, which `config::tests` checks against this list); a file
//! using one gets a warning (`config::old_names`). Pila Settings takes this
//! file with `#[path]`: it reads an old name and writes the new one in its
//! place.

/// Each renamed key: the table or array of tables it's in, its name, its
/// old name.
pub const RENAMED: &[(&str, &str, &str)] = &[
    ("animations", "slowness", "speed"),
    ("cursor", "hide-after-inactive", "hide-after-inactive-ms"),
    ("window-rule", "open-size", "size"),
    ("window-rule", "open-position", "position"),
    ("window-rule", "open-always-on-top", "always-on-top"),
    ("window-rule", "open-on-all-workspaces", "all-workspaces"),
];
