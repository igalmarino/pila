//! Pila's configuration for the tools its defaults start (`tool_configs.rs`):
//! the example's own commands (swaybg, waybar, mako, the swayidle line's
//! swaylock and the lock key's, the launcher fuzzel) get it by their command
//! line, from files in the runtime directory, where the user has no
//! configuration of their own for the tool; swaybg gets Pila's wallpaper. Nothing is written where the tools
//! look for the user's. Their colors, the wallpaper's too, are the user's
//! `[colors]`, written again when a reload changes them.

mod common;

use common::{Options, TestPila};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const WAYBAR: &str = include_str!("../resources/tools/waybar/config.jsonc");
const WAYBAR_ICONS: &str = include_str!("../resources/tools/waybar/config-icons.jsonc");
const WAYBAR_STYLE: &str = include_str!("../resources/tools/waybar/style.css");
const FUZZEL: &str = include_str!("../resources/tools/fuzzel/fuzzel.ini");
const MAKO: &str = include_str!("../resources/tools/mako/config");
const SWAYLOCK: &str = include_str!("../resources/tools/swaylock/config");

const TOOLS: &[&str] = &["swaybg", "waybar", "fuzzel", "mako", "swayidle", "swaylock"];

/// A directory of its own for a test: `bin` with stand-ins for `TOOLS` (the
/// whole `PATH`, so nothing else counts as installed) that write their
/// command line to `$XDG_RUNTIME_DIR/ran`, `config` and `home` for
/// `XDG_CONFIG_HOME` and `HOME`, and `data` and `system` for `XDG_DATA_HOME`
/// and `XDG_DATA_DIRS` (no font of the system's counts).
fn sandbox(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pila-tools-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["bin", "config", "home", "data", "system"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    for tool in TOOLS {
        let path = dir.join("bin").join(tool);
        std::fs::write(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"${0##*/}${*:+ $*}\" >> \"$XDG_RUNTIME_DIR/ran\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

/// `template` in `[colors]`' defaults, as Pila writes it.
fn filled(template: &str) -> String {
    let colors = pila::config::Config::from_toml("", &|_| None)
        .unwrap()
        .colors;
    pila::tool_configs::fill(template, &colors)
}

/// The example's `autostart`, as a line of TOML.
fn example_autostart() -> String {
    let commands = pila::config::Config::from_toml("", &|_| None)
        .unwrap()
        .autostart;
    let quoted: Vec<String> = commands.iter().map(|c| format!("{c:?}")).collect();
    format!("autostart = [{}]\n", quoted.join(", "))
}

fn start(dir: &Path, config: &str) -> TestPila {
    TestPila::start_with(Options {
        config: config.into(),
        env: vec![
            ("PATH".into(), dir.join("bin").display().to_string()),
            (
                "XDG_CONFIG_HOME".into(),
                dir.join("config").display().to_string(),
            ),
            ("HOME".into(), dir.join("home").display().to_string()),
            (
                "XDG_DATA_HOME".into(),
                dir.join("data").display().to_string(),
            ),
            (
                "XDG_DATA_DIRS".into(),
                dir.join("system").display().to_string(),
            ),
        ],
        ..Options::default()
    })
}

/// The command lines the stand-ins ran, once there are `count`, sorted.
#[track_caller]
fn ran(pila: &TestPila, count: usize) -> Vec<String> {
    let path = pila.dir.join("ran");
    let started = Instant::now();
    loop {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        if lines.len() >= count {
            lines.sort();
            return lines;
        }
        if started.elapsed() > Duration::from_secs(10) {
            panic!("{lines:?}, not {count} commands:\n{}", pila.log_tail());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The example's commands, with the launcher (Mod+D) after autostart's.
fn run_the_defaults(dir: &Path, config: &str) -> (TestPila, Vec<String>) {
    let mut pila = start(dir, &format!("{}{config}", example_autostart()));
    ran(&pila, 4);
    pila.combo("Super+d");
    let lines = ran(&pila, 5);
    (pila, lines)
}

#[test]
fn the_defaults_get_pilas_configuration_by_their_command_line() {
    let dir = sandbox("flags");
    let (pila, lines) = run_the_defaults(&dir, "");
    let tools = pila.dir.join("pila-tools");
    let t = tools.display();
    assert_eq!(
        lines,
        [
            format!("fuzzel --config={t}/fuzzel/fuzzel.ini"),
            format!("mako -c {t}/mako/config"),
            format!("swaybg -i {t}/swaybg/wallpaper.png -m fit -c 1f2126"),
            format!(
                "swayidle -w timeout 900 swaylock -C {t}/swaylock/config -f timeout 1200 \
                 pila msg action power-off-monitors before-sleep swaylock -C {t}/swaylock/config -f"
            ),
            format!("waybar -c {t}/waybar/config.jsonc -s {t}/waybar/style.css"),
        ]
    );
    let read = |relative: &str| std::fs::read_to_string(tools.join(relative)).unwrap();
    assert_eq!(read("waybar/config.jsonc"), WAYBAR);
    assert_eq!(read("waybar/style.css"), filled(WAYBAR_STYLE));
    assert_eq!(read("fuzzel/fuzzel.ini"), filled(FUZZEL));
    assert_eq!(read("mako/config"), filled(MAKO));
    assert_eq!(read("swaylock/config"), filled(SWAYLOCK));
    let colors = pila::config::Config::from_toml("", &|_| None)
        .unwrap()
        .colors;
    assert_eq!(
        std::fs::read(tools.join("swaybg/wallpaper.png")).unwrap(),
        pila::wallpaper::png(&colors).unwrap()
    );
    // Nothing where the tools look for the user's.
    for tool in ["waybar", "fuzzel", "mako", "swaylock"] {
        assert!(!dir.join("config").join(tool).exists(), "{tool}");
    }
    for own in [".mako", ".swaylock"] {
        assert!(!dir.join("home").join(own).exists(), "{own}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A configuration of the user's own for a tool, wherever that tool reads
/// one (an older name, the home directory, a broken link too), starts it as
/// written.
#[test]
fn a_tools_own_configuration_wins() {
    let dir = sandbox("own");
    let config = dir.join("config");
    std::fs::create_dir_all(config.join("waybar")).unwrap();
    std::fs::write(config.join("waybar/config"), "{}").unwrap();
    std::fs::create_dir_all(config.join("fuzzel")).unwrap();
    std::os::unix::fs::symlink(dir.join("nowhere"), config.join("fuzzel/fuzzel.ini")).unwrap();
    for own in [".swaylock", ".mako"] {
        std::fs::create_dir_all(dir.join("home").join(own)).unwrap();
        std::fs::write(dir.join("home").join(own).join("config"), "").unwrap();
    }
    let (pila, lines) = run_the_defaults(&dir, "");
    // swaybg reads no file of the user's: it always gets the wallpaper.
    let t = pila.dir.join("pila-tools");
    assert_eq!(
        lines,
        [
            "fuzzel".to_string(),
            "mako".to_string(),
            format!(
                "swaybg -i {}/swaybg/wallpaper.png -m fit -c 1f2126",
                t.display()
            ),
            "swayidle -w timeout 900 swaylock -f timeout 1200 \
             pila msg action power-off-monitors before-sleep swaylock -f"
                .to_string(),
            "waybar".to_string(),
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A style of the user's own for waybar, alone, restyles Pila's bar; a
/// configuration alone starts it as written, Pila's style being for Pila's
/// modules (`a_tools_own_configuration_wins`).
#[test]
fn a_waybar_style_of_ones_own_restyles_pilas_bar() {
    for style in ["style.css", "style-dark.css"] {
        let dir = sandbox(&format!("own-{style}"));
        let waybar = dir.join("config/waybar");
        std::fs::create_dir_all(&waybar).unwrap();
        std::fs::write(waybar.join(style), "").unwrap();
        let (pila, lines) = run_the_defaults(&dir, "");
        let t = pila.dir.join("pila-tools");
        assert_eq!(
            lines.last().unwrap(),
            &format!("waybar -c {}/waybar/config.jsonc", t.display()),
            "{style}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The lock key's swaylock (`Mod+L`) gets the same look as swayidle's.
#[test]
fn the_lock_key_gets_pilas_configuration_too() {
    let dir = sandbox("lock");
    let mut pila = start(&dir, "");
    pila.combo("Super+l");
    let t = pila.dir.join("pila-tools");
    assert_eq!(
        ran(&pila, 1),
        [format!("swaylock -C {}/swaylock/config -f", t.display())]
    );
    assert_eq!(
        std::fs::read_to_string(t.join("swaylock/config")).unwrap(),
        filled(SWAYLOCK)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tool_configs_false_starts_them_as_written() {
    let dir = sandbox("off");
    let (pila, lines) = run_the_defaults(&dir, "tool-configs = false\n");
    assert_eq!(lines[0], "fuzzel");
    assert_eq!(lines[1], "mako");
    assert_eq!(lines[2], "swaybg");
    assert_eq!(lines[4], "waybar");
    assert!(!pila.dir.join("pila-tools").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `tool-configs` turned on by a reload: the configurations are written
/// then, off the event loop (fonts read, a wallpaper drawn), not at the next
/// launch, which then gets them.
#[test]
fn tool_configs_turned_on_by_a_reload_are_written_at_once() {
    let dir = sandbox("reload-on");
    let mut pila = start(
        &dir,
        "tool-configs = false
",
    );
    assert!(!pila.dir.join("pila-tools").exists());
    pila.write_config("tool-configs = true\n");
    pila.wait_log("config reloaded");
    let fuzzel = pila.dir.join("pila-tools/fuzzel/fuzzel.ini");
    let started = Instant::now();
    while !fuzzel.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "not written before a launch"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // Once the event loop has them (the thread's answer), a launch gets them.
    for count in 1.. {
        pila.combo("Super+d");
        let lines = ran(&pila, count);
        if lines.iter().any(|l| l.starts_with("fuzzel --config=")) {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "{lines:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Only the example's own commands: one written differently is the user's
/// choice, and runs as written.
#[test]
fn a_command_of_ones_own_runs_as_written() {
    let dir = sandbox("mine");
    let mut pila = start(
        &dir,
        "autostart = [\"waybar -l debug\"]\nlauncher = \"fuzzel --width 50\"\n",
    );
    ran(&pila, 1);
    pila.combo("Super+d");
    assert_eq!(ran(&pila, 2), ["fuzzel --width 50", "waybar -l debug"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// With Font Awesome installed (here a file named as Arch's, in the system's
/// font directory), waybar gets the configuration with symbols; the style is
/// the same.
#[test]
fn waybar_gets_symbols_where_font_awesome_is_installed() {
    let dir = sandbox("icons");
    let fonts = dir.join("system/fonts/OTF");
    std::fs::create_dir_all(&fonts).unwrap();
    std::fs::write(fonts.join("Font Awesome 7 Free-Solid-900.otf"), "").unwrap();
    let pila = start(&dir, &example_autostart());
    ran(&pila, 4);
    let tools = pila.dir.join("pila-tools");
    assert_eq!(
        std::fs::read_to_string(tools.join("waybar/config.jsonc")).unwrap(),
        WAYBAR_ICONS
    );
    assert_eq!(
        std::fs::read_to_string(tools.join("waybar/style.css")).unwrap(),
        filled(WAYBAR_STYLE)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The tools take the user's `[colors]`, the wallpaper too, and a reload that
/// changes them writes the files again (for each tool's next start: fuzzel's
/// at the next Mod+D).
#[test]
fn the_tools_follow_the_users_colors() {
    let dir = sandbox("colors");
    let colors = |toml: &str| {
        pila::config::Config::from_toml(toml, &|_| None)
            .unwrap()
            .colors
    };
    let first = "[colors]\nbar-inactive = \"#123456\"\nbackground = \"#101010\"\n";
    let mut pila = start(&dir, &format!("{}{first}", example_autostart()));
    ran(&pila, 4);
    let fuzzel = pila.dir.join("pila-tools/fuzzel/fuzzel.ini");
    let mako = pila.dir.join("pila-tools/mako/config");
    let wallpaper = pila.dir.join("pila-tools/swaybg/wallpaper.png");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap();
    assert!(read(&fuzzel).contains("\nbackground=123456ff\n"));
    assert!(read(&mako).contains("\nbackground-color=#123456\n"));
    assert_eq!(
        std::fs::read(&wallpaper).unwrap(),
        pila::wallpaper::png(&colors(first)).unwrap()
    );

    let second = "[colors]\nbar-inactive = \"#654321\"\nbackground = \"#202020\"\n";
    pila.write_config(&format!("{}{second}", example_autostart()));
    pila.wait_log("config reloaded");
    // The wallpaper is written last.
    let expected = pila::wallpaper::png(&colors(second)).unwrap();
    let started = Instant::now();
    while std::fs::read(&wallpaper).unwrap() != expected {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the wallpaper isn't rewritten"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(read(&fuzzel).contains("\nbackground=654321ff\n"));
    assert!(read(&mako).contains("\nbackground-color=#654321\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Turning `tool-configs` off, changing `[colors]`, and turning `tool-configs`
/// back on rewrites the tool config files in the new colors.
#[test]
fn tool_configs_reenabled_after_a_color_change_rewrite_in_the_new_colors() {
    let dir = sandbox("reenable-colors");
    let first = "tool-configs = true\n[colors]\nbar-inactive = \"#123456\"\n";
    let mut pila = start(&dir, &format!("{}{first}", example_autostart()));
    ran(&pila, 4);
    let fuzzel = pila.dir.join("pila-tools/fuzzel/fuzzel.ini");
    assert!(std::fs::read_to_string(&fuzzel)
        .unwrap()
        .contains("\nbackground=123456ff\n"));

    let reloads = |p: &TestPila| p.log().matches("config reloaded").count();
    let wait_reload = |p: &TestPila, before: usize| {
        let started = Instant::now();
        while reloads(p) <= before {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "{}",
                p.log_tail()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    let n = reloads(&pila);
    pila.write_config(&format!(
        "{}tool-configs = false\n[colors]\nbar-inactive = \"#654321\"\n",
        example_autostart()
    ));
    wait_reload(&pila, n);
    let n = reloads(&pila);
    pila.write_config(&format!(
        "{}tool-configs = true\n[colors]\nbar-inactive = \"#654321\"\n",
        example_autostart()
    ));
    wait_reload(&pila, n);

    let started = Instant::now();
    loop {
        if std::fs::read_to_string(&fuzzel)
            .unwrap()
            .contains("\nbackground=654321ff\n")
        {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "fuzzel.ini stayed on old colors:\n{}",
            std::fs::read_to_string(&fuzzel).unwrap()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
