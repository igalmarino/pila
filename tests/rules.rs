//! Window and layer rules: matching (app id, title, tag, wildcards, all
//! matchers), merging, every window property, re-resolving on reload.

mod common;

use common::client::{states, Decorations, KdeMode};
use common::*;
use wayland_protocols::xdg::toplevel_tag::v1::client::xdg_toplevel_tag_manager_v1::XdgToplevelTagManagerV1;
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, zwlr_output_power_v1::Mode,
};

fn open(pila: &mut TestPila, client: &Client, app_id: &str, title: &str) -> Value {
    client.window(app_id).title(title).size(400, 300).create();
    pila.wait_window(app_id)
}

#[test]
fn a_rule_sizes_and_places_a_window() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"sized\"\nopen-size = [640, 400]\nopen-position = [50, 60]\n",
    );
    let client = pila.client();
    let a = client.window("sized").size(400, 300).create();
    let w = pila.wait_window("sized");
    // Its first configure carries the size.
    assert_eq!(client.configures(a)[0].size, (640, 400));
    // The position is the top-left of the title bar.
    assert_eq!(rect(&w["geometry"]), (50, 60 + BAR, 640, 400));
    pila.wait_log("placed by rule x=50 y=60");
}

#[test]
fn a_rule_opens_a_window_maximized_or_fullscreen() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"max\"\nopen-maximized = true\n\n\
         [[window-rule]]\napp-id = \"full\"\nopen-fullscreen = true\n",
    );
    let client = pila.client();
    client.window("max").create();
    pila.wait("max maximized", |s| {
        window_in(s, "max").is_some_and(|w| {
            w["maximized"] == true && rect(&w["geometry"]) == (0, BAR, 1280, 800 - BAR)
        })
    });
    client.window("full").create();
    pila.wait("full fullscreen", |s| {
        window_in(s, "full")
            .is_some_and(|w| w["fullscreen"] == true && rect(&w["geometry"]) == (0, 0, 1280, 800))
    });
}

/// `app-id = ""` matches a window that sets no app id (as some toolkits'
/// apps, a Slint greeter among them), and only such a window.
#[test]
fn an_empty_app_id_matches_only_a_window_that_sets_none() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"\"\nopen-maximized = true\ntitle-bar = false\n",
    );
    let client = pila.client();
    client.window("named").create();
    let named = pila.wait_window("named");
    assert_eq!(named["maximized"], false);
    assert_eq!(named["title_bar"], true);
    client.window("").title("greeter").create();
    pila.wait("the window with no app id maximized, no title bar", |s| {
        window_in(s, "").is_some_and(|w| {
            w["title"] == "greeter"
                && w["maximized"] == true
                && w["title_bar"] == false
                && rect(&w["geometry"]) == (0, 0, 1280, 800)
        })
    });
}

#[test]
fn a_rule_opens_a_window_on_another_workspace_unfocused() {
    let mut pila =
        TestPila::with_config("[[window-rule]]\napp-id = \"elsewhere\"\nopen-on-workspace = 3\n");
    let client = pila.client();
    client.window("here").create();
    pila.wait_focus("here");
    client.window("elsewhere").create();
    let state = pila.wait("elsewhere parked", |s| {
        window_in(s, "elsewhere").is_some_and(|w| w["workspace"] == 3)
    });
    assert_eq!(state["workspace"], 1);
    assert_eq!(state["focused"], "here");
    assert_eq!(window_in(&state, "elsewhere").unwrap()["mapped"], false);
    pila.combo("Super+3");
    pila.wait_focus("elsewhere");
}

#[test]
fn title_bar_false_draws_no_bar_on_a_server_side_window() {
    let mut pila = TestPila::with_config("[[window-rule]]\napp-id = \"bare\"\ntitle-bar = false\n");
    let client = pila.client();
    let a = client.window("bare").size(400, 300).create();
    let w = pila.wait_window("bare");
    assert_eq!(w["ssd"], true);
    assert_eq!(w["title_bar"], false);
    // Centered without room for a bar.
    assert_eq!(rect(&w["geometry"]), (440, 250, 400, 300));
    client.wait("decoration mode", |s| s.windows[a.0].server_side.is_some());
    assert_eq!(client.with_window(a, |w| w.server_side), Some(true));
}

/// `title-bar = true` on a window that draws its own decorations and never
/// binds xdg-decoration (as some shells' settings windows): Pila's title bar,
/// its buttons and its border, to maximize and resize it with the mouse.
#[test]
fn title_bar_true_decorates_a_window_that_draws_its_own() {
    let mut pila = TestPila::with_config("[[window-rule]]\napp-id = \"own\"\ntitle-bar = true\n");
    let client = pila.client();
    let a = client
        .window("own")
        .size(400, 300)
        .decorations(Decorations::Client)
        .create();
    let w = pila.wait_window("own");
    assert_eq!(w["ssd"], true);
    assert_eq!(w["title_bar"], true);
    // Centered with room for its bar.
    let (x, y, w, h) = rect(&w["geometry"]);
    assert_eq!((x, y, w, h), (440, 264, 400, 300));
    pila.settle();
    client.roundtrip();
    // Its left border resizes it.
    pila.move_to((x - 3) as f64, (y + h / 2) as f64);
    pila.wait("a resize cursor", |s| s["pointer"]["cursor"] == "w-resize");
    pila.press("left");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(-50.0, 0.0);
    client.wait_configure(a, "wider", |c| c.size == (450, 300));
    pila.release("left");
    pila.wait("resized leftwards", |s| {
        geometry_in(s, "own") == (x - 50, y, w + 50, h)
    });
    // Its maximize button maximizes it below the bar.
    pila.click_at((x - 50 + w + 50 - 36 - 18) as f64, (y - BAR / 2) as f64);
    client.wait_configure(a, "maximized", |c| {
        c.has(states::MAXIMIZED) && c.size == (1280, 800 - BAR as i32)
    });
    pila.wait("maximized below the bar", |s| {
        geometry_in(s, "own") == (0, BAR, 1280, 800 - BAR)
    });
}

/// `title-bar = true` on a window that asks for client-side decorations: Pila
/// answers server-side, so the client draws none of its own under the bar.
#[test]
fn title_bar_true_overrides_a_request_for_client_side() {
    let mut pila = TestPila::with_config("[[window-rule]]\napp-id = \"ask\"\ntitle-bar = true\n");
    let client = pila.client();
    let a = client
        .window("ask")
        .size(400, 300)
        .decorations(Decorations::AskClient)
        .create();
    let w = pila.wait_window("ask");
    assert_eq!(w["title_bar"], true);
    client.wait("decoration mode", |s| s.windows[a.0].server_side.is_some());
    assert_eq!(client.with_window(a, |w| w.server_side), Some(true));
}

/// The same through KDE's protocol (GTK's), but answered with the mode it asked
/// for: GTK 3 asks again on any other, and would without end.
#[test]
fn title_bar_true_overrides_kdes_protocol_but_answers_what_was_asked() {
    let mut pila = TestPila::with_config("[[window-rule]]\napp-id = \"ask\"\ntitle-bar = true\n");
    let client = pila.client();
    let a = client
        .window("ask")
        .size(400, 300)
        .decorations(Decorations::Kde(KdeMode::Client))
        .create();
    let w = pila.wait_window("ask");
    assert_eq!(w["title_bar"], true);
    // As GTK 3 does, once the window is there.
    client.with_window(a, |w| {
        let decoration = w.kde_decoration.as_ref().expect("KDE's decoration object");
        decoration.request_mode(KdeMode::Client);
    });
    client.flush();
    // The base mode, then what was asked, twice.
    let answered = [KdeMode::Server, KdeMode::Client, KdeMode::Client];
    client.wait("an answer to each", |s| {
        s.windows[a.0].kde_modes == answered
    });
    let w = pila.wait_window("ask");
    assert_eq!(w["title_bar"], true, "the rule still holds");
    pila.write_config("");
    pila.wait("no title bar", |s| {
        window_in(s, "ask").is_some_and(|w| w["title_bar"] == false && w["ssd"] == false)
    });
}

/// `title-bar = false` on a GTK window that leaves the bar to Pila (Thunar,
/// Xarchiver: issue #87): none at all.
#[test]
fn title_bar_false_hides_the_bar_asked_for_through_kdes_protocol() {
    let mut pila = TestPila::with_config("[[window-rule]]\napp-id = \"gtk\"\ntitle-bar = false\n");
    let client = pila.client();
    client
        .window("gtk")
        .size(400, 300)
        .decorations(Decorations::Kde(KdeMode::Server))
        .create();
    let w = pila.wait_window("gtk");
    assert_eq!(w["ssd"], true, "told not to draw its own");
    assert_eq!(w["title_bar"], false);
}

/// `title-bar = true` added by a reload decorates a window already open that
/// draws its own, and taken away leaves it as it was.
#[test]
fn title_bar_true_by_reload_comes_and_goes() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client
        .window("own")
        .size(400, 300)
        .decorations(Decorations::Client)
        .create();
    let w = pila.wait_window("own");
    assert_eq!(w["title_bar"], false);
    pila.write_config("[[window-rule]]\napp-id = \"own\"\ntitle-bar = true\n");
    pila.wait("Pila's title bar", |s| {
        window_in(s, "own").is_some_and(|w| w["title_bar"] == true && w["ssd"] == true)
    });
    pila.write_config("");
    pila.wait("its own again", |s| {
        window_in(s, "own").is_some_and(|w| w["title_bar"] == false && w["ssd"] == false)
    });
}

/// A window that asked for client-side decorations gets them back when the
/// rule that put Pila's title bar on it goes.
#[test]
fn title_bar_true_gone_gives_back_client_side() {
    let mut pila = TestPila::with_config("[[window-rule]]\napp-id = \"ask\"\ntitle-bar = true\n");
    let client = pila.client();
    let a = client
        .window("ask")
        .decorations(Decorations::AskClient)
        .create();
    pila.wait_window("ask");
    client.wait("server side", |s| s.windows[a.0].server_side == Some(true));
    pila.write_config("");
    client.wait("client side again", |s| {
        s.windows[a.0].server_side == Some(false)
    });
    pila.wait("no title bar", |s| {
        window_in(s, "ask").is_some_and(|w| w["title_bar"] == false && w["ssd"] == false)
    });
}

#[test]
fn opacity_blends_the_window_with_whats_behind() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"half\"\nopacity = 0.5\ntitle-bar = false\n",
    );
    let client = pila.client();
    client
        .window("half")
        .size(400, 300)
        .color([255, 255, 0, 0])
        .decorations(Decorations::Client)
        .create();
    let w = pila.wait_window("half");
    assert_eq!(w["opacity"], 0.5);
    pila.settle();
    let (x, y, ..) = rect(&w["geometry"]);
    let px = pila.pixel((x + 200) as f64, (y + 150) as f64);
    let expected = [
        (255 + BACKGROUND[0] as i32) / 2,
        BACKGROUND[1] as i32 / 2,
        BACKGROUND[2] as i32 / 2,
    ];
    for c in 0..3 {
        assert!(
            (px[c] as i32 - expected[c]).abs() <= 3,
            "{px:?} is not about {expected:?}"
        );
    }
}

#[test]
fn corner_radius_cuts_the_corners() {
    let mut pila = TestPila::with_config(
        "rounded-corners = \"all\"\n[[window-rule]]\napp-id = \"round\"\ncorner-radius = 24\ntitle-bar = false\n",
    );
    let client = pila.client();
    client
        .window("round")
        .size(400, 300)
        .color([255, 255, 0, 0])
        .decorations(Decorations::Client)
        .create();
    let w = pila.wait_window("round");
    assert_eq!(w["corner_radius"], 24);
    pila.settle();
    let (x, y, width, height) = rect(&w["geometry"]);
    for (cx, cy) in [
        (x + 1, y + 1),
        (x + width - 2, y + 1),
        (x + 1, y + height - 2),
        (x + width - 2, y + height - 2),
    ] {
        assert_eq!(
            pila.pixel(cx as f64, cy as f64),
            BACKGROUND,
            "corner at {cx},{cy}"
        );
    }
    // The middle of an edge is the window.
    assert_eq!(
        pila.pixel((x + 200) as f64, (y + 1) as f64),
        [255, 0, 0, 255]
    );
}

#[test]
fn the_global_corner_radius_applies_and_a_rule_overrides_it() {
    let mut pila = TestPila::with_config(
        "corner-radius = 20\n\n[[window-rule]]\napp-id = \"square\"\ncorner-radius = 0\n",
    );
    let client = pila.client();
    for app_id in ["round", "square"] {
        client
            .window(app_id)
            .size(400, 300)
            .color([255, 255, 0, 0])
            .decorations(Decorations::Client)
            .create();
        pila.wait_window(app_id);
    }
    pila.settle();
    let (x, y, ..) = pila.geometry("round");
    let (sx, sy, ..) = pila.geometry("square");
    // "square" is on top (cascaded), its corner is its own.
    assert_eq!(
        pila.pixel((sx + 1) as f64, (sy + 1) as f64),
        [255, 0, 0, 255]
    );
    assert_eq!(pila.pixel((x + 1) as f64, (y + 1) as f64), BACKGROUND);
}

#[test]
fn all_matchers_must_match_and_wildcards_work() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"term*\"\ntitle = \"*htop*\"\nopen-size = [300, 200]\n",
    );
    let client = pila.client();
    let w = open(&mut pila, &client, "terminal", "running htop here");
    assert_eq!(rect(&w["geometry"]).2, 300);
    let w = open(&mut pila, &client, "terminal2", "a shell");
    assert_eq!(rect(&w["geometry"]).2, 400);
    let w = open(&mut pila, &client, "editor", "htop");
    assert_eq!(rect(&w["geometry"]).2, 400);
}

#[test]
fn a_rule_without_matchers_matches_everything() {
    let mut pila = TestPila::with_config("[[window-rule]]\nopacity = 0.8\n");
    let client = pila.client();
    let w = open(&mut pila, &client, "any", "thing");
    assert_eq!(w["opacity"], 0.8);
}

#[test]
fn later_rules_win_field_by_field() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"a\"\nopen-size = [300, 200]\nopacity = 0.5\n\n\
         [[window-rule]]\napp-id = \"*\"\nopacity = 0.9\n",
    );
    let client = pila.client();
    let w = open(&mut pila, &client, "a", "a");
    assert_eq!(rect(&w["geometry"]).2, 300);
    assert_eq!(w["opacity"], 0.9);
}

#[test]
fn rules_are_resolved_again_on_reload_and_on_title_changes() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").title("one").size(400, 300).create();
    let w = pila.wait_window("a");
    assert_eq!(w["opacity"], Value::Null);
    pila.write_config("[[window-rule]]\napp-id = \"a\"\nopacity = 0.7\ntitle-bar = false\n");
    let state = pila.wait("the rule applied", |s| {
        window_in(s, "a").unwrap()["opacity"] == 0.7
    });
    assert_eq!(window_in(&state, "a").unwrap()["title_bar"], false);
    // A rule matching the title follows title changes (a browser's page),
    // both ways; what applies when a window opens doesn't apply again.
    pila.write_config("[[window-rule]]\ntitle = \"two\"\nopacity = 0.3\nopen-maximized = true\n");
    pila.wait("the old rule gone", |s| {
        window_in(s, "a").unwrap()["opacity"].is_null()
    });
    let set_title = |title: &str| {
        let title = title.to_string();
        client.request(a, move |t| t.set_title(title));
        client.surface(a).commit();
        client.flush();
    };
    set_title("two");
    let state = pila.wait("the title rule applied", |s| {
        window_in(s, "a").unwrap()["opacity"] == 0.3
    });
    assert_eq!(window_in(&state, "a").unwrap()["maximized"], false);
    set_title("three");
    pila.wait("the title rule gone", |s| {
        window_in(s, "a").unwrap()["opacity"].is_null()
    });
}

#[test]
fn a_bar_hidden_by_reload_moves_a_maximized_window_up() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        geometry_in(s, "a") == (0, BAR, 1280, 800 - BAR)
    });
    pila.write_config("[[window-rule]]\napp-id = \"a\"\ntitle-bar = false\n");
    pila.wait("refit without a bar", |s| {
        geometry_in(s, "a") == (0, 0, 1280, 800)
    });
}

#[test]
fn an_animation_rule_turns_one_kind_off() {
    let mut pila = TestPila::with_config(
        "[animations]\nenabled = true\n\n\
         [[window-rule]]\napp-id = \"quiet\"\nanimations = { open = false }\n",
    );
    let client = pila.client();
    let a = client.window("quiet").create();
    pila.wait_window("quiet");
    pila.wait_log("off by rule what=\"window-open\" id=\"quiet\"");
    client.destroy(a);
    pila.wait_log("starts what=\"window-close\" id=\"quiet\"");
    assert!(!pila
        .log()
        .contains("starts what=\"window-open\" id=\"quiet\""));
}

#[test]
fn invalid_rules_are_refused() {
    for config in [
        "[[window-rule]]\nopacity = 2.0\n",
        "[[window-rule]]\nopen-on-workspace = 0\n",
        "[[window-rule]]\nopen-on-workspace = 9\n",
        "[[window-rule]]\ncorner-radius = 100\n",
        "[[window-rule]]\nopen-size = [0, 100]\n",
        "[[window-rule]]\nfoo = 1\n",
        "[[layer-rule]]\nblur = \"yes\"\n",
    ] {
        let dir = std::env::temp_dir().join(format!("pila-rule-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, config).unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_pila"))
            .args(["--check-config", "--config"])
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "accepted: {config}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_window_rule_can_only_set_shadow_on_or_off() {
    let dir = std::env::temp_dir().join(format!("pila-shadow-rule-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    let check = |config: &str| {
        std::fs::write(&path, config).unwrap();
        std::process::Command::new(env!("CARGO_BIN_EXE_pila"))
            .args(["--check-config", "--config"])
            .arg(&path)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(check("[[window-rule]]\nshadow = true\n"));
    assert!(check("[[window-rule]]\nshadow = false\n"));
    assert!(!check("[[window-rule]]\nshadow = 1\n"));
}

#[test]
fn a_window_rule_can_only_set_blur_on_or_off() {
    let dir = std::env::temp_dir().join(format!("pila-blur-rule-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    let check = |config: &str| {
        std::fs::write(&path, config).unwrap();
        std::process::Command::new(env!("CARGO_BIN_EXE_pila"))
            .args(["--check-config", "--config"])
            .arg(&path)
            .output()
            .unwrap()
            .status
            .code()
    };
    assert_eq!(check("[[window-rule]]\nblur = true\n"), Some(0));
    assert_eq!(check("[[window-rule]]\nblur = false\n"), Some(0));
    assert_eq!(check("[[window-rule]]\nblur = \"yes\"\n"), Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opacity_can_only_lower_what_a_window_draws() {
    // A clear window with `opacity = 1`: still clear, not filled in.
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"clear\"\nopacity = 1.0\ntitle-bar = false\n",
    );
    let client = pila.client();
    client
        .window("clear")
        .size(400, 300)
        .color([0, 0, 0, 0])
        .decorations(Decorations::Client)
        .create();
    pila.wait_window("clear");
    let state = pila.settle();
    let (x, y, ..) = geometry_in(&state, "clear");
    assert_eq!(
        pila.pixel((x + 200) as f64, (y + 150) as f64),
        [31, 33, 38, 255]
    );
}

#[test]
fn a_rule_matches_the_tag_a_window_set() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\ntag = \"settings\"\nopen-size = [640, 400]\n\
         [[window-rule]]\ntag = \"pre*\"\nopen-size = [300, 200]\n",
    );
    let client = pila.client();
    let manager: XdgToplevelTagManagerV1 = client.bind("xdg_toplevel_tag_manager_v1", 1);
    client
        .window("tagged")
        .before_commit(|t| manager.set_toplevel_tag(t, "settings".to_string()))
        .create();
    let w = pila.wait_window("tagged");
    assert_eq!(w["tag"], "settings");
    assert_eq!(rect(&w["geometry"]).2, 640);
    client
        .window("wildcard")
        .before_commit(|t| manager.set_toplevel_tag(t, "preferences".to_string()))
        .create();
    assert_eq!(rect(&pila.wait_window("wildcard")["geometry"]).2, 300);
}

#[test]
fn a_tag_rule_leaves_a_window_without_that_tag_alone() {
    let mut pila =
        TestPila::with_config("[[window-rule]]\ntag = \"settings\"\nopen-size = [640, 400]\n");
    let client = pila.client();
    client.window("plain").size(400, 300).create();
    let w = pila.wait_window("plain");
    assert_eq!(w["tag"], "");
    assert_eq!(rect(&w["geometry"]).2, 400);
}

fn two_outputs(config: &str) -> TestPila {
    TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: config.into(),
        ..Options::default()
    })
}

/// `open-on-output`: the window opens on B though the pointer is on A, and
/// a position counts from B; maximized, it fills B.
#[test]
fn a_rule_opens_a_window_on_a_named_output() {
    let mut pila = two_outputs(
        "[[window-rule]]\napp-id = \"there\"\nopen-on-output = \"B\"\n\n\
         [[window-rule]]\napp-id = \"placed\"\nopen-on-output = \"B\"\nopen-position = [50, 60]\n\n\
         [[window-rule]]\napp-id = \"filled\"\nopen-on-output = \"B\"\nopen-maximized = true\n",
    );
    pila.move_to(100.0, 100.0);
    let client = pila.client();
    let w = open(&mut pila, &client, "there", "");
    assert_eq!(w["output"], "B", "{w}");
    // Centered on B (x from 1280), title bar included.
    let (x, y, width, height) = rect(&w["geometry"]);
    assert_eq!(
        (x, y),
        (1280 + (1024 - 400) / 2, (768 - 300 + BAR) / 2),
        "{w}"
    );
    assert_eq!((width, height), (400, 300));
    let w = open(&mut pila, &client, "placed", "");
    assert_eq!(rect(&w["geometry"]), (1280 + 50, 60 + BAR, 400, 300));
    client.window("filled").create();
    pila.wait("filled on B", |s| {
        window_in(s, "filled").is_some_and(|w| {
            w["maximized"] == true && rect(&w["geometry"]) == (1280, BAR, 1024, 768 - BAR)
        })
    });
}

/// An output that isn't there, or is powered off, isn't opened on: the
/// pointer's is, as with no rule.
#[test]
fn a_missing_or_powered_off_output_falls_back_to_the_pointers() {
    let mut pila = two_outputs(
        "[[window-rule]]\napp-id = \"nowhere\"\nopen-on-output = \"HDMI-A-9\"\n\n\
         [[window-rule]]\napp-id = \"dark\"\nopen-on-output = \"B\"\n",
    );
    pila.move_to(100.0, 100.0);
    let client = pila.client();
    let w = open(&mut pila, &client, "nowhere", "");
    assert_eq!(w["output"], "A", "{w}");
    pila.wait_log("open-on-output: no such output on");

    let manager: ZwlrOutputPowerManagerV1 = client.bind("zwlr_output_power_manager_v1", 1);
    let power = manager.get_output_power(&client.output("B"), &client.qh, "power".into());
    client.flush();
    client.wait_logged("power", "Mode { mode: Value(On) }");
    power.set_mode(Mode::Off);
    client.flush();
    pila.wait("B off", |s| s["outputs"][1]["power"] == false);
    let w = open(&mut pila, &client, "dark", "");
    assert_eq!(w["output"], "A", "{w}");
}

/// `open-focused = false`: the window opens on top, but the keyboard and
/// the active window stay where they were, and it isn't told it's active.
#[test]
fn open_focused_false_keeps_the_keyboard_where_it_was() {
    let mut pila =
        TestPila::with_config("[[window-rule]]\napp-id = \"quiet\"\nopen-focused = false\n");
    let client = pila.client();
    let here = client.window("here").create();
    pila.wait_focus("here");
    let quiet = client.window("quiet").create();
    pila.wait_window("quiet");
    pila.wait_log("opens unfocused");
    let state = pila.state();
    let quiet_state = window_in(&state, "quiet").unwrap();
    assert_eq!(quiet_state["mapped"], true);
    let here_state = window_in(&state, "here").unwrap();
    assert!(
        quiet_state["stack"].as_i64() > here_state["stack"].as_i64(),
        "on top: {state}"
    );
    assert_eq!(state["focused"], "here");
    client.roundtrip();
    assert!(
        !client
            .configures(quiet)
            .iter()
            .any(|c| c.has(client::states::ACTIVATED)),
        "{:?}",
        client.configures(quiet)
    );
    assert!(client.last_configure(here).has(client::states::ACTIVATED));
}
