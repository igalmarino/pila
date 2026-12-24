//! Window lifecycle, placement, focus and stacking, title bar buttons,
//! scrolling.

mod common;

use common::client::{states, Decorations, Ev, KdeDefaultMode, KdeMode, Window};
use common::*;
use wayland_protocols::xdg::dialog::v1::client::xdg_wm_dialog_v1::XdgWmDialogV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;

#[test]
fn a_window_opens_centered_below_its_title_bar() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    // (1280 - 400) / 2; (800 - 300 - 28) / 2 + 28.
    assert_eq!(rect(&w["geometry"]), (440, 264, 400, 300));
    assert_eq!(w["ssd"], true);
    assert_eq!(w["title_bar"], true);
    assert_eq!(w["title"], "a");
    assert_eq!(w["workspace"], 1);
    assert_eq!(w["output"], "HEADLESS-1");
}

#[test]
fn a_client_side_decorated_window_has_no_bar() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client
        .window("csd")
        .size(400, 300)
        .decorations(Decorations::Client)
        .create();
    let w = pila.wait_window("csd");
    assert_eq!(w["ssd"], false);
    assert_eq!(w["title_bar"], false);
    assert_eq!(rect(&w["geometry"]), (440, 250, 400, 300));
}

#[test]
fn a_window_asking_for_client_side_gets_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client
        .window("ask-csd")
        .decorations(Decorations::AskClient)
        .create();
    let w = pila.wait_window("ask-csd");
    assert_eq!(w["title_bar"], false);
    client.wait("the decoration mode", |s| {
        s.windows[window.0].server_side.is_some()
    });
    assert_eq!(client.with_window(window, |w| w.server_side), Some(false));
}

/// A window that asked for client-side decorations and then unsets the mode
/// leaves the choice to Pila, which draws its title bar again.
#[test]
fn unsetting_the_decoration_mode_gets_server_side() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client
        .window("a")
        .decorations(Decorations::AskClient)
        .create();
    pila.wait_window("a");
    client.wait("client side", |s| {
        s.windows[window.0].server_side == Some(false)
    });
    client.with_window(window, |w| {
        w.decoration
            .as_ref()
            .expect("a decoration object")
            .unset_mode();
    });
    client.flush();
    client.wait("server side", |s| {
        s.windows[window.0].server_side == Some(true)
    });
    pila.wait("Pila's title bar", |s| {
        window_in(s, "a").is_some_and(|w| w["title_bar"] == true && w["ssd"] == true)
    });
}

/// GTK knows no other protocol than KDE's, and asks before its surface is a
/// toplevel (GTK 4). It draws no title bar once told server-side is the
/// default, so the one that asks for it gets Pila's.
#[test]
fn a_window_asking_through_kdes_protocol_gets_what_it_asks() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let bar = |s: &Value, app_id: &str, bar: bool| {
        window_in(s, app_id).is_some_and(|w| w["title_bar"] == bar && w["ssd"] == bar)
    };
    client
        .window("own")
        .decorations(Decorations::Kde(KdeMode::Client))
        .create();
    pila.wait("no title bar", |s| bar(s, "own", false));
    client
        .window("none")
        .decorations(Decorations::Kde(KdeMode::None))
        .create();
    pila.wait("no title bar", |s| bar(s, "none", false));
    let a = client
        .window("a")
        .decorations(Decorations::Kde(KdeMode::Server))
        .create();
    pila.wait("Pila's title bar", |s| bar(s, "a", true));
    assert_eq!(
        client.lock().kde_default_mode,
        Some(KdeDefaultMode::Server),
        "GTK reads the default before its first window"
    );
    // The room it's told it has is the room under the bar.
    let room = client.with_window(a, |w| w.bounds);
    assert_eq!(
        room.map(|(w, h)| (w, i64::from(h))),
        Some((1280, 800 - BAR))
    );

    // Asking again on a window open (GTK 3, once its toplevel exists).
    let ask = |mode| {
        client.with_window(a, |w| {
            let decoration = w.kde_decoration.as_ref().expect("KDE's decoration object");
            decoration.request_mode(mode);
        });
        client.flush();
    };
    ask(KdeMode::Client);
    pila.wait("no title bar any more", |s| bar(s, "a", false));
    ask(KdeMode::Server);
    pila.wait("Pila's title bar again", |s| bar(s, "a", true));
    // The base mode, then each one asked for.
    let answered = [
        KdeMode::Server,
        KdeMode::Server,
        KdeMode::Client,
        KdeMode::Server,
    ];
    client.wait("an answer to each", |s| {
        s.windows[a.0].kde_modes == answered
    });
}

/// The mode asked for through KDE's protocol outlives an unmap, as its object
/// does; once that is released, the window that maps again draws its own.
#[test]
fn kdes_decoration_mode_lasts_as_long_as_its_object() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .decorations(Decorations::Kde(KdeMode::Server))
        .create();
    let mapped = |s: &Value, bar: bool| window_in(s, "a").is_some_and(|w| w["title_bar"] == bar);
    pila.wait("Pila's title bar", |s| mapped(s, true));
    client.set_auto_draw(a, false);
    client.unmap(a);
    pila.wait("a gone", |s| window_in(s, "a").is_none());
    client.remap(a);
    pila.wait("Pila's title bar again", |s| mapped(s, true));

    let decoration = client.with_window(a, |w| w.kde_decoration.take());
    decoration.expect("KDE's decoration object").release();
    client.flush();
    client.unmap(a);
    pila.wait("a gone", |s| window_in(s, "a").is_none());
    client.remap(a);
    pila.wait("its own title bar", |s| mapped(s, false));
}

/// An app may ask of, or release, KDE's decoration object after the surface
/// it was for is gone (GTK 4 never releases it).
#[test]
fn kdes_decoration_object_may_outlive_its_surface() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .decorations(Decorations::Kde(KdeMode::Server))
        .create();
    pila.wait_window("a");
    client.destroy(a);
    pila.wait("a gone", |s| window_in(s, "a").is_none());
    let decoration = client.with_window(a, |w| w.kde_decoration.take());
    let decoration = decoration.expect("KDE's decoration object");
    decoration.request_mode(KdeMode::Client);
    decoration.release();
    client.flush();
    client.window("b").create();
    pila.wait_window("b");
}

#[test]
fn server_side_decorations_are_confirmed() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("ssd").create();
    pila.wait_window("ssd");
    client.wait("the decoration mode", |s| {
        s.windows[window.0].server_side.is_some()
    });
    assert_eq!(client.with_window(window, |w| w.server_side), Some(true));
}

#[test]
fn windows_on_the_same_spot_cascade() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_window("a");
    client.window("b").size(400, 300).create();
    let b = pila.wait_window("b");
    assert_eq!(rect(&b["geometry"]), (472, 296, 400, 300));
    client.window("c").size(400, 300).create();
    let c = pila.wait_window("c");
    assert_eq!(rect(&c["geometry"]), (504, 328, 400, 300));
}

#[test]
fn a_window_opens_on_the_output_under_the_pointer() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let state = pila.state();
    assert_eq!(rect(&state["outputs"][1]["geometry"]), (1280, 0, 1024, 768));
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    let w = pila.wait_window("b");
    // 1280 + (1024 - 400) / 2; (768 - 328) / 2 + 28.
    assert_eq!(rect(&w["geometry"]), (1592, 248, 400, 300));
    assert_eq!(w["output"], "B");
}

#[test]
fn a_window_larger_than_the_output_starts_at_its_top_left() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("big").size(1500, 1000).create();
    let w = pila.wait_window("big");
    assert_eq!(rect(&w["geometry"]), (0, BAR, 1500, 1000));
}

#[test]
fn a_new_window_takes_focus_and_goes_on_top() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    client.window("b").create();
    let state = pila.wait_focus("b");
    assert_eq!(stacking(&state), vec!["a", "b"]);
    client.wait_configure(a, "a deactivated", |c| !c.has(states::ACTIVATED));
}

#[test]
fn clicking_a_window_focuses_and_raises_it_and_the_click_reaches_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_window("a");
    client.window("b").size(400, 300).create();
    pila.wait_focus("b");
    client.clear_events();
    // a is at (440, 264), b at (472, 296): (450, 270) is only a.
    pila.click_at(450.0, 270.0);
    let state = pila.wait_focus("a");
    assert_eq!(stacking(&state), vec!["b", "a"]);
    client.wait("the click", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
    assert_eq!(client.buttons(), vec![(0x110, true), (0x110, false)]);
    client.wait_configure(a, "a activated", |c| c.has(states::ACTIVATED));
}

/// Each group of pointer events (an enter, a motion, a button) ends with a
/// `wl_pointer.frame`, which clients wait for before acting on them.
#[test]
fn pointer_events_end_with_a_frame() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    let state = pila.wait_focus("a");
    let (x, y, ..) = geometry_in(&state, "a");
    let frames = |client: &Client| client.lock().pointer_frames;
    for step in 0..3 {
        let before = frames(&client);
        match step {
            0 => pila.move_to((x + 10) as f64, (y + 10) as f64),
            1 => pila.move_by(5.0, 5.0),
            _ => pila.click("left"),
        }
        client.wait("a frame", |s| s.pointer_frames > before);
    }
}

#[test]
fn clicking_the_background_clears_focus() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    pila.click_at(5.0, 790.0);
    pila.wait("no focus", |s| s["focused"].is_null());
    client.wait_configure(a, "a deactivated", |c| !c.has(states::ACTIVATED));
}

#[test]
fn the_pointer_enters_the_window_under_it_at_surface_coordinates() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_window("a");
    pila.move_to(450.0, 274.0);
    client.wait("pointer enter", |s| {
        s.events.iter().any(|e| {
            matches!(
                e,
                Ev::PointerEnter {
                    window: Some(0),
                    ..
                }
            )
        })
    });
    let last_position = client
        .events()
        .iter()
        .rev()
        .find_map(|e| match e {
            Ev::PointerEnter { x, y, .. } | Ev::Motion { x, y } => Some((*x, *y)),
            _ => None,
        })
        .unwrap();
    assert_eq!(last_position, (10.0, 10.0));
    let state = pila.state();
    assert_eq!(state["pointer"]["focus"], "a");
    pila.move_to(5.0, 5.0);
    client.wait("pointer leave", |s| {
        s.events.last() == Some(&Ev::PointerLeave(Some(0)))
    });
}

#[test]
fn closing_the_focused_window_focuses_the_one_used_before() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_window("a");
    let b = client.window("b").create();
    pila.wait_focus("b");
    client.destroy(b);
    pila.wait("b gone", |s| window_in(s, "b").is_none());
    pila.wait_focus("a");
}

#[test]
fn a_window_unmapped_by_its_client_leaves_and_maps_again() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_window("a");
    client.set_auto_draw(a, false);
    client.unmap(a);
    pila.wait("a unmapped", |s| {
        window_in(s, "a").is_none() && s["unmapped"].as_array().unwrap().len() == 1
    });
    // A client maps again with a new initial commit, then a buffer.
    client.remap(a);
    pila.wait_window("a");
    pila.wait_focus("a");
}

/// A window unmapped whose next commit (its new initial one) is answered
/// before the app maps it again: it maps with that configure, as no other
/// comes.
#[test]
fn a_window_maps_again_with_the_configure_its_first_commit_got() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_window("a");
    client.unmap(a);
    pila.wait("a unmapped", |s| window_in(s, "a").is_none());
    client.surface(a).commit();
    client.roundtrip();
    client.remap(a);
    pila.wait_window("a");
    pila.wait_focus("a");
}

#[test]
fn a_dead_client_takes_its_windows_along() {
    let mut pila = TestPila::start();
    let other = pila.client();
    other.window("other").create();
    pila.wait_window("other");
    let mut client = pila.client();
    client.window("a").create();
    client.window("b").create();
    pila.wait_window("b");
    client.disconnect();
    let state = pila.wait("a and b gone", |s| {
        window_in(s, "a").is_none() && window_in(s, "b").is_none()
    });
    assert_eq!(state["focused"], "other");
}

#[test]
fn the_title_bar_close_button_asks_the_window_to_close() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, width, _) = rect(&w["geometry"]);
    pila.click_at((x + width - BUTTON / 2) as f64, (y - BAR / 2) as f64);
    client.wait("close request", |s| s.windows[a.0].close_requested);
}

#[test]
fn the_title_bar_maximize_button_toggles_maximized() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, width, _) = rect(&w["geometry"]);
    pila.click_at(
        (x + width - BUTTON - BUTTON / 2) as f64,
        (y - BAR / 2) as f64,
    );
    let w = pila.wait("maximized", |s| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == true && w["geometry"]["w"] == 1280
    });
    let w = window_in(&w, "a").unwrap();
    // The whole output below the bar.
    assert_eq!(rect(&w["geometry"]), (0, BAR, 1280, 800 - BAR));
    client.wait_configure(a, "maximized configure", |c| {
        c.has(states::MAXIMIZED) && c.size == (1280, 772)
    });
    // The button is now at the right end of the output.
    pila.click_at((1280 - BUTTON - BUTTON / 2) as f64, (BAR / 2) as f64);
    let state = pila.wait("restored", |s| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == false && w["geometry"]["w"] == 400
    });
    assert_eq!(geometry_in(&state, "a"), (x, y, 400, 300));
}

#[test]
fn the_title_bar_minimize_button_minimizes() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, width, _) = rect(&w["geometry"]);
    pila.click_at(
        (x + width - 2 * BUTTON - BUTTON / 2) as f64,
        (y - BAR / 2) as f64,
    );
    pila.wait("minimized", |s| {
        let w = window_in(s, "a").unwrap();
        w["minimized"] == true && w["mapped"] == false
    });
}

/// `button-layout` puts the title bar buttons where it says, each doing its
/// job there: close and minimize at the left end, maximize at the right; a
/// reload moves them.
#[test]
fn the_title_bar_buttons_go_where_button_layout_says() {
    let mut pila = TestPila::with_config("button-layout = \"close,minimize:maximize\"\n");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, width, _) = rect(&w["geometry"]);
    let bar_y = (y - BAR / 2) as f64;
    // Maximize, where close is by default.
    pila.click_at((x + width - BUTTON / 2) as f64, bar_y);
    pila.wait("maximized", |s| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == true && w["geometry"]["w"] == 1280
    });
    pila.settle();
    client.roundtrip();
    pila.click_at((1280 - BUTTON / 2) as f64, (BAR / 2) as f64);
    pila.wait("restored", |s| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == false && rect(&w["geometry"]) == (x, y, width, 300)
    });
    pila.settle();
    client.roundtrip();
    // Minimize, second from the left.
    pila.click_at((x + BUTTON + BUTTON / 2) as f64, bar_y);
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    // Close, at the left end.
    let b = client.window("b").size(400, 300).create();
    let w = pila.wait_window("b");
    let (x, y, ..) = rect(&w["geometry"]);
    pila.click_at((x + BUTTON / 2) as f64, (y - BAR / 2) as f64);
    client.wait("close request", |s| s.windows[b.0].close_requested);

    // Only close, at the right end.
    pila.write_config("button-layout = \":close\"\n");
    pila.wait_log("config reloaded");
    let c = client.window("c").size(400, 300).create();
    let w = pila.wait_window("c");
    let (x, y, width, _) = rect(&w["geometry"]);
    // The left end only drags now.
    pila.click_at((x + BUTTON / 2) as f64, (y - BAR / 2) as f64);
    pila.settle();
    client.roundtrip();
    assert!(!client.with_window(c, |w| w.close_requested));
    pila.click_at((x + width - BUTTON / 2) as f64, (y - BAR / 2) as f64);
    client.wait("close request", |s| s.windows[c.0].close_requested);
}

/// A title bar button acts when the left button is let go over it, not when
/// it's pressed: the press only holds it.
#[test]
fn a_title_bar_button_acts_on_release_not_on_press() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, width, _) = rect(&w["geometry"]);
    let bar_y = (y - BAR / 2) as f64;

    // Close.
    pila.move_to((x + width - BUTTON / 2) as f64, bar_y);
    pila.press("left");
    pila.wait("close held", |s| s["pointer"]["grab"] == "button");
    client.roundtrip();
    assert!(!client.with_window(a, |w| w.close_requested));
    pila.release("left");
    client.wait("close request", |s| s.windows[a.0].close_requested);
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);

    // Maximize.
    pila.move_to((x + width - BUTTON - BUTTON / 2) as f64, bar_y);
    pila.press("left");
    let state = pila.wait("maximize held", |s| s["pointer"]["grab"] == "button");
    assert_eq!(window_in(&state, "a").unwrap()["maximized"], false);
    pila.release("left");
    pila.wait("maximized", |s| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == true && w["geometry"]["w"] == 1280
    });
    client.wait_configure(a, "maximized configure", |c| c.has(states::MAXIMIZED));
    pila.click_at((1280 - BUTTON - BUTTON / 2) as f64, (BAR / 2) as f64);
    pila.wait("restored", |s| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == false && rect(&w["geometry"]) == (x, y, 400, 300)
    });

    // Minimize.
    pila.move_to((x + width - 2 * BUTTON - BUTTON / 2) as f64, bar_y);
    pila.press("left");
    let state = pila.wait("minimize held", |s| s["pointer"]["grab"] == "button");
    assert_eq!(window_in(&state, "a").unwrap()["minimized"], false);
    pila.release("left");
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
}

/// Let go off the button it was pressed on, a title bar button does nothing
/// (nor does the bar it's let go on drag the window); back on it, it acts.
#[test]
fn leaving_a_title_bar_button_before_release_cancels_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, width, height) = rect(&w["geometry"]);
    let bar_y = (y - BAR / 2) as f64;
    let close = (x + width - BUTTON / 2) as f64;
    let maximize = (x + width - BUTTON - BUTTON / 2) as f64;

    // Off to the title bar's drag area, and to the maximize button.
    for away in [(x + 20) as f64, maximize] {
        pila.move_to(close, bar_y);
        pila.press("left");
        pila.wait("close held", |s| s["pointer"]["grab"] == "button");
        pila.move_to(away, bar_y);
        pila.release("left");
        let state = pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
        let w = window_in(&state, "a").unwrap();
        assert_eq!(rect(&w["geometry"]), (x, y, width, height));
        assert_eq!(w["maximized"], false);
        client.roundtrip();
        assert!(!client.with_window(a, |w| w.close_requested));
    }

    // Off and back on.
    pila.move_to(maximize, bar_y);
    pila.press("left");
    pila.wait("maximize held", |s| s["pointer"]["grab"] == "button");
    pila.move_to((x + 20) as f64, bar_y);
    pila.move_to(maximize, bar_y);
    pila.release("left");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == true
    });
}

/// Holds the close button of a 400×300 window "a": (pila, client, its
/// window).
fn close_button_held() -> (TestPila, Client, Window) {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, width, _) = rect(&w["geometry"]);
    pila.move_to((x + width - BUTTON / 2) as f64, (y - BAR / 2) as f64);
    pila.press("left");
    pila.wait("close held", |s| s["pointer"]["grab"] == "button");
    (pila, client, a)
}

/// A window closed while one of its title bar buttons is held lets the
/// pointer go at its next motion: no grab is left on a window that's gone.
#[test]
fn a_window_closed_while_its_title_bar_button_is_held_lets_the_pointer_go() {
    let (mut pila, client, a) = close_button_held();
    client.destroy(a);
    pila.wait("gone", |s| window_in(s, "a").is_none());
    pila.move_by(10.0, 10.0);
    pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    pila.release("left");
}

/// A new press of the button holding a title bar button means its release
/// got lost (nested, let go over the host's own title bar): the button is
/// let go without acting, and the release that follows does nothing either.
#[test]
fn a_second_press_of_a_held_title_bar_button_cancels_it() {
    let (mut pila, client, a) = close_button_held();
    pila.press("left");
    pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    pila.release("left");
    pila.settle();
    client.roundtrip();
    assert!(
        !client.with_window(a, |w| w.close_requested),
        "a lost release closes nothing"
    );
}

/// Another button clicked while a title bar button is held changes
/// nothing: the button stays held, no window menu opens, and letting go of
/// the first button over it still acts.
#[test]
fn another_button_clicked_while_a_title_bar_button_is_held_changes_nothing() {
    let (mut pila, client, a) = close_button_held();
    pila.click("right");
    pila.click("middle");
    pila.stays("still held", std::time::Duration::from_millis(200), |s| {
        s["pointer"]["grab"] == "button" && s["window_menu"].is_null()
    });
    client.roundtrip();
    assert!(!client.with_window(a, |w| w.close_requested));
    pila.release("left");
    client.wait("close request", |s| s.windows[a.0].close_requested);
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
}

/// A double click on the title bar maximizes the window and another one
/// restores it, as on other desktops; two clicks too far apart, in place or
/// in time, are two clicks.
#[test]
fn a_double_click_on_the_title_bar_maximizes_and_restores() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, _, _) = rect(&w["geometry"]);
    let (bar_x, bar_y) = ((x + 20) as f64, (y - BAR / 2) as f64);
    let maximized = |s: &serde_json::Value| window_in(s, "a").unwrap()["maximized"] == true;

    pila.click_at(bar_x, bar_y);
    pila.click_at(bar_x, bar_y);
    pila.wait("maximized", |s| {
        maximized(s) && window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    client.wait_configure(a, "maximized configure", |c| c.has(states::MAXIMIZED));
    // Its bar is at the top of the output now.
    pila.click_at(bar_x, (BAR / 2) as f64);
    pila.click_at(bar_x, (BAR / 2) as f64);
    pila.wait("restored", |s| {
        !maximized(s) && geometry_in(s, "a") == (x, y, 400, 300)
    });
    client.wait_configure(a, "restored configure", |c| !c.has(states::MAXIMIZED));
    pila.settle();
    client.roundtrip();

    // Too far apart.
    pila.click_at(bar_x, bar_y);
    pila.click_at(bar_x + 40.0, bar_y);
    pila.stays(
        "not maximized",
        std::time::Duration::from_millis(300),
        |s| !maximized(s),
    );
    // Too slow.
    std::thread::sleep(std::time::Duration::from_millis(600));
    pila.click_at(bar_x, bar_y);
    std::thread::sleep(std::time::Duration::from_millis(600));
    pila.click_at(bar_x, bar_y);
    pila.stays(
        "not maximized",
        std::time::Duration::from_millis(300),
        |s| !maximized(s),
    );
    // The client never saw any of these clicks.
    assert!(client.buttons().is_empty());
}

/// A middle click on a title bar sends the window below the others, as on
/// GNOME, KDE and Xfce. The focused one gives the focus to the window now on
/// top; another one only goes down, the focus staying where it was. Its
/// client never sees the click.
#[test]
fn a_middle_click_on_the_title_bar_lowers_the_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    for app in ["a", "b", "c"] {
        client.window(app).size(400, 300).create();
        pila.wait_window(app);
    }
    let state = pila.wait("c focused", |s| s["focused"] == "c");
    assert_eq!(stacking(&state), ["a", "b", "c"]);
    let bar = |state: &Value, app: &str| {
        let (x, y, _, _) = geometry_in(state, app);
        // The left end, which the windows cascaded over it leave clear.
        ((x + 10) as f64, (y - BAR / 2) as f64)
    };

    let (x, y) = bar(&state, "c");
    pila.move_to(x, y);
    pila.click("middle");
    let state = pila.wait("c lowered, b focused", |s| {
        stacking(s) == ["c", "a", "b"] && s["focused"] == "b"
    });

    // a, under b and not focused.
    let (x, y) = bar(&state, "a");
    pila.move_to(x, y);
    pila.click("middle");
    pila.wait("a lowered", |s| stacking(s) == ["a", "c", "b"]);
    pila.stays(
        "b still focused",
        std::time::Duration::from_millis(200),
        |s| s["focused"] == "b",
    );
    assert!(client.buttons().is_empty());
}

#[test]
fn the_title_bar_drags_the_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, _, _) = rect(&w["geometry"]);
    pila.move_to((x + 20) as f64, (y - 10) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(-100.0, 50.0);
    pila.move_by(-10.0, 0.0);
    pila.release("left");
    let state = pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
    assert_eq!(geometry_in(&state, "a"), (x - 110, y + 50, 400, 300));
    // The client never saw the drag's click.
    assert!(client.buttons().is_empty());
}

#[test]
fn title_and_app_id_changes_show_in_the_state() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").title("first").create();
    pila.wait_window("a");
    client.request(a, |t| t.set_title("second".into()));
    client.surface(a).commit();
    client.flush();
    pila.wait("the new title", |s| {
        window_in(s, "a").unwrap()["title"] == "second"
    });
}

/// Unmapping discards a toplevel's state, decoration mode included, but its
/// decoration object lives on and the client doesn't ask again: mapped again,
/// it keeps the decorations it had, a title bar or none.
#[test]
fn a_window_mapped_again_keeps_its_decorations() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let ssd = client.window("ssd").size(400, 300).create();
    let csd = client
        .window("csd")
        .size(400, 300)
        .decorations(Decorations::Client)
        .create();
    pila.wait_window("ssd");
    pila.wait_window("csd");
    for window in [ssd, csd] {
        client.set_auto_draw(window, false);
        client.unmap(window);
    }
    pila.wait("both unmapped", |s| {
        window_in(s, "ssd").is_none() && window_in(s, "csd").is_none()
    });
    client.remap(ssd);
    client.remap(csd);
    let w = pila.wait_window("ssd");
    assert_eq!(
        (w["ssd"].clone(), w["title_bar"].clone()),
        (true.into(), true.into())
    );
    let w = pila.wait_window("csd");
    assert_eq!(
        (w["ssd"].clone(), w["title_bar"].clone()),
        (false.into(), false.into())
    );
}

#[test]
fn an_unmapped_window_leaves_taskbars_and_comes_back_as_a_new_one() {
    use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1;
    let mut pila = TestPila::start();
    let other = pila.client();
    other.window("other").create();
    pila.wait_focus("other");
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    let taskbar = pila.client();
    let _list: ExtForeignToplevelListV1 = taskbar.bind("ext_foreign_toplevel_list_v1", 1);
    taskbar.wait_logged("ext_toplevel", "AppId { app_id: \"a\" }");
    client.set_auto_draw(a, false);
    client.unmap(a);
    taskbar.wait_logged("ext_toplevel", "Closed");
    // Focus goes back to the other window, and Mod+Tab has nothing to switch to.
    pila.wait_focus("other");
    pila.combo("Super+Tab");
    pila.stays("still other", std::time::Duration::from_millis(100), |s| {
        s["focused"] == "other"
    });
    client.remap(a);
    pila.wait_focus("a");
    taskbar.wait("a second handle", |s| {
        s.log
            .iter()
            .filter(|l| l.tag == "ext_toplevel" && l.event == "AppId { app_id: \"a\" }")
            .count()
            == 2
    });
}

// --- Transient windows (`transients.rs`) ---

/// "parent" and, set on it, "child" (focused, on top).
fn parent_and_child(
    pila: &mut TestPila,
    client: &Client,
) -> (common::client::Window, common::client::Window) {
    let parent = client.window("parent").size(400, 300).create();
    pila.wait_focus("parent");
    let toplevel = client.toplevel(parent);
    let child = client
        .window("child")
        .size(200, 100)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    pila.wait_focus("child");
    (parent, child)
}

#[test]
fn a_child_stays_above_its_parent_when_the_parent_is_focused() {
    let mut pila = TestPila::start();
    let client = pila.client();
    parent_and_child(&mut pila, &client);
    client.window("other").size(100, 100).create();
    let state = pila.wait_focus("other");
    assert_eq!(stacking(&state), vec!["parent", "child", "other"]);
    // Clear of the child (centered on the parent) and of the other window.
    let parent = geometry_in(&state, "parent");
    pila.click_at(parent.0 as f64 + 10.0, parent.1 as f64 + 10.0);
    let state = pila.wait_focus("parent");
    assert_eq!(stacking(&state), vec!["other", "parent", "child"]);
}

#[test]
fn focusing_a_child_brings_its_parent_along() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (parent, child) = parent_and_child(&mut pila, &client);
    client.window("other").size(800, 600).create();
    let state = pila.wait_focus("other");
    assert_eq!(stacking(&state), vec!["parent", "child", "other"]);
    // Mod+Tab goes back to the child, the window used before "other".
    pila.combo("Super+Tab");
    let state = pila.wait_focus("child");
    assert_eq!(stacking(&state), vec!["other", "parent", "child"]);
    client.wait_configure(child, "the child active", |c| c.has(states::ACTIVATED));
    client.wait_configure(parent, "the parent inactive", |c| !c.has(states::ACTIVATED));
}

#[test]
fn siblings_keep_their_order_with_the_focused_one_on_top() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let parent = client.window("parent").size(800, 600).create();
    pila.wait_focus("parent");
    let toplevel = client.toplevel(parent);
    for name in ["first", "second"] {
        client
            .window(name)
            .size(100, 100)
            .before_commit(|t| t.set_parent(Some(&toplevel)))
            .create();
        pila.wait_focus(name);
    }
    pila.combo("Super+Tab");
    let state = pila.wait_focus("first");
    assert_eq!(stacking(&state), vec!["parent", "second", "first"]);
}

#[test]
fn a_parent_set_late_brings_the_child_above_it_without_the_focus() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let child = client.window("child").size(100, 100).create();
    pila.wait_focus("child");
    let parent = client.window("parent").size(400, 300).create();
    let state = pila.wait_focus("parent");
    assert_eq!(stacking(&state), vec!["child", "parent"]);
    let toplevel = client.toplevel(parent);
    client.request(child, |t| t.set_parent(Some(&toplevel)));
    let state = pila.wait("the child on top", |s| stacking(s) == ["parent", "child"]);
    assert_eq!(state["focused"], "parent");
}

/// Move "parent" with Mod+drag, grabbed `grab` pixels in, so its left edge
/// lands at about `to`; its geometry after.
fn drag_parent(pila: &mut TestPila, to: (i64, i64)) -> (i64, i64, i64, i64) {
    let (x, y, ..) = pila.geometry("parent");
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to((to.0 + 50) as f64, (to.1 + 50) as f64);
    pila.release("left");
    pila.key_release("Super");
    let state = pila.wait("moved", |s| s["pointer"]["grabbed"] == false);
    geometry_in(&state, "parent")
}

/// A dialog opens centered over its parent, on the parent's output, not on
/// the pointer's.
#[test]
fn a_dialog_opens_centered_over_its_parent() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    let parent = client.window("parent").size(400, 300).create();
    pila.wait_focus("parent");
    let (px, py, ..) = drag_parent(&mut pila, (1280 + 700, 150));
    assert!(px > 1280, "on B: {px}");
    // The pointer back on A.
    pila.move_to(300.0, 300.0);
    pila.settle();
    let toplevel = client.toplevel(parent);
    client
        .window("child")
        .size(200, 100)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    let state = pila.wait_focus("child");
    let child = geometry_in(&state, "child");
    assert_eq!((child.0, child.1), (px + 100, py + 100), "{state}");
}

/// A dialog over a parent partly off the screen stays inside the output's
/// usable area.
#[test]
fn a_dialog_over_a_parent_off_the_edge_stays_on_the_output() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let parent = client.window("parent").size(400, 300).create();
    pila.wait_focus("parent");
    let (px, py, ..) = drag_parent(&mut pila, (1280 - 120, 800 - 100));
    assert!(px + 400 > 1280 && py + 300 > 800, "partly off: {px},{py}");
    let toplevel = client.toplevel(parent);
    client
        .window("child")
        .size(200, 100)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    let state = pila.wait_focus("child");
    let child = geometry_in(&state, "child");
    assert_eq!(
        (child.0 + child.2, child.1 + child.3),
        (1280, 800),
        "{state}"
    );
}

#[test]
fn moving_a_parent_keeps_its_child_above() {
    let mut pila = TestPila::start();
    let client = pila.client();
    parent_and_child(&mut pila, &client);
    pila.combo("Super+Left");
    let state = pila.wait("snapped", |s| {
        window_in(s, "parent").unwrap()["snapped"] != Value::Null
            || window_in(s, "child").unwrap()["snapped"] != Value::Null
    });
    assert_eq!(stacking(&state), vec!["parent", "child"]);
    // The parent moved, this time, with the child still above it.
    let parent = geometry_in(&state, "parent");
    // At its far end: the child, on top, fills the left half once it takes
    // its new size, which covers the parent's left end.
    pila.click_at((parent.0 + parent.2) as f64 - 5.0, parent.1 as f64 + 5.0);
    pila.wait_focus("parent");
    pila.combo("Super+Right");
    let state = pila.wait("the parent snapped", |s| {
        window_in(s, "parent").unwrap()["snapped"] != Value::Null
    });
    assert_eq!(stacking(&state), vec!["parent", "child"]);
}

#[test]
fn a_family_minimizes_and_comes_back_together() {
    let mut pila = TestPila::start();
    let client = pila.client();
    parent_and_child(&mut pila, &client);
    let state = pila.window("parent");
    let parent = rect(&state["geometry"]);
    pila.click_at(parent.0 as f64 + 10.0, parent.1 as f64 + 10.0);
    pila.wait_focus("parent");
    pila.combo("Super+n");
    let state = pila.wait("both minimized", |s| {
        window_in(s, "parent").unwrap()["minimized"] == true
            && window_in(s, "child").unwrap()["minimized"] == true
    });
    assert!(state["focused"].is_null());
    pila.combo("Super+Tab");
    let state = pila.wait("both back", |s| {
        window_in(s, "parent").unwrap()["minimized"] == false
            && window_in(s, "child").unwrap()["minimized"] == false
    });
    assert_eq!(stacking(&state), vec!["parent", "child"]);
}

#[test]
fn a_child_minimized_alone_stays_minimized_when_its_parent_is_focused() {
    let mut pila = TestPila::start();
    let client = pila.client();
    parent_and_child(&mut pila, &client);
    pila.combo("Super+n");
    let state = pila.wait_focus("parent");
    assert_eq!(window_in(&state, "child").unwrap()["minimized"], true);
    assert_eq!(window_in(&state, "parent").unwrap()["minimized"], false);
}

#[test]
fn a_family_changes_workspace_together() {
    let mut pila = TestPila::start();
    let client = pila.client();
    parent_and_child(&mut pila, &client);
    pila.combo("Super+Shift+2");
    let state = pila.wait("both moved", |s| {
        window_in(s, "parent").unwrap()["workspace"] == 2
            && window_in(s, "child").unwrap()["workspace"] == 2
    });
    assert!(state["focused"].is_null());
    pila.combo("Super+2");
    let state = pila.wait_focus("child");
    assert_eq!(stacking(&state), vec!["parent", "child"]);
}

#[test]
fn a_child_opens_on_its_parents_workspace() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let parent = client.window("parent").create();
    pila.wait_focus("parent");
    pila.combo("Super+Shift+2");
    pila.wait("moved", |s| {
        window_in(s, "parent").unwrap()["workspace"] == 2
    });
    let toplevel = client.toplevel(parent);
    client
        .window("child")
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    let state = pila.wait("the child on workspace 2", |s| {
        window_in(s, "child").is_some_and(|w| w["workspace"] == 2)
    });
    assert_eq!(state["workspace"], 1);
}

#[test]
fn a_child_outlives_its_parent() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (parent, _child) = parent_and_child(&mut pila, &client);
    client.destroy(parent);
    let state = pila.wait("the parent gone", |s| window_in(s, "parent").is_none());
    assert_eq!(state["focused"], "child");
    client.window("other").create();
    let state = pila.wait_focus("other");
    assert_eq!(stacking(&state), vec!["child", "other"]);
}

/// Make `window` a dialog, modal or not.
fn set_dialog(client: &Client, window: common::client::Window, modal: bool) {
    let manager: XdgWmDialogV1 = client.bind("xdg_wm_dialog_v1", 1);
    let dialog = manager.get_xdg_dialog(&client.toplevel(window), &client.qh, "dialog".to_string());
    if modal {
        dialog.set_modal();
    }
    client.flush();
}

/// A corner of the window that a centered child doesn't cover.
fn click_corner_of(pila: &mut TestPila, app_id: &str) {
    let geometry = pila.geometry(app_id);
    pila.click_at(geometry.0 as f64 + 10.0, geometry.1 as f64 + 10.0);
}

#[test]
fn clicking_the_parent_of_a_modal_dialog_focuses_the_dialog() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (_, child) = parent_and_child(&mut pila, &client);
    set_dialog(&client, child, true);
    client.roundtrip();
    client.window("other").size(100, 100).create();
    pila.wait_focus("other");
    click_corner_of(&mut pila, "parent");
    let state = pila.wait_focus("child");
    assert_eq!(stacking(&state), vec!["other", "parent", "child"]);
}

#[test]
fn a_dialog_that_isnt_modal_lets_the_parent_have_the_focus() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (_, child) = parent_and_child(&mut pila, &client);
    set_dialog(&client, child, false);
    client.roundtrip();
    click_corner_of(&mut pila, "parent");
    let state = pila.wait_focus("parent");
    assert_eq!(stacking(&state), vec!["parent", "child"]);
}

#[test]
fn a_dialog_turning_modal_takes_the_focus_from_its_parent() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (_, child) = parent_and_child(&mut pila, &client);
    click_corner_of(&mut pila, "parent");
    pila.wait_focus("parent");
    set_dialog(&client, child, true);
    pila.wait_focus("child");
}

/// Minimizing a modal dialog minimizes its window with it: the window
/// left on screen would take the focus and ignore every key. They come
/// back together, the dialog focused. A dialog that isn't modal goes alone.
#[test]
fn minimizing_a_modal_dialog_minimizes_its_window_too() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("other").size(100, 100).create();
    pila.wait_focus("other");
    let (parent, child) = parent_and_child(&mut pila, &client);
    set_dialog(&client, child, true);
    client.roundtrip();
    pila.combo("Super+n");
    let state = pila.wait("both minimized", |s| {
        window_in(s, "parent").unwrap()["mapped"] == false
            && window_in(s, "child").unwrap()["mapped"] == false
    });
    assert_eq!(state["focused"], "other");
    pila.combo("Super+Tab");
    let state = pila.wait_focus("child");
    assert_eq!(window_in(&state, "parent").unwrap()["mapped"], true);

    let toplevel = client.toplevel(parent);
    let other_child = client
        .window("other_child")
        .size(200, 100)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    set_dialog(&client, other_child, false);
    pila.wait_focus("other_child");
    pila.combo("Super+n");
    let state = pila.wait("the dialog alone minimized", |s| {
        window_in(s, "other_child").unwrap()["mapped"] == false
    });
    assert_eq!(window_in(&state, "parent").unwrap()["mapped"], true);
}

/// A modal dialog opened by a window already minimized is minimized on its
/// own (there's no window to go from), and comes back with its window.
#[test]
fn a_modal_dialog_of_a_minimized_window_can_be_minimized() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let parent = client.window("parent").size(400, 300).create();
    pila.wait_focus("parent");
    pila.combo("Super+n");
    pila.wait("the parent minimized", |s| {
        window_in(s, "parent").unwrap()["mapped"] == false
    });
    let toplevel = client.toplevel(parent);
    let child = client
        .window("child")
        .size(200, 100)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    set_dialog(&client, child, true);
    pila.wait_focus("child");
    client.roundtrip();
    pila.combo("Super+n");
    pila.wait("the dialog minimized", |s| {
        window_in(s, "child").unwrap()["mapped"] == false
    });
    msg_ok(&pila, &["focus", &ipc_id(&pila, "parent")]);
    let state = pila.wait_focus("child");
    for app in ["parent", "child"] {
        assert_eq!(window_in(&state, app).unwrap()["mapped"], true, "{app}");
    }
}

#[test]
fn the_parent_gets_the_focus_again_when_its_modal_dialog_closes() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (_, child) = parent_and_child(&mut pila, &client);
    set_dialog(&client, child, true);
    client.roundtrip();
    client.destroy(child);
    pila.wait_focus("parent");
    client.window("other").size(100, 100).create();
    pila.wait_focus("other");
    click_corner_of(&mut pila, "parent");
    pila.wait_focus("parent");
}

/// A dialog closed gives the focus back to its window, though another one
/// was focused in between (Save As, a look at a terminal, back to confirm).
/// A window that asks to be minimized before it maps (an app started
/// minimized, Qt's `showMinimized()`) opens minimized, and the focused
/// window keeps the focus.
#[test]
fn a_window_minimized_before_it_maps_opens_minimized() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client
        .window("b")
        .before_commit(|t| t.set_minimized())
        .create();
    let state = pila.wait("b mapped minimized", |s| {
        window_in(s, "b").is_some_and(|w| w["minimized"] == true)
    });
    assert_eq!(state["focused"], "a");
    pila.stays(
        "a keeps the focus",
        std::time::Duration::from_millis(300),
        |s| s["focused"] == "a",
    );
}

/// One that asks to start minimized and that a rule opens on another
/// workspace starts minimized too, there: restored, it's on that workspace.
#[test]
fn a_window_minimized_before_it_maps_on_another_workspace_opens_minimized() {
    let mut pila =
        TestPila::with_config("[[window-rule]]\napp-id = \"b\"\nopen-on-workspace = 2\n");
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client
        .window("b")
        .before_commit(|t| t.set_minimized())
        .create();
    pila.wait("b mapped minimized", |s| {
        window_in(s, "b").is_some_and(|w| w["minimized"] == true)
    });
    assert_eq!(pila.state()["workspace"], 1);
    let id = {
        let out = pila.msg(&["--json", "windows"]);
        let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
        answer["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["app_id"] == "b")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(pila.msg(&["focus", &id]).status.success());
    let state = pila.wait_focus("b");
    assert_eq!(state["workspace"], 2);
}

#[test]
fn a_closed_dialog_gives_the_focus_to_its_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (_, child) = parent_and_child(&mut pila, &client);
    let other = pila.client();
    other.window("other").size(100, 100).create();
    pila.wait_focus("other");
    pila.combo("Super+Tab");
    pila.wait("back on the dialog", |s| {
        s["focused"] == "child" && s["switch"].is_null()
    });
    client.destroy(child);
    pila.wait_focus("parent");
    let state = pila.state();
    assert_eq!(stacking(&state).last().map(String::as_str), Some("parent"));
}

/// Another app's dialog set on a window through xdg-foreign (a portal's
/// file chooser: a browser's Save As), whose link the portal ends (its
/// imported object destroyed) before it closes the dialog, still gives the
/// focus back to that window, though another was focused in between.
#[test]
fn a_portal_dialog_closed_gives_the_focus_to_its_window() {
    use wayland_protocols::xdg::foreign::zv2::client::{
        zxdg_exporter_v2::ZxdgExporterV2, zxdg_importer_v2::ZxdgImporterV2,
    };
    let mut pila = TestPila::start();
    let app = pila.client();
    let window = app.window("browser").size(500, 400).create();
    pila.wait_focus("browser");
    let exporter: ZxdgExporterV2 = app.bind("zxdg_exporter_v2", 1);
    let _exported = exporter.export_toplevel(&app.surface(window), &app.qh, "exported".into());
    app.flush();
    app.wait_logged("exported", "Handle");
    let event = app.logged("exported").join(" ");
    let handle = event.split('"').nth(1).unwrap().to_string();

    let portal = pila.client();
    let importer: ZxdgImporterV2 = portal.bind("zxdg_importer_v2", 1);
    let imported = importer.import_toplevel(handle, &portal.qh, "imported".into());
    let dialog = portal.window("chooser").size(200, 100).create();
    pila.wait_focus("chooser");
    imported.set_parent_of(&portal.surface(dialog));
    portal.roundtrip();
    let other = pila.client();
    other.window("terminal").size(100, 100).create();
    pila.wait_focus("terminal");
    pila.combo("Super+Tab");
    pila.wait("back on the dialog", |s| {
        s["focused"] == "chooser" && s["switch"].is_null()
    });

    imported.destroy();
    portal.destroy(dialog);
    pila.wait_focus("browser");
}

/// The wheel and the touchpad scroll the window under the pointer: a wheel
/// notch is 15 px with a `value120` of 120, a touchpad gives pixels only.
#[test]
fn scrolling_reaches_the_window_under_the_pointer() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));
    pila.scroll("wheel", 0.0, 1.0);
    // Both in one wait: `axis_value120` comes before `axis` and the client
    // records them one at a time, so a wait on the first can see it alone.
    client.wait("a wheel notch", |s| {
        s.events.iter().any(|e| {
            matches!(
                e,
                Ev::AxisV120 {
                    horizontal: false,
                    value: 120
                }
            )
        }) && s
            .events
            .iter()
            .any(|e| matches!(e, Ev::Axis { horizontal: false, value } if *value == 15.0))
    });
    pila.scroll("finger", -7.5, 0.0);
    client.wait("a touchpad scroll", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Axis { horizontal: true, value } if *value == -7.5))
    });
    assert!(!client.events().iter().any(|e| matches!(
        e,
        Ev::AxisV120 {
            horizontal: true,
            ..
        }
    )));
}

/// `scroll-factor` scales what reaches the window by how the scroll was
/// made: a wheel's by `[input.mouse]`'s (its `value120` too), fingers' by
/// `[input.touchpad]`'s, a held button's (continuous) by
/// `[input.trackpoint]`'s.
#[test]
fn scroll_factor_scales_each_kind_of_scrolling() {
    let mut pila = TestPila::with_config(
        "[input.mouse]\nscroll-factor = 2.0\n[input.touchpad]\nscroll-factor = 0.5\n\
         [input.trackpoint]\nscroll-factor = 3.0\n",
    );
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));
    pila.scroll("wheel", 0.0, 1.0);
    client.wait("a wheel notch, doubled", |s| {
        s.events.iter().any(|e| {
            matches!(
                e,
                Ev::AxisV120 {
                    horizontal: false,
                    value: 240
                }
            )
        }) && s
            .events
            .iter()
            .any(|e| matches!(e, Ev::Axis { horizontal: false, value } if *value == 30.0))
    });
    pila.scroll("finger", -7.5, 0.0);
    client.wait("a touchpad scroll, halved", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Axis { horizontal: true, value } if *value == -3.75))
    });
    pila.scroll("continuous", 0.0, 2.0);
    client.wait("a trackpoint scroll, tripled", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Axis { horizontal: false, value } if *value == 6.0))
    });
}

/// A window that destroys its decoration object draws its own decorations
/// from its next commit: Pila's title bar goes, and stays gone when it maps
/// again.
#[test]
fn a_window_that_destroys_its_decoration_object_loses_its_title_bar() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    assert_eq!(w["title_bar"], true);
    client.with_window(window, |w| {
        if let Some(decoration) = w.decoration.take() {
            decoration.destroy();
        }
        w.surface.commit();
    });
    client.flush();
    pila.wait("no title bar", |s| {
        window_in(s, "a").is_some_and(|w| w["title_bar"] == false && w["ssd"] == false)
    });
    client.set_auto_draw(window, false);
    client.unmap(window);
    pila.wait("unmapped", |s| window_in(s, "a").is_none());
    client.remap(window);
    let w = pila.wait_window("a");
    assert_eq!(
        (w["ssd"].clone(), w["title_bar"].clone()),
        (false.into(), false.into())
    );
}

/// Lowering the focused window gives the focus to the regular window now on
/// top, not to an always-on-top one above it (a picture-in-picture video the
/// next key would reach); with no regular window left, the always-on-top
/// one takes it rather than none.
#[test]
fn lowering_the_focused_window_skips_always_on_top_ones() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"pip\"\nopen-always-on-top = true\n\
         open-size = [300, 200]\nopen-position = [860, 480]\n",
    );
    let client = pila.client();
    for app in ["pip", "a", "c"] {
        client.window(app).size(400, 300).create();
        pila.wait_window(app);
    }
    let state = pila.wait("c focused", |s| s["focused"] == "c");
    assert_eq!(stacking(&state), ["a", "c", "pip"]);
    let bar = |state: &Value, app: &str| {
        let (x, y, _, _) = geometry_in(state, app);
        ((x + 10) as f64, (y - BAR / 2) as f64)
    };

    let (x, y) = bar(&state, "c");
    pila.move_to(x, y);
    pila.click("middle");
    pila.wait("c lowered, a focused", |s| {
        stacking(s) == ["c", "a", "pip"] && s["focused"] == "a"
    });
    pila.stays(
        "a still focused",
        std::time::Duration::from_millis(200),
        |s| s["focused"] == "a",
    );

    // With only the always-on-top window left, it takes the focus.
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"pip\"\nopen-always-on-top = true\n\
         open-size = [300, 200]\nopen-position = [860, 480]\n",
    );
    let client = pila.client();
    for app in ["pip", "a"] {
        client.window(app).size(400, 300).create();
        pila.wait_window(app);
    }
    let state = pila.wait("a focused", |s| s["focused"] == "a");
    let (x, y) = bar(&state, "a");
    pila.move_to(x, y);
    pila.click("middle");
    pila.wait("a lowered, pip focused", |s| {
        stacking(s) == ["a", "pip"] && s["focused"] == "pip"
    });
}

/// Where the still pointer of the pointer-focus sweeps rests: inside the
/// windows they open, all centered on the output.
const STILL: (f64, f64) = (640.0, 440.0);

/// After `step`, the pointer (not moved) must be in `client_name` (a
/// window's app id or a surface's name, `None` for nothing of `client`'s):
/// `client` was told, with an enter or a leave, and Pila's pointer focus
/// (`pointer.entered`) is `pila_name`.
#[track_caller]
fn pointer_now_in(
    pila: &mut TestPila,
    client: &Client,
    step: &str,
    client_name: Option<&str>,
    pila_name: Option<&str>,
) {
    pila.wait(
        &format!("{step}: Pila's pointer focus on {pila_name:?}"),
        |s| s["pointer"]["entered"].as_str() == pila_name,
    );
    client.wait(
        &format!("{step}: the client told the pointer is in {client_name:?}"),
        |s| s.pointer_name.as_deref() == client_name,
    );
}

/// `pointer_now_in` a window, which is also what's under the pointer.
#[track_caller]
fn pointer_now_in_window(pila: &mut TestPila, client: &Client, step: &str, app_id: Option<&str>) {
    pointer_now_in(pila, client, step, app_id, app_id);
    let state = pila.state();
    assert_eq!(
        state["pointer"]["focus"].as_str(),
        app_id,
        "{step}: what's under the pointer"
    );
}

/// `pila msg <args>`, which must succeed.
#[track_caller]
fn msg_ok(pila: &TestPila, args: &[&str]) {
    let out = pila.msg(args);
    assert!(
        out.status.success(),
        "pila msg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The IPC id of the window with `app_id`.
#[track_caller]
fn ipc_id(pila: &TestPila, app_id: &str) -> String {
    let out = pila.msg(&["--json", "windows"]);
    assert!(out.status.success());
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    answer["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["app_id"] == app_id)
        .unwrap_or_else(|| panic!("no window {app_id} in {answer}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The window with `app_id` covers `STILL` (a sweep's premise).
#[track_caller]
fn covers_still(pila: &mut TestPila, app_id: &str) {
    let (x, y, w, h) = pila.geometry(app_id);
    let (px, py) = (STILL.0 as i64, STILL.1 as i64);
    assert!(
        x <= px && px < x + w && y <= py && py < y + h,
        "{app_id} at {:?} doesn't cover {STILL:?}",
        (x, y, w, h)
    );
}

/// The pointer doesn't move, and what's under it changes, every way a window
/// can come, go, rise or sink there: each time the app is told at once (an
/// enter, a leave) and Pila's pointer focus is what's now on top, or the next
/// click and scroll would go to what was there before.
#[test]
fn the_still_pointer_follows_windows_coming_going_and_rising_under_it() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"quiet\"\nopen-focused = false\n\n\
         [[window-rule]]\napp-id = \"elsewhere\"\nopen-on-workspace = 3\n",
    );
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let b = client.window("b").size(300, 200).create();
    pila.wait_focus("b");
    covers_still(&mut pila, "a");
    covers_still(&mut pila, "b");
    pila.settle();
    client.roundtrip();
    pila.move_to(STILL.0, STILL.1);
    pointer_now_in_window(&mut pila, &client, "the pointer moved onto b", Some("b"));

    // Opened over it, closed.
    let c = client.window("c").size(200, 150).create();
    pila.wait_focus("c");
    covers_still(&mut pila, "c");
    pointer_now_in_window(&mut pila, &client, "a window opened", Some("c"));
    client.destroy(c);
    pointer_now_in_window(&mut pila, &client, "a window closed", Some("b"));

    // Unmapped by its app (a null buffer), mapped again.
    client.set_auto_draw(b, false);
    client.unmap(b);
    pointer_now_in_window(&mut pila, &client, "a window unmapped", Some("a"));
    client.remap(b);
    pila.wait_focus("b");
    covers_still(&mut pila, "b");
    pointer_now_in_window(&mut pila, &client, "a window mapped again", Some("b"));

    // Minimized and restored, raised through IPC.
    let b_id = ipc_id(&pila, "b");
    let a_id = ipc_id(&pila, "a");
    msg_ok(&pila, &["minimize", &b_id]);
    pointer_now_in_window(&mut pila, &client, "a window minimized", Some("a"));
    msg_ok(&pila, &["focus", &b_id]);
    pointer_now_in_window(&mut pila, &client, "a window restored", Some("b"));
    msg_ok(&pila, &["focus", &a_id]);
    pointer_now_in_window(&mut pila, &client, "a window raised by IPC", Some("a"));
    msg_ok(&pila, &["focus", &b_id]);
    pointer_now_in_window(&mut pila, &client, "the other raised by IPC", Some("b"));

    // Workspaces: a window sent away, the workspace switched away and back.
    msg_ok(&pila, &["action", "move-to-workspace", "2"]);
    pointer_now_in_window(
        &mut pila,
        &client,
        "a window sent to workspace 2",
        Some("a"),
    );
    msg_ok(&pila, &["action", "workspace", "2"]);
    pointer_now_in_window(&mut pila, &client, "switched to workspace 2", Some("b"));
    msg_ok(&pila, &["action", "workspace", "3"]);
    pointer_now_in_window(&mut pila, &client, "switched to empty workspace 3", None);
    msg_ok(&pila, &["action", "workspace", "2"]);
    pointer_now_in_window(&mut pila, &client, "back on workspace 2", Some("b"));
    msg_ok(&pila, &["action", "move-to-workspace", "1"]);
    pointer_now_in_window(&mut pila, &client, "the last window sent away", None);
    msg_ok(&pila, &["action", "workspace", "1"]);
    pila.wait_focus("b");
    pointer_now_in_window(&mut pila, &client, "back on workspace 1", Some("b"));

    // Show desktop, and back.
    msg_ok(&pila, &["action", "show-desktop"]);
    pointer_now_in_window(&mut pila, &client, "the desktop shown", None);
    msg_ok(&pila, &["action", "show-desktop"]);
    pointer_now_in_window(&mut pila, &client, "the windows shown again", Some("b"));

    // Always on top, given to the window below (focused, not raised).
    pila.request(json!({ "cmd": "keyboard_focus", "app_id": "a" }));
    pila.wait_focus("a");
    msg_ok(&pila, &["action", "toggle-always-on-top"]);
    pointer_now_in_window(&mut pila, &client, "a window made always on top", Some("a"));
    msg_ok(&pila, &["action", "toggle-always-on-top"]);
    msg_ok(&pila, &["focus", &b_id]);
    pointer_now_in_window(&mut pila, &client, "raised over it again", Some("b"));

    // A window below that becomes a child of the one above rises over it.
    let d = client.window("d").size(100, 80).create();
    pila.wait_focus("d");
    covers_still(&mut pila, "d");
    pointer_now_in_window(&mut pila, &client, "a window opened", Some("d"));
    msg_ok(&pila, &["focus", &b_id]);
    pointer_now_in_window(&mut pila, &client, "raised over the new one", Some("b"));
    let b_toplevel = client.toplevel(b);
    client.request(d, |t| t.set_parent(Some(&b_toplevel)));
    pointer_now_in_window(
        &mut pila,
        &client,
        "a window set on the one above it",
        Some("d"),
    );
    client.destroy(d);
    pointer_now_in_window(&mut pila, &client, "the child closed", Some("b"));

    // Opened unfocused (a rule): on top all the same.
    let quiet = client.window("quiet").size(200, 150).create();
    pila.wait_window("quiet");
    covers_still(&mut pila, "quiet");
    pointer_now_in_window(
        &mut pila,
        &client,
        "a window opened unfocused",
        Some("quiet"),
    );
    client.destroy(quiet);
    pointer_now_in_window(&mut pila, &client, "the unfocused window closed", Some("b"));

    // Opened on another workspace (a rule): nothing changes here.
    client.clear_events();
    client.window("elsewhere").size(200, 150).create();
    pila.wait("elsewhere on workspace 3", |s| {
        window_in(s, "elsewhere").is_some_and(|w| w["workspace"] == 3)
    });
    pila.settle();
    client.roundtrip();
    pointer_now_in_window(&mut pila, &client, "a window opened elsewhere", Some("b"));
    let crossings: Vec<Ev> = client
        .events()
        .into_iter()
        .filter(|e| matches!(e, Ev::PointerEnter { .. } | Ev::PointerLeave(_)))
        .collect();
    assert!(
        crossings.is_empty(),
        "a window opened elsewhere: {crossings:?}"
    );

    // An overlay over the pointer, and gone.
    let (osd, layer) = client.layer_surface(
        "osd",
        &common::protocols::LayerSpec {
            layer: Layer::Overlay,
            size: (200, 100),
            ..Default::default()
        },
        [255, 0, 0, 255],
    );
    client.wait_surface_configured(osd);
    pointer_now_in(
        &mut pila,
        &client,
        "an overlay shown",
        Some("osd"),
        Some("layer:osd"),
    );
    layer.destroy();
    client.wl_surface_of(osd).destroy();
    client.flush();
    pointer_now_in_window(&mut pila, &client, "the overlay gone", Some("b"));

    // The overview, opened and closed.
    msg_ok(&pila, &["action", "overview", "open"]);
    pointer_now_in_window(&mut pila, &client, "the overview opened", None);
    msg_ok(&pila, &["action", "overview", "close"]);
    pointer_now_in_window(&mut pila, &client, "the overview closed", Some("b"));

    // Locked and unlocked.
    let locker = pila.client();
    let lock = locker.lock_session();
    pointer_now_in(
        &mut pila,
        &client,
        "locked, no lock surface yet",
        None,
        None,
    );
    locker.lock_surface(&lock, "HEADLESS-1", [0, 0, 255, 255]);
    pointer_now_in(&mut pila, &client, "locked", None, Some("lock"));
    locker.wait(
        "locked: the locker told the pointer is in its surface",
        |s| s.pointer_name.as_deref() == Some("lock HEADLESS-1"),
    );
    // Unlocking is allowed once the lock is confirmed.
    locker.wait_logged("lock", "Locked");
    lock.unlock_and_destroy();
    locker.flush();
    pointer_now_in_window(&mut pila, &client, "unlocked", Some("b"));

    // Fullscreen over the pointer, and back.
    client.request(a, |t| t.set_fullscreen(None));
    pila.wait("a fullscreen", |s| {
        window_in(s, "a").is_some_and(|w| w["fullscreen"] == true)
    });
    pointer_now_in_window(
        &mut pila,
        &client,
        "the window below made fullscreen",
        Some("a"),
    );
    client.request(a, |t| t.unset_fullscreen());
    msg_ok(&pila, &["focus", &b_id]);
    pointer_now_in_window(&mut pila, &client, "raised over it again", Some("b"));
}

/// Pila's own panels come over a window and go from the keyboard, with the
/// pointer still over it: the app is told each time, and once the panel is
/// gone the next click is the window's.
#[test]
fn the_still_pointer_follows_pilas_panels_over_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(900, 600).create();
    pila.wait_focus("a");
    client.window("b").size(200, 150).create();
    pila.wait_focus("b");
    msg_ok(&pila, &["focus", &ipc_id(&pila, "a")]);
    pila.wait_focus("a");
    covers_still(&mut pila, "a");
    pila.move_to(STILL.0, STILL.1);
    pointer_now_in_window(&mut pila, &client, "the pointer moved onto a", Some("a"));

    for (action, shown) in [
        ("confirm-quit", "/quit_dialog/shown/output"),
        ("show-shortcuts", "/shortcuts_view/rect"),
    ] {
        msg_ok(&pila, &["action", action]);
        pila.wait(&format!("{action} shown"), |s| {
            s.pointer(shown).is_some_and(|v| !v.is_null())
        });
        pointer_now_in_window(&mut pila, &client, &format!("{action} opened"), None);
        pila.key("Escape");
        pila.wait(&format!("{action} closed"), |s| {
            s.pointer(shown).is_none_or(Value::is_null)
        });
        pointer_now_in_window(&mut pila, &client, &format!("{action} closed"), Some("a"));
        client.clear_events();
        pila.click("left");
        client.wait("the click in the window", |s| {
            s.events
                .iter()
                .any(|e| matches!(e, Ev::Button { pressed: true, .. }))
        });
        client.roundtrip();
    }

    // The window switcher, cancelled: no window is raised.
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait("the switcher shown", |s| {
        s["switcher_view"]["shown"] == true
    });
    pointer_now_in_window(&mut pila, &client, "the switcher shown", None);
    pila.key("Escape");
    pila.key_release("Super");
    pointer_now_in_window(&mut pila, &client, "the switch cancelled", Some("a"));
    client.destroy(a);
}

/// The pointer doesn't move (or only within a grab that hides it from the
/// apps), and what's under it changes with Pila's own title bars, menus and
/// the outputs: each time the app is told at once and Pila's pointer focus
/// is what's now under the pointer.
#[test]
fn the_still_pointer_follows_menus_drags_title_bars_and_outputs_under_it() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        config: "workspaces = 3\n".into(),
        ..Options::default()
    });
    let client = pila.client();
    pila.move_to(100.0, 100.0);
    let w = client.window("w").size(400, 300).create();
    pila.wait_focus("w");
    covers_still(&mut pila, "w");
    pila.settle();
    client.roundtrip();
    pointer_now_in_window(
        &mut pila,
        &client,
        "a window opened away from the pointer",
        None,
    );

    // Fullscreen grows it under the pointer, unfullscreen shrinks it away.
    client.request(w, |t| t.set_fullscreen(None));
    pointer_now_in_window(&mut pila, &client, "a window made fullscreen", Some("w"));
    client.request(w, |t| t.unset_fullscreen());
    pointer_now_in_window(&mut pila, &client, "the window back from fullscreen", None);

    // A menu's grab ended by its app hiding the menu: back in the window.
    pila.move_to(STILL.0, STILL.1);
    pointer_now_in_window(&mut pila, &client, "the pointer moved onto w", Some("w"));
    pila.click("left");
    client.roundtrip();
    let (x, y, ..) = pila.geometry("w");
    let at = (
        STILL.0 as i32 - x as i32 - 10,
        STILL.1 as i32 - y as i32 - 10,
    );
    let placement = common::protocols::Placement {
        anchor_rect: (at.0, at.1, 1, 1),
        ..Default::default()
    };
    let (menu, popup) = client.popup("menu", Ok(w), &placement, true, [255, 0, 0, 255]);
    client.wait_surface_configured(menu);
    pila.wait("the menu's grab", |s| s["pointer"]["grab"] == "popup");
    pila.settle();
    client.roundtrip();
    pila.move_by(1.0, 0.0);
    pointer_now_in(
        &mut pila,
        &client,
        "over the menu",
        Some("menu"),
        Some("popup:w"),
    );
    client.hide_popup_keeping_surface(menu, &popup);
    pila.wait("the menu's grab over", |s| s["pointer"]["grabbed"] == false);
    pointer_now_in_window(&mut pila, &client, "the menu hidden by its app", Some("w"));

    // A drag started in the window leaves it at once.
    client.clear_events();
    pila.press("left");
    client.wait_pressed();
    let source = client.data_source("drag", "dragged text");
    client.start_drag(&source, w, None);
    pointer_now_in(&mut pila, &client, "a drag started", None, None);
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
    pointer_now_in_window(&mut pila, &client, "the drag dropped", Some("w"));

    // The window menu closed by a right press elsewhere, which counts.
    let (x, y, ..) = pila.geometry("w");
    pila.move_to(x as f64 + 60.0, y as f64 - 14.0);
    pointer_now_in_window(&mut pila, &client, "on the title bar", None);
    pila.click("right");
    pila.wait("the window menu", |s| !s["window_menu"].is_null());
    pila.move_to(STILL.0, STILL.1);
    client.clear_events();
    pila.click("right");
    pila.wait("the window menu closed", |s| s["window_menu"].is_null());
    pointer_now_in_window(&mut pila, &client, "the window menu closed", Some("w"));
    client.wait("the right press after the enter", |s| {
        s.events
            .iter()
            .skip_while(|e| !matches!(e, Ev::PointerEnter { .. }))
            .any(|e| {
                matches!(
                    e,
                    Ev::Button {
                        button: 0x111,
                        pressed: true,
                        ..
                    }
                )
            })
    });

    // The title bar removed under the pointer, over a window below.
    let low = client.window("low").size(600, 500).create();
    pila.wait_focus("low");
    msg_ok(&pila, &["focus", &ipc_id(&pila, "w")]);
    pila.wait_focus("w");
    pila.move_to(x as f64 + 60.0, y as f64 - 14.0);
    pointer_now_in_window(&mut pila, &client, "on the title bar over low", None);
    client.with_window(w, |w| {
        if let Some(decoration) = w.decoration.take() {
            decoration.destroy();
        }
        w.surface.commit();
    });
    client.flush();
    pila.wait("no title bar", |s| {
        window_in(s, "w").is_some_and(|w| w["title_bar"] == false)
    });
    pointer_now_in_window(&mut pila, &client, "the title bar removed", Some("low"));
    client.destroy(low);
    pointer_now_in_window(&mut pila, &client, "the window below closed", None);

    // Sent to the other output, away from the pointer.
    pila.move_to(STILL.0, STILL.1);
    pointer_now_in_window(&mut pila, &client, "back over w", Some("w"));
    msg_ok(&pila, &["action", "move-to-output", "next"]);
    pila.wait("w on B", |s| {
        window_in(s, "w").is_some_and(|w| w["output"] == "B")
    });
    pointer_now_in_window(
        &mut pila,
        &client,
        "the window sent to another output",
        None,
    );

    // Its output unplugged under the pointer: the pointer and the window
    // come to the other one.
    pila.move_to(STILL.0 + 1280.0, STILL.1);
    pointer_now_in_window(&mut pila, &client, "over w on B", Some("w"));
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("w on A", |s| {
        window_in(s, "w").is_some_and(|w| w["output"] == "A")
    });
    pointer_now_in_window(
        &mut pila,
        &client,
        "the output under the pointer unplugged",
        Some("w"),
    );
    pila.request(json!({ "cmd": "output_add", "spec": "B:1280x800" }));
    pila.wait("w back on B", |s| {
        window_in(s, "w").is_some_and(|w| w["output"] == "B")
    });
    pointer_now_in_window(
        &mut pila,
        &client,
        "the window back on the output plugged again",
        None,
    );

    // A workspace removed: its windows come onto the last one, shown.
    client.window("far").size(400, 300).create();
    pila.wait_focus("far");
    pointer_now_in_window(&mut pila, &client, "a window opened", Some("far"));
    msg_ok(&pila, &["action", "move-to-workspace", "3"]);
    msg_ok(&pila, &["action", "workspace", "2"]);
    pointer_now_in_window(&mut pila, &client, "on workspace 2", None);
    pila.write_config("workspaces = 2\n");
    msg_ok(&pila, &["action", "reload-config"]);
    pila.wait("2 workspaces", |s| s["workspaces"] == 2);
    pointer_now_in_window(&mut pila, &client, "its workspace removed", Some("far"));

    // Locked with the pointer on the other output, which has no window:
    // unplugged, the pointer comes onto the lock surface left.
    pila.move_to(STILL.0 + 1280.0, STILL.1);
    pointer_now_in_window(&mut pila, &client, "on B, over no window", None);
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "A", [0, 0, 255, 255]);
    locker.lock_surface(&lock, "B", [0, 0, 255, 255]);
    locker.wait_logged("lock", "Locked");
    pointer_now_in(
        &mut pila,
        &locker,
        "locked on B",
        Some("lock B"),
        Some("lock"),
    );
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pointer_now_in(
        &mut pila,
        &locker,
        "the output under the pointer unplugged while locked",
        Some("lock A"),
        Some("lock"),
    );
    lock.unlock_and_destroy();
    locker.flush();
    pointer_now_in_window(&mut pila, &client, "unlocked on A", Some("far"));
}
