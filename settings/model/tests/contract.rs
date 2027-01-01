//! pila-settings against Pila itself: `pila --check-config` (`$PILA_BIN`,
//! else the compositor's debug build: `cargo build` it at the repository's
//! root first) knows every key and action the app does, takes every value
//! the app offers and refuses one step past it. A key or action added to
//! Pila, or a range changed, fails here until the app has it.

// A failed test is meant to panic, its helpers too.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

use pila_settings_model::{
    actions,
    document::{self, at, Config, EXAMPLE},
    save::{self, SaveError},
    schema::{self, Kind, Table},
};
use toml_edit::Value;

mod common;

use common::pila;

fn scratch() -> PathBuf {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "contract-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Whether Pila takes a config of `text`, and what it says.
fn check(text: &str) -> (bool, String) {
    let dir = scratch();
    let path = dir.join("config.toml");
    std::fs::write(&path, text).unwrap();
    let out = Command::new(pila())
        .args(["--check-config", "--config"])
        .arg(&path)
        .env_remove("PILA_MOD")
        .env_remove("PILA_TERMINAL")
        .env_remove("PILA_LAUNCHER")
        .output()
        .expect("run pila --check-config");
    std::fs::remove_dir_all(&dir).ok();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// What a table needs to be one: its header and the keys it can't go
/// without.
fn header(table: &Table) -> String {
    match table.name {
        "" => String::new(),
        "output" => "[[output]]\nname = \"X\"\n".into(),
        "capture-rule" => {
            "[[capture-rule]]\nexecutable = \"/usr/bin/grim\"\naccess = \"allow\"\n".into()
        }
        name if table.array => format!("[[{name}]]\n"),
        name => format!("[{name}]\n"),
    }
}

/// A config with `key = value` in `table`; one set by `header` is replaced.
fn with_value(table: &Table, key: &str, value: &str) -> String {
    let header: String = header(table)
        .lines()
        .filter(|line| !line.starts_with(&format!("{key} =")))
        .map(|line| format!("{line}\n"))
        .collect();
    format!("{header}{key} = {value}\n")
}

/// The keys Pila takes in `table`, from what it says of one it doesn't.
fn known_keys(table: &Table) -> BTreeSet<String> {
    let (passed, said) = check(&format!("{}zzz-not-a-key = 1\n", header(table)));
    assert!(!passed, "[{}]: an unknown key passed", table.name);
    let expected = said
        .split_once("expected")
        .unwrap_or_else(|| panic!("[{}]: no list of keys in {said:?}", table.name))
        .1;
    expected
        .lines()
        .next()
        .unwrap_or_default()
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// Old names of renamed keys count as known: they're `document::RENAMED`'s.
#[test]
fn each_table_has_every_key_pila_takes_shown_or_left_to_the_file() {
    for table in schema::TABLES {
        let known = known_keys(table);
        let app: BTreeSet<String> = table
            .keys
            .iter()
            .map(|k| k.name)
            .chain(table.hidden.iter().map(|(name, _)| *name))
            .chain(
                document::RENAMED
                    .iter()
                    .filter(|(name, _, _)| *name == table.name)
                    .map(|(_, _, old)| *old),
            )
            .map(str::to_string)
            .collect();
        assert_eq!(
            app, known,
            "[{}]: the app's keys (left) aren't Pila's (right)",
            table.name
        );
    }
}

/// Whether `text` has a line setting `key`.
fn has_key(text: &str, key: &str) -> bool {
    text.lines()
        .any(|line| line.starts_with(&format!("{key} =")))
}

/// Each key Pila renamed: it still takes the old name, and the app, which
/// reads it, writes the new one in its place, which Pila takes too.
#[test]
fn renamed_keys_are_read_by_their_old_names_and_changed_to_the_new() {
    let every_key = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/every-key.toml"),
    )
    .unwrap();
    let every_key = Config::from_text(Path::new("/x/config.toml"), &every_key).unwrap();
    for (name, key, old) in document::RENAMED {
        // A table renamed whole: the test below.
        if name.is_empty() {
            continue;
        }
        let table = schema::TABLES.iter().find(|t| t.name == *name).unwrap();
        // In an array, the first of its tables that sets it.
        let places: Vec<String> = (0..50).map(at).collect();
        let path: Vec<&str> = match table.array {
            true => places
                .iter()
                .map(|place| vec![*name, place, key])
                .find(|path| every_key.value(path).0.is_some())
                .unwrap(),
            false => vec![name, key],
        };
        let value = every_key.value(&path).0.unwrap().to_string();
        let text = with_value(table, old, value.trim());
        assert!(check(&text).0, "{name}: Pila refuses the old {old}");
        let mut config = Config::from_text(Path::new("/x/config.toml"), &text).unwrap();
        // The one table of `text`'s array.
        let first = at(0);
        let path: Vec<&str> = match table.array {
            true => vec![name, &first, key],
            false => path,
        };
        assert_eq!(
            config.value(&path).0.map(Value::to_string),
            Some(value.clone())
        );
        config.set(&path, value.trim().parse::<Value>().unwrap());
        assert!(!has_key(&config.text(), old), "{}", config.text());
        assert!(check(&config.text()).0, "{name}: {}", config.text());
        config.reset(&path);
        assert!(!has_key(&config.text(), old), "{}", config.text());
    }
}

/// Each table Pila renamed: it takes the old name, and the app, which reads
/// it, writes the new one in its place once something in it changes.
#[test]
fn renamed_tables_are_read_by_their_old_names_and_changed_to_the_new() {
    for (_, name, old) in document::RENAMED.iter().filter(|r| r.0.is_empty()) {
        let table = schema::TABLES.iter().find(|t| t.name == *name).unwrap();
        let (key, value) = match table.array {
            true => ("executable", "\"/usr/bin/a\""),
            false => ("enforce", "true"),
        };
        let text = with_value(table, key, value).replace(*name, old);
        assert!(text.contains(&format!("[{old}]")), "{text}");
        assert!(check(&text).0, "Pila refuses the old {old}: {text}");
        let mut config = Config::from_text(Path::new("/x/config.toml"), &text).unwrap();
        let first = at(0);
        let path: Vec<&str> = match table.array {
            true => vec![name, &first, key],
            false => vec![name, key],
        };
        let read = config.value(&path).0.map(Value::to_string);
        assert_eq!(read.as_deref().map(str::trim), Some(value));
        assert_eq!(config.text(), text, "only read");
        config.set(&path, value.parse::<Value>().unwrap());
        assert_eq!(config.text(), with_value(table, key, value));
        assert!(check(&config.text()).0, "{}", config.text());
    }
}

#[test]
fn each_table_of_the_example_is_known() {
    for line in EXAMPLE.lines() {
        let line = line.trim_start_matches(['#', ' ']);
        let Some(name) = line
            .strip_prefix('[')
            .and_then(|l| l.split(']').next())
            .map(|n| n.trim_matches(['[', ']']))
            .filter(|n| {
                !n.is_empty()
                    && n.chars()
                        .all(|c| c.is_ascii_lowercase() || c == '.' || c == '-')
            })
        else {
            continue;
        };
        assert!(
            schema::table(name).is_some() || schema::UNLISTED_TABLES.contains(&name),
            "config.example.toml has [{name}], which the app doesn't know"
        );
    }
}

/// A value a text key takes, as a user would write it.
fn text_sample(table: &str, key: &str) -> &'static str {
    match (table, key) {
        ("keyboard", "layout") => "\"us,de\"",
        ("keyboard", "variant") => "\",nodeadkeys\"",
        ("keyboard", "model") => "\"pc105\"",
        ("keyboard", "options") => "\"caps:escape\"",
        ("cursor", "theme") => "\"Adwaita\"",
        ("output", "name") => "\"DP-1\"",
        ("output", "mode") => "\"1920x1080@60\"",
        ("capture-rule", "executable") => "\"/usr/bin/*\"",
        ("window-rule", "open-on-output") => "\"DP-1\"",
        _ => "\"some-*\"",
    }
}

/// Values the app may write for a key, and values one step past them.
fn values(table: &str, key: &str, kind: Kind) -> (Vec<String>, Vec<String>) {
    let s = |v: &[&str]| v.iter().map(|v| v.to_string()).collect::<Vec<_>>();
    match kind {
        Kind::Bool => (s(&["true", "false"]), s(&["1"])),
        Kind::Int { min, max } => (
            vec![min.to_string(), max.to_string()],
            vec![(min - 1).to_string(), (max + 1).to_string()],
        ),
        Kind::Float {
            min,
            max,
            above_min,
        } => {
            let mut ok = vec![format!("{max:?}"), format!("{:?}", min + 0.01)];
            let mut bad = vec![format!("{:?}", max + 0.01), format!("{:?}", min - 0.01)];
            if above_min {
                bad.push(format!("{min:?}"));
            } else {
                ok.push(format!("{min:?}"));
            }
            (ok, bad)
        }
        Kind::Choice(words) => (
            words.iter().map(|w| format!("\"{w}\"")).collect(),
            s(&["\"zzz\""]),
        ),
        Kind::Color { alpha } => {
            let (mut ok, mut bad) = (s(&["\"#123abc\""]), s(&["\"#12345\"", "\"red\""]));
            if alpha {
                ok.push("\"#123abc80\"".into());
            } else {
                bad.push("\"#123abc80\"".into());
            }
            (ok, bad)
        }
        Kind::Text => (vec![text_sample(table, key).to_string()], vec![]),
        Kind::Pair { min, max } => (
            vec![format!("[{min}, {min}]"), format!("[{max}, {max}]")],
            vec![
                format!("[{}, {min}]", min - 1),
                format!("[{max}, {}]", max + 1),
            ],
        ),
        Kind::Animation => (
            s(&["true", "false", "1", "1000"]),
            s(&["0", "1001", "\"fast\""]),
        ),
        // The example's 4 workspaces.
        Kind::Workspace => (s(&["1", "4"]), s(&["0", "5"])),
        Kind::ButtonLayout => (
            s(&["\":minimize,maximize,close\"", "\"close:\"", "\":\""]),
            s(&["\"close:close\"", "\"zzz:\""]),
        ),
    }
}

#[test]
fn pila_takes_every_value_the_app_offers_and_refuses_one_past_it() {
    let mut wrong = Vec::new();
    for table in schema::TABLES {
        for key in table.keys {
            let (ok, bad) = values(table.name, key.name, key.kind);
            for value in ok {
                let text = with_value(table, key.name, &value);
                let (passed, said) = check(&text);
                if !passed {
                    wrong.push(format!("refused {text:?}: {said}"));
                }
            }
            for value in bad {
                let text = with_value(table, key.name, &value);
                if check(&text).0 {
                    wrong.push(format!("took {text:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_actions_are_pilas() {
    let (passed, said) = check("[bindings]\n\"Mod+X\" = \"not-an-action\"\n");
    assert!(!passed);
    let list = said
        .split_once(" (")
        .and_then(|(_, list)| list.trim_end().strip_suffix(" or none)"))
        .unwrap_or_else(|| panic!("no list of actions in {said:?}"));
    let pilas: BTreeSet<String> = list.split(", ").map(str::to_string).collect();
    let apps: BTreeSet<String> = actions::NAMED
        .iter()
        .map(|name| name.to_string())
        .chain(
            actions::WITH_ARGUMENT
                .iter()
                .map(|a| format!("{} {}", a.name, a.argument)),
        )
        .collect();
    assert_eq!(
        apps, pilas,
        "the app's actions (left) aren't Pila's (right)"
    );
    let (passed, said) = check(&format!("[bindings]\n\"Mod+X\" = \"{}\"\n", actions::NONE));
    assert!(passed, "{said}");
    // Every choice the lists offer, as a binding and as a gesture.
    let mut text = String::from("default-bindings = false\n[bindings]\n");
    for (i, (action, _)) in actions::CHOICES.iter().enumerate() {
        text.push_str(&format!("\"Mod+F{}\" = \"{action}\"\n", i % 35 + 1));
        if i % 35 == 34 {
            let (passed, said) = check(&text);
            assert!(passed, "{said}");
            text = String::from("default-bindings = false\n[bindings]\n");
        }
    }
    let (passed, said) = check(&text);
    assert!(passed, "{said}");
    for (action, _) in actions::CHOICES {
        let (passed, said) = check(&format!("[gestures]\n\"swipe-3-up\" = \"{action}\"\n"));
        assert!(passed, "{action}: {said}");
    }
}

/// The example and its every key read back through the app's document and
/// written unchanged: what it doesn't touch, it keeps byte for byte.
#[test]
fn a_config_read_and_written_untouched_is_the_same() {
    let every_key = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/every-key.toml"),
    )
    .unwrap();
    for text in [EXAMPLE, &every_key] {
        let config = Config::from_text(Path::new("/x/config.toml"), text).unwrap();
        assert_eq!(config.text(), text);
    }
}

/// Each key set to its default and taken out again: Pila takes the file
/// each way.
#[test]
fn a_key_set_to_its_default_then_reset_still_checks() {
    let mut config = Config::from_text(Path::new("/x/config.toml"), "").unwrap();
    for table in schema::TABLES.iter().filter(|t| !t.array) {
        for key in table.keys {
            let mut path = table.path();
            path.push(key.name);
            if let Some(default) = Config::default_value(&path) {
                config.set(&path, default.clone());
            }
        }
    }
    let (passed, said) = check(&config.text());
    assert!(passed, "{said}\n{}", config.text());
    for table in schema::TABLES.iter().filter(|t| !t.array) {
        for key in table.keys {
            let mut path = table.path();
            path.push(key.name);
            config.reset(&path);
        }
    }
    assert_eq!(config.text().trim(), "");
}

#[test]
fn a_saved_config_is_checked_first_and_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch();
    let path = dir.join("config.toml");
    std::fs::write(&path, "gaps = 1\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let checked = save::save(&path, "gaps = 2\n", &pila()).unwrap();
    assert!(checked.warnings.is_empty(), "{checked:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "gaps = 2\n");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    // Refused: the file stays, and the error names it, not the copy checked.
    let err = save::save(&path, "gaps = 999\n", &pila()).unwrap_err();
    let SaveError::Invalid(why) = &err else {
        panic!("{err:?}");
    };
    assert!(why.contains("gaps"), "{why}");
    assert!(!why.contains(".pila-settings-"), "{why}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "gaps = 2\n");
    // Nothing left beside it.
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "{left:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_saved_config_that_is_a_link_stays_one() {
    let dir = scratch();
    let dotfiles = dir.join("dotfiles");
    std::fs::create_dir_all(&dotfiles).unwrap();
    let target = dotfiles.join("pila.toml");
    std::fs::write(&target, "gaps = 1\n").unwrap();
    let config = dir.join("config").join("config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &config).unwrap();
    save::save(&config, "gaps = 3\n", &pila()).unwrap();
    assert!(std::fs::symlink_metadata(&config)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "gaps = 3\n");
    let left = |d: &Path| std::fs::read_dir(d).unwrap().count();
    assert_eq!((left(&dotfiles), left(config.parent().unwrap())), (1, 1));
    std::fs::remove_dir_all(&dir).ok();
}

/// Relative includes resolve in the config's directory when it's checked,
/// as Pila reads it; a warning comes back.
#[test]
fn a_saved_config_is_checked_with_its_includes() {
    let dir = scratch();
    std::fs::write(dir.join("colors.toml"), "[colors]\nbar = \"#zzz\"\n").unwrap();
    let path = dir.join("config.toml");
    // The bad value is only in the included file: found, so it was read.
    let err = save::check(&path, "include = [\"colors.toml\"]\n", &pila()).unwrap_err();
    assert!(err.to_string().contains("colors.bar"), "{err}");
    std::fs::write(dir.join("colors.toml"), "[colors]\nbar = \"#000000\"\n").unwrap();
    let checked = save::check(
        &path,
        "include = [\"colors.toml\"]\n[colors]\nbar = \"#111111\"\n",
        &pila(),
    )
    .unwrap();
    assert_eq!(checked.warnings.len(), 1, "{checked:?}");
    assert!(!path.exists());
    std::fs::remove_dir_all(&dir).ok();
}

/// Rules from an included file, changed and removed in the app: the
/// config file gets its own copy, which Pila takes and applies instead
/// (no rule left is `window-rule = []`, not the included file's again).
#[test]
fn rules_changed_from_an_included_file_are_the_files_own() {
    let dir = scratch();
    std::fs::write(
        dir.join("rules.toml"),
        "[[window-rule]]\napp-id = \"foot\"\nopen-maximized = true\n\n\
         [[window-rule]]\napp-id = \"mpv\"\n",
    )
    .unwrap();
    let path = dir.join("config.toml");
    let text = "include = [\"rules.toml\"]\n";
    std::fs::write(&path, text).unwrap();
    let mut config = Config::open(&path).unwrap();
    assert_eq!(config.array("window-rule").0.len(), 2);
    config.set(&["window-rule", &at(1), "open-always-on-top"], true);
    config.remove_from_array("window-rule", 0);
    let (rules, _) = config.array("window-rule");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].get("app-id").and_then(|v| v.as_str()), Some("mpv"));
    let checked = save::check(&path, &config.text(), &pila()).unwrap();
    // Pila says the included rules are overridden: what the app shows.
    assert!(
        checked.warnings.iter().any(|w| w.contains("window-rule")),
        "{checked:?}"
    );
    config.remove_from_array("window-rule", 0);
    assert!(config.array("window-rule").0.is_empty());
    assert!(
        config.text().contains("window-rule = []"),
        "{}",
        config.text()
    );
    save::check(&path, &config.text(), &pila()).unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

/// Every layout and variant the app offers (the system's evdev.xml), and
/// every option of the groups it offers a choice in, makes a keymap Pila
/// takes: in fours, as a keymap holds four layouts.
#[test]
fn pila_takes_every_layout_variant_and_option_offered() {
    use pila_settings_model::{keyboard, xkb};
    let Ok(registry) = xkb::registry() else {
        eprintln!("no evdev.xml here: skipped");
        return;
    };
    let mut pairs: Vec<(String, String)> = Vec::new();
    for layout in &registry.layouts {
        pairs.push((layout.name.clone(), String::new()));
        for variant in &layout.variants {
            pairs.push((layout.name.clone(), variant.name.clone()));
        }
    }
    let mut refused = Vec::new();
    for chunk in pairs.chunks(keyboard::MAX_LAYOUTS) {
        let layouts: Vec<keyboard::Layout> = chunk
            .iter()
            .map(|(layout, variant)| keyboard::Layout {
                layout: layout.clone(),
                variant: variant.clone(),
            })
            .collect();
        let (layout, variant) = keyboard::join(&layouts);
        let mut text = format!("[keyboard]\nlayout = \"{}\"\n", layout.unwrap_or_default());
        if let Some(variant) = variant {
            text.push_str(&format!("variant = \"{variant}\"\n"));
        }
        let (passed, said) = check(&text);
        if !passed {
            refused.push(format!("{chunk:?}: {said}"));
        }
    }
    for group in keyboard::SHOWN_OPTION_GROUPS {
        let Some(group) = registry.option_group(group) else {
            refused.push(format!("evdev.xml has no option group {group}"));
            continue;
        };
        for option in &group.options {
            let (passed, said) = check(&format!("[keyboard]\noptions = \"{}\"\n", option.name));
            if !passed {
                refused.push(format!("{}: {said}", option.name));
            }
        }
    }
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

/// Two spellings of a combo in the file, for different actions: Pila says
/// they're the same keys exactly when the app takes them for the same
/// (`bindings::same_keys`), which decides what a change replaces.
#[test]
fn the_app_takes_the_same_combos_for_the_same_keys_as_pila() {
    use pila_settings_model::bindings::same_keys;
    let pairs = [
        ("Mod+Shift+Q", "shift+super+q"),
        ("Mod", "Super"),
        ("Mod+Q", "Alt+Q"),
        ("Control+Q", "Ctrl+Q"),
        ("Logo+Q", "Win+Q"),
        ("Mod+Page_Down", "Mod+page_down"),
        ("Mod+WheelScrollDown", "super+wheelscrolldown"),
        ("Alt", "Alt+Alt_L"),
        ("Alt", "Alt+Alt_R"),
        ("Alt", "Alt+Meta_L"),
        ("Alt", "Alt+Meta_R"),
        ("Super", "Super+Super_R"),
        ("Ctrl", "Ctrl+Control_R"),
        ("Ctrl+Shift+A", "Ctrl+A"),
    ];
    for mod_key in ["super", "alt"] {
        for (a, b) in pairs {
            let text = format!(
                "mod = \"{mod_key}\"\n[bindings]\n\"{a}\" = \"close\"\n\"{b}\" = \"minimize\"\n"
            );
            let (passed, said) = check(&text);
            assert!(passed, "{text}{said}");
            let pila_says_same = said.contains("are the same keys");
            assert_eq!(
                same_keys(a, mod_key) == same_keys(b, mod_key),
                pila_says_same,
                "{a} and {b} with mod {mod_key}: {said}"
            );
        }
    }
}
