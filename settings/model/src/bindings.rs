//! `[bindings]` and `[gestures]`: the ones in effect, as Pila merges them
//! (`Config::read` in the compositor: the defaults unless `default-bindings`
//! is off, with `Mod+1..N` for the workspaces; then the files', a combo
//! replacing the same keys however written, `none` taking one out), and
//! the changes the app makes to them, in the config file alone.

use toml_edit::{InlineTable, Item, TableLike, Value};

use crate::{
    actions,
    document::{renamed_action, Config, Source},
};

pub const BINDINGS: &str = "bindings";
pub const GESTURES: &str = "gestures";

/// The modifiers a combo may name, as Pila reads them (any case).
const MODIFIERS: &[&str] = &["super", "ctrl", "alt", "shift"];

/// A binding or gesture in effect, or a default one the files take out.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    /// As written: `"Mod+Shift+Q"`, `"swipe-3-up"`.
    pub combo: String,
    pub action: String,
    pub repeat: bool,
    pub allow_when_locked: bool,
    /// Where it comes from (`Default` for the workspaces' digits too).
    pub source: Source,
}

/// The bindings, or the gestures, as Pila has them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Effective {
    pub bound: Vec<Binding>,
    /// Default ones a file takes out (`"none"`): what they'd run.
    pub off: Vec<Binding>,
}

/// The modifier `Mod` is: the config's `mod` by its name (`win` and `logo`
/// are Super, `control` Ctrl, as Pila takes them), else Super (Pila's
/// default on a TTY; nested, it's Alt).
pub fn mod_key(config: &Config) -> String {
    let written = config
        .value(&["mod"])
        .0
        .and_then(Value::as_str)
        .unwrap_or("super")
        .to_ascii_lowercase();
    modifier(&written, "super").unwrap_or(written)
}

/// The modifier `part` of a combo names, as Pila takes it (`Mod` as
/// `mod_key`, `win` and `logo` as Super, `control` as Ctrl), whatever its
/// case; `None` for what isn't one.
pub fn modifier(part: &str, mod_key: &str) -> Option<String> {
    match part.to_ascii_lowercase().as_str() {
        "mod" => Some(mod_key.to_string()),
        "control" => Some("ctrl".into()),
        "logo" | "win" => Some("super".into()),
        name if MODIFIERS.contains(&name) => Some(name.to_string()),
        _ => None,
    }
}

/// Canonical tap keysym for a tappable modifier (`super`, `alt`, `ctrl`;
/// `Shift` cannot be tapped alone).
fn tap_modifier_sym(modifier: &str) -> Option<&'static str> {
    match modifier {
        "super" => Some("super_l"),
        "alt" => Some("alt_l"),
        "ctrl" => Some("control_l"),
        _ => None,
    }
}

/// The modifier and canonical tap keysym for a modifier keysym, matching
/// Pila's `tap_modifier`.
fn tap_key(key: &str) -> Option<(&'static str, &'static str)> {
    match key {
        "super_l" | "super_r" => Some(("super", "super_l")),
        "alt_l" | "alt_r" | "meta_l" | "meta_r" => Some(("alt", "alt_l")),
        "control_l" | "control_r" => Some(("ctrl", "control_l")),
        _ => None,
    }
}

/// Whether `combo` is a modifier tapped alone (`Mod`, `Alt`, `Alt+Alt_R`),
/// which has no key to repeat.
pub fn is_tap(combo: &str, mod_key: &str) -> bool {
    same_keys(combo, mod_key).is_some_and(|(mods, key)| {
        tap_key(&key).is_some_and(|(tapped, _)| mods.as_slice() == [tapped])
    })
}

/// What makes two combos the same keys, whatever their spelling: their
/// modifiers (`Mod` as `mod_key`) and their key, in lowercase. `None` for
/// what isn't a combo. A gesture is its name.
pub fn same_keys(combo: &str, mod_key: &str) -> Option<(Vec<String>, String)> {
    let mut parts: Vec<String> = combo
        .split('+')
        .map(|p| p.trim().to_ascii_lowercase())
        .collect();
    let key = parts.pop().filter(|k| !k.is_empty())?;
    let modifier = |part: &str| modifier(part, mod_key);
    let mut mods = parts
        .iter()
        .map(|p| modifier(p))
        .collect::<Option<Vec<_>>>()?;
    mods.sort();
    mods.dedup();
    // A tappable modifier alone is a tap of it: its canonical left key, with
    // itself held; right-side/Meta spellings with only that modifier held
    // (`Mod+Super_R`, `Alt+Alt_R`, `Alt+Meta_L`, `Alt+Meta_R`,
    // `Ctrl+Control_R`) are the same tap (`KeyCombo::parse`).
    let key = if mods.is_empty() {
        if let Some((tapped, sym)) =
            modifier(&key).and_then(|m| tap_modifier_sym(&m).map(|s| (m, s)))
        {
            mods.push(tapped);
            sym.to_string()
        } else {
            key
        }
    } else if let Some((tapped, sym)) = tap_key(&key) {
        if mods.as_slice() == [tapped] {
            sym.to_string()
        } else {
            key
        }
    } else {
        key
    };
    Some((mods, key))
}

/// Whether `a` and `b` represent the same binding combo: compared by
/// canonical `same_keys` when both parse, else only by exact string equality
/// so distinct unparseable combos never collapse onto one another.
pub fn same_combo(a: &str, b: &str, mod_key: &str) -> bool {
    match (same_keys(a, mod_key), same_keys(b, mod_key)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

/// A binding's value: its action alone, or a table with the rest. An
/// action by its old name is read by its new one (`renamed_action`), which
/// a change writes.
fn read(item: &Item) -> Option<(String, bool, bool)> {
    let action = |text: &str| {
        let text = text.trim();
        renamed_action(text).unwrap_or_else(|| text.to_string())
    };
    if let Some(text) = item.as_str() {
        return Some((action(text), false, false));
    }
    let table = item.as_table_like()?;
    let text = table.get("action")?.as_str()?;
    let flag = |key: &str| table.get(key).and_then(Item::as_bool).unwrap_or(false);
    Some((action(text), flag("repeat"), flag("allow-when-locked")))
}

/// What `table` (`BINDINGS`, `GESTURES`) has in effect.
pub fn effective(config: &Config, table: &str) -> Effective {
    let mod_key = mod_key(config);
    let with_defaults = config
        .value(&["default-bindings"])
        .0
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mut layers = config.layers(&[table]);
    let mut entries: Vec<(String, Item, Source, bool)> = Vec::new();
    if layers
        .first()
        .is_some_and(|(source, _)| *source == Source::Default)
    {
        let (_, defaults) = layers.remove(0);
        if with_defaults {
            for (combo, item) in defaults.iter() {
                entries.push((combo.to_string(), item.clone(), Source::Default, false));
            }
            if table == BINDINGS {
                let workspaces = config
                    .value(&["workspaces"])
                    .0
                    .and_then(Value::as_integer)
                    .unwrap_or(4)
                    .clamp(0, 9);
                for n in 1..=workspaces {
                    for (combo, action) in [
                        (format!("Mod+{n}"), format!("workspace {n}")),
                        (format!("Mod+Shift+{n}"), format!("move-to-workspace {n}")),
                    ] {
                        entries.push((combo, toml_edit::value(action), Source::Default, false));
                    }
                }
            }
        }
    }
    // The files' tables merge key by key, the last file's winning.
    let mut user: Vec<(String, Item, Source)> = Vec::new();
    for (source, file) in layers {
        for (combo, item) in file.iter() {
            user.retain(|(c, _, _)| c != combo);
            user.push((combo.to_string(), item.clone(), source.clone()));
        }
    }
    entries.extend(user.into_iter().map(|(c, i, s)| (c, i, s, true)));

    let mut effective = Effective::default();
    for (combo, item, source, own) in entries {
        let Some((action, repeat, allow_when_locked)) = read(&item) else {
            continue;
        };
        let same = |b: &Binding| same_combo(&b.combo, &combo, &mod_key);
        let replaced: Vec<Binding> = effective
            .bound
            .iter()
            .filter(|b| same(b))
            .cloned()
            .collect();
        effective.bound.retain(|b| !same(b));
        if action == actions::NONE {
            if own {
                effective
                    .off
                    .extend(replaced.into_iter().filter(|b| b.source == Source::Default));
            }
            continue;
        }
        effective.off.retain(|b| !same(b));
        effective.bound.push(Binding {
            combo,
            action,
            repeat,
            allow_when_locked,
            source,
        });
    }
    effective
}

/// A change to the bindings or the gestures, made in the config file.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Bind `combo`, in place of whatever has the same keys.
    Set {
        table: String,
        combo: String,
        action: String,
        repeat: bool,
        allow_when_locked: bool,
    },
    /// `combo` runs nothing: the file's entry goes, and `"none"` is
    /// written if a default or an included file would still bind it.
    Remove { table: String, combo: String },
    /// A default taken out comes back: the file's entry goes.
    Restore { table: String, combo: String },
}

/// `change`, or the binding's line taken out when that's what it comes to:
/// tried on a copy of `config`, its `default-bindings`, includes and
/// workspaces with it, taking the line out must bind the combo to exactly
/// what `change` sets.
pub fn set_or_restore(config: &Config, change: Change) -> Change {
    let Change::Set {
        table,
        combo,
        action,
        repeat,
        allow_when_locked,
    } = &change
    else {
        return change;
    };
    let restore = Change::Restore {
        table: table.clone(),
        combo: combo.clone(),
    };
    let mut tried = config.clone();
    restore.apply(&mut tried);
    let mod_key = mod_key(&tried);
    let gives_it = effective(&tried, table).bound.into_iter().any(|b| {
        same_combo(&b.combo, combo, &mod_key)
            && crate::actions::normal(action) == crate::actions::normal(&b.action)
            && *repeat == b.repeat
            && *allow_when_locked == b.allow_when_locked
    });
    if gives_it {
        restore
    } else {
        change
    }
}

impl Change {
    /// The table it changes: `bindings` or `gestures`.
    pub fn table(&self) -> &str {
        match self {
            Change::Set { table, .. }
            | Change::Remove { table, .. }
            | Change::Restore { table, .. } => table,
        }
    }

    pub fn apply(&self, config: &mut Config) {
        match self {
            Change::Set {
                table,
                combo,
                action,
                repeat,
                allow_when_locked,
            } => {
                let value = if *repeat || *allow_when_locked {
                    let mut inline = InlineTable::new();
                    inline.insert("action", action.as_str().into());
                    if *repeat {
                        inline.insert("repeat", true.into());
                    }
                    if *allow_when_locked {
                        inline.insert("allow-when-locked", true.into());
                    }
                    Value::InlineTable(inline)
                } else {
                    Value::from(action.as_str())
                };
                set_alone(config, table, combo, value);
            }
            Change::Remove { table, combo } => {
                let mut without = config.clone();
                take_out(&mut without, table, combo);
                if bound(&without, table, combo) {
                    set_alone(config, table, combo, actions::NONE.into());
                } else {
                    *config = without;
                }
            }
            Change::Restore { table, combo } => take_out(config, table, combo),
        }
    }
}

/// Whether `combo`'s keys run something.
fn bound(config: &Config, table: &str, combo: &str) -> bool {
    let mod_key = mod_key(config);
    effective(config, table)
        .bound
        .iter()
        .any(|b| same_combo(&b.combo, combo, &mod_key))
}

/// Set `combo` in the config file, on its own line if it has one, and take
/// out the entries that write its keys another way.
fn set_alone(config: &mut Config, table: &str, combo: &str, value: Value) {
    for other in own_entries(config, table, combo) {
        if other != combo {
            config.reset(&[table, &other]);
        }
    }
    config.set(&[table, combo], value);
}

/// Take the config file's entries for `combo`'s keys out, however written.
fn take_out(config: &mut Config, table: &str, combo: &str) {
    for own in own_entries(config, table, combo) {
        config.reset(&[table, &own]);
    }
}

/// The config file's entries for `combo`'s keys, as written.
fn own_entries(config: &Config, table: &str, combo: &str) -> Vec<String> {
    let mod_key = mod_key(config);
    config
        .layers(&[table])
        .into_iter()
        .filter(|(source, _)| *source == Source::File)
        .flat_map(|(_, file): (Source, &dyn TableLike)| {
            file.iter().map(|(c, _)| c.to_string()).collect::<Vec<_>>()
        })
        .filter(|c| same_combo(c, combo, &mod_key))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn config(text: &str) -> Config {
        Config::from_text(Path::new("/nonexistent/config.toml"), text).unwrap()
    }

    fn find<'a>(e: &'a Effective, combo: &str) -> Option<&'a Binding> {
        e.bound.iter().find(|b| b.combo == combo)
    }

    fn set(combo: &str, action: &str) -> Change {
        Change::Set {
            table: "bindings".into(),
            combo: combo.into(),
            action: action.into(),
            repeat: false,
            allow_when_locked: false,
        }
    }

    /// A shortcut set to what it would be with its line taken out is that
    /// line taken out; else it's written, whatever the defaults alone have:
    /// with `default-bindings = false`, or an included file binding it.
    #[test]
    fn a_shortcut_set_back_is_restored_only_if_that_gives_it() {
        let restore = Change::Restore {
            table: "bindings".into(),
            combo: "Mod+Return".into(),
        };
        let plain = config("[bindings]\n\"Mod+Return\" = \"spawn foot\"\n");
        assert_eq!(
            set_or_restore(&plain, set("Mod+Return", "terminal")),
            restore
        );
        let no_defaults = config("default-bindings = false\n");
        assert_eq!(
            set_or_restore(&no_defaults, set("Mod+Return", "terminal")),
            set("Mod+Return", "terminal")
        );
        let dir =
            std::env::temp_dir().join(format!("pila-settings-restore-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("keys.toml"),
            "[bindings]\n\"Mod+Return\" = \"spawn foot\"\n",
        )
        .unwrap();
        let included = Config::from_text(
            &dir.join("config.toml"),
            "include = [\"keys.toml\"]\n[bindings]\n\"Mod+Return\" = \"close\"\n",
        )
        .unwrap();
        assert_eq!(
            set_or_restore(&included, set("Mod+Return", "terminal")),
            set("Mod+Return", "terminal")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A shortcut changed or turned off keeps its line where it is and the
    /// comments around it; what wrote its keys another way goes.
    #[test]
    fn a_shortcut_changed_stays_on_its_line_with_its_comments() {
        let text = "[bindings]\n# Terminal\n\"Mod+Return\" = \"spawn foot\" # main\n\
                    # Browser\n\"Mod+B\" = \"spawn firefox\"\n";
        let mut c = config(text);
        set("Mod+Return", "spawn kitty").apply(&mut c);
        assert_eq!(c.text(), text.replace("spawn foot", "spawn kitty"));
        Change::Remove {
            table: "bindings".into(),
            combo: "Mod+Return".into(),
        }
        .apply(&mut c);
        assert_eq!(c.text(), text.replace("spawn foot", "none"));

        // The last of its table, with nothing after it.
        let text = "[bindings]\n# Browser\n\"Mod+B\" = \"spawn firefox\"\n";
        let mut c = config(text);
        set("Mod+B", "spawn chromium").apply(&mut c);
        assert_eq!(c.text(), text.replace("firefox", "chromium"));

        let mut c = config(
            "[bindings]\n\"Mod+B\" = \"spawn firefox\" # web\n\"Super+B\" = \"spawn foot\"\n",
        );
        set("Mod+B", "spawn chromium").apply(&mut c);
        assert_eq!(
            c.text(),
            "[bindings]\n\"Mod+B\" = \"spawn chromium\" # web\n"
        );
    }

    /// `mod`'s other spellings Pila takes are its names: `Mod+Q` and
    /// `Super+Q` are the same keys with `mod = "win"`.
    #[test]
    fn an_action_by_its_old_name_is_read_by_its_new_one() {
        let c = config("[bindings]\n\"Mod+H\" = { action = \"snap left\", repeat = true }\n");
        let bound = effective(&c, BINDINGS).bound;
        let h = bound.iter().find(|b| b.combo == "Mod+H").unwrap();
        assert_eq!(h.action, "snap-toward left");
        assert!(h.repeat);
        // What the default does: the line goes.
        let c = config("[bindings]\n\"Mod+Left\" = \"snap left\"\n");
        assert!(matches!(
            set_or_restore(&c, set("Mod+Left", "snap-toward left")),
            Change::Restore { .. }
        ));
    }

    #[test]
    fn mods_other_spellings_are_its_names() {
        for (written, name) in [("win", "super"), ("Logo", "super"), ("control", "ctrl")] {
            let key = mod_key(&config(&format!("mod = \"{written}\"\n")));
            assert_eq!(key, name, "{written}");
        }
        let key = mod_key(&config("mod = \"win\"\n"));
        assert_eq!(same_keys("Mod+Q", &key), same_keys("Super+Q", &key));
    }

    #[test]
    fn the_same_keys_however_written() {
        let keys = |c| same_keys(c, "super");
        assert_eq!(keys("Mod+Shift+Q"), keys("shift+super+q"));
        assert_eq!(keys("Mod"), keys("Super"));
        assert_eq!(keys("Mod"), keys("Mod+Super_L"));
        assert_eq!(keys("Mod"), keys("Mod+Super_R"));
        assert_eq!(keys("Alt"), keys("Alt+Alt_R"));
        assert_eq!(keys("Alt"), keys("Alt+Meta_L"));
        assert_eq!(keys("Alt"), keys("Alt+Meta_R"));
        assert_eq!(keys("Ctrl"), keys("Ctrl+Control_R"));
        assert_ne!(keys("Shift"), keys("Shift+Control_L"));
        assert_ne!(keys("Mod+Q"), keys("Alt+Q"));
        assert_eq!(same_keys("Mod+Q", "alt"), keys("Alt+Q"));
        assert_eq!(keys("Hyper+Q"), None);
        assert_eq!(keys("Mod+"), None);
    }

    #[test]
    fn a_modifier_alone_is_a_tap() {
        for combo in [
            "Mod",
            "alt",
            "Ctrl",
            " Super ",
            "Mod+Super_R",
            "Alt+Alt_R",
            "Alt+Meta_L",
            "Alt+Meta_R",
            "Ctrl+Control_R",
        ] {
            assert!(is_tap(combo, "super"), "{combo}");
        }
        for combo in ["Mod+Q", "Q", "Super_L", "Alt+Tab", "Shift"] {
            assert!(!is_tap(combo, "super"), "{combo}");
        }
    }

    #[test]
    fn invalid_combos_dont_collapse_and_padded_none_disables_default() {
        let mut c = config(
            "[bindings]\n\"Hyper+A\" = \"close\"\n\"Hyper+B\" = \"minimize\"\n\
             \"Mod+J\" = \" none \"\n",
        );
        let e = effective(&c, BINDINGS);
        assert!(find(&e, "Hyper+A").is_some(), "Hyper+A was clobbered");
        assert!(find(&e, "Hyper+B").is_some(), "Hyper+B missing");
        assert!(
            find(&e, "Mod+J").is_none(),
            "padded none didn't disable Mod+J"
        );
        assert!(
            e.off.iter().any(|b| b.combo == "Mod+J"),
            "Mod+J missing from off"
        );
        Change::Remove {
            table: BINDINGS.into(),
            combo: "Hyper+A".into(),
        }
        .apply(&mut c);
        let after = effective(&c, BINDINGS);
        assert!(find(&after, "Hyper+A").is_none());
        assert!(
            find(&after, "Hyper+B").is_some(),
            "removing Hyper+A wiped unrelated Hyper+B"
        );
    }

    #[test]
    fn the_defaults_with_the_files_on_top() {
        let c = config(
            "[bindings]\n\"Super+Return\" = \"spawn foot\"\n\"Mod+J\" = \"none\"\n\
             \"Mod+Shift+Return\" = { action = \"spawn kitty -e htop\", repeat = true }\n",
        );
        let e = effective(&c, BINDINGS);
        // The default for the same keys gone, the file's in its place.
        assert!(find(&e, "Mod+Return").is_none());
        let terminal = find(&e, "Super+Return").unwrap();
        assert_eq!(terminal.action, "spawn foot");
        assert_eq!(terminal.source, Source::File);
        assert!(find(&e, "Mod+Shift+Return").unwrap().repeat);
        assert_eq!(find(&e, "Mod+D").unwrap().source, Source::Default);
        assert_eq!(find(&e, "Mod+3").unwrap().action, "workspace 3");
        assert!(find(&e, "Mod+5").is_none());
        assert!(find(&e, "Mod+J").is_none());
        assert_eq!(e.off.len(), 1);
        assert_eq!(e.off[0].combo, "Mod+J");
        assert_eq!(e.off[0].action, "cycle-focus");
        let gestures = effective(&c, GESTURES);
        assert_eq!(
            gestures
                .bound
                .iter()
                .find(|g| g.combo == "swipe-4-up")
                .unwrap()
                .action,
            "overview open"
        );

        let none =
            config("default-bindings = false\nworkspaces = 2\n[bindings]\n\"Mod+X\" = \"close\"\n");
        let e = effective(&none, BINDINGS);
        assert_eq!(e.bound.len(), 1);
        assert!(effective(&none, GESTURES).bound.is_empty());
    }

    #[test]
    fn changes_go_in_the_file_and_take_out_what_had_the_same_keys() {
        let mut c = config("# Mine.\n\n[bindings]\n\"super+shift+return\" = \"spawn foot\"\n");
        Change::Set {
            table: BINDINGS.into(),
            combo: "Mod+Shift+Return".into(),
            action: "spawn kitty".into(),
            repeat: false,
            allow_when_locked: true,
        }
        .apply(&mut c);
        assert_eq!(
            c.text(),
            "# Mine.\n\n[bindings]\n\"Mod+Shift+Return\" = { action = \"spawn kitty\", allow-when-locked = true }\n"
        );
        // A default: "none" keeps it out.
        Change::Remove {
            table: BINDINGS.into(),
            combo: "Mod+D".into(),
        }
        .apply(&mut c);
        assert!(c.text().ends_with("\"Mod+D\" = \"none\"\n"), "{}", c.text());
        assert!(find(&effective(&c, BINDINGS), "Mod+D").is_none());
        Change::Restore {
            table: BINDINGS.into(),
            combo: "Mod+D".into(),
        }
        .apply(&mut c);
        assert_eq!(
            find(&effective(&c, BINDINGS), "Mod+D").unwrap().action,
            "launcher"
        );
        // The file's own: it just goes, and the table with it.
        Change::Remove {
            table: BINDINGS.into(),
            combo: "Super+Shift+Return".into(),
        }
        .apply(&mut c);
        assert_eq!(c.text(), "# Mine.\n");
    }
}
