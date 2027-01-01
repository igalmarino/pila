use super::*;
use crate::snap::{Direction, Side};

/// A fresh directory for a test's files, removed when it's done.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pila-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_default_file_is_the_example_and_its_directories_are_made() {
    let dir = TempDir::new("default-file");
    let path = dir.0.join("config/pila/config.toml");
    assert!(create_default_file(&path).unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), EXAMPLE);
}

#[test]
fn the_default_file_never_replaces_what_is_there() {
    let dir = TempDir::new("default-file-kept");
    let path = dir.0.join("config.toml");
    std::fs::write(&path, "mod = \"ctrl\"\n").unwrap();
    assert!(!create_default_file(&path).unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "mod = \"ctrl\"\n");

    // A dotfiles manager's link to a file that isn't there (yet).
    let link = dir.0.join("linked.toml");
    std::os::unix::fs::symlink(dir.0.join("dotfiles/pila.toml"), &link).unwrap();
    assert!(!create_default_file(&link).unwrap());
    assert!(!dir.0.join("dotfiles").exists());
}

#[test]
fn a_default_file_that_cant_be_written_is_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("default-file-ro");
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o555)).unwrap();
    // Root writes anyway: nothing to test then.
    if std::fs::write(dir.0.join("probe"), "").is_ok() {
        return;
    }
    assert!(create_default_file(&dir.0.join("pila/config.toml")).is_err());
}

/// `config.example.toml` lists every action (its comment above
/// `[bindings]`), so a new one can't be left out of it.
#[test]
fn every_action_is_in_the_example_config() {
    let example = EXAMPLE;
    let names = NAMED_ACTIONS
        .iter()
        .map(|(name, _)| *name)
        .chain(ACTIONS_WITH_ARGUMENT.iter().copied());
    for name in names {
        assert!(
            example.contains(name),
            "config.example.toml doesn't list {name:?}"
        );
    }
}

/// `config.example.toml` says which terminals Pila tries, in `TERMINALS`'
/// order.
#[test]
fn the_example_lists_the_terminals_in_order() {
    let comment = EXAMPLE.split("# Terminal launched by").nth(1).unwrap();
    let comment = comment.split("\n\n").next().unwrap();
    let mut rest = comment;
    for terminal in TERMINALS {
        let Some(at) = rest.find(&format!(" {terminal}")) else {
            panic!("config.example.toml doesn't list {terminal} in order: {comment}");
        };
        rest = &rest[at + terminal.len() + 1..];
    }
}

/// Each key of `[colors]` in `config.example.toml` is one `Colors::named`
/// gives, and sets that color alone: the keys `ColorsFile` reads,
/// `validate` and `named` agree.
#[test]
fn each_color_key_sets_its_color() {
    let example: toml::Table = toml::from_str(EXAMPLE).unwrap();
    let mut keys: Vec<&str> = example["colors"]
        .as_table()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let defaults = Config::default().colors.named();
    let mut named: Vec<&str> = defaults.iter().map(|(key, _)| *key).collect();
    keys.sort_unstable();
    named.sort_unstable();
    assert_eq!(keys, named);
    let set = [1.0 / 255.0, 2.0 / 255.0, 3.0 / 255.0, 1.0];
    for key in keys {
        let config = Config::from_toml(&format!("[colors]\n{key} = \"#010203\"\n"), &no_env)
            .unwrap_or_else(|err| panic!("{key}: {err}"));
        for ((name, color), (_, default)) in config.colors.named().iter().zip(&defaults) {
            let expected = if *name == key { &set } else { default };
            assert_eq!(color, expected, "colors.{key} = \"#010203\": {name}");
        }
    }
}

/// The manual's Actions section has every action, as a config writes it.
#[test]
fn the_manual_lists_every_action() {
    let manual = include_str!("../../docs/MANUAL.md");
    let section = manual.split("\n### Actions\n").nth(1).unwrap();
    let section = section.split("\n## ").next().unwrap();
    let names = NAMED_ACTIONS
        .iter()
        .map(|(name, _)| *name)
        .chain(ACTIONS_WITH_ARGUMENT.iter().copied());
    for name in names {
        assert!(
            section.contains(&format!("`{name}`")),
            "docs/MANUAL.md doesn't list the action {name:?}"
        );
    }
}

#[test]
fn every_named_action_parses_to_itself() {
    for (name, action) in NAMED_ACTIONS {
        assert_eq!(Action::parse(name), Ok(Some(action.clone())), "{name}");
    }
    assert_eq!(Action::parse("none"), Ok(None));
    let err = Action::parse("explode").unwrap_err();
    assert!(err.contains("spawn <command>, terminal,") && err.ends_with("quit, confirm-quit, focus-output <next|prev>, move-to-output <next|prev>, workspace <n|next|prev|back>, move-to-workspace <n|next|prev|back> [follow], switch-layout <n|next|prev>, snap-toward <left|right|up|down>, overview <open|close> or none)"), "{err}");
    assert_eq!(
        Action::parse("snap-toward up"),
        Ok(Some(Action::SnapToward(Direction::Up)))
    );
    let err = Action::parse("snap sideways").unwrap_err();
    assert!(err.contains("must be left, right, up or down"), "{err}");
}

/// An action renamed is still read by its old name, with a warning to
/// rename it, in a binding or a gesture (`renamed::renamed_action`).
#[test]
fn renamed_actions_are_read_by_their_old_names() {
    assert_eq!(
        Action::parse("snap left"),
        Action::parse("snap-toward left")
    );
    assert_eq!(renamed_action("snap up").as_deref(), Some("snap-toward up"));
    assert_eq!(renamed_action("snap-left"), None);
    assert_eq!(renamed_action("spawn snap left"), None);
    let config = read_with_includes(
        "renamed-actions",
        "[bindings]\n\"Mod+h\" = \"snap left\"\n[gestures]\n\"swipe-3-up\" = \"snap up\"\n",
        &[],
    )
    .unwrap();
    assert_eq!(config.warnings.len(), 2, "{:?}", config.warnings);
    assert!(config.warnings[0].contains("\"snap-toward left\""));
    assert!(config.warnings[1].contains("gesture \"swipe-3-up\""));
}

/// An action and its argument are apart by a space; a dash is read only
/// where Pila's own configs had it, with no warning. `snap-toward-left`,
/// one word from `snap-left`, isn't.
#[test]
fn only_the_dashed_actions_of_older_configs_are_read() {
    for (dashed, spaced) in [
        ("workspace-next", "workspace next"),
        ("workspace-prev", "workspace prev"),
        ("move-to-workspace-next", "move-to-workspace next"),
        (
            "move-to-workspace-prev follow",
            "move-to-workspace prev follow",
        ),
    ] {
        assert_eq!(Action::parse(dashed), Action::parse(spaced), "{dashed}");
        assert!(Action::parse(dashed).is_ok(), "{dashed}");
        let config =
            Config::from_toml(&format!("[bindings]\n\"Mod+F1\" = \"{dashed}\"\n"), &no_env)
                .unwrap();
        assert!(config.warnings.is_empty(), "{:?}", config.warnings);
    }
    for dashed in [
        "workspace-3",
        "workspace-back",
        "move-to-workspace-2",
        "focus-output-next",
        "move-to-output-prev",
        "snap-toward-left",
        "switch-layout-next",
        "overview-open",
    ] {
        assert!(Action::parse(dashed).is_err(), "{dashed}");
    }
}

#[test]
fn the_examples_are_one_of_each_kind_of_action() {
    let kinds: std::collections::HashSet<_> = Action::examples()
        .iter()
        .map(std::mem::discriminant)
        .collect();
    assert_eq!(kinds.len(), Action::examples().len());
}

/// `ACTIONS_WITH_ARGUMENT` says how `Action::parse` reads the actions that
/// take an argument: each choice it writes parses, and with the named ones
/// they reach every kind of action but a VT switch (keys alone run it).
#[test]
fn the_actions_with_an_argument_are_those_parse_reads() {
    let mut kinds = std::collections::HashSet::new();
    for (_, action) in NAMED_ACTIONS {
        kinds.insert(std::mem::discriminant(action));
    }
    for written in ACTIONS_WITH_ARGUMENT {
        let mut forms = vec![String::new()];
        for word in written.split(' ') {
            let choices: Vec<&str> = match word.strip_prefix('<') {
                Some(inner) => inner.trim_end_matches('>').split('|').collect(),
                None => match word.strip_prefix('[') {
                    Some(inner) => vec!["", inner.trim_end_matches(']')],
                    None => vec![word],
                },
            };
            let choices = choices.into_iter().map(|c| match c {
                "n" => "2",
                "command" => "true",
                c => c,
            });
            let choices: Vec<&str> = choices.collect();
            forms = forms
                .iter()
                .flat_map(|form| choices.iter().map(move |c| format!("{form} {c}")))
                .collect();
        }
        for form in forms {
            let parsed = Action::parse(&form);
            let Ok(Some(action)) = parsed else {
                panic!("{form:?} (from {written:?}) doesn't parse: {parsed:?}");
            };
            kinds.insert(std::mem::discriminant(&action));
        }
    }
    kinds.insert(std::mem::discriminant(&Action::ChangeVt(1)));
    for action in Action::examples() {
        assert!(
            kinds.contains(&std::mem::discriminant(&action)),
            "{action:?} isn't in NAMED_ACTIONS nor ACTIONS_WITH_ARGUMENT"
        );
    }
}

fn no_env(_: &str) -> Option<String> {
    None
}

fn mods(ctrl: bool, alt: bool, shift: bool, logo: bool) -> ModifiersState {
    ModifiersState {
        ctrl,
        alt,
        shift,
        logo,
        ..Default::default()
    }
}

#[test]
fn defaults_bind_mod_return_to_the_terminal() {
    let config = Config::from_toml("", &no_env).unwrap();
    assert_eq!(config.mod_key, ModKey::Alt);
    assert_eq!(config.terminal, None);
    let alt = mods(false, true, false, false);
    assert_eq!(
        config.action_for(Keysym::Return, &alt),
        Some(Action::Terminal)
    );
    let alt_shift = mods(false, true, true, false);
    assert_eq!(
        config.action_for(Keysym::q, &alt_shift),
        Some(Action::CloseFocused)
    );
}

#[test]
fn modifiers_must_match_exactly() {
    let config = Config::from_toml("", &no_env).unwrap();
    // Ctrl+Alt+Return isn't Mod+Return; plain Return isn't bound.
    let ctrl_alt = mods(true, true, false, false);
    assert_eq!(config.action_for(Keysym::Return, &ctrl_alt), None);
    assert_eq!(
        config.action_for(Keysym::Return, &ModifiersState::default()),
        None
    );
}

#[test]
fn caps_lock_does_not_break_bindings() {
    let config = Config::from_toml("", &no_env).unwrap();
    let alt_caps = ModifiersState {
        alt: true,
        caps_lock: true,
        ..Default::default()
    };
    assert_eq!(
        config.action_for(Keysym::m, &alt_caps),
        Some(Action::ToggleMaximize)
    );
}

#[test]
fn launcher_and_autostart_left_out_are_the_examples() {
    // As every setting: fuzzel, swaybg, waybar, mako and swayidle come
    // from config.example.toml, not the code.
    let config = Config::from_toml("", &no_env).unwrap();
    assert_eq!(config.launcher.as_deref(), Some("fuzzel"));
    let programs: Vec<_> = config
        .autostart
        .iter()
        .filter_map(|command| command.split_whitespace().next())
        .collect();
    assert_eq!(programs, ["swaybg", "waybar", "mako", "swayidle"]);
    // swaybg alone: Pila gives it its wallpaper (`tool_configs.rs`).
    assert_eq!(config.autostart[0], "swaybg");
    assert!(config.autostart[3].contains("'swaylock -f'"));
    assert!(config.autostart[3].contains("'pila msg action power-off-monitors'"));
    // "" (or blank) is no launcher, and [] starts nothing; PILA_LAUNCHER
    // still wins over the file.
    for text in [r#"launcher = """#, r#"launcher = "  ""#] {
        let config = Config::from_toml(text, &no_env).unwrap();
        assert_eq!(config.launcher, None, "{text}");
    }
    let config = Config::from_toml("autostart = []", &no_env).unwrap();
    assert!(config.autostart.is_empty());
    let env = |name: &str| (name == "PILA_LAUNCHER").then(|| "fuzzel".to_string());
    let config = Config::from_toml(r#"launcher = """#, &env).unwrap();
    assert_eq!(config.launcher.as_deref(), Some("fuzzel"));
}

#[test]
fn environment_has_wayland_defaults_a_file_can_remove() {
    let value = |config: &Config, name: &str| {
        config
            .environment
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.clone())
    };
    let defaults = Config::default();
    for (name, expected) in [
        ("QT_QPA_PLATFORM", "wayland;xcb"),
        ("ELECTRON_OZONE_PLATFORM_HINT", "auto"),
        ("MOZ_ENABLE_WAYLAND", "1"),
        ("_JAVA_AWT_WM_NONREPARENTING", "1"),
    ] {
        assert_eq!(
            value(&defaults, name),
            Some(Some(expected.to_string())),
            "{name}"
        );
    }
    // A file's own value wins; false removes a default.
    let config = Config::from_toml(
        "[environment]\nQT_QPA_PLATFORM = \"xcb\"\nMOZ_ENABLE_WAYLAND = false\n",
        &no_env,
    )
    .unwrap();
    assert_eq!(value(&config, "QT_QPA_PLATFORM"), Some(Some("xcb".into())));
    assert_eq!(value(&config, "MOZ_ENABLE_WAYLAND"), Some(None));
    assert_eq!(
        value(&config, "ELECTRON_OZONE_PLATFORM_HINT"),
        Some(Some("auto".into()))
    );
}

#[test]
fn environment_sets_removes_and_leaves_pilas_own() {
    let config = Config::from_toml(
        "[environment]\nLANGUAGE = \"zh_CN:zh\"\nQT_QPA_PLATFORMTHEME = false\nEMPTY = \"\"\n",
        &no_env,
    )
    .unwrap();
    let user = |config: &Config| -> Vec<(String, Option<String>)> {
        let defaults = Config::default().environment;
        config
            .environment
            .iter()
            .filter(|entry| !defaults.contains(entry))
            .cloned()
            .collect()
    };
    assert_eq!(
        user(&config),
        [
            ("EMPTY".to_string(), Some(String::new())),
            ("LANGUAGE".to_string(), Some("zh_CN:zh".to_string())),
            ("QT_QPA_PLATFORMTHEME".to_string(), None),
        ]
    );
    assert!(config.warnings.is_empty());
    // Pila's own, those it removes, and [cursor]'s when it sets them: left
    // out, with a warning, not an error.
    let removed = crate::spawn::OTHER_COMPOSITORS_ENV
        .into_iter()
        .chain([crate::sd_notify::NOTIFY_SOCKET, crate::sd_notify::NOTIFY_FD]);
    let cursor = "[cursor]\ntheme = \"Adwaita\"\nsize = 32\n";
    let owned = PILA_ENV
        .into_iter()
        .chain(removed)
        .map(|name| (name, ""))
        .chain([("XCURSOR_THEME", cursor), ("XCURSOR_SIZE", cursor)]);
    for (name, before) in owned {
        let text = format!("{before}[environment]\n{name} = \"x\"\nKEPT = \"y\"\n");
        let config = Config::from_toml(&text, &no_env).unwrap();
        assert_eq!(user(&config), [("KEPT".to_string(), Some("y".to_string()))]);
        assert_eq!(config.warnings.len(), 1, "{:?}", config.warnings);
        assert!(config.warnings[0].contains(name), "{:?}", config.warnings);
    }
    // Without [cursor]'s, the variables are the user's to set.
    let text = "[environment]\nXCURSOR_THEME = \"x\"\nXCURSOR_SIZE = \"48\"\n";
    let config = Config::from_toml(text, &no_env).unwrap();
    assert_eq!(user(&config).len(), 2, "{:?}", config.warnings);
    assert!(config.warnings.is_empty(), "{:?}", config.warnings);
    let err = |text: &str| Config::from_toml(text, &no_env).unwrap_err();
    assert!(err("[environment]\n\"A=B\" = \"x\"").contains("can't be empty or have"));
    assert!(err("[environment]\n\"\" = \"x\"").contains("can't be empty or have"));
    assert!(err("[environment]\nA = true").contains("a value is a string"));
    assert!(err("[environment]\nA = 3").contains("a string (the variable's value)"));
}

#[test]
fn launcher_binding_needs_a_launcher() {
    let alt = mods(false, true, false, false);
    let none = Config::from_toml(r#"launcher = """#, &no_env).unwrap();
    assert_eq!(none.action_for(Keysym::d, &alt), None);
    let some = Config::from_toml(r#"launcher = "fuzzel""#, &no_env).unwrap();
    assert_eq!(some.action_for(Keysym::d, &alt), Some(Action::Launcher));
}

#[test]
fn a_modifier_alone_is_a_tap() {
    let logo = mods(false, false, false, true);
    let alt = mods(false, true, false, false);
    let ctrl = mods(true, false, false, false);
    let config = Config::from_toml(
        r#"
        mod = "super"
        launcher = "fuzzel"
        [bindings]
        "Alt" = "terminal"
        "ctrl" = "maximize"
        "#,
        &no_env,
    )
    .unwrap();
    // Never on the press, whichever side.
    assert_eq!(config.action_for(Keysym::Super_L, &logo), None);
    assert_eq!(config.action_for(Keysym::Super_R, &logo), None);
    assert_eq!(
        config
            .tap_binding(Keysym::Super_R, &logo)
            .map(|b| b.action.clone()),
        Some(Action::Launcher)
    );
    assert_eq!(
        config
            .tap_binding(Keysym::Alt_R, &alt)
            .map(|b| b.action.clone()),
        Some(Action::Terminal)
    );
    assert_eq!(
        config
            .tap_binding(Keysym::Control_L, &ctrl)
            .map(|b| b.action.clone()),
        Some(Action::ToggleMaximize)
    );
    // With another modifier held, it isn't a tap.
    assert_eq!(
        config
            .tap_binding(Keysym::Super_L, &mods(false, false, true, true))
            .map(|b| b.action.clone()),
        None
    );
    assert_eq!(
        config
            .tap_binding(Keysym::d, &logo)
            .map(|b| b.action.clone()),
        None
    );

    // "Mod" follows `mod`; "none" removes it; without a launcher the
    // default does nothing.
    let nested = Config::from_toml(r#"launcher = "fuzzel""#, &no_env).unwrap();
    assert_eq!(nested.mod_key, ModKey::Alt);
    assert_eq!(
        nested
            .tap_binding(Keysym::Alt_L, &alt)
            .map(|b| b.action.clone()),
        Some(Action::Launcher)
    );
    assert_eq!(
        nested
            .tap_binding(Keysym::Super_L, &logo)
            .map(|b| b.action.clone()),
        None
    );
    let unbound = Config::from_toml(
        "launcher = \"fuzzel\"\n[bindings]\n\"Mod\" = \"none\"\n",
        &no_env,
    )
    .unwrap();
    assert_eq!(
        unbound
            .tap_binding(Keysym::Alt_L, &alt)
            .map(|b| b.action.clone()),
        None
    );
    let no_launcher = Config::from_toml(r#"launcher = """#, &no_env).unwrap();
    assert_eq!(
        no_launcher
            .tap_binding(Keysym::Alt_L, &alt)
            .map(|b| b.action.clone()),
        None
    );

    // Shift isn't a tap, and a modifier as the key of a combo is no key.
    for text in ["Shift", "Mod+Alt", "Mod+Super"] {
        assert!(KeyCombo::parse(text, ModKey::Alt).is_err(), "{text}");
    }
}

#[test]
fn a_key_by_its_code_is_the_one_the_keyboard_gives() {
    // 0x41 is XK_A; the keyboard filter compares unshifted keysyms.
    let combo = KeyCombo::parse("Ctrl+0x41", ModKey::Alt).unwrap();
    assert_eq!(combo.trigger, Trigger::Key(Keysym::a));
    // A NUL in a name (TOML's "\u0000"): an error, not a crash.
    assert!(KeyCombo::parse("Ctrl+a\0", ModKey::Alt).is_err());
}

#[test]
fn a_binding_can_repeat() {
    let none = ModifiersState::default();
    let config = Config::from_toml(
        "[bindings]\n\
         \"XF86AudioRaiseVolume\" = { action = \"spawn up\", repeat = true }\n\
         \"XF86AudioLowerVolume\" = { action = \"spawn down\" }\n\
         \"XF86AudioMute\" = \"spawn mute\"\n",
        &no_env,
    )
    .unwrap();
    let up = Keysym::XF86_AudioRaiseVolume;
    assert_eq!(
        config.action_for(up, &none),
        Some(Action::Spawn("up".into()))
    );
    assert!(config.binding_for(up, &none).is_some_and(|b| b.repeat));
    assert!(!config
        .binding_for(Keysym::XF86_AudioLowerVolume, &none)
        .is_some_and(|b| b.repeat));
    assert!(!config
        .binding_for(Keysym::XF86_AudioMute, &none)
        .is_some_and(|b| b.repeat));

    // "none" removes a default binding, and with it any repeat.
    let alt = mods(false, true, false, false);
    let defaults = Config::from_toml("", &no_env).unwrap();
    assert_eq!(
        defaults.action_for(Keysym::Tab, &alt),
        Some(Action::CycleFocus)
    );
    let removed = Config::from_toml(
        "[bindings]\n\"Alt+Tab\" = { action = \"none\", repeat = true }\n",
        &no_env,
    )
    .unwrap();
    assert_eq!(removed.action_for(Keysym::Tab, &alt), None);
    assert!(!removed
        .binding_for(Keysym::Tab, &alt)
        .is_some_and(|b| b.repeat));

    // A wheel's notch or a tap has no held key to repeat.
    for combo in ["Mod+WheelScrollUp", "Mod"] {
        let text = format!("[bindings]\n\"{combo}\" = {{ action = \"close\", repeat = true }}\n");
        let err = Config::from_toml(&text, &no_env).unwrap_err();
        assert!(err.contains("only a key can repeat"), "{combo}: {err}");
    }
    let err = Config::from_toml(
        "[bindings]\n\"Mod+X\" = { action = \"close\", repat = true }\n",
        &no_env,
    )
    .unwrap_err();
    assert!(err.contains("unknown field `repat`"), "{err}");
}

#[test]
fn file_sets_mod_key_and_user_bindings() {
    let config = Config::from_toml(
        r#"
        mod = "super"
        terminal = "kgx"
        autostart = ["waybar", "mako"]

        [keyboard]
        layout = "us,es"
        options = "grp:alt_shift_toggle"

        [bindings]
        "Mod+Shift+Return" = "spawn foot -e htop"
        "Mod+J" = "none"
        "XF86AudioRaiseVolume" = "spawn wpctl set-volume @DEFAULT_SINK@ 5%+"
        "#,
        &no_env,
    )
    .unwrap();
    let logo = mods(false, false, false, true);
    let logo_shift = mods(false, false, true, true);
    assert_eq!(config.mod_key, ModKey::Super);
    assert_eq!(config.terminal.as_deref(), Some("kgx"));
    assert_eq!(config.terminal_command().as_deref(), Some("kgx"));
    assert_eq!(config.autostart, ["waybar", "mako"]);
    assert_eq!(config.keyboard.layout, "us,es");
    assert_eq!(config.keyboard.repeat_rate, 25);
    assert_eq!(
        config.action_for(Keysym::Return, &logo),
        Some(Action::Terminal)
    );
    assert_eq!(
        config.action_for(Keysym::Return, &logo_shift),
        Some(Action::Spawn("foot -e htop".into()))
    );
    assert_eq!(config.action_for(Keysym::j, &logo), None);
    assert_eq!(
        config.action_for(Keysym::Tab, &logo),
        Some(Action::CycleFocus)
    );
    assert!(matches!(
        config.action_for(Keysym::XF86_AudioRaiseVolume, &ModifiersState::default()),
        Some(Action::Spawn(_))
    ));
}

#[test]
fn user_binding_replaces_default() {
    let config = Config::from_toml(r#"bindings = { "Mod+M" = "fullscreen" }"#, &no_env).unwrap();
    let alt = mods(false, true, false, false);
    assert_eq!(
        config.action_for(Keysym::m, &alt),
        Some(Action::ToggleFullscreen)
    );
}

#[test]
fn environment_overrides_the_file() {
    let env = |name: &str| (name == "PILA_MOD").then(|| "ctrl".to_string());
    let config = Config::from_toml(r#"mod = "super""#, &env).unwrap();
    assert_eq!(config.mod_key, ModKey::Ctrl);
    // Default bindings follow the effective Mod key.
    let ctrl = mods(true, false, false, false);
    assert_eq!(
        config.action_for(Keysym::Return, &ctrl),
        Some(Action::Terminal)
    );
}

#[test]
fn outputs_are_parsed_and_scales_rounded() {
    let config = Config::from_toml(
        r#"
        [[output]]
        name = "eDP-1"
        scale = 1.33
        [[output]]
        name = "DP-1"
        mode = "2560x1440@59.95"
        position = [1440, 0]
        "#,
        &no_env,
    )
    .unwrap();
    let edp = config.output("eDP-1", None).unwrap();
    assert_eq!(edp.scale, Some(160.0 / 120.0));
    assert_eq!(edp.mode, None);
    let dp = config.output("DP-1", None).unwrap();
    assert_eq!(dp.position, Some((1440, 0)));
    assert_eq!(
        dp.mode,
        Some(ModeSpec {
            width: 2560,
            height: 1440,
            refresh_hz: Some(59.95)
        })
    );
    assert!(config.output("HDMI-A-1", None).is_none());
    assert_eq!(dp.transform, None);
    assert_eq!(dp.enabled, None);
    assert_eq!(dp.adaptive_sync, None);
    assert_eq!(dp.primary, None);
}

/// Key repeat within what apps and Pila's own repeat can take: no negative
/// delay or rate (the protocol's are unsigned), no rate past 1000 a second
/// or delay past 10 s.
#[test]
fn key_repeat_out_of_range_is_an_error() {
    let config = |key: &str, value: i64| {
        Config::from_toml(&format!("[keyboard]\n{key} = {value}\n"), &no_env)
    };
    for (key, ok, bad) in [
        ("repeat-delay", [0, 10_000], [-1, 10_001]),
        ("repeat-rate", [0, 1000], [-1, 1001]),
    ] {
        for value in ok {
            assert!(config(key, value).is_ok(), "{key} = {value}");
        }
        for value in bad {
            let err = config(key, value).unwrap_err();
            assert!(err.contains(key), "{key} = {value}: {err}");
        }
    }
}

#[test]
fn an_output_placed_out_of_range_is_an_error() {
    let config = |position: &str| {
        Config::from_toml(
            &format!("[[output]]\nname = \"DP-1\"\nposition = {position}\n"),
            &no_env,
        )
    };
    let edge = format!("[{MAX_OUTPUT_POSITION}, -{MAX_OUTPUT_POSITION}]");
    assert!(config(&edge).is_ok());
    let err = config(&format!("[{}, 0]", i32::MAX - 10)).unwrap_err();
    assert!(err.contains("DP-1") && err.contains("position"), "{err}");
    assert!(config(&format!("[0, -{}]", MAX_OUTPUT_POSITION + 1)).is_err());
}

#[test]
fn outputs_can_be_disabled_and_overridden() {
    let config = Config::from_toml(
        "[[output]]\nname = \"DP-1\"\nenabled = false\nadaptive-sync = true\nscale = 2\nprimary = true",
        &no_env,
    )
    .unwrap();
    let dp = config.output("DP-1", None).unwrap();
    assert_eq!(dp.enabled, Some(false));
    assert_eq!(dp.adaptive_sync, Some(true));
    let over = OutputConfig {
        enabled: Some(true),
        position: Some((10, 20)),
        ..OutputConfig::named("DP-1")
    };
    let effective = dp.overridden_by(&over);
    assert_eq!(effective.enabled, Some(true));
    assert_eq!(effective.position, Some((10, 20)));
    assert_eq!(effective.scale, Some(2.0));
    assert_eq!(effective.adaptive_sync, Some(true));
    assert_eq!(effective.primary, Some(true));
}

#[test]
fn outputs_can_be_rotated() {
    let config = Config::from_toml(
        "[[output]]\nname = \"DP-1\"\ntransform = \"90\"\n\
         [[output]]\nname = \"HDMI-A-1\"\ntransform = \"flipped-270\"",
        &no_env,
    )
    .unwrap();
    assert_eq!(
        config.output("DP-1", None).unwrap().transform,
        Some(Transform::_90)
    );
    assert_eq!(
        config.output("HDMI-A-1", None).unwrap().transform,
        Some(Transform::Flipped270)
    );
    let err =
        Config::from_toml("[[output]]\nname = \"DP-1\"\ntransform = \"45\"", &no_env).unwrap_err();
    assert!(err.contains("unknown transform"));
}

#[test]
fn input_settings_keep_defaults_for_what_is_unset() {
    let config = Config::from_toml("", &no_env).unwrap();
    assert_eq!(config.input.touchpad.tap, Some(true));
    assert_eq!(config.input.touchpad.natural_scroll, None);
    assert_eq!(config.input.mouse, PointerConfig::default());

    let config = Config::from_toml(
        r#"
        [input.touchpad]
        natural-scroll = true
        accel-speed = 0.3
        click-method = "clickfinger"
        disable-while-typing = true
        [input.mouse]
        accel-profile = "flat"
        "#,
        &no_env,
    )
    .unwrap();
    let touchpad = &config.input.touchpad;
    assert_eq!(touchpad.tap, Some(true));
    assert_eq!(touchpad.natural_scroll, Some(true));
    assert_eq!(touchpad.accel_speed, Some(0.3));
    assert_eq!(touchpad.click_method, Some(ClickMethod::Clickfinger));
    assert_eq!(touchpad.disable_while_typing, Some(true));
    assert_eq!(config.input.mouse.accel_profile, Some(AccelProfile::Flat));

    let no_tap = Config::from_toml("[input.touchpad]\ntap = false", &no_env).unwrap();
    assert_eq!(no_tap.input.touchpad.tap, Some(false));
}

#[test]
fn the_trackpoint_left_hand_and_scrolling_settings_are_read() {
    let config = Config::from_toml(
        r#"
        [input.touchpad]
        disable-while-trackpointing = true
        disable-on-external-mouse = true
        scroll-method = "edge"
        scroll-factor = 0.5
        [input.mouse]
        left-handed = true
        scroll-method = "on-button-down"
        scroll-button = 275
        [input.trackpoint]
        scroll-factor = 1.5
        "#,
        &no_env,
    )
    .unwrap();
    let input = &config.input;
    assert_eq!(input.touchpad.disable_while_trackpointing, Some(true));
    assert_eq!(input.touchpad.disable_on_external_mouse, Some(true));
    assert_eq!(input.touchpad.scroll_method, Some(ScrollMethod::Edge));
    assert_eq!(input.mouse.left_handed, Some(true));
    assert_eq!(input.mouse.scroll_method, Some(ScrollMethod::OnButtonDown));
    assert_eq!(input.mouse.scroll_button, Some(275));
    use smithay::backend::input::AxisSource;
    assert_eq!(input.scroll_factor(AxisSource::Finger), 0.5);
    assert_eq!(input.scroll_factor(AxisSource::Continuous), 1.5);
    assert_eq!(input.scroll_factor(AxisSource::Wheel), 1.0);
    assert_eq!(
        Config::from_toml("", &no_env).unwrap().input.trackpoint,
        PointerConfig::default()
    );
}

#[test]
fn wheel_binding_cooldown_is_0_to_1000_ms() {
    for ms in [0, 1000] {
        let text = format!("[input]\nwheel-binding-cooldown = {ms}");
        let config = Config::from_toml(&text, &no_env).unwrap();
        assert_eq!(config.input.wheel_binding_cooldown, ms);
    }
    let err = Config::from_toml("[input]\nwheel-binding-cooldown = 1001", &no_env).unwrap_err();
    assert!(err.contains("wheel-binding-cooldown"), "{err}");
}

#[test]
fn an_output_named_twice_is_a_warning_once() {
    let config = Config::from_toml(
        "[[output]]\nname = \"DP-1\"\nscale = 1.5\n\
         [[output]]\nname = \"DP-1\"\nmode = \"2560x1440@60\"\n\
         [[output]]\nname = \"DP-1\"\n\
         [[output]]\nname = \"eDP-1\"\n",
        &no_env,
    )
    .unwrap();
    assert_eq!(config.warnings.len(), 1, "{:?}", config.warnings);
    assert!(config.warnings[0].contains("\"DP-1\""));
    // As before: the first section is the one used.
    assert_eq!(config.output("DP-1", None).unwrap().scale, Some(1.5));
    assert!(Config::from_toml("", &no_env).unwrap().warnings.is_empty());
}

#[test]
fn a_binding_written_twice_another_way_is_a_warning() {
    // With Super as Mod, "Mod+L" and "Super+L" are the same keys: the file's
    // keys come in alphabetical order, so "Super+L" replaced "Mod+L" with
    // nothing said, and an edited "Mod+L" line did nothing.
    let config = Config::from_toml(
        "mod = \"Super\"\n[bindings]\n\"Mod+L\" = \"spawn new\"\n\"Super+L\" = \"spawn old\"\n\
         \"Mod+K\" = \"close\"\n",
        &no_env,
    )
    .unwrap();
    assert_eq!(config.warnings.len(), 1, "{:?}", config.warnings);
    let warning = &config.warnings[0];
    assert!(
        warning.contains("\"Mod+L\"") && warning.contains("\"Super+L\""),
        "{warning}"
    );
    // A binding of one's own over the example's is no warning: that's how
    // a default is changed.
    let config = Config::from_toml("[bindings]\n\"Mod+L\" = \"spawn mine\"\n", &no_env).unwrap();
    assert!(config.warnings.is_empty(), "{:?}", config.warnings);
}

#[test]
fn modes_pick_size_then_refresh() {
    let modes = [
        ((2560, 1440), 59_951),
        ((2560, 1440), 143_912),
        ((1920, 1080), 60_000),
        ((2560, 1440), 120_000),
    ];
    let spec = |text| ModeSpec::parse(text).unwrap();
    assert_eq!(spec("2560x1440@120").pick(&modes, None), Some(3));
    assert_eq!(spec("2560x1440@60").pick(&modes, None), Some(0));
    // No refresh: the preferred mode if it fits, else the fastest.
    assert_eq!(spec("2560x1440").pick(&modes, Some(0)), Some(0));
    assert_eq!(spec("2560x1440").pick(&modes, Some(2)), Some(1));
    assert_eq!(spec("1920x1080").pick(&modes, None), Some(2));
    assert_eq!(spec("800x600").pick(&modes, None), None);
    // A refresh that isn't a number of Hz above 0 is an error, not a mode
    // picked at random.
    for bad in ["inf", "NaN", "0", "-60"] {
        assert!(
            ModeSpec::parse(&format!("1920x1080@{bad}")).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn screenshots_are_bound_by_default() {
    let config = Config::from_toml("", &no_env).unwrap();
    let alt_shift = mods(false, true, true, false);
    let alt_ctrl = mods(true, true, false, false);
    let spawned = |action: Option<Action>| match action {
        Some(Action::Spawn(command)) => command,
        other => panic!("not a spawn: {other:?}"),
    };
    assert_eq!(
        spawned(config.action_for(Keysym::s, &alt_shift)),
        "grim -g \"$(slurp)\" - | wl-copy"
    );
    assert!(spawned(config.action_for(Keysym::s, &alt_ctrl))
        .contains("grim -o \"$PILA_OUTPUT\" ~/Pictures/screenshot-"));
}

#[test]
fn the_lock_key_is_bound_by_default() {
    let config = Config::from_toml("", &no_env).unwrap();
    let alt = mods(false, true, false, false);
    assert_eq!(
        config.action_for(Keysym::l, &alt),
        Some(Action::Spawn("swaylock -f".into()))
    );
    // The example's own, so swaylock gets Pila's look as from swayidle.
    assert!(is_example_command("swaylock -f"));
    assert!(!is_example_command("swaylock -f -c 000000"));
}

#[test]
fn the_default_tools_are_ones_a_file_can_swap() {
    let spawned = |config: &Config| -> Vec<String> {
        config
            .bindings
            .iter()
            .filter_map(|b| match &b.action {
                Action::Spawn(command) => Some(command.clone()),
                _ => None,
            })
            .collect()
    };
    const TOOLS: [&str; 8] = [
        "fuzzel",
        "waybar",
        "wpctl",
        "brightnessctl",
        "playerctl",
        "grim",
        "slurp",
        "wl-copy",
    ];
    let named = |config: &Config| -> Vec<String> {
        let mut named: Vec<String> = spawned(config);
        named.extend(config.launcher.clone());
        named.extend(config.autostart.clone());
        named.retain(|command| TOOLS.iter().any(|tool| command.contains(tool)));
        named
    };
    // By default, every one of them: standard tools, none of Pila's own.
    let defaults = Config::from_toml("", &no_env).unwrap();
    let all = named(&defaults).join("\n");
    for tool in TOOLS {
        assert!(all.contains(tool), "{tool} isn't a default: {all}");
    }
    assert!(!all.contains("pila-"), "{all}");
    // One key of its own: that key's tool goes, the others stay.
    let own = Config::from_toml(
        "[bindings]\n\"Mod+Shift+S\" = \"spawn flameshot gui\"\n",
        &no_env,
    )
    .unwrap();
    let alt_shift = mods(false, true, true, false);
    assert_eq!(
        own.action_for(Keysym::s, &alt_shift),
        Some(Action::Spawn("flameshot gui".into()))
    );
    assert!(spawned(&own).iter().any(|c| c.contains("playerctl")));
    // All of them swapped: none is left, and the file still checks.
    let swapped = Config::from_toml(
        "launcher = \"wofi --show drun\"\nautostart = [\"yambar\"]\ndefault-bindings = false\n",
        &no_env,
    )
    .unwrap();
    assert_eq!(named(&swapped), Vec::<String>::new());
}

#[test]
fn colors_are_premultiplied_and_keep_their_defaults() {
    let config = Config::from_toml(
        "[colors]\nbar = \"#ff0000\"\nsnap-preview = \"#ff000080\"\n",
        &no_env,
    )
    .unwrap();
    assert_eq!(config.colors.bar, [1.0, 0.0, 0.0, 1.0]);
    let alpha = 128.0 / 255.0;
    assert_eq!(config.colors.snap_preview, [alpha, 0.0, 0.0, alpha]);
    // The others are the example's.
    assert_eq!(config.colors.text, Config::default().colors.text);
}

#[test]
fn a_bad_color_says_which_and_why() {
    for (text, wanted) in [
        ("[colors]\nbar = \"red\"", "colors.bar"),
        ("[colors]\nbar = \"#ff0000aa\"", "#rrggbb"),
        ("[colors]\ntext = \"#ggg000\"", "colors.text"),
        ("[colors]\nhover = \"#ñ00000\"", "colors.hover"),
        ("[shadow]\ncolor = \"#12\"", "shadow.color"),
    ] {
        let error = Config::from_toml(text, &no_env).unwrap_err();
        assert!(error.contains(wanted), "{text}: {error}");
    }
}

#[test]
fn shadows_are_on_by_default_and_bounded() {
    let shadow = Config::from_toml("", &no_env).unwrap().shadow;
    assert!(shadow.enabled);
    assert!(Config::from_toml("[shadow]\nsize = 65", &no_env).is_err());
    assert!(Config::from_toml("[shadow]\nsize = -1", &no_env).is_err());
    assert!(Config::from_toml("[shadow]\noffset = [0, 65]", &no_env).is_err());
    // Whose absolute value doesn't fit: an error too, not a crash.
    assert!(Config::from_toml("[shadow]\noffset = [-2147483648, 0]", &no_env).is_err());
}

#[test]
fn the_cursor_theme_and_size_are_optional_and_bounded() {
    let cursor = Config::from_toml("", &no_env).unwrap().cursor;
    assert_eq!((cursor.theme, cursor.size), (None, None));
    let cursor = Config::from_toml("[cursor]\ntheme = \"Adwaita\"\nsize = 32", &no_env)
        .unwrap()
        .cursor;
    assert_eq!(cursor.theme.as_deref(), Some("Adwaita"));
    assert_eq!(cursor.size, Some(32));
    for (text, wanted) in [
        ("[cursor]\ntheme = \" \"", "cursor.theme is empty"),
        ("[cursor]\ntheme = \"Adwaita\\u0000\"", "NUL"),
        ("[cursor]\nsize = 4", "cursor.size = 4: must be 8 to 256"),
        ("[cursor]\nsize = 300", "cursor.size = 300"),
    ] {
        let err = Config::from_toml(text, &no_env).unwrap_err();
        assert!(err.contains(wanted), "{text:?}: {err}");
    }
}

#[test]
fn default_bindings_false_leaves_only_the_users() {
    let config = Config::from_toml(
        "default-bindings = false\n[bindings]\n\"Mod+x\" = \"close\"\n\
         [gestures]\n\"swipe-3-up\" = \"maximize\"\n",
        &no_env,
    )
    .unwrap();
    assert_eq!(config.bindings.len(), 1);
    assert_eq!(config.bindings[0].action, Action::CloseFocused);
    assert_eq!(config.gestures.len(), 1);
    let alt = mods(false, true, false, false);
    assert_eq!(config.action_for(Keysym::Return, &alt), None);
    assert_eq!(config.action_for(Keysym::_1, &alt), None);
    // `true` is the default.
    let all = Config::from_toml("default-bindings = true", &no_env).unwrap();
    assert_eq!(
        all.bindings,
        Config::from_toml("", &no_env).unwrap().bindings
    );
}

#[test]
fn shake_to_find_is_on_by_default_and_bounded() {
    let cursor = Config::from_toml("", &no_env).unwrap().cursor;
    assert!(cursor.shake_to_find);
    let config = Config::from_toml(
        "[cursor]\nshake-to-find = false\nshake-magnification = 2.0",
        &no_env,
    )
    .unwrap();
    assert!(!config.cursor.shake_to_find);
    assert_eq!(config.cursor.shake_magnification, 2.0);
    for text in ["shake-magnification = 1.0", "shake-magnification = 6.0"] {
        let error = Config::from_toml(&format!("[cursor]\n{text}"), &no_env).unwrap_err();
        assert!(error.contains("cursor.shake-magnification"), "{error}");
    }
    assert!(Config::from_toml("[cursor]\nshake-to-find = 1", &no_env).is_err());
}

#[test]
fn idle_monitors_off_is_left_to_swayidle_with_a_warning() {
    // Not in the example: no warning for a file without it.
    assert!(Config::from_toml("", &no_env).unwrap().warnings.is_empty());
    let idle = |text: &str| Config::from_toml(&format!("[idle]\n{text}"), &no_env);
    // `false` asked for what Pila does now: nothing to say.
    assert!(idle("monitors-off = false").unwrap().warnings.is_empty());
    for text in [
        "monitors-off = 600",
        "monitors-off = 0",
        "monitors-off = true",
    ] {
        let config = idle(text).unwrap();
        assert_eq!(config.warnings.len(), 1, "{text}: {:?}", config.warnings);
        let warning = &config.warnings[0];
        assert!(
            warning.contains("idle.monitors-off") && warning.contains("swayidle"),
            "{text}: {warning}"
        );
    }
    assert!(idle("monitors-off = \"soon\"").is_err());
    assert!(idle("lock = 300").is_err());
}

#[test]
fn the_wallpaper_is_left_to_swaybg_with_a_warning() {
    let wallpaper = |text: &str| Config::from_toml(&format!("[wallpaper]\n{text}"), &no_env);
    // No image, nothing lost: nothing to say.
    for text in ["", "image = \"\"", "fit = \"fit\""] {
        let config = wallpaper(text).unwrap();
        assert!(config.warnings.is_empty(), "{text}: {:?}", config.warnings);
    }
    // The swaybg line that draws it, quoted for the shell (~ still
    // expands), in swaybg's mode of the same name.
    for (text, line) in [
        (
            "image = \"~/Pictures/a b.jpg\"\nfit = \"center\"",
            "swaybg -i ~/'Pictures/a b.jpg' -m center",
        ),
        (
            "image = \"/srv/it's.png\"",
            r#"swaybg -i '/srv/it'\''s.png' -m fill"#,
        ),
    ] {
        let config = wallpaper(text).unwrap();
        assert_eq!(config.warnings.len(), 1, "{text}: {:?}", config.warnings);
        let warning = &config.warnings[0];
        assert!(warning.contains("[wallpaper]"), "{warning}");
        assert!(warning.contains(line), "{text}: {warning}");
    }
    assert!(wallpaper("picture = \"/a.png\"").is_err());
}

#[test]
fn xwayland_idle_timeout_is_unset_by_default_and_bounded() {
    let config = Config::from_toml("", &no_env).unwrap();
    assert_eq!(config.xwayland.idle_timeout, None);
    assert!(config.xwayland.enabled);
    let config = Config::from_toml("[xwayland]\nidle-timeout = 10", &no_env).unwrap();
    assert_eq!(config.xwayland.idle_timeout, Some(10));
    for text in ["idle-timeout = 0", "idle-timeout = 3601"] {
        let error = Config::from_toml(&format!("[xwayland]\n{text}"), &no_env).unwrap_err();
        assert!(error.contains("xwayland.idle-timeout"), "{error}");
    }
    assert!(Config::from_toml("[xwayland]\nidle-timeout = -1", &no_env).is_err());
}

#[test]
fn the_hot_corner_is_top_left_at_once_by_default_and_bounded() {
    let config = Config::from_toml("", &no_env).unwrap();
    assert_eq!(config.overview.hot_corner_position, Corner::TopLeft);
    assert_eq!(config.overview.hot_corner_pressure, 0);
    assert_eq!(config.overview.hot_corner_delay, 0);
    let config = Config::from_toml(
        "[overview]\nhot-corner-position = \"bottom-left\"\nhot-corner-pressure = 80",
        &no_env,
    )
    .unwrap();
    assert_eq!(config.overview.hot_corner_position, Corner::BottomLeft);
    assert_eq!(config.overview.hot_corner_pressure, 80);
    for (text, key) in [
        ("hot-corner-pressure = 2001", "overview.hot-corner-pressure"),
        ("hot-corner-delay = 5001", "overview.hot-corner-delay"),
    ] {
        let error = Config::from_toml(&format!("[overview]\n{text}"), &no_env).unwrap_err();
        assert!(error.contains(key), "{error}");
    }
    assert!(Config::from_toml("[overview]\nhot-corner-position = \"left\"", &no_env).is_err());
}

#[test]
fn the_overviews_close_button_is_top_right_by_default() {
    let config = Config::from_toml("", &no_env).unwrap();
    assert_eq!(
        config.overview.close_button_position,
        ClosePosition::TopRight
    );
    let config = Config::from_toml(
        "[overview]\nclose-button-position = \"top-center\"",
        &no_env,
    )
    .unwrap();
    assert_eq!(
        config.overview.close_button_position,
        ClosePosition::TopCenter
    );
    assert!(Config::from_toml("[overview]\nclose-button-position = \"center\"", &no_env).is_err());
}

#[test]
fn the_render_gpu_is_picked_unless_one_is_named() {
    assert_eq!(Config::from_toml("", &no_env).unwrap().render_gpu, None);
    let config = Config::from_toml(
        "render-gpu = \"/dev/dri/by-path/pci-0000:01:00.0-card\"",
        &no_env,
    )
    .unwrap();
    assert_eq!(
        config.render_gpu.as_deref(),
        Some(std::path::Path::new(
            "/dev/dri/by-path/pci-0000:01:00.0-card"
        ))
    );
    let err = Config::from_toml("render-gpu = \"card1\"", &no_env).unwrap_err();
    assert!(err.contains("/dev/dri"), "{err}");
    assert!(Config::from_toml("render-gpu = 1", &no_env).is_err());
    // Out of /dev/dri by `..`: opened through the seat (as root, with some
    // seat daemons), it would be anything.
    let err = Config::from_toml("render-gpu = \"/dev/dri/../../etc/shadow\"", &no_env).unwrap_err();
    assert!(err.contains("/dev/dri"), "{err}");
}

#[test]
fn other_gpus_are_off_unless_asked_for() {
    assert!(!Config::from_toml("", &no_env).unwrap().other_gpus);
    let config = Config::from_toml("other-gpus = true", &no_env).unwrap();
    assert!(config.other_gpus);
    assert!(Config::from_toml("other-gpus = 2", &no_env).is_err());
}

#[test]
fn tearing_is_allowed_unless_turned_off() {
    assert!(Config::from_toml("", &no_env).unwrap().tearing);
    assert!(
        !Config::from_toml("tearing = false", &no_env)
            .unwrap()
            .tearing
    );
}

#[test]
fn rendering_late_is_on_unless_turned_off() {
    assert!(Config::from_toml("", &no_env).unwrap().render_late);
    let config = Config::from_toml("render-late = false", &no_env).unwrap();
    assert!(!config.render_late);
    assert!(Config::from_toml("render-late = 0", &no_env).is_err());
}

#[test]
fn direct_scanout_is_on_unless_turned_off() {
    assert!(Config::from_toml("", &no_env).unwrap().direct_scanout);
    let config = Config::from_toml("direct-scanout = false", &no_env).unwrap();
    assert!(!config.direct_scanout);
    assert!(Config::from_toml("direct-scanout = 0", &no_env).is_err());
}

#[test]
fn corners_default_to_gtks_and_are_bounded() {
    // GTK's own windows: 8 px, the top corners only.
    let config = Config::from_toml("", &no_env).unwrap();
    assert_eq!(config.corner_radius, 8);
    assert_eq!(config.rounded_corners, crate::rounded::Corners::Top);
    let config = Config::from_toml("corner-radius = 12", &no_env).unwrap();
    assert_eq!(config.corner_radius, 12);
    let config = Config::from_toml("rounded-corners = \"all\"", &no_env).unwrap();
    assert_eq!(config.rounded_corners, crate::rounded::Corners::All);
    let err = Config::from_toml("rounded-corners = \"bottom\"", &no_env).unwrap_err();
    assert!(err.contains("unknown variant `bottom`"), "{err}");
    assert!(
        Config::from_toml("corner-radius = 0", &no_env)
            .unwrap()
            .corner_radius
            == 0
    );
    assert!(Config::from_toml("corner-radius = 65", &no_env).is_err());
    assert!(Config::from_toml("corner-radius = -1", &no_env).is_err());
}

#[test]
fn gaps_default_to_none_and_are_bounded() {
    assert_eq!(Config::from_toml("", &no_env).unwrap().gaps, 0);
    assert_eq!(Config::from_toml("gaps = 12", &no_env).unwrap().gaps, 12);
    let err = Config::from_toml("gaps = 129", &no_env).unwrap_err();
    assert!(err.contains("gaps = 129: must be 0 to 128"), "{err}");
    assert!(Config::from_toml("gaps = -1", &no_env).is_err());
}

#[test]
fn animations_are_on_by_default_and_configurable() {
    use std::time::Duration;
    use AnimationKind::*;
    let config = Config::from_toml("", &no_env).unwrap();
    assert_eq!(
        config.animations.duration(WindowOpen),
        Some(Duration::from_millis(200))
    );
    assert_eq!(
        config.animations.duration(Workspace),
        Some(Duration::from_millis(250))
    );

    let config = Config::from_toml(
        "[animations]\nslowness = 2\nminimize = false\nlayer = 100\nworkspace = true",
        &no_env,
    )
    .unwrap();
    assert_eq!(config.animations.duration(Minimize), None);
    assert_eq!(
        config.animations.duration(Workspace),
        Some(Duration::from_millis(500))
    );
    assert_eq!(
        config.animations.duration(Layer),
        Some(Duration::from_millis(200))
    );
    assert_eq!(
        config.animations.duration(WindowClose),
        Some(Duration::from_millis(360))
    );

    let off = Config::from_toml("[animations]\nenabled = false", &no_env).unwrap();
    assert!(AnimationKind::ALL
        .iter()
        .all(|kind| off.animations.duration(*kind).is_none()));

    let err = |text| Config::from_toml(text, &no_env).unwrap_err();
    assert!(err("[animations]\nslowness = 0").contains("outside"));
    assert!(err("[animations]\nlayer = 5000").contains("1 to 1000"));
    assert!(err("[animations]\nlayer = 0").contains("false turns it off"));
    assert!(err("[animations]\nfade = 100").contains("unknown field"));
    // The form it used to take.
    assert!(err("[animations]\nlayer = { duration = 100 }").contains("a duration in ms"));
}

/// A key renamed is still read by its old name (CHANGELOG, "Changed
/// (breaking)"), so a file written before keeps working, with a warning to
/// rename it, an included file's too. Each of `renamed::RENAMED`, with
/// `tests/fixtures/every-key.toml`'s value.
#[test]
fn renamed_keys_are_read_by_their_old_names() {
    let every_key = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/every-key.toml"
    ))
    .unwrap();
    let no_env = |_: &str| None;
    let read = |text: &str| format!("{:?}", Config::from_toml(text, &no_env).unwrap());
    for (at, name, old) in renamed::RENAMED {
        // A table renamed whole:
        // `renamed_tables_are_read_by_their_old_names`.
        if at.is_empty() {
            continue;
        }
        // The first line setting it, under its table's header.
        let mut header = "";
        let value = every_key
            .lines()
            .find_map(|line| {
                if line.starts_with('[') {
                    header = line;
                }
                let ours = header.trim_matches(['[', ']']) == *at;
                line.strip_prefix(&format!("{name} = ")).filter(|_| ours)
            })
            .unwrap();
        let text = |key: &str| format!("{header}\n{key} = {value}\n");
        assert_eq!(read(&text(old)), read(&text(name)), "{at}: {old}");
        let config = read_with_includes("renamed", &text(old), &[]).unwrap();
        assert_eq!(config.warnings.len(), 1, "{:?}", config.warnings);
        assert!(config.warnings[0].contains(&format!("[{at}] {old} is now called {name}")));
        let main = "include = [\"old.toml\"]\n";
        let config = read_with_includes("renamed", main, &[("old.toml", &text(old))]).unwrap();
        assert_eq!(config.warnings.len(), 1, "{:?}", config.warnings);
        assert!(
            config.warnings[0].contains("old.toml: "),
            "{:?}",
            config.warnings
        );
        let config = read_with_includes("renamed", &text(name), &[]).unwrap();
        assert!(config.warnings.is_empty(), "{:?}", config.warnings);
    }
}

/// A table renamed is still read by its old name, with a warning; by its
/// old name in an include and its new one in the config file, it's one
/// table, merged key by key. What it enforces must not be lost.
#[test]
fn renamed_tables_are_read_by_their_old_names() {
    let old = "[permissions]\nenforce = true\ntray = false\n\
               [[permission]]\nexecutable = \"/usr/bin/grim\"\naccess = \"deny\"\n";
    let new = old
        .replace("[permissions]", "[capture]")
        .replace("[[permission]]", "[[capture-rule]]");
    let by_new = read_with_includes("renamed-tables", &new, &[]).unwrap();
    assert!(by_new.warnings.is_empty(), "{:?}", by_new.warnings);
    assert!(by_new.capture.enforce && !by_new.capture.tray);
    assert_eq!(by_new.capture_rules.len(), 1);
    let include = "include = [\"old.toml\"]\n";
    for (main, included) in [(old, vec![]), (include, vec![("old.toml", old)])] {
        let config = read_with_includes("renamed-tables", main, &included).unwrap();
        assert_eq!(config.capture, by_new.capture);
        assert_eq!(config.capture_rules, by_new.capture_rules);
        let warnings = config.warnings.join("\n");
        assert_eq!(config.warnings.len(), 2, "{warnings}");
        assert!(
            warnings.contains("[permissions] is now called [capture]")
                && warnings.contains("[[permission]] is now called [[capture-rule]]"),
            "{warnings}"
        );
    }
    let config = read_with_includes(
        "renamed-tables",
        &format!("{include}[capture]\ntray = true\n"),
        &[("old.toml", old)],
    )
    .unwrap();
    assert!(config.capture.enforce && config.capture.tray);
    assert_eq!(config.capture_rules, by_new.capture_rules);
    // One file with both is refused, as for a key.
    assert!(read_with_includes("renamed-tables", &format!("{old}{new}"), &[]).is_err());
}

/// A key by its old name in one file and its new name in another (an
/// include written before the rename, the config file after, as Pila
/// Settings writes it) is one key: the later file's, as for any other, with
/// a warning for the old name and, for an include, that the config file
/// overrides it. Not two that serde takes for the same field
/// twice, which refused the whole config.
#[test]
fn a_key_by_its_old_name_in_one_file_and_its_new_in_another_is_one_key() {
    let hide = |main: &str, included: &[(&str, &str)]| {
        let config = read_with_includes("renamed-mixed", main, included).unwrap();
        (config.cursor.hide_after_inactive, config.warnings)
    };
    let old = "[cursor]\nhide-after-inactive-ms = 1000\n";
    let new = "[cursor]\nhide-after-inactive = 1000\n";
    let main = |key: &str| format!("include = [\"a.toml\", \"b.toml\"]\n[cursor]\n{key} = 3000\n");
    // The config file's, whichever name each file uses.
    for (main_key, included) in [
        ("hide-after-inactive", old),
        ("hide-after-inactive-ms", new),
    ] {
        let (ms, warnings) = hide(&main(main_key), &[("a.toml", included)]);
        assert_eq!(ms, 3000, "{main_key} over {included:?}");
        // The old name's, and the include's [cursor] overridden whole.
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[0].contains("hide-after-inactive-ms is now called"),
            "{warnings:?}"
        );
        assert!(
            warnings[1].contains("a.toml: the config file sets everything it sets in [cursor]"),
            "{warnings:?}"
        );
    }
    // Two included files: the later one's.
    let includes = "include = [\"a.toml\", \"b.toml\"]\n";
    let (ms, _) = hide(
        includes,
        &[
            ("a.toml", old),
            ("b.toml", "[cursor]\nhide-after-inactive = 2000\n"),
        ],
    );
    assert_eq!(ms, 2000);
    let (ms, _) = hide(
        includes,
        &[
            ("a.toml", new),
            ("b.toml", "[cursor]\nhide-after-inactive-ms = 2000\n"),
        ],
    );
    assert_eq!(ms, 2000);
    // [animations] too.
    let config = read_with_includes(
        "renamed-mixed",
        "include = [\"a.toml\"]\n[animations]\nslowness = 3.0\n",
        &[("a.toml", "[animations]\nspeed = 2.0\n")],
    )
    .unwrap();
    let alone = Config::from_toml("[animations]\nslowness = 3.0\n", &|_| None).unwrap();
    assert_eq!(config.animations, alone.animations);
    // One file with both names is still refused.
    assert!(read_with_includes(
        "renamed-mixed",
        &format!("{old}hide-after-inactive = 3\n"),
        &[]
    )
    .is_err());
}

#[test]
fn rules_are_read_in_order() {
    use crate::rules::{resolve_layer, resolve_window};
    let config = Config::from_toml(
        r#"
        [[window-rule]]
        app-id = "foot"
        animations = false

        [[layer-rule]]
        namespace = "shell-*"
        blur = true
        "#,
        &no_env,
    )
    .unwrap();
    assert!(
        !resolve_window(&config.window_rules, "foot", "", "").animates(AnimationKind::WindowOpen)
    );
    assert_eq!(
        resolve_layer(&config.layer_rules, "shell-osd").blur,
        Some(true)
    );
    let err = |text| Config::from_toml(text, &no_env).unwrap_err();
    assert!(err("[[window-rule]]\nclass = \"x\"").contains("unknown field"));
    assert!(err("[[layer-rule]]\nnamespace = 3").contains("invalid type"));
}

#[test]
fn workspaces_have_a_count_and_bindings() {
    use WorkspaceTarget::{Back, Index, Next, Prev};
    let config = Config::from_toml("", &no_env).unwrap();
    // config.example.toml's four.
    assert_eq!(config.workspaces, 4);
    let alt = mods(false, true, false, false);
    let alt_shift = mods(false, true, true, false);
    assert_eq!(
        config.action_for(Keysym::_3, &alt),
        Some(Action::Workspace(Index(2)))
    );
    assert_eq!(
        config.action_for(Keysym::_1, &alt_shift),
        Some(Action::MoveToWorkspace(Index(0), false))
    );
    // Only as many digits as there are workspaces.
    assert_eq!(config.action_for(Keysym::_5, &alt), None);
    assert_eq!(config.action_for(Keysym::_5, &alt_shift), None);
    assert_eq!(
        config.action_for(Keysym::Page_Down, &alt),
        Some(Action::Workspace(Next))
    );
    assert_eq!(
        config.action_for(Keysym::Page_Up, &alt_shift),
        Some(Action::MoveToWorkspace(Prev, false))
    );

    let config = Config::from_toml(
        r#"
        workspaces = 6
        [bindings]
        "Mod+F1" = "workspace 6"
        "Mod+F2" = "move-to-workspace-next"
        "#,
        &no_env,
    )
    .unwrap();
    assert_eq!(config.workspaces, 6);
    assert_eq!(
        config.action_for(Keysym::_6, &alt),
        Some(Action::Workspace(Index(5)))
    );
    assert_eq!(config.action_for(Keysym::_7, &alt), None);
    assert_eq!(
        config.action_for(Keysym::F1, &alt),
        Some(Action::Workspace(Index(5)))
    );
    assert_eq!(
        config.action_for(Keysym::F2, &alt),
        Some(Action::MoveToWorkspace(Next, false))
    );

    assert!(Config::from_toml("workspaces = 0", &no_env).is_err());
    assert!(Config::from_toml("workspaces = 33", &no_env).is_err());
    let bad = |action: &str| {
        Config::from_toml(&format!("[bindings]\n\"Mod+F1\" = \"{action}\""), &no_env).is_err()
    };
    assert!(bad("workspace 0"));
    assert!(bad("workspace"));
    assert!(bad("workspaces 2"));
    assert!(bad("move-to-workspace-up"));
    assert!(bad("workspace 2 follow"));
    assert!(bad("move-to-workspace 2 along"));

    // "back": the workspace shown before; "follow": the view goes along.
    let parse = |text| Action::parse(text).unwrap();
    assert_eq!(parse("workspace back"), Some(Action::Workspace(Back)));
    assert_eq!(
        parse("move-to-workspace back"),
        Some(Action::MoveToWorkspace(Back, false))
    );
    assert_eq!(
        parse("move-to-workspace 3 follow"),
        Some(Action::MoveToWorkspace(Index(2), true))
    );
    assert_eq!(
        parse("move-to-workspace-next follow"),
        Some(Action::MoveToWorkspace(Next, true))
    );
}

#[test]
fn switch_layout_takes_next_prev_or_a_number_from_1() {
    use LayoutTarget::{Index, Next, Prev};
    let parse = |text| Action::parse(text).unwrap();
    assert_eq!(
        parse("switch-layout next"),
        Some(Action::SwitchLayout(Next))
    );
    assert_eq!(
        parse("switch-layout prev"),
        Some(Action::SwitchLayout(Prev))
    );
    assert_eq!(
        parse("switch-layout 2"),
        Some(Action::SwitchLayout(Index(1)))
    );
    assert!(Action::parse("switch-layout 0").is_err());
    assert!(Action::parse("switch-layout up").is_err());
}

#[test]
fn the_monitors_power_actions_parse() {
    assert_eq!(
        Action::parse("power-off-monitors").unwrap(),
        Some(Action::PowerOffMonitors)
    );
    assert_eq!(
        Action::parse("power-on-monitors").unwrap(),
        Some(Action::PowerOnMonitors)
    );
}

#[test]
fn gestures_have_defaults_and_can_be_changed() {
    let swipe = |fingers, direction| Gesture { fingers, direction };
    let config = Config::from_toml("", &no_env).unwrap();
    assert_eq!(
        config.gesture_action(swipe(3, SwipeDirection::Left)),
        Some(Action::CycleFocus)
    );
    assert!(config.handles_swipes(3));
    assert!(config.handles_swipes(4));
    assert!(!config.handles_swipes(5));

    let config = Config::from_toml(
        r#"
        [gestures]
        "swipe-3-down" = "minimize"
        "swipe-3-up" = "none"
        "swipe-4-left" = "snap-left"
        "#,
        &no_env,
    )
    .unwrap();
    assert_eq!(
        config.gesture_action(swipe(3, SwipeDirection::Down)),
        Some(Action::Minimize)
    );
    assert_eq!(config.gesture_action(swipe(3, SwipeDirection::Up)), None);
    assert_eq!(
        config.gesture_action(swipe(4, SwipeDirection::Left)),
        Some(Action::Snap(Side::Left))
    );
    assert!(config.handles_swipes(4));

    let err = |text| Config::from_toml(text, &no_env).unwrap_err();
    assert!(err(r#"gestures = { "swipe-2-left" = "close" }"#).contains("unknown gesture"));
    assert!(err(r#"gestures = { "pinch-3-in" = "close" }"#).contains("unknown gesture"));
    assert!(err(r#"gestures = { "swipe-3-left" = "fly" }"#).contains("unknown action"));
}

#[test]
fn toml_1_1_inline_tables_span_lines() {
    // As Pila Settings' toml_edit writes and reads them.
    let text = "gestures = {\n  \"swipe-3-down\" = \"minimize\",\n}\n";
    let config = Config::from_toml(text, &no_env).unwrap();
    assert_eq!(
        config.gesture_action(Gesture {
            fingers: 3,
            direction: SwipeDirection::Down
        }),
        Some(Action::Minimize)
    );
}

#[test]
fn default_mod_applies_only_when_unset() {
    let config = Config::parse("", &no_env, ModKey::Super).unwrap();
    assert_eq!(config.mod_key, ModKey::Super);
    let logo = mods(false, false, false, true);
    assert_eq!(
        config.action_for(Keysym::Return, &logo),
        Some(Action::Terminal)
    );
    let config = Config::parse(r#"mod = "alt""#, &no_env, ModKey::Super).unwrap();
    assert_eq!(config.mod_key, ModKey::Alt);
    let env = |name: &str| (name == "PILA_MOD").then(|| "ctrl".to_string());
    let config = Config::parse("", &env, ModKey::Super).unwrap();
    assert_eq!(config.mod_key, ModKey::Ctrl);
}

#[test]
fn the_removed_internal_display_key_is_refused_by_name() {
    let error = Config::from_toml("disable-internal-display = true", &no_env).unwrap_err();
    assert!(error.contains("disable-internal-display"), "{error}");
}

#[test]
fn the_most_specific_output_section_wins() {
    let config = Config::from_toml(
        r#"
        [[output]]
        name = "DP-1"
        scale = 1.25
        [[output]]
        name = "GSM 27GL850"
        scale = 1.5
        [[output]]
        name = "GSM 27GL850 ABC"
        scale = 2.0
        "#,
        &no_env,
    )
    .unwrap();
    let monitor = |serial: Option<&str>| Monitor {
        make: "GSM".into(),
        model: "27GL850".into(),
        serial: serial.map(str::to_string),
    };
    let scale =
        |name: &str, monitor: Option<&Monitor>| config.output(name, monitor).and_then(|c| c.scale);
    assert_eq!(scale("DP-1", Some(&monitor(Some("ABC")))), Some(2.0));
    assert_eq!(scale("DP-2", Some(&monitor(Some("ABC")))), Some(2.0));
    assert_eq!(scale("DP-1", Some(&monitor(Some("XYZ")))), Some(1.5));
    assert_eq!(scale("DP-1", Some(&monitor(None))), Some(1.5));
    assert_eq!(scale("DP-1", None), Some(1.25));
    assert_eq!(scale("DP-2", None), None);
    let other = Monitor {
        make: "DEL".into(),
        model: "U2720Q".into(),
        serial: None,
    };
    assert_eq!(scale("DP-1", Some(&other)), Some(1.25));
}

/// `allow-when-locked = true` lets a spawn binding run on the lock screen;
/// the example's volume, brightness and media keys have it.
#[test]
fn a_spawn_binding_may_run_while_locked() {
    let none = mods(false, false, false, false);
    let config = Config::from_toml(
        "[bindings]\n\
         \"F6\" = { action = \"spawn yes\", allow-when-locked = true }\n\
         \"F7\" = \"spawn no\"\n",
        &no_env,
    )
    .unwrap();
    assert!(config
        .binding_for(Keysym::F6, &none)
        .is_some_and(|b| b.when_locked));
    assert!(!config
        .binding_for(Keysym::F7, &none)
        .is_some_and(|b| b.when_locked));

    let defaults = Config::from_toml("", &no_env).unwrap();
    for key in [
        Keysym::XF86_AudioRaiseVolume,
        Keysym::XF86_AudioLowerVolume,
        Keysym::XF86_AudioMute,
        Keysym::XF86_AudioMicMute,
        Keysym::XF86_MonBrightnessUp,
        Keysym::XF86_MonBrightnessDown,
        Keysym::XF86_AudioPlay,
        Keysym::XF86_AudioPause,
        Keysym::XF86_AudioNext,
        Keysym::XF86_AudioPrev,
        Keysym::XF86_AudioStop,
    ] {
        assert!(
            defaults
                .binding_for(key, &none)
                .is_some_and(|b| b.when_locked),
            "{key:?}"
        );
    }

    // Other actions would act on what the lock hides.
    let err = Config::from_toml(
        "[bindings]\n\"F8\" = { action = \"close\", allow-when-locked = true }\n",
        &no_env,
    )
    .unwrap_err();
    assert!(err.contains("allow-when-locked"), "{err}");
}

#[test]
fn example_config_is_valid() {
    if let Err(err) = Config::from_toml(EXAMPLE, &no_env) {
        panic!("config.example.toml: {err}");
    }
}

/// The Noctalia preset (`resources/noctalia.toml`, installed next to
/// config.example.toml): valid, Noctalia started, its launcher, lock, rules
/// and permission, and none of the default tools it replaces left running or
/// bound.
#[test]
fn the_noctalia_preset_puts_noctalia_in_the_default_tools_place() {
    let config = Config::from_toml(include_str!("../../resources/noctalia.toml"), &no_env)
        .unwrap_or_else(|err| panic!("resources/noctalia.toml: {err}"));
    assert_eq!(config.autostart, ["noctalia"]);
    assert_eq!(config.gaps, 12);
    assert_eq!(
        config.launcher.as_deref(),
        Some("noctalia msg panel-toggle launcher")
    );
    let spawned: Vec<&str> = config
        .bindings
        .iter()
        .filter_map(|binding| match &binding.action {
            Action::Spawn(command) => Some(command.as_str()),
            _ => None,
        })
        .collect();
    // Locking starts with `noctalia`, the program that holds the lock: once
    // it died, that binding still runs (`Pila::restarts_dead_locker`).
    assert!(
        spawned
            .iter()
            .any(|c| c.starts_with("noctalia ") && c.contains("noctalia msg session lock")),
        "{spawned:?}"
    );
    let replaced = [
        "swaybg",
        "waybar",
        "mako",
        "fuzzel",
        "swayidle",
        "swaylock",
        "grim",
        "wpctl",
        "brightnessctl",
        "playerctl",
    ];
    for command in spawned {
        let program = command.split_whitespace().next().unwrap_or_default();
        assert!(!replaced.contains(&program), "a key still runs {command:?}");
    }
    let panel = crate::rules::resolve_layer(&config.layer_rules, "noctalia-panel");
    assert_eq!(panel.animations, Some(false));
    let settings =
        crate::rules::resolve_window(&config.window_rules, "dev.noctalia.Noctalia", "", "");
    assert_eq!(settings.title_bar, Some(true));
    assert_eq!(
        crate::permissions::evaluate(
            &config.capture_rules,
            &Default::default(),
            Some("/usr/bin/noctalia"),
        ),
        crate::permissions::Decision::Allow
    );
    // Nix's package, in the store, root's; not any `noctalia` the user can
    // write.
    let decide =
        |exe| crate::permissions::evaluate(&config.capture_rules, &Default::default(), Some(exe));
    assert_eq!(
        decide("/nix/store/0123abcd-noctalia-4.1/bin/noctalia"),
        crate::permissions::Decision::Allow
    );
    assert_ne!(
        decide("/home/me/bin/noctalia"),
        crate::permissions::Decision::Allow
    );
    // Noctalia's colors, where its template writes them (the file's own
    // comment, and `the_noctalia_colors_template_sets_every_color`).
    let preset: ConfigFile = toml::from_str(include_str!("../../resources/noctalia.toml")).unwrap();
    assert_eq!(
        preset.include,
        Some(vec!["noctalia-colors.toml".to_string()])
    );
}

#[test]
fn the_manual_and_man_page_list_every_default_binding() {
    let manual = include_str!("../../docs/MANUAL.md");
    let man = include_str!("../../docs/pila.1").replace("\\-", "-");
    let example: ConfigFile = toml::from_str(EXAMPLE).unwrap();
    let defaults = example.bindings.keys().chain(example.gestures.keys());
    for keys in defaults {
        assert!(
            manual.contains(&format!("`{keys}`")),
            "docs/MANUAL.md doesn't list the default {keys:?}"
        );
        assert!(
            man.contains(keys),
            "docs/pila.1 doesn't list the default {keys:?}"
        );
    }
}

/// `config` with its bindings and gestures in one order, for comparing
/// configs whose bindings came in another.
fn sorted(mut config: Config) -> String {
    config.bindings.sort_by_key(|b| format!("{b:?}"));
    config.gestures.sort_by_key(|g| format!("{g:?}"));
    format!("{config:?}")
}

#[test]
fn every_default_comes_from_the_example() {
    // The code has none of its own: each active setting of the example
    // taken out of it leaves an empty file's config without that
    // setting, an error, rather than falling back to a value in the code.
    // Not the bindings, gestures and environment variables (taking one
    // out takes it away), nor
    // `launcher`, `autostart` and `include`, which may be unset (none,
    // nothing), nor
    // the devices' options (unset, libinput's for the device).
    let lines: Vec<&str> = EXAMPLE.lines().collect();
    let mut table = String::new();
    let mut checked = 0;
    for (n, line) in lines.iter().enumerate() {
        if line.starts_with('[') {
            table = line.trim_matches(['[', ']']).to_string();
            continue;
        }
        let Some((key, _)) = line.split_once(" = ") else {
            continue;
        };
        let free = [
            "bindings",
            "gestures",
            "environment",
            "input.touchpad",
            "input.mouse",
            "input.trackpoint",
        ]
        .contains(&table.as_str())
            || (table.is_empty() && ["launcher", "autostart", "include"].contains(&key));
        if line.starts_with('#') || free {
            continue;
        }
        let mut without = lines.clone();
        without.remove(n);
        let err = Config::parse_with("", &without.join("\n"), &no_env, ModKey::Alt)
            .err()
            .unwrap_or_else(|| {
                panic!(
                    "config.example.toml:{}: without {line:?}, the code has a value of its own",
                    n + 1
                )
            });
        let name = if table.is_empty() {
            key.to_string()
        } else {
            format!("{table}.{key}")
        };
        assert!(
            err.contains(&format!("{name} isn't set")) || err.contains(&format!("[{table}]")),
            "config.example.toml:{}: {err}",
            n + 1
        );
        checked += 1;
    }
    // At least as many as config.example.toml had when this was written:
    // the lines are still found.
    assert!(checked >= 38, "only {checked} defaults found");
}

#[test]
fn the_example_as_ones_own_file_changes_nothing() {
    // Pila writes it on the first run: its bindings then come twice,
    // once as the defaults and once as the file's own, to the same end.
    // `-c` too: the example's `autostart` as it is counts as left out.
    let empty = Config::from_toml("", &no_env).unwrap();
    let example = Config::from_toml(EXAMPLE, &no_env).unwrap();
    assert!(example.autostart_is_example);
    assert_eq!(sorted(example), sorted(empty));
}

/// The example's `autostart` as this was written. When it changes, the list
/// it had goes into `EARLIER_EXAMPLE_AUTOSTARTS` (files Pila wrote from it
/// keep it, and `-c` leaves it out), then this takes the new one.
#[test]
fn the_examples_autostart_is_the_one_known() {
    assert_eq!(
        example_autostart(),
        [
            "swaybg",
            "waybar",
            "mako",
            "swayidle -w timeout 900 'swaylock -f' timeout 1200 'pila msg action power-off-monitors' before-sleep 'swaylock -f'",
        ],
        "the example's autostart changed: put the one it had into EARLIER_EXAMPLE_AUTOSTARTS"
    );
}

/// An earlier example's list counts as the example's (`-c` leaves it out);
/// one with a command more, or less, is the user's own. Every list the
/// example had is known, a release's or a build's between them (Pila wrote
/// any of them into a new file), but one a user would write as theirs.
#[test]
fn an_earlier_examples_autostart_counts_as_the_examples() {
    let swayidle_v1 = "swayidle -w timeout 300 'swaylock -f' timeout 600 \
                       'pila msg action power-off-monitors' before-sleep 'swaylock -f'";
    let history: &[&[&str]] = &[
        &["pila-bar"],
        &["pila-bar", "pila-switcher"],
        &["pila-wallpaper", "pila-bar", "pila-switcher"],
        &["waybar", "mako", swayidle_v1],
        &["swaybg", "waybar", "mako", swayidle_v1],
    ];
    for list in history {
        assert!(
            EARLIER_EXAMPLE_AUTOSTARTS.contains(list),
            "{list:?} isn't known"
        );
    }
    // The example had `["waybar"]` for a day, but a user writes it too: it's
    // theirs, and `-c` runs it.
    let waybar = Config::from_toml("autostart = [\"waybar\"]\n", &no_env).unwrap();
    assert!(!waybar.autostart_is_example);
    for earlier in EARLIER_EXAMPLE_AUTOSTARTS {
        let list = earlier.iter().map(|c| format!("{c:?}")).collect::<Vec<_>>();
        let config =
            Config::from_toml(&format!("autostart = [{}]\n", list.join(", ")), &no_env).unwrap();
        assert!(config.autostart_is_example, "{earlier:?}");
        let more = format!("autostart = [{}, \"foot\"]\n", list.join(", "));
        assert!(
            !Config::from_toml(&more, &no_env)
                .unwrap()
                .autostart_is_example
        );
        // Unless that's another list the example had.
        if EARLIER_EXAMPLE_AUTOSTARTS.contains(&&earlier[1..]) {
            continue;
        }
        let less = format!("autostart = [{}]\n", list[1..].join(", "));
        assert!(
            !Config::from_toml(&less, &no_env)
                .unwrap()
                .autostart_is_example
        );
    }
}

#[test]
fn a_file_with_only_some_settings_keeps_the_examples_others() {
    let config = Config::from_toml(
        "workspaces = 6\n[shadow]\nsize = 10\n[input.touchpad]\nnatural-scroll = true\n[bindings]\n\"Mod+X\" = \"close\"\n",
        &no_env,
    )
    .unwrap();
    let example = Config::default();
    assert_eq!(config.workspaces, 6);
    assert_eq!(config.shadow.size, 10);
    assert_eq!(config.shadow.offset, example.shadow.offset);
    assert_eq!(config.input.touchpad.natural_scroll, Some(true));
    assert_eq!(config.input.touchpad.tap, example.input.touchpad.tap);
    let alt = mods(false, true, false, false);
    assert_eq!(
        config.action_for(Keysym::x, &alt),
        Some(Action::CloseFocused)
    );
    assert_eq!(
        config.action_for(Keysym::Return, &alt),
        Some(Action::Terminal)
    );
    // `true` is the example's duration.
    let on = Config::from_toml("[animations]\nwindow-open = true", &no_env).unwrap();
    assert_eq!(on.animations, example.animations);
    // default-bindings = false leaves out the example's bindings.
    let own = Config::from_toml(
        "default-bindings = false\n[bindings]\n\"Mod+X\" = \"close\"\n",
        &no_env,
    )
    .unwrap();
    assert_eq!(own.bindings.len(), 1);
    assert!(own.gestures.is_empty());
}

#[test]
fn the_examples_come_before_the_value_they_would_replace() {
    // In each table, a commented-out `key = ...` comes before the active
    // line of that key, never after it.
    let key_of = |line: &str| -> Option<String> {
        let (key, _) = line.split_once('=')?;
        let key = key.trim();
        let plain = |c: char| c.is_ascii_alphanumeric() || "_-+\"".contains(c);
        (!key.is_empty() && key.chars().all(plain)).then(|| key.to_string())
    };
    let mut table = String::from("the top level");
    let mut active = std::collections::HashSet::new();
    for (number, line) in EXAMPLE.lines().enumerate() {
        if line.starts_with('[') {
            table = line.to_string();
            continue;
        }
        if let Some(example) = line.strip_prefix("# ") {
            if let Some(key) = key_of(example) {
                assert!(
                    !active.contains(&(table.clone(), key.clone())),
                    "line {}: the example of {key} in {table} comes after its active line",
                    number + 1
                );
            }
        } else if let Some(key) = key_of(line) {
            active.insert((table.clone(), key));
        }
    }
}

#[test]
fn example_lines_uncomment_into_their_tables() {
    // A tester took the `#` off a line of the bindings' list, which then
    // sat above [bindings] and so landed in [input.mouse].
    let example = EXAMPLE;
    let uncomment = |line: &str| {
        assert!(example.contains(line), "{line:?} not in the example");
        example.replacen(line, line.trim_start_matches("# "), 1)
    };
    let text = uncomment(r#"# "Mod+Shift+Return" = "spawn kitty -e htop""#);
    let config = Config::from_toml(&text, &no_env)
        .unwrap_or_else(|err| panic!("an example binding uncommented: {err}"));
    assert!(config
        .bindings
        .iter()
        .any(|b| b.action == Action::Spawn("kitty -e htop".into())));
    let text = uncomment(r#"# "swipe-5-left" = "snap-left""#);
    if let Err(err) = Config::from_toml(&text, &no_env) {
        panic!("an example gesture uncommented: {err}");
    }
    let text = uncomment(r#"# LANGUAGE = "zh_CN:zh_Hans:zh"    # e.g."#);
    let config = Config::from_toml(&text, &no_env)
        .unwrap_or_else(|err| panic!("an example variable uncommented: {err}"));
    assert!(config
        .environment
        .contains(&("LANGUAGE".to_string(), Some("zh_CN:zh_Hans:zh".to_string()))));
}

#[test]
fn a_toml_error_starts_with_what_is_wrong() {
    // Notifications show the first lines: they must say what's wrong,
    // not a source snippet.
    let err = Config::from_toml(
        "[input.mouse]\n# natural-scroll = false\n  \"Mod+Return\" = \"terminal\"\n",
        &no_env,
    )
    .unwrap_err();
    let first = err.lines().next().unwrap();
    assert!(first.contains("line 3"), "{err}");
    assert!(first.contains("unknown field `Mod+Return`"), "{err}");
    assert!(err.contains("[bindings]"), "{err}");
    let err = Config::from_toml("[keyboard]\nrepeat-rate = \"x\"\n", &no_env).unwrap_err();
    assert!(!err.contains("[bindings]"), "{err}");
}

#[test]
fn a_bad_action_names_its_binding_as_written() {
    // It used to name the parsed key combo, in Rust's debug form.
    let err = Config::from_toml("[bindings]\n\"Mod+X\" = \"nope\"\n", &no_env).unwrap_err();
    assert!(
        err.starts_with("binding \"Mod+X\": unknown action"),
        "{err}"
    );
    let err = Config::from_toml("[gestures]\n\"swipe-3-up\" = \"nope\"\n", &no_env).unwrap_err();
    assert!(
        err.starts_with("gesture \"swipe-3-up\": unknown action"),
        "{err}"
    );
}

#[test]
fn example_rules_are_valid() {
    // The commented-out rules at the end of config.example.toml, with
    // their `# ` taken off.
    let example = EXAMPLE;
    let start = example
        .find("# [[window-rule]]")
        .expect("the example has rules");
    let rules: String = example[start..]
        .lines()
        .map(|line| {
            line.strip_prefix("# ")
                .unwrap_or(line.trim_start_matches('#'))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let config = match Config::from_toml(&rules, &no_env) {
        Ok(config) => config,
        Err(err) => panic!("config.example.toml's rules: {err}"),
    };
    assert!(config.window_rules.len() >= 3);
    assert!(config.layer_rules.len() >= 2);
    assert!(config.capture_rules.len() >= 2);
}

#[test]
fn permissions_config_and_rules_are_parsed_and_validated() {
    let defaults = Config::default();
    assert!(!defaults.capture.enforce);
    assert!(defaults.capture_rules.is_empty());

    let config = Config::from_toml(
        r#"
        [capture]
        enforce = true

        [[capture-rule]]
        executable = "/usr/bin/grim"
        access = "allow"

        [[capture-rule]]
        executable = "/usr/bin/wf-*"
        access = "ask"

        [[capture-rule]]
        executable = "*"
        access = "deny"
        "#,
        &no_env,
    )
    .unwrap();
    assert!(config.capture.enforce);
    assert_eq!(config.capture_rules.len(), 3);
    assert_eq!(config.capture_rules[0].executable, "/usr/bin/grim");
    assert_eq!(config.capture_rules[0].access, CaptureAccess::Allow);
    assert_eq!(config.capture_rules[1].access, CaptureAccess::Ask);
    assert_eq!(config.capture_rules[2].access, CaptureAccess::Deny);

    let err = |text| Config::from_toml(text, &no_env).unwrap_err();
    assert!(err("[[capture-rule]]\naccess = \"allow\"").contains("no executable"));
    assert!(
        err("[[capture-rule]]\nexecutable = \"  \"\naccess = \"allow\"").contains("no executable")
    );
    assert!(err("[[capture-rule]]\nexecutable = \"/usr/bin/grim\"").contains("no access"));
    assert!(
        err("[[capture-rule]]\nexecutable = \"/usr/bin/grim\"\naccess = \"maybe\"")
            .contains("unknown variant")
    );
}

/// xkbcommon panics on a name with a NUL in it (TOML's "\u0000"), which
/// crashed `--check-config`, the start and a reload: the file is refused
/// instead (found from the `app_shortcuts` fuzz target's crash in a
/// keysym's name).
#[test]
fn a_keymap_name_with_a_nul_is_refused() {
    let no_env = |_: &str| None;
    for key in ["layout", "variant", "model", "options"] {
        let text = format!("[keyboard]\n{key} = \"us\\u0000\"\n");
        let err = Config::from_toml(&text, &no_env).unwrap_err();
        assert!(err.contains(&format!("keyboard.{key}")), "{err}");
    }
}

#[test]
fn keymaps_xkbcommon_doesnt_know_are_found() {
    let kb = |layout: &str| KeyboardConfig {
        layout: layout.into(),
        ..Config::default().keyboard
    };
    assert_eq!(check_keymap(&kb("us")), Ok(()));
    let err = check_keymap(&kb("en")).unwrap_err();
    assert!(err.contains(r#"layout "en""#), "{err}");
}

#[test]
fn keymaps_are_described_by_what_is_set() {
    let kb = KeyboardConfig {
        layout: "en".into(),
        variant: "altgr-intl".into(),
        ..Config::default().keyboard
    };
    assert_eq!(
        keymap_description(&kb),
        r#"layout "en", variant "altgr-intl""#
    );
    let kb = KeyboardConfig {
        layout: "us,es".into(),
        options: Some("grp:alt_shift_toggle".into()),
        ..Config::default().keyboard
    };
    assert_eq!(
        keymap_description(&kb),
        r#"layout "us,es", options "grp:alt_shift_toggle""#
    );
}

#[test]
fn mistakes_are_reported() {
    let err = |text| Config::from_toml(text, &no_env).unwrap_err();
    assert!(err(r#"mod = "hyper""#).contains("unknown modifier"));
    assert!(err(r#"bindings = { "Mod+Nope" = "quit" }"#).contains("unknown key"));
    assert!(err(r#"bindings = { "Mod+Q" = "explode" }"#).contains("unknown action"));
    assert!(err(r#"terminl = "foot""#).contains("unknown field"));
    assert!(err("[[output]]\nname = \"DP-1\"\nscale = 0").contains("outside"));
    assert!(err("[[output]]\nname = \"DP-1\"\nmode = \"big\"").contains("bad mode"));
    assert!(err("[[output]]\nscale = 2").contains("no name"));
    assert!(err("[input.mouse]\naccel-speed = 2.0").contains("outside"));
    assert!(err("[input.touchpad]\nclick-method = \"tap\"").contains("unknown variant"));
    assert!(err("[input.touchpad]\nnatural = true").contains("unknown field"));
    assert!(err("[input.trackpoint]\nscroll-factor = 0").contains("outside"));
    assert!(err("[input.mouse]\nscroll-factor = 11").contains("outside"));
    assert!(err("[input.mouse]\nscroll-method = \"wheel\"").contains("unknown variant"));
}

/// `include`'s files in a fresh directory: the config file's text and each
/// included one's, by name.
fn read_with_includes(
    name: &str,
    config: &str,
    included: &[(&str, &str)],
) -> Result<Config, String> {
    let dir = TempDir::new(name);
    let path = dir.0.join("config.toml");
    std::fs::write(&path, config).unwrap();
    for (file, text) in included {
        std::fs::write(dir.0.join(file), text).unwrap();
    }
    Config::read(Some(&path), ModKey::Alt)
}

#[test]
fn included_tables_merge_and_the_config_file_wins() {
    let config = read_with_includes(
        "include-merge",
        "include = [\"colors.toml\"]\nterminal = \"foot\"\n[colors]\nbar = \"#00ff00\"\n",
        &[(
            "colors.toml",
            "terminal = \"xterm\"\n[colors]\nbar = \"#ff0000\"\ntext = \"#0000ff\"\n",
        )],
    )
    .unwrap();
    assert_eq!(
        config.terminal.as_deref(),
        Some("foot"),
        "the config file's"
    );
    assert_eq!(config.colors.bar, [0.0, 1.0, 0.0, 1.0], "the config file's");
    assert_eq!(config.colors.text, [0.0, 0.0, 1.0], "the included file's");
    // The rest of [colors] is the example's.
    assert_eq!(config.colors.hover, Config::default().colors.hover);
}

/// A binding the config file sets in a table replaces an included file's
/// for the same key whole: none of the included one's flags
/// (`allow-when-locked`, `repeat`) carry over to it.
#[test]
fn a_binding_comes_whole_from_one_file() {
    let config = read_with_includes(
        "include-binding",
        "include = [\"keys.toml\"]\n[bindings]\n\"XF86Calculator\" = { action = \"spawn mine\" }\n",
        &[(
            "keys.toml",
            "[bindings]\n\"XF86Calculator\" = { action = \"spawn theirs\", \
             allow-when-locked = true, repeat = true }\n",
        )],
    )
    .unwrap();
    let binding = config
        .binding_for(Keysym::XF86_Calculator, &ModifiersState::default())
        .unwrap();
    assert_eq!(binding.action, Action::Spawn("mine".into()));
    assert!(!binding.when_locked, "allow-when-locked carried over");
    assert!(!binding.repeat, "repeat carried over");
}

#[test]
fn a_list_comes_whole_from_one_file_and_later_includes_win() {
    let config = read_with_includes(
        "include-lists",
        "include = [\"a.toml\", \"b.toml\"]\nautostart = [\"mako\"]\n",
        &[
            (
                "a.toml",
                "autostart = [\"waybar\", \"swaybg\"]\nlauncher = \"fuzzel\"\n",
            ),
            ("b.toml", "launcher = \"wofi\"\n"),
        ],
    )
    .unwrap();
    assert_eq!(config.autostart, ["mako"]);
    assert_eq!(config.launcher.as_deref(), Some("wofi"));
}

#[test]
fn bindings_come_from_every_file() {
    let config = read_with_includes(
        "include-bindings",
        "include = [\"keys.toml\"]\n[bindings]\n\"Mod+F11\" = \"spawn foot\"\n",
        &[("keys.toml", "[bindings]\n\"Mod+F12\" = \"spawn xterm\"\n")],
    )
    .unwrap();
    assert_eq!(config.bindings.len(), Config::default().bindings.len() + 2);
}

#[test]
fn a_missing_include_is_skipped_but_kept_to_watch() {
    let dir = TempDir::new("include-missing");
    let path = dir.0.join("config.toml");
    std::fs::write(&path, "include = [\"noctalia-colors.toml\"]\n").unwrap();
    let config = Config::read(Some(&path), ModKey::Alt).unwrap();
    assert_eq!(config.colors.bar, Config::default().colors.bar);
    let watched = Config::include_paths(&path);
    assert_eq!(watched.len(), 1);
    assert!(watched[0].ends_with("noctalia-colors.toml"));
}

#[test]
fn include_paths_are_relative_to_the_config_or_home() {
    let dir = Path::new("/etc/pila");
    assert_eq!(
        resolve_include(dir, "a.toml"),
        Path::new("/etc/pila/a.toml")
    );
    assert_eq!(
        resolve_include(dir, "/tmp/a.toml"),
        Path::new("/tmp/a.toml")
    );
    if let Some(home) = std::env::var_os("HOME") {
        assert_eq!(
            resolve_include(dir, "~/a.toml"),
            Path::new(&home).join("a.toml")
        );
    }
    assert_eq!(config_dir(Some(Path::new("config.toml"))), Path::new("."));
}

#[test]
fn an_included_file_includes_nothing() {
    let err = read_with_includes(
        "include-nested",
        "include = [\"a.toml\"]\n",
        &[("a.toml", "include = [\"b.toml\"]\n"), ("b.toml", "")],
    )
    .unwrap_err();
    assert!(err.contains("a.toml: include:"), "{err}");
}

#[test]
fn an_error_in_an_included_file_says_which_and_where() {
    let err = read_with_includes(
        "include-error",
        "include = [\"colors.toml\"]\n",
        &[("colors.toml", "[colors]\n\nbar = 5\n")],
    )
    .unwrap_err();
    assert!(err.contains("colors.toml: line 3"), "{err}");
    let err = read_with_includes(
        "include-bad-color",
        "include = [\"colors.toml\"]\n",
        &[("colors.toml", "[colors]\nbar = \"red\"\n")],
    )
    .unwrap_err();
    assert!(err.contains("colors.bar"), "{err}");
}

#[test]
fn the_watch_follows_include_as_far_as_it_reads() {
    let dir = TempDir::new("include-paths");
    let path = dir.0.join("config.toml");
    // Invalid otherwise (an unknown key), `include` still counts.
    std::fs::write(&path, "include = [\"a.toml\"]\nnot-a-key = 1\n").unwrap();
    assert_eq!(Config::include_paths(&path), [dir.0.join("a.toml")]);
    std::fs::write(&path, "include = 5\n").unwrap();
    assert!(Config::include_paths(&path).is_empty());
}

/// Noctalia's template for Pila's colors (`resources/noctalia-template.toml`),
/// rendered with one color for every token, is a config that sets every
/// `[colors]` key: a new key without its line fails here.
#[test]
fn the_noctalia_colors_template_sets_every_color() {
    let template = include_str!("../../resources/noctalia-template.toml");
    let mut rendered = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        rendered.push_str(&rest[..start]);
        let end = start + rest[start..].find("}}").expect("a closed {{");
        let token = &rest[start + 2..end];
        rendered.push_str(if token.trim().ends_with(".hex_stripped") {
            "102030"
        } else {
            assert!(token.trim().ends_with(".hex"), "{token}: as #rrggbb");
            "#102030"
        });
        rest = &rest[end + 2..];
    }
    rendered.push_str(rest);
    let config = Config::from_toml(&rendered, &no_env)
        .unwrap_or_else(|err| panic!("resources/noctalia-template.toml: {err}\n{rendered}"));
    let table: toml::Table = toml::from_str(&rendered).unwrap();
    let written: Vec<&str> = table["colors"]
        .as_table()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for (key, _) in config.colors.named() {
        assert!(
            written.contains(&key),
            "resources/noctalia-template.toml lacks colors.{key}"
        );
    }
}

/// The `config.toml` Pila writes on first start (the example) sets every
/// color: an `include` added to it changes none, and that's said.
#[test]
fn an_include_the_config_file_overrides_whole_is_a_warning() {
    let config = EXAMPLE.replace("\ninclude = []\n", "\ninclude = [\"colors.toml\"]\n");
    assert_ne!(config, EXAMPLE);
    let read = read_with_includes(
        "include-overridden",
        &config,
        &[(
            "colors.toml",
            "[colors]\nbar = \"#102030\"\ntext = \"#ffffff\"\n",
        )],
    )
    .unwrap();
    assert_eq!(
        read.colors.bar,
        Config::default().colors.bar,
        "the config file's"
    );
    let warning = read.warnings.join("\n");
    assert!(
        warning.contains("colors.toml") && warning.contains("[colors]"),
        "{warning}"
    );
}

/// An included file's table the config file sets only part of, or a key it
/// leaves alone, is no warning.
#[test]
fn an_include_the_config_file_overrides_in_part_is_no_warning() {
    let read = read_with_includes(
        "include-partly",
        "include = [\"colors.toml\"]\nterminal = \"foot\"\n[colors]\nbar = \"#00ff00\"\n",
        &[(
            "colors.toml",
            "launcher = \"wofi\"\n[colors]\nbar = \"#102030\"\ntext = \"#ffffff\"\n",
        )],
    )
    .unwrap();
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    let read = read_with_includes(
        "include-scalar",
        "include = [\"a.toml\"]\nterminal = \"foot\"\n",
        &[("a.toml", "terminal = \"xterm\"\n")],
    )
    .unwrap();
    assert!(
        read.warnings.join("").contains("`terminal`"),
        "{:?}",
        read.warnings
    );
}

#[test]
fn an_output_section_written_reads_back_the_same() {
    use smithay::utils::Transform;
    let config = OutputConfig {
        mode: Some(ModeSpec {
            width: 2560,
            height: 1440,
            refresh_hz: Some(143.912),
        }),
        scale: Some(1.25),
        position: Some((-1280, 40)),
        transform: Some(Transform::Flipped90),
        enabled: Some(false),
        adaptive_sync: Some(true),
        primary: Some(true),
        ..OutputConfig::named("DP-1")
    };
    assert_eq!(OutputFile::from(&config).validate(), Ok(config));
    let bare = OutputConfig::named("eDP-1");
    assert_eq!(OutputFile::from(&bare).validate(), Ok(bare));
    for transform in [
        Transform::Normal,
        Transform::_90,
        Transform::_180,
        Transform::_270,
        Transform::Flipped,
        Transform::Flipped90,
        Transform::Flipped180,
        Transform::Flipped270,
    ] {
        assert_eq!(parse_transform(transform_name(transform)), Ok(transform));
    }
}

/// An included file is read only if it's a regular file, root's or the
/// user's, and no one else may write in it: the user's own group may, a
/// umask of 002 makes it so.
#[test]
fn an_include_is_trusted_only_as_the_users_own() {
    let me = (1000, 1000);
    assert!(trusted_include(true, 1000, 1000, 0o644, me).is_ok());
    assert!(trusted_include(true, 0, 0, 0o644, me).is_ok());
    assert!(trusted_include(true, 1000, 1000, 0o664, me).is_ok());
    assert!(trusted_include(false, 1000, 1000, 0o644, me).is_err());
    assert!(trusted_include(true, 1001, 1000, 0o644, me).is_err());
    assert!(trusted_include(true, 1000, 1000, 0o646, me).is_err());
    assert!(trusted_include(true, 1000, 100, 0o664, me).is_err());
    assert!(trusted_include(true, 0, 0, 0o664, me).is_err());
}

/// An empty or relative `HOME` is no home: `~` paths and the directories
/// under it aren't made relative to wherever Pila started.
#[test]
fn an_empty_or_relative_home_is_none() {
    use std::ffi::OsString;
    assert_eq!(super::absolute_dir(Some(OsString::from(""))), None);
    assert_eq!(super::absolute_dir(Some(OsString::from("home/me"))), None);
    assert_eq!(super::absolute_dir(None), None);
    assert_eq!(
        super::absolute_dir(Some(OsString::from("/home/me"))),
        Some(std::path::PathBuf::from("/home/me"))
    );
}

/// `terminal = ""` is no terminal, like `launcher = ""`: Mod+Return does
/// nothing (and isn't swallowed), and no installed one is looked for.
#[test]
fn an_empty_terminal_is_none() {
    let config = Config::from_toml("terminal = \"  \"\n", &no_env).unwrap();
    assert_eq!(config.terminal_command(), None);
    let alt = mods(false, true, false, false);
    assert_eq!(config.action_for(Keysym::Return, &alt), None);
}

/// Alt's, Super's or Ctrl's own key as a binding's key (`Alt_L`,
/// `Super+Alt_L`) never fires, since a press of one alone waits to be a tap:
/// refused, naming the tap to bind instead. With its own modifier alone it
/// is that tap, whichever side.
#[test]
fn a_modifier_key_as_a_bindings_key_is_refused() {
    let alt = mods(false, true, false, false);
    let config = Config::from_toml("[bindings]\n\"Alt+Alt_R\" = \"maximize\"\n", &no_env).unwrap();
    assert_eq!(
        config
            .tap_binding(Keysym::Alt_R, &alt)
            .map(|b| b.action.clone()),
        Some(Action::ToggleMaximize)
    );
    for key in [
        "Alt_L",
        "Super+Alt_L",
        "Super_R",
        "Shift+Control_L",
        "Meta_R",
    ] {
        let err = Config::from_toml(&format!("[bindings]\n\"{key}\" = \"terminal\"\n"), &no_env)
            .unwrap_err();
        assert!(err.contains("is a modifier"), "{key}: {err}");
    }
}
