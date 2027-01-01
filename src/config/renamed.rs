//! The config keys and actions Pila renamed and still reads by their old
//! names (a key by serde's `alias`, which `config::tests` checks against this
//! list; an action by `renamed_action`); a file using one gets a warning
//! (`config::old_names`, `Config::from_file`). Pila Settings takes this file
//! with `#[path]`: it reads an old name and writes the new one in its place.

/// Each renamed key: the table or array of tables it's in, its name, its
/// old name.
pub const RENAMED: &[(&str, &str, &str)] = &[
    ("colors", "text", "icon"),
    ("colors", "text-inactive", "icon-inactive"),
    ("animations", "slowness", "speed"),
    ("cursor", "hide-after-inactive", "hide-after-inactive-ms"),
    ("window-rule", "open-size", "size"),
    ("window-rule", "open-position", "position"),
    ("window-rule", "open-always-on-top", "always-on-top"),
    ("window-rule", "open-on-all-workspaces", "all-workspaces"),
];

/// Each renamed action that takes an argument: its name, its old name.
const RENAMED_ACTIONS: &[(&str, &str)] = &[("snap-toward", "snap")];

/// `action` (`"snap left"`) by its new name (`"snap-toward left"`), if it's
/// written by an old one.
pub fn renamed_action(action: &str) -> Option<String> {
    let (word, argument) = action.trim().split_once(' ')?;
    let (name, _) = RENAMED_ACTIONS.iter().find(|(_, old)| *old == word)?;
    Some(format!("{name} {argument}"))
}
