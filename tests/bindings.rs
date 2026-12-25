//! Key bindings: every default action, exact modifiers, locks ignored,
//! keys kept from the client, unbinding, the Mod setting, spawned commands'
//! environment.

mod common;

use common::client::{states, Ev};
use common::*;

// Evdev key codes, as clients get them.
const KEY_Q: u32 = 16;
const KEY_F4: u32 = 62;
const KEY_J: u32 = 36;
const KEY_A: u32 = 30;
const KEY_5: u32 = 6;
const KEY_F5: u32 = 63;
const KEY_RIGHT: u32 = 106;

/// A pila with one focused 400x300 window "a"; returns its geometry.
fn one_window(
    config: &str,
) -> (
    TestPila,
    Client,
    common::client::Window,
    (i64, i64, i64, i64),
) {
    let mut pila = TestPila::with_config(config);
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let geometry = pila.geometry("a");
    (pila, client, window, geometry)
}

#[test]
fn mod_shift_q_closes_and_the_client_never_sees_q() {
    let (mut pila, client, window, _) = one_window("");
    pila.combo("Super+Shift+q");
    client.wait("close request", |s| s.windows[window.0].close_requested);
    client.roundtrip();
    assert!(
        !client.keys().iter().any(|(k, _)| *k == KEY_Q),
        "q reached the client: {:?}",
        client.keys()
    );
}

/// Alt+F4 closes the focused window, as on other desktops, whatever `mod`
/// is; the app doesn't see F4.
#[test]
fn alt_f4_closes() {
    let (mut pila, client, window, _) = one_window("");
    pila.combo("Alt+F4");
    client.wait("close request", |s| s.windows[window.0].close_requested);
    client.roundtrip();
    assert!(
        !client.keys().iter().any(|(k, _)| *k == KEY_F4),
        "F4 reached the client: {:?}",
        client.keys()
    );
}

#[test]
fn modifiers_must_match_exactly() {
    let (mut pila, client, window, _) = one_window("");
    pila.combo("Super+Ctrl+Shift+q");
    // Not a binding: the key goes to the client.
    client.wait("q to reach the client", |s| {
        s.events.iter().any(|e| {
            *e == common::client::Ev::Key {
                key: KEY_Q,
                pressed: false,
            }
        })
    });
    assert!(!client.with_window(window, |w| w.close_requested));
}

#[test]
fn caps_lock_and_num_lock_dont_stop_bindings() {
    let (mut pila, client, window, _) = one_window("");
    pila.key("Caps_Lock");
    pila.key("Num_Lock");
    pila.combo("Super+Shift+q");
    client.wait("close request", |s| s.windows[window.0].close_requested);
}

#[test]
fn plain_keys_reach_the_focused_client() {
    let (mut pila, client, _, _) = one_window("");
    pila.key("a");
    client.wait("a to reach the client", |s| {
        s.events.iter().any(|e| {
            *e == common::client::Ev::Key {
                key: KEY_A,
                pressed: false,
            }
        })
    });
    assert_eq!(client.keys(), vec![(KEY_A, true), (KEY_A, false)]);
}

#[test]
fn a_binding_set_to_none_is_removed() {
    let (mut pila, client, _, _) = one_window("[bindings]\n\"Mod+J\" = \"none\"\n");
    pila.combo("Super+j");
    client.wait("j to reach the client", |s| {
        s.events.iter().any(|e| {
            *e == common::client::Ev::Key {
                key: KEY_J,
                pressed: false,
            }
        })
    });
}

#[test]
fn a_key_without_mod_can_be_bound() {
    let (mut pila, client, window, _) = one_window("[bindings]\n\"F5\" = \"close\"\n");
    pila.key("F5");
    client.wait("close request", |s| s.windows[window.0].close_requested);
    client.roundtrip();
    assert!(!client.keys().iter().any(|(k, _)| *k == KEY_F5));
}

#[test]
fn mod_can_be_alt() {
    let (mut pila, client, window, _) = one_window("mod = \"alt\"\n");
    pila.combo("Super+Shift+q");
    client.wait("q to reach the client", |s| {
        s.events.iter().any(|e| {
            *e == common::client::Ev::Key {
                key: KEY_Q,
                pressed: false,
            }
        })
    });
    assert!(!client.with_window(window, |w| w.close_requested));
    pila.combo("Alt+Shift+q");
    client.wait("close request", |s| s.windows[window.0].close_requested);
}

#[test]
fn pila_mod_overrides_the_config() {
    let mut pila = TestPila::start_with(Options {
        config: "mod = \"alt\"\n".into(),
        env: vec![("PILA_MOD".into(), "ctrl".into())],
        ..Options::default()
    });
    let client = pila.client();
    let window = client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Ctrl+Shift+q");
    client.wait("close request", |s| s.windows[window.0].close_requested);
}

/// A `PILA_MOD` Pila can't read is an error, and the defaults it falls
/// back on have the backend's own Mod (here Super), not another.
#[test]
fn a_bad_pila_mod_falls_back_on_the_backends_mod() {
    let mut pila = TestPila::start_with(Options {
        env: vec![("PILA_MOD".into(), "bogus".into())],
        ..Options::default()
    });
    assert!(pila.log().contains("invalid config"), "not an error");
    let client = pila.client();
    let window = client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+q");
    client.wait("close request", |s| s.windows[window.0].close_requested);
}

#[test]
fn mod_m_and_mod_up_maximize_and_toggle_back() {
    let (mut pila, client, window, before) = one_window("");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == true && w["geometry"]["w"] == 1280
    });
    assert_eq!(pila.geometry("a"), (0, BAR, 1280, 800 - BAR));
    client.wait_configure(window, "maximized", |c| c.has(states::MAXIMIZED));
    pila.combo("Super+m");
    pila.wait("restored", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 400
    });
    assert_eq!(pila.geometry("a"), before);
    pila.combo("Super+Up");
    pila.wait("maximized again", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    pila.combo("Super+Down");
    pila.wait("restored again", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 400
    });
    assert_eq!(pila.geometry("a"), before);
}

#[test]
fn mod_f_toggles_fullscreen_over_the_whole_output() {
    let (mut pila, client, window, before) = one_window("");
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        let w = window_in(s, "a").unwrap();
        w["fullscreen"] == true && w["geometry"]["w"] == 1280
    });
    // No title bar: the whole output.
    assert_eq!(pila.geometry("a"), (0, 0, 1280, 800));
    assert_eq!(pila.window("a")["title_bar"], false);
    client.wait_configure(window, "fullscreen", |c| c.has(states::FULLSCREEN));
    pila.combo("Super+f");
    pila.wait("back", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 400
    });
    assert_eq!(pila.geometry("a"), before);
    assert_eq!(pila.window("a")["title_bar"], true);
}

#[test]
fn mod_n_minimizes() {
    let (mut pila, _client, _, _) = one_window("");
    pila.combo("Super+n");
    let state = pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    assert_eq!(window_in(&state, "a").unwrap()["mapped"], false);
    assert!(state["focused"].is_null());
}

#[test]
fn mod_left_and_right_snap_to_halves_and_again_restores() {
    let (mut pila, client, window, before) = one_window("");
    pila.combo("Super+Left");
    pila.wait("snapped left", |s| {
        let w = window_in(s, "a").unwrap();
        w["snapped"] == "left" && w["geometry"]["w"] == 640
    });
    assert_eq!(pila.geometry("a"), (0, BAR, 640, 800 - BAR));
    let c = client.wait_configure(window, "tiled", |c| c.has(states::TILED_LEFT));
    assert!(c.has(states::TILED_TOP) && c.has(states::TILED_BOTTOM));
    pila.combo("Super+Right");
    pila.wait("snapped right", |s| {
        let w = window_in(s, "a").unwrap();
        w["snapped"] == "right" && w["geometry"]["x"] == 640
    });
    assert_eq!(pila.geometry("a"), (640, BAR, 640, 800 - BAR));
    // The same side again restores the size from before the first snap.
    pila.combo("Super+Right");
    pila.wait("unsnapped", |s| {
        window_in(s, "a").unwrap()["snapped"].is_null()
    });
    pila.wait("its old size", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 400
    });
    assert_eq!(pila.geometry("a"), before);
    client.wait_configure(window, "untiled", |c| !c.has(states::TILED_RIGHT));
}

/// A maximized or fullscreen window snaps out of that state: the app is told
/// it's no longer maximized or fullscreen, and undoing the snap brings back
/// the size it had before it was maximized.
#[test]
fn a_maximized_or_fullscreen_window_snaps_out_of_it() {
    for (fill, field, state) in [
        ("Super+m", "maximized", states::MAXIMIZED),
        ("Super+f", "fullscreen", states::FULLSCREEN),
    ] {
        let (mut pila, client, window, before) = one_window("");
        pila.combo(fill);
        pila.wait(field, |s| {
            let w = window_in(s, "a").unwrap();
            w[field] == true && w["geometry"]["w"] == 1280
        });
        client.wait_configure(window, field, |c| c.has(state));
        pila.combo("Super+Left");
        pila.wait("snapped left", |s| {
            let w = window_in(s, "a").unwrap();
            w["snapped"] == "left" && w[field] == false && w["geometry"]["w"] == 640
        });
        assert_eq!(pila.geometry("a"), (0, BAR, 640, 800 - BAR), "{field}");
        let c = client.wait_configure(window, "tiled", |c| c.has(states::TILED_LEFT));
        assert!(!c.has(state), "{field}: still {field} in {c:?}");
        pila.combo("Super+Left");
        pila.wait("unsnapped", |s| {
            window_in(s, "a").unwrap()["snapped"].is_null()
        });
        pila.wait("its size from before", |s| {
            window_in(s, "a").unwrap()["geometry"]["w"] == 400
        });
        assert_eq!(pila.geometry("a"), before, "{field}");
        assert_eq!(pila.window("a")[field], false, "{field}");
    }
}

#[test]
fn the_restore_action_undoes_a_snap() {
    let (mut pila, _client, _, before) = one_window("[bindings]\n\"Mod+Down\" = \"restore\"\n");
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 640
    });
    pila.combo("Super+Down");
    pila.wait("restored", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 400
    });
    assert_eq!(pila.geometry("a"), before);
}

/// A fullscreen window has no size for `restore` to bring back, nor does it
/// bring back a minimized window over it: nothing happens.
#[test]
fn restore_on_a_fullscreen_window_brings_back_none() {
    let mut pila = TestPila::with_config("[bindings]\n\"Mod+R\" = \"restore\"\n");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.combo("Super+n");
    pila.wait("a minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "game").unwrap()["fullscreen"] == true
    });
    pila.combo("Super+r");
    pila.stays(
        "a stays minimized, the game fullscreen and focused",
        std::time::Duration::from_millis(100),
        |s| {
            window_in(s, "a").unwrap()["minimized"] == true
                && window_in(s, "game").unwrap()["fullscreen"] == true
        },
    );
    pila.wait_focus("game");
}

/// Nor does it bring one back onto an output a fullscreen window covers,
/// with the focus on another output's window: the window minimized last
/// would come back over the game.
#[test]
fn restore_brings_back_none_over_a_fullscreen_window_on_another_output() {
    let mut pila = TestPila::start_with(Options {
        config: "[bindings]\n\"Mod+R\" = \"restore\"\n".into(),
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    // On B: away, minimized, then the game, fullscreen.
    pila.move_to(1920.0, 400.0);
    client.window("away").size(400, 300).create();
    pila.wait_focus("away");
    pila.combo("Super+n");
    pila.wait("away minimized", |s| {
        window_in(s, "away").unwrap()["minimized"] == true
    });
    client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "game").unwrap()["fullscreen"] == true
    });
    // On A: the focused window.
    pila.move_to(640.0, 400.0);
    client.window("work").size(400, 300).create();
    pila.wait_focus("work");
    pila.combo("Super+r");
    pila.stays(
        "away stays minimized, the game fullscreen",
        std::time::Duration::from_millis(100),
        |s| {
            window_in(s, "away").unwrap()["minimized"] == true
                && window_in(s, "game").unwrap()["fullscreen"] == true
        },
    );
    pila.wait_focus("work");
}

/// With no snap or maximize to undo, `restore` brings back the window
/// minimized last on this workspace, focused; one with something to undo
/// has it undone first, and one minimized on another workspace stays.
#[test]
fn the_restore_action_brings_back_the_window_minimized_last() {
    let mut pila = TestPila::with_config("workspaces = 2\n[bindings]\n\"Mod+R\" = \"restore\"\n");
    let client = pila.client();
    // Each minimized as it opens, but c; elsewhere on workspace 2.
    for name in ["elsewhere", "a", "b", "c"] {
        client.window(name).size(400, 300).create();
        pila.wait_focus(name);
        if name == "c" {
            break;
        }
        if name == "elsewhere" {
            pila.combo("Super+Shift+2");
            pila.combo("Super+2");
            pila.wait("on workspace 2", |s| s["workspace"] == 2);
            pila.wait_focus(name);
        }
        pila.combo("Super+n");
        pila.wait("minimized", |s| {
            window_in(s, name).unwrap()["minimized"] == true
        });
        if name == "elsewhere" {
            pila.combo("Super+1");
            pila.wait("on workspace 1", |s| s["workspace"] == 1);
        }
    }
    // c, maximized: restored first.
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "c").unwrap()["maximized"] == true
    });
    pila.combo("Super+r");
    pila.wait("c restored", |s| {
        window_in(s, "c").unwrap()["maximized"] == false
    });
    assert_eq!(pila.window("b")["minimized"], true);
    for name in ["b", "a"] {
        pila.combo("Super+r");
        pila.wait_focus(name);
        assert_eq!(pila.window(name)["minimized"], false);
    }
    pila.combo("Super+r");
    pila.stays(
        "elsewhere stays minimized",
        std::time::Duration::from_millis(100),
        |s| window_in(s, "elsewhere").unwrap()["minimized"] == true && s["workspace"] == 1,
    );
}

/// Mod+Tab passing over minimized windows (each shown while picked, then
/// minimized again), or Escape on one, leaves the window minimized last as
/// it was: `restore` brings back the one the user minimized last, not the
/// one the switcher passed over last.
#[test]
fn a_switch_over_minimized_windows_leaves_the_one_minimized_last() {
    for cancel in [false, true] {
        let mut pila = TestPila::with_config("[bindings]\n\"Mod+R\" = \"restore\"\n");
        let client = pila.client();
        // a minimized, then b; c on screen.
        for name in ["a", "b", "c"] {
            client.window(name).size(400, 300).create();
            pila.wait_focus(name);
            if name != "c" {
                pila.combo("Super+n");
                pila.wait("minimized", |s| {
                    window_in(s, name).unwrap()["minimized"] == true
                });
            }
        }
        // Over b and a (most recent first) and, without Escape, around to c.
        pila.key_press("Super");
        pila.key("Tab");
        pila.wait_focus("b");
        pila.key("Tab");
        pila.wait_focus("a");
        if cancel {
            pila.key("Escape");
        } else {
            pila.key("Tab");
        }
        pila.wait_focus("c");
        pila.key_release("Super");
        pila.wait("a and b minimized again", |s| {
            window_in(s, "a").unwrap()["minimized"] == true
                && window_in(s, "b").unwrap()["minimized"] == true
                && s["switch"].is_null()
        });
        pila.combo("Super+r");
        pila.wait_focus("b");
        assert_eq!(pila.window("a")["minimized"], true, "cancel: {cancel}");
    }
}

/// Waits for window "a" to be snapped to `side` (`None`: not snapped) with
/// `geometry`.
fn wait_snapped(pila: &mut TestPila, side: Option<&str>, geometry: (i64, i64, i64, i64)) {
    let what = format!("snapped {side:?} at {geometry:?}");
    pila.wait(&what, |s| {
        let w = window_in(s, "a").unwrap();
        let snapped = match side {
            Some(side) => w["snapped"] == side,
            None => w["snapped"].is_null(),
        };
        snapped && rect(&w["geometry"]) == geometry
    });
}

/// The arrows go from a half to a quarter and on around the corners, the
/// way back to a half, and down past the bottom restores the old size.
#[test]
fn mod_arrows_compose_halves_into_quarters() {
    let (mut pila, client, window, before) = one_window("");
    let half_h = 400 - BAR;
    pila.combo("Super+Left");
    wait_snapped(&mut pila, Some("left"), (0, BAR, 640, 800 - BAR));
    pila.combo("Super+Up");
    wait_snapped(&mut pila, Some("top-left"), (0, BAR, 640, half_h));
    let c = client.wait_configure(window, "tiled top-left", |c| {
        c.has(states::TILED_LEFT) && !c.has(states::TILED_BOTTOM)
    });
    assert!(
        c.has(states::TILED_TOP) && !c.has(states::TILED_RIGHT),
        "{c:?}"
    );
    pila.combo("Super+Right");
    wait_snapped(&mut pila, Some("top-right"), (640, BAR, 640, half_h));
    pila.combo("Super+Down");
    wait_snapped(&mut pila, Some("right"), (640, BAR, 640, 800 - BAR));
    pila.combo("Super+Down");
    wait_snapped(
        &mut pila,
        Some("bottom-right"),
        (640, 400 + BAR, 640, half_h),
    );
    pila.combo("Super+Down");
    wait_snapped(&mut pila, None, before);
    client.wait_configure(window, "untiled", |c| {
        !c.has(states::TILED_RIGHT) && !c.has(states::TILED_BOTTOM)
    });
}

/// Up from a top quarter maximizes; Down from there brings back the size from
/// before the first snap.
#[test]
fn mod_up_from_a_top_quarter_maximizes() {
    let (mut pila, client, window, before) = one_window("");
    pila.combo("Super+Right");
    wait_snapped(&mut pila, Some("right"), (640, BAR, 640, 800 - BAR));
    pila.combo("Super+Up");
    wait_snapped(&mut pila, Some("top-right"), (640, BAR, 640, 400 - BAR));
    pila.combo("Super+Up");
    pila.wait("maximized", |s| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == true && w["snapped"].is_null() && w["geometry"]["w"] == 1280
    });
    client.wait_configure(window, "maximized", |c| c.has(states::MAXIMIZED));
    // Up again: already as high as it goes.
    pila.combo("Super+Up");
    pila.stays(
        "still maximized",
        std::time::Duration::from_millis(200),
        |s| geometry_in(s, "a") == (0, BAR, 1280, 800 - BAR),
    );
    pila.combo("Super+Down");
    wait_snapped(&mut pila, None, before);
    assert_eq!(pila.window("a")["maximized"], false);
}

/// Toward the side a quarter is already against restores it, as the same
/// half again does.
#[test]
fn mod_arrow_toward_the_side_a_quarter_is_against_restores() {
    let (mut pila, _client, _, before) = one_window("");
    pila.combo("Super+Left");
    wait_snapped(&mut pila, Some("left"), (0, BAR, 640, 800 - BAR));
    pila.combo("Super+Down");
    wait_snapped(
        &mut pila,
        Some("bottom-left"),
        (0, 400 + BAR, 640, 400 - BAR),
    );
    pila.combo("Super+Left");
    wait_snapped(&mut pila, None, before);
}

/// The other bindings may name the action too.
#[test]
fn snap_takes_a_direction() {
    let (mut pila, _client, _, _) = one_window(
        "[bindings]\n\"Mod+h\" = \"snap-toward left\"\n\"Mod+k\" = \"snap-toward up\"\n",
    );
    pila.combo("Super+h");
    wait_snapped(&mut pila, Some("left"), (0, BAR, 640, 800 - BAR));
    pila.combo("Super+k");
    wait_snapped(&mut pila, Some("top-left"), (0, BAR, 640, 400 - BAR));
}

/// Moving a snapped window with the keyboard takes it out of the snap: it
/// gets its size from before back, its corner moved from where it was.
#[test]
fn mod_shift_arrows_unsnap_a_snapped_window_where_it_is() {
    let (mut pila, client, window, (_, _, w, h)) = one_window("");
    pila.combo("Super+Left");
    pila.wait("snapped left", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && a["geometry"]["w"] == 640
    });
    assert_eq!(pila.geometry("a"), (0, BAR, 640, 800 - BAR));
    pila.combo("Super+Shift+Right");
    pila.wait("unsnapped, moved by 40", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"].is_null() && rect(&a["geometry"]) == (40, BAR, w, h)
    });
    client.wait_configure(window, "untiled", |c| !c.has(states::TILED_LEFT));
}

#[test]
fn mod_shift_arrows_move_by_40() {
    let (mut pila, _client, _, (x, y, w, h)) = one_window("");
    for (keys, dx, dy) in [
        ("Super+Shift+Left", -40, 0),
        ("Super+Shift+Up", -40, -40),
        ("Super+Shift+Right", 0, -40),
        ("Super+Shift+Down", 0, 0),
    ] {
        pila.combo(keys);
        pila.wait(keys, |s| geometry_in(s, "a") == (x + dx, y + dy, w, h));
    }
}

/// Keyboard moves go past any edge, the top too, but don't take the window
/// off every output; and a step to the side leaves one past the top there.
#[test]
fn keyboard_moves_keep_the_window_reachable() {
    let (mut pila, _client, _, (_, _, w, h)) = one_window("");
    for _ in 0..30 {
        pila.combo("Super+Shift+Up");
    }
    pila.settle();
    let (_, top, ..) = pila.geometry("a");
    assert!(top < 0, "stopped at the top: y = {top}");
    assert!(top + h > 0, "above every output: y = {top}, h = {h}");
    for _ in 0..40 {
        pila.combo("Super+Shift+Left");
    }
    pila.settle();
    let (x, y, ..) = pila.geometry("a");
    assert!(x + w > 0, "left every output: x = {x}");
    assert_eq!(y, top);
    for _ in 0..40 {
        pila.combo("Super+Shift+Down");
    }
    pila.settle();
    let (_, y, ..) = pila.geometry("a");
    assert!(y - BAR < 800, "below every output: y = {y}, h = {h}");
}

#[test]
fn mod_ctrl_arrows_resize_by_40() {
    let (mut pila, _client, _, (x, y, w, h)) = one_window("");
    for (keys, dw, dh) in [
        ("Super+Ctrl+Right", 40, 0),
        ("Super+Ctrl+Down", 40, 40),
        ("Super+Ctrl+Left", 0, 40),
        ("Super+Ctrl+Up", 0, 0),
    ] {
        pila.combo(keys);
        pila.wait(keys, |s| geometry_in(s, "a") == (x, y, w + dw, h + dh));
    }
}

/// Of a window drawing its own decorations: one with Pila's title bar stops
/// at its buttons (`grabs::a_window_with_a_title_bar_is_no_narrower_than_its_buttons`).
#[test]
fn keyboard_resizes_stop_at_40() {
    let mut pila = TestPila::with_config("");
    let client = pila.client();
    let _window = client
        .window("a")
        .size(400, 300)
        .decorations(common::client::Decorations::Client)
        .create();
    pila.wait_focus("a");
    let (x, y, _, _) = pila.geometry("a");
    for _ in 0..12 {
        pila.combo("Super+Ctrl+Left");
    }
    pila.wait("40 wide", |s| geometry_in(s, "a") == (x, y, 40, 300));
}

/// Keyboard resizes keep within the window's minimum and maximum size, as
/// the pointer's do: shrinking past the minimum asks for nothing smaller,
/// so the next grow shows at once.
#[test]
fn keyboard_resizes_keep_within_the_size_limits() {
    let mut pila = TestPila::with_config("");
    let client = pila.client();
    let window = client
        .window("a")
        .size(400, 300)
        .min_size(300, 200)
        .max_size(480, 400)
        .create();
    pila.wait_focus("a");
    let (x, y, _, _) = pila.geometry("a");
    for _ in 0..10 {
        pila.combo("Super+Ctrl+Left");
    }
    pila.wait("at its minimum width", |s| {
        geometry_in(s, "a") == (x, y, 300, 300)
    });
    pila.settle();
    client.roundtrip();
    let narrowest = client
        .configures(window)
        .iter()
        .map(|c| c.size.0)
        .filter(|w| *w > 0)
        .min();
    assert_eq!(narrowest, Some(300), "{:?}", client.configures(window));
    pila.combo("Super+Ctrl+Right");
    pila.wait("40 wider at once", |s| {
        geometry_in(s, "a") == (x, y, 340, 300)
    });
    for _ in 0..5 {
        pila.combo("Super+Ctrl+Down");
    }
    pila.wait("at its maximum height", |s| {
        geometry_in(s, "a") == (x, y, 340, 400)
    });
    pila.settle();
    client.roundtrip();
    let tallest = client.configures(window).iter().map(|c| c.size.1).max();
    assert_eq!(tallest, Some(400), "{:?}", client.configures(window));
}

/// A window of a fixed size (minimum = maximum) isn't resized from the
/// keyboard: it gets no configure at all.
#[test]
fn keyboard_resizes_leave_a_fixed_size_window_alone() {
    let mut pila = TestPila::with_config("");
    let client = pila.client();
    let window = client
        .window("a")
        .size(400, 300)
        .min_size(400, 300)
        .max_size(400, 300)
        .create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    pila.settle();
    client.roundtrip();
    let configures = client.configures(window).len();
    pila.combo("Super+Ctrl+Right");
    pila.combo("Super+Ctrl+Up");
    pila.stays(
        "the same size",
        std::time::Duration::from_millis(200),
        |s| geometry_in(s, "a") == before,
    );
    client.roundtrip();
    assert_eq!(client.configures(window).len(), configures);
}

/// `force-close` ends the focused window's app (Wayland: disconnected);
/// nothing else.
#[test]
fn the_force_close_action_disconnects_the_focused_windows_app() {
    let mut pila = TestPila::with_config("[bindings]\n\"Mod+k\" = \"force-close\"\n");
    let other = pila.client();
    other.window("b").size(200, 200).create();
    pila.wait_focus("b");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    client.expect_error();
    pila.combo("Super+k");
    client.wait_error();
    pila.wait("a gone", |s| window_in(s, "a").is_none());
    other.roundtrip();
    assert_eq!(other.error(), None);
    assert!(window_in(&pila.state(), "b").is_some());
}

#[test]
fn moving_or_resizing_a_filled_window_does_nothing() {
    let (mut pila, _client, _, _) = one_window("");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    pila.combo("Super+Shift+Left");
    pila.combo("Super+Ctrl+Left");
    pila.combo("Super+c");
    pila.stays(
        "still maximized",
        std::time::Duration::from_millis(200),
        |s| geometry_in(s, "a") == (0, BAR, 1280, 800 - BAR),
    );
}

#[test]
fn mod_c_centers() {
    let (mut pila, _client, _, before) = one_window("");
    pila.combo("Super+Shift+Left");
    pila.combo("Super+Shift+Up");
    pila.wait("moved", |s| {
        window_in(s, "a").unwrap()["geometry"]["x"] == before.0 - 40
    });
    pila.combo("Super+c");
    pila.wait("centered", |s| geometry_in(s, "a") == before);
}

#[test]
fn mod_return_runs_the_terminal() {
    let mut pila = TestPila::with_config("terminal = \"echo terminal > $XDG_RUNTIME_DIR/out\"\n");
    pila.combo("Super+Return");
    assert_eq!(pila.wait_file("out"), "terminal\n");
}

#[test]
fn pila_terminal_overrides_the_config() {
    let mut pila = TestPila::start_with(Options {
        config: "terminal = \"echo config > $XDG_RUNTIME_DIR/out\"\n".into(),
        env: vec![(
            "PILA_TERMINAL".into(),
            "echo env > $XDG_RUNTIME_DIR/out".into(),
        )],
        ..Options::default()
    });
    pila.combo("Super+Return");
    assert_eq!(pila.wait_file("out"), "env\n");
}

#[test]
fn mod_d_runs_the_launcher_and_pila_launcher_overrides_it() {
    let mut pila = TestPila::with_config("launcher = \"echo launcher > $XDG_RUNTIME_DIR/out\"\n");
    pila.combo("Super+d");
    assert_eq!(pila.wait_file("out"), "launcher\n");

    let mut pila = TestPila::start_with(Options {
        config: "launcher = \"echo config > $XDG_RUNTIME_DIR/out\"\n".into(),
        env: vec![(
            "PILA_LAUNCHER".into(),
            "echo env > $XDG_RUNTIME_DIR/out".into(),
        )],
        ..Options::default()
    });
    pila.combo("Super+d");
    assert_eq!(pila.wait_file("out"), "env\n");
}

#[test]
fn the_bar_and_the_launcher_come_from_the_example_config() {
    use std::os::unix::fs::PermissionsExt;
    // A waybar, a mako and a fuzzel on PATH that say they ran.
    let bin = std::env::temp_dir().join(format!("pila-tools-bin-{}", std::process::id()));
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["waybar", "mako", "fuzzel"] {
        let script = bin.join(name);
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho {name} > \"$XDG_RUNTIME_DIR/{name}\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

    // No config file: the one written from the example starts the bar and
    // binds the launcher.
    let mut pila = TestPila::start_with(Options {
        default_config_path: true,
        env: vec![("PATH".into(), path.clone())],
        ..Options::default()
    });
    pila.wait_log("created the config from the example");
    assert_eq!(pila.wait_file("waybar"), "waybar\n");
    assert_eq!(pila.wait_file("mako"), "mako\n");
    pila.combo("Super+d");
    assert_eq!(pila.wait_file("fuzzel"), "fuzzel\n");

    // A file of one's own that leaves them out: the built-in example's, as
    // every setting it leaves out.
    let mut pila = TestPila::start_with(Options {
        default_config_path: true,
        config: "# mine\n".into(),
        env: vec![("PATH".into(), path.clone())],
        ..Options::default()
    });
    assert_eq!(pila.wait_file("waybar"), "waybar\n");
    assert_eq!(pila.wait_file("mako"), "mako\n");
    pila.combo("Super+d");
    assert_eq!(pila.wait_file("fuzzel"), "fuzzel\n");

    // `launcher = ""` and `autostart = []`: neither, though both are installed.
    let mut pila = TestPila::start_with(Options {
        default_config_path: true,
        config: "launcher = \"\"\nautostart = []\n".into(),
        env: vec![("PATH".into(), path)],
        ..Options::default()
    });
    pila.combo("Super+d");
    let state = pila.settle();
    assert_eq!(state["children"], 0);
    let _ = std::fs::remove_dir_all(&bin);
}

#[test]
fn mod_d_without_a_launcher_does_nothing() {
    // `""` for none: a file that leaves it out gets the example's.
    let (mut pila, client, _, _) = one_window("launcher = \"\"\n");
    pila.combo("Super+d");
    client.roundtrip();
    let state = pila.settle();
    assert_eq!(state["children"], 0);
    assert_eq!(state["focused"], "a");
}

/// A launcher that stays running, so `children` counts its runs at once.
const STAYING_LAUNCHER: &str = "launcher = \"exec sleep 600\"\n";

/// How many times the launcher has run (and the programs Pila started).
fn runs(pila: &mut TestPila) -> u64 {
    pila.state()["children"].as_u64().unwrap()
}

#[test]
fn tapping_mod_alone_runs_the_launcher_and_the_client_sees_mod() {
    let (mut pila, client, _, _) =
        one_window("launcher = \"echo launcher > $XDG_RUNTIME_DIR/out\"\n");
    pila.key("Super");
    assert_eq!(pila.wait_file("out"), "launcher\n");
    // Like any modifier, it reached the client, release included.
    const KEY_LEFTMETA: u32 = 125;
    client.wait("Super's release", |s| {
        s.events.iter().any(|e| {
            *e == common::client::Ev::Key {
                key: KEY_LEFTMETA,
                pressed: false,
            }
        })
    });
}

#[test]
fn either_super_taps_and_holding_it_doesnt_cancel() {
    let mut pila = TestPila::with_config(STAYING_LAUNCHER);
    pila.key("Super_R");
    assert_eq!(runs(&mut pila), 1);
    // Held a while (moving the pointer), then released.
    pila.key_press("Super");
    pila.move_by(50.0, 20.0);
    assert_eq!(runs(&mut pila), 1, "ran on the press");
    pila.key_release("Super");
    assert_eq!(runs(&mut pila), 2);
}

#[test]
fn mod_with_another_key_isnt_a_tap() {
    let mut pila = TestPila::with_config(STAYING_LAUNCHER);
    // Mod+D runs the launcher once, not twice.
    pila.combo("Super+d");
    assert_eq!(runs(&mut pila), 1);
    // An unbound combo, another modifier, the switcher: nothing.
    pila.combo("Super+x");
    pila.combo("Super+Shift");
    pila.combo("Shift+Super");
    pila.combo("Ctrl+Super");
    pila.combo("Super+Tab");
    pila.key_press("Super");
    pila.key("Alt");
    pila.key_release("Super");
    assert_eq!(runs(&mut pila), 1);
    // And a tap after them still is one.
    pila.key("Super");
    assert_eq!(runs(&mut pila), 2);
}

#[test]
fn a_click_or_scroll_while_mod_is_held_isnt_a_tap() {
    let (mut pila, _client, _, (x, y, ..)) = one_window(STAYING_LAUNCHER);
    // Mod+drag moves the window.
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.move_by(30.0, 30.0);
    pila.release("left");
    pila.key_release("Super");
    pila.key_press("Super");
    pila.scroll("wheel", 0.0, 15.0);
    pila.key_release("Super");
    assert_eq!(runs(&mut pila), 0);
}

#[test]
fn a_touchpad_gesture_while_mod_is_held_isnt_a_tap() {
    let mut pila = TestPila::with_config(STAYING_LAUNCHER);
    for kind in ["hold", "pinch", "swipe"] {
        pila.key_press("Super");
        pila.gesture(json!({ "kind": kind, "phase": "begin", "fingers": 2 }));
        pila.gesture(json!({ "kind": kind, "phase": "end" }));
        pila.key_release("Super");
    }
    assert_eq!(runs(&mut pila), 0);
}

#[test]
fn the_tap_follows_mod_and_can_be_rebound_or_removed() {
    let mut pila = TestPila::with_config(&format!("mod = \"alt\"\n{STAYING_LAUNCHER}"));
    pila.key("Super");
    assert_eq!(runs(&mut pila), 0);
    pila.key("Alt");
    assert_eq!(runs(&mut pila), 1);

    let mut pila = TestPila::with_config(&format!(
        "{STAYING_LAUNCHER}terminal = \"exec sleep 600\"\n\
         [bindings]\n\"Mod\" = \"none\"\n\"Ctrl\" = \"terminal\"\n"
    ));
    pila.key("Super");
    assert_eq!(runs(&mut pila), 0);
    pila.key("Ctrl");
    assert_eq!(runs(&mut pila), 1);
}

/// `default-bindings = false` (a greeter's compositor, a scheme of one's
/// own): Pila's default bindings are gone, Mod+M and Mod+Return reach the
/// app and the tapped Mod starts nothing; the user's own still work.
#[test]
fn default_bindings_false_leaves_only_the_users_bindings() {
    let (mut pila, client, _, _) = one_window(&format!(
        "default-bindings = false\n{STAYING_LAUNCHER}terminal = \"exec sleep 600\"\n\
         [bindings]\n\"Mod+x\" = \"maximize\"\n"
    ));
    pila.combo("Super+m");
    pila.combo("Super+Return");
    pila.key("Super");
    // m (50) reached the app: Pila didn't take it.
    client.wait("m", |s| {
        s.events.iter().any(|e| {
            *e == common::client::Ev::Key {
                key: 50,
                pressed: true,
            }
        })
    });
    let state = pila.settle();
    assert_eq!(window_in(&state, "a").unwrap()["maximized"], false);
    assert_eq!(runs(&mut pila), 0, "nothing was started");
    pila.combo("Super+x");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == true
    });
}

#[test]
fn spawned_commands_get_the_session_environment() {
    let mut pila = TestPila::start_with(Options {
        config: "[bindings]\n\"Mod+x\" = \"spawn env > $XDG_RUNTIME_DIR/env\"\n".into(),
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    pila.move_to(1500.0, 100.0);
    pila.combo("Super+x");
    let env = pila.wait_file("env");
    let var = |name: &str| {
        env.lines()
            .find_map(|l| l.strip_prefix(&format!("{name}=")))
            .map(str::to_string)
    };
    assert_eq!(
        var("WAYLAND_DISPLAY").as_deref(),
        Some(pila.display.as_str())
    );
    assert_eq!(var("XDG_CURRENT_DESKTOP").as_deref(), Some("pila"));
    assert_eq!(var("XDG_SESSION_TYPE").as_deref(), Some("wayland"));
    assert_eq!(var("PILA_OUTPUT").as_deref(), Some("B"));
    // The display reserved for Xwayland, from the start.
    let state = pila.state();
    if let Some(display) = state["xwayland"].as_u64() {
        assert_eq!(var("DISPLAY"), Some(format!(":{display}")));
    }
}

/// With no output left, a command gets no `PILA_OUTPUT`: not one Pila was
/// started with, nor an output that's gone.
#[test]
fn a_command_spawned_with_no_output_gets_no_pila_output() {
    let mut pila = TestPila::start_with(Options {
        config: "[bindings]\n\"Mod+x\" = \"spawn echo \\\"${PILA_OUTPUT-unset}\\\" > $XDG_RUNTIME_DIR/out\"\n"
            .into(),
        env: vec![("PILA_OUTPUT".into(), "stale".into())],
        ..Options::default()
    });
    pila.request(json!({ "cmd": "output_remove", "name": "HEADLESS-1" }));
    pila.wait("no output", |s| {
        s["outputs"].as_array().is_some_and(|o| o.is_empty())
    });
    pila.combo("Super+x");
    assert_eq!(pila.wait_file("out"), "unset\n");
}

/// A command whose shell can't start is logged, and Pila goes on.
#[test]
fn a_command_that_cant_start_leaves_pila_running() {
    let mut pila = TestPila::start_with(Options {
        config: "[bindings]\n\"Mod+x\" = \"spawn true\"\n".into(),
        env: vec![("PILA_HEADLESS_SHELL".into(), "/nonexistent/sh".into())],
        ..Options::default()
    });
    pila.combo("Super+x");
    pila.wait_log("failed to spawn");
    let client = pila.client();
    client.window("a").create();
    pila.wait_window("a");
    assert!(pila.alive());
}

/// `[environment]` reaches what Pila starts, a reload changes it for what
/// starts next, and Pila's own variables stay Pila's.
#[test]
fn the_environment_section_reaches_what_pila_starts() {
    let config = |value: &str| {
        format!(
            "[environment]\nLANGUAGE = \"{value}\"\nINHERITED = false\nWAYLAND_DISPLAY = \"nope\"\n\
             [bindings]\n\"Mod+x\" = \"spawn env > $XDG_RUNTIME_DIR/env\"\n"
        )
    };
    let mut pila = TestPila::start_with(Options {
        config: config("zh_CN:zh"),
        env: vec![("INHERITED".into(), "from the session".into())],
        ..Options::default()
    });
    let env_of_x = |pila: &mut TestPila| {
        let _ = std::fs::remove_file(pila.dir.join("env"));
        pila.combo("Super+x");
        let env = pila.wait_file("env");
        move |name: &str| {
            env.lines()
                .find_map(|l| l.strip_prefix(&format!("{name}=")))
                .map(str::to_string)
        }
    };
    let var = env_of_x(&mut pila);
    assert_eq!(var("LANGUAGE").as_deref(), Some("zh_CN:zh"));
    assert_eq!(var("INHERITED"), None);
    assert_eq!(
        var("WAYLAND_DISPLAY").as_deref(),
        Some(pila.display.as_str())
    );
    pila.wait_log("summary=\"Config warning\"");
    assert!(pila
        .log()
        .contains("[environment] WAYLAND_DISPLAY: Pila sets it itself"));

    pila.wait_log("watching the config for changes");
    pila.write_config(&config("es_CR:es"));
    pila.wait_log("summary=\"Config reloaded with a warning\"");
    let var = env_of_x(&mut pila);
    assert_eq!(var("LANGUAGE").as_deref(), Some("es_CR:es"));
}

/// Pila holds a descriptor or more per client, buffer and fence: it raises
/// its own limit of open files to the hard one, and what it starts gets the
/// limit Pila was started with (programs using `select()` break past 1024).
#[test]
fn pila_raises_its_open_files_limit_and_spawned_commands_get_the_old_one() {
    let pila = TestPila::start_with(Options {
        command: Some("ulimit -Sn > \"$XDG_RUNTIME_DIR/nofile\"".into()),
        soft_file_limit: Some(256),
        ..Options::default()
    });
    let limits = std::fs::read_to_string(format!("/proc/{}/limits", pila.pid())).unwrap();
    let open_files: Vec<&str> = limits
        .lines()
        .find(|l| l.starts_with("Max open files"))
        .unwrap()
        .split_whitespace()
        .collect();
    // "Max open files <soft> <hard> files"
    assert_eq!(open_files[3], open_files[4], "{limits}");
    assert_ne!(open_files[3], "256", "{limits}");
    assert_eq!(pila.wait_file("nofile").trim(), "256");
}

/// A pila started from inside another compositor's session (nested, or a
/// TTY run from a terminal there) doesn't pass on that compositor's IPC
/// sockets: desktop shells pick their backend by
/// them, and would drive the other compositor instead of pila.
#[test]
fn spawned_commands_dont_see_another_compositors_sockets() {
    let others = [
        "NIRI_SOCKET",
        "SWAYSOCK",
        "I3SOCK",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "MANGO_INSTANCE_SIGNATURE",
        "UMBRIEL_SOCKET",
        "LABWC_PID",
        "MIRACLESOCK",
        "AQUEOUS_SOCKET",
        "SCROLLSOCK",
        "KDE_FULL_SESSION",
    ];
    let mut pila = TestPila::start_with(Options {
        config: "[bindings]\n\"Mod+x\" = \"spawn env > $XDG_RUNTIME_DIR/env\"\n".into(),
        env: others
            .iter()
            .map(|name| (name.to_string(), "/elsewhere".to_string()))
            .collect(),
        ..Options::default()
    });
    pila.combo("Super+x");
    let env = pila.wait_file("env");
    for name in others {
        assert!(
            !env.lines().any(|l| l.starts_with(&format!("{name}="))),
            "{name} reached the command:\n{env}"
        );
    }
}

#[test]
fn digits_past_the_workspaces_reach_the_client() {
    let (mut pila, client, _, _) = one_window("workspaces = 4\n");
    pila.combo("Super+5");
    client.wait("5 to reach the client", |s| {
        s.events.iter().any(|e| {
            *e == common::client::Ev::Key {
                key: KEY_5,
                pressed: false,
            }
        })
    });
    assert_eq!(pila.state()["workspace"], 1);
}

#[test]
fn bindings_ignore_unfocused_state_without_a_window() {
    // No window: window actions do nothing, and pila keeps running.
    let mut pila = TestPila::start();
    for keys in [
        "Super+Shift+q",
        "Super+m",
        "Super+n",
        "Super+f",
        "Super+Left",
        "Super+Down",
        "Super+Shift+Left",
        "Super+Ctrl+Right",
        "Super+c",
        "Super+Tab",
    ] {
        pila.combo(keys);
    }
    pila.settle();
    assert!(pila.alive());
}

/// The two screenshot bindings run grim: Mod+Ctrl+S the output under the
/// pointer (`PILA_OUTPUT`) to a file in ~/Pictures, Mod+Shift+S a region
/// picked with slurp to the clipboard (wl-copy). Stand-ins on the `PATH` log
/// how they're called.
#[test]
fn the_screenshot_bindings_run_grim() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("pila-screenshots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, script) in [
        ("grim", "echo \"grim $*\" >> \"$XDG_RUNTIME_DIR/shots\""),
        ("slurp", "echo 1,2 3x4"),
        (
            "wl-copy",
            "cat >/dev/null; echo wl-copy >> \"$XDG_RUNTIME_DIR/shots\"",
        ),
    ] {
        let path = bin.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut pila = TestPila::start_with(Options {
        env: vec![
            ("PATH".into(), path),
            ("HOME".into(), home.display().to_string()),
        ],
        ..Options::default()
    });
    let shots = pila.dir.join("shots");
    let logged = |wanted: &str| {
        let started = std::time::Instant::now();
        loop {
            let log = std::fs::read_to_string(&shots).unwrap_or_default();
            if log.contains(wanted) {
                return log;
            }
            assert!(started.elapsed().as_secs() < 10, "no {wanted:?} in {log:?}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };

    pila.combo("Super+Ctrl+s");
    let log = logged("grim -o HEADLESS-1 ");
    let file = log.trim().rsplit(' ').next().unwrap().to_string();
    assert!(
        file.starts_with(&format!("{}/Pictures/screenshot-", home.display())),
        "{log}"
    );
    assert!(home.join("Pictures").is_dir());
    pila.combo("Super+Shift+s");
    logged("grim -g 1,2 3x4 -\nwl-copy\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A keypad's digit is bound by the name of what it types with Num Lock on,
/// and by its other name with it off (either way, if only that is bound).
#[test]
fn a_keypad_digit_is_bound_by_its_name() {
    let mut pila = TestPila::with_config(
        "[bindings]\n\"Mod+KP_1\" = \"workspace 2\"\n\"Mod+KP_End\" = \"workspace 3\"\n\
         \"Mod+KP_Home\" = \"workspace 4\"\n",
    );
    let combo = |pila: &mut TestPila, key: &str, workspace: i64| {
        pila.key_press("Super_L");
        pila.key(key);
        pila.key_release("Super_L");
        pila.wait(&format!("{key}: workspace {workspace}"), |s| {
            s["workspace"] == workspace
        });
    };
    combo(&mut pila, "KP_End", 3);
    pila.key("Num_Lock");
    combo(&mut pila, "KP_End", 2);
    combo(&mut pila, "KP_Home", 4);
}

/// However far one event turns the wheel (a device or a nested host's
/// scroll reporting a huge value), it runs a bounded number of steps: Pila
/// doesn't spin through them, and keeps answering.
#[test]
fn a_huge_wheel_turn_runs_a_bounded_number_of_steps() {
    let (mut pila, client, _, (x, y, ..)) = one_window(
        r#"
[bindings]
"Ctrl+WheelScrollRight" = "maximize"
"#,
    );
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    client.wait("pointer enter", |s| s.pointer_name.is_some());
    pila.key_press("Control_L");
    pila.scroll("wheel", 1e12, 0.0);
    pila.key_release("Control_L");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == true
    });
}

/// Wheel steps are bound like keys: other modifiers and directions, and
/// "none" gives a default back to the apps. A touchpad's scrolling is never
/// a wheel step.
#[test]
fn wheel_bindings_are_configurable() {
    let (mut pila, client, _, (x, y, ..)) = one_window(
        r#"
[bindings]
"Ctrl+WheelScrollRight" = "maximize"
"Mod+WheelScrollDown" = "none"
"#,
    );
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    client.wait("pointer enter", |s| s.pointer_name.is_some());

    pila.key_press("Control_L");
    pila.scroll("wheel", 1.0, 0.0);
    pila.key_release("Control_L");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == true
    });

    // Unbound: the window gets the notch, and the workspace stays.
    pila.key_press("Super_L");
    pila.scroll("wheel", 0.0, 1.0);
    pila.key_release("Super_L");
    client.wait("the notch", |s| {
        s.events.iter().any(|e| {
            matches!(
                e,
                Ev::AxisV120 {
                    horizontal: false,
                    value: 120
                }
            )
        })
    });
    // A touchpad with Mod: scrolling too, up included.
    pila.key_press("Super_L");
    pila.scroll("finger", 0.0, -20.0);
    pila.key_release("Super_L");
    client.wait("the touchpad scroll", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Axis { horizontal: false, value } if *value == -20.0))
    });
    assert_eq!(pila.state()["workspace"], 1);
    assert!(!client.events().iter().any(|e| matches!(
        e,
        Ev::AxisV120 {
            horizontal: true,
            ..
        }
    )));
}

/// Quick repeats, and Mod+Shift+Right (move right by 40) repeating.
const REPEATING: &str = "[keyboard]\nrepeat-delay = 150\nrepeat-rate = 20\n\n[bindings]\n\
                         \"Mod+Shift+Right\" = { action = \"move-right\", repeat = true }\n";

fn hold_mod_shift_right(pila: &mut TestPila) {
    pila.key_press("Super");
    pila.key_press("Shift");
    pila.key_press("Right");
}

fn x_of(state: &Value) -> i64 {
    geometry_in(state, "a").0
}

/// `repeat = true`: held, the binding runs again at the keyboard's repeat
/// delay and rate, and stops when the key is released; the client never
/// sees the key.
#[test]
fn a_repeating_binding_runs_while_its_key_is_held() {
    let (mut pila, client, _, (x, ..)) = one_window(REPEATING);
    hold_mod_shift_right(&mut pila);
    pila.wait("three moves or more", |s| x_of(s) >= x + 3 * 40);
    pila.key_release("Right");
    // A repeat may have been on its way as the release came.
    std::thread::sleep(std::time::Duration::from_millis(60));
    let stopped = x_of(&pila.state());
    pila.stays(
        "no more moves",
        std::time::Duration::from_millis(400),
        |s| x_of(s) == stopped,
    );
    pila.key_release("Shift");
    pila.key_release("Super");
    client.roundtrip();
    assert!(
        !client.keys().iter().any(|(k, _)| *k == KEY_RIGHT),
        "Right reached the client: {:?}",
        client.keys()
    );
}

/// Without `repeat`, a held binding runs once, however long it's held.
#[test]
fn a_binding_runs_once_while_held_without_repeat() {
    let (mut pila, _client, _, (x, ..)) =
        one_window("[keyboard]\nrepeat-delay = 150\nrepeat-rate = 20\n");
    hold_mod_shift_right(&mut pila);
    pila.wait("a move", |s| x_of(s) == x + 40);
    pila.stays(
        "one move only",
        std::time::Duration::from_millis(500),
        |s| x_of(s) == x + 40,
    );
    pila.key_release("Right");
    pila.key_release("Shift");
    pila.key_release("Super");
}

/// Another key pressed while a binding repeats stops it, as xkb's repeat
/// goes to the last key pressed.
#[test]
fn another_key_stops_a_repeating_binding() {
    let (mut pila, _client, _, (x, ..)) = one_window(REPEATING);
    hold_mod_shift_right(&mut pila);
    pila.wait("two moves or more", |s| x_of(s) >= x + 2 * 40);
    pila.key_press("F9");
    std::thread::sleep(std::time::Duration::from_millis(60));
    let stopped = x_of(&pila.state());
    pila.stays(
        "no more moves",
        std::time::Duration::from_millis(400),
        |s| x_of(s) == stopped,
    );
    pila.key_release("F9");
    pila.key_release("Right");
    pila.key_release("Shift");
    pila.key_release("Super");
}

/// A modifier pressed while a binding repeats doesn't stop it: xkb repeats
/// the last key pressed that repeats, and modifiers don't.
#[test]
fn a_modifier_pressed_doesnt_stop_a_repeating_binding() {
    let (mut pila, _client, _, (x, ..)) = one_window(REPEATING);
    hold_mod_shift_right(&mut pila);
    pila.wait("a move or more", |s| x_of(s) >= x + 40);
    pila.key_press("Control");
    let moved = x_of(&pila.state());
    pila.wait("two more moves", |s| x_of(s) >= moved + 2 * 40);
    pila.key_release("Control");
    pila.key_release("Right");
    pila.key_release("Shift");
    pila.key_release("Super");
}

/// A modal panel that shows while a binding repeats (the quit dialog,
/// opened from elsewhere) stops it: nothing runs behind the panel.
#[test]
fn a_modal_panel_stops_a_repeating_binding() {
    let (mut pila, _client, _, (x, ..)) = one_window(REPEATING);
    hold_mod_shift_right(&mut pila);
    pila.wait("two moves or more", |s| x_of(s) >= x + 2 * 40);
    assert!(pila.msg(&["action", "confirm-quit"]).status.success());
    pila.wait("the quit dialog", |s| !s["quit_dialog"]["shown"].is_null());
    std::thread::sleep(std::time::Duration::from_millis(60));
    let stopped = x_of(&pila.state());
    pila.stays(
        "no more moves",
        std::time::Duration::from_millis(400),
        |s| x_of(s) == stopped,
    );
    pila.key_release("Right");
    pila.key_release("Shift");
    pila.key_release("Super");
}

/// The volume keys' default bindings run wpctl, the brightness keys
/// brightnessctl and the media keys playerctl.
#[test]
fn volume_brightness_and_media_keys_run_wpctl_brightnessctl_and_playerctl() {
    use std::os::unix::fs::PermissionsExt;
    // Programs on PATH that write their arguments to a file of their name.
    let bin = std::env::temp_dir().join(format!("pila-media-bin-{}", std::process::id()));
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["wpctl", "brightnessctl", "playerctl"] {
        let script = bin.join(name);
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho \"$@\" >> \"$XDG_RUNTIME_DIR/{name}\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut pila = TestPila::start_with(Options {
        env: vec![("PATH".into(), path)],
        ..Options::default()
    });
    let ran = |pila: &mut TestPila, key: &str, calls: &[(&str, &str)]| {
        pila.key(key);
        for (program, args) in calls {
            assert_eq!(
                pila.wait_file(program),
                format!("{args}\n"),
                "{key}: {program}"
            );
            std::fs::remove_file(pila.dir.join(program)).unwrap();
        }
    };
    let volume_up = "set-volume -l 1 @DEFAULT_AUDIO_SINK@ 5%+";
    ran(&mut pila, "XF86AudioRaiseVolume", &[("wpctl", volume_up)]);
    let volume_down = "set-volume @DEFAULT_AUDIO_SINK@ 5%-";
    ran(&mut pila, "XF86AudioLowerVolume", &[("wpctl", volume_down)]);
    let mute = "set-mute @DEFAULT_AUDIO_SINK@ toggle";
    ran(&mut pila, "XF86AudioMute", &[("wpctl", mute)]);
    let mic = "set-mute @DEFAULT_AUDIO_SOURCE@ toggle";
    ran(&mut pila, "XF86AudioMicMute", &[("wpctl", mic)]);
    ran(
        &mut pila,
        "XF86MonBrightnessUp",
        &[("brightnessctl", "-q set 5%+")],
    );
    ran(
        &mut pila,
        "XF86MonBrightnessDown",
        &[("brightnessctl", "-q -n set 5%-")],
    );
    for (key, args) in [
        ("XF86AudioPlay", "play-pause"),
        ("XF86AudioPause", "play-pause"),
        ("XF86AudioNext", "next"),
        ("XF86AudioPrev", "previous"),
        ("XF86AudioStop", "stop"),
    ] {
        ran(&mut pila, key, &[("playerctl", args)]);
    }
    let _ = std::fs::remove_dir_all(&bin);
}

/// A binding whose program isn't installed says so in a notification, once
/// however often it's pressed; a program that exits as the shell does for one
/// it can't find (127), with everything there, says nothing.
#[test]
fn a_binding_whose_program_isnt_installed_says_so_once() {
    use std::os::unix::fs::PermissionsExt;
    let bin = std::env::temp_dir().join(format!("pila-missing-bin-{}", std::process::id()));
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("exits-127");
    std::fs::write(&script, "#!/bin/sh\nexit 127\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let bus = notifications::Bus::start();
    let daemon = bus.notification_daemon();
    let mut pila = TestPila::start_with(Options {
        config: "[bindings]\n\
                 \"Mod+F9\" = \"spawn surely-not-installed-xyz -q && true\"\n\
                 \"Mod+F10\" = \"spawn exits-127\"\n"
            .into(),
        env: vec![("PATH".into(), path), bus.env()],
        ..Options::default()
    });
    pila.combo("Super+F9");
    let first = daemon.wait_for(1);
    assert!(
        first[0]
            .summary
            .contains("surely-not-installed-xyz isn't installed")
            && first[0]
                .body
                .contains("surely-not-installed-xyz -q && true"),
        "{first:#?}"
    );
    // Again, and the program that exits 127 itself: nothing more.
    pila.combo("Super+F9");
    pila.combo("Super+F10");
    pila.wait("both reaped", |s| s["children"] == 0);
    let notified_once = |_: &Value| daemon.shown().len() == 1;
    pila.stays(
        "one notification",
        std::time::Duration::from_millis(300),
        notified_once,
    );
    let _ = std::fs::remove_dir_all(&bin);
}
