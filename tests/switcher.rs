//! Mod+Tab window switching and minimizing.

mod common;

use common::*;
use std::time::Duration;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use wayland_protocols::xdg::dialog::v1::client::xdg_wm_dialog_v1::XdgWmDialogV1;

/// Windows `names` opened in order (the last one focused).
fn windows(names: &[&str]) -> (TestPila, Client, Vec<common::client::Window>) {
    let mut pila = TestPila::start();
    let client = pila.client();
    let mut handles = Vec::new();
    for name in names {
        handles.push(client.window(name).create());
        pila.wait_focus(name);
    }
    (pila, client, handles)
}

fn history(state: &Value) -> Vec<String> {
    state["focus_history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn mod_tab_switches_to_the_previous_window_and_ends_on_release() {
    let (mut pila, _client, _) = windows(&["a", "b"]);
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait_focus("a");
    assert!(state["switch"].is_object(), "a switch in progress");
    // The history waits for the switch to end.
    assert_eq!(history(&state), vec!["b", "a"]);
    assert_eq!(stacking(&state), vec!["b", "a"]);
    pila.key_release("Super");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    assert_eq!(history(&state), vec!["a", "b"]);
    assert_eq!(state["focused"], "a");
}

/// A modal dialog is one entry with its window: Mod+Tab steps over the
/// pair once, in the place the dialog's focus gives them, and going to
/// the window gives the dialog the focus.
#[test]
fn a_modal_dialog_and_its_window_are_one_entry() {
    let (mut pila, client, handles) = windows(&["other", "parent"]);
    let manager: XdgWmDialogV1 = client.bind("xdg_wm_dialog_v1", 1);
    let toplevel = client.toplevel(handles[1]);
    client
        .window("dialog")
        .size(200, 120)
        .before_commit(|t| {
            t.set_parent(Some(&toplevel));
            manager
                .get_xdg_dialog(t, &client.qh, "dialog".to_string())
                .set_modal();
        })
        .create();
    pila.wait_focus("dialog");
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait_focus("other");
    assert_eq!(state["switch"]["order"], json!(["parent", "other"]));
    pila.key_release("Super");
    pila.wait("the switch to end", |s| s["switch"].is_null());
    // Back: the dialog's focus counts as its window's, though the window
    // itself had it longer ago than `other`.
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait_focus("dialog");
    assert_eq!(state["switch"]["order"], json!(["other", "parent"]));
    pila.key_release("Super");
    pila.wait("the switch to end", |s| s["switch"].is_null());
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("other");
    pila.key_release("Super");
}

#[test]
fn alt_tab_switches_windows_too_whatever_the_mod_key() {
    // Mod is Super here: Alt+Tab is a default of its own, as on other desktops.
    let (mut pila, _client, _) = windows(&["a", "b", "c"]);
    pila.key_press("Alt");
    pila.key("Tab");
    pila.wait_focus("b");
    pila.key("Tab");
    pila.wait_focus("a");
    pila.key_release("Alt");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    assert_eq!(history(&state), vec!["a", "c", "b"]);
    pila.key_press("Alt");
    pila.key_press("Shift");
    pila.key("Tab");
    pila.wait_focus("b");
    pila.key_release("Shift");
    pila.key_release("Alt");
    pila.wait("the switch to end", |s| s["switch"].is_null());
}

#[test]
fn alt_tab_switches_with_mod_set_to_alt() {
    // Mod+Tab and Alt+Tab are then the same combo, bound twice.
    let mut pila = TestPila::with_config("mod = \"alt\"\n");
    let client = pila.client();
    for name in ["a", "b"] {
        client.window(name).create();
        pila.wait_focus(name);
    }
    pila.combo("Alt+Tab");
    pila.wait_focus("a");
    pila.wait("the switch to end", |s| s["switch"].is_null());
    pila.combo("Alt+Shift+Tab");
    pila.wait_focus("b");
}

#[test]
fn alt_tab_set_to_none_goes_to_the_app() {
    const KEY_TAB: u32 = 15;
    let mut pila =
        TestPila::with_config("[bindings]\n\"Alt+Tab\" = \"none\"\n\"Alt+Shift+Tab\" = \"none\"\n");
    let client = pila.client();
    for name in ["a", "b"] {
        client.window(name).create();
        pila.wait_focus(name);
    }
    pila.combo("Alt+Tab");
    pila.combo("Alt+Shift+Tab");
    client.wait("both Tabs to reach the app", |s| {
        s.events
            .iter()
            .filter(|e| {
                **e == common::client::Ev::Key {
                    key: KEY_TAB,
                    pressed: false,
                }
            })
            .count()
            == 2
    });
    let state = pila.settle();
    assert_eq!(state["focused"], "b");
    assert!(state["switch"].is_null());
    // Mod+Tab still switches.
    pila.combo("Super+Tab");
    pila.wait_focus("a");
}

#[test]
fn a_window_closing_during_mod_tab_doesnt_upset_the_order() {
    let (mut pila, client, handles) = windows(&["a", "b", "c", "d"]);
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("c");
    pila.key("Tab");
    pila.wait_focus("b");
    // One already passed goes away: the next step is still the one after b.
    client.destroy(handles[3]);
    client.flush();
    pila.wait("d is gone", |s| window_in(s, "d").is_none());
    pila.key("Tab");
    pila.wait_focus("a");
    pila.key_release("Super");
}

/// The window Mod+Tab is on closes before the key is released: the focus
/// goes elsewhere meanwhile, and the release leaves the keyboard on the
/// window it puts on top, not on one under it.
#[test]
fn the_window_mod_tab_is_on_closing_leaves_the_focus_on_top() {
    let (mut pila, client, handles) = windows(&["a", "b", "c"]);
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("b");
    client.destroy(handles[1]);
    client.flush();
    pila.wait("b is gone", |s| window_in(s, "b").is_none());
    pila.key_release("Super");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    let top = stacking(&state).last().cloned().unwrap();
    assert_eq!(
        state["focused"],
        top.as_str(),
        "the keyboard on the top window"
    );
    assert_eq!(history(&state)[0], top, "and the most recent");
}

/// Every window going away during Mod+Tab ends the switch there: no empty
/// switcher stays shown while Mod is held.
#[test]
fn every_window_closing_during_mod_tab_ends_it() {
    let (mut pila, client, handles) = windows(&["a", "b"]);
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("a");
    for handle in handles {
        client.destroy(handle);
    }
    client.flush();
    pila.wait("the windows gone", |s| {
        s["windows"].as_array().unwrap().is_empty()
    });
    pila.wait("the switch to end", |s| s["switch"].is_null());
    pila.key_release("Super");
}

#[test]
fn holding_mod_and_tapping_tab_goes_further_back() {
    let (mut pila, _client, _) = windows(&["a", "b", "c"]);
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("b");
    pila.key("Tab");
    pila.wait_focus("a");
    pila.key("Tab");
    // Wraps around to the start.
    pila.wait_focus("c");
    pila.key("Tab");
    pila.wait_focus("b");
    pila.key_release("Super");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    assert_eq!(history(&state), vec!["b", "c", "a"]);
}

/// An app activating a window during Mod+Tab (a token from before the
/// switch) ends the switch, as a taskbar's activation does: the activated
/// window keeps the focus when Mod is released. The switcher's pick took it
/// back.
#[test]
fn an_activation_during_mod_tab_ends_the_switch() {
    let mut pila = TestPila::start();
    let app = pila.client();
    let a2 = app.window("a2").create();
    pila.wait_focus("a2");
    let other = pila.client();
    other.window("b").create();
    pila.wait_focus("b");
    app.window("a").create();
    pila.wait_focus("a");
    // A key press gives it a fresh serial for a valid token.
    pila.key("x");
    app.wait("the key", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, common::client::Ev::Key { pressed: false, .. }))
    });
    let activation: XdgActivationV1 = app.bind("xdg_activation_v1", 1);
    let token = activation.get_activation_token(&app.qh, "token".into());
    token.set_serial(app.last_serial(), &app.seat());
    token.commit();
    app.flush();
    app.wait_logged("token", "Done");
    let text = app.logged("token")[0].clone();
    let token = text.split('"').nth(1).expect("a token string").to_string();

    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("b");
    activation.activate(token, &app.surface(a2));
    app.flush();
    pila.wait("the switch to end on a2", |s| {
        s["switch"].is_null() && s["focused"] == "a2"
    });
    pila.key_release("Super");
    pila.stays("the focus on a2", Duration::from_millis(300), |s| {
        s["focused"] == "a2"
    });
}

/// The switcher's border is part of it: the pointer over it reaches
/// nothing below, nor over the shortcuts cheatsheet's.
#[test]
fn the_pointer_over_a_panels_border_reaches_nothing_below() {
    let (mut pila, client, _) = windows(&["a", "b"]);
    client.window("big").size(1270, 760).create();
    pila.wait_focus("big");
    pila.settle();
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait("the switcher", |s| s["switcher_view"]["shown"] == true);
    let (x, y, _, h) = rect(&state["switcher_view"]["rect"]);
    // Its 1 px border, left of it.
    pila.move_to(x as f64 - 0.5, (y + h / 2) as f64);
    pila.stays(
        "nothing under the border",
        Duration::from_millis(200),
        |s| s["pointer"]["focus"].is_null(),
    );
    pila.key_release("Super");
    pila.wait("the switch to end", |s| s["switch"].is_null());
    pila.combo("Super+Shift+slash");
    let state = pila.wait("the cheatsheet", |s| s["shortcuts_view"]["shown"] == true);
    let (x, y, _, h) = rect(&state["shortcuts_view"]["rect"]);
    pila.move_to(x as f64 - 0.5, (y + h / 2) as f64);
    pila.stays(
        "nothing under the border",
        Duration::from_millis(200),
        |s| s["pointer"]["focus"].is_null(),
    );
}

/// On an output too small for five tiles across and three rows, fewer show:
/// the panel and its tiles stay on it, the selected one always in view.
#[test]
fn the_switcher_fits_a_small_monitor() {
    let mut pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n");
    let client = pila.client();
    let names = ["a", "b", "c", "d", "e", "f", "g"];
    for name in names {
        client.window(name).size(200, 150).create();
        pila.wait_focus(name);
    }
    pila.key_press("Super");
    for _ in names {
        pila.key("Tab");
        let state = pila.wait("the switcher", |s| s["switcher_view"]["shown"] == true);
        let view = &state["switcher_view"];
        let on_it = |r: &Value| {
            let (x, y, w, h) = rect(r);
            x >= 0 && y >= 0 && x + w <= 640 && y + h <= 400
        };
        assert!(on_it(&view["rect"]), "{view}");
        let tiles = view["tiles"].as_array().unwrap();
        assert!(tiles.iter().all(|t| on_it(&t["rect"])), "{view}");
        assert!(tiles.iter().any(|t| t["selected"] == true), "{view}");
    }
    pila.key_release("Super");
}

/// A window only passed over during Mod+Tab keeps its urgency: the user
/// didn't stop there. The one switched to loses it.
#[test]
fn a_window_passed_over_during_mod_tab_stays_urgent() {
    let mut pila = TestPila::start();
    let first = pila.client();
    first.window("a").create();
    pila.wait_focus("a");
    let chat = pila.client();
    let b = chat.window("b").create();
    pila.wait_focus("b");
    first.window("c").create();
    pila.wait_focus("c");
    // b, of another app, asks for attention: urgent, not focused.
    let activation: XdgActivationV1 = chat.bind("xdg_activation_v1", 1);
    let token = activation.get_activation_token(&chat.qh, "token".into());
    token.commit();
    chat.flush();
    chat.wait_logged("token", "Done");
    let text = chat.logged("token").last().unwrap().clone();
    let token = text.split('"').nth(1).expect("a token string").to_string();
    activation.activate(token, &chat.surface(b));
    chat.flush();
    pila.wait("b urgent", |s| window_in(s, "b").unwrap()["urgent"] == true);

    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("b");
    pila.key("Tab");
    pila.wait_focus("a");
    pila.key_release("Super");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    assert_eq!(state["focused"], "a");
    assert_eq!(window_in(&state, "b").unwrap()["urgent"], true);

    // Ending on it is looking at it (the order is a, c, b now).
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("c");
    pila.key("Tab");
    pila.wait_focus("b");
    pila.key_release("Super");
    pila.wait("b no longer urgent", |s| {
        s["switch"].is_null() && window_in(s, "b").unwrap()["urgent"] == false
    });
}

/// The windows only passed over go back where they were in the stacking
/// order: the one switched to is on top, the rest as before the switch.
#[test]
fn mod_tab_leaves_the_stacking_as_it_was_but_the_pick_on_top() {
    let (mut pila, _client, _) = windows(&["a", "b", "c", "d"]);
    pila.key_press("Super");
    for pick in ["c", "b", "a"] {
        pila.key("Tab");
        pila.wait_focus(pick);
    }
    pila.key_release("Super");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    assert_eq!(stacking(&state), vec!["b", "c", "d", "a"]);
}

/// Escape during Mod+Tab cancels it: the focus, the stacking order and the
/// recent-use order are as before. The arrows step through it too.
#[test]
fn escape_cancels_mod_tab_and_the_arrows_step() {
    let (mut pila, _client, _) = windows(&["a", "b", "c", "d"]);
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("c");
    pila.key("Right");
    pila.wait_focus("b");
    pila.key("Left");
    pila.wait_focus("c");
    pila.key("Right");
    pila.wait_focus("b");
    pila.key("Escape");
    let state = pila.wait("the switch cancelled", |s| s["switch"].is_null());
    assert_eq!(state["focused"], "d");
    assert_eq!(stacking(&state), vec!["a", "b", "c", "d"]);
    assert_eq!(history(&state), vec!["d", "c", "b", "a"]);
    pila.key_release("Super");
    pila.stays("still on d", Duration::from_millis(300), |s| {
        s["focused"] == "d" && s["switch"].is_null()
    });
}

#[test]
fn mod_shift_tab_goes_the_other_way() {
    let (mut pila, _client, _) = windows(&["a", "b", "c"]);
    pila.key_press("Super");
    pila.key_press("Shift");
    pila.key("Tab");
    pila.wait_focus("a");
    pila.key_release("Shift");
    pila.key_release("Super");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    assert_eq!(history(&state), vec!["a", "c", "b"]);
}

#[test]
fn mod_j_switches_too() {
    let (mut pila, _client, _) = windows(&["a", "b"]);
    pila.combo("Super+j");
    let state = pila.wait_focus("a");
    assert!(state["switch"].is_null());
    assert_eq!(history(&state), vec!["a", "b"]);
}

#[test]
fn a_click_ends_the_switch() {
    let (mut pila, _client, _) = windows(&["a", "b"]);
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("a");
    pila.click("middle");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    assert_eq!(history(&state)[0], "a");
    pila.key_release("Super");
}

#[test]
fn with_one_window_mod_tab_does_nothing() {
    let (mut pila, _client, _) = windows(&["a"]);
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.settle();
    assert!(state["switch"].is_null());
    assert_eq!(state["focused"], "a");
    pila.key_release("Super");
}

#[test]
fn minimizing_focuses_the_most_recent_window_left() {
    let (mut pila, _client, _) = windows(&["a", "b", "c"]);
    // History c, b, a: minimizing c focuses b.
    pila.combo("Super+n");
    let state = pila.wait_focus("b");
    let c = window_in(&state, "c").unwrap();
    assert_eq!(c["minimized"], true);
    assert_eq!(c["mapped"], false);
    assert_eq!(c["stack"], Value::Null);
}

#[test]
fn mod_tab_shows_a_minimized_window_while_selected_and_keeps_it_when_ending_there() {
    let (mut pila, _client, _) = windows(&["a", "b"]);
    let before = pila.geometry("b");
    pila.combo("Super+n");
    pila.wait_focus("a");
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait_focus("b");
    let b = window_in(&state, "b").unwrap();
    assert_eq!(b["minimized"], false);
    assert_eq!(rect(&b["geometry"]), before);
    // Moving on hides it again.
    pila.key("Tab");
    let state = pila.wait_focus("a");
    assert_eq!(window_in(&state, "b").unwrap()["minimized"], true);
    // Back to it, and the switch ends there: it stays.
    pila.key("Tab");
    pila.wait_focus("b");
    pila.key_release("Super");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    let b = window_in(&state, "b").unwrap();
    assert_eq!(b["minimized"], false);
    assert_eq!(b["mapped"], true);
}

/// A dialog a minimized window opened, on the screen without it, is left
/// there by a switch going past that window, or given up on it.
#[test]
fn passing_a_minimized_window_leaves_the_dialog_it_opened_since() {
    let (mut pila, client, windows) = windows(&["other", "main"]);
    pila.combo("Super+n");
    pila.wait_focus("other");
    let parent = client.toplevel(windows[1]);
    client
        .window("dialog")
        .size(200, 150)
        .before_commit(|t| t.set_parent(Some(&parent)))
        .create();
    pila.wait_focus("dialog");
    let dialog_shown = |s: &Value| {
        assert_eq!(window_in(s, "dialog").unwrap()["minimized"], false);
    };
    pila.key_press("Super");
    for _ in 0..4 {
        pila.key("Tab");
        dialog_shown(&pila.settle());
    }
    while pila.state()["focused"] != "main" {
        pila.key("Tab");
        pila.settle();
    }
    pila.key("Escape");
    let state = pila.wait("given up", |s| s["switch"].is_null());
    pila.key_release("Super");
    dialog_shown(&state);
    assert_eq!(window_in(&state, "main").unwrap()["minimized"], true);
}

#[test]
fn a_lone_minimized_window_comes_back_with_mod_tab() {
    let (mut pila, _client, _) = windows(&["a"]);
    pila.combo("Super+n");
    pila.wait("minimized", |s| s["focused"].is_null());
    pila.combo("Super+Tab");
    let state = pila.wait_focus("a");
    assert_eq!(window_in(&state, "a").unwrap()["minimized"], false);
}

#[test]
fn a_client_can_minimize_itself() {
    let (mut pila, client, handles) = windows(&["a", "b"]);
    client.request(handles[1], |t| t.set_minimized());
    let state = pila.wait_focus("a");
    assert_eq!(window_in(&state, "b").unwrap()["minimized"], true);
}

#[test]
fn a_minimized_window_whose_client_dies_is_forgotten() {
    let mut pila = TestPila::start();
    let other = pila.client();
    other.window("other").create();
    pila.wait_focus("other");
    let mut client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+n");
    pila.wait_focus("other");
    client.disconnect();
    pila.wait("a gone", |s| window_in(s, "a").is_none());
    pila.combo("Super+Tab");
    let state = pila.settle();
    assert_eq!(state["focused"], "other");
}

// --- The switcher Pila draws (`switcher_view.rs`) ----------------------------

/// `[colors] bar-inactive`, the panel's.
const PANEL: [u8; 4] = [38, 39, 43, 255];

/// Windows of their own colors (ARGB), opened in order, the last focused.
fn colored(windows: &[(&str, [u8; 4])]) -> (TestPila, Client, Vec<common::client::Window>) {
    let mut pila = TestPila::start();
    let client = pila.client();
    let mut handles = Vec::new();
    for (name, color) in windows {
        handles.push(client.window(name).color(*color).create());
        pila.wait_focus(name);
    }
    (pila, client, handles)
}

/// The tile of `app_id` in the switcher shown: its rect (x, y, w, h).
fn tile(state: &Value, app_id: &str) -> (f64, f64, f64, f64) {
    let tile = state["switcher_view"]["tiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["app_id"] == app_id)
        .unwrap_or_else(|| panic!("no tile of {app_id}: {}", state["switcher_view"]));
    let r = &tile["rect"];
    let f = |k: &str| r[k].as_f64().unwrap();
    (f("x"), f("y"), f("w"), f("h"))
}

/// The middle of a tile's preview.
fn preview_center(state: &Value, app_id: &str) -> (f64, f64) {
    let (x, y, ..) = tile(state, app_id);
    // Its padding, then half the preview (184 x 115).
    (x + 8.0 + 92.0, y + 8.0 + 57.0)
}

const RED: [u8; 4] = [255, 200, 30, 30];
const GREEN: [u8; 4] = [255, 30, 200, 30];
const BLUE: [u8; 4] = [255, 30, 30, 200];

#[test]
fn a_quick_mod_tab_shows_no_switcher() {
    let (mut pila, _client, _) = colored(&[("a", RED), ("b", GREEN)]);
    pila.key_press("Super");
    pila.key("Tab");
    pila.key_release("Super");
    pila.wait("the switch to end", |s| s["switch"].is_null());
    pila.stays("no switcher", Duration::from_millis(400), |s| {
        s["switcher_view"]["shown"] == false
    });
}

#[test]
fn a_held_mod_tab_shows_live_previews_centered_the_selected_one_in_the_accent_color() {
    let (mut pila, client, handles) = colored(&[("a", RED), ("b", GREEN), ("c", BLUE)]);
    client.subsurface(
        &client.surface(handles[0]),
        "mark",
        (100, 100),
        (100, 50),
        GREEN,
    );
    pila.settle();
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait("the switcher", |s| s["switcher_view"]["shown"] == true);
    let view = &state["switcher_view"];
    let apps: Vec<&str> = view["tiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["app_id"].as_str().unwrap())
        .collect();
    assert_eq!(apps, ["c", "b", "a"], "most recent first");
    // In the middle of the output.
    let output = &state["outputs"][0];
    let r = &view["rect"];
    let middle = |k: &str, size: &str| r[k].as_i64().unwrap() * 2 + r[size].as_i64().unwrap();
    let g = &output["geometry"];
    let center = |k: &str, size: &str| g[k].as_i64().unwrap() * 2 + g[size].as_i64().unwrap();
    assert!(
        (middle("x", "w") - center("x", "w")).abs() <= 1
            && (middle("y", "h") - center("y", "h")).abs() <= 1,
        "{view} on {output}"
    );
    // b is selected: its tile in the accent color around its preview.
    let (x, y, ..) = tile(&state, "b");
    pila.wait_pixel_is(x + 2.0, y + 2.0, "the accent color", |px| {
        near(px, ACCENT, 3)
    });
    for (app, color) in [("a", [200, 30, 30, 255]), ("b", [30, 200, 30, 255])] {
        let (x, y) = preview_center(&state, app);
        pila.wait_pixel_is(x, y, &format!("{app}'s preview"), |px| near(px, color, 3));
    }
    // Shrunk to fit as a whole, not cropped: a 400 x 300 window is 153 x
    // 115 in its 184 x 115 preview (0.383), the panel's color on either
    // side; its green mark (a 100 x 50 subsurface at 100, 100) is 38 x 19
    // at 38, 38 in it, with red around.
    let (x, y, ..) = tile(&state, "a");
    let px = pila.pixel(x + 8.0 + 5.0, y + 8.0 + 57.0);
    assert!(near(px, PANEL, 3), "left of a's preview: {px:?}");
    let (left, top) = (x + 8.0 + 15.5, y + 8.0);
    pila.wait_pixel_is(left + 57.0, top + 47.0, "a's green mark, shrunk", |px| {
        near(px, [30, 200, 30, 255], 3)
    });
    let px = pila.pixel(left + 100.0, top + 70.0);
    assert!(
        near(px, [200, 30, 30, 255], 3),
        "beside the mark, red: {px:?}"
    );
    // Live: a drawing a new picture shows in its tile.
    client.with_window(handles[0], |w| w.color = BLUE);
    client.draw(handles[0], None);
    let (x, y) = preview_center(&state, "a");
    pila.wait_pixel_is(x, y, "a's new picture", |px| {
        near(px, [30, 30, 200, 255], 3)
    });
    pila.key_release("Super");
    pila.wait("the switcher gone", |s| {
        s["switcher_view"]["shown"] == false
    });
}

#[test]
fn a_click_on_a_tile_ends_the_switch_there_and_reaches_no_app() {
    let (mut pila, client, _) = colored(&[("a", RED), ("b", GREEN), ("c", BLUE)]);
    pila.key_press("Alt");
    pila.key("Tab");
    let state = pila.wait("the switcher", |s| s["switcher_view"]["shown"] == true);
    // The panel covers whatever is under it: no client gets the pointer.
    let (x, y) = preview_center(&state, "a");
    pila.move_to(x, y);
    pila.wait("no pointer focus on the panel", |s| {
        s["pointer"]["focus"].is_null()
    });
    client.roundtrip();
    let buttons = client.buttons().len();
    pila.click("left");
    let state = pila.wait("the switch to end on a", |s| {
        s["switch"].is_null() && s["focused"] == "a"
    });
    assert_eq!(state["switcher_view"]["shown"], false);
    pila.key_release("Alt");
    client.roundtrip();
    assert_eq!(client.buttons().len(), buttons, "{:?}", client.buttons());
}

#[test]
fn a_minimized_window_has_its_preview_too() {
    let (mut pila, _client, _) = colored(&[("b", GREEN), ("a", RED)]);
    pila.combo("Super+n");
    pila.wait("a minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait("the switcher", |s| s["switcher_view"]["shown"] == true);
    let (x, y) = preview_center(&state, "a");
    pila.wait_pixel_is(x, y, "a's preview", |px| near(px, [200, 30, 30, 255], 3));
    pila.key_release("Super");
}

#[test]
fn a_preview_of_a_window_on_another_output_is_live_too() {
    // a on output B; the switcher on A, where the pointer is: a's commits
    // redraw B, and its tile on A only through the switcher.
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    let a = client.window("a").color(RED).create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+o");
    pila.wait("a on B", |s| window_in(s, "a").unwrap()["output"] == "B");
    pila.move_to(640.0, 400.0);
    client.window("b").color(GREEN).create();
    pila.wait_focus("b");
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait("the switcher", |s| s["switcher_view"]["shown"] == true);
    assert_eq!(state["switcher_view"]["output"], "A");
    let (x, y) = preview_center(&state, "a");
    pila.wait_pixel_is(x, y, "a's preview", |px| near(px, [200, 30, 30, 255], 3));
    // Back on b, so a stays on B while it draws.
    pila.key("Tab");
    pila.wait_focus("b");
    // Nothing else pending on A: only the switcher can redraw it now.
    pila.settle();
    client.with_window(a, |w| w.color = BLUE);
    client.draw(a, None);
    pila.wait_pixel_is(x, y, "a's new picture", |px| {
        near(px, [30, 30, 200, 255], 3)
    });
    pila.key_release("Super");
}

/// The switcher's panel has the windows' corners: by default the top two
/// rounded, as GTK's; square with no radius. Its border (`[colors] hover`)
/// shows at a corner that's square and not at one that's rounded.
#[test]
fn the_switcher_has_the_windows_corners() {
    const BORDER: [u8; 4] = [0x3f, 0x42, 0x49, 255];
    for (config, top_cut) in [("corner-radius = 8\n", true), ("", false)] {
        let mut pila = TestPila::with_config(config);
        let client = pila.client();
        for (name, color) in [("a", RED), ("b", GREEN)] {
            client.window(name).size(200, 150).color(color).create();
            pila.wait_focus(name);
        }
        pila.settle();
        pila.key_press("Super");
        pila.key("Tab");
        let state = pila.wait("the switcher", |s| s["switcher_view"]["shown"] == true);
        let r = &state["switcher_view"]["rect"];
        let f = |k: &str| r[k].as_f64().unwrap();
        let (x, y, h) = (f("x"), f("y"), f("h"));
        // The bottom corner stays square: its border is there.
        pila.wait_pixel(x - 1.0, y + h, BORDER);
        let top = pila.pixel(x - 1.0, y - 1.0);
        assert_eq!(top != BORDER, top_cut, "{config:?}: top corner {top:?}");
        pila.key_release("Super");
    }
}

/// The window Mod+Tab is on minimizes itself before Mod is let go: the
/// switch ends with it minimized and not focused (keys typed then would go
/// to a window that isn't shown), the focus on the one left.
#[test]
fn a_window_minimizing_itself_during_mod_tab_isnt_focused_at_the_end() {
    let (mut pila, client, handles) = windows(&["a", "b"]);
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("a");
    client.request(handles[0], |t| t.set_minimized());
    pila.wait("a minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    pila.key_release("Super");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    assert_eq!(window_in(&state, "a").unwrap()["minimized"], true);
    assert_eq!(state["focused"], "b", "{state:#}");
}

/// Ending Mod+Tab on a window with a modal dialog leaves the modal dialog
/// activated and its parent not activated.
#[test]
fn ending_mod_tab_on_a_window_with_a_modal_dialog_keeps_the_dialog_activated() {
    use common::client::states;
    let (mut pila, client, handles) = windows(&["other", "parent"]);
    let parent = handles[1];
    let manager: XdgWmDialogV1 = client.bind("xdg_wm_dialog_v1", 1);
    let toplevel = client.toplevel(parent);
    let dialog = client
        .window("dialog")
        .size(200, 120)
        .before_commit(|t| {
            t.set_parent(Some(&toplevel));
            manager
                .get_xdg_dialog(t, &client.qh, "dialog".to_string())
                .set_modal();
        })
        .create();
    pila.wait_focus("dialog");
    pila.combo("Super+Tab");
    pila.wait_focus("other");
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("dialog");
    pila.key_release("Super");
    pila.wait("the switch to end", |s| s["switch"].is_null());

    // Flushing parent's pending configure (without focusing parent) reveals
    // if `end_switch` wrongly activated parent.
    let parent_before = client.configures(parent).len();
    client.request(parent, |t| t.set_maximized());
    client.flush();
    client.wait("parent configure", |s| {
        s.windows[parent.0].configures.len() > parent_before
    });
    assert!(
        !client.last_configure(parent).has(states::ACTIVATED),
        "parent isn't activated while its modal dialog has focus: {:?}",
        client.last_configure(parent)
    );

    // Flushing dialog's pending configure via a resize step (doesn't touch
    // activation on Wayland) reveals if `end_switch` wrongly deactivated it.
    let dialog_before = client.configures(dialog).len();
    let (dx, dy, dw, dh) = pila.geometry("dialog");
    pila.move_to((dx + dw - 20) as f64, (dy + dh - 20) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(10.0, 10.0);
    client.wait("dialog configure", |s| {
        s.windows[dialog.0].configures.len() > dialog_before
    });
    pila.release("right");
    pila.key_release("Super");
    assert!(
        client.last_configure(dialog).has(states::ACTIVATED),
        "modal dialog stayed activated: {:?}",
        client.last_configure(dialog)
    );
}

/// When the selected window closes during Mod+Tab and the entry that takes
/// its slot is minimized, releasing Mod restores and focuses that minimized
/// window instead of dropping it.
#[test]
fn the_selected_window_closing_during_mod_tab_restores_a_minimized_next_pick() {
    let (mut pila, client, handles) = windows(&["b", "a", "c"]);
    // Focus a, minimize it, then focus c so MRU order is [c, a (minimized), b].
    pila.combo("Super+Tab");
    pila.wait_focus("a");
    pila.combo("Super+n");
    pila.wait("a minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    pila.wait_focus("c");

    // Start Mod+Tab -> a (index 1, shown), Tab again -> b (index 2, a hidden).
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("a");
    pila.key("Tab");
    pila.wait_focus("b");
    pila.wait("a hidden again", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });

    // Destroy selected window b; switch index moves back to minimized a.
    client.destroy(handles[0]);
    client.flush();
    pila.wait("b gone", |s| window_in(s, "b").is_none());
    pila.key_release("Super");
    let state = pila.wait("the switch to end", |s| s["switch"].is_null());
    assert_eq!(window_in(&state, "a").unwrap()["minimized"], false);
    assert_eq!(state["focused"], "a", "{state:#}");
}

/// Mod+Tab on the dialog `c` of `p`, minimized together, `next` the entry
/// after it: `c` closes itself, Escape. The state then.
fn a_minimized_dialog_picked_closes(next: &str) -> Value {
    let (mut pila, client, handles) = windows(&["q", "p"]);
    let parent = client.toplevel(handles[1]);
    let dialog = client
        .window("c")
        .size(200, 120)
        .before_commit(|t| t.set_parent(Some(&parent)))
        .create();
    pila.wait_focus("c");
    client.window("w").create();
    pila.wait_focus("w");
    let listed = pila.msg(&["--json", "windows"]);
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
    let id = |name: &str| {
        let windows = listed["windows"].as_array().unwrap();
        let window = windows.iter().find(|w| w["app_id"] == name).unwrap();
        window["id"].as_str().unwrap().to_string()
    };
    for name in [next, "c", "p", "w"] {
        assert!(pila.msg(&["focus", &id(name)]).status.success());
        pila.wait_focus(name);
    }
    for name in ["q", "p"] {
        assert!(pila.msg(&["minimize", &id(name)]).status.success());
    }
    let state = pila.settle();
    assert_eq!(history(&state)[..3], ["w", "p", "c"], "{state:#}");
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait_focus("p");
    pila.key("Tab");
    pila.wait_focus("c");
    client.destroy(dialog);
    client.flush();
    pila.wait("c gone", |s| window_in(s, "c").is_none());
    let state = pila.settle();
    assert_eq!(
        window_in(&state, "p").unwrap()["minimized"],
        true,
        "only shown while its dialog was picked: {state:#}"
    );
    assert_ne!(state["focused"], "p", "{state:#}");
    pila.key("Escape");
    pila.key_release("Super");
    pila.settle()
}

/// The window shown for the pick that closed is minimized again when the
/// next one is minimized too, which Escape then hides.
#[test]
fn a_pick_closing_hides_what_was_shown_for_it_before_a_minimized_one() {
    let state = a_minimized_dialog_picked_closes("q");
    for name in ["p", "q"] {
        assert_eq!(window_in(&state, name).unwrap()["minimized"], true);
    }
    assert_eq!(state["focused"], "w", "{state:#}");
}

/// The same when the next one isn't minimized.
#[test]
fn a_pick_closing_hides_what_was_shown_for_it_before_a_shown_one() {
    let state = a_minimized_dialog_picked_closes("w");
    assert_eq!(window_in(&state, "p").unwrap()["minimized"], true);
    assert_eq!(state["focused"], "w", "{state:#}");
}
