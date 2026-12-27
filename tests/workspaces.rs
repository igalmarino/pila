//! Workspaces: switching, moving windows, keyboard bindings, the count.

mod common;

use common::client::Ev;
use common::*;

fn visible(state: &Value) -> Vec<String> {
    stacking(state)
}

#[test]
fn switching_parks_the_windows_and_brings_them_back() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    pila.combo("Super+2");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    let a = window_in(&state, "a").unwrap();
    assert_eq!(a["mapped"], false);
    assert_eq!(a["workspace"], 1);
    assert!(state["focused"].is_null());
    assert!(visible(&state).is_empty());
    pila.combo("Super+1");
    let state = pila.wait_focus("a");
    assert_eq!(state["workspace"], 1);
    assert_eq!(geometry_in(&state, "a"), before);
}

#[test]
fn a_window_opens_on_the_active_workspace() {
    let mut pila = TestPila::start();
    pila.combo("Super+3");
    pila.wait("workspace 3", |s| s["workspace"] == 3);
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    assert_eq!(pila.window("a")["workspace"], 3);
    pila.combo("Super+1");
    let state = pila.wait("workspace 1", |s| s["workspace"] == 1);
    assert_eq!(window_in(&state, "a").unwrap()["mapped"], false);
}

#[test]
fn mod_shift_digit_moves_the_focused_window_and_stays() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client.window("b").create();
    pila.wait_focus("b");
    pila.combo("Super+Shift+2");
    let state = pila.wait_focus("a");
    assert_eq!(state["workspace"], 1);
    let b = window_in(&state, "b").unwrap();
    assert_eq!(b["workspace"], 2);
    assert_eq!(b["mapped"], false);
    pila.combo("Super+2");
    let state = pila.wait_focus("b");
    assert_eq!(visible(&state), vec!["b"]);
}

#[test]
fn page_keys_step_without_wrapping() {
    let mut pila = TestPila::with_config("workspaces = 3\n");
    pila.combo("Super+Page_Up");
    pila.stays("still on 1", std::time::Duration::from_millis(100), |s| {
        s["workspace"] == 1
    });
    pila.combo("Super+Page_Down");
    pila.wait("2", |s| s["workspace"] == 2);
    pila.combo("Super+Page_Down");
    pila.wait("3", |s| s["workspace"] == 3);
    pila.combo("Super+Page_Down");
    pila.stays("still on 3", std::time::Duration::from_millis(100), |s| {
        s["workspace"] == 3
    });
    pila.combo("Super+Page_Up");
    pila.wait("2", |s| s["workspace"] == 2);
}

#[test]
fn mod_shift_page_keys_move_the_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+Page_Down");
    pila.wait("a on 2", |s| window_in(s, "a").unwrap()["workspace"] == 2);
    pila.combo("Super+Page_Down");
    pila.wait_focus("a");
    pila.combo("Super+Shift+Page_Up");
    pila.wait("a on 1", |s| window_in(s, "a").unwrap()["workspace"] == 1);
    assert_eq!(pila.state()["workspace"], 2);
}

/// `move-to-workspace <n> follow` moves the focused window and goes along
/// with it: the view is on that workspace, the window still focused; the
/// other windows stay where they were.
#[test]
fn moving_a_window_with_follow_takes_the_view_along() {
    let mut pila = TestPila::with_config(
        "[bindings]\n\"Mod+F2\" = \"move-to-workspace 3 follow\"\n\
         \"Mod+F3\" = \"move-to-workspace-prev follow\"\n",
    );
    let client = pila.client();
    client.window("b").create();
    pila.wait_focus("b");
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+F2");
    let state = pila.wait("on 3 with a", |s| {
        s["workspace"] == 3 && s["focused"] == "a"
    });
    assert_eq!(window_in(&state, "a").unwrap()["workspace"], 3);
    assert_eq!(window_in(&state, "b").unwrap()["workspace"], 1);
    pila.combo("Super+F3");
    let state = pila.wait("on 2 with a", |s| {
        s["workspace"] == 2 && s["focused"] == "a"
    });
    assert_eq!(window_in(&state, "a").unwrap()["workspace"], 2);
}

/// `workspace back` goes to the workspace shown before this one, and
/// again back: a toggle between the last two. With none before, nothing.
/// `move-to-workspace back` sends the window there.
#[test]
fn workspace_back_toggles_between_the_last_two() {
    let mut pila = TestPila::with_config(
        "[bindings]\n\"Mod+F1\" = \"workspace back\"\n\
         \"Mod+F2\" = \"move-to-workspace back\"\n",
    );
    pila.combo("Super+F1");
    pila.stays("still on 1", std::time::Duration::from_millis(200), |s| {
        s["workspace"] == 1
    });
    pila.combo("Super+3");
    pila.wait("3", |s| s["workspace"] == 3);
    pila.combo("Super+1");
    pila.wait("1", |s| s["workspace"] == 1);
    pila.combo("Super+F1");
    pila.wait("back on 3", |s| s["workspace"] == 3);
    pila.combo("Super+F1");
    pila.wait("back on 1", |s| s["workspace"] == 1);
    pila.combo("Super+4");
    pila.wait("4", |s| s["workspace"] == 4);
    pila.combo("Super+F1");
    pila.wait("back on 1 again", |s| s["workspace"] == 1);

    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+F2");
    let state = pila.wait("a on 4", |s| window_in(s, "a").unwrap()["workspace"] == 4);
    assert_eq!(state["workspace"], 1);
}

/// Mod with a mouse wheel notch: down is the next workspace, up the
/// previous; the window under the pointer never sees those notches. With no
/// cooldown, every notch counts, two in one event too.
#[test]
fn mod_wheel_steps_through_workspaces_and_the_window_doesnt_see_it() {
    let mut pila = TestPila::with_config("workspaces = 3\n[input]\nwheel-binding-cooldown = 0\n");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));

    pila.key_press("Super_L");
    pila.scroll("wheel", 0.0, 1.0);
    pila.wait("2", |s| s["workspace"] == 2);
    pila.scroll("wheel", 0.0, 1.0);
    pila.wait("3", |s| s["workspace"] == 3);
    pila.scroll("wheel", 0.0, 1.0);
    pila.stays("still on 3", std::time::Duration::from_millis(100), |s| {
        s["workspace"] == 3
    });
    pila.scroll("wheel", 0.0, -2.0);
    pila.wait("1, two notches up", |s| s["workspace"] == 1);
    pila.key_release("Super_L");
    client.roundtrip();
    let scrolled = |e: &Ev| matches!(e, Ev::Axis { .. } | Ev::AxisV120 { .. });
    assert!(
        !client.events().iter().any(scrolled),
        "{:?}",
        client.events()
    );

    // Without Mod the wheel scrolls the window, and the workspace stays.
    pila.scroll("wheel", 0.0, 1.0);
    client.wait("a wheel notch", |s| s.events.iter().any(scrolled));
    assert_eq!(pila.state()["workspace"], 1);
}

/// A high-resolution wheel sends parts of a notch: a whole one switches
/// once; turning back starts over.
#[test]
fn a_high_resolution_wheel_switches_once_a_notch() {
    let mut pila = TestPila::start();
    pila.key_press("Super_L");
    pila.scroll("wheel", 0.0, 0.5);
    pila.stays(
        "half a notch: still on 1",
        std::time::Duration::from_millis(100),
        |s| s["workspace"] == 1,
    );
    pila.scroll("wheel", 0.0, 0.5);
    pila.wait("a whole notch: 2", |s| s["workspace"] == 2);
    pila.scroll("wheel", 0.0, 0.75);
    pila.scroll("wheel", 0.0, -0.5);
    pila.scroll("wheel", 0.0, 0.5);
    pila.stays(
        "the way back started over: still on 2",
        std::time::Duration::from_millis(100),
        |s| s["workspace"] == 2,
    );
    pila.key_release("Super_L");
}

/// A quick turn of the wheel is several notches at once: by default the
/// first one switches and the rest, inside the cooldown, are dropped.
#[test]
fn a_flick_of_the_wheel_switches_one_workspace() {
    let mut pila = TestPila::with_config("workspaces = 9\n");
    pila.key_press("Super_L");
    pila.scroll("wheel", 0.0, 4.0);
    pila.wait("2", |s| s["workspace"] == 2);
    pila.stays(
        "the other notches were dropped",
        std::time::Duration::from_millis(100),
        |s| s["workspace"] == 2,
    );
    pila.key_release("Super_L");
}

/// `wheel-binding-cooldown`: notches inside it are dropped, and still don't
/// reach the window; past it the next notch runs the binding again.
#[test]
fn wheel_binding_cooldown_drops_the_notches_inside_it() {
    let mut pila = TestPila::with_config("workspaces = 9\n[input]\nwheel-binding-cooldown = 600\n");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));

    pila.key_press("Super_L");
    let started = std::time::Instant::now();
    for _ in 0..4 {
        pila.scroll("wheel", 0.0, 1.0);
    }
    pila.wait("2", |s| s["workspace"] == 2);
    assert!(
        started.elapsed() < std::time::Duration::from_millis(400),
        "too slow to stay inside the cooldown"
    );
    pila.stays("still on 2", std::time::Duration::from_millis(100), |s| {
        s["workspace"] == 2
    });
    // Letting the cooldown run out is the point here, not waiting for
    // something to happen.
    std::thread::sleep(std::time::Duration::from_millis(600));
    pila.scroll("wheel", 0.0, 1.0);
    pila.wait("3", |s| s["workspace"] == 3);
    pila.key_release("Super_L");
    client.roundtrip();
    let scrolled = |e: &Ev| matches!(e, Ev::Axis { .. } | Ev::AxisV120 { .. });
    assert!(
        !client.events().iter().any(scrolled),
        "{:?}",
        client.events()
    );
}

#[test]
fn mod_shift_wheel_moves_the_focused_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.key_press("Super_L");
    pila.key_press("Shift_L");
    pila.scroll("wheel", 0.0, 1.0);
    pila.wait("a on 2", |s| window_in(s, "a").unwrap()["workspace"] == 2);
    pila.key_release("Shift_L");
    pila.key_release("Super_L");
    assert_eq!(pila.state()["workspace"], 1);
}

#[test]
fn the_most_recent_window_of_a_workspace_gets_focus_back() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client.window("b").create();
    pila.wait_focus("b");
    pila.click_at(445.0, 270.0);
    pila.wait_focus("a");
    pila.combo("Super+2");
    pila.wait("2", |s| s["workspace"] == 2);
    pila.combo("Super+1");
    let state = pila.wait_focus("a");
    // Stacking order is kept too.
    assert_eq!(visible(&state), vec!["b", "a"]);
}

#[test]
fn a_window_being_dragged_comes_along() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.move_to(500.0, 300.0);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.key("2");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    let a = window_in(&state, "a").unwrap();
    assert_eq!(a["mapped"], true);
    assert_eq!(a["workspace"], 2);
    pila.release("left");
    pila.key_release("Super");
    pila.combo("Super+1");
    let state = pila.wait("workspace 1", |s| s["workspace"] == 1);
    assert_eq!(window_in(&state, "a").unwrap()["mapped"], false);
}

/// A window dragged to another workspace brings its dialogs along, as
/// sending it there does (`move_window_to_workspace`): none is left parked
/// on the workspace it left.
#[test]
fn a_window_being_dragged_brings_its_dialogs_along() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let parent = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let toplevel = client.toplevel(parent);
    client
        .window("palette")
        .size(100, 80)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    pila.wait_focus("palette");
    let (x, y, _, h) = pila.geometry("a");
    // A corner of a clear of the palette (centered over it).
    pila.click_at((x + 10) as f64, (y + h - 10) as f64);
    pila.wait_focus("a");
    pila.move_to((x + 10) as f64, (y + h - 10) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.key("2");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    pila.release("left");
    pila.key_release("Super");
    let palette = window_in(&state, "palette").unwrap();
    assert_eq!(palette["workspace"], 2, "{state}");
    assert_eq!(palette["mapped"], true);
}

#[test]
fn a_dragged_window_cant_be_sent_away() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.move_to(500.0, 300.0);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.key_press("Shift");
    pila.key("2");
    pila.key_release("Shift");
    pila.stays("a stays", std::time::Duration::from_millis(100), |s| {
        window_in(s, "a").unwrap()["workspace"] == 1
    });
    pila.release("left");
    pila.key_release("Super");
}

#[test]
fn fewer_workspaces_after_a_reload_bring_windows_to_the_last_one() {
    let mut pila = TestPila::with_config("workspaces = 4\n");
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+4");
    pila.wait("a on 4", |s| window_in(s, "a").unwrap()["workspace"] == 4);
    pila.combo("Super+3");
    pila.wait("3", |s| s["workspace"] == 3);
    pila.write_config("workspaces = 2\n");
    let state = pila.wait("2 workspaces", |s| s["workspaces"] == 2);
    // The active one is gone: the last one left is shown.
    let state = if state["workspace"] == 2 {
        state
    } else {
        pila.wait("workspace 2", |s| s["workspace"] == 2)
    };
    let a = window_in(&state, "a").unwrap();
    assert_eq!(a["workspace"], 2);
}

/// The window on screen when its workspace goes comes along to the last one
/// left, on screen: switching away first parked it on the workspace that
/// went, out of reach.
#[test]
fn fewer_workspaces_bring_the_windows_on_screen_to_the_last_one() {
    let mut pila = TestPila::with_config("workspaces = 4\n");
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+4");
    pila.wait("a on 4", |s| window_in(s, "a").unwrap()["workspace"] == 4);
    pila.combo("Super+4");
    pila.wait_focus("a");
    pila.write_config("workspaces = 2\n");
    pila.wait("2 workspaces, on 2", |s| {
        s["workspaces"] == 2 && s["workspace"] == 2
    });
    let state = pila.settle();
    let a = window_in(&state, "a").unwrap();
    assert_eq!(a["workspace"], 2);
    assert_eq!(a["mapped"], true);
    assert_eq!(state["focused"], "a");
}

/// The window that had the focus on a workspace that goes keeps it on the
/// last one left, where another window already is: showing that workspace
/// focuses its own window first, the most recent there.
#[test]
fn fewer_workspaces_keep_the_focus_on_the_window_that_came_along() {
    let mut pila = TestPila::with_config("workspaces = 4\n");
    let client = pila.client();
    client.window("b").create();
    pila.wait_focus("b");
    pila.combo("Super+Shift+2");
    pila.wait("b on 2", |s| window_in(s, "b").unwrap()["workspace"] == 2);
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+4");
    pila.wait("a on 4", |s| window_in(s, "a").unwrap()["workspace"] == 4);
    pila.combo("Super+4");
    pila.wait_focus("a");
    pila.write_config("workspaces = 2\n");
    pila.wait("2 workspaces, on 2", |s| {
        s["workspaces"] == 2 && s["workspace"] == 2
    });
    let state = pila.settle();
    for app_id in ["a", "b"] {
        let window = window_in(&state, app_id).unwrap();
        assert_eq!(window["workspace"], 2, "{app_id}");
        assert_eq!(window["mapped"], true, "{app_id}");
    }
    assert_eq!(state["focused"], "a");
    let stack = |app_id| window_in(&state, app_id).unwrap()["stack"].as_i64();
    assert!(stack("a") > stack("b"), "the focused window isn't on top");
}

/// The windows on screen stay on screen when their workspace goes: nothing
/// slides, where a switch to another workspace slides them out. (Animated:
/// the test config turns animations off.)
#[test]
fn fewer_workspaces_dont_slide_the_windows_that_come_along() {
    let mut pila = TestPila::with_config("workspaces = 4\n[animations]\nenabled = true\n");
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+4");
    pila.wait("a on 4", |s| window_in(s, "a").unwrap()["workspace"] == 4);
    pila.combo("Super+4");
    pila.wait_focus("a");
    pila.wait("the slide to 4 over", |s| s["animations"]["slide"] == false);
    pila.write_config("workspaces = 2\n[animations]\nenabled = true\n");
    let state = pila.wait("2 workspaces, on 2", |s| {
        s["workspaces"] == 2 && s["workspace"] == 2
    });
    assert_eq!(state["animations"]["slide"], false, "the windows slid");
    assert_eq!(pila.settle()["focused"], "a");
}

#[test]
fn a_minimized_window_keeps_its_workspace() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    pila.combo("Super+2");
    pila.wait("2", |s| s["workspace"] == 2);
    // Mod+Tab lists only the active workspace.
    pila.combo("Super+Tab");
    let state = pila.settle();
    assert!(state["focused"].is_null());
    assert_eq!(window_in(&state, "a").unwrap()["workspace"], 1);
}

/// Mod+dragging a window, Mod with a wheel notch goes to the next workspace
/// and the window comes along, still in the drag; the window it was over
/// stays behind and sees neither the notch nor a touchpad pinch made during
/// the drag (the move's grab keeps them from the clients).
#[test]
fn a_window_dragged_with_mod_comes_along_to_the_workspace_the_wheel_picks() {
    use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;
    let mut pila = TestPila::with_config("workspaces = 2\n[input]\nwheel-binding-cooldown = 0\n");
    let client = pila.client();
    client.window("under").size(800, 600).create();
    pila.wait_focus("under");
    client.window("dragged").size(300, 200).create();
    pila.wait_focus("dragged");
    let gestures: ZwpPointerGesturesV1 = client.bind("zwp_pointer_gestures_v1", 3);
    let pointer = client.lock().pointer.clone().expect("a pointer");
    gestures.get_pinch_gesture(&pointer, &client.qh, "pinch".into());
    client.flush();
    client.roundtrip();
    let (x, y, w, h) = pila.geometry("dragged");
    pila.move_to((x + w / 2) as f64, (y + h / 2) as f64);
    pila.settle();
    client.roundtrip();

    pila.key_press("Super_L");
    pila.press("left");
    pila.wait("a move", |s| s["pointer"]["grab"] == "move");
    pila.move_by(40.0, 20.0);
    client.clear_events();
    pila.scroll("wheel", 0.0, 1.0);
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    pila.gesture(json!({ "kind": "pinch", "phase": "begin", "fingers": 2 }));
    pila.gesture(json!({ "kind": "pinch", "phase": "end" }));
    pila.move_by(10.0, 10.0);
    let dragged_x = |s: &Value| {
        s["windows"].as_array().and_then(|windows| {
            let window = windows.iter().find(|w| w["app_id"] == "dragged")?;
            Some(rect(&window["geometry"]).0)
        })
    };
    pila.wait("still dragged, on 2", |s| {
        s["pointer"]["grab"] == "move" && dragged_x(s) == Some(x + 50)
    });
    assert_eq!(pila.window("dragged")["workspace"], 2);
    pila.release("left");
    pila.key_release("Super_L");
    pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    assert_eq!(pila.window("dragged")["workspace"], 2);
    assert_eq!(pila.window("under")["workspace"], 1);
    client.roundtrip();
    let scrolled = |e: &Ev| matches!(e, Ev::Axis { .. } | Ev::AxisV120 { .. });
    assert!(
        !client.events().iter().any(scrolled),
        "{:?}",
        client.events()
    );
    assert!(
        !client.has_logged("pinch", "Begin"),
        "a pinch reached a window"
    );
}

/// A token for a launch, as Pila hands a program it starts one: Mod+x
/// writes it to `token` (on the workspace active then).
const LAUNCH: &str =
    "[bindings]\n\"Mod+x\" = \"spawn printf %s \\\"$XDG_ACTIVATION_TOKEN\\\" > $XDG_RUNTIME_DIR/token\"\n";

/// An app launched on one workspace that opens its window after the user
/// went to another (a slow app) opens it where it was launched, without
/// taking the user there: GTK and Qt activate their first window with the
/// launch's token, before it maps.
#[test]
fn a_window_opens_on_the_workspace_it_was_launched_from() {
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
    let mut pila = TestPila::with_config(LAUNCH);
    pila.combo("Super+x");
    let token = pila.wait_file("token");
    pila.combo("Super+2");
    pila.wait("on workspace 2", |s| s["workspace"] == 2);
    let app = pila.client();
    let activation: XdgActivationV1 = app.bind("xdg_activation_v1", 1);
    app.window("slow")
        .surface_before_commit(|surface| activation.activate(token.clone(), surface))
        .create();
    let state = pila.wait("the window on workspace 1", |s| {
        window_in(s, "slow").is_some_and(|w| w["workspace"] == 1)
    });
    assert_eq!(state["workspace"], 2, "{state}");
    assert!(state["focused"].is_null(), "{state}");
    // Without a launch's token, a window opens where the user is.
    app.window("here").create();
    let state = pila.wait_focus("here");
    assert_eq!(window_in(&state, "here").unwrap()["workspace"], 2);
}

/// A window parked on another workspace that becomes transient for a parent
/// on all workspaces inherits `all-workspaces` and unparks onto the active
/// workspace instead of staying parked.
#[test]
fn setting_a_parked_window_transient_for_an_all_workspaces_parent_unparks_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let parent = client.window("parent").size(400, 300).create();
    pila.wait_focus("parent");
    pila.combo("Super+p");
    pila.wait("parent on all workspaces", |s| {
        window_in(s, "parent").unwrap()["all_workspaces"] == true
    });
    let child = client.window("child").size(200, 150).create();
    pila.wait_focus("child");
    pila.combo("Super+Shift+2");
    pila.wait("child parked on 2", |s| {
        let c = window_in(s, "child").unwrap();
        c["workspace"] == 2 && c["mapped"] == false
    });
    let parent_toplevel = client.toplevel(parent);
    client.request(child, |t| t.set_parent(Some(&parent_toplevel)));
    client.flush();
    let state = pila.wait("child unparked on active workspace", |s| {
        let c = window_in(s, "child").unwrap();
        c["all_workspaces"] == true && c["mapped"] == true
    });
    assert_eq!(window_in(&state, "child").unwrap()["workspace"], 1);
}

/// Dragging a parent window across workspaces brings its minimized transient
/// child's workspace along so the child isn't stranded on the old workspace.
#[test]
fn dragging_a_parent_to_another_workspace_brings_its_minimized_child_along() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let parent = client.window("parent").size(400, 300).create();
    pila.wait_focus("parent");
    let toplevel = client.toplevel(parent);
    let child = client
        .window("child")
        .size(200, 150)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    pila.wait_focus("child");
    client.request(child, |t| t.set_minimized());
    pila.wait("child minimized", |s| {
        window_in(s, "child").unwrap()["minimized"] == true
    });
    pila.wait_focus("parent");
    let (x, y, ..) = pila.geometry("parent");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super_L");
    pila.press("left");
    pila.wait("move grab", |s| s["pointer"]["grab"] == "move");
    pila.key("2");
    pila.wait("on workspace 2", |s| s["workspace"] == 2);
    pila.release("left");
    pila.key_release("Super_L");
    pila.wait("grab ended", |s| s["pointer"]["grabbed"] == false);
    assert_eq!(pila.window("parent")["workspace"], 2);
    assert_eq!(pila.window("child")["workspace"], 2);
}

/// A window that left the screen while it was dragged (unmapped by its app,
/// or minimized), its button still held, isn't taken along to another
/// workspace: the window there gets the keyboard, not the one that's gone.
#[test]
fn a_window_gone_mid_drag_doesnt_take_the_focus_on_another_workspace() {
    for minimized in [true, false] {
        let mut pila = TestPila::start();
        let client = pila.client();
        pila.combo("Super+2");
        client.window("there").size(400, 300).create();
        pila.wait_focus("there");
        pila.combo("Super+1");
        let dragged = client.window("dragged").size(400, 300).create();
        pila.wait_focus("dragged");
        let (x, y, ..) = pila.geometry("dragged");
        pila.move_to((x + 100) as f64, (y + 100) as f64);
        pila.key_press("Super_L");
        pila.press("left");
        pila.wait("move grab", |s| s["pointer"]["grab"] == "move");
        if minimized {
            client.request(dragged, |t| t.set_minimized());
            pila.wait("minimized", |s| {
                window_in(s, "dragged").unwrap()["minimized"] == true
            });
        } else {
            client.unmap(dragged);
            pila.wait("unmapped", |s| window_in(s, "dragged").is_none());
        }
        pila.key("2");
        let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
        assert_eq!(state["focused"], "there", "minimized: {minimized}");
        if minimized {
            assert_eq!(pila.window("dragged")["workspace"], 1);
        }
        pila.release("left");
        pila.key_release("Super_L");
        pila.wait("grab ended", |s| s["pointer"]["grabbed"] == false);
    }
}
