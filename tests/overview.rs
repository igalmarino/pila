//! The overview (Mod+W): the workspace's windows spread out, picked with a
//! click or the arrows and Enter.

mod common;

use common::*;
use std::time::{Duration, Instant};
use wayland_protocols::xdg::dialog::v1::client::xdg_wm_dialog_v1::XdgWmDialogV1;

/// Windows `names` opened in order (the last one focused).
fn windows(pila: &mut TestPila, names: &[&str]) -> (Client, Vec<common::client::Window>) {
    let client = pila.client();
    let mut handles = Vec::new();
    for name in names {
        handles.push(client.window(name).create());
        pila.wait_focus(name);
    }
    (client, handles)
}

/// `pila msg action <words>`, which must succeed.
#[track_caller]
fn action(pila: &TestPila, words: &[&str]) {
    let mut all = vec!["action"];
    all.extend_from_slice(words);
    let out = pila.msg(&all);
    assert!(out.status.success(), "{words:?}: {:?}", out);
}

fn open(pila: &mut TestPila) -> Value {
    pila.combo("Super+w");
    pila.wait("the overview", |s| s["overview"]["open"] == true)
}

/// The place of `app_id` in the overview: (x, y, w, h).
fn slot(state: &Value, app_id: &str) -> (i64, i64, i64, i64) {
    let slot = slots(state)
        .into_iter()
        .find(|s| s["app_id"] == app_id)
        .unwrap_or_else(|| panic!("no place for {app_id}: {}", state["overview"]));
    rect(&slot["rect"])
}

fn slots(state: &Value) -> Vec<Value> {
    state["overview"]["slots"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn center((x, y, w, h): (i64, i64, i64, i64)) -> (f64, f64) {
    ((x + w / 2) as f64, (y + h / 2) as f64)
}

/// The app got no key but Super (a modifier reaches it, as ever).
fn no_key_but_super(client: &Client) -> bool {
    const KEY_LEFTMETA: u32 = 125;
    client.keys().iter().all(|(key, _)| *key == KEY_LEFTMETA)
}

fn overlap(a: (i64, i64, i64, i64), b: (i64, i64, i64, i64)) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

#[test]
fn mod_w_spreads_the_windows_out_and_escape_closes_it() {
    let mut pila = TestPila::start();
    let (client, _) = windows(&mut pila, &["a", "b", "c"]);
    let state = open(&mut pila);
    let output = rect(&state["outputs"][0]["geometry"]);
    let places: Vec<_> = ["a", "b", "c"].iter().map(|a| slot(&state, a)).collect();
    for (i, place) in places.iter().enumerate() {
        assert!(
            place.0 >= output.0
                && place.1 >= output.1
                && place.0 + place.2 <= output.0 + output.2
                && place.1 + place.3 <= output.1 + output.3,
            "{place:?} out of {output:?}"
        );
        for other in &places[i + 1..] {
            assert!(!overlap(*place, *other), "{place:?} over {other:?}");
        }
    }
    assert_eq!(state["overview"]["selected"], "c", "the focused one");
    assert_eq!(state["overview"]["shown"], 1.0, "at once, animations off");
    // No client gets the pointer while it's open.
    let (x, y) = center(slot(&state, "a"));
    pila.move_to(x, y);
    pila.wait("no pointer focus", |s| s["pointer"]["focus"].is_null());
    pila.key("Escape");
    let state = pila.wait("closed", |s| s["overview"]["open"] == false);
    assert_eq!(state["focused"], "c", "the focus as it was");
    client.roundtrip();
    assert!(
        client.keys().iter().all(|k| k.0 != 1),
        "Escape reached no app: {:?}",
        client.keys()
    );
}

#[test]
fn a_click_on_a_window_picks_it_and_reaches_no_app() {
    let mut pila = TestPila::start();
    let (client, _) = windows(&mut pila, &["a", "b", "c"]);
    let state = open(&mut pila);
    let (x, y) = center(slot(&state, "a"));
    pila.move_to(x, y);
    pila.wait("a selected under the pointer", |s| {
        s["overview"]["selected"] == "a"
    });
    client.roundtrip();
    let buttons = client.buttons().len();
    pila.click("left");
    let state = pila.wait("closed on a", |s| {
        s["overview"]["open"] == false && s["focused"] == "a"
    });
    assert_eq!(stacking(&state).last().unwrap(), "a", "raised");
    client.roundtrip();
    assert_eq!(client.buttons().len(), buttons, "{:?}", client.buttons());
}

/// Only the left button picks a window, closes one or goes to a workspace:
/// a middle or right click on them does nothing (closing has its button).
#[test]
fn only_the_left_button_picks() {
    let mut pila = TestPila::start();
    let (client, _) = windows(&mut pila, &["a", "b"]);
    let state = open(&mut pila);
    let (x, y) = center(slot(&state, "a"));
    client.roundtrip();
    let buttons = client.buttons().len();
    for button in ["middle", "right"] {
        pila.move_to(x, y);
        pila.click(button);
        let state = pila.settle();
        assert_eq!(state["overview"]["open"], true, "{button}");
        assert_eq!(state["focused"], "b", "{button}");
        let (tx, ty) = thumb_center(&state, 2);
        pila.move_to(tx, ty);
        pila.click(button);
        assert_eq!(pila.settle()["workspace"], 1, "{button}");
    }
    client.roundtrip();
    assert_eq!(client.buttons().len(), buttons, "{:?}", client.buttons());
    pila.move_to(x, y);
    pila.click("left");
    pila.wait("a picked", |s| {
        s["overview"]["open"] == false && s["focused"] == "a"
    });
}

#[test]
fn a_click_beside_the_windows_closes_it() {
    let mut pila = TestPila::start();
    let (client, _) = windows(&mut pila, &["a", "b"]);
    open(&mut pila);
    pila.move_to(2.0, 400.0);
    client.roundtrip();
    let buttons = client.buttons().len();
    pila.click("left");
    let state = pila.wait("closed", |s| s["overview"]["open"] == false);
    assert_eq!(state["focused"], "b");
    client.roundtrip();
    assert_eq!(client.buttons().len(), buttons);
}

#[test]
fn arrows_and_enter_pick_a_window() {
    let mut pila = TestPila::start();
    let (client, _) = windows(&mut pila, &["a", "b", "c"]);
    let state = open(&mut pila);
    // From c, the arrow toward a's place.
    let (cx, _) = center(slot(&state, "c"));
    let (ax, _) = center(slot(&state, "a"));
    let toward_a = if ax < cx { "Left" } else { "Right" };
    // Each step leaves c; the one that reaches a is the last.
    for _ in 0..3 {
        if pila.state()["overview"]["selected"] == "a" {
            break;
        }
        pila.key(toward_a);
    }
    pila.wait("a selected", |s| s["overview"]["selected"] == "a");
    pila.key("Return");
    pila.wait("closed on a", |s| {
        s["overview"]["open"] == false && s["focused"] == "a"
    });
    client.roundtrip();
    assert!(no_key_but_super(&client), "{:?}", client.keys());
}

/// Each arrow picks a window that way, or stays where there's none.
#[test]
fn each_arrow_picks_a_window_its_way() {
    let mut pila = TestPila::start();
    let (_client, _) = windows(&mut pila, &["a", "b", "c", "d"]);
    let state = open(&mut pila);
    let centers: Vec<(String, (f64, f64))> = slots(&state)
        .iter()
        .map(|s| {
            let app = s["app_id"].as_str().unwrap().to_string();
            (app, center(rect(&s["rect"])))
        })
        .collect();
    let at = |app: &str| centers.iter().find(|(a, _)| a == app).unwrap().1;
    // Its way: further along the axis by more than a few pixels.
    let ahead = |from: (f64, f64), to: (f64, f64), key: &str| match key {
        "Right" => to.0 > from.0 + 4.0,
        "Left" => to.0 < from.0 - 4.0,
        "Down" => to.1 > from.1 + 4.0,
        _ => to.1 < from.1 - 4.0,
    };
    let mut moved = [false; 4];
    // Twice round, so each arrow is tried from more than one window.
    for _ in 0..2 {
        for (i, key) in ["Right", "Down", "Left", "Up"].into_iter().enumerate() {
            let state = pila.state();
            let from = state["overview"]["selected"].as_str().unwrap().to_string();
            let any_that_way = centers.iter().any(|(_, c)| ahead(at(&from), *c, key));
            pila.key(key);
            let state = pila.settle();
            let to = state["overview"]["selected"].as_str().unwrap().to_string();
            if any_that_way {
                assert!(
                    ahead(at(&from), at(&to), key),
                    "{key} from {from} picked {to}: {centers:?}"
                );
                moved[i] = true;
            } else {
                assert_eq!(to, from, "{key} from {from}, with nothing that way");
            }
        }
    }
    assert!(
        moved.iter().all(|m| *m),
        "every arrow moved once: {moved:?}"
    );
}

/// The app ids of the overview's places in a row, left to right.
fn row_left_to_right(state: &Value) -> Vec<String> {
    let mut row: Vec<(i64, i64, String)> = slots(state)
        .iter()
        .map(|s| {
            let (x, y, ..) = rect(&s["rect"]);
            (x, y, s["app_id"].as_str().unwrap().to_string())
        })
        .collect();
    assert!(
        row.windows(2).all(|p| p[0].1 == p[1].1) || row.len() < 2,
        "not one row: {row:?}"
    );
    row.sort();
    row.into_iter().map(|(.., app)| app).collect()
}

/// An arrow held goes on from window to window at the keyboard's repeat
/// delay and rate, and stops when it's released.
#[test]
fn a_held_arrow_goes_on_from_window_to_window() {
    let mut pila = TestPila::with_config("[keyboard]\nrepeat-delay = 150\nrepeat-rate = 20\n");
    let (_client, _) = windows(&mut pila, &["a", "b", "c"]);
    let state = open(&mut pila);
    let row = row_left_to_right(&state);
    // From the left end, tapping.
    for _ in 0..3 {
        pila.key("Left");
    }
    pila.wait("the leftmost selected", |s| {
        s["overview"]["selected"] == row[0].as_str()
    });
    pila.key_press("Right");
    pila.wait("the rightmost selected, held", |s| {
        s["overview"]["selected"] == row[2].as_str()
    });
    pila.key_release("Right");
    // Back one with a tap: the repeat ended with the release.
    pila.key("Left");
    pila.stays("one step back", Duration::from_millis(400), |s| {
        s["overview"]["selected"] == row[1].as_str()
    });
}

/// The selected window closing leaves the selection on the window nearest
/// to its place, not on none.
#[test]
fn the_selection_goes_to_a_neighbour_when_its_window_closes() {
    let mut pila = TestPila::start();
    let (client, mut handles) = windows(&mut pila, &["a", "b", "c"]);
    let state = open(&mut pila);
    let row = row_left_to_right(&state);
    // The middle one, whose neighbours are both as near.
    while pila.state()["overview"]["selected"] != row[1].as_str() {
        pila.key("Left");
        pila.settle();
    }
    let middle = ["a", "b", "c"].iter().position(|a| *a == row[1]).unwrap();
    client.destroy(handles.remove(middle));
    // The selection follows after the turn of the loop the window went in.
    let state = pila.wait("its place gone", |s| {
        slots(s).len() == 2
            && s["overview"]["selected"] != row[1].as_str()
            && s["overview"]["selected"] != ""
    });
    let selected = state["overview"]["selected"].as_str().map(str::to_string);
    assert!(
        selected.as_deref() == Some(row[0].as_str())
            || selected.as_deref() == Some(row[2].as_str()),
        "selected {selected:?} after {} closed: {}",
        row[1],
        state["overview"]
    );
    // And Enter picks it.
    pila.key("Return");
    let state = pila.wait("closed", |s| s["overview"]["open"] == false);
    assert_eq!(state["focused"].as_str(), selected.as_deref());
}

#[test]
fn a_key_that_isnt_a_binding_reaches_no_window_and_another_binding_closes_it_and_runs() {
    let mut pila = TestPila::start();
    let (client, _) = windows(&mut pila, &["a", "b"]);
    open(&mut pila);
    pila.key("x");
    pila.settle();
    client.roundtrip();
    assert!(no_key_but_super(&client), "{:?}", client.keys());
    assert_eq!(pila.state()["overview"]["open"], true);
    // Mod+M maximizes the focused window, once the overview is closed.
    pila.combo("Super+m");
    let state = pila.wait("closed and b maximized", |s| {
        s["overview"]["open"] == false && window_in(s, "b").unwrap()["maximized"] == true
    });
    assert_eq!(state["focused"], "b");
}

#[test]
fn mod_w_again_closes_it_and_pila_msg_toggles_it() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a"]);
    open(&mut pila);
    pila.combo("Super+w");
    pila.wait("closed", |s| s["overview"]["open"] == false);
    action(&pila, &["overview", "open"]);
    pila.wait("open", |s| s["overview"]["open"] == true);
    action(&pila, &["overview"]);
    pila.wait("closed", |s| s["overview"]["open"] == false);
}

#[test]
fn each_output_shows_its_own_windows() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let (_client, _) = windows(&mut pila, &["a", "b"]);
    // b to the second output.
    pila.combo("Super+Shift+o");
    pila.wait("b on B", |s| window_in(s, "b").unwrap()["output"] == "B");
    let state = open(&mut pila);
    let output_of = |app: &str| {
        slots(&state)
            .into_iter()
            .find(|s| s["app_id"] == app)
            .unwrap()["output"]
            .clone()
    };
    assert_eq!(output_of("a"), "A");
    assert_eq!(output_of("b"), "B");
    let b = slot(&state, "b");
    assert!(b.0 >= 1280, "on B: {b:?}");
}

/// On outputs of different scales, each keeps the titles it drew: drawing
/// one doesn't throw away the other's, to draw them all again on its next
/// frame.
#[test]
fn outputs_of_different_scales_keep_their_titles_drawn() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "[[output]]\nname = \"B\"\nscale = 2\n".into(),
        ..Options::default()
    });
    let (_client, _) = windows(&mut pila, &["a", "b"]);
    pila.combo("Super+Shift+o");
    pila.wait("b on B", |s| window_in(s, "b").unwrap()["output"] == "B");
    open(&mut pila);
    pila.settle();
    let state = pila.wait("both outputs' titles kept", |s| {
        let kept = s["overview"]["caption_textures"].as_array().unwrap();
        kept.iter().any(|t| t == "a@1") && kept.iter().any(|t| t == "b@2")
    });
    assert_eq!(
        state["overview"]["caption_textures"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "{}",
        state["overview"]["caption_textures"]
    );
}

/// Closed, the overview keeps no window drawn into a texture for it, a
/// modal dialog drawn over its window's place included.
#[test]
fn closing_keeps_no_windows_texture() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let parent = client.window("parent").size(600, 400).create();
    pila.wait_focus("parent");
    let manager: XdgWmDialogV1 = client.bind("xdg_wm_dialog_v1", 1);
    let toplevel = client.toplevel(parent);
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
    open(&mut pila);
    pila.wait("both drawn into textures", |s| {
        ["parent", "dialog"]
            .iter()
            .all(|w| window_in(s, w).unwrap()["animation_textures"] != 0)
    });
    action(&pila, &["overview"]);
    pila.wait("closed", |s| s["overview"]["open"] == false);
    let state = pila.settle();
    for name in ["parent", "dialog"] {
        assert_eq!(
            window_in(&state, name).unwrap()["animation_textures"],
            0,
            "{name}"
        );
    }
}

/// A modal dialog goes with its window: no place of its own, drawn over
/// its window's, which is selected when the dialog has the focus. A dialog
/// that isn't modal (a palette) keeps its own place.
#[test]
fn a_modal_dialog_has_no_place_of_its_own() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("other").create();
    pila.wait_focus("other");
    let parent = client
        .window("parent")
        .size(600, 400)
        .color([255, 30, 30, 200])
        .create();
    pila.wait_focus("parent");
    let toplevel = client.toplevel(parent);
    client
        .window("palette")
        .size(150, 100)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    pila.wait_focus("palette");
    let manager: XdgWmDialogV1 = client.bind("xdg_wm_dialog_v1", 1);
    let toplevel = client.toplevel(parent);
    let dialog = client
        .window("dialog")
        .size(200, 120)
        .color([255, 30, 200, 30])
        .before_commit(|t| {
            t.set_parent(Some(&toplevel));
            manager
                .get_xdg_dialog(t, &client.qh, "dialog".to_string())
                .set_modal();
        })
        .create();
    pila.wait_focus("dialog");
    let _ = dialog;
    let state = open(&mut pila);
    let mut places: Vec<String> = slots(&state)
        .iter()
        .map(|s| s["app_id"].as_str().unwrap().to_owned())
        .collect();
    places.sort();
    assert_eq!(places, ["other", "palette", "parent"]);
    assert_eq!(state["overview"]["selected"], "parent");
    // Drawn over its window's place, inside it.
    let (x, y) = center(slot(&state, "parent"));
    pila.wait_pixel_is(x, y, "the dialog over its window", |px| {
        px[1] > 150 && px[0] < 80
    });
    // Picking the window gives the dialog the focus.
    pila.click_at(x, y);
    pila.wait("closed", |s| s["overview"]["open"] == false);
    assert_eq!(pila.settle()["focused"], "dialog");
}

/// A modal dialog on another output than its window's is drawn with its
/// window's place: a change of the dialog redraws that output.
#[test]
fn a_modal_dialog_on_another_output_is_live_over_its_windows_place() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    pila.move_to(300.0, 300.0);
    let client = pila.client();
    let parent = client.window("parent").size(600, 400).create();
    pila.wait_focus("parent");
    let manager: XdgWmDialogV1 = client.bind("xdg_wm_dialog_v1", 1);
    let toplevel = client.toplevel(parent);
    let dialog = client
        .window("dialog")
        .size(200, 120)
        .color([255, 30, 200, 30])
        .before_commit(|t| {
            t.set_parent(Some(&toplevel));
            manager
                .get_xdg_dialog(t, &client.qh, "dialog".to_string())
                .set_modal();
        })
        .create();
    let state = pila.wait_focus("dialog");
    let (x, y) = center(geometry_in(&state, "dialog"));
    pila.move_to(x, y);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to(1900.0, 400.0);
    pila.release("left");
    pila.key_release("Super");
    pila.wait("the dialog on B", |s| {
        window_in(s, "dialog").unwrap()["output"] == "B"
            && window_in(s, "parent").unwrap()["output"] == "A"
    });
    let state = open(&mut pila);
    // To the right of its window, so drawn at its place's right edge.
    let (left, top, w, h) = slot(&state, "parent");
    let (x, y) = ((left + w - 50) as f64, (top + h / 2) as f64);
    pila.wait_pixel_is(x, y, "the dialog over its window", |px| {
        px[1] > 150 && px[0] < 80
    });
    // Nothing else redraws A.
    pila.settle();
    client.with_window(dialog, |w| w.color = [255, 30, 30, 200]);
    client.draw(dialog, None);
    client.flush();
    pila.wait_pixel_is(x, y, "the dialog's new color", |px| {
        px[2] > 150 && px[1] < 80
    });
}

#[test]
fn a_minimized_window_has_a_place_and_picking_it_brings_it_back() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a", "b"]);
    pila.combo("Super+n");
    pila.wait("b minimized", |s| {
        window_in(s, "b").unwrap()["minimized"] == true
    });
    let state = open(&mut pila);
    let (x, y) = center(slot(&state, "b"));
    pila.click_at(x, y);
    let state = pila.wait("b back and focused", |s| {
        s["overview"]["open"] == false && s["focused"] == "b"
    });
    assert_eq!(window_in(&state, "b").unwrap()["minimized"], false);
}

#[test]
fn a_window_opening_or_closing_meanwhile_takes_or_leaves_its_place() {
    let mut pila = TestPila::start();
    let (client, handles) = windows(&mut pila, &["a", "b"]);
    open(&mut pila);
    client.window("c").create();
    let state = pila.wait("c's place", |s| slots(s).iter().any(|s| s["app_id"] == "c"));
    assert_eq!(state["overview"]["open"], true);
    client.destroy(handles[0]);
    let state = pila.wait("a's place gone", |s| {
        !slots(s).iter().any(|s| s["app_id"] == "a")
    });
    let places: Vec<_> = slots(&state).iter().map(|s| rect(&s["rect"])).collect();
    assert_eq!(places.len(), 2);
    assert!(!overlap(places[0], places[1]));
}

/// A window closing in the overview goes from its place: it doesn't fade
/// out full size where it is on the desktop, over the others.
#[test]
fn a_window_closing_in_it_doesnt_fade_out_at_its_desktop_place() {
    let mut pila = TestPila::with_config(
        "workspaces = 1\n[animations]\nslowness = 4.0\nwindow-close = 1000\n",
    );
    let client = pila.client();
    client
        .window("b")
        .size(300, 200)
        .color([255, 30, 30, 200])
        .create();
    pila.wait_focus("b");
    let a = client
        .window("a")
        .size(900, 600)
        .color([255, 230, 20, 20])
        .create();
    pila.wait_focus("a");
    open(&mut pila);
    let state = pila.wait("all the way", |s| s["overview"]["shown"] == 1.0);
    let (x, y, w, h) = geometry_in(&state, "a");
    client.destroy(a);
    pila.wait("closing", |s| s["animations"]["ghosts"] == 1);
    // A pixel is the last frame's: one drawn since `a` left its place, looked
    // for right of where it is on the desktop.
    let (px, py, pw, ph) = slot(&state, "a");
    let beside = (px + pw - 40, py + ph / 2);
    assert!(beside.0 > x + w, "{beside:?} is on the desktop's a");
    pila.wait_pixel_is(beside.0 as f64, beside.1 as f64, "without a", |p| {
        p[0] < 120
    });
    for (across, down) in [(1, 1), (9, 1), (1, 9), (9, 9), (5, 9)] {
        let (px, py) = (x + w * across / 10, y + h * down / 10);
        let p = pila.pixel(px as f64, py as f64);
        assert!(p[0] < 120, "it shows at {px},{py}: {p:?}");
    }
    let state = pila.state();
    assert_eq!(state["animations"]["ghosts"], 1, "over too soon");
}

#[test]
fn the_windows_are_live_in_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").color([255, 200, 30, 30]).create();
    pila.wait_focus("a");
    let state = open(&mut pila);
    let (x, y) = center(slot(&state, "a"));
    pila.wait_pixel_is(x, y, "a's picture", |px| px[0] > 150 && px[2] < 80);
    client.with_window(a, |w| w.color = [255, 30, 30, 200]);
    client.draw(a, None);
    pila.wait_pixel_is(x, y, "a's new picture", |px| px[2] > 150 && px[0] < 80);
}

#[test]
fn going_to_another_workspace_shows_its_windows_in_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+2");
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    client.window("b").create();
    pila.wait_focus("b");
    open(&mut pila);
    pila.combo("Super+1");
    let state = pila.wait("a's place on workspace 1", |s| {
        s["workspace"] == 1 && slots(s).iter().any(|s| s["app_id"] == "a")
    });
    assert_eq!(state["overview"]["open"], true);
    assert!(!slots(&state).iter().any(|s| s["app_id"] == "b"));
}

#[test]
fn locking_closes_it_and_it_doesnt_open_while_locked() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a"]);
    open(&mut pila);
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [255, 0, 0, 0]);
    pila.wait("locked, overview closed", |s| {
        s["locked"] == true && s["overview"]["open"] == false
    });
    // `pila msg` refuses it while locked.
    let out = pila.msg(&["action", "overview", "open"]);
    assert!(!out.status.success());
    pila.combo("Super+w");
    pila.stays("closed while locked", Duration::from_millis(300), |s| {
        s["overview"]["open"] == false
    });
}

#[test]
fn with_animations_the_windows_glide_to_their_places_and_back() {
    let mut pila = TestPila::with_config("[animations]\noverview = 1000\n");
    let (client, _) = windows(&mut pila, &["a", "b"]);
    pila.combo("Super+w");
    let state = pila.wait("on its way", |s| {
        s["overview"]["open"] == true && s["overview"]["shown"].as_f64().unwrap() < 1.0
    });
    assert!(
        state["animations"]["running"] == true,
        "{}",
        state["animations"]
    );
    pila.wait("open", |s| s["overview"]["shown"] == 1.0);
    pila.key("Escape");
    // Closed to input at once, gliding back meanwhile.
    let state = pila.wait("on its way back", |s| {
        s["overview"]["open"] == false && s["overview"]["shown"].as_f64().unwrap() > 0.0
    });
    assert_eq!(state["focused"], "b");
    let (x, y, w, h) = geometry_in(&state, "b");
    pila.wait("closed", |s| s["overview"]["shown"] == 0.0);
    // The windows are back where they were, and get clicks again.
    pila.click_at((x + w / 2) as f64, (y + h / 2) as f64);
    pila.settle();
    client.roundtrip();
    assert!(!client.buttons().is_empty());
}

#[test]
fn opening_it_again_on_its_way_back_turns_it_around() {
    let mut pila = TestPila::with_config("[animations]\noverview = 1000\n");
    let _client = windows(&mut pila, &["a"]);
    open(&mut pila);
    pila.wait("open", |s| s["overview"]["shown"] == 1.0);
    pila.key("Escape");
    pila.wait("on its way back", |s| {
        s["overview"]["open"] == false && s["overview"]["shown"].as_f64().unwrap() < 1.0
    });
    pila.combo("Super+w");
    let state = pila.wait("open again", |s| s["overview"]["open"] == true);
    assert!(
        state["overview"]["shown"].as_f64().unwrap() > 0.0,
        "from where it was"
    );
    pila.wait("all the way", |s| s["overview"]["shown"] == 1.0);
}

fn strip(state: &Value) -> Vec<Value> {
    state["overview"]["strip"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn the_strip_has_a_thumbnail_per_workspace_above_the_windows_the_active_one_marked() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a", "b"]);
    let state = open(&mut pila);
    let thumbs = strip(&state);
    assert_eq!(thumbs.len() as u64, state["workspaces"].as_u64().unwrap());
    let active: Vec<_> = thumbs.iter().filter(|t| t["active"] == true).collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["workspace"], 1);
    let lowest = thumbs.iter().map(|t| {
        let (_, y, _, h) = rect(&t["rect"]);
        y + h
    });
    let lowest = lowest.max().unwrap();
    for app in ["a", "b"] {
        assert!(slot(&state, app).1 > lowest, "{app} under the strip");
    }
    // The active one's border is in the accent color.
    let (x, y, _, h) = rect(&active[0]["rect"]);
    pila.wait_pixel_is(
        (x - 2) as f64,
        (y + h / 2) as f64,
        "the accent border",
        |px| near(px, ACCENT, 3),
    );
}

#[test]
fn one_workspace_has_no_strip() {
    let mut pila = TestPila::with_config("workspaces = 1\n");
    let _client = windows(&mut pila, &["a"]);
    let state = open(&mut pila);
    assert!(strip(&state).is_empty(), "{}", state["overview"]);
}

/// The thumbnails' textures kept (`output:workspace`), open or not.
fn textures(state: &Value) -> Vec<String> {
    state["overview"]["textures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap().to_owned())
        .collect()
}

/// The thumbnails' textures are kept from one opening to the next, but not
/// those of an output unplugged or of workspaces a reload took away.
#[test]
fn thumbnails_of_an_output_or_workspaces_gone_are_dropped() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "workspaces = 4\n".into(),
        ..Options::default()
    });
    let _ = windows(&mut pila, &["a"]);
    open(&mut pila);
    let all: Vec<String> = ["A", "B"]
        .iter()
        .flat_map(|o| (1..=4).map(move |w| format!("{o}:{w}")))
        .collect();
    pila.wait("every thumbnail drawn", |s| textures(s) == all);
    pila.key("Escape");
    pila.wait("closed", |s| s["overview"]["open"] == false);
    assert_eq!(textures(&pila.settle()), all, "kept while closed");

    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("B's dropped", |s| {
        textures(s) == ["A:1", "A:2", "A:3", "A:4"]
    });
    pila.write_config("workspaces = 2\n");
    pila.wait("3 and 4 dropped", |s| textures(s) == ["A:1", "A:2"]);
}

#[test]
fn a_click_on_a_thumbnail_goes_to_that_workspace_and_stays_open() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+2");
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    client.window("b").create();
    pila.wait_focus("b");
    pila.combo("Super+1");
    pila.wait_focus("a");
    let state = open(&mut pila);
    let second = strip(&state)
        .into_iter()
        .find(|t| t["workspace"] == 2)
        .unwrap();
    let (x, y) = center(rect(&second["rect"]));
    client.roundtrip();
    let buttons = client.buttons().len();
    pila.click_at(x, y);
    let state = pila.wait("on workspace 2, still open", |s| {
        s["workspace"] == 2 && slots(s).iter().any(|s| s["app_id"] == "b")
    });
    assert_eq!(state["overview"]["open"], true);
    assert!(!slots(&state).iter().any(|s| s["app_id"] == "a"));
    let active: Vec<_> = strip(&state)
        .into_iter()
        .filter(|t| t["active"] == true)
        .collect();
    assert_eq!(active[0]["workspace"], 2);
    client.roundtrip();
    assert_eq!(client.buttons().len(), buttons);
}

#[test]
fn a_thumbnail_shows_its_workspaces_windows_live() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+2");
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    let b = client.window("b").color([255, 200, 30, 30]).create();
    let state = pila.wait_focus("b");
    let (bx, by, bw, bh) = geometry_in(&state, "b");
    pila.combo("Super+1");
    pila.wait_focus("a");
    let state = open(&mut pila);
    let output = rect(&state["outputs"][0]["geometry"]);
    let second = strip(&state)
        .into_iter()
        .find(|t| t["workspace"] == 2)
        .unwrap();
    let (tx, ty, tw, _) = rect(&second["rect"]);
    let fit = tw as f64 / output.2 as f64;
    let (x, y) = (
        tx as f64 + (bx - output.0 + bw / 2) as f64 * fit,
        ty as f64 + (by - output.1 + bh / 2) as f64 * fit,
    );
    pila.wait_pixel_is(x, y, "b in workspace 2's thumbnail", |px| {
        px[0] > 150 && px[2] < 80
    });
    // A new picture on another workspace shows there too.
    client.with_window(b, |w| w.color = [255, 30, 30, 200]);
    client.draw(b, None);
    pila.wait_pixel_is(x, y, "b's new picture", |px| px[2] > 150 && px[0] < 80);
}

/// Drag what's at `from` to `to` with the left button, in steps.
fn drag(pila: &mut TestPila, from: (f64, f64), to: (f64, f64)) {
    pila.move_to(from.0, from.1);
    pila.press("left");
    for step in 1..=5 {
        let t = step as f64 / 5.0;
        pila.move_to(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
    }
}

fn thumb_center(state: &Value, workspace: u64) -> (f64, f64) {
    let thumb = strip(state)
        .into_iter()
        .find(|t| t["workspace"] == workspace)
        .unwrap();
    center(rect(&thumb["rect"]))
}

#[test]
fn dragging_a_window_onto_a_thumbnail_moves_it_to_that_workspace() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").color([255, 200, 30, 30]).create();
    pila.wait_focus("a");
    client.window("b").create();
    pila.wait_focus("b");
    let state = open(&mut pila);
    let (to_x, to_y) = thumb_center(&state, 3);
    client.roundtrip();
    let buttons = client.buttons().len();
    drag(&mut pila, center(slot(&state, "a")), (to_x, to_y));
    let state = pila.wait("a dragged", |s| s["overview"]["dragging"] == "a");
    // Shrunk to aim at a thumbnail (at most 240 across), under the pointer.
    let (dx, dy, dw, dh) = rect(&state["overview"]["dragged"]);
    assert!(dw <= 240 && dh <= 240, "{dw}x{dh}");
    assert!(
        (dx as f64) <= to_x
            && to_x <= (dx + dw) as f64
            && (dy as f64) <= to_y
            && to_y <= (dy + dh) as f64,
        "{:?} not under the pointer",
        (dx, dy, dw, dh)
    );
    // Drawn under the pointer, over the strip.
    pila.wait_pixel_is(to_x, to_y, "a under the pointer", |px| {
        px[0] > 150 && px[2] < 80
    });
    assert_eq!(state["workspace"], 1);
    pila.release("left");
    let state = pila.wait("a on workspace 3", |s| {
        window_in(s, "a").unwrap()["workspace"] == 3
    });
    assert_eq!(state["overview"]["open"], true, "still open");
    assert_eq!(state["workspace"], 1);
    assert!(!slots(&state).iter().any(|s| s["app_id"] == "a"));
    assert_eq!(state["focused"], "b");
    client.roundtrip();
    assert_eq!(client.buttons().len(), buttons, "{:?}", client.buttons());
}

/// The thumbnail of `workspace` on `output`.
fn thumb_center_on(state: &Value, output: &str, workspace: u64) -> (f64, f64) {
    let thumb = strip(state)
        .into_iter()
        .find(|t| t["output"] == output && t["workspace"] == workspace)
        .unwrap_or_else(|| panic!("no thumbnail {output}:{workspace}: {}", state["overview"]));
    center(rect(&thumb["rect"]))
}

/// Each output has its strip: a window dropped on another output's
/// thumbnail goes to that output, the active workspace's too (it stays on
/// it), and another's (it's there when that workspace is shown).
#[test]
fn a_window_dropped_on_another_outputs_thumbnail_goes_to_that_output() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    pila.move_to(640.0, 400.0);
    let _client = windows(&mut pila, &["a", "b"]);
    let state = open(&mut pila);
    drag(
        &mut pila,
        center(slot(&state, "a")),
        thumb_center_on(&state, "B", 1),
    );
    pila.wait("a dragged", |s| s["overview"]["dragging"] == "a");
    pila.release("left");
    let state = pila.wait("a on B", |s| {
        let a = window_in(s, "a").unwrap();
        a["output"] == "B" && a["workspace"] == 1
    });
    assert_eq!(state["overview"]["open"], true, "still open");
    let a = window_in(&state, "a").unwrap();
    let (x, _, w, _) = rect(&a["geometry"]);
    assert!(x >= 1280 && x + w <= 2560, "inside B: {a}");

    drag(
        &mut pila,
        center(slot(&state, "b")),
        thumb_center_on(&state, "B", 2),
    );
    pila.wait("b dragged", |s| s["overview"]["dragging"] == "b");
    pila.release("left");
    pila.wait("b on workspace 2", |s| {
        window_in(s, "b").unwrap()["workspace"] == 2
    });
    pila.key("Escape");
    pila.combo("Super+2");
    pila.wait("b shown on B", |s| {
        s["workspace"] == 2 && window_in(s, "b").unwrap()["output"] == "B"
    });
}

/// A window dragged takes its own title away and leaves another output's as
/// they are: nothing changes there, so nothing is drawn again (the redraw
/// check, which the tests run with, ended Pila on the title's background).
#[test]
fn dragging_a_window_leaves_the_titles_on_another_output_alone() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    pila.move_to(1920.0, 400.0);
    let (client, _) = windows(&mut pila, &["on-b"]);
    pila.move_to(640.0, 400.0);
    client.window("on-a").create();
    pila.wait_focus("on-a");
    let state = open(&mut pila);
    assert_eq!(window_in(&state, "on-b").unwrap()["output"], "B");
    let (x, y) = center(slot(&state, "on-a"));
    pila.move_to(x, y);
    pila.press("left");
    // The press draws every output: the drag starts after it.
    pila.settle();
    pila.move_to(x + 100.0, y);
    pila.wait("on-a dragged", |s| s["overview"]["dragging"] == "on-a");
    // Past the check's grace, the pointer drawing A alone.
    for step in 0..10 {
        pila.move_to(x + 100.0 + step as f64, y);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    pila.release("left");
    pila.wait("dropped", |s| s["overview"]["dragging"].is_null());
}

#[test]
fn a_window_dropped_anywhere_else_goes_back_to_its_place() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a", "b"]);
    let state = open(&mut pila);
    let place = slot(&state, "a");
    let (x, y) = center(place);
    drag(&mut pila, (x, y), (x + 60.0, y + 40.0));
    pila.wait("a dragged", |s| s["overview"]["dragging"] == "a");
    pila.release("left");
    let state = pila.wait("dropped", |s| s["overview"]["dragging"].is_null());
    assert_eq!(state["overview"]["open"], true, "not picked: still open");
    assert_eq!(slot(&state, "a"), place);
    assert_eq!(window_in(&state, "a").unwrap()["workspace"], 1);
    assert_eq!(state["focused"], "b");
}

#[test]
fn a_minimized_window_dragged_to_a_workspace_stays_minimized_there() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a", "b"]);
    pila.combo("Super+n");
    pila.wait("b minimized", |s| {
        window_in(s, "b").unwrap()["minimized"] == true
    });
    let state = open(&mut pila);
    let to = thumb_center(&state, 2);
    drag(&mut pila, center(slot(&state, "b")), to);
    pila.wait("b dragged", |s| s["overview"]["dragging"] == "b");
    pila.release("left");
    let state = pila.wait("b on workspace 2", |s| {
        window_in(s, "b").unwrap()["workspace"] == 2
    });
    assert_eq!(window_in(&state, "b").unwrap()["minimized"], true);
    // Picked there later, it comes back on workspace 2.
    pila.key("Escape");
    pila.combo("Super+2");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    assert_eq!(window_in(&state, "b").unwrap()["minimized"], true);
}

/// A window minimized by `show-desktop` and then moved to another workspace
/// in the overview stays minimized on that other workspace when `show-desktop`
/// is toggled back on the first workspace.
#[test]
fn show_desktop_doesnt_restore_a_window_moved_to_another_workspace() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a", "b"]);
    pila.combo("Super+h");
    pila.wait("desktop shown", |s| stacking(s).is_empty());
    let state = open(&mut pila);
    let to = thumb_center(&state, 2);
    drag(&mut pila, center(slot(&state, "b")), to);
    pila.wait("b dragged", |s| s["overview"]["dragging"] == "b");
    pila.release("left");
    pila.wait("b on workspace 2", |s| {
        window_in(s, "b").unwrap()["workspace"] == 2
    });
    pila.key("Escape");
    pila.wait("overview closed", |s| s["overview"]["open"] == false);
    pila.combo("Super+h");
    let state = pila.wait("a restored on 1", |s| stacking(s) == ["a"]);
    assert_eq!(window_in(&state, "b").unwrap()["workspace"], 2);
    assert_eq!(window_in(&state, "b").unwrap()["minimized"], true);
}

#[test]
fn the_hot_corner_opens_it_and_again_closes_it_once_each_time() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(100.0, 100.0);
    pila.move_to(0.0, 0.0);
    pila.wait("opened", |s| s["overview"]["open"] == true);
    // Still in the corner: nothing more.
    pila.move_to(0.5, 0.5);
    pila.stays("still open", Duration::from_millis(200), |s| {
        s["overview"]["open"] == true
    });
    pila.move_to(60.0, 60.0);
    pila.move_to(0.0, 0.0);
    pila.wait("closed", |s| s["overview"]["open"] == false);
}

#[test]
fn the_hot_corner_can_be_turned_off() {
    let mut pila = TestPila::with_config("[overview]\nhot-corner = false\n");
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(100.0, 100.0);
    pila.move_to(0.0, 0.0);
    pila.stays("closed", Duration::from_millis(300), |s| {
        s["overview"]["open"] == false
    });
}

/// Whether the top-left corner of the screen shows the accent (the default
/// `snap-preview`, #6b9be6, made opaque): the hot corner's ripple.
fn ripple_shown(pila: &mut TestPila) -> bool {
    let r =
        pila.request(serde_json::json!({ "cmd": "pixels", "x": 0, "y": 0, "w": 110, "h": 110 }));
    let rgba: Vec<i64> = r["rgba"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    rgba.chunks(4).any(|p| p[2] > p[0] + 60 && p[2] > p[1] + 20)
}

/// Waits until `ripple_shown` is `shown`.
fn wait_ripple(pila: &mut TestPila, shown: bool) {
    let end = Instant::now() + TIMEOUT;
    while ripple_shown(pila) != shown {
        assert!(
            Instant::now() < end,
            "the ripple never became shown = {shown}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Checks the corner doesn't show the ripple for `duration`.
fn no_ripple_for(pila: &mut TestPila, duration: Duration) {
    let end = Instant::now() + duration;
    while Instant::now() < end {
        assert!(!ripple_shown(pila), "a ripple in the corner");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_hot_corner_leaves_a_ripple_that_fades_when_it_opens_or_closes_it() {
    // Slowed down to be seen: a 4 s ripple.
    let mut pila = TestPila::with_config("[animations]\nslowness = 4.0\nhot-corner = 1000\n");
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(100.0, 100.0);
    // Opened and closed by the shortcut: no ripple either way.
    pila.combo("Super+w");
    pila.wait("opened", |s| s["overview"]["open"] == true);
    no_ripple_for(&mut pila, Duration::from_millis(300));
    pila.combo("Super+w");
    pila.wait("closed", |s| s["overview"]["open"] == false);
    no_ripple_for(&mut pila, Duration::from_millis(300));
    pila.wait("glided back", |s| s["overview"]["shown"] == 0.0);
    for open in [true, false] {
        pila.move_to(0.0, 0.0);
        pila.wait("toggled", |s| s["overview"]["open"] == open);
        wait_ripple(&mut pila, true);
        // It fades, and ends with a frame without it: the redraw check,
        // back on once nothing animates, holds it to asking for that frame.
        wait_ripple(&mut pila, false);
        pila.wait("the ripple over", |s| s["animations"]["running"] == false);
        pila.settle();
        assert!(!ripple_shown(&mut pila));
        // Still, before the next input redraws the corner anyway: time for
        // the redraw check to see a frame missing.
        pila.stays("still", Duration::from_millis(200), |s| {
            s["animations"]["running"] == false
        });
        pila.move_to(100.0, 100.0);
    }
}

#[test]
fn the_hot_corner_ripple_can_be_turned_off_and_isnt_shown_when_refused() {
    let mut pila = TestPila::with_config("[animations]\nslowness = 4.0\nhot-corner = false\n");
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(100.0, 100.0);
    pila.move_to(0.0, 0.0);
    pila.wait("opened", |s| s["overview"]["open"] == true);
    no_ripple_for(&mut pila, Duration::from_millis(300));

    // On, but refused (a button held): no ripple either.
    let mut pila = TestPila::with_config("[animations]\nslowness = 4.0\nhot-corner = 1000\n");
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(100.0, 100.0);
    pila.press("left");
    pila.move_to(0.0, 0.0);
    pila.stays("closed", Duration::from_millis(200), |s| {
        s["overview"]["open"] == false
    });
    no_ripple_for(&mut pila, Duration::from_millis(300));
    pila.release("left");

    // Fired behind a modal panel, which refuses the overview: no ripple
    // for a toggle that didn't happen.
    pila.move_to(100.0, 100.0);
    pila.combo("Super+Shift+e");
    pila.wait("the quit dialog", |s| {
        s["quit_dialog"]["shown"]["text"] == true
    });
    pila.move_to(0.0, 0.0);
    pila.stays("closed", Duration::from_millis(200), |s| {
        s["overview"]["open"] == false
    });
    no_ripple_for(&mut pila, Duration::from_millis(300));
    pila.key("Escape");
    pila.wait("no quit dialog", |s| s["quit_dialog"]["shown"].is_null());
}

#[test]
fn a_ripple_on_an_output_unplugged_meanwhile_ends() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "[overview]\nhot-corner-position = \"top-right\"\n\
                 [animations]\nslowness = 4.0\nhot-corner = 1000\n"
            .into(),
        ..Options::default()
    });
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(2000.0, 100.0);
    pila.move_to(2303.0, 0.0);
    pila.wait("opened from B's corner", |s| s["overview"]["open"] == true);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    // Its 4 s are up well within the wait: nothing is left running.
    pila.wait("no animation left", |s| s["animations"]["running"] == false);
}

#[test]
fn the_hot_corner_does_nothing_over_a_fullscreen_window_or_with_a_button_held() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a"]);
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "a").unwrap()["fullscreen"] == true
    });
    pila.move_to(300.0, 300.0);
    pila.move_to(0.0, 0.0);
    pila.stays(
        "closed: a fullscreen window",
        Duration::from_millis(300),
        |s| s["overview"]["open"] == false,
    );
    pila.combo("Super+f");
    let state = pila.wait("back", |s| {
        window_in(s, "a").unwrap()["fullscreen"] == false
    });
    let (x, y) = center(geometry_in(&state, "a"));
    pila.move_to(x, y);
    pila.press("left");
    pila.move_to(0.0, 0.0);
    pila.release("left");
    pila.stays(
        "closed: a button was held",
        Duration::from_millis(300),
        |s| s["overview"]["open"] == false,
    );
}

/// Nor does it close the overview on a window dragged in it that goes by
/// the corner: the drag goes on.
#[test]
fn the_hot_corner_leaves_a_window_dragged_in_the_overview() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a", "b"]);
    let state = open(&mut pila);
    drag(&mut pila, center(slot(&state, "a")), (0.0, 0.0));
    pila.stays("still dragged", Duration::from_millis(300), |s| {
        s["overview"]["open"] == true && s["overview"]["dragging"] == "a"
    });
    pila.release("left");
    pila.wait("dropped", |s| s["overview"]["dragging"].is_null());
}

/// A window kept on top over a fullscreen one (a picture in picture)
/// doesn't make the corner hot again, as it doesn't bring the panels back:
/// the fullscreen window is still what the output shows.
#[test]
fn the_hot_corner_does_nothing_over_a_fullscreen_window_under_one_on_top() {
    let mut pila = TestPila::start();
    let (client, _) = windows(&mut pila, &["a"]);
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "a").unwrap()["fullscreen"] == true
    });
    client.window("pip").size(300, 200).create();
    pila.wait_focus("pip");
    pila.combo("Super+t");
    pila.wait("pip on top", |s| {
        window_in(s, "pip").unwrap()["always_on_top"] == true
    });
    pila.move_to(300.0, 300.0);
    pila.move_to(0.0, 0.0);
    pila.stays(
        "closed: a fullscreen window under one on top",
        Duration::from_millis(300),
        |s| s["overview"]["open"] == false,
    );
}

#[test]
fn only_a_corner_of_the_whole_layout_is_hot() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let _client = windows(&mut pila, &["a"]);
    // B's top-left touches A: the pointer goes through it.
    pila.move_to(1300.0, 100.0);
    pila.move_to(1280.0, 0.0);
    pila.stays("closed", Duration::from_millis(300), |s| {
        s["overview"]["open"] == false
    });
    pila.move_to(0.0, 0.0);
    pila.wait("A's corner opens it", |s| s["overview"]["open"] == true);
}

#[test]
fn the_hot_corner_can_be_another_corner() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "[overview]\nhot-corner-position = \"top-right\"\n".into(),
        ..Options::default()
    });
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(100.0, 100.0);
    pila.move_to(0.0, 0.0);
    pila.stays("closed: top-left", Duration::from_millis(300), |s| {
        s["overview"]["open"] == false
    });
    // A's top-right touches B: the pointer goes through it.
    pila.move_to(1200.0, 100.0);
    pila.move_to(1279.0, 0.0);
    pila.stays("closed: A's top-right", Duration::from_millis(300), |s| {
        s["overview"]["open"] == false
    });
    pila.move_to(2000.0, 100.0);
    pila.move_to(2303.0, 0.0);
    pila.wait("B's top-right opens it", |s| s["overview"]["open"] == true);
}

#[test]
fn with_pressure_the_pointer_must_be_pushed_past_the_corner() {
    let mut pila = TestPila::with_config("[overview]\nhot-corner-pressure = 100\n");
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(100.0, 100.0);
    pila.move_to(0.0, 0.0);
    pila.stays("closed: reached", Duration::from_millis(200), |s| {
        s["overview"]["open"] == false
    });
    pila.move_by(-30.0, -30.0);
    pila.stays("closed: pushed 60", Duration::from_millis(200), |s| {
        s["overview"]["open"] == false
    });
    pila.move_by(-30.0, -10.0);
    pila.wait("pushed 100", |s| s["overview"]["open"] == true);
    pila.key("Escape");
    pila.wait("closed", |s| s["overview"]["open"] == false);
    // Leaving starts over.
    pila.move_to(60.0, 60.0);
    pila.move_to(0.0, 0.0);
    pila.move_by(-40.0, -40.0);
    pila.move_to(60.0, 60.0);
    pila.move_to(0.0, 0.0);
    pila.move_by(-40.0, -40.0);
    pila.stays(
        "closed: pushed 80 each time",
        Duration::from_millis(200),
        |s| s["overview"]["open"] == false,
    );
}

#[test]
fn with_a_delay_the_pointer_must_stay_in_the_corner() {
    let mut pila = TestPila::with_config("[overview]\nhot-corner-delay = 400\n");
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(100.0, 100.0);
    // Through the corner and out again before the delay: nothing.
    pila.move_to(0.0, 0.0);
    pila.move_to(60.0, 60.0);
    pila.stays("closed: left", Duration::from_millis(700), |s| {
        s["overview"]["open"] == false
    });
    pila.move_to(0.0, 0.0);
    pila.stays("closed: not yet", Duration::from_millis(150), |s| {
        s["overview"]["open"] == false
    });
    pila.wait("opened after the delay", |s| s["overview"]["open"] == true);
    // Once per visit.
    pila.stays("still open", Duration::from_millis(600), |s| {
        s["overview"]["open"] == true
    });
}

/// The delay counts from reaching the corner, not from the push: pushed
/// past the pressure once it's over, the overview opens at once.
#[test]
fn with_pressure_and_a_delay_the_delay_counts_from_reaching_the_corner() {
    let mut pila =
        TestPila::with_config("[overview]\nhot-corner-pressure = 100\nhot-corner-delay = 1000\n");
    let _client = windows(&mut pila, &["a"]);
    pila.move_to(100.0, 100.0);
    pila.move_to(0.0, 0.0);
    // The delay goes by with no push: nothing.
    pila.stays("closed: not pushed", Duration::from_millis(1200), |s| {
        s["overview"]["open"] == false
    });
    let pushed = Instant::now();
    pila.move_by(-60.0, -60.0);
    pila.wait("pushed 120", |s| s["overview"]["open"] == true);
    assert!(
        pushed.elapsed() < Duration::from_millis(1000),
        "the delay started over at the push ({:?})",
        pushed.elapsed()
    );
    pila.key("Escape");
    pila.wait("closed", |s| s["overview"]["open"] == false);
    // Pushed at once, it still waits for the delay.
    pila.move_to(60.0, 60.0);
    pila.move_to(0.0, 0.0);
    pila.move_by(-60.0, -60.0);
    pila.stays("closed: delay running", Duration::from_millis(400), |s| {
        s["overview"]["open"] == false
    });
    pila.wait("opened after the delay", |s| s["overview"]["open"] == true);
}

fn swipe(pila: &mut TestPila, fingers: u32, steps: &[(f64, f64)]) {
    pila.gesture(json!({ "kind": "swipe", "phase": "begin", "fingers": fingers }));
    for (dx, dy) in steps {
        pila.gesture(json!({ "kind": "swipe", "phase": "update", "dx": dx, "dy": dy }));
    }
    pila.gesture(json!({ "kind": "swipe", "phase": "end" }));
}

#[test]
fn a_four_finger_swipe_up_opens_it_and_down_closes_it() {
    let mut pila = TestPila::start();
    let _client = windows(&mut pila, &["a"]);
    swipe(&mut pila, 4, &[(0.0, -40.0), (0.0, -40.0)]);
    pila.wait("opened", |s| s["overview"]["open"] == true);
    // Up again: it stays open.
    swipe(&mut pila, 4, &[(0.0, -40.0), (0.0, -40.0)]);
    pila.stays("still open", Duration::from_millis(200), |s| {
        s["overview"]["open"] == true
    });
    swipe(&mut pila, 4, &[(0.0, 40.0), (0.0, 40.0)]);
    pila.wait("closed", |s| s["overview"]["open"] == false);
}

/// A window held in it (pressed, or dragged) that closes meanwhile is let
/// go: nothing is dragged, and the release picks nothing and moves nothing.
#[test]
fn a_window_closing_while_held_in_it_is_let_go() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    client.window("b").create();
    pila.wait_focus("b");
    let state = open(&mut pila);
    let (to_x, to_y) = thumb_center(&state, 3);
    drag(&mut pila, center(slot(&state, "a")), (to_x, to_y));
    pila.wait("a dragged", |s| s["overview"]["dragging"] == "a");
    client.destroy(a);
    client.flush();
    let state = pila.wait("a gone and let go", |s| {
        window_in(s, "a").is_none() && s["overview"]["dragging"].is_null()
    });
    assert_eq!(state["overview"]["open"], true);
    pila.release("left");
    pila.settle();
    let state = pila.state();
    assert_eq!(state["overview"]["open"], true, "still open");
    assert_eq!(state["workspace"], 1);
    assert!(pila.alive());
}

/// The delay runs out where the pointer is then: moved out of the corner by
/// something other than motion (`focus-output`'s warp, its monitor
/// unplugged), it doesn't open the overview.
#[test]
fn the_hot_corner_delay_ends_with_the_pointer_moved_away() {
    for moved in ["warped", "unplugged"] {
        let mut pila = TestPila::start_with(Options {
            config: "[overview]\nhot-corner-delay = 400\n\
                     [bindings]\n\"Mod+F8\" = \"focus-output next\"\n"
                .into(),
            outputs: Some("A:640x480,B:640x480".into()),
            ..Default::default()
        });
        let _client = windows(&mut pila, &["a"]);
        pila.move_to(100.0, 100.0);
        pila.move_to(0.0, 0.0);
        match moved {
            "warped" => pila.combo("Super+F8"),
            _ => {
                pila.request(json!({ "cmd": "output_remove", "name": "A" }));
            }
        }
        pila.stays(moved, Duration::from_millis(700), |s| {
            s["overview"]["open"] == false
        });
    }
}

/// Found by `random_sequences`: every thumbnail's background was one buffer,
/// sized to each output's in turn, so with outputs of different sizes each
/// pass changed it: every thumbnail was drawn again on every frame, and a
/// change redrawing one output changed the other's thumbnails unasked
/// (`PILA_HEADLESS_CHECK_REDRAWS` panics).
#[test]
fn a_change_on_one_output_leaves_the_other_outputs_thumbnails_alone() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    let window = client.window("a").size(100, 100).create();
    pila.wait_focus("a");
    open(&mut pila);
    pila.settle();
    // A redraw of A alone.
    client.request(window, |toplevel| toplevel.set_maximized());
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == true
    });
    pila.settle();
    // Long enough for the check to look at B (`headless.rs`, `CHECK_EVERY`).
    pila.stays("open", Duration::from_millis(200), |s| {
        s["overview"]["open"] == true
    });
}

/// A window on another workspace unmapped by its app, or closed, while the
/// overview is open leaves that workspace's thumbnail, which is drawn
/// again: asked for, not found changed by the harness's redraw check
/// (`PILA_HEADLESS_CHECK_REDRAWS`). Found by the random sequences.
#[test]
fn a_window_unmapped_on_another_workspace_leaves_its_thumbnail() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    let gone = client.window("gone").size(743, 280).create();
    pila.wait_focus("gone");
    let closed = client.window("closed").size(296, 335).create();
    pila.wait_focus("closed");
    client.window("stays").size(400, 200).create();
    pila.wait_focus("stays");
    pila.combo("Super+2");
    pila.combo("Super+w");
    pila.wait("the overview", |s| s["overview"]["open"] == true);
    pila.settle();
    client.unmap(gone);
    client.roundtrip();
    pila.wait("it unmapped", |s| {
        s["windows"]
            .as_array()
            .is_some_and(|w| !w.iter().any(|w| w["app_id"] == "gone"))
    });
    pila.settle();
    client.destroy(closed);
    pila.wait("it closed", |s| {
        s["windows"]
            .as_array()
            .is_some_and(|w| !w.iter().any(|w| w["app_id"] == "closed"))
    });
    pila.settle();
    // The harness's check runs every 50 ms; a crash fails the test.
    std::thread::sleep(Duration::from_millis(300));
    pila.settle();
}

/// The selected window's outline takes the window's own corners: square
/// around a maximized one, which is (not the config's rounding, its square
/// corners poking out past the outline's), rounded around a rounded one.
#[test]
fn the_selected_windows_outline_takes_its_corners() {
    let mut pila = TestPila::with_config("corner-radius = 16\nrounded-corners = \"all\"\n");
    let client = pila.client();
    client.window("round").size(600, 400).create();
    pila.wait_focus("round");
    client.window("max").maximized().create();
    pila.wait_focus("max");
    pila.settle();
    let state = open(&mut pila);
    pila.settle();
    assert_eq!(state["overview"]["selected"], "max");
    // Just inside the outline's corner, and on its side.
    let corner = |(x, y, ..): (i64, i64, i64, i64)| ((x - 3) as f64, (y - 3) as f64);
    let side = |(x, y, _, h): (i64, i64, i64, i64)| ((x - 2) as f64, (y + h / 2) as f64);
    let max = slot(&state, "max");
    let (cx, cy) = corner(max);
    assert!(
        near(pila.pixel(cx, cy), ACCENT, 3),
        "a square corner around it"
    );
    let (sx, sy) = side(max);
    assert!(near(pila.pixel(sx, sy), ACCENT, 3), "its side");

    let round = slot(&state, "round");
    let (x, y) = center(round);
    pila.move_to(x, y);
    pila.wait("it selected", |s| s["overview"]["selected"] == "round");
    pila.settle();
    let (sx, sy) = side(round);
    assert!(near(pila.pixel(sx, sy), ACCENT, 3), "its side");
    let (cx, cy) = corner(round);
    assert!(
        !near(pila.pixel(cx, cy), ACCENT, 3),
        "a rounded corner around it"
    );
}

/// A workspace's thumbnail shows the part of the output panels leave, of
/// its shape: a maximized window fills it, as it fills that part of the
/// screen, with no strip of wallpaper where the bar is (which thumbnails
/// don't draw).
#[test]
fn a_thumbnail_shows_what_panels_leave_a_maximized_window_filling_it() {
    use common::protocols::LayerSpec;
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
    };
    let mut pila = TestPila::start();
    let client = pila.client();
    let (bar, _) = client.layer_surface(
        "bar",
        &LayerSpec {
            layer: Layer::Top,
            anchor: Anchor::Bottom | Anchor::Left | Anchor::Right,
            size: (0, 60),
            exclusive_zone: 60,
            ..LayerSpec::default()
        },
        [255, 30, 30, 30],
    );
    client.wait_surface_configured(bar);
    const GREEN: [u8; 4] = [255, 40, 200, 60];
    client.window("max").maximized().color(GREEN).create();
    pila.wait_focus("max");
    pila.settle();
    let state = open(&mut pila);
    pila.settle();
    let thumb = strip(&state)
        .into_iter()
        .find(|t| t["active"] == true)
        .unwrap();
    let (x, y, w, h) = rect(&thumb["rect"]);
    // The usable area is 1280x740.
    let shape = w as f64 / h as f64;
    assert!((shape - 1280.0 / 740.0).abs() < 0.03, "{w}x{h}");
    // Its bottom row is the window's, not the wallpaper's.
    let px = pila.pixel((x + w / 2) as f64, (y + h - 2) as f64);
    assert!(
        (0..3).all(|i| (px[i] as i32 - [40, 200, 60][i]).abs() < 40),
        "the window at the thumbnail's bottom: {px:?}"
    );
}

/// The window under the pointer shows a close button on its top-right
/// corner (any window, not only the selected), in the title bar's colors,
/// its close button's while the pointer is on it; a click there asks the
/// app to close it, and the overview stays open. None while a window is
/// dragged, nor once the pointer leaves the windows.
#[test]
fn the_window_under_the_pointer_has_a_close_button() {
    const BAR: [u8; 3] = [0x2f, 0x31, 0x36];
    const CLOSE_HOVER: [u8; 3] = [0xc4, 0x2b, 0x1c];
    let close =
        |px: [u8; 4], color: [u8; 3]| (0..3).all(|i| (px[i] as i32 - color[i] as i32).abs() <= 3);
    let mut pila = TestPila::start();
    let (client, handles) = windows(&mut pila, &["a", "b"]);
    let state = open(&mut pila);
    pila.settle();
    assert_eq!(state["overview"]["close_button"], Value::Null, "none yet");
    let (x, y) = center(slot(&state, "a"));
    pila.move_to(x, y);
    let state = pila.wait("a's close button", |s| {
        s["overview"]["close_button"]["app_id"] == "a"
    });
    pila.settle();
    let (bx, by, bw, bh) = rect(&state["overview"]["close_button"]["rect"]);
    let (ax, ay, aw, _) = slot(&state, "a");
    assert_eq!(
        (bx + bw / 2, by + bh / 2),
        (ax + aw, ay),
        "on its top-right corner"
    );
    // On the disc, beside the cross.
    let disc = ((bx + bw / 2) as f64, (by + 4) as f64);
    assert!(
        close(pila.pixel(disc.0, disc.1), BAR),
        "the title bar's color"
    );

    // On the button: the close button's colors, still a's.
    pila.move_to((bx + bw / 2) as f64, (by + bh / 2) as f64);
    pila.wait("on it", |s| s["overview"]["close_button"]["hot"] == true);
    pila.settle();
    assert!(close(pila.pixel(disc.0, disc.1), CLOSE_HOVER), "hovered");
    pila.click("left");
    client.wait("a asked to close", |s| {
        s.windows[handles[0].0].close_requested
    });
    assert!(
        !client.with_window(handles[1], |w| w.close_requested),
        "b left alone"
    );
    pila.settle();
    assert_eq!(pila.state()["overview"]["open"], true, "still open");

    // Another window (not selected first) gets it too.
    let state = pila.state();
    let (x, y) = center(slot(&state, "b"));
    pila.move_to(x, y);
    pila.wait("b's close button", |s| {
        s["overview"]["close_button"]["app_id"] == "b"
    });
    // Beside the windows: none.
    pila.move_to(5.0, 790.0);
    pila.wait("no close button", |s| {
        s["overview"]["close_button"].is_null()
    });
    pila.settle();
    assert!(!close(pila.pixel(disc.0, disc.1), BAR), "a's gone");

    // Dragging b: none.
    pila.move_to(x, y);
    pila.wait("b's close button again", |s| {
        s["overview"]["close_button"]["app_id"] == "b"
    });
    pila.press("left");
    pila.move_by(40.0, 40.0);
    pila.wait("b dragged", |s| s["overview"]["dragging"] == "b");
    assert_eq!(pila.state()["overview"]["close_button"], Value::Null);
    pila.release("left");
    pila.settle();
}

/// `[overview] close-button-position` puts the close button on the window's
/// top-left corner, or above the middle of its top edge (touching it, clear
/// of a title centered there), and a press there closes it as well.
#[test]
fn the_close_button_goes_where_the_config_says() {
    for (position, expected) in [
        (
            "top-left",
            (|x, y, _w| (x, y)) as fn(i64, i64, i64) -> (i64, i64),
        ),
        ("top-center", |x, y, w| (x + w / 2, y - 14)),
    ] {
        let mut pila = TestPila::with_config(&format!(
            "[overview]
close-button-position = {position:?}
"
        ));
        let (client, handles) = windows(&mut pila, &["a"]);
        let state = open(&mut pila);
        let (x, y, w, h) = slot(&state, "a");
        pila.move_to(center((x, y, w, h)).0, center((x, y, w, h)).1);
        let state = pila.wait("its close button", |s| {
            s["overview"]["close_button"]["app_id"] == "a"
        });
        let (bx, by, bw, bh) = rect(&state["overview"]["close_button"]["rect"]);
        assert_eq!((bx + bw / 2, by + bh / 2), expected(x, y, w), "{position}");
        pila.move_to((bx + bw / 2) as f64, (by + bh / 2) as f64);
        pila.wait("on it", |s| s["overview"]["close_button"]["hot"] == true);
        pila.click("left");
        client.wait("a asked to close", |s| {
            s.windows[handles[0].0].close_requested
        });
    }
}

/// Windows whose titles and app ids the filter tests type against.
fn titled_windows(pila: &mut TestPila) -> Client {
    let client = pila.client();
    for (app, title) in [
        ("editor", "notes.txt - Editor"),
        ("browser", "Pila on GitHub"),
        ("terminal", "two words"),
    ] {
        client.window(app).title(title).create();
        pila.wait_focus(app);
    }
    client
}

fn slot_apps(state: &Value) -> Vec<String> {
    let mut apps: Vec<String> = slots(state)
        .iter()
        .map(|s| s["app_id"].as_str().unwrap().to_string())
        .collect();
    apps.sort();
    apps
}

fn type_text(pila: &mut TestPila, text: &str) {
    for c in text.chars() {
        match c {
            ' ' => pila.key("space"),
            c if c.is_uppercase() => pila.combo(&format!("Shift+{}", c.to_lowercase())),
            c => pila.key(&c.to_string()),
        }
    }
}

/// Typing in the overview leaves only the windows whose title or app id has
/// the text in it (whatever the case), the first of them selected; Backspace
/// takes a character back, and Enter picks. No app gets the keys.
#[test]
fn typing_filters_the_windows_by_title_or_app_id() {
    let mut pila = TestPila::start();
    let client = titled_windows(&mut pila);
    open(&mut pila);
    type_text(&mut pila, "gIt");
    let state = pila.wait("only the browser", |s| {
        slot_apps(s) == ["browser"] && s["overview"]["filter"] == "gIt"
    });
    assert_eq!(state["overview"]["selected"], "browser");
    for _ in 0..3 {
        pila.key("BackSpace");
    }
    pila.wait("all three again", |s| {
        slot_apps(s).len() == 3 && s["overview"]["filter"] == ""
    });
    // By the app id; a space is typed once there's text.
    type_text(&mut pila, "term");
    pila.wait("the terminal", |s| slot_apps(s) == ["terminal"]);
    for _ in 0..4 {
        pila.key("BackSpace");
    }
    type_text(&mut pila, "two w");
    let state = pila.wait("by the title, with a space", |s| {
        s["overview"]["filter"] == "two w"
    });
    assert_eq!(slot_apps(&state), ["terminal"]);
    assert_eq!(state["overview"]["selected"], "terminal");
    pila.key("Return");
    let state = pila.wait("closed", |s| s["overview"]["open"] == false);
    assert_eq!(state["focused"], "terminal");
    client.roundtrip();
    // Modifiers reach it, as ever: Super, and Shift for the capital.
    const KEY_LEFTMETA: u32 = 125;
    const KEY_LEFTSHIFT: u32 = 42;
    assert!(
        client
            .keys()
            .iter()
            .all(|(key, _)| [KEY_LEFTMETA, KEY_LEFTSHIFT].contains(key)),
        "{:?}",
        client.keys()
    );
}

/// With text that nothing matches, no window is shown or selected; Escape
/// takes the text away first, and closes it only then.
#[test]
fn escape_clears_the_typed_text_before_closing() {
    let mut pila = TestPila::start();
    let _client = titled_windows(&mut pila);
    open(&mut pila);
    type_text(&mut pila, "zz");
    let state = pila.wait("nothing matches", |s| s["overview"]["filter"] == "zz");
    assert!(slots(&state).is_empty(), "{}", state["overview"]);
    assert!(state["overview"]["selected"].is_null());
    pila.key("Escape");
    let state = pila.wait("the text gone", |s| s["overview"]["filter"] == "");
    assert_eq!(state["overview"]["open"], true);
    assert_eq!(slot_apps(&state).len(), 3);
    pila.key("Escape");
    pila.wait("closed", |s| s["overview"]["open"] == false);
    // Opened again, it starts with no text.
    let state = open(&mut pila);
    assert_eq!(state["overview"]["filter"], "");
}

/// The text is shown in a field of its own on each output, above the
/// windows, which make room for it; only while there's text.
#[test]
fn the_typed_text_is_shown_above_the_windows() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let _client = titled_windows(&mut pila);
    let state = open(&mut pila);
    assert!(state["overview"]["fields"].as_array().unwrap().is_empty());
    type_text(&mut pila, "e");
    let state = pila.wait("a field per output", |s| {
        s["overview"]["fields"].as_array().unwrap().len() == 2
    });
    for field in state["overview"]["fields"].as_array().unwrap() {
        let output = state["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == field["output"])
            .unwrap();
        let out = rect(&output["geometry"]);
        let at = rect(&field["rect"]);
        assert!(
            at.0 >= out.0 && at.1 >= out.1 && at.0 + at.2 <= out.0 + out.2,
            "{at:?} out of {out:?}"
        );
        for slot in slots(&state)
            .iter()
            .filter(|s| s["output"] == field["output"])
        {
            let place = rect(&slot["rect"]);
            assert!(
                place.1 > at.1 + at.3,
                "{place:?} not below the field {at:?}"
            );
        }
        // Drawn: not the dimmed wallpaper beside it.
        pila.settle();
        let y = (at.1 + at.3 / 2) as f64;
        let beside = pila.pixel((at.0 - 8) as f64, y);
        pila.wait_pixel_is(
            (at.0 + 4) as f64,
            y,
            &format!("the field at {at:?}"),
            |px| px != beside,
        );
    }
}

fn captions(state: &Value) -> Vec<Value> {
    state["overview"]["captions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn caption_of(state: &Value, app_id: &str) -> Value {
    captions(state)
        .into_iter()
        .find(|c| c["app_id"] == app_id)
        .unwrap_or_else(|| panic!("no caption for {app_id}: {}", state["overview"]))
}

/// Each window's place has its title under it (its app id with none), in
/// the gap before the next row, drawn; a click on it picks the window.
#[test]
fn each_window_has_its_title_under_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("editor").title("notes.txt").create();
    pila.wait_focus("editor");
    client.window("untitled").title("").create();
    pila.wait_focus("untitled");
    let state = open(&mut pila);
    assert_eq!(captions(&state).len(), 2, "{}", state["overview"]);
    for (app, text) in [("editor", "notes.txt"), ("untitled", "untitled")] {
        let caption = caption_of(&state, app);
        assert_eq!(caption["title"], text);
        let place = slot(&state, app);
        let at = rect(&caption["rect"]);
        assert!(
            at.1 >= place.1 + place.3 && at.0 == place.0 && at.2 == place.2,
            "{at:?} not under {place:?}"
        );
        for other in slots(&state) {
            assert!(!overlap(at, rect(&other["rect"])), "{at:?} over {other}");
        }
        // Drawn: its middle isn't the dimmed wallpaper at its end.
        let (x, y) = center(at);
        pila.settle();
        let end = pila.pixel((at.0 + 1) as f64, y);
        pila.wait_pixel_is(x, y, &format!("{app}'s title at {at:?}"), |px| px != end);
    }
    // A click on the title picks its window.
    let (x, y) = center(rect(&caption_of(&state, "editor")["rect"]));
    pila.move_to(x, y);
    pila.click("left");
    let state = pila.wait("closed", |s| s["overview"]["open"] == false);
    assert_eq!(state["focused"], "editor");
}

/// A title that changes while it's open changes under its window, a
/// minimized one's too.
#[test]
fn a_title_changed_while_open_changes_under_its_window() {
    let mut pila = TestPila::start();
    let (client, handles) = windows(&mut pila, &["a", "b"]);
    pila.combo("Super+n");
    pila.wait("b minimized", |s| {
        window_in(s, "b").unwrap()["minimized"] == true
    });
    open(&mut pila);
    for (handle, app) in [(handles[0], "a"), (handles[1], "b")] {
        client.request(handle, |t| t.set_title("renamed".into()));
        pila.wait(&format!("{app}'s new title"), |s| {
            caption_of(s, app)["title"] == "renamed"
        });
        pila.settle();
    }
}

/// A fullscreen window smaller than its output (a game of a fixed size) is
/// drawn in the overview as itself: the black around it on its output isn't
/// scaled with it around its place.
#[test]
fn a_centered_fullscreen_window_shows_without_its_black() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .min_size(400, 300)
        .max_size(400, 300)
        .create();
    pila.wait_focus("a");
    client.set_auto_draw(a, false);
    client.request(a, |t| t.set_fullscreen(None));
    client.wait_configure(a, "fullscreen", |c| {
        c.has(common::client::states::FULLSCREEN)
    });
    client.draw(a, Some((400, 300)));
    pila.wait("a centered", |s| {
        geometry_in(s, "a") == (440, 250, 400, 300)
    });
    pila.wait_pixel(10.0, 10.0, [0, 0, 0, 255]);
    let state = open(&mut pila);
    let (x, y, w, h) = slot(&state, "a");
    pila.settle();
    for (px, py) in [
        (x - 20, y + h / 2),
        (x + w + 20, y + h / 2),
        (x + w / 2, y - 20),
        (x + w / 2, y + h + 20),
    ] {
        let pixel = pila.pixel(px as f64, py as f64);
        assert_ne!(
            pixel,
            [0, 0, 0, 255],
            "black at {px},{py} beside {:?}",
            (x, y, w, h)
        );
    }
}

/// Escape held with text typed takes the text away and no more: its repeat
/// doesn't go on to close the overview.
#[test]
fn a_held_escape_clears_the_text_and_leaves_the_overview_open() {
    let mut pila = TestPila::with_config("[keyboard]\nrepeat-delay = 150\nrepeat-rate = 20\n");
    let _client = titled_windows(&mut pila);
    open(&mut pila);
    type_text(&mut pila, "zz");
    pila.wait("typed", |s| s["overview"]["filter"] == "zz");
    pila.key_press("Escape");
    pila.wait("the text gone", |s| s["overview"]["filter"] == "");
    pila.stays("still open, held", Duration::from_millis(500), |s| {
        s["overview"]["open"] == true
    });
    pila.key_release("Escape");
}

/// An overlay layer overlapping an overview workspace thumbnail takes clicks
/// over the thumbnail instead of letting the overview switch workspaces.
#[test]
fn an_overlay_layer_over_an_overview_thumbnail_gets_the_click() {
    use common::client::Ev;
    use common::protocols::LayerSpec;
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
    };
    let mut pila = TestPila::start();
    let (client, _) = windows(&mut pila, &["a"]);
    let state = open(&mut pila);
    let (tx, ty) = thumb_center(&state, 2);
    let blue = [255, 0, 0, 255];
    let (overlay, _) = client.layer_surface(
        "toast",
        &LayerSpec {
            layer: Layer::Overlay,
            anchor: Anchor::Top | Anchor::Left,
            size: (80, 80),
            margin: ((ty as i32 - 40).max(0), 0, 0, (tx as i32 - 40).max(0)),
            ..LayerSpec::default()
        },
        blue,
    );
    client.wait_surface_configured(overlay);
    pila.wait_pixel(tx, ty, [0, 0, 255, 255]);

    let before = client.buttons().len();
    pila.click_at(tx, ty);
    client.wait("click on overlay layer", |s| {
        s.events
            .iter()
            .filter(|e| matches!(e, Ev::Button { .. }))
            .count()
            > before
    });
    let state = pila.settle();
    assert_eq!(
        state["workspace"], 1,
        "overlay click didn't switch workspace"
    );
    assert_eq!(state["overview"]["open"], true);
}
