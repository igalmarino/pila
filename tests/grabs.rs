//! Pointer grabs: Mod+drag move and resize, the invisible resize border,
//! client-requested move/resize, snapping by dragging to an output's edge,
//! dragging filled and snapped windows.

mod common;

use common::client::{states, Decorations};
use common::*;
use wayland_protocols::xdg::shell::client::xdg_toplevel::ResizeEdge;

fn one_window(
    decorations: Decorations,
) -> (
    TestPila,
    Client,
    common::client::Window,
    (i64, i64, i64, i64),
) {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client
        .window("a")
        .size(400, 300)
        .decorations(decorations)
        .create();
    pila.wait_focus("a");
    let geometry = pila.geometry("a");
    (pila, client, window, geometry)
}

/// With `mod` set to Alt or Ctrl (Alt is the default nested), that key
/// held with the left button moves the window; Super then is a plain click.
#[test]
fn mod_drag_follows_the_configured_mod_key() {
    for (config, key) in [("alt", "Alt"), ("ctrl", "Ctrl")] {
        let mut pila = TestPila::with_config(&format!("mod = \"{config}\"\n"));
        let client = pila.client();
        client.window("a").size(400, 300).create();
        pila.wait_focus("a");
        let (x, y, w, h) = pila.geometry("a");
        pila.move_to((x + 100) as f64, (y + 100) as f64);

        pila.key_press("Super");
        pila.press("left");
        client.wait("Super+click reaching the app", |s| {
            s.events
                .iter()
                .any(|e| matches!(e, common::client::Ev::Button { pressed: true, .. }))
        });
        pila.release("left");
        pila.key_release("Super");
        pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);

        pila.key_press(key);
        pila.press("left");
        pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
        pila.move_by(30.0, 20.0);
        pila.wait("moved", |s| geometry_in(s, "a") == (x + 30, y + 20, w, h));
        pila.release("left");
        pila.key_release(key);
        pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    }
}

#[test]
fn mod_left_drag_moves_and_the_client_never_sees_the_click() {
    let (mut pila, client, _, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    let state = pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    assert_eq!(state["pointer"]["cursor"], "grabbing");
    pila.move_by(-30.0, 20.0);
    pila.move_by(-30.0, 20.0);
    pila.wait("moved", |s| geometry_in(s, "a") == (x - 60, y + 40, w, h));
    pila.release("left");
    pila.key_release("Super");
    let state = pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    assert_ne!(state["pointer"]["cursor"], "grabbing");
    client.roundtrip();
    assert!(client.buttons().is_empty(), "{:?}", client.buttons());
}

#[test]
fn mod_right_drag_resizes_from_the_nearest_corner() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    // Bottom-right quarter: the bottom-right corner moves.
    pila.move_to((x + w - 50) as f64, (y + h - 50) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_by(40.0, 30.0);
    let c = client.wait_configure(window, "resizing", |c| c.size == (440, 330));
    assert!(c.has(states::RESIZING));
    pila.wait("resized", |s| geometry_in(s, "a") == (x, y, w + 40, h + 30));
    pila.release("right");
    pila.key_release("Super");
    client.wait_configure(window, "resize over", |c| !c.has(states::RESIZING));
    assert!(client.buttons().is_empty());
}

/// A Mod+right drag from the right half that goes on past the window's
/// left edge leaves it at its smallest, as on the way there: a width below
/// zero isn't asked of anything on the way (it ended debug builds).
#[test]
fn a_mod_right_drag_past_the_opposite_edge_leaves_the_window_at_its_smallest() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + w - 50) as f64, (y + h - 50) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_to(0.0, 0.0);
    pila.wait("at its smallest", |s| {
        let (_, _, rw, rh) = geometry_in(s, "a");
        rw < w && rh < h
    });
    pila.release("right");
    pila.key_release("Super");
    client.wait_configure(window, "resize over", |c| !c.has(states::RESIZING));
    assert!(pila.alive());
}

/// A window its app unmaps while it's being resized gets no configure when
/// the resize ends: an unmapped toplevel must commit again first, and an
/// app answering it would map itself again (a window Pila lost track of).
#[test]
fn a_window_unmapped_mid_resize_gets_no_configure_and_stays_unmapped() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + w - 50) as f64, (y + h - 50) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    client.unmap(window);
    pila.wait("a unmapped", |s| window_in(s, "a").is_none());
    // Configures Pila sent before the unmap reached it may still be on
    // their way (CI, under load): counted once they're in.
    pila.settle();
    client.roundtrip();
    let configures = client.configures(window).len();
    pila.release("right");
    pila.key_release("Super");
    pila.wait("the grab over", |s| s["pointer"]["grab"].is_null());
    pila.settle();
    client.roundtrip();
    assert_eq!(
        client.configures(window).len(),
        configures,
        "configured unmapped"
    );
    pila.stays("a unmapped", std::time::Duration::from_millis(200), |s| {
        window_in(s, "a").is_none()
    });
}

/// A window unmapped while resized from its top-left corner, and mapped
/// again, is placed as a new window: its commits aren't placed from the old
/// resize's start any more (its state left `Resizing`), so it stays where it's
/// moved.
#[test]
fn a_window_unmapped_mid_resize_and_mapped_again_isnt_placed_by_the_old_resize() {
    let (mut pila, client, window, (x, y, _, _)) = one_window(Decorations::Server);
    pila.move_to((x + 30) as f64, (y + 30) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(-40.0, -30.0);
    client.wait_configure(window, "resizing", |c| c.has(states::RESIZING));
    client.unmap(window);
    pila.wait("a unmapped", |s| window_in(s, "a").is_none());
    pila.release("right");
    pila.key_release("Super");
    pila.wait("the grab over", |s| s["pointer"]["grab"].is_null());
    pila.settle();
    client.roundtrip();
    client.remap(window);
    pila.wait_window("a");
    pila.settle();
    client.roundtrip();
    // Moved elsewhere, then a commit of its own.
    let (x, y, w, h) = pila.geometry("a");
    pila.move_to((x + w / 2) as f64, (y + h / 2) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(-120.0, 80.0);
    pila.release("left");
    pila.key_release("Super");
    pila.wait("moved", |s| {
        let (mx, my, ..) = geometry_in(s, "a");
        (mx, my) == (x - 120, y + 80)
    });
    pila.settle();
    client.draw(window, None);
    client.roundtrip();
    pila.settle();
    pila.stays(
        "where it was moved",
        std::time::Duration::from_millis(200),
        |s| {
            let (mx, my, ..) = geometry_in(s, "a");
            (mx, my) == (x - 120, y + 80)
        },
    );
}

#[test]
fn a_resize_waits_for_the_client_to_ack_before_its_next_configure() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + w - 50) as f64, (y + h - 50) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    // Whatever the press brought (a raise, the focus) configured and acked
    // first: a configure still unacked would hold the first resize back.
    pila.settle();
    client.roundtrip();
    client.set_auto_ack(window, false);
    let before = client.configures(window).len();
    // A fast pointer: many motions before the app gets to the first configure.
    for _ in 0..10 {
        pila.move_by(4.0, 3.0);
    }
    client.wait_configure(window, "the first", |c| c.has(states::RESIZING));
    client.roundtrip();
    pila.settle();
    client.roundtrip();
    assert_eq!(
        client.configures(window).len(),
        before + 1,
        "one configure in flight"
    );
    // Acked: the next one has where the pointer is now.
    client.ack(window);
    let (w, h) = (w as i32, h as i32);
    client.wait_configure(window, "the latest size", |c| c.size == (w + 40, h + 30));
    assert_eq!(client.configures(window).len(), before + 2);
    client.ack(window);
    // The release's configure goes even before an ack.
    pila.move_by(4.0, 3.0);
    pila.release("right");
    pila.key_release("Super");
    let last = client.wait_configure(window, "resize over", |c| !c.has(states::RESIZING));
    assert_eq!(last.size, (w + 44, h + 33));
    client.set_auto_ack(window, true);
}

#[test]
fn resizing_from_the_top_left_moves_the_window_once_it_commits() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_by(-40.0, -30.0);
    client.wait_configure(window, "bigger", |c| c.size == (440, 330));
    // The bottom-right corner stays put.
    pila.wait("resized up and left", |s| {
        geometry_in(s, "a") == (x - 40, y - 30, w + 40, h + 30)
    });
    pila.release("right");
    pila.key_release("Super");
    // The client's last commit, after the resize is over, still keeps the
    // corner where it was.
    client.wait_configure(window, "resize over", |c| !c.has(states::RESIZING));
    client.roundtrip();
    let state = pila.settle();
    assert_eq!(geometry_in(&state, "a"), (x - 40, y - 30, w + 40, h + 30));
}

/// After a resize from the top left, the client commits a frame at the
/// size it had before it acks the last configure (an app animating): the
/// window keeps its bottom right corner through both commits, not only the
/// first one after the resize.
#[test]
fn a_frame_before_the_last_resize_ack_doesnt_move_the_corner() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.settle();
    client.roundtrip();
    client.set_auto_ack(window, false);
    pila.move_by(-40.0, -30.0);
    client.wait_configure(window, "bigger", |c| c.size == (440, 330));
    client.ack(window);
    pila.wait("resized up and left", |s| {
        geometry_in(s, "a") == (x - 40, y - 30, w + 40, h + 30)
    });
    pila.move_by(-20.0, -15.0);
    client.wait_configure(window, "bigger still", |c| c.size == (460, 345));
    pila.release("right");
    pila.key_release("Super");
    client.wait_configure(window, "resize over", |c| !c.has(states::RESIZING));
    // A frame at the size it acked last, then the last configure acked.
    client.draw(window, Some((440, 330)));
    client.roundtrip();
    pila.settle();
    client.ack(window);
    client.roundtrip();
    pila.wait("the corner where it was", |s| {
        geometry_in(s, "a") == (x - 60, y - 45, w + 60, h + 45)
    });
    client.set_auto_ack(window, true);
}

#[test]
fn a_resize_respects_the_maximum_size() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client
        .window("a")
        .size(400, 300)
        .max_size(450, 320)
        .create();
    pila.wait_focus("a");
    let (x, y, w, h) = pila.geometry("a");
    pila.move_to((x + w - 10) as f64, (y + h - 10) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_by(200.0, 200.0);
    client.wait_configure(window, "the maximum", |c| c.size == (450, 320));
    pila.release("right");
    pila.key_release("Super");
}

#[test]
fn each_edge_resizes_with_its_own_cursor() {
    let (mut pila, _client, _, (x, y, w, h)) = one_window(Decorations::Server);
    let top = y - BAR - 3;
    for (at, cursor) in [
        ((x + w / 2, y + h + 3), "s-resize"),
        ((x + w + 3, y + h / 2), "e-resize"),
        ((x - 3, y + h / 2), "w-resize"),
        ((x + w / 2, top), "n-resize"),
        ((x + 10, top), "nw-resize"),
        ((x + w - 10, top), "ne-resize"),
        ((x - 3, y + h + 3), "sw-resize"),
        ((x + w + 3, y + h + 3), "se-resize"),
    ] {
        pila.move_to(at.0 as f64, at.1 as f64);
        pila.press("left");
        let state = pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
        assert_eq!(state["pointer"]["cursor"], cursor, "at {at:?}");
        pila.release("left");
        pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    }
}

#[test]
fn a_window_minimized_while_moved_ends_the_move_and_stays_minimized() {
    let (mut pila, client, window, (x, y, _, _)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    client.request(window, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    pila.move_by(30.0, 20.0);
    let state = pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    assert_eq!(window_in(&state, "a").unwrap()["minimized"], true);
    pila.release("left");
    pila.key_release("Super");
}

/// Two-finger swipe, pinch and hold, as `[gestures]` binds none of them:
/// they go to the pointer's grab, or to the app under it.
fn two_finger_gestures(pila: &mut TestPila) {
    for kind in ["swipe", "pinch", "hold"] {
        pila.gesture(json!({ "kind": kind, "phase": "begin", "fingers": 2 }));
        match kind {
            "swipe" => {
                pila.gesture(json!({ "kind": kind, "phase": "update", "dx": 10.0, "dy": 0.0 }))
            }
            "pinch" => pila
                .gesture(json!({ "kind": kind, "phase": "update", "scale": 1.5, "rotation": 0.0 })),
            _ => {}
        }
        pila.gesture(json!({ "kind": kind, "phase": "end" }));
    }
}

/// Scrolling or a touchpad gesture during a Mod+drag move, a Mod+right
/// resize or a held title bar button reaches no app (the grab holds the
/// pointer's focus) and leaves the grab as it was; the same input over the
/// window without a grab reaches it.
#[test]
fn a_scroll_or_two_finger_gesture_during_a_grab_reaches_no_app() {
    use common::client::Ev;
    use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;
    let (mut pila, client, _, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    client.wait("pointer on a", |s| s.pointer_name.as_deref() == Some("a"));
    let gestures: ZwpPointerGesturesV1 = client.bind("zwp_pointer_gestures_v1", 3);
    let pointer = client.pointer();
    gestures.get_swipe_gesture(&pointer, &client.qh, "swipe".into());
    gestures.get_pinch_gesture(&pointer, &client.qh, "pinch".into());
    gestures.get_hold_gesture(&pointer, &client.qh, "hold".into());
    client.flush();
    client.roundtrip();
    let scrolled =
        |s: &common::client::Shared| s.events.iter().any(|e| matches!(e, Ev::Axis { .. }));
    let gestured = |c: &Client| ["swipe", "pinch", "hold"].map(|k| c.logged(k).len());

    // Without a grab, the window gets them.
    client.clear_events();
    pila.scroll("wheel", 0.0, 15.0);
    two_finger_gestures(&mut pila);
    client.wait("the scroll", scrolled);
    for kind in ["swipe", "pinch", "hold"] {
        client.wait_logged(kind, "End");
    }

    // The grab, where it starts, the key held (Mod) and the button.
    let grabs = [
        ("move", (x + 100, y + 100), Some("Super"), "left"),
        ("resize", (x + w - 50, y + h - 50), Some("Super"), "right"),
        ("button", (x + w - 18, y - BAR / 2), None, "left"),
    ];
    for (grab, (px, py), key, button) in grabs {
        pila.move_to(px as f64, py as f64);
        if let Some(key) = key {
            pila.key_press(key);
        }
        pila.press(button);
        pila.wait(&format!("a {grab} grab"), |s| s["pointer"]["grab"] == grab);
        let before = gestured(&client);
        client.clear_events();
        pila.scroll("wheel", 0.0, 15.0);
        pila.scroll("finger", 8.0, 0.0);
        two_finger_gestures(&mut pila);
        let state = pila.settle();
        assert_eq!(state["pointer"]["grab"], grab, "the {grab} grab stays");
        assert_eq!(geometry_in(&state, "a"), (x, y, w, h));
        client.roundtrip();
        assert!(
            !scrolled(&client.lock()),
            "no scroll reaches the app during a {grab}"
        );
        assert_eq!(
            gestured(&client),
            before,
            "no gesture reaches the app during a {grab}"
        );
        if grab == "button" {
            // Let go off the close button, it closes nothing.
            pila.move_to((x + 100) as f64, (y + 100) as f64);
        }
        pila.release(button);
        if let Some(key) = key {
            pila.key_release(key);
        }
        let state = pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
        assert_eq!(geometry_in(&state, "a"), (x, y, w, h));
    }
}

#[test]
fn a_window_closed_while_resized_ends_the_resize() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + w - 50) as f64, (y + h - 50) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    client.destroy(window);
    pila.wait("gone", |s| window_in(s, "a").is_none());
    pila.move_by(30.0, 20.0);
    pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    pila.release("right");
    pila.key_release("Super");
}

#[test]
fn a_resize_respects_the_minimum_size() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client
        .window("a")
        .size(400, 300)
        .min_size(300, 250)
        .create();
    pila.wait_focus("a");
    let (x, y, w, h) = pila.geometry("a");
    pila.move_to((x + w - 10) as f64, (y + h - 10) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_by(-300.0, -200.0);
    client.wait_configure(window, "the minimum", |c| c.size == (300, 250));
    pila.release("right");
    pila.key_release("Super");
}

/// A window with Pila's title bar is never resized narrower than the bar's
/// buttons, with the pointer or the keyboard: they'd be drawn left of the
/// window, and minimize couldn't be clicked. One drawing its own
/// decorations has no such floor (`bindings::keyboard_resizes_stop_at_40`).
#[test]
fn a_window_with_a_title_bar_is_no_narrower_than_its_buttons() {
    // The three buttons, 36 px each, and the title's padding on both sides.
    const NARROWEST: i64 = 3 * 36 + 2 * 10;
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    let outside = pila.pixel((x - 3) as f64, (y - BAR / 2) as f64);
    pila.move_to((x + w - 10) as f64, (y + h - 10) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_by(-(w as f64) + 5.0, -(h as f64) + 5.0);
    client.wait_configure(window, "the narrowest", |c| {
        c.size.0 == NARROWEST as i32 && c.has(states::RESIZING)
    });
    pila.release("right");
    pila.key_release("Super");
    pila.wait("as narrow as the buttons", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == NARROWEST
    });
    assert!(
        client
            .configures(window)
            .iter()
            .all(|c| c.size.0 == 0 || c.size.0 >= NARROWEST as i32),
        "{:?}",
        client.configures(window)
    );
    pila.settle();
    assert_eq!(
        pila.pixel((x - 3) as f64, (y - BAR / 2) as f64),
        outside,
        "drawn left of the window"
    );

    // The keyboard stops there too.
    pila.combo("Super+Ctrl+Left");
    pila.stays(
        "as narrow as the buttons",
        std::time::Duration::from_millis(200),
        |s| window_in(s, "a").unwrap()["geometry"]["w"] == NARROWEST,
    );
}

#[test]
fn the_invisible_border_resizes() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    // Just left of the window, halfway down: the left edge.
    pila.move_to((x - 3) as f64, (y + h / 2) as f64);
    let state = pila.wait("a resize cursor", |s| s["pointer"]["cursor"] == "w-resize");
    assert_eq!(state["pointer"]["focus"], Value::Null);
    pila.press("left");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_by(-50.0, 0.0);
    client.wait_configure(window, "wider", |c| c.size == (450, 300));
    pila.wait("resized leftwards", |s| {
        geometry_in(s, "a") == (x - 50, y, w + 50, h)
    });
    pila.release("left");
}

/// A window maximized before it acks the end of a resize from its left edge
/// fills the output: the resize's last move (keeping its right edge where
/// it was) doesn't apply to the maximized commit.
#[test]
fn a_window_maximized_before_its_resize_ends_fills_the_output() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x - 3) as f64, (y + h / 2) as f64);
    pila.wait("a resize cursor", |s| s["pointer"]["cursor"] == "w-resize");
    pila.press("left");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(-50.0, 0.0);
    client.wait_configure(window, "wider", |c| c.size == (450, 300));
    pila.wait("resized leftwards", |s| {
        geometry_in(s, "a") == (x - 50, y, w + 50, h)
    });
    // A busy app: it acks neither the resize's end nor the maximize yet.
    client.set_auto_ack(window, false);
    pila.release("left");
    client.wait_configure(window, "the resize's end", |c| !c.has(states::RESIZING));
    pila.combo("Super+m");
    client.wait_configure(window, "maximized", |c| {
        c.has(states::MAXIMIZED) && c.size == (1280, 800 - BAR as i32)
    });
    client.ack(window);
    pila.wait("maximized at the output's top left", |s| {
        geometry_in(s, "a") == (0, BAR, 1280, 800 - BAR)
    });
}

/// A window maximized or snapped in the middle of its resize stays so: the
/// rest of the drag and its end neither move it nor give it the resize's
/// size.
#[test]
fn a_window_filled_or_snapped_mid_resize_stays_so() {
    for (key, placed) in [
        ("m", (0, BAR, 1280, 800 - BAR)),
        ("Left", (0, BAR, 640, 800 - BAR)),
    ] {
        // Released where it was as the key came, or dragged on first.
        for moves_on in [false, true] {
            let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
            pila.move_to((x + 50) as f64, (y + 50) as f64);
            pila.key_press("Super");
            pila.press("right");
            pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
            pila.move_by(-40.0, -30.0);
            pila.wait("resized up and left", |s| {
                geometry_in(s, "a") == (x - 40, y - 30, w + 40, h + 30)
            });
            pila.key(key);
            pila.wait("placed", |s| geometry_in(s, "a") == placed);
            if moves_on {
                pila.move_by(-20.0, -20.0);
            }
            pila.release("right");
            pila.key_release("Super");
            pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
            client.wait_configure(window, "resize over", |c| !c.has(states::RESIZING));
            pila.settle();
            client.roundtrip();
            let state = pila.settle();
            assert_eq!(geometry_in(&state, "a"), placed, "{key}, {moves_on}");
            // Its next frames are placed by nothing left of the resize.
            client.draw(window, None);
            client.roundtrip();
            assert_eq!(
                geometry_in(&pila.settle(), "a"),
                placed,
                "{key}, {moves_on}"
            );
        }
    }
}

#[test]
fn the_border_reaches_around_the_title_bar() {
    let (mut pila, _client, _, (x, y, _, _)) = one_window(Decorations::Server);
    // Above the title bar: the top edge (near the left corner, diagonal).
    pila.move_to((x + 10) as f64, (y - BAR - 3) as f64);
    pila.wait("a diagonal cursor", |s| {
        s["pointer"]["cursor"] == "nw-resize"
    });
    pila.move_to((x + 200) as f64, (y - BAR - 3) as f64);
    pila.wait("a top cursor", |s| s["pointer"]["cursor"] == "n-resize");
}

#[test]
fn a_client_side_decorated_window_has_no_border() {
    let (mut pila, _client, _, (x, y, _, h)) = one_window(Decorations::Client);
    pila.move_to((x - 3) as f64, (y + h / 2) as f64);
    pila.stays(
        "no resize cursor",
        std::time::Duration::from_millis(100),
        |s| s["pointer"]["cursor"] != "w-resize",
    );
}

#[test]
fn a_client_can_start_a_move_while_its_button_is_held() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Client);
    pila.move_to((x + 100) as f64, (y + 10) as f64);
    pila.press("left");
    client.wait("the press", |s| !s.events.is_empty() && s.last_serial != 0);
    client.wait_pressed();
    let serial = client.last_serial();
    let seat = client.seat();
    client.request(window, |t| t._move(&seat, serial));
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(25.0, 35.0);
    pila.wait("moved", |s| geometry_in(s, "a") == (x + 25, y + 35, w, h));
    pila.release("left");
}

/// A window closed under a held button lets the pointer go at its next
/// motion: the click's grab, on a surface that's gone, ends (Smithay drops a
/// grab whose focus isn't alive, `PointerFocus`'s `IsAlive`), so what's under
/// the pointer gets it before the button is let go.
#[test]
fn a_window_closed_under_a_held_button_lets_the_pointer_go() {
    let (mut pila, client, window, (x, y, ..)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.press("left");
    pila.wait("the click's grab", |s| s["pointer"]["grab"] == "click");
    client.destroy(window);
    pila.wait("closed", |s| window_in(s, "a").is_none());
    pila.move_by(5.0, 5.0);
    pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
    pila.release("left");
}

#[test]
fn a_client_cant_start_a_move_without_a_held_button() {
    let (mut pila, client, window, _) = one_window(Decorations::Client);
    let (x, y, _, _) = pila.geometry("a");
    pila.click_at((x + 100) as f64, (y + 10) as f64);
    client.wait("the release", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, common::client::Ev::Button { pressed: false, .. }))
    });
    let serial = client.last_serial();
    let seat = client.seat();
    client.request(window, |t| t._move(&seat, serial));
    client.roundtrip();
    pila.stays("no grab", std::time::Duration::from_millis(100), |s| {
        s["pointer"]["grab"] != "move"
    });
}

#[test]
fn a_client_can_start_a_resize() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Client);
    pila.move_to((x + w - 5) as f64, (y + h - 5) as f64);
    pila.press("left");
    client.wait_pressed();
    let serial = client.last_serial();
    let seat = client.seat();
    client.request(window, |t| t.resize(&seat, serial, ResizeEdge::BottomRight));
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(20.0, 10.0);
    client.wait_configure(window, "bigger", |c| c.size == (420, 310));
    pila.release("left");
}

/// An app that asks to move its window on the press (Qt's title bars do)
/// and is released without a motion still gets the release, and keeps the
/// pointer: a double click on its title bar works. A motion then moves.
#[test]
fn a_move_asked_for_on_the_press_waits_for_a_motion() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Client);
    let press_and_ask = |pila: &mut TestPila| {
        pila.move_to((x + 100) as f64, (y + 10) as f64);
        let presses = client.buttons().len();
        pila.press("left");
        client.wait("the press", |s| {
            s.events
                .iter()
                .filter(|e| matches!(e, common::client::Ev::Button { .. }))
                .count()
                > presses
        });
        let serial = client.last_serial();
        let seat = client.seat();
        client.request(window, |t| t._move(&seat, serial));
        client.roundtrip();
        pila.settle();
    };
    press_and_ask(&mut pila);
    pila.release("left");
    client.wait("the release", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, common::client::Ev::Button { pressed: false, .. }))
    });
    let state = pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
    assert_eq!(state["pointer"]["focus"], "a");
    assert_eq!(geometry_in(&state, "a"), (x, y, w, h));

    press_and_ask(&mut pila);
    pila.move_by(30.0, 20.0);
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(30.0, 20.0);
    pila.wait("moved", |s| geometry_in(s, "a") == (x + 60, y + 40, w, h));
    pila.release("left");
    pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
}

/// An app asking twice for the same resize (Steam does) gets one: it stays
/// told it's resizing, and a resize from the top-left corner still moves
/// the window as it grows.
#[test]
fn a_resize_asked_for_twice_is_one_resize() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Client);
    pila.move_to((x + 5) as f64, (y + 5) as f64);
    pila.press("left");
    client.wait_pressed();
    let serial = client.last_serial();
    let seat = client.seat();
    client.request(window, |t| t.resize(&seat, serial, ResizeEdge::TopLeft));
    client.request(window, |t| t.resize(&seat, serial, ResizeEdge::TopLeft));
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.settle();
    client.roundtrip();
    pila.move_by(-20.0, -10.0);
    client.wait_configure(window, "bigger, resizing", |c| {
        c.size == (w as i32 + 20, h as i32 + 10) && c.has(states::RESIZING)
    });
    pila.wait("grown up and left", |s| {
        geometry_in(s, "a") == (x - 20, y - 10, w + 20, h + 10)
    });
    pila.release("left");
}

#[test]
fn dragging_to_the_left_edge_snaps_with_a_preview() {
    let (mut pila, client, window, (x, y, _, _)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_to(0.0, 400.0);
    let state = pila.wait("a preview", |s| !s["snap_preview"].is_null());
    // The left half, title bar included.
    assert_eq!(rect(&state["snap_preview"]), (0, 0, 640, 800));
    pila.release("left");
    pila.key_release("Super");
    let state = pila.wait("snapped", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && a["geometry"]["w"] == 640
    });
    assert!(state["snap_preview"].is_null());
    assert_eq!(pila.geometry("a"), (0, BAR, 640, 800 - BAR));
    client.wait_configure(window, "tiled", |c| c.has(states::TILED_LEFT));
}

/// Dropped on the bottom edge, away from the corners, a window snaps to the
/// bottom half: it doesn't end up under a bottom bar, out of reach.
#[test]
fn dragging_to_the_bottom_edge_snaps_to_the_bottom_half() {
    let (mut pila, client, window, (x, y, _, _)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_to(600.0, 799.0);
    let state = pila.wait("a preview", |s| !s["snap_preview"].is_null());
    // The bottom half, title bar included.
    assert_eq!(rect(&state["snap_preview"]), (0, 400, 1280, 400));
    pila.release("left");
    pila.key_release("Super");
    pila.wait("snapped", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "bottom" && a["geometry"]["w"] == 1280
    });
    assert_eq!(pila.geometry("a"), (0, 400 + BAR, 1280, 400 - BAR));
    client.wait_configure(window, "tiled", |c| c.has(states::TILED_BOTTOM));
}

/// Along a side edge, a quarter of the output's height at either end asks
/// for a quarter (200 of 800 here), not only the few pixels by a corner.
#[test]
fn dragging_to_a_side_edge_near_its_ends_snaps_to_a_quarter() {
    for (y, side, preview) in [
        (150.0, "top-left", (0, 0, 640, 400)),
        (650.0, "bottom-left", (0, 400, 640, 400)),
        (400.0, "left", (0, 0, 640, 800)),
    ] {
        let (mut pila, _client, _, (x, wy, _, _)) = one_window(Decorations::Server);
        pila.move_to((x + 100) as f64, (wy + 100) as f64);
        pila.key_press("Super");
        pila.press("left");
        pila.wait("a move or resize grab", |s| {
            matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
        });
        pila.move_to(0.0, y);
        let state = pila.wait("a preview", |s| !s["snap_preview"].is_null());
        assert_eq!(rect(&state["snap_preview"]), preview, "at y {y}");
        pila.release("left");
        pila.key_release("Super");
        pila.wait(&format!("snapped {side}"), |s| {
            window_in(s, "a").unwrap()["snapped"] == side
        });
    }
}

/// A window snapped with the keyboard in the middle of a drag (Mod+Left
/// with the button held) and then dropped on the top edge is maximized, and
/// restoring it gives back its size from before the snap, not the half.
#[test]
fn snapped_during_a_drag_then_dropped_on_the_top_edge_restores_its_old_size() {
    let (mut pila, _client, _, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.key("Left");
    pila.wait("snapped left", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && a["geometry"]["w"] == 640
    });
    pila.move_to(600.0, 0.0);
    let state = pila.wait("a preview", |s| !s["snap_preview"].is_null());
    assert_eq!(rect(&state["snap_preview"]), (0, 0, 1280, 800));
    pila.release("left");
    pila.key_release("Super");
    pila.wait("maximized", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == true && a["snapped"].is_null() && a["geometry"]["w"] == 1280
    });
    pila.combo("Super+Down");
    pila.wait("its size from before the snap", |s| {
        let a = window_in(s, "a").unwrap();
        let (_, _, gw, gh) = rect(&a["geometry"]);
        a["maximized"] == false && (gw, gh) == (w, h)
    });
}

#[test]
fn dragging_to_the_top_edge_maximizes() {
    let (mut pila, _client, _, (x, y, _, _)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_to(600.0, 0.0);
    let state = pila.wait("a preview", |s| !s["snap_preview"].is_null());
    assert_eq!(rect(&state["snap_preview"]), (0, 0, 1280, 800));
    pila.release("left");
    pila.key_release("Super");
    pila.wait("maximized", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == true && a["geometry"]["w"] == 1280
    });
}

/// A window minimized in the middle of its drag (a binding, a taskbar)
/// isn't snapped or maximized where it's dropped: it comes back as it was.
#[test]
fn a_window_minimized_mid_drag_isnt_maximized_where_dropped() {
    let (mut pila, _client, _, (x, y, _, _)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to(600.0, 0.0);
    pila.wait("a preview", |s| !s["snap_preview"].is_null());
    assert!(pila.msg(&["action", "minimize"]).status.success());
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    pila.release("left");
    pila.key_release("Super");
    pila.settle();
    let state = pila.state();
    let a = window_in(&state, "a").unwrap();
    assert_eq!(a["maximized"], false, "{state}");
}

/// A window maximized or snapped in the middle of its drag (a binding, a
/// taskbar, its app) is dragged as one that was from the start: it stays
/// where that put it until the pointer has moved some way, then comes back
/// at its size under the pointer.
#[test]
fn a_window_filled_or_snapped_mid_drag_comes_back_under_the_pointer() {
    for (key, placed) in [
        ("m", (0, BAR, 1280, 800 - BAR)),
        ("Left", (0, BAR, 640, 800 - BAR)),
    ] {
        let (mut pila, client, _, (x, y, w, h)) = one_window(Decorations::Server);
        pila.move_to((x + 100) as f64, (y + 100) as f64);
        pila.key_press("Super");
        pila.press("left");
        pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
        pila.move_by(30.0, 20.0);
        pila.wait("moved", |s| geometry_in(s, "a") == (x + 30, y + 20, w, h));
        pila.key(key);
        pila.wait("placed", |s| geometry_in(s, "a") == placed);
        pila.settle();
        client.roundtrip();
        pila.move_by(3.0, 0.0);
        let state = pila.settle();
        assert_eq!(geometry_in(&state, "a"), placed, "after {key}");
        pila.move_by(100.0, 100.0);
        let state = pila.wait("its size back", |s| {
            let (_, _, gw, gh) = geometry_in(s, "a");
            (gw, gh) == (w, h)
        });
        let a = window_in(&state, "a").unwrap();
        assert_eq!(a["maximized"], false, "after {key}");
        assert!(a["snapped"].is_null(), "after {key}");
        let (gx, _, gw, _) = geometry_in(&state, "a");
        let px = state["pointer"]["x"].as_f64().unwrap() as i64;
        assert!((gx..gx + gw).contains(&px), "{px} off {gx}+{gw}");
        pila.release("left");
        pila.key_release("Super");
    }
}

#[test]
fn moving_away_from_the_edge_drops_the_preview() {
    let (mut pila, _client, _, (x, y, _, _)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_to(0.0, 400.0);
    pila.wait("a preview", |s| !s["snap_preview"].is_null());
    pila.move_to(300.0, 400.0);
    pila.wait("no preview", |s| s["snap_preview"].is_null());
    pila.release("left");
    pila.key_release("Super");
    let state = pila.settle();
    assert!(window_in(&state, "a").unwrap()["snapped"].is_null());
}

#[test]
fn dragging_a_maximized_window_restores_it_under_the_pointer() {
    let (mut pila, client, window, (_, _, w, h)) = one_window(Decorations::Server);
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    pila.move_to(640.0, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_by(0.0, 100.0);
    let state = pila.wait("restored", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == false && a["geometry"]["w"] == w
    });
    let (x, y, ..) = geometry_in(&state, "a");
    // Centered under the pointer, which is on its title bar.
    assert_eq!(x, 640 - w / 2);
    assert_eq!(y, BAR / 2 + 100 + BAR / 2);
    assert_eq!(geometry_in(&state, "a").3, h);
    client.wait_configure(window, "not maximized", |c| !c.has(states::MAXIMIZED));
    pila.release("left");
}

/// One a rule draws without a title bar, dragged out of maximized by Mod,
/// comes back under the pointer too, not with the pointer above its top
/// where a title bar would be.
#[test]
fn a_maximized_window_without_a_title_bar_restores_under_the_pointer() {
    let mut pila = TestPila::with_config("[[window-rule]]\napp-id = \"a\"\ntitle-bar = false\n");
    let client = pila.client();
    client
        .window("a")
        .size(400, 300)
        .decorations(Decorations::Server)
        .create();
    pila.wait_focus("a");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    pila.move_to(640.0, 5.0);
    pila.key_press("Super");
    pila.press("left");
    pila.move_by(0.0, 100.0);
    pila.wait("restored", |s| {
        window_in(s, "a").unwrap()["maximized"] == false
    });
    pila.settle();
    let (x, y, w, h) = pila.geometry("a");
    let (px, py) = (640, 105);
    assert!(
        (x..x + w).contains(&px) && (y..y + h).contains(&py),
        "the pointer at {:?} is outside {:?}",
        (px, py),
        (x, y, w, h)
    );
    pila.release("left");
    pila.key_release("Super");
}

/// A maximized window pressed on its title bar and moved a few pixels (a
/// click that slipped) stays maximized: it's restored only past
/// `RESTORE_DISTANCE`.
#[test]
fn a_maximized_window_moved_a_few_pixels_stays_maximized() {
    let (mut pila, client, window, _) = one_window(Decorations::Server);
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    pila.move_to(640.0, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_by(3.0, 4.0);
    pila.release("left");
    let state = pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    let a = window_in(&state, "a").unwrap();
    assert_eq!(a["maximized"], true);
    assert_eq!(rect(&a["geometry"]), (0, BAR, 1280, 800 - BAR));
    client.roundtrip();
    assert!(client.with_window(window, |w| w
        .configures
        .last()
        .is_some_and(|c| c.has(states::MAXIMIZED))));
}

/// A press of the button that started a move, while it's held, means its
/// release was lost (nested: released over the host's own title bar): the
/// move ends there instead of following the pointer on.
#[test]
fn a_new_press_of_the_moving_button_ends_the_move() {
    let (mut pila, _client, _, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(-30.0, 20.0);
    pila.wait("moved", |s| geometry_in(s, "a") == (x - 30, y + 20, w, h));
    pila.key_release("Super");
    pila.press("left");
    pila.wait("the move ends", |s| s["pointer"]["grabbed"] == false);
    pila.move_by(50.0, 50.0);
    pila.settle();
    assert_eq!(
        pila.geometry("a"),
        (x - 30, y + 20, w, h),
        "no longer moving"
    );
    pila.release("left");
}

/// The same for a resize: a new press of its button, while held, ends it.
#[test]
fn a_new_press_of_the_resizing_button_ends_the_resize() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + w - 50) as f64, (y + h - 50) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(40.0, 30.0);
    pila.wait("resized", |s| geometry_in(s, "a") == (x, y, w + 40, h + 30));
    pila.key_release("Super");
    pila.press("right");
    pila.wait("the resize ends", |s| s["pointer"]["grabbed"] == false);
    client.wait_configure(window, "resize over", |c| !c.has(states::RESIZING));
    pila.move_by(50.0, 50.0);
    pila.settle();
    assert_eq!(
        pila.geometry("a"),
        (x, y, w + 40, h + 30),
        "no longer resizing"
    );
    pila.release("right");
}

#[test]
fn dragging_a_snapped_window_restores_its_size() {
    let (mut pila, _client, _, (_, _, w, _)) = one_window(Decorations::Server);
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 640
    });
    pila.move_to(320.0, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move or resize grab", |s| {
        matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
    });
    pila.move_by(50.0, 100.0);
    pila.wait("unsnapped", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"].is_null() && a["geometry"]["w"] == w
    });
    pila.release("left");
}

/// A snapped window gone fullscreen and dragged out of it floats at the size
/// it had before the snap, under the pointer: it doesn't stay snapped, to be
/// pulled back to its half by the next refit.
#[test]
fn a_snapped_window_dragged_out_of_fullscreen_floats() {
    let (mut pila, client, window, (_, _, w, h)) = one_window(Decorations::Server);
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 640
    });
    client.request(window, |t| t.set_fullscreen(None));
    pila.wait("fullscreen", |s| geometry_in(s, "a") == (0, 0, 1280, 800));
    pila.move_to(640.0, 400.0);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(0.0, 100.0);
    let state = pila.wait("out of fullscreen", |s| {
        let a = window_in(s, "a").unwrap();
        a["fullscreen"] == false && a["geometry"]["w"] != 1280
    });
    pila.release("left");
    pila.key_release("Super");
    let a = window_in(&state, "a").unwrap();
    assert!(a["snapped"].is_null(), "not snapped: {a}");
    let (x, _, aw, ah) = rect(&a["geometry"]);
    assert_eq!((aw, ah), (w, h), "the size it had before the snap");
    assert_eq!(x, 640 - w / 2, "centered under the pointer");
}

/// Escape in that drag puts it back as it was, the half it had before
/// fullscreen included: leaving fullscreen then snaps it there again.
#[test]
fn escape_while_dragging_a_window_out_of_fullscreen_keeps_its_snapped_side() {
    let (mut pila, client, window, _) = one_window(Decorations::Server);
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 640
    });
    pila.settle();
    let snapped = pila.geometry("a");
    client.request(window, |t| t.set_fullscreen(None));
    pila.wait("fullscreen", |s| geometry_in(s, "a") == (0, 0, 1280, 800));
    pila.move_to(640.0, 400.0);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(0.0, 100.0);
    pila.wait("out of fullscreen", |s| {
        window_in(s, "a").unwrap()["fullscreen"] == false
    });
    pila.key("Escape");
    pila.wait("fullscreen again", |s| {
        geometry_in(s, "a") == (0, 0, 1280, 800)
    });
    pila.release("left");
    pila.key_release("Super");
    client.request(window, |t| t.unset_fullscreen());
    pila.wait("snapped again", |s| geometry_in(s, "a") == snapped);
    assert_eq!(pila.window("a")["snapped"], "left");
}

#[test]
fn resizing_a_snapped_window_forgets_the_snap() {
    let (mut pila, _client, _, _) = one_window(Decorations::Server);
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 640
    });
    pila.combo("Super+Ctrl+Left");
    let state = pila.wait("narrower", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 600
    });
    assert!(window_in(&state, "a").unwrap()["snapped"].is_null());
}

// --- Windows that act like GTK 4's: a client-side shadow, dragged by their own
// title bar (`WindowBuilder::gtk_drag`: past the threshold, unset fullscreen,
// then move) ---------------------------------------------------------------------

fn gtk_window() -> (
    TestPila,
    Client,
    common::client::Window,
    (i64, i64, i64, i64),
) {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client
        .window("a")
        .size(400, 300)
        .decorations(Decorations::Client)
        .csd_shadow(20)
        .gtk_drag()
        .create();
    pila.wait_focus("a");
    let geometry = pila.geometry("a");
    (pila, client, window, geometry)
}

/// Press on the header at `(x, y)` and drag by `(dx, dy)` in small steps, as
/// a hand does; the window's geometry after the release.
fn header_drag(
    pila: &mut TestPila,
    client: &Client,
    at: (i64, i64),
    by: (f64, f64),
) -> (i64, i64, i64, i64) {
    pila.move_to(at.0 as f64, at.1 as f64);
    client.wait("the pointer on a", |s| {
        s.pointer_name.as_deref() == Some("a")
    });
    pila.press("left");
    client.wait_pressed();
    for i in 1..=20 {
        pila.move_to(
            at.0 as f64 + by.0 * i as f64 / 20.0,
            at.1 as f64 + by.1 * i as f64 / 20.0,
        );
        if i == 4 {
            // Past GTK's threshold: its move request starts the grab.
            pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
        }
    }
    pila.release("left");
    let state = pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
    geometry_in(&state, "a")
}

#[test]
fn a_gtk_window_dragged_by_its_header_follows_the_pointer_exactly() {
    let (mut pila, client, _, (x, y, w, h)) = gtk_window();
    let moved = header_drag(&mut pila, &client, (x + 100, y + 10), (100.0, 60.0));
    assert_eq!(moved, (x + 100, y + 60, w, h));
    let state = pila.state();
    let a = window_in(&state, "a").unwrap();
    assert_eq!(
        (a["maximized"].clone(), a["fullscreen"].clone()),
        (false.into(), false.into())
    );
}

#[test]
fn a_click_on_a_gtk_header_moves_nothing() {
    let (mut pila, client, _, before) = gtk_window();
    pila.move_to((before.0 + 100) as f64, (before.1 + 10) as f64);
    client.wait("the pointer on a", |s| {
        s.pointer_name.as_deref() == Some("a")
    });
    pila.click("left");
    pila.stays("where it was", std::time::Duration::from_millis(300), |s| {
        geometry_in(s, "a") == before
    });
}

/// A maximized or snapped GTK window dragged by its header comes back to its
/// size under the pointer, which stays on its header.
#[test]
fn a_filled_gtk_window_dragged_by_its_header_comes_back_under_the_pointer() {
    for (combo, what) in [("Super+m", "maximized"), ("Super+Left", "snapped")] {
        let (mut pila, client, _, (_, _, w, h)) = gtk_window();
        pila.combo(combo);
        let filled = pila.wait(what, |s| {
            let a = window_in(s, "a").unwrap();
            a["geometry"]["w"] != w && (a["maximized"] == true || !a["snapped"].is_null())
        });
        let (fx, fy, fw, _) = geometry_in(&filled, "a");
        let at = (fx + fw / 2, fy + 10);
        header_drag(&mut pila, &client, at, (40.0, 120.0));
        // The client draws its old size once more before the new one.
        let state = pila.wait(&format!("{what}: back to its size"), |s| {
            let g = geometry_in(s, "a");
            (g.2, g.3) == (w, h)
        });
        let (x, y, rw, rh) = geometry_in(&state, "a");
        let (px, py) = (at.0 + 40, at.1 + 120);
        assert!(
            (x..x + rw).contains(&px) && (y..y + common::client::GTK_HEADER as i64).contains(&py),
            "{what}: the pointer ({px}, {py}) is off the header of {:?}",
            (x, y, rw, rh)
        );
        let state = pila.state();
        let a = window_in(&state, "a").unwrap();
        assert_eq!(a["maximized"], false, "{what}");
        assert!(a["snapped"].is_null(), "{what}");
    }
}

/// Escape during a move puts the window back where it was, as on other
/// desktops, and drops a snap preview; the rest of the drag, until the
/// button is let go, moves nothing. The app never sees the Escape.
#[test]
fn escape_puts_a_moved_window_back() {
    let (mut pila, client, _, (x, y, w, h)) = one_window(Decorations::Server);
    pila.move_to((x + 20) as f64, (y - BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to(0.0, 300.0);
    pila.wait("a preview", |s| !s["snap_preview"].is_null());
    pila.key("Escape");
    pila.wait("back, without a preview", |s| {
        geometry_in(s, "a") == (x, y, w, h) && s["snap_preview"].is_null()
    });
    pila.move_by(60.0, 40.0);
    pila.stays("still back", std::time::Duration::from_millis(200), |s| {
        geometry_in(s, "a") == (x, y, w, h)
    });
    pila.release("left");
    let state = pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
    let a = window_in(&state, "a").unwrap();
    assert_eq!(rect(&a["geometry"]), (x, y, w, h));
    assert_eq!(a["snapped"], Value::Null);
    client.roundtrip();
    assert!(client.keys().is_empty());
    assert!(client.buttons().is_empty());
}

/// A maximized window a drag restored is maximized again by Escape, and
/// keeps the size and place it had to go back to.
#[test]
fn escape_maximizes_again_a_window_dragged_out_of_maximized() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.click_at((x + w - BUTTON - BUTTON / 2) as f64, (y - BAR / 2) as f64);
    pila.wait("maximized", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == true && a["geometry"]["w"] == 1280
    });
    client.wait_configure(window, "maximized", |c| c.has(states::MAXIMIZED));
    pila.move_to(300.0, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(0.0, 150.0);
    pila.wait("restored by the drag", |s| {
        window_in(s, "a").unwrap()["maximized"] == false
    });
    pila.key("Escape");
    pila.wait("maximized again", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == true && a["geometry"]["w"] == 1280
    });
    pila.release("left");
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
    client.wait_configure(window, "maximized again", |c| c.has(states::MAXIMIZED));
    // Its restore button brings back the size and place it had.
    pila.settle();
    client.roundtrip();
    pila.click_at((1280 - BUTTON - BUTTON / 2) as f64, (BAR / 2) as f64);
    pila.wait("restored", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == false && rect(&a["geometry"]) == (x, y, w, h)
    });
}

/// Escape before the drag of a maximized window has gone far enough to
/// restore it changes nothing: it stays maximized, at its place, after
/// the pointer moves on and the button is let go.
#[test]
fn escape_before_a_maximized_window_is_dragged_out_changes_nothing() {
    let (mut pila, client, window, _) = one_window(Decorations::Server);
    pila.combo("Super+Up");
    pila.wait("maximized", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == true && a["geometry"]["w"] == 1280
    });
    client.wait_configure(window, "maximized", |c| c.has(states::MAXIMIZED));
    let maximized = pila.geometry("a");
    pila.move_to(300.0, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(3.0, 2.0);
    pila.key("Escape");
    pila.move_by(0.0, 150.0);
    pila.stays(
        "still maximized",
        std::time::Duration::from_millis(200),
        |s| {
            let a = window_in(s, "a").unwrap();
            a["maximized"] == true && rect(&a["geometry"]) == maximized
        },
    );
    pila.release("left");
    let state = pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
    let a = window_in(&state, "a").unwrap();
    assert_eq!(a["maximized"], true);
    assert_eq!(rect(&a["geometry"]), maximized);
}

/// A window that opened maximized has no size of its own to go back to: a
/// drag restores it to one Pila picks, and Escape maximizes it again.
#[test]
fn escape_maximizes_again_a_window_that_opened_maximized() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).maximized().create();
    pila.wait("maximized", |s| {
        window_in(s, "a").is_some_and(|a| a["maximized"] == true && a["geometry"]["w"] == 1280)
    });
    client.wait_configure(window, "maximized", |c| c.has(states::MAXIMIZED));
    pila.settle();
    client.roundtrip();
    let maximized = pila.geometry("a");
    pila.move_to(300.0, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(0.0, 150.0);
    pila.wait("restored by the drag", |s| {
        window_in(s, "a").unwrap()["maximized"] == false
    });
    pila.key("Escape");
    pila.wait("maximized again", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == true && rect(&a["geometry"]) == maximized
    });
    pila.release("left");
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
    client.wait_configure(window, "maximized again", |c| c.has(states::MAXIMIZED));
}

/// A move an app asks for on the press keeps the pointer with the app
/// while it moves less than a whole pixel: the app gets that motion, the
/// window stays. Past it, the window moves.
#[test]
fn a_client_move_keeps_the_pointer_until_it_moves_a_whole_pixel() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Client);
    pila.move_to((x + 100) as f64, (y + 10) as f64);
    pila.press("left");
    client.wait_pressed();
    let serial = client.last_serial();
    let seat = client.seat();
    client.request(window, |t| t._move(&seat, serial));
    client.roundtrip();
    pila.settle();
    client.clear_events();
    pila.move_by(0.4, 0.0);
    client.wait("the motion", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, common::client::Ev::Motion { x, .. } if *x > 100.0 && *x < 101.0))
    });
    let state = pila.settle();
    assert_eq!(state["pointer"]["focus"], "a");
    assert_eq!(geometry_in(&state, "a"), (x, y, w, h));
    pila.move_by(29.6, 20.0);
    pila.wait("moved", |s| geometry_in(s, "a") == (x + 30, y + 20, w, h));
    pila.release("left");
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
}

/// Escape during a resize gives the window back its size and place; the
/// rest of the drag resizes nothing.
#[test]
fn escape_puts_a_resized_window_back() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    // The left edge, so the window moves as well as grows.
    pila.move_to((x - 3) as f64, (y + h / 2) as f64);
    pila.press("left");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(-50.0, 0.0);
    client.wait_configure(window, "wider", |c| c.size == (450, 300));
    pila.wait("resized", |s| geometry_in(s, "a") == (x - 50, y, w + 50, h));
    pila.key("Escape");
    client.wait_configure(window, "its size again", |c| c.size == (400, 300));
    pila.wait("back", |s| geometry_in(s, "a") == (x, y, w, h));
    pila.move_by(-30.0, 0.0);
    pila.release("left");
    let last = client.wait_configure(window, "resize over", |c| !c.has(states::RESIZING));
    assert_eq!(last.size, (400, 300));
    client.roundtrip();
    let state = pila.settle();
    assert_eq!(geometry_in(&state, "a"), (x, y, w, h));
    assert!(client.keys().is_empty());
}

/// A click on a snapped window's edge resizes nothing: it stays snapped.
/// Resized, it isn't, until Escape gives it back its half; snapping that
/// side again still gives back its size and place from before.
#[test]
fn a_snapped_window_stays_so_until_its_resized_and_again_after_escape() {
    let (mut pila, client, window, floating) = one_window(Decorations::Server);
    // On the right, so the edge dragged moves the window too.
    let half = (640, BAR, 640, 800 - BAR);
    pila.combo("Super+Right");
    let snapped = |s: &Value| window_in(s, "a").unwrap()["snapped"] == "right";
    pila.wait("snapped", |s| snapped(s) && geometry_in(s, "a") == half);
    client.wait_configure(window, "tiled", |c| c.has(states::TILED_RIGHT));
    pila.move_to(637.0, 400.0);
    pila.press("left");
    pila.wait("a resize", |s| s["pointer"]["grab"] == "resize");
    // Along the edge: no size to change.
    pila.move_by(0.0, 5.0);
    pila.release("left");
    pila.wait("the click over", |s| s["pointer"]["grabbed"] == false);
    client.roundtrip();
    let state = pila.settle();
    assert!(snapped(&state), "a click unsnapped it");
    assert_eq!(geometry_in(&state, "a"), half);
    assert!(client.last_configure(window).has(states::TILED_RIGHT));

    pila.press("left");
    pila.wait("a resize", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(-60.0, 0.0);
    pila.wait("resized, no longer snapped", |s| {
        !snapped(s) && geometry_in(s, "a") == (580, BAR, 700, 800 - BAR)
    });
    pila.key("Escape");
    pila.wait("snapped again", |s| {
        snapped(s) && geometry_in(s, "a") == half
    });
    pila.move_by(-30.0, 0.0);
    pila.release("left");
    client.wait_configure(window, "tiled again, the resize over", |c| {
        !c.has(states::RESIZING) && c.has(states::TILED_RIGHT) && c.size == (640, 800 - BAR as i32)
    });
    client.roundtrip();
    assert_eq!(geometry_in(&pila.settle(), "a"), half);
    pila.combo("Super+Right");
    pila.wait("where it was", |s| geometry_in(s, "a") == floating);
}

/// A snapped window whose edge is held, taken off its half by its key: the
/// size and place it had before the snap, whatever the pointer does next.
/// Dragged and given up with Escape first, the same.
#[test]
fn a_window_unsnapped_while_its_edge_is_held_keeps_the_size_it_goes_back_to() {
    for (what, moves, dragged_first) in [
        ("released still", false, false),
        ("moved", true, false),
        ("after escape", false, true),
    ] {
        let (mut pila, client, window, floating) = one_window(Decorations::Server);
        pila.combo("Super+Right");
        let snapped = |s: &Value| window_in(s, "a").unwrap()["snapped"] == "right";
        pila.wait("snapped", snapped);
        client.wait_configure(window, "tiled", |c| c.has(states::TILED_RIGHT));
        client.roundtrip();
        // The left edge, which moves the window as it resizes.
        pila.move_to(637.0, 400.0);
        pila.press("left");
        pila.wait("a resize", |s| s["pointer"]["grab"] == "resize");
        if dragged_first {
            pila.move_by(-60.0, 0.0);
            pila.wait("no longer snapped", |s| !snapped(s));
            pila.key("Escape");
            pila.wait("snapped again", snapped);
        }
        pila.combo("Super+Right");
        pila.wait("where it was", |s| {
            !snapped(s) && geometry_in(s, "a") == floating
        });
        client.roundtrip();
        if moves {
            pila.move_by(-3.0, 0.0);
        }
        pila.release("left");
        pila.wait("the grab over", |s| s["pointer"]["grabbed"] == false);
        client.wait_configure(window, "no resize", |c| !c.has(states::RESIZING));
        client.roundtrip();
        assert_eq!(geometry_in(&pila.settle(), "a"), floating, "{what}");
    }
}

/// A window dragged to the left edge and snapped there by its key: the
/// release doesn't take it off its half (it snapped it "again", which does).
#[test]
fn a_window_snapped_by_key_at_the_edge_stays_snapped_as_its_dropped() {
    let (mut pila, _client, _window, (x, y, ..)) = one_window(Decorations::Server);
    pila.move_to((x + 50) as f64, (y - BAR / 2) as f64);
    pila.press("left");
    pila.move_to(0.0, 400.0);
    pila.wait("a preview", |s| !s["snap_preview"].is_null());
    pila.combo("Super+Left");
    let snapped = |s: &Value| window_in(s, "a").unwrap()["snapped"] == "left";
    pila.wait("snapped", snapped);
    pila.release("left");
    pila.wait("dropped", |s| s["pointer"]["grabbed"] == false);
    assert!(snapped(&pila.settle()), "the drop unsnapped it");
    // Its size is the client's to commit, which settling doesn't wait for.
    pila.wait("its half", |s| {
        snapped(s) && geometry_in(s, "a") == (0, BAR, 640, 800 - BAR)
    });
}

/// A snapped window a drag took off its half is snapped again by Escape,
/// and snapping that side again still gives back its size and place from
/// before the snap.
#[test]
fn escape_snaps_again_a_window_dragged_off_its_half() {
    let (mut pila, client, window, (x, y, w, h)) = one_window(Decorations::Server);
    pila.combo("Super+Left");
    pila.wait("snapped left", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && a["geometry"]["w"] == 640
    });
    client.wait_configure(window, "tiled", |c| c.has(states::TILED_LEFT));
    pila.move_to(300.0, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(100.0, 150.0);
    pila.wait("off its half", |s| {
        window_in(s, "a").unwrap()["snapped"].is_null()
    });
    pila.key("Escape");
    pila.wait("snapped again", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && rect(&a["geometry"]) == (0, BAR, 640, 800 - BAR)
    });
    pila.release("left");
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
    pila.settle();
    client.roundtrip();
    pila.combo("Super+Left");
    pila.wait("back as before the snap", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"].is_null() && rect(&a["geometry"]) == (x, y, w, h)
    });
}

/// A window on A (1280x800, left) of two outputs, B (1024x768) to its right.
fn one_window_on_a_of_two() -> (TestPila, Client, common::client::Window) {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    let window = client
        .window("a")
        .size(400, 300)
        .decorations(Decorations::Server)
        .create();
    pila.wait_focus("a");
    (pila, client, window)
}

/// Dragged by its title bar to an output's edge, a window snaps on the
/// output the pointer is on, whichever its body is mostly on: below B's
/// bottom edge it's on no output, and was snapped on A, the first; at A's
/// right edge, grabbed near its left end, it's mostly on B, and was snapped
/// to B's right half.
#[test]
fn a_window_dragged_to_an_edge_snaps_on_the_pointers_output() {
    for (grab_x, to, preview, side, geometry) in [
        (
            100,
            (1800.0, 767.0),
            (1280, 384, 1024, 384),
            "bottom",
            (1280, 384 + BAR, 1024, 384 - BAR),
        ),
        (
            20,
            (1279.0, 400.0),
            (640, 0, 640, 800),
            "right",
            (640, BAR, 640, 800 - BAR),
        ),
    ] {
        let (mut pila, _client, _window) = one_window_on_a_of_two();
        let (x, y, _, _) = pila.geometry("a");
        pila.move_to((x + grab_x) as f64, (y - BAR / 2) as f64);
        pila.press("left");
        pila.move_by(20.0, 0.0);
        pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
        pila.move_to(to.0, to.1);
        let state = pila.wait("a preview", |s| !s["snap_preview"].is_null());
        assert_eq!(rect(&state["snap_preview"]), preview, "at {to:?}");
        pila.release("left");
        pila.wait(&format!("snapped {side} at {geometry:?}"), |s| {
            let a = window_in(s, "a").unwrap();
            a["snapped"] == side && rect(&a["geometry"]) == geometry
        });
    }
}

/// At the edge two outputs share nothing stops the pointer, so a window
/// snaps there from further away than at an outer edge, on the pointer's
/// side of it; dropped past that, it floats.
#[test]
fn a_window_dropped_near_the_edge_between_two_outputs_snaps() {
    for (x, preview, side) in [
        (1260.0, (640, 0, 640, 800), "right"),
        (1300.0, (1280, 0, 512, 768), "left"),
    ] {
        let (mut pila, _client, _window) = one_window_on_a_of_two();
        let (left, top, _, _) = pila.geometry("a");
        pila.move_to((left + 100) as f64, (top - BAR / 2) as f64);
        pila.press("left");
        pila.move_by(20.0, 0.0);
        pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
        pila.move_to(x, 400.0);
        let state = pila.wait("a preview", |s| !s["snap_preview"].is_null());
        assert_eq!(rect(&state["snap_preview"]), preview, "at {x}");
        pila.move_to(1340.0, 400.0);
        pila.wait("no preview", |s| s["snap_preview"].is_null());
        pila.move_to(x, 400.0);
        pila.wait("the preview again", |s| !s["snap_preview"].is_null());
        pila.release("left");
        let (px, py, pw, ph) = preview;
        pila.wait(&format!("snapped {side}"), |s| {
            let a = window_in(s, "a").unwrap();
            a["snapped"] == side && rect(&a["geometry"]) == (px, py + BAR, pw, ph - BAR)
        });
    }
}

/// Escape after a maximized window was dragged out of maximized onto the
/// other output maximizes it again on the output it was on, not the one the
/// drag took it to.
#[test]
fn escape_maximizes_again_on_the_output_it_was_on() {
    let (mut pila, client, window) = one_window_on_a_of_two();
    pila.combo("Super+Up");
    pila.wait("maximized on A", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == true && a["geometry"]["w"] == 1280
    });
    client.wait_configure(window, "maximized", |c| c.has(states::MAXIMIZED));
    pila.move_to(300.0, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(0.0, 150.0);
    pila.wait("restored by the drag", |s| {
        window_in(s, "a").unwrap()["maximized"] == false
    });
    pila.move_to(1280.0 + 500.0, 300.0);
    pila.wait("on B", |s| {
        window_in(s, "a").unwrap()["geometry"]["x"]
            .as_i64()
            .unwrap()
            >= 1280
    });
    pila.key("Escape");
    pila.wait("maximized again on A", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == true && rect(&a["geometry"]).0 == 0 && a["geometry"]["w"] == 1280
    });
    pila.release("left");
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
}

/// The same for a snapped window: Escape snaps it again on its own output.
#[test]
fn escape_snaps_again_on_the_output_it_was_on() {
    let (mut pila, client, window) = one_window_on_a_of_two();
    pila.combo("Super+Left");
    pila.wait("snapped left on A", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && a["geometry"]["w"] == 640
    });
    client.wait_configure(window, "tiled", |c| c.has(states::TILED_LEFT));
    pila.move_to(300.0, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(100.0, 150.0);
    pila.wait("off its half", |s| {
        window_in(s, "a").unwrap()["snapped"].is_null()
    });
    pila.move_to(1280.0 + 500.0, 300.0);
    pila.wait("on B", |s| {
        window_in(s, "a").unwrap()["geometry"]["x"]
            .as_i64()
            .unwrap()
            >= 1280
    });
    pila.key("Escape");
    pila.wait("snapped again on A", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && rect(&a["geometry"]) == (0, BAR, 640, 800 - BAR)
    });
    pila.release("left");
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
}

/// A window floated on A, drag-snapped onto B, then dragged off its half on
/// B and cancelled with Escape: returns snapped on B, not on A where it
/// floated before.
#[test]
fn escape_snaps_again_on_the_output_it_was_snapped_on_not_where_it_floated() {
    let (mut pila, client, window) = one_window_on_a_of_two();
    let (x, y, w, ..) = pila.geometry("a");
    // Grab near the right edge of the window on A and drag the pointer to B's
    // left edge so it snaps left on B while its pre-snap geometry is still
    // mostly on A.
    pila.move_to((x + w - 10) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to(1281.0, 400.0);
    pila.wait("snap preview on B", |s| s["snap_preview"].is_object());
    pila.release("left");
    pila.key_release("Super");
    pila.wait("snapped left on B", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && rect(&a["geometry"]) == (1280, BAR, 512, 768 - BAR)
    });
    client.wait_configure(window, "tiled", |c| c.has(states::TILED_LEFT));

    // Drag it off its half on B and press Escape.
    pila.move_to((1280 + 250) as f64, (BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(50.0, 150.0);
    pila.wait("off its half", |s| {
        window_in(s, "a").unwrap()["snapped"].is_null()
    });
    pila.key("Escape");
    pila.wait("snapped again on B", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && rect(&a["geometry"]) == (1280, BAR, 512, 768 - BAR)
    });
    pila.release("left");
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
}
