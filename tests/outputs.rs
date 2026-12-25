//! Outputs: plugging and unplugging, where windows go, wlr-output-management
//! (heads, modes, applying and testing configurations), output power and
//! gamma.

mod common;

use std::time::Duration;

use common::client::Ev;
use common::*;
use wayland_client::{protocol::wl_output::Transform, Proxy};
use wayland_protocols_wlr::{
    gamma_control::v1::client::zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1,
    output_management::v1::client::{
        zwlr_output_configuration_head_v1::{
            Error as ConfigHeadError, ZwlrOutputConfigurationHeadV1,
        },
        zwlr_output_configuration_v1::{Error as ConfigurationError, ZwlrOutputConfigurationV1},
        zwlr_output_head_v1::{AdaptiveSyncState, ZwlrOutputHeadV1},
        zwlr_output_manager_v1::ZwlrOutputManagerV1,
        zwlr_output_mode_v1::ZwlrOutputModeV1,
    },
    output_power_management::v1::client::{
        zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, zwlr_output_power_v1::Mode,
    },
};

fn two_outputs() -> TestPila {
    TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    })
}

// --- Unplugging during a grab -------------------------------------------------

/// Two outputs, the pointer on B and a 400x300 window `a` there, focused:
/// it and its geometry.
fn a_window_on_b(
    pila: &mut TestPila,
    client: &Client,
) -> (common::client::Window, (i64, i64, i64, i64)) {
    pila.move_to(1500.0, 300.0);
    let window = client.window("a").size(400, 300).create();
    let state = pila.wait_focus("a");
    let a = window_in(&state, "a").unwrap();
    assert_eq!(a["output"], "B");
    (window, rect(&a["geometry"]))
}

/// After B is gone mid-grab and the input that held it let go: no grab is
/// left, the window is whole on A, and a click reaches it.
fn all_on_a_and_clicks_work(pila: &mut TestPila, client: &Client) {
    pila.wait("the grab over", |s| {
        s["pointer"]["grabbed"] == false && s["keyboard_grabbed"] == false
    });
    let state = pila.wait("a on A", |s| window_in(s, "a").unwrap()["output"] == "A");
    let (x, y, w, h) = geometry_in(&state, "a");
    assert!(
        x >= 0 && y >= 0 && x + w <= 1280 && y + h <= 800,
        "a whole on A: {:?}",
        (x, y, w, h)
    );
    pila.settle();
    client.roundtrip();
    let before = client.buttons().len();
    pila.click_at((x + w / 2) as f64, (y + h / 2) as f64);
    client.wait("the click", |s| {
        s.events
            .iter()
            .filter(|e| matches!(e, Ev::Button { .. }))
            .count()
            > before
    });
}

/// A window moved with Mod+drag when its output is unplugged: the move
/// goes on, on A, and ends with the button.
#[test]
fn unplugging_the_output_of_a_window_being_moved() {
    let mut pila = two_outputs();
    let client = pila.client();
    let (_, (x, y, ..)) = a_window_on_b(&mut pila, &client);
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move", |s| s["pointer"]["grab"] == "move");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("B gone", |s| s["outputs"].as_array().unwrap().len() == 1);
    pila.move_by(-20.0, 10.0);
    pila.move_by(-20.0, 10.0);
    pila.release("left");
    pila.key_release("Super");
    all_on_a_and_clicks_work(&mut pila, &client);
}

/// A window resized by its edge when its output is unplugged: the pointer
/// jumps to A, which isn't a drag (the window took it for one and grew a
/// thousand pixels wide); the resize ends at the size it had.
#[test]
fn unplugging_the_output_of_a_window_being_resized() {
    let mut pila = two_outputs();
    let client = pila.client();
    let (_, (x, y, _, h)) = a_window_on_b(&mut pila, &client);
    pila.move_to((x - 3) as f64, (y + h / 2) as f64);
    pila.wait("a resize cursor", |s| s["pointer"]["cursor"] == "w-resize");
    pila.press("left");
    pila.wait("a resize", |s| s["pointer"]["grab"] == "resize");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("B gone", |s| s["outputs"].as_array().unwrap().len() == 1);
    pila.move_by(-30.0, 0.0);
    pila.move_by(-30.0, 0.0);
    pila.release("left");
    all_on_a_and_clicks_work(&mut pila, &client);
    let (.., w, h) = pila.geometry("a");
    assert_eq!((w, h), (400, 300), "the size it had");
}

/// Both monitors go and come back (powered off, a dock pulled), in either
/// order: a window the first left on the second goes back to the first, not
/// to the one it was on in between.
#[test]
fn windows_go_back_to_their_own_monitor_when_two_went() {
    for (gone, back) in [
        (["A", "B"], ["A:1280x800", "B:1024x768"]),
        (["A", "B"], ["B:1024x768", "A:1280x800"]),
        (["B", "A"], ["A:1280x800", "B:1024x768"]),
        (["B", "A"], ["B:1024x768", "A:1280x800"]),
    ] {
        let what = format!("{gone:?} gone, {back:?} back");
        let mut pila = two_outputs();
        let client = pila.client();
        // The pointer on the other output: windows go there.
        pila.move_to(300.0, 300.0);
        client.window("on-a").size(400, 300).create();
        pila.wait_focus("on-a");
        pila.move_to(1500.0, 300.0);
        client.window("on-b").size(300, 200).create();
        pila.wait_focus("on-b");
        pila.settle();
        let was = pila.state();
        assert_eq!(window_in(&was, "on-a").unwrap()["output"], "A");
        assert_eq!(window_in(&was, "on-b").unwrap()["output"], "B");
        for name in gone {
            pila.request(json!({ "cmd": "output_remove", "name": name }));
            pila.wait("it gone", |s| {
                !s["outputs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|o| o["name"] == name)
            });
            pila.settle();
        }
        for spec in back {
            pila.request(json!({ "cmd": "output_add", "spec": spec }));
            pila.settle();
        }
        let now = pila.wait(&what, |s| s["outputs"].as_array().unwrap().len() == 2);
        // Their places may be the other way around: relative to each.
        let place = |state: &Value, app: &str| {
            let window = window_in(state, app).unwrap();
            let output = state["outputs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["name"] == window["output"])
                .unwrap()
                .clone();
            let (x, y, w, h) = rect(&window["geometry"]);
            let (ox, oy, ..) = rect(&output["geometry"]);
            (output["name"].to_string(), (x - ox, y - oy, w, h))
        };
        for app in ["on-a", "on-b"] {
            assert_eq!(place(&now, app), place(&was, app), "{app}: {what}");
        }
    }
}

/// Those off the screen meanwhile (minimized, on another workspace) go back
/// too: they come back on the monitor they were on.
#[test]
fn windows_off_the_screen_go_back_to_their_own_monitor_when_two_went() {
    for back in [["A:1280x800", "B:1024x768"], ["B:1024x768", "A:1280x800"]] {
        let mut pila = two_outputs();
        let client = pila.client();
        pila.move_to(300.0, 300.0);
        client.window("parked").size(400, 300).create();
        pila.wait_focus("parked");
        client.window("minimized").size(300, 200).create();
        let was = pila.wait_focus("minimized");
        for app in ["parked", "minimized"] {
            assert_eq!(window_in(&was, app).unwrap()["output"], "A");
        }
        pila.combo("Super+n");
        pila.wait_focus("parked");
        pila.combo("Super+Shift+2");
        pila.wait("nothing shown", |s| s["focused"].is_null());
        for (left, name) in [(1, "A"), (0, "B")] {
            pila.request(json!({ "cmd": "output_remove", "name": name }));
            pila.wait("it gone", |s| {
                s["outputs"].as_array().unwrap().len() == left
            });
            pila.settle();
        }
        for spec in back {
            pila.request(json!({ "cmd": "output_add", "spec": spec }));
            pila.settle();
        }
        pila.combo("Super+Tab");
        let state = pila.wait_focus("minimized");
        assert_eq!(
            window_in(&state, "minimized").unwrap()["output"],
            "A",
            "minimized: {back:?}"
        );
        pila.combo("Super+2");
        let state = pila.wait_focus("parked");
        assert_eq!(
            window_in(&state, "parked").unwrap()["output"],
            "A",
            "parked: {back:?}"
        );
    }
}

/// A window whose monitor went, sent on to a third one with its minimized
/// dialog: the monitor back, the dialog stays with its window.
#[test]
fn a_minimized_dialog_sent_to_another_monitor_stays_with_its_window() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800,C:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    pila.move_to(300.0, 300.0);
    let main = client.window("main").size(400, 300).create();
    pila.wait_focus("main");
    let parent = client.toplevel(main);
    client
        .window("dialog")
        .size(200, 150)
        .before_commit(|t| t.set_parent(Some(&parent)))
        .create();
    pila.wait_focus("dialog");
    pila.combo("Super+n");
    pila.wait_focus("main");
    pila.request(json!({ "cmd": "output_remove", "name": "A" }));
    pila.wait("on B", |s| window_in(s, "main").unwrap()["output"] == "B");
    pila.combo("Super+Shift+o");
    pila.wait("on C", |s| window_in(s, "main").unwrap()["output"] == "C");
    pila.request(json!({ "cmd": "output_add", "spec": "A:1280x800" }));
    pila.wait("A back", |s| s["outputs"].as_array().unwrap().len() == 3);
    pila.settle();
    pila.combo("Super+Tab");
    let state = pila.wait_focus("dialog");
    for app in ["main", "dialog"] {
        assert_eq!(window_in(&state, app).unwrap()["output"], "C", "{app}");
    }
}

/// A window on B resized by its edge when A, on its left, is unplugged: the
/// layout moves left with the window and the pointer, which isn't a drag
/// (the window took it for one, a screen's width long); the resize ends at
/// the size it had, the window where it was on B.
#[test]
fn unplugging_another_output_while_a_window_is_resized() {
    for edge in ["w-resize", "e-resize"] {
        let mut pila = two_outputs();
        let client = pila.client();
        let (_, (x, y, w, h)) = a_window_on_b(&mut pila, &client);
        let at = if edge == "w-resize" { x - 3 } else { x + w + 2 };
        pila.move_to(at as f64, (y + h / 2) as f64);
        pila.wait("a resize cursor", |s| s["pointer"]["cursor"] == edge);
        pila.press("left");
        pila.wait("a resize", |s| s["pointer"]["grab"] == "resize");
        pila.request(json!({ "cmd": "output_remove", "name": "A" }));
        pila.wait("A gone", |s| s["outputs"].as_array().unwrap().len() == 1);
        pila.move_by(-30.0, 0.0);
        pila.move_by(-30.0, 0.0);
        pila.release("left");
        pila.wait("the grab over", |s| s["pointer"]["grabbed"] == false);
        pila.settle();
        client.roundtrip();
        pila.settle();
        assert_eq!(pila.geometry("a"), (x - 1280, y, w, h), "{edge}");
    }
}

/// The same for a window moved: Escape after it doesn't put the window back
/// where the layout was.
#[test]
fn unplugging_another_output_while_a_window_is_moved() {
    let mut pila = two_outputs();
    let client = pila.client();
    let (_, (x, y, w, h)) = a_window_on_b(&mut pila, &client);
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.move_by(30.0, 20.0);
    pila.wait("a move", |s| s["pointer"]["grab"] == "move");
    pila.request(json!({ "cmd": "output_remove", "name": "A" }));
    pila.wait("A gone", |s| s["outputs"].as_array().unwrap().len() == 1);
    pila.key("Escape");
    pila.release("left");
    pila.key_release("Super");
    pila.wait("the grab over", |s| s["pointer"]["grabbed"] == false);
    pila.settle();
    assert_eq!(
        pila.geometry("a"),
        (x - 1280 + 30, y + 20, w, h),
        "where it was on B"
    );
}

/// A drag and drop from a window on B when B is unplugged: dropped (on
/// nothing that takes it), the drag is over.
#[test]
fn unplugging_the_output_a_drag_started_on() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    let mut pila = two_outputs();
    let client = pila.client();
    let (window, (x, y, ..)) = a_window_on_b(&mut pila, &client);
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    pila.press("left");
    client.wait_pressed();
    let source = client.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    client.start_drag(&source, window, None);
    client.roundtrip();
    pila.wait("the drag", |s| s["pointer"]["grabbed"] == true);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("B gone", |s| s["outputs"].as_array().unwrap().len() == 1);
    pila.move_by(-40.0, 0.0);
    pila.release("left");
    all_on_a_and_clicks_work(&mut pila, &client);
}

/// A menu with a grab, open on B when B is unplugged: it's gone or
/// dismissed by the next click, and the keyboard is free.
#[test]
fn unplugging_the_output_of_a_menu_with_a_grab() {
    use common::protocols::Placement;
    let mut pila = two_outputs();
    let client = pila.client();
    let (window, (x, y, ..)) = a_window_on_b(&mut pila, &client);
    pila.move_to((x + 20) as f64, (y + 20) as f64);
    pila.press("left");
    client.wait_pressed();
    let (menu, _) = client.popup(
        "menu",
        Ok(window),
        &Placement::default(),
        true,
        [255, 0, 0, 255],
    );
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the menu's grab", |s| s["keyboard_grabbed"] == true);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("B gone", |s| s["outputs"].as_array().unwrap().len() == 1);
    // A click outside the menu (on A, under nothing) dismisses it.
    pila.click_at(5.0, 795.0);
    client.wait_surface_closed(menu);
    all_on_a_and_clicks_work(&mut pila, &client);
}

/// Mod+Tab held, its switcher on B, when B is unplugged: the switch goes on
/// and ends with Mod.
#[test]
fn unplugging_the_output_of_a_window_switch() {
    let mut pila = two_outputs();
    let client = pila.client();
    a_window_on_b(&mut pila, &client);
    client.window("b").size(300, 200).create();
    pila.wait_focus("b");
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait("a switch", |s| s["switch"].is_object());
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("B gone", |s| s["outputs"].as_array().unwrap().len() == 1);
    pila.key("Tab");
    pila.key_release("Super");
    pila.wait("the switch over", |s| s["switch"].is_null());
    all_on_a_and_clicks_work(&mut pila, &client);
}

// --- Laptop lid -------------------------------------------------------------------

fn lid(pila: &mut TestPila, closed: bool) {
    pila.request(json!({ "cmd": "lid", "closed": closed }));
}

fn enabled(state: &Value, name: &str) -> bool {
    state["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == name)
        .unwrap_or_else(|| panic!("no output {name}"))["enabled"]
        == true
}

/// A laptop docked: closing its lid turns its built-in screen off, its
/// windows go to the monitor, and opening it turns the screen back on, its
/// windows on it again.
#[test]
fn closing_the_lid_with_a_monitor_turns_the_built_in_screen_off() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("eDP-1:1280x800,DP-1:1920x1080".into()),
        ..Options::default()
    });
    pila.move_to(300.0, 300.0);
    let app = pila.client();
    app.window("a").create();
    pila.wait_window("a");
    assert_eq!(window_in(&pila.state(), "a").unwrap()["output"], "eDP-1");
    lid(&mut pila, true);
    let state = pila.wait("eDP-1 off", |s| !enabled(s, "eDP-1"));
    assert!(enabled(&state, "DP-1"));
    assert_eq!(window_in(&state, "a").unwrap()["output"], "DP-1");
    lid(&mut pila, false);
    pila.wait("eDP-1 on", |s| enabled(s, "eDP-1") && enabled(s, "DP-1"));
    pila.wait("its window back on it", |s| {
        window_in(s, "a").unwrap()["output"] == "eDP-1"
    });
}

/// A display tool (wdisplays, kanshi) that applies what it's shown while the
/// lid keeps the built-in screen off says that screen is off: that's the
/// lid's, not what was asked for it, so opening the lid brings it back, beside
/// the monitor.
#[test]
fn a_tool_applying_the_outputs_with_the_lid_closed_leaves_the_built_in_screen_to_it() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("eDP-1:1280x800,DP-1:1920x1080".into()),
        ..Options::default()
    });
    lid(&mut pila, true);
    pila.wait("eDP-1 off", |s| !enabled(s, "eDP-1"));
    let (client, manager) = manager(&pila);
    let config = configuration(&client, &manager);
    config.enable_head(&head(&client, "DP-1"), &client.qh, "config_head".into());
    config.disable_head(&head(&client, "eDP-1"));
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    lid(&mut pila, false);
    let state = pila.wait("eDP-1 on", |s| enabled(s, "eDP-1") && enabled(s, "DP-1"));
    let place = |name: &str| {
        let output = state["outputs"].as_array().unwrap().iter();
        rect(&output.clone().find(|o| o["name"] == name).unwrap()["geometry"])
    };
    let (builtin, monitor) = (place("eDP-1"), place("DP-1"));
    assert!(
        builtin.0 >= monitor.0 + monitor.2 || monitor.0 >= builtin.0 + builtin.2,
        "one over the other: {builtin:?} {monitor:?}"
    );
}

/// Undocked, the lid leaves the built-in screen alone (the system suspends
/// or not, as it's set up); a monitor plugged in while it's closed turns the
/// screen off, and unplugged, back on.
#[test]
fn the_lid_turns_the_built_in_screen_off_only_with_a_monitor_on() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("eDP-1:1280x800".into()),
        ..Options::default()
    });
    lid(&mut pila, true);
    pila.stays("eDP-1 on", Duration::from_millis(200), |s| {
        enabled(s, "eDP-1")
    });
    pila.request(json!({ "cmd": "output_add", "spec": "DP-1:1920x1080" }));
    pila.wait("eDP-1 off", |s| !enabled(s, "eDP-1") && enabled(s, "DP-1"));
    pila.request(json!({ "cmd": "output_remove", "name": "DP-1" }));
    pila.wait("eDP-1 back on", |s| enabled(s, "eDP-1"));
}

// --- Plugging and unplugging --------------------------------------------------

#[test]
fn a_new_output_goes_right_of_the_others_and_clients_see_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pila.request(json!({ "cmd": "output_add", "spec": "NEW:800x600@75" }));
    let state = pila.wait("two outputs", |s| {
        s["outputs"].as_array().unwrap().len() == 2
    });
    let new = &state["outputs"][1];
    assert_eq!(rect(&new["geometry"]), (1280, 0, 800, 600));
    assert_eq!(new["mode"]["refresh_mhz"], 75000);
    client.wait("a wl_output global", |s| {
        s.globals
            .iter()
            .filter(|(_, i, _)| i == "wl_output")
            .count()
            == 2
    });
}

#[test]
fn unplugging_an_output_moves_its_windows_and_the_pointer() {
    let mut pila = two_outputs();
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    let w = pila.wait_window("b");
    assert_eq!(w["output"], "B");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    let state = pila.wait("b moved to A", |s| {
        window_in(s, "b").unwrap()["output"] == "A"
    });
    // Centered on A (where the pointer went).
    assert_eq!(geometry_in(&state, "b"), (440, 264, 400, 300));
    let px = state["pointer"]["x"].as_f64().unwrap();
    assert!(px < 1280.0, "the pointer is still off every output: {px}");
}

/// A monitor plugged in again gets back the windows its unplugging moved
/// away, where they were on it, a maximized one maximized on it.
#[test]
fn windows_go_back_to_a_monitor_plugged_in_again() {
    let mut pila = two_outputs();
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    let b = rect(&pila.wait_window("b")["geometry"]);
    client.window("m").size(400, 300).create();
    pila.wait_focus("m");
    pila.combo("Super+m");
    let on_b = (1280, BAR, 1024, 768 - BAR);
    pila.wait("m maximized on B", |s| geometry_in(s, "m") == on_b);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("both on A", |s| {
        window_in(s, "b").unwrap()["output"] == "A" && window_in(s, "m").unwrap()["output"] == "A"
    });
    pila.request(json!({ "cmd": "output_add", "spec": "B:1024x768" }));
    pila.wait("both back on B", |s| {
        geometry_in(s, "b") == b && geometry_in(s, "m") == on_b
    });
    // Restored, the maximized one is on B too.
    pila.combo("Super+m");
    let state = pila.wait("m restored", |s| {
        window_in(s, "m").unwrap()["geometry"]["w"] == 400
    });
    assert_eq!(window_in(&state, "m").unwrap()["output"], "B");
}

/// A window going back to a monitor plugged in again keeps its place in the
/// stack: one raised while it was away stays above it.
#[test]
fn a_window_going_back_to_its_monitor_isnt_raised() {
    let mut pila = two_outputs();
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    pila.wait_window("b");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("b on A", |s| window_in(s, "b").unwrap()["output"] == "A");
    pila.move_to(300.0, 300.0);
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    assert_eq!(stacking(&pila.settle()), ["b", "a"]);
    pila.request(json!({ "cmd": "output_add", "spec": "B:1024x768" }));
    let state = pila.wait("b back on B", |s| {
        window_in(s, "b").unwrap()["output"] == "B"
    });
    assert_eq!(stacking(&state), ["b", "a"]);
}

/// Windows off the screen (minimized, on another workspace) on a monitor
/// unplugged go back to it when it comes again, as those on the screen do:
/// they were left where they were, noted by nothing, and stayed on the
/// monitor that took their place.
#[test]
fn windows_off_the_screen_go_back_to_a_monitor_plugged_in_again() {
    let mut pila = two_outputs();
    pila.move_to(300.0, 300.0);
    let client = pila.client();
    client.window("s").size(400, 300).create();
    pila.wait_focus("s");
    let shown = pila.geometry("s");
    let m = client.window("m").size(300, 200).create();
    pila.wait_focus("m");
    let hidden = pila.geometry("m");
    assert_eq!(pila.window("m")["output"], "A");
    client.request(m, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "m").unwrap()["minimized"] == true
    });
    pila.request(json!({ "cmd": "output_remove", "name": "A" }));
    pila.wait("B alone", |s| s["outputs"].as_array().unwrap().len() == 1);
    pila.request(json!({ "cmd": "output_add", "spec": "A:1280x800" }));
    let state = pila.wait("two outputs", |s| {
        s["outputs"].as_array().unwrap().len() == 2
    });
    let a = state["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "A")
        .map(|o| rect(&o["geometry"]))
        .unwrap();
    let on_a = |(x, y, w, h): (i64, i64, i64, i64)| (a.0 + x, a.1 + y, w, h);
    pila.wait("the shown window back on A", |s| {
        geometry_in(s, "s") == on_a(shown)
    });
    // Where the minimized one comes back when shown: where it was, on A.
    pila.wait("the minimized one back on A", |s| {
        geometry_in(s, "m") == on_a(hidden)
    });
}

/// A window mostly on a monitor that goes, a sliver of it on another, is
/// moved whole onto that one (not left there as a sliver, its title bar's
/// buttons off screen), and goes back when the monitor comes again.
#[test]
fn a_window_mostly_on_a_monitor_that_goes_is_moved_whole() {
    let mut pila = two_outputs();
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    pila.wait_focus("b");
    let (x, y, ..) = pila.geometry("b");
    // Dragged by its title bar until 30 px of it are on A.
    let bar = ((x + 200) as f64, (y - BAR / 2) as f64);
    pila.move_to(bar.0, bar.1);
    pila.press("left");
    pila.move_to(bar.0 - 200.0, bar.1);
    pila.move_to(bar.0 + (1250 - x) as f64, bar.1);
    pila.release("left");
    let state = pila.wait("30 px on A", |s| {
        window_in(s, "b").unwrap()["geometry"]["x"] == 1250
    });
    let placed = geometry_in(&state, "b");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    let state = pila.wait("moved onto A", |s| {
        window_in(s, "b").unwrap()["geometry"]["x"] != 1250
    });
    let (x, _, w, _) = geometry_in(&state, "b");
    assert!(x >= 0 && x + w <= 1280, "{x} {w}");
    pila.request(json!({ "cmd": "output_add", "spec": "B:1024x768" }));
    pila.wait("back where it was", |s| geometry_in(s, "b") == placed);
}

/// A window moved after its monitor went stays where it was put when the
/// monitor comes back.
#[test]
fn a_window_moved_after_its_monitor_went_stays_where_it_was_put() {
    let mut pila = two_outputs();
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    pila.wait_focus("b");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("b on A", |s| window_in(s, "b").unwrap()["output"] == "A");
    pila.combo("Super+Left");
    let snapped = (0, BAR, 640, 800 - BAR);
    pila.wait("b snapped left", |s| geometry_in(s, "b") == snapped);
    pila.request(json!({ "cmd": "output_add", "spec": "B:1024x768" }));
    pila.wait("two outputs", |s| {
        s["outputs"].as_array().unwrap().len() == 2
    });
    pila.stays("b where it was put", Duration::from_millis(300), |s| {
        geometry_in(s, "b") == snapped
    });
}

/// Clients are told an unplugged output's `wl_output` is gone (its global
/// removed: `clients::retire_global`).
#[test]
fn clients_are_told_an_unplugged_output_is_gone() {
    let mut pila = two_outputs();
    let client = pila.client();
    let outputs = |s: &common::client::Shared| {
        s.globals
            .iter()
            .filter(|(_, i, _)| i == "wl_output")
            .count()
    };
    assert_eq!(outputs(&client.lock()), 2);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    client.wait("one wl_output global", |s| outputs(s) == 1);
}

#[test]
fn binding_an_output_as_it_goes_away_doesnt_kill_the_client() {
    use wayland_client::protocol::{wl_output::WlOutput, wl_registry::WlRegistry};
    let mut pila = two_outputs();
    let client = pila.client();
    let (registry, name): (WlRegistry, u32) = {
        let shared = client.lock();
        let name = shared
            .globals
            .iter()
            .rev()
            .find(|(_, interface, _)| interface == "wl_output")
            .map(|(name, _, _)| *name)
            .unwrap();
        (shared.registry.clone().unwrap(), name)
    };
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    // Its `global_remove` was on its way when the client asked for this.
    let _: WlOutput = registry.bind(name, 4, &client.qh, ());
    client.flush();
    client.roundtrip();
    assert_eq!(client.error(), None);
}

#[test]
fn a_maximized_window_on_an_unplugged_output_refits_and_restores_onto_another() {
    let mut pila = two_outputs();
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    pila.wait_focus("b");
    pila.combo("Super+m");
    pila.wait("maximized on B", |s| {
        geometry_in(s, "b") == (1280, BAR, 1024, 768 - BAR)
    });
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("maximized on A", |s| {
        geometry_in(s, "b") == (0, BAR, 1280, 800 - BAR)
    });
    pila.combo("Super+m");
    let state = pila.wait("restored", |s| {
        window_in(s, "b").unwrap()["geometry"]["w"] == 400
    });
    let (x, y, w, h) = geometry_in(&state, "b");
    assert!(
        x >= 0 && x + w <= 1280 && y >= BAR && y + h <= 800,
        "{x},{y} {w}x{h}"
    );
}

#[test]
fn a_window_on_another_workspace_comes_back_onto_a_remaining_output() {
    let mut pila = two_outputs();
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    pila.wait_focus("b");
    pila.combo("Super+Shift+2");
    pila.wait("b on 2", |s| window_in(s, "b").unwrap()["workspace"] == 2);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.combo("Super+2");
    let state = pila.wait_focus("b");
    assert_eq!(window_in(&state, "b").unwrap()["output"], "A");
}

#[test]
fn a_window_belongs_to_the_output_holding_most_of_it() {
    let mut pila = two_outputs();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    // Moved right in 40 px steps until most of it is on B.
    let (x, ..) = pila.geometry("a");
    let steps = (1280 - x - 400 / 2 + 40) / 40;
    for _ in 0..steps {
        pila.combo("Super+Shift+Right");
    }
    let state = pila.wait("moved", |s| {
        window_in(s, "a").unwrap()["geometry"]["x"] == x + 40 * steps
    });
    assert_eq!(window_in(&state, "a").unwrap()["output"], "B");
}

#[test]
fn unplugging_the_last_output_and_plugging_one_back_works() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.request(json!({ "cmd": "output_remove", "name": "HEADLESS-1" }));
    pila.wait("no output", |s| s["outputs"].as_array().unwrap().is_empty());
    pila.request(json!({ "cmd": "output_add", "spec": "OTHER:1024x768" }));
    let state = pila.wait("a back on an output", |s| {
        window_in(s, "a").unwrap()["output"] == "OTHER"
    });
    assert!(pila.alive());
    let _ = state;
}

/// Windows opened while there's no output at all (a lone monitor that
/// dropped off the bus, as some do once off): each comes onto the next
/// output plugged with the size its state gives it, inside it.
#[test]
fn windows_opened_with_no_output_come_onto_the_next_one() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("before").size(400, 300).create();
    pila.wait_focus("before");
    pila.request(json!({ "cmd": "output_remove", "name": "HEADLESS-1" }));
    pila.wait("no output", |s| s["outputs"].as_array().unwrap().is_empty());
    client.window("plain").size(500, 400).create();
    client.window("max").maximized().create();
    client.window("full").fullscreen().create();
    let minimized = client.window("minimized").size(300, 200).create();
    pila.wait("all mapped", |s| {
        ["plain", "max", "full", "minimized"]
            .iter()
            .all(|app| window_in(s, app).is_some())
    });
    client.request(minimized, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "minimized").unwrap()["minimized"] == true
    });
    pila.request(json!({ "cmd": "output_add", "spec": "OTHER:1024x768" }));
    let state = pila.wait("each on OTHER", |s| {
        ["before", "plain", "max", "full"]
            .iter()
            .all(|app| window_in(s, app).unwrap()["output"] == "OTHER")
    });
    let inside = |state: &Value, app: &str| {
        let (x, y, w, h) = geometry_in(state, app);
        assert!(
            x >= 0 && y >= 0 && x + w <= 1024 && y + h <= 768,
            "{app}: {x},{y} {w}x{h}"
        );
        (x, y, w, h)
    };
    inside(&state, "before");
    assert_eq!(inside(&state, "plain").2, 500);
    let state = pila.wait("max and full fill OTHER", |s| {
        geometry_in(s, "max").2 > 900 && geometry_in(s, "full") == (0, 0, 1024, 768)
    });
    inside(&state, "max");
    assert_eq!(window_in(&state, "max").unwrap()["maximized"], true);
    // The minimized one comes back onto it too.
    pila.key_press("Super");
    let mut state = pila.settle();
    while state["focused"] != "minimized" {
        pila.key("Tab");
        state = pila.settle();
        assert!(state["switch"].is_object(), "no switch: {state}");
    }
    pila.key_release("Super");
    let state = pila.wait("minimized back", |s| {
        window_in(s, "minimized").unwrap()["minimized"] == false
    });
    assert_eq!(window_in(&state, "minimized").unwrap()["output"], "OTHER");
    inside(&state, "minimized");
}

// --- wlr-output-management ------------------------------------------------------

fn last_serial(client: &Client) -> u32 {
    serial_in(&client.lock()).expect("a done event")
}

/// The serial of the last `done` (usable inside `Client::wait`, which
/// holds the client's lock).
fn serial_in(s: &common::client::Shared) -> Option<u32> {
    s.logged("zwlr_output_manager_v1")
        .iter()
        .rev()
        .find_map(|e| {
            e.strip_prefix("Done { serial: ")
                .and_then(|r| r.trim_end_matches(" }").parse().ok())
        })
}

fn head(client: &Client, name: &str) -> ZwlrOutputHeadV1 {
    client.object("head", &format!("Name {{ name: \"{name}\" }}"))
}

/// The mode of `head` with this size.
fn mode(client: &Client, head: &ZwlrOutputHeadV1, size: (i32, i32)) -> ZwlrOutputModeV1 {
    let ids: Vec<u32> = client
        .events_of(head)
        .iter()
        .filter(|e| e.starts_with("Mode "))
        .filter_map(|e| {
            let at = e.find("zwlr_output_mode_v1@")? + "zwlr_output_mode_v1@".len();
            e[at..]
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        })
        .collect();
    let text = format!("Size {{ width: {}, height: {} }}", size.0, size.1);
    client
        .objects::<ZwlrOutputModeV1>("mode", &text)
        .into_iter()
        .find(|m| ids.contains(&m.id().protocol_id()))
        .unwrap_or_else(|| panic!("no mode {size:?}"))
}

fn manager(pila: &TestPila) -> (Client, ZwlrOutputManagerV1) {
    let client = pila.client();
    let manager: ZwlrOutputManagerV1 = client.bind("zwlr_output_manager_v1", 4);
    client.wait_logged("zwlr_output_manager_v1", "Done");
    (client, manager)
}

fn configuration(client: &Client, manager: &ZwlrOutputManagerV1) -> ZwlrOutputConfigurationV1 {
    manager.create_configuration(last_serial(client), &client.qh, "config".into())
}

#[test]
fn heads_describe_the_outputs() {
    let pila = two_outputs();
    let (client, _manager) = manager(&pila);
    let b = head(&client, "B");
    let events = client.events_of(&b);
    assert!(
        events.iter().any(|e| e == "Enabled { enabled: 1 }"),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| e == "Position { x: 1280, y: 0 }"),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| e == "Scale { scale: 1.0 }"),
        "{events:?}"
    );
    // Its own mode (1024x768) and the extra one it doesn't already have.
    assert_eq!(events.iter().filter(|e| e.starts_with("Mode ")).count(), 2);
    let a = head(&client, "A");
    assert_eq!(
        client
            .events_of(&a)
            .iter()
            .filter(|e| e.starts_with("Mode "))
            .count(),
        3
    );
    mode(&client, &b, (1024, 768));
    mode(&client, &b, (1920, 1080));
}

#[test]
fn applying_a_configuration_changes_the_outputs() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let b = head(&client, "B");
    let big = mode(&client, &b, (1920, 1080));
    let a = head(&client, "A");
    let config = configuration(&client, &manager);
    let a_config = config.enable_head(&a, &client.qh, "config_head".into());
    a_config.set_scale(2.0);
    let b_config = config.enable_head(&b, &client.qh, "config_head".into());
    b_config.set_mode(&big);
    b_config.set_position(640, 0);
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    let state = pila.wait("the new layout", |s| s["outputs"][1]["mode"]["w"] == 1920);
    assert_eq!(rect(&state["outputs"][0]["geometry"]), (0, 0, 640, 400));
    assert_eq!(rect(&state["outputs"][1]["geometry"]), (640, 0, 1920, 1080));
    // Listeners hear about it, with a new serial.
    client.wait("a new done", |s| {
        s.logged("zwlr_output_manager_v1")
            .iter()
            .filter(|e| e.starts_with("Done"))
            .count()
            >= 2
    });
    assert!(client
        .events_of(&a)
        .iter()
        .any(|e| e == "Scale { scale: 2.0 }"));
}

/// The configuration hears it succeeded before the manager's `done` with the
/// new serial (the protocol's order: a tool waits for one, then the other),
/// and one `done` follows, not one per step of applying it.
#[test]
fn a_configuration_succeeds_before_the_heads_are_done() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let a = head(&client, "A");
    let b = head(&client, "B");
    let config = configuration(&client, &manager);
    config
        .enable_head(&a, &client.qh, "config_head".into())
        .set_scale(2.0);
    config.enable_head(&b, &client.qh, "config_head".into());
    let from = client.lock().log.len();
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    client.wait("a new done", |s| {
        s.log[from..]
            .iter()
            .any(|l| l.tag == "zwlr_output_manager_v1" && l.event.starts_with("Done"))
    });
    pila.settle();
    client.roundtrip();
    let log = client.lock().log[from..]
        .iter()
        .filter(|l| l.tag == "config" || l.tag == "zwlr_output_manager_v1")
        .map(|l| format!("{}: {}", l.tag, l.event))
        .filter(|e| e.contains("Succeeded") || e.contains("Done"))
        .collect::<Vec<_>>();
    assert!(log[0].contains("Succeeded"), "{log:?}");
    assert_eq!(
        log.iter().filter(|e| e.contains("Done")).count(),
        1,
        "{log:?}"
    );
}

/// A display tool placing A left of B at a negative x: the layout is shifted
/// to start at 0,0 (as X's screen does), the heads say where the outputs
/// are now, and a window on B, and the pointer, stay where they were on it.
#[test]
fn a_layout_starting_left_of_the_origin_is_shifted_to_it() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        config: "[[window-rule]]\napp-id = \"b\"\ntitle-bar = false\nopen-position = [100, 100]\n"
            .into(),
        ..Options::default()
    });
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    pila.wait("b on B", |s| {
        window_in(s, "b").is_some_and(|w| rect(&w["geometry"]) == (1380, 100, 400, 300))
    });
    let (tool, manager) = manager(&pila);
    let config = configuration(&tool, &manager);
    let a_config = config.enable_head(&head(&tool, "A"), &tool.qh, "config_head".into());
    a_config.set_position(-1280, 0);
    let b_config = config.enable_head(&head(&tool, "B"), &tool.qh, "config_head".into());
    b_config.set_position(0, 0);
    config.apply();
    tool.flush();
    tool.wait_logged("config", "Succeeded");
    let state = pila.settle();
    assert_eq!(rect(&state["outputs"][0]["geometry"]), (0, 0, 1280, 800));
    assert_eq!(rect(&state["outputs"][1]["geometry"]), (1280, 0, 1280, 800));
    assert_eq!(geometry_in(&state, "b"), (1380, 100, 400, 300));
    assert_eq!(
        (
            state["pointer"]["x"].as_f64(),
            state["pointer"]["y"].as_f64()
        ),
        (Some(1500.0), Some(300.0))
    );
    tool.roundtrip();
    assert_eq!(
        tool.events_of(&head(&tool, "A"))
            .iter()
            .rev()
            .find(|e| e.starts_with("Position")),
        Some(&"Position { x: 0, y: 0 }".to_string())
    );
    assert_eq!(
        tool.events_of(&head(&tool, "B"))
            .iter()
            .rev()
            .find(|e| e.starts_with("Position")),
        Some(&"Position { x: 1280, y: 0 }".to_string())
    );
    // B moved left of A: B at 0, its window and the pointer with it.
    let config = configuration(&tool, &manager);
    let a_config = config.enable_head(&head(&tool, "A"), &tool.qh, "config_head".into());
    a_config.set_position(0, 0);
    let b_config = config.enable_head(&head(&tool, "B"), &tool.qh, "config_head".into());
    b_config.set_position(-1280, 0);
    config.apply();
    tool.flush();
    tool.wait("the second configuration", |s| {
        s.logged("config")
            .iter()
            .filter(|e| e.contains("Succeeded"))
            .count()
            == 2
    });
    let state = pila.settle();
    assert_eq!(rect(&state["outputs"][0]["geometry"]), (1280, 0, 1280, 800));
    assert_eq!(rect(&state["outputs"][1]["geometry"]), (0, 0, 1280, 800));
    assert_eq!(geometry_in(&state, "b"), (100, 100, 400, 300));
    assert_eq!(
        (
            state["pointer"]["x"].as_f64(),
            state["pointer"]["y"].as_f64()
        ),
        (Some(220.0), Some(300.0))
    );
}

/// `wlr-randr --output A --off`, then `--on`: the layout shifts to start at
/// 0,0 while A is off (B alone, at 0), and A, given no place, comes back
/// where it was, left of B, not on top of it (both at 0,0: one showing the
/// other's picture).
#[test]
fn an_output_turned_off_and_on_again_comes_back_where_it_was() {
    let mut pila = two_outputs();
    let (tool, manager) = manager(&pila);
    // As wlr-randr does: every head, only what changed set.
    let config = configuration(&tool, &manager);
    config.disable_head(&head(&tool, "A"));
    config.enable_head(&head(&tool, "B"), &tool.qh, "config_head".into());
    config.apply();
    tool.flush();
    tool.wait_logged("config", "Succeeded");
    let state = pila.wait("A off", |s| !enabled(s, "A"));
    assert_eq!(rect(&output(&state, "B")["geometry"]), (0, 0, 1024, 768));
    let config = configuration(&tool, &manager);
    config.enable_head(&head(&tool, "A"), &tool.qh, "config_head".into());
    config.enable_head(&head(&tool, "B"), &tool.qh, "config_head".into());
    config.apply();
    tool.flush();
    tool.wait("the second configuration", |s| {
        s.logged("config")
            .iter()
            .filter(|e| e.contains("Succeeded"))
            .count()
            == 2
    });
    let state = pila.wait("A on", |s| enabled(s, "A"));
    assert_eq!(rect(&output(&state, "A")["geometry"]), (0, 0, 1280, 800));
    assert_eq!(rect(&output(&state, "B")["geometry"]), (1280, 0, 1024, 768));
}

fn output<'a>(state: &'a Value, name: &str) -> &'a Value {
    state["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == name)
        .unwrap_or_else(|| panic!("no output {name}"))
}

/// Set output `name`'s scale with a display tool (wlr-output-management),
/// every other head kept as it is.
fn set_scale_with_a_tool(pila: &mut TestPila, name: &str, scale: f64) {
    let (client, manager) = manager(pila);
    let config = configuration(&client, &manager);
    let heads: Vec<String> = pila.state()["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["name"].as_str().unwrap().to_string())
        .collect();
    for head_name in heads {
        let head_config =
            config.enable_head(&head(&client, &head_name), &client.qh, "config_head".into());
        if head_name == name {
            head_config.set_scale(scale);
        }
    }
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
}

/// What a display tool sets is kept for the monitors connected then: it
/// comes back when they're connected again, each set of monitors with its
/// own (a dock's monitors and the laptop alone), and after Pila restarts.
#[test]
fn a_display_tools_settings_are_kept_for_each_set_of_monitors() {
    let state_home =
        std::env::temp_dir().join(format!("pila-saved-outputs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state_home);
    let options = || Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        env: vec![("XDG_STATE_HOME".into(), state_home.display().to_string())],
        ..Options::default()
    };
    let mut pila = TestPila::start_with(options());
    set_scale_with_a_tool(&mut pila, "B", 1.5);
    pila.wait("B at 1.5", |s| scale_of(s, "B") == 1.5);
    // Another set: B's scale there is its own.
    pila.request(json!({ "cmd": "output_add", "spec": "C:800x600" }));
    pila.wait("C", |s| s["outputs"].as_array().unwrap().len() == 3);
    set_scale_with_a_tool(&mut pila, "B", 2.0);
    pila.wait("B at 2", |s| scale_of(s, "B") == 2.0);
    pila.request(json!({ "cmd": "output_remove", "name": "C" }));
    pila.wait("B back at 1.5 without C", |s| scale_of(s, "B") == 1.5);
    pila.request(json!({ "cmd": "output_add", "spec": "C:800x600" }));
    pila.wait("B at 2 with C again", |s| scale_of(s, "B") == 2.0);
    let file = state_home.join("pila/outputs.json");
    let started = std::time::Instant::now();
    while !file.exists() {
        assert!(started.elapsed() < TIMEOUT, "nothing saved");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(pila);

    // Pila again, with A and B: B at its scale for them.
    let mut pila = TestPila::start_with(options());
    pila.wait("B at 1.5 after a restart", |s| scale_of(s, "B") == 1.5);
    assert_eq!(scale_of(&pila.state(), "A"), 1.0);
    drop(pila);
    let _ = std::fs::remove_dir_all(&state_home);
}

/// A position far past any desk is refused, not added up until it
/// overflows: the configuration fails and nothing changes.
#[test]
fn a_position_out_of_range_fails_and_changes_nothing() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let config = configuration(&client, &manager);
    config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    let b = config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    b.set_position(i32::MAX - 10, i32::MAX - 10);
    config.apply();
    client.flush();
    client.wait_logged("config", "Failed");
    assert!(pila.alive());
    let state = pila.settle();
    assert_eq!(rect(&state["outputs"][1]["geometry"]), (1280, 0, 1024, 768));
}

#[test]
fn testing_a_configuration_changes_nothing() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let b = head(&client, "B");
    let config = configuration(&client, &manager);
    let b_config = config.enable_head(&b, &client.qh, "config_head".into());
    b_config.set_scale(2.0);
    config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    config.test();
    client.flush();
    client.wait_logged("config", "Succeeded");
    let state = pila.settle();
    assert_eq!(state["outputs"][1]["scale"], 1.0);
}

#[test]
fn bad_configurations_fail() {
    let pila = two_outputs();
    let (client, manager) = manager(&pila);
    // Every head off.
    let config = configuration(&client, &manager);
    config.disable_head(&head(&client, "A"));
    config.disable_head(&head(&client, "B"));
    config.apply();
    client.flush();
    client.wait_logged("config", "Failed");
    // A scale out of range.
    let config = manager.create_configuration(last_serial(&client), &client.qh, "config2".into());
    let a = config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    a.set_scale(20.0);
    config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    config.apply();
    client.flush();
    client.wait_logged("config2", "Failed");
    // A custom mode the output doesn't have.
    let config = manager.create_configuration(last_serial(&client), &client.qh, "config3".into());
    let a = config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    a.set_custom_mode(333, 222, 0);
    config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    config.apply();
    client.flush();
    client.wait_logged("config3", "Failed");
}

#[test]
fn unplugging_an_output_finishes_its_head() {
    let mut pila = two_outputs();
    let (client, _manager) = manager(&pila);
    let b = head(&client, "B");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    client.wait("B's head finished", |s| {
        s.logged("head").iter().any(|e| e == "Finished")
    });
    assert!(client.events_of(&b).iter().any(|e| e == "Finished"));
}

/// A configuration naming a head that's finished (its monitor unplugged),
/// under the serial that followed, configures only the heads there are: the
/// old head's monitor isn't kept disabled for when it's plugged in again.
#[test]
fn a_finished_head_in_a_configuration_is_ignored() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let b = head(&client, "B");
    let before = last_serial(&client);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    client.wait("B's head finished, and a new serial", |s| {
        s.logged("head").iter().any(|e| e == "Finished") && serial_in(s) != Some(before)
    });
    let config = configuration(&client, &manager);
    config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    config.disable_head(&b);
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    pila.request(json!({ "cmd": "output_add", "spec": "B:1024x768" }));
    let state = pila.wait("B back", |s| s["outputs"].as_array().unwrap().len() == 2);
    assert_eq!(state["outputs"][1]["enabled"], true, "{state}");
}

#[test]
fn stopping_the_manager_finishes_it() {
    let pila = two_outputs();
    let (client, manager) = manager(&pila);
    manager.stop();
    client.flush();
    client.wait_logged("zwlr_output_manager_v1", "Finished");
}

/// A head and a mode a client released (`release`, version 3) hear no
/// more: the output changing afterwards reaches the client's manager alone,
/// and the client stays connected.
#[test]
fn a_head_and_mode_released_by_their_client_hear_no_more() {
    let mut pila = two_outputs();
    let (client, own_manager) = manager(&pila);
    let b = head(&client, "B");
    let a = head(&client, "A");
    mode(&client, &a, (1280, 800)).release();
    b.release();
    client.roundtrip();
    let serial = last_serial(&client);
    let heard = |client: &Client| client.events_of(&b).len();
    let heard_before = heard(&client);

    let (other, other_manager) = manager(&pila);
    let config = configuration(&other, &other_manager);
    config
        .enable_head(&head(&other, "B"), &other.qh, "config_head".into())
        .set_scale(2.0);
    config.enable_head(&head(&other, "A"), &other.qh, "config_head".into());
    config.apply();
    other.flush();
    other.wait_logged("config", "Succeeded");
    pila.wait("B scaled", |s| s["outputs"][1]["scale"] == 2.0);
    client.wait("a new serial", |s| {
        serial_in(s).is_some_and(|n| n != serial)
    });
    assert_eq!(heard(&client), heard_before, "nothing to a released head");
    client.roundtrip();
    drop(own_manager);
}

/// A configuration head set after its configuration was applied changes
/// nothing, and is no error: the configuration is used up.
#[test]
fn a_configuration_head_set_after_its_configuration_was_applied_changes_nothing() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let config = configuration(&client, &manager);
    let a = config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    a.set_scale(2.0);
    client.roundtrip();
    pila.stays("A at scale 1", Duration::from_millis(200), |s| {
        s["outputs"][0]["scale"] == 1.0
    });
    assert!(client.lock().error.is_none());
}

#[test]
fn a_configuration_turns_an_output_and_sets_a_custom_mode_it_has() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let config = configuration(&client, &manager);
    let a = config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    a.set_transform(Transform::_90);
    let b = config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    b.set_custom_mode(1920, 1080, 0);
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    let state = pila.wait("turned and resized", |s| {
        s["outputs"][0]["transform"] == "_90" && s["outputs"][1]["mode"]["w"] == 1920
    });
    // Turned a quarter, A is as tall as it was wide.
    let (_, _, w, h) = rect(&state["outputs"][0]["geometry"]);
    assert_eq!((w, h), (800, 1280));
}

/// A client turning adaptive sync on hears it back from the head, as with
/// `wlr-randr --adaptive-sync enabled`; so does one reading a config that
/// turns it on.
#[test]
fn adaptive_sync_set_by_a_client_or_the_config_shows_on_the_head() {
    let pila = two_outputs();
    let (client, om) = manager(&pila);
    let a = head(&client, "A");
    assert!(
        client
            .events_of(&a)
            .iter()
            .any(|e| e == "AdaptiveSync { state: Value(Disabled) }"),
        "{:?}",
        client.events_of(&a)
    );
    let config = configuration(&client, &om);
    let a_config = config.enable_head(&a, &client.qh, "config_head".into());
    a_config.set_adaptive_sync(AdaptiveSyncState::Enabled);
    config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    client.wait("A's adaptive sync on", |s| {
        s.logged("head")
            .iter()
            .any(|e| e == "AdaptiveSync { state: Value(Enabled) }")
    });

    let pila = TestPila::start_with(Options {
        config: "[[output]]\nname = \"HEADLESS-1\"\nadaptive-sync = true\n".into(),
        ..Options::default()
    });
    let (client, _manager) = manager(&pila);
    let events = client.events_of(&head(&client, "HEADLESS-1"));
    assert!(
        events
            .iter()
            .any(|e| e == "AdaptiveSync { state: Value(Enabled) }"),
        "{events:?}"
    );
}

/// Taken out of the config, adaptive sync goes off at the reload, as a scale
/// taken out goes back to 1.
#[test]
fn adaptive_sync_taken_out_of_the_config_goes_off() {
    let mut pila = TestPila::start_with(Options {
        config: "[[output]]\nname = \"HEADLESS-1\"\nadaptive-sync = true\n".into(),
        ..Options::default()
    });
    let (client, _manager) = manager(&pila);
    let head = head(&client, "HEADLESS-1");
    assert!(client
        .events_of(&head)
        .iter()
        .any(|e| e == "AdaptiveSync { state: Value(Enabled) }"));
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 1\n");
    client.wait("adaptive sync off", |s| {
        s.logged("head")
            .iter()
            .any(|e| e == "AdaptiveSync { state: Value(Disabled) }")
    });
}

/// A tool that sends every head's adaptive sync as it is, off on a monitor
/// that can't do it (wlr-randr 0.3 does, with `--scale` or `--mode`), gets
/// its change: only turning it on there is refused.
#[test]
fn adaptive_sync_off_on_a_monitor_without_it_is_no_refusal() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800/fixed,B:1024x768".into()),
        ..Options::default()
    });
    let (client, om) = manager(&pila);
    let a = head(&client, "A");
    assert!(
        !client
            .events_of(&a)
            .iter()
            .any(|e| e.starts_with("AdaptiveSync")),
        "{:?}",
        client.events_of(&a)
    );
    let config = configuration(&client, &om);
    let a_config = config.enable_head(&a, &client.qh, "config_head".into());
    a_config.set_scale(2.0);
    a_config.set_adaptive_sync(AdaptiveSyncState::Disabled);
    config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    pila.wait("A at scale 2", |s| s["outputs"][0]["scale"] == 2.0);

    let config = configuration(&client, &om);
    let a_config = config.enable_head(&a, &client.qh, "config_head".into());
    a_config.set_adaptive_sync(AdaptiveSyncState::Enabled);
    config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    config.apply();
    client.flush();
    client.wait_logged("config", "Failed");
}

/// Configuring a head twice, or a scale that isn't positive, is a protocol
/// error (each on a client of its own: it ends the connection).
#[test]
fn a_head_configured_twice_or_a_bad_scale_is_a_protocol_error() {
    let pila = two_outputs();
    let (client, om) = manager(&pila);
    let config = configuration(&client, &om);
    config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    client.expect_error();
    config.disable_head(&head(&client, "A"));
    client.flush();
    let error = client.wait_error();
    assert!(
        error.contains(&format!(
            "Protocol error {} on object zwlr_output_configuration_v1",
            ConfigurationError::AlreadyConfiguredHead as u32
        )),
        "{error}"
    );
    let (client, om) = manager(&pila);
    let config = configuration(&client, &om);
    let a = config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    client.expect_error();
    a.set_scale(0.0);
    client.flush();
    let error = client.wait_error();
    assert!(
        error.contains(&format!(
            "Protocol error {} on object zwlr_output_configuration_head_v1",
            ConfigHeadError::InvalidScale as u32
        )),
        "{error}"
    );
}

/// Each property of a head is set once: a second scale, position,
/// transform, adaptive sync or mode (a custom one included) is a protocol
/// error, `already_set` (each on a client of its own: it ends the
/// connection).
#[test]
fn setting_a_head_property_twice_is_a_protocol_error() {
    type Twice = fn(&Client, &ZwlrOutputHeadV1, &ZwlrOutputConfigurationHeadV1);
    let cases: [(&str, Twice); 5] = [
        ("scale", |_, _, h| {
            h.set_scale(1.0);
            h.set_scale(2.0);
        }),
        ("position", |_, _, h| {
            h.set_position(0, 0);
            h.set_position(10, 0);
        }),
        ("transform", |_, _, h| {
            h.set_transform(Transform::Normal);
            h.set_transform(Transform::_90);
        }),
        ("adaptive sync", |_, _, h| {
            h.set_adaptive_sync(AdaptiveSyncState::Enabled);
            h.set_adaptive_sync(AdaptiveSyncState::Disabled);
        }),
        ("a mode and a custom mode", |client, head, h| {
            h.set_mode(&mode(client, head, (1280, 800)));
            h.set_custom_mode(1920, 1080, 0);
        }),
    ];
    let pila = two_outputs();
    for (what, twice) in cases {
        let (client, om) = manager(&pila);
        let a = head(&client, "A");
        let config = configuration(&client, &om);
        let a_config = config.enable_head(&a, &client.qh, "config_head".into());
        client.expect_error();
        twice(&client, &a, &a_config);
        client.flush();
        let error = client.wait_error();
        let expected = format!(
            "Protocol error {} on object zwlr_output_configuration_head_v1",
            ConfigHeadError::AlreadySet as u32
        );
        assert!(error.contains(&expected), "{what}: {error}");
    }
}

#[test]
fn a_configuration_the_backend_cant_apply_fails_and_changes_nothing() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    pila.request(json!({ "cmd": "output_fail_next" }));
    let apply = |tag: &str| {
        let config = manager.create_configuration(last_serial(&client), &client.qh, tag.into());
        let b = config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
        b.set_scale(2.0);
        config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
        config.apply();
        client.flush();
    };
    apply("config");
    client.wait_logged("config", "Failed");
    assert!(!client.has_logged("config", "Succeeded"));
    let state = pila.settle();
    assert_eq!(state["outputs"][1]["scale"], 1.0);
    // What failed isn't kept for later: the next one starts clean, and works.
    apply("config2");
    client.wait_logged("config2", "Succeeded");
    pila.wait("the scale changed", |s| s["outputs"][1]["scale"] == 2.0);
}

#[test]
fn a_configuration_for_an_old_serial_is_cancelled() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let old = last_serial(&client);
    pila.request(json!({ "cmd": "output_add", "spec": "C:800x600" }));
    client.wait("a new serial", |s| serial_in(s) != Some(old));
    let config = manager.create_configuration(old, &client.qh, "config".into());
    config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    config.apply();
    client.flush();
    client.wait_logged("config", "Cancelled");
}

#[test]
fn disabling_a_head_removes_the_output_but_keeps_the_head() {
    let mut pila = two_outputs();
    pila.move_to(1500.0, 300.0);
    let app = pila.client();
    app.window("b").create();
    pila.wait_window("b");
    let (client, manager) = manager(&pila);
    let b = head(&client, "B");
    let config = configuration(&client, &manager);
    config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    config.disable_head(&b);
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    let state = pila.wait("B off", |s| s["outputs"][1]["enabled"] == false);
    assert_eq!(window_in(&state, "b").unwrap()["output"], "A");
    client.wait("B listed as off", |s| {
        s.log
            .iter()
            .any(|l| l.object == b.id() && l.event == "Enabled { enabled: 0 }")
    });
    // And back on.
    let config = manager.create_configuration(last_serial(&client), &client.qh, "config2".into());
    config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    config.enable_head(&b, &client.qh, "config_head".into());
    config.apply();
    client.flush();
    client.wait_logged("config2", "Succeeded");
    pila.wait("B on", |s| s["outputs"][1]["enabled"] == true);
}

/// A client still holding the `wl_output` of a disabled head gets nothing
/// from it: no power control (whose `On` would set up a monitor that's off
/// the layout) and no gamma control.
#[test]
fn the_old_wl_output_of_a_disabled_head_controls_nothing() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let old_b = client.output("B");
    let config = configuration(&client, &manager);
    config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    config.disable_head(&head(&client, "B"));
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    pila.wait("B off", |s| s["outputs"][1]["enabled"] == false);
    let power_manager: ZwlrOutputPowerManagerV1 = client.bind("zwlr_output_power_manager_v1", 1);
    let _power = power_manager.get_output_power(&old_b, &client.qh, "power".into());
    let gamma_manager: ZwlrGammaControlManagerV1 = client.bind("zwlr_gamma_control_manager_v1", 1);
    let _gamma = gamma_manager.get_gamma_control(&old_b, &client.qh, "gamma".into());
    client.flush();
    client.wait_logged("power", "Failed");
    client.wait_logged("gamma", "Failed");
}

#[test]
fn editing_an_outputs_config_section_drops_its_override() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let config = configuration(&client, &manager);
    let b = config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    b.set_scale(2.0);
    config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    config.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    pila.wait("B at 2", |s| s["outputs"][1]["scale"] == 2.0);
    // An unrelated edit keeps it.
    pila.write_config("workspaces = 3\n");
    pila.wait_log("config reloaded");
    assert_eq!(pila.settle()["outputs"][1]["scale"], 2.0);
    // B's section edited: the file takes over again.
    pila.write_config("workspaces = 3\n\n[[output]]\nname = \"B\"\nscale = 1.5\n");
    pila.wait("B at 1.5", |s| s["outputs"][1]["scale"] == 1.5);
    // And from what's kept for these monitors (`saved_outputs.rs`).
    let saved = pila.dir.join("state/pila/outputs.json");
    let started = std::time::Instant::now();
    loop {
        let text = std::fs::read_to_string(&saved).unwrap_or_default();
        if text.contains("\"A\": {") && !text.contains("\"B\": {") {
            break;
        }
        assert!(started.elapsed() < TIMEOUT, "{text}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// A `mode` without a refresh is the monitor's preferred mode if it has that
/// size, not the fastest, and one with a refresh the closest to it: the
/// headless backend picks as bare metal does (`ModeSpec::pick`).
#[test]
fn a_mode_is_picked_as_on_bare_metal() {
    let section = |mode: &str| format!("[[output]]\nname = \"A\"\nmode = \"{mode}\"\n");
    // A's own mode, the preferred one, is 1920x1080 at 30 Hz; it also has
    // it at 60 Hz (`EXTRA_MODES`).
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1920x1080@30".into()),
        config: section("1024x768"),
        ..Options::default()
    });
    pila.wait("1024 wide", |s| s["outputs"][0]["mode"]["w"] == 1024);
    pila.write_config(&section("1920x1080"));
    let state = pila.wait("1920 wide", |s| s["outputs"][0]["mode"]["w"] == 1920);
    assert_eq!(state["outputs"][0]["mode"]["refresh_mhz"], 30_000);
    pila.write_config(&section("1920x1080@59.94"));
    pila.wait("at 60 Hz", |s| {
        s["outputs"][0]["mode"]["refresh_mhz"] == 60_000
    });
}

/// An output placed right of another at a fractional scale starts where the
/// `Space` says that one ends (its logical width rounded up), not a column
/// inside it: 1280 px at 1.5 are 853.33, so 854.
#[test]
fn an_output_placed_right_of_a_scaled_one_doesnt_overlap_it() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "[[output]]\nname = \"A\"\nscale = 1.5\n".into(),
        ..Options::default()
    });
    let state = pila.wait("A at 1.5", |s| s["outputs"][0]["scale"] == 1.5);
    let (ax, _, aw, _) = rect(&state["outputs"][0]["geometry"]);
    let (bx, ..) = rect(&state["outputs"][1]["geometry"]);
    assert_eq!(aw, 854, "{state}");
    assert_eq!(bx, ax + aw, "{state}");
}

// --- Monitors (`edid.rs`) ---------------------------------------------------------

const MONITOR: &str = "=GSM/27GL850/ABC";

fn scale_of(state: &Value, output: &str) -> f64 {
    let outputs = state["outputs"].as_array().unwrap();
    let found = outputs.iter().find(|o| o["name"] == output).unwrap();
    found["scale"].as_f64().unwrap()
}

fn with_monitor_on(connector: &str, config: &str) -> TestPila {
    let outputs = format!("A:1280x800,{connector}:1024x768{MONITOR}");
    let mut pila = TestPila::start_with(Options {
        outputs: Some(outputs),
        ..Options::default()
    });
    pila.write_config(config);
    pila.wait_log("config reloaded");
    pila
}

#[test]
fn a_section_naming_a_model_follows_the_monitor_to_any_connector() {
    for connector in ["B", "C"] {
        let mut pila = with_monitor_on(
            connector,
            "[[output]]\nname = \"GSM 27GL850\"\nscale = 2.0\n",
        );
        let state = pila.wait("the monitor at 2", |s| scale_of(s, connector) == 2.0);
        assert_eq!(scale_of(&state, "A"), 1.0);
    }
}

#[test]
fn a_section_naming_the_monitor_itself_wins_over_its_model_and_connector() {
    let mut pila = with_monitor_on(
        "B",
        "[[output]]\nname = \"B\"\nscale = 1.25\n\
         [[output]]\nname = \"GSM 27GL850\"\nscale = 1.5\n\
         [[output]]\nname = \"GSM 27GL850 ABC\"\nscale = 2.0\n",
    );
    pila.wait("the monitor's section", |s| scale_of(s, "B") == 2.0);
}

#[test]
fn a_section_for_another_monitor_doesnt_apply() {
    let mut pila = with_monitor_on(
        "B",
        "[[output]]\nname = \"GSM Other\"\nscale = 2.0\n\
         [[output]]\nname = \"GSM 27GL850 XYZ\"\nscale = 2.0\n",
    );
    assert_eq!(scale_of(&pila.settle(), "B"), 1.0);
}

#[test]
fn a_monitor_going_away_takes_its_section_with_it() {
    let mut pila = with_monitor_on("B", "[[output]]\nname = \"GSM 27GL850\"\nscale = 2.0\n");
    pila.wait("the monitor at 2", |s| scale_of(s, "B") == 2.0);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("gone", |s| s["outputs"].as_array().unwrap().len() == 1);
    pila.request(json!({ "cmd": "output_add", "spec": "B:1024x768=DEL/U2720Q" }));
    let state = pila.wait("another monitor", |s| {
        s["outputs"].as_array().unwrap().len() == 2
    });
    assert_eq!(scale_of(&state, "B"), 1.0);
}

#[test]
fn a_tools_setting_stays_until_the_monitors_section_is_edited() {
    let mut pila = with_monitor_on("B", "[[output]]\nname = \"GSM 27GL850\"\nscale = 2.0\n");
    pila.wait("the monitor at 2", |s| scale_of(s, "B") == 2.0);
    let (client, manager) = manager(&pila);
    let configuration = configuration(&client, &manager);
    let setup = configuration.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    setup.set_scale(1.5);
    configuration.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    configuration.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    pila.wait("B at 1.5", |s| scale_of(s, "B") == 1.5);
    // Its section edited: the file takes over again.
    pila.write_config("[[output]]\nname = \"GSM 27GL850\"\nscale = 1.25\n");
    pila.wait("B at 1.25", |s| scale_of(s, "B") == 1.25);
}

/// When a head's mode list changes, wlr-output-management finishes the old
/// (immutable) mode objects and advertises fresh ones rather than mutating old
/// modes in place; a finished mode passed to `set_mode` is rejected.
#[test]
fn changing_a_heads_modes_finishes_the_old_modes_and_sends_new_ones() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let a = head(&client, "A");
    let old_mode = mode(&client, &a, (1280, 800));
    let old_events_before = client.events_of(&old_mode).len();
    let serial_before = last_serial(&client);

    pila.request(json!({
        "cmd": "output_modes",
        "name": "A",
        "modes": [[1600, 900, 60_000], [1024, 768, 60_000]]
    }));
    client.wait("new done serial", |s| {
        serial_in(s).is_some_and(|n| n != serial_before)
    });

    let old_after = client.events_of(&old_mode);
    let added = &old_after[old_events_before..];
    assert!(
        added.iter().any(|e| e == "Finished"),
        "old mode was not finished: {added:?}"
    );
    assert!(
        !added.iter().any(|e| e.starts_with("Size ")),
        "old mode was mutated in place: {added:?}"
    );
    let fresh = mode(&client, &a, (1600, 900));
    assert_ne!(fresh.id(), old_mode.id(), "reused old mode resource");
    let head_events = client.events_of(&a);
    let fresh_id = format!("zwlr_output_mode_v1@{}", fresh.id().protocol_id());
    assert!(
        head_events
            .iter()
            .any(|e| e.starts_with("CurrentMode ") && e.contains(&fresh_id)),
        "head current_mode not updated to fresh mode: {head_events:?}"
    );

    // Passing the finished mode to set_mode on a new configuration must fail
    // with InvalidMode rather than indexing into the new mode list.
    let cfg = configuration(&client, &manager);
    let cfg_a = cfg.enable_head(&a, &client.qh, "config_head".into());
    client.expect_error();
    cfg_a.set_mode(&old_mode);
    client.flush();
    let error = client.wait_error();
    let expected = format!(
        "Protocol error {} on object zwlr_output_configuration_head_v1",
        ConfigHeadError::InvalidMode as u32
    );
    assert!(error.contains(&expected), "{error}");
}

/// Editing an EDID-named `[[output]]` section while that monitor is
/// disconnected still drops the saved tool override for it, so plugging it
/// back in uses the edited section.
#[test]
fn editing_an_edid_outputs_section_while_disconnected_drops_its_saved_override() {
    let mut pila = with_monitor_on("B", "[[output]]\nname = \"GSM 27GL850\"\nscale = 2.0\n");
    pila.wait("the monitor at 2", |s| scale_of(s, "B") == 2.0);
    let (client, manager) = manager(&pila);
    let cfg = configuration(&client, &manager);
    let setup = cfg.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    setup.set_scale(1.5);
    cfg.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    cfg.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    pila.wait("B at 1.5", |s| scale_of(s, "B") == 1.5);

    // Unplug B, edit its EDID-named section while it's away, then plug it back in.
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("B gone", |s| s["outputs"].as_array().unwrap().len() == 1);
    pila.write_config("[[output]]\nname = \"GSM 27GL850\"\nscale = 1.25\n");
    assert!(pila.msg(&["action", "reload-config"]).status.success());
    pila.request(json!({
        "cmd": "output_add",
        "spec": format!("B:1024x768{MONITOR}")
    }));
    pila.wait("B back", |s| s["outputs"].as_array().unwrap().len() == 2);
    pila.wait("B at 1.25 after reconnect", |s| scale_of(s, "B") == 1.25);
}

#[test]
fn clients_get_the_monitors_make_model_and_serial() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some(format!("A:1280x800,B:1024x768{MONITOR}")),
        ..Options::default()
    });
    let state = pila.state();
    let outputs = state["outputs"].as_array().unwrap();
    assert_eq!(outputs[1]["make"], "GSM");
    assert_eq!(outputs[1]["model"], "27GL850");
    assert_eq!(outputs[0]["make"], "pila");
    let (client, _manager) = manager(&pila);
    client.wait_logged("head", "Make { make: \"GSM\" }");
    client.wait_logged("head", "Model { model: \"27GL850\" }");
    client.wait_logged("head", "SerialNumber { serial_number: \"ABC\" }");
    client.wait_logged("head", "Make { make: \"pila\" }");
}

/// A serial identifies a person's hardware, and logs get shared: clients are
/// told it, the log isn't, neither as the monitor connects nor with the
/// settings saved for it, taken or left out.
#[test]
fn a_monitors_serial_isnt_logged() {
    const SERIAL: &str = "SECRET42";
    let state_home = std::env::temp_dir().join(format!("pila-serial-{}", std::process::id()));
    std::fs::create_dir_all(state_home.join("pila")).unwrap();
    let saved = json!({ "monitor-sets": {
        format!("B GSM 27GL850 {SERIAL}"): { "B": { "name": "B", "scale": 1.5 } },
        format!("C GSM 27GL850 {SERIAL}"): { "C": { "name": "C", "scale": 99.0 } },
    }});
    std::fs::write(state_home.join("pila/outputs.json"), saved.to_string()).unwrap();
    let mut pila = TestPila::start_with(Options {
        outputs: Some(format!("B:1024x768=GSM/27GL850/{SERIAL}")),
        env: vec![("XDG_STATE_HOME".into(), state_home.display().to_string())],
        ..Options::default()
    });
    pila.wait("B at 1.5", |s| scale_of(s, "B") == 1.5);
    let (client, _manager) = manager(&pila);
    client.wait_logged(
        "head",
        &format!("SerialNumber {{ serial_number: \"{SERIAL}\" }}"),
    );
    let log = pila.log();
    // What would have it, there to be checked.
    for message in [
        "Creating new Output",
        "monitor settings saved for these monitors",
        "saved monitor settings left out",
    ] {
        assert!(log.contains(message), "{message:?} isn't in the log: {log}");
    }
    let lines: Vec<&str> = log.lines().filter(|l| l.contains(SERIAL)).collect();
    assert!(lines.is_empty(), "the serial is logged: {lines:#?}");
    drop(pila);
    let _ = std::fs::remove_dir_all(&state_home);
}

// --- Power and gamma -------------------------------------------------------------

#[test]
fn an_output_can_be_turned_off_and_on() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrOutputPowerManagerV1 = client.bind("zwlr_output_power_manager_v1", 1);
    let power = manager.get_output_power(&client.output("HEADLESS-1"), &client.qh, "power".into());
    client.flush();
    client.wait_logged("power", "Mode { mode: Value(On) }");
    power.set_mode(Mode::Off);
    client.flush();
    pila.wait("off", |s| s["outputs"][0]["power"] == false);
    client.wait_logged("power", "Mode { mode: Value(Off) }");
    power.set_mode(Mode::On);
    client.flush();
    pila.wait("on", |s| s["outputs"][0]["power"] == true);
}

/// Found by `random_sequences`: an output turned off while it waited to be
/// drawn kept the headless frame timer firing at once, again and again (it
/// wasn't drawn, so its redraw stayed asked and its last frame stayed old),
/// spinning the event loop until it came back on.
#[test]
fn outputs_turned_off_leave_the_event_loop_idle() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_window("a");
    pila.settle();
    assert_eq!(
        pila.msg(&["action", "power-off-monitors"]).status.code(),
        Some(0)
    );
    pila.wait("off", |s| s["outputs"][0]["power"] == false);
    let before = pila.state()["event_loop"]["iterations"].as_u64().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let after = pila.state()["event_loop"]["iterations"].as_u64().unwrap();
    assert!(
        after - before < 100,
        "{} event loop iterations in half a second with the output off",
        after - before
    );
    // Nothing waits to be drawn while it's off.
    pila.settle();
    // On again, it's drawn.
    let frames = pila.state()["outputs"][0]["frames"].as_u64();
    pila.msg(&["action", "power-on-monitors"]);
    pila.wait("on", |s| s["outputs"][0]["power"] == true);
    pila.wait("a frame", |s| s["outputs"][0]["frames"].as_u64() > frames);
}

#[test]
fn a_lock_is_confirmed_with_an_output_turned_off() {
    let mut pila = two_outputs();
    let client = pila.client();
    let manager: ZwlrOutputPowerManagerV1 = client.bind("zwlr_output_power_manager_v1", 1);
    let power = manager.get_output_power(&client.output("B"), &client.qh, "power".into());
    power.set_mode(Mode::Off);
    client.flush();
    pila.wait("B off", |s| s["outputs"][1]["power"] == false);
    let lock = client.lock_session();
    client.lock_surface(&lock, "A", [255, 0, 0, 0]);
    client.wait_logged("lock", "Locked");
}

/// Found by `random_sequences`, after a first fix for the turned-off outputs'
/// busy loop that stopped drawing passes altogether while none was on: then
/// nothing confirmed the lock.
#[test]
fn a_lock_is_confirmed_with_every_output_turned_off() {
    let mut pila = two_outputs();
    pila.msg(&["action", "power-off-monitors"]);
    pila.wait("both off", |s| {
        s["outputs"][0]["power"] == false && s["outputs"][1]["power"] == false
    });
    let client = pila.client();
    let lock = client.lock_session();
    client.lock_surface(&lock, "A", [255, 0, 0, 0]);
    client.lock_surface(&lock, "B", [255, 0, 0, 0]);
    client.wait_logged("lock", "Locked");
}

#[test]
fn gamma_ramps_are_set_and_reset() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrGammaControlManagerV1 = client.bind("zwlr_gamma_control_manager_v1", 1);
    let control =
        manager.get_gamma_control(&client.output("HEADLESS-1"), &client.qh, "gamma".into());
    client.flush();
    client.wait_logged("gamma", "GammaSize { size: 256 }");
    let ramps = memfd(&vec![0x40u8; 256 * 3 * 2]);
    use std::os::fd::AsFd;
    control.set_gamma(ramps.as_fd());
    client.flush();
    pila.wait("gamma set", |s| s["outputs"][0]["gamma_set"] == true);
    control.destroy();
    client.flush();
    pila.wait("gamma reset", |s| s["outputs"][0]["gamma_set"] == false);
}

/// A ramp is read from the start of the file, wherever its offset is: a
/// client that wrote it with `write()` without seeking back, or sends the
/// same file again (its offset is shared), set no ramp and lost its
/// connection to `invalid_gamma`.
#[test]
fn a_gamma_ramp_is_read_from_the_start_of_its_file() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrGammaControlManagerV1 = client.bind("zwlr_gamma_control_manager_v1", 1);
    let control =
        manager.get_gamma_control(&client.output("HEADLESS-1"), &client.qh, "gamma".into());
    client.flush();
    client.wait_logged("gamma", "GammaSize { size: 256 }");
    let ramps = memfd_at_end(&vec![0x40u8; 256 * 3 * 2]);
    use std::os::fd::AsFd;
    control.set_gamma(ramps.as_fd());
    client.flush();
    pila.wait("gamma set", |s| s["outputs"][0]["gamma_set"] == true);
    control.set_gamma(ramps.as_fd());
    client.roundtrip();
    assert_eq!(pila.settle()["outputs"][0]["gamma_set"], true);
    assert!(!client.has_logged("gamma", "Failed"));
}

#[test]
fn a_second_gamma_control_or_a_short_ramp_fails() {
    let pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrGammaControlManagerV1 = client.bind("zwlr_gamma_control_manager_v1", 1);
    let control =
        manager.get_gamma_control(&client.output("HEADLESS-1"), &client.qh, "gamma".into());
    client.flush();
    client.wait_logged("gamma", "GammaSize");
    let _second =
        manager.get_gamma_control(&client.output("HEADLESS-1"), &client.qh, "gamma2".into());
    client.flush();
    client.wait_logged("gamma2", "Failed");
    // A ramp of the wrong size is a protocol error (invalid_gamma).
    let short = memfd(&[0u8; 10]);
    use std::os::fd::AsFd;
    client.expect_error();
    control.set_gamma(short.as_fd());
    client.flush();
    let error = client.wait_error();
    assert!(error.contains("zwlr_gamma_control_v1"), "{error}");
}

fn memfd(data: &[u8]) -> std::os::fd::OwnedFd {
    use std::io::Seek;
    let mut file = std::fs::File::from(memfd_at_end(data));
    file.rewind().unwrap();
    file.into()
}

/// A memfd holding `data`, its offset left at the end, as `write()` leaves it.
fn memfd_at_end(data: &[u8]) -> std::os::fd::OwnedFd {
    use std::io::Write;
    use std::os::fd::FromRawFd;
    // SAFETY: a name and flags, as memfd_create wants.
    let fd = unsafe { libc::memfd_create(c"ramp".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0);
    // SAFETY: just made, and owned by the File alone.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.write_all(data).unwrap();
    file.into()
}

// --- power-off-monitors ------------------------------------------------------

fn powered(state: &Value) -> Vec<bool> {
    state["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["power"] == true)
        .collect()
}

/// Two outputs and a focused app, with `power-off-monitors` on Mod+X.
fn ready_to_power_off() -> (TestPila, Client) {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "[bindings]\n\"Mod+x\" = \"power-off-monitors\"\n".into(),
        ..Options::default()
    });
    let app = pila.client();
    app.window("app").create();
    pila.wait_focus("app");
    pila.combo("Super+x");
    pila.wait("every monitor off", |s| powered(s) == [false, false]);
    (pila, app)
}

#[test]
fn power_off_monitors_lasts_until_a_key_which_the_app_doesnt_get() {
    let (mut pila, app) = ready_to_power_off();
    app.roundtrip();
    app.clear_events();
    pila.key("a");
    pila.wait("every monitor on", |s| powered(s) == [true, true]);
    app.roundtrip();
    assert!(
        !app.events().iter().any(|e| matches!(e, Ev::Key { .. })),
        "{:?}",
        app.events()
    );
    // The next key is the app's again.
    pila.key("a");
    app.wait("a key", |s| {
        s.events.iter().any(|e| matches!(e, Ev::Key { .. }))
    });
}

/// A monitor turned off that drops off and comes back while off
/// (DisplayPort monitors do, seconds after) stays off until input, as the
/// others do.
#[test]
fn a_monitor_turned_off_that_drops_off_and_comes_back_stays_off_until_input() {
    let (mut pila, _app) = ready_to_power_off();
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("B gone", |s| powered(s).len() == 1);
    pila.request(json!({ "cmd": "output_add", "spec": "B:1024x768" }));
    pila.wait("B back", |s| powered(s).len() == 2);
    pila.stays("B off", Duration::from_millis(300), |s| {
        powered(s) == [false, false]
    });
    pila.key("a");
    pila.wait("every monitor on", |s| powered(s) == [true, true]);
}

#[test]
fn a_click_wakes_the_monitors_and_does_nothing_else() {
    let (mut pila, app) = ready_to_power_off();
    app.roundtrip();
    let buttons = app.buttons().len();
    pila.click("left");
    pila.wait("every monitor on", |s| powered(s) == [true, true]);
    app.roundtrip();
    assert_eq!(app.buttons().len(), buttons, "{:?}", app.buttons());
}

/// The one monitor turned off is unplugged, and the laptop's own screen
/// comes on in its place: with nothing left to wake, the next key is the
/// app's.
#[test]
fn a_key_with_no_monitor_left_to_wake_reaches_the_app() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("eDP-1:1280x800,DP-1:1920x1080".into()),
        ..Options::default()
    });
    lid(&mut pila, true);
    pila.wait("eDP-1 off", |s| !enabled(s, "eDP-1"));
    let app = pila.client();
    app.window("app").create();
    pila.wait_focus("app");
    pila.msg(&["action", "power-off-monitors"]);
    pila.wait("DP-1 dark", |s| powered(s) == [false, false]);
    pila.request(json!({ "cmd": "output_remove", "name": "DP-1" }));
    pila.wait("eDP-1 lit", |s| powered(s) == [true]);
    pila.settle();
    app.roundtrip();
    pila.key("a");
    app.wait("the key", |s| {
        s.events.iter().any(|e| matches!(e, Ev::Key { .. }))
    });
}

/// Every monitor dark as they didn't come on with the input that should have
/// woken them: the next key tries again, or nothing would light them.
#[test]
fn monitors_that_didnt_wake_are_tried_again_by_the_next_key() {
    let mut pila = TestPila::start_with(Options {
        config: "[bindings]\n\"Mod+x\" = \"power-off-monitors\"\n".into(),
        ..Options::default()
    });
    pila.combo("Super+x");
    pila.wait("the monitor off", |s| powered(s) == [false]);
    pila.request(json!({ "cmd": "power_fail_next" }));
    pila.key("a");
    pila.stays("the monitor off", Duration::from_millis(100), |s| {
        powered(s) == [false]
    });
    pila.key("a");
    pila.wait("the monitor on", |s| powered(s) == [true]);
}

#[test]
fn moving_the_pointer_wakes_the_monitors() {
    let (mut pila, _app) = ready_to_power_off();
    pila.move_by(5.0, 0.0);
    pila.wait("every monitor on", |s| powered(s) == [true, true]);
}

// --- [idle] monitors-off -----------------------------------------------------

/// `[idle] monitors-off` is swayidle's job now: an old file's setting turns
/// nothing off, and says so.
#[test]
fn idle_monitors_off_no_longer_turns_the_monitors_off() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "[idle]\nmonitors-off = 1\n".into(),
        ..Options::default()
    });
    pila.wait_log("swayidle");
    pila.stays("on", Duration::from_millis(2500), |s| {
        powered(s) == [true, true]
    });
}

/// A monitor a client turned off (wlopm, a shell's idle handling) stays off
/// on input: that client turns it back on.
#[test]
fn input_doesnt_wake_a_monitor_a_client_turned_off() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "[bindings]\n\"Mod+x\" = \"power-off-monitors\"\n".into(),
        ..Options::default()
    });
    let client = pila.client();
    let manager: ZwlrOutputPowerManagerV1 = client.bind("zwlr_output_power_manager_v1", 1);
    let power = manager.get_output_power(&client.output("A"), &client.qh, "power".into());
    client.flush();
    client.wait_logged("power", "Mode { mode: Value(On) }");
    power.set_mode(Mode::Off);
    client.flush();
    pila.wait("A off", |s| powered(s) == [false, true]);
    pila.combo("Super+x");
    pila.wait("both off", |s| powered(s) == [false, false]);
    pila.key("a");
    pila.wait("B back, A still off", |s| powered(s) == [false, true]);
}

/// A redraw that finds nothing new on an output (the pointer moved with no
/// cursor drawn: headless, a named cursor is the host's) queues no frame, and
/// is counted apart in the frame statistics, `idle` (`frame_stats.rs`).
#[test]
fn redraws_with_nothing_new_on_an_output_are_counted_as_idle() {
    let mut pila = two_outputs();
    pila.settle();
    for i in 0..10 {
        pila.move_to(100.0 + 10.0 * i as f64, 100.0);
        pila.settle();
    }
    pila.request(json!({"cmd": "quit"}));
    pila.wait_exit();
    let log = pila.log();
    let report = log
        .lines()
        .rfind(|l| {
            l.contains("pila::frames") && l.contains("output=\"A\"") && l.contains(" frames ")
        })
        .unwrap_or_else(|| panic!("no frame statistics for A:\n{log}"));
    let field = |name: &str| -> u64 {
        report
            .split_whitespace()
            .find_map(|f| f.strip_prefix(&format!("{name}=")))
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("no {name} in {report}"))
    };
    assert!(field("idle") >= 5, "{report}");
    assert!(report.contains("idle_cpu_ms="), "{report}");
}

/// The frame statistics time the GPU's part of each frame apart, from the
/// frame's native fence (`frame_stats.rs`, `gpu_frames`, `gpu_avg_ms`,
/// `gpu_max_ms`): from when it was handed to the GPU to when the GPU finished
/// it, as the kernel stamped the fence.
#[test]
fn the_gpus_time_on_each_frame_is_measured() {
    let mut pila = two_outputs();
    let client = pila.client();
    pila.move_to(500.0, 400.0);
    let window = client.window("a").size(400, 300).create();
    assert_eq!(pila.wait_window("a")["output"], "A");
    for _ in 0..10 {
        client.draw(window, None);
        client.roundtrip();
        pila.settle();
    }
    pila.request(json!({"cmd": "quit"}));
    pila.wait_exit();
    let log = pila.log();
    let reports: Vec<&str> = log
        .lines()
        .filter(|l| {
            l.contains("pila::frames") && l.contains("output=\"A\"") && l.contains(" frames ")
        })
        .collect();
    let field = |report: &str, name: &str| -> f64 {
        report
            .split_whitespace()
            .find_map(|f| f.strip_prefix(&format!("{name}=")))
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("no {name} in {report}"))
    };
    let frames: f64 = reports.iter().map(|r| field(r, "frames")).sum();
    let timed: f64 = reports.iter().map(|r| field(r, "gpu_frames")).sum();
    assert!(frames >= 10.0, "{log}");
    // Software rendering (CI's llvmpipe) gives no fences to time.
    if log.contains("headless renderer software=true") {
        assert_eq!(timed, 0.0, "{log}");
        assert!(log.contains("GPU time not measured"), "{log}");
        return;
    }
    // Every frame drawn on the GPU, but for one whose fence signaled only as
    // Pila quit.
    assert!(
        timed >= frames - 1.0,
        "{timed} of {frames} frames timed:\n{log}"
    );
    for report in reports {
        let (avg, max) = (field(report, "gpu_avg_ms"), field(report, "gpu_max_ms"));
        assert!(avg <= max && max < 1000.0, "{report}");
    }
}

/// What a configuration may not do, each a protocol error on a client of its
/// own (it ends the connection): enable a head twice, be applied twice,
/// leave a head neither enabled nor disabled, take another head's mode,
/// ask for a custom mode with no size.
#[test]
fn a_configuration_used_wrongly_is_a_protocol_error() {
    type Wrong = fn(&Client, &ZwlrOutputConfigurationV1);
    let cases: [(&str, Wrong, String); 6] = [
        (
            "applied twice, the first changing the outputs (a new serial)",
            |client, config| {
                config
                    .enable_head(&head(client, "A"), &client.qh, "config_head".into())
                    .set_scale(2.0);
                config.enable_head(&head(client, "B"), &client.qh, "config_head".into());
                config.apply();
                config.apply();
            },
            format!(
                "{} on object zwlr_output_configuration_v1",
                ConfigurationError::AlreadyUsed as u32
            ),
        ),
        (
            "a head enabled twice",
            |client, config| {
                let a = head(client, "A");
                config.enable_head(&a, &client.qh, "config_head".into());
                config.enable_head(&a, &client.qh, "config_head".into());
            },
            format!(
                "{} on object zwlr_output_configuration_v1",
                ConfigurationError::AlreadyConfiguredHead as u32
            ),
        ),
        (
            "applied twice",
            |client, config| {
                for name in ["A", "B"] {
                    config.enable_head(&head(client, name), &client.qh, "config_head".into());
                }
                config.apply();
                config.apply();
            },
            format!(
                "{} on object zwlr_output_configuration_v1",
                ConfigurationError::AlreadyUsed as u32
            ),
        ),
        (
            "B left out",
            |client, config| {
                config.enable_head(&head(client, "A"), &client.qh, "config_head".into());
                config.apply();
            },
            format!(
                "{} on object zwlr_output_configuration_v1",
                ConfigurationError::UnconfiguredHead as u32
            ),
        ),
        (
            "B's mode for A",
            |client, config| {
                let a = config.enable_head(&head(client, "A"), &client.qh, "config_head".into());
                a.set_mode(&mode(client, &head(client, "B"), (1024, 768)));
            },
            format!(
                "{} on object zwlr_output_configuration_head_v1",
                ConfigHeadError::InvalidMode as u32
            ),
        ),
        (
            "a custom mode with no width",
            |client, config| {
                let a = config.enable_head(&head(client, "A"), &client.qh, "config_head".into());
                a.set_custom_mode(0, 800, 0);
            },
            format!(
                "{} on object zwlr_output_configuration_head_v1",
                ConfigHeadError::InvalidCustomMode as u32
            ),
        ),
    ];
    let pila = two_outputs();
    for (what, wrong, expected) in cases {
        let (client, om) = manager(&pila);
        let config = configuration(&client, &om);
        client.expect_error();
        wrong(&client, &config);
        client.flush();
        let error = client.wait_error();
        assert!(
            error.contains(&format!("Protocol error {expected}")),
            "{what}: {error}"
        );
    }
}

/// A configuration made before the outputs changed (a monitor plugged in)
/// is cancelled: the client starts over from the new heads. Applying it
/// then is no error, and changes nothing.
#[test]
fn a_configuration_made_before_the_outputs_changed_is_cancelled() {
    let mut pila = two_outputs();
    let (client, om) = manager(&pila);
    let config = configuration(&client, &om);
    let a = config.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
    a.set_scale(2.0);
    config.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
    client.flush();
    client.roundtrip();
    pila.request(json!({ "cmd": "output_add", "spec": "C:800x600" }));
    client.wait_logged("config", "Cancelled");
    config.apply();
    client.flush();
    client.roundtrip();
    assert!(!client.has_logged("config", "Succeeded"));
    assert!(client.error().is_none(), "{:?}", client.error());
    assert_eq!(pila.state()["outputs"][0]["scale"], 1.0);
}

/// Windows follow their output when it moves: with A at scale 2, half as
/// wide, B beside it moves left and its windows with it, a minimized one
/// too (where it comes back), rather than staying where B was, off it.
#[test]
fn windows_follow_their_output_when_it_moves() {
    let rules = "[[window-rule]]\napp-id = \"b\"\ntitle-bar = false\nopen-position = [100, 100]\n\
                 [[window-rule]]\napp-id = \"c\"\ntitle-bar = false\nopen-position = [220, 200]\n";
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: rules.into(),
        ..Options::default()
    });
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    pila.wait("b on B", |s| {
        window_in(s, "b").is_some_and(|w| rect(&w["geometry"]) == (1380, 100, 400, 300))
    });
    client.window("c").size(300, 200).create();
    pila.wait_focus("c");
    pila.combo("Super+n");
    pila.wait("c minimized", |s| {
        window_in(s, "c").unwrap()["mapped"] == false
    });
    pila.write_config(&format!("{rules}[[output]]\nname = \"A\"\nscale = 2\n"));
    pila.wait("b moved with B", |s| {
        geometry_in(s, "b") == (740, 100, 400, 300) && window_in(s, "b").unwrap()["output"] == "B"
    });
    pila.combo("Super+Tab");
    pila.wait("c back where it was on B", |s| {
        let c = window_in(s, "c").unwrap();
        c["mapped"] == true && rect(&c["geometry"]) == (860, 200, 300, 200)
    });
}

/// An output that shrinks (a larger scale) keeps its windows' title bars
/// inside it: one that hung past its new right edge is moved back in, not
/// left with its buttons off screen.
#[test]
fn a_title_bar_stays_inside_an_output_that_shrinks() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "[[window-rule]]\napp-id = \"b\"\nopen-position = [300, 100]\n".into(),
        ..Options::default()
    });
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    pila.wait("b on B", |s| {
        window_in(s, "b").is_some_and(|w| rect(&w["geometry"]) == (1580, 100 + BAR, 400, 300))
    });
    set_scale_with_a_tool(&mut pila, "B", 2.0);
    // B is 512 wide now: b's right edge on it.
    pila.wait("b back inside B", |s| {
        geometry_in(s, "b") == (1280 + 512 - 400, 100 + BAR, 400, 300)
    });
}

/// With every output off in the config, the built-in screen is the one
/// that stays on, wherever it is; and at startup too, said as on a reload.
#[test]
fn every_output_off_keeps_the_built_in_screen_on() {
    let off = "[[output]]\nname = \"HDMI-A-1\"\nenabled = false\n\n\
               [[output]]\nname = \"eDP-1\"\nenabled = false\n";
    let mut pila = TestPila::start_with(Options {
        outputs: Some("HDMI-A-1:1280x800,eDP-1:1024x768".into()),
        config: off.into(),
        ..Options::default()
    });
    pila.wait_log("summary=\"No screen would be on\"");
    let state = pila.settle();
    let on: Vec<&str> = state["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["enabled"] == true)
        .map(|o| o["name"].as_str().unwrap())
        .collect();
    assert_eq!(on, ["eDP-1"], "{}", state["outputs"]);
}

/// A config that turns every output off (`enabled = false` on the only
/// one) keeps one on and says so: a black screen has no way back but
/// another VT.
#[test]
fn a_config_that_turns_every_output_off_keeps_one_on_and_says_so() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    pila.write_config(
        "[[output]]\nname = \"A\"\nenabled = false\n\n[[output]]\nname = \"B\"\nenabled = false\n",
    );
    pila.wait_log("summary=\"No screen would be on\"");
    let state = pila.settle();
    let on: Vec<&str> = state["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["enabled"] == true)
        .map(|o| o["name"].as_str().unwrap())
        .collect();
    assert_eq!(on, ["A"], "{}", state["outputs"]);
}

/// A fullscreen window moved off an unplugged monitor returns fullscreen to
/// that monitor when it's plugged back in (`FullscreenOn` isn't left stuck
/// on the fallback monitor).
#[test]
fn a_fullscreen_window_returns_to_its_monitor_when_it_comes_back() {
    let mut pila = two_outputs();
    pila.move_to(1500.0, 300.0);
    let client = pila.client();
    client.window("b").size(400, 300).create();
    pila.wait_focus("b");
    pila.combo("Super+f");
    pila.wait("fullscreen on B", |s| {
        geometry_in(s, "b") == (1280, 0, 1024, 768)
    });
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("fullscreen on A", |s| {
        geometry_in(s, "b") == (0, 0, 1280, 800)
    });
    pila.request(json!({ "cmd": "output_add", "spec": "B:1024x768" }));
    pila.wait("back fullscreen on B", |s| {
        let b = window_in(s, "b").unwrap();
        b["fullscreen"] == true && rect(&b["geometry"]) == (1280, 0, 1024, 768)
    });
}

/// A snapped window's saved pre-snap geometry follows output removal, output
/// layout shifts, and `move-to-output` (even across fullscreen) so unsnapping
/// doesn't send it off-screen or back to the old output.
#[test]
fn a_snapped_window_keeps_its_restore_geometry_across_output_changes() {
    // 1. Snapped on B, B unplugs -> refits on A -> unsnapping stays on A.
    {
        let mut pila = two_outputs();
        pila.move_to(1500.0, 300.0);
        let client = pila.client();
        client.window("b").size(400, 300).create();
        pila.wait_focus("b");
        pila.combo("Super+Left");
        pila.wait("snapped on B", |s| {
            geometry_in(s, "b") == (1280, BAR, 512, 768 - BAR)
        });
        pila.request(json!({ "cmd": "output_remove", "name": "B" }));
        pila.wait("snapped on A", |s| {
            geometry_in(s, "b") == (0, BAR, 640, 800 - BAR)
        });
        pila.combo("Super+Left");
        let state = pila.wait("unsnapped", |s| {
            let b = window_in(s, "b").unwrap();
            b["snapped"].is_null() && b["geometry"]["w"] == 400
        });
        let (x, y, w, h) = geometry_in(&state, "b");
        assert!(
            x >= 0 && x + w <= 1280 && y >= BAR && y + h <= 800,
            "unsnapped on A: {x},{y} {w}x{h}"
        );
    }

    // 2. Snapped on B while A at (0,0) unplugs (shifting B to (0,0)) ->
    //    unsnapping stays on B, not at B's old x >= 1280.
    {
        let mut pila = two_outputs();
        pila.move_to(1500.0, 300.0);
        let client = pila.client();
        client.window("b").size(400, 300).create();
        pila.wait_focus("b");
        pila.combo("Super+Left");
        pila.wait("snapped on B", |s| {
            geometry_in(s, "b") == (1280, BAR, 512, 768 - BAR)
        });
        pila.request(json!({ "cmd": "output_remove", "name": "A" }));
        pila.wait("B at origin", |s| {
            geometry_in(s, "b") == (0, BAR, 512, 768 - BAR)
        });
        pila.combo("Super+Left");
        let state = pila.wait("unsnapped on shifted B", |s| {
            let b = window_in(s, "b").unwrap();
            b["snapped"].is_null() && b["geometry"]["w"] == 400
        });
        let (x, y, w, h) = geometry_in(&state, "b");
        assert!(
            x >= 0 && x + w <= 1024 && y >= BAR && y + h <= 768,
            "unsnapped on B: {x},{y} {w}x{h}"
        );
    }

    // 3. Snapped on A -> fullscreen -> move-to-output B -> unfullscreen ->
    //    unsnap: restores on B, not back on A.
    {
        let mut pila = two_outputs();
        pila.move_to(300.0, 300.0);
        let client = pila.client();
        client.window("a").size(400, 300).create();
        pila.wait_focus("a");
        pila.combo("Super+Left");
        pila.wait("snapped on A", |s| {
            window_in(s, "a").unwrap()["snapped"] == "left"
        });
        pila.combo("Super+f");
        pila.wait("fullscreen on A", |s| {
            geometry_in(s, "a") == (0, 0, 1280, 800)
        });
        pila.combo("Super+Shift+o");
        pila.wait("fullscreen on B", |s| {
            geometry_in(s, "a") == (1280, 0, 1024, 768)
        });
        pila.combo("Super+f");
        pila.wait("resnapped on B", |s| {
            let a = window_in(s, "a").unwrap();
            a["snapped"] == "left" && rect(&a["geometry"]) == (1280, BAR, 512, 768 - BAR)
        });
        pila.combo("Super+Left");
        let state = pila.wait("unsnapped on B", |s| {
            let a = window_in(s, "a").unwrap();
            a["snapped"].is_null() && a["geometry"]["w"] == 400
        });
        let (x, y, w, h) = geometry_in(&state, "a");
        assert!(
            x >= 1280 && x + w <= 1280 + 1024 && y >= BAR && y + h <= 768,
            "unsnapped on B: {x},{y} {w}x{h}"
        );
    }
}

/// Editing a monitor's section leaves alone what a tool set for another one
/// that doesn't say which it is (no EDID), though the edited one was once on
/// its connector.
#[test]
fn editing_a_section_keeps_a_tools_setting_of_a_monitor_without_edid() {
    let mut pila = with_monitor_on("B", "[[output]]\nname = \"GSM 27GL850\"\nscale = 2.0\n");
    pila.wait("the monitor at 2", |s| scale_of(s, "B") == 2.0);
    let scale_b = |pila: &mut TestPila, scale: f64| {
        let (client, manager) = manager(pila);
        let cfg = configuration(&client, &manager);
        let setup = cfg.enable_head(&head(&client, "B"), &client.qh, "config_head".into());
        setup.set_scale(scale);
        cfg.enable_head(&head(&client, "A"), &client.qh, "config_head".into());
        cfg.apply();
        client.flush();
        client.wait_logged("config", "Succeeded");
        pila.wait("B's new scale", |s| scale_of(s, "B") == scale);
    };
    scale_b(&mut pila, 1.5);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.request(json!({ "cmd": "output_add", "spec": "B:1024x768" }));
    pila.wait("another B", |s| s["outputs"].as_array().unwrap().len() == 2);
    scale_b(&mut pila, 1.75);
    pila.write_config("[[output]]\nname = \"GSM 27GL850\"\nscale = 1.25\n");
    assert!(pila.msg(&["action", "reload-config"]).status.success());
    assert_eq!(scale_of(&pila.settle(), "B"), 1.75);
}

/// A tool that wants no more events (`stop`) can still finish the
/// configuration it was building, modes included.
#[test]
fn a_configuration_goes_on_after_its_manager_stops() {
    let mut pila = two_outputs();
    let (client, manager) = manager(&pila);
    let a = head(&client, "A");
    let b = head(&client, "B");
    let extra = mode(&client, &a, (1024, 768));
    let cfg = configuration(&client, &manager);
    let setup = cfg.enable_head(&a, &client.qh, "config_head".into());
    cfg.enable_head(&b, &client.qh, "config_head".into());
    manager.stop();
    setup.set_mode(&extra);
    cfg.apply();
    client.flush();
    client.wait_logged("config", "Succeeded");
    pila.wait("A's new mode", |s| s["outputs"][0]["mode"]["w"] == 1024);
}
