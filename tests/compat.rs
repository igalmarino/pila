//! What users and other programs rely on breaks only on purpose: a config
//! with every key Pila takes (`tests/fixtures/every-key.toml`), every
//! action's name and every field of `pila msg --json`'s answers and events
//! (`docs/IPC.md`, "Stability guarantees"). These fail when something is
//! taken away or renamed; a break meant (CONTRIBUTING.md, "Compatibility")
//! takes its line out here.

mod common;

use common::*;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const EVERY_KEY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/every-key.toml");

/// `pila --check-config --config <path>`: whether it passed, and what it said.
fn check_config(path: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_pila"))
        .args(["--check-config", "--config"])
        .arg(path)
        .output()
        .expect("run pila --check-config");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// What `pila --check-config` says about a config of `text`.
fn check_text(name: &str, text: &str) -> String {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("compat-{}-{name}.toml", std::process::id()));
    std::fs::write(&path, text).unwrap();
    let (passed, said) = check_config(&path);
    std::fs::remove_file(&path).ok();
    assert!(!passed, "{name}: {text:?} passed");
    said
}

/// The keys a table takes, from what Pila says about one it doesn't know.
fn known_keys(table: &str, header: &str) -> BTreeSet<String> {
    let said = check_text(table, &format!("{header}\nzzz-not-a-key = 1\n"));
    let expected = said
        .split_once("expected")
        .unwrap_or_else(|| panic!("{table}: no list of keys in {said:?}"))
        .1;
    expected
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

fn every_key() -> toml::Table {
    let text = std::fs::read_to_string(EVERY_KEY).unwrap();
    text.parse().expect("every-key.toml is TOML")
}

/// The keys `path` (`input.mouse`, or `window-rule` for all of them) has in
/// every-key.toml.
fn keys_written(config: &toml::Table, path: &str) -> BTreeSet<String> {
    let mut tables = vec![config];
    for part in path.split('.').filter(|p| !p.is_empty()) {
        tables = tables
            .into_iter()
            .flat_map(|t| match t.get(part) {
                Some(toml::Value::Table(table)) => vec![table],
                Some(toml::Value::Array(items)) => {
                    items.iter().filter_map(|i| i.as_table()).collect()
                }
                _ => vec![],
            })
            .collect();
    }
    tables.iter().flat_map(|t| t.keys().cloned()).collect()
}

#[test]
fn a_config_with_every_key_still_checks() {
    let (passed, said) = check_config(Path::new(EVERY_KEY));
    assert!(passed, "{said}");
}

#[test]
fn the_config_with_every_key_has_every_key() {
    let config = every_key();
    let tables = [
        ("", ""),
        ("shadow", "[shadow]"),
        ("colors", "[colors]"),
        ("animations", "[animations]"),
        ("cursor", "[cursor]"),
        ("idle", "[idle]"),
        ("wallpaper", "[wallpaper]"),
        ("keyboard", "[keyboard]"),
        ("input", "[input]"),
        ("input.touchpad", "[input.touchpad]"),
        ("input.mouse", "[input.mouse]"),
        ("input.trackpoint", "[input.trackpoint]"),
        ("output", "[[output]]\nname = \"X\""),
        ("permissions", "[permissions]"),
        (
            "permission",
            "[[permission]]\nexecutable = \"/usr/bin/grim\"\naccess = \"allow\"",
        ),
        ("window-rule", "[[window-rule]]"),
        ("layer-rule", "[[layer-rule]]"),
        ("xwayland", "[xwayland]"),
        ("overview", "[overview]"),
    ];
    // Each table the example has, set or commented out, is in the list:
    // one left out had its new keys go unchecked. Those whose keys are the
    // user's (variables, key combos, gestures) aside.
    let example =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/config.example.toml"))
            .unwrap();
    for line in example.lines() {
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
        if ["environment", "bindings", "gestures"].contains(&name) {
            continue;
        }
        assert!(
            tables.iter().any(|(path, _)| *path == name),
            "config.example.toml has [{name}], which this test doesn't check"
        );
    }
    for (path, header) in tables {
        let known = known_keys(path, header);
        assert!(!known.is_empty(), "[{path}]: {known:?}");
        let written = keys_written(&config, path);
        // An old name still read (`config::RENAMED`) goes with the new one.
        let old: BTreeSet<String> = pila::config::RENAMED
            .iter()
            .filter(|(at, _, _)| *at == path)
            .map(|(_, _, old)| old.to_string())
            .collect();
        let missing: Vec<_> = known
            .difference(&written)
            .filter(|k| !old.contains(*k))
            .collect();
        assert!(
            missing.is_empty(),
            "tests/fixtures/every-key.toml lacks {missing:?} in [{path}]: add them"
        );
    }
}

#[test]
fn the_config_with_every_key_binds_every_action() {
    let said = check_text("action", "[bindings]\n\"Mod+X\" = \"not-an-action\"\n");
    let list = said
        .rsplit_once(" (")
        .and_then(|(_, list)| list.strip_suffix(" or none)\n"))
        .unwrap_or_else(|| panic!("no list of actions in {said:?}"));
    let config = every_key();
    let bound: Vec<&str> = config["bindings"]
        .as_table()
        .unwrap()
        .values()
        .filter_map(|v| v.as_str())
        .collect();
    let names: Vec<&str> = list
        .split(", ")
        .map(|a| a.split(' ').next().unwrap())
        .collect();
    assert!(names.len() > 30, "{names:?}");
    for name in names {
        let is_bound = bound.iter().any(|action| {
            *action == name
                || action.starts_with(&format!("{name} "))
                || action.starts_with(&format!("{name}-"))
        });
        assert!(
            is_bound,
            "tests/fixtures/every-key.toml binds no {name:?}: add it under [bindings]"
        );
    }
}

/// The fields each kind of object has, as `docs/IPC.md` lists them. A field
/// goes from here only on purpose, as a break (`compat-snapshot.txt`).
const WINDOW: &[&str] = &[
    "id",
    "app_id",
    "title",
    "workspace",
    "output",
    "focused",
    "x",
    "y",
    "width",
    "height",
    "minimized",
    "maximized",
    "fullscreen",
    "snapped",
    "always_on_top",
    "all_workspaces",
    "urgent",
    "not_responding",
    "x11",
];
const OUTPUT: &[&str] = &[
    "name",
    "make",
    "model",
    "x",
    "y",
    "width",
    "height",
    "refresh",
    "scale",
    "transform",
    "focused",
    "power",
];
const WORKSPACE: &[&str] = &["index", "active", "windows"];
const LAYER: &[&str] = &[
    "namespace",
    "layer",
    "output",
    "x",
    "y",
    "width",
    "height",
    "exclusive_zone",
    "keyboard_interactivity",
    "focused",
];
const LAYOUT: &[&str] = &["index", "name", "active"];
/// A window switch in progress (null when there's none).
const SWITCH: &[&str] = &["windows", "selected", "output"];
const CONFIG: &[&str] = &["error", "warnings"];
const COLORS: &[&str] = &[
    "bar",
    "bar_inactive",
    "bar_urgent",
    "icon",
    "icon_inactive",
    "hover",
    "hover_icon",
    "close_hover",
    "close_hover_icon",
    "background",
    "snap_preview",
];

#[track_caller]
fn has_fields(what: &str, object: &Value, fields: &[&str]) {
    for field in fields {
        assert!(
            object.get(field).is_some(),
            "{what} lost {field:?}: {object:#}"
        );
    }
}

/// Every object of `list`, which mustn't be empty, has `fields`.
#[track_caller]
fn all_have(what: &str, list: &Value, fields: &[&str]) {
    let items = list.as_array().unwrap_or_else(|| panic!("{what}: {list}"));
    assert!(!items.is_empty(), "{what}: none to check");
    for item in items {
        has_fields(what, item, fields);
    }
}

/// A connection to `pila`'s IPC socket.
struct Ipc {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Ipc {
    fn connect(pila: &TestPila) -> Self {
        let (writer, reader) = pila.ipc_connect();
        Ipc { writer, reader }
    }

    fn line(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("bad line: {line:?}"))
    }

    /// The answer to `request`, which must succeed with `protocol` 3 (2
    /// since `capture-permissions` and `forget-capture-permission` went, 3
    /// since `screen-shares`' `shares` is `target`).
    #[track_caller]
    fn ask(&mut self, request: Value) -> Value {
        let mut text = request.to_string();
        text.push('\n');
        self.writer.write_all(text.as_bytes()).unwrap();
        let answer = self.line();
        assert_eq!(answer["ok"], true, "{request}: {answer}");
        assert_eq!(answer["protocol"], 3, "{request}: {answer}");
        answer
    }
}

#[test]
fn ipc_answers_and_events_keep_their_fields() {
    let mut pila = TestPila::start_with(Options {
        config: "[keyboard]\nlayout = \"us,de\"\n".into(),
        ..Options::default()
    });
    let client = pila.client();
    client.window("a").title("A").create();
    pila.wait_focus("a");
    client.window("b").create();
    pila.wait_focus("b");
    let (bar, _) = client.layer_surface(
        "bar",
        &common::protocols::LayerSpec::default(),
        [255, 0, 0, 255],
    );
    client.wait_surface_configured(bar);
    pila.settle();
    let mut ipc = Ipc::connect(&pila);
    let ask = |ipc: &mut Ipc, request: &str| ipc.ask(serde_json::json!({ "request": request }));

    let version = ask(&mut ipc, "version");
    assert!(version["version"].is_string(), "{version}");
    all_have("a window", &ask(&mut ipc, "windows")["windows"], WINDOW);
    has_fields(
        "the focused window",
        &ask(&mut ipc, "focused")["window"],
        WINDOW,
    );
    all_have("an output", &ask(&mut ipc, "outputs")["outputs"], OUTPUT);
    all_have(
        "a workspace",
        &ask(&mut ipc, "workspaces")["workspaces"],
        WORKSPACE,
    );
    all_have(
        "a keyboard layout",
        &ask(&mut ipc, "keyboard")["layouts"],
        LAYOUT,
    );
    has_fields("the colors", &ask(&mut ipc, "colors")["colors"], COLORS);
    has_fields("the config", &ask(&mut ipc, "config")["config"], CONFIG);
    all_have("a layer surface", &ask(&mut ipc, "layers")["layers"], LAYER);
    // Its objects' fields need the portal: `portal::a_share_remembered_is_shared_again_without_asking`.
    assert!(ask(&mut ipc, "screen-shares")["screen_shares"].is_array());
    // Its objects' fields need a prompt answered:
    // `permissions::prompt_allows_and_denies_capture_and_blocks_app_input`.
    // Its objects' fields: `input_protocols::pila_msg_lists_what_keeps_the_screen_on`.
    assert!(ask(&mut ipc, "idle-inhibitors")["idle_inhibitors"].is_array());
    // Its objects' fields need a capture:
    // `capture::an_output_being_captured_is_listed_and_lit_on_the_screen_alone`.
    assert!(ask(&mut ipc, "captures")["captures"].is_array());
    // `null` until a capture ends: `capture::the_last_capture_is_named_after_it_ends`.
    assert!(ask(&mut ipc, "captures").get("last").is_some());
    assert!(ask(&mut ipc, "switch")["switch"].is_null());
    pila.key_press("Alt");
    pila.key("Tab");
    pila.wait_focus("a");
    has_fields("a switch", &ask(&mut ipc, "switch")["switch"], SWITCH);
    pila.key_release("Alt");
    pila.wait("the switch to end", |s| s["switch"].is_null());

    let kinds = [
        "windows",
        "workspaces",
        "outputs",
        "keyboard",
        "colors",
        "switch",
        "captures",
        "config",
        "layers",
    ];
    ipc.ask(serde_json::json!({ "request": "subscribe", "events": kinds }));
    let mut seen = BTreeSet::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while seen.len() < kinds.len() {
        assert!(Instant::now() < deadline, "events seen: {seen:?}");
        let event = ipc.line();
        let kind = event["event"].as_str().unwrap_or_default().to_string();
        match kind.as_str() {
            "windows" => all_have("a window event", &event["windows"], WINDOW),
            "workspaces" => all_have("a workspaces event", &event["workspaces"], WORKSPACE),
            "outputs" => all_have("an outputs event", &event["outputs"], OUTPUT),
            "keyboard" => all_have("a keyboard event", &event["layouts"], LAYOUT),
            "colors" => has_fields("a colors event", &event["colors"], COLORS),
            "config" => has_fields("a config event", &event["config"], CONFIG),
            "layers" => all_have("a layers event", &event["layers"], LAYER),
            "captures" => {
                assert!(event["captures"].is_array(), "{event}");
                assert!(event.get("last").is_some(), "{event}");
            }
            "switch" => {
                let switch = &event["switch"];
                if !switch.is_null() {
                    has_fields("a switch event", switch, SWITCH);
                }
            }
            _ => panic!("unknown event: {event}"),
        }
        seen.insert(kind);
    }
}

// --- Breaks on purpose only ----------------------------------------------------

const SNAPSHOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/compat-snapshot.txt"
);

/// What users' configs and scripts rely on, one per line: every key of
/// every-key.toml (`config input.mouse.accel-speed`), every action it binds
/// (`action maximize`) and every IPC field listed above (`ipc window
/// app_id`).
fn relied_on() -> BTreeSet<String> {
    fn walk(path: &str, table: &toml::Table, out: &mut BTreeSet<String>) {
        for (key, value) in table {
            let at = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            match value {
                // Their keys are the user's (key combos, gestures); their
                // values, actions.
                // Its keys are variables' names, the user's.
                toml::Value::Table(_) if path.is_empty() && key == "environment" => {
                    out.insert(format!("config {key}"));
                }
                toml::Value::Table(t)
                    if path.is_empty() && ["bindings", "gestures"].contains(&key.as_str()) =>
                {
                    for action in t.values().filter_map(|v| v.as_str()) {
                        let name = action.split_whitespace().next().unwrap_or(action);
                        out.insert(format!("action {name}"));
                    }
                }
                toml::Value::Table(t) => walk(&at, t, out),
                toml::Value::Array(items)
                    if items.iter().all(|i| i.is_table()) && !items.is_empty() =>
                {
                    for item in items.iter().filter_map(|i| i.as_table()) {
                        walk(&at, item, out);
                    }
                }
                _ => {
                    out.insert(format!("config {at}"));
                }
            }
        }
    }
    let mut out = BTreeSet::new();
    walk("", &every_key(), &mut out);
    let lists: [(&str, &[&str]); 8] = [
        ("window", WINDOW),
        ("layer", LAYER),
        ("output", OUTPUT),
        ("workspace", WORKSPACE),
        ("layout", LAYOUT),
        ("switch", SWITCH),
        ("config", CONFIG),
        ("colors", COLORS),
    ];
    for (kind, fields) in lists {
        for field in fields {
            out.insert(format!("ipc {kind} {field}"));
        }
    }
    out
}

/// The text of CHANGELOG.md's `(breaking)` entries under Unreleased.
fn breaking_notes() -> String {
    let changelog =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/CHANGELOG.md")).unwrap();
    let unreleased = changelog
        .split("\n## ")
        .find(|section| section.starts_with("Unreleased"))
        .unwrap_or("");
    unreleased
        .split("\n- ")
        .filter(|entry| entry.contains("(breaking)"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Nothing users rely on goes without a `(breaking)` entry under Unreleased
/// in CHANGELOG.md naming it (CONTRIBUTING.md, "Compatibility"):
/// `compat-snapshot.txt` holds what they relied on last, and
/// `PILA_UPDATE_COMPAT=1 cargo test --test compat` writes it again (for an
/// addition, or a removal noted).
#[test]
fn nothing_relied_on_goes_without_a_breaking_note() {
    let now = relied_on();
    let before: BTreeSet<String> = std::fs::read_to_string(SNAPSHOT)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::to_string)
        .collect();
    let notes = breaking_notes();
    let unnoted: Vec<&String> = before
        .difference(&now)
        .filter(|entry| {
            let name = entry.rsplit([' ', '.']).next().unwrap_or(entry);
            !notes.contains(name)
        })
        .collect();
    assert!(
        unnoted.is_empty(),
        "gone with no (breaking) entry under Unreleased in CHANGELOG.md naming them: \
         {unnoted:?} (CONTRIBUTING.md, \"Compatibility\")"
    );
    if now == before {
        return;
    }
    if std::env::var("PILA_UPDATE_COMPAT").is_ok_and(|v| v == "1") {
        let mut text: String = now.iter().map(|line| format!("{line}\n")).collect();
        text.insert_str(
            0,
            "# What users' configs and scripts rely on (tests/compat.rs).\n",
        );
        std::fs::write(SNAPSHOT, text).unwrap();
        return;
    }
    let added: Vec<_> = now.difference(&before).collect();
    let gone: Vec<_> = before.difference(&now).collect();
    panic!(
        "tests/fixtures/compat-snapshot.txt is out of date (added {added:?}, gone {gone:?}): \
         PILA_UPDATE_COMPAT=1 cargo test --test compat"
    );
}
