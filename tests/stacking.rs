//! Windows kept above the others or on all workspaces, moving windows and
//! focus between outputs, snapping to quarters, showing the desktop.

mod common;

use common::client::{states, Decorations};
use common::protocols::LayerSpec;
use common::*;
use wayland_protocols::xdg::dialog::v1::client::xdg_wm_dialog_v1::XdgWmDialogV1;
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
};

const SLOW: &str = "[animations]\nenabled = true\nslowness = 4\n";

fn top(state: &Value) -> String {
    stacking(state).last().cloned().unwrap_or_default()
}

fn two_outputs(config: &str) -> TestPila {
    TestPila::start_with(Options {
        config: config.into(),
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    })
}

/// `pin` kept above the others by its binding, then `other` opened and focused.
fn pinned_and_other(pila: &mut TestPila, client: &Client) {
    client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    pila.combo("Super+t");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["always_on_top"] == true
    });
    client.window("other").size(600, 400).create();
    pila.wait_focus("other");
}

/// A fullscreen window goes above the windows kept on top of its output
/// only while it's on one: once every output is gone, those go back above
/// it (found by `random_sequences`).
/// `focus-output` focuses the regular window on top there, not one kept on
/// top above it (a picture in picture the next key would reach), as
/// lowering a window does; one kept on top is focused if it's all there is.
#[test]
fn focus_output_passes_over_a_window_kept_on_top() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    pila.move_to(1920.0, 400.0);
    client.window("work").create();
    pila.wait_focus("work");
    client.window("pip").size(300, 200).create();
    pila.wait_focus("pip");
    pila.combo("Super+t");
    pila.wait("pip on top", |s| {
        window_in(s, "pip").unwrap()["always_on_top"] == true
    });
    pila.move_to(640.0, 400.0);
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+o");
    pila.wait_focus("work");
}

#[test]
fn windows_kept_on_top_go_back_above_a_fullscreen_one_left_with_no_output() {
    let mut pila = two_outputs("");
    let client = pila.client();
    client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    pila.combo("Super+t");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["always_on_top"] == true
    });
    pila.request(json!({ "cmd": "output_remove", "name": "A" }));
    pila.wait("one output", |s| {
        s["outputs"].as_array().unwrap().len() == 1
    });
    client.window("full").fullscreen().create();
    pila.wait_focus("full");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("no output", |s| s["outputs"].as_array().unwrap().is_empty());
    pila.wait("pin on top", |s| top(s) == "pin");
}

/// A fullscreen window sent to a smaller output goes above only the windows
/// kept on top of that one, once it has its new size: those of the output
/// it left go back above it (found by `random_sequences`).
#[test]
fn windows_kept_on_top_go_back_above_a_fullscreen_one_sent_to_a_smaller_output() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1024x768,B:1920x1080".into()),
        ..Options::default()
    });
    pila.combo("Super+o");
    let client = pila.client();
    client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    assert_eq!(window_in(&pila.state(), "pin").unwrap()["output"], "B");
    pila.combo("Super+t");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["always_on_top"] == true
    });
    client.window("full").fullscreen().create();
    pila.wait_focus("full");
    pila.wait("full on top", |s| top(s) == "full");
    pila.combo("Super+Shift+o");
    pila.wait("full on A", |s| {
        window_in(s, "full").unwrap()["output"] == "A"
    });
    pila.wait("pin on top", |s| top(s) == "pin");
}

#[test]
fn a_window_on_top_stays_above_one_that_opens_and_takes_the_focus() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pinned_and_other(&mut pila, &client);
    assert_eq!(top(&pila.state()), "pin");
    assert_eq!(pila.state()["focused"], "other");
}

#[test]
fn closing_a_window_focuses_the_one_used_before_not_the_one_on_top() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pinned_and_other(&mut pila, &client);
    let b = client.window("b").size(500, 300).create();
    pila.wait_focus("b");
    client.destroy(b);
    pila.wait("b gone", |s| window_in(s, "b").is_none());
    pila.wait_focus("other");
    assert_eq!(top(&pila.state()), "pin");
}

#[test]
fn a_launcher_going_away_gives_the_keyboard_back_to_the_window_used_before() {
    use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;
    let mut pila = TestPila::start();
    let client = pila.client();
    pinned_and_other(&mut pila, &client);
    let (launcher, layer) = client.layer_surface(
        "launcher",
        &LayerSpec {
            layer: Layer::Overlay,
            keyboard: KeyboardInteractivity::Exclusive,
            ..LayerSpec::default()
        },
        [255, 0, 0, 255],
    );
    client.wait_surface_configured(launcher);
    pila.wait("the launcher has the keyboard", |s| {
        s["keyboard_focus"] == "layer:launcher"
    });
    layer.destroy();
    client.wl_surface_of(launcher).destroy();
    client.flush();
    pila.wait("a window has the keyboard", |s| s["focused"].is_string());
    assert_eq!(pila.state()["focused"], "other");
}

#[test]
fn unlocking_gives_the_keyboard_back_to_the_window_used_before() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pinned_and_other(&mut pila, &client);
    let locker = pila.client();
    let lock = locker.lock_session();
    let surf = locker.lock_surface(&lock, "HEADLESS-1", [255, 10, 20, 30]);
    locker.wait_surface_configured(surf);
    locker.wait_logged("lock", "Locked");
    pila.wait("locked", |s| {
        s["locked"] == true && s["lock_pending"] == false
    });
    lock.unlock_and_destroy();
    locker.flush();
    pila.wait("unlocked", |s| s["locked"] == false);
    pila.wait("a window has the keyboard", |s| s["focused"].is_string());
    assert_eq!(pila.state()["focused"], "other");
}

#[test]
fn a_window_on_top_stays_above_whatever_moves_the_others() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pinned_and_other(&mut pila, &client);
    let check = |pila: &mut TestPila, what: &str| {
        pila.settle();
        assert_eq!(top(&pila.state()), "pin", "after {what}");
    };

    let (x, y, ..) = pila.geometry("other");
    pila.click_at((x + 5) as f64, (y + 395) as f64);
    check(&mut pila, "a click on the other");

    pila.combo("Super+Shift+Right");
    check(&mut pila, "a keyboard move");
    pila.combo("Super+Ctrl+Right");
    check(&mut pila, "a keyboard resize");
    pila.combo("Super+c");
    check(&mut pila, "centering");

    let (x, y, ..) = pila.geometry("other");
    pila.move_to((x + 5) as f64, (y - BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_by(30.0, 20.0);
    check(&mut pila, "a drag");
    pila.release("left");

    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        window_in(s, "other").unwrap()["snapped"] == "left"
    });
    check(&mut pila, "a snap");
    pila.combo("Super+Left");
    check(&mut pila, "an unsnap");

    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "other").unwrap()["maximized"] == true
    });
    check(&mut pila, "a maximize");
    pila.combo("Super+m");
    pila.wait("back", |s| {
        window_in(s, "other").unwrap()["maximized"] == false
    });
    check(&mut pila, "a restore");

    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "other").unwrap()["minimized"] == true
    });
    pila.combo("Super+Tab");
    check(&mut pila, "Mod+Tab");

    pila.combo("Super+2");
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    pila.combo("Super+1");
    pila.wait("workspace 1", |s| s["workspace"] == 1);
    check(&mut pila, "coming back from another workspace");
}

#[test]
fn a_window_on_top_can_stop_being_so() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pinned_and_other(&mut pila, &client);
    pila.combo("Super+Tab");
    pila.wait_focus("pin");
    pila.combo("Super+t");
    pila.wait("unmarked", |s| {
        window_in(s, "pin").unwrap()["always_on_top"] == false
    });
    pila.combo("Super+Tab");
    pila.wait_focus("other");
    assert_eq!(top(&pila.state()), "other");
}

#[test]
fn the_last_focused_of_two_windows_on_top_is_above() {
    let mut pila = TestPila::start();
    let client = pila.client();
    for name in ["one", "two"] {
        client.window(name).size(300, 200).create();
        pila.wait_focus(name);
        pila.combo("Super+t");
        pila.wait("marked", |s| {
            window_in(s, name).unwrap()["always_on_top"] == true
        });
    }
    client.window("other").size(600, 400).create();
    pila.wait_focus("other");
    assert_eq!(stacking(&pila.state()), ["other", "one", "two"]);
    // Back two steps by recent use: other, two, one.
    pila.key_press("Super");
    pila.key("Tab");
    pila.key("Tab");
    pila.key_release("Super");
    pila.wait_focus("one");
    assert_eq!(stacking(&pila.state()), ["other", "two", "one"]);
}

#[test]
fn a_dialog_of_a_window_on_top_comes_with_it_and_one_of_another_stays_below() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let pin = client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    pila.combo("Super+t");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["always_on_top"] == true
    });
    let parent = client.toplevel(pin);
    client
        .window("dialog")
        .size(100, 100)
        .before_commit(|t| t.set_parent(Some(&parent)))
        .create();
    pila.wait_focus("dialog");
    assert_eq!(
        window_in(&pila.state(), "dialog").unwrap()["always_on_top"],
        true
    );

    let other = client.window("other").size(600, 400).create();
    pila.wait_focus("other");
    assert_eq!(stacking(&pila.state()), ["other", "pin", "dialog"]);

    let parent = client.toplevel(other);
    client
        .window("own")
        .size(100, 100)
        .before_commit(|t| t.set_parent(Some(&parent)))
        .create();
    pila.wait_focus("own");
    assert_eq!(stacking(&pila.state()), ["other", "own", "pin", "dialog"]);
}

#[test]
fn a_click_on_a_window_on_top_goes_to_it() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"pin\"\nopen-always-on-top = true\nopen-size = [200, 200]\n\
         open-position = [100, 100]\ntitle-bar = false\n\
         [[window-rule]]\napp-id = \"other\"\nopen-size = [600, 400]\nopen-position = [50, 50]\n\
         title-bar = false\n",
    );
    let client = pila.client();
    client.window("pin").create();
    pila.wait_focus("pin");
    client.window("other").create();
    pila.wait_focus("other");
    pila.click_at(150.0, 150.0);
    pila.wait_focus("pin");
    pila.click_at(500.0, 300.0);
    pila.wait_focus("other");
    assert_eq!(top(&pila.state()), "pin");
}

#[test]
fn a_window_on_top_doesnt_bring_panels_back_over_a_fullscreen_one() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (panel, _) = client.layer_surface(
        "panel",
        &LayerSpec {
            layer: Layer::Top,
            anchor: Anchor::Top | Anchor::Left | Anchor::Right,
            size: (0, 30),
            ..LayerSpec::default()
        },
        [255, 0, 255, 0],
    );
    client.wait_surface_configured(panel);
    client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    pila.combo("Super+t");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["always_on_top"] == true
    });
    client.window("other").color([255, 255, 0, 0]).create();
    pila.wait_focus("other");
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "other").unwrap()["fullscreen"] == true
    });
    pila.settle();
    // Focused, the fullscreen window is above it (see
    // `a_window_on_top_stays_below_a_focused_fullscreen_window`); the pin
    // focused comes above it, and the panel stays covered.
    assert_eq!(top(&pila.state()), "other");
    pila.combo("Super+Tab");
    pila.wait_focus("pin");
    assert_eq!(top(&pila.state()), "pin");
    // The panel's place shows the fullscreen window, not the panel.
    pila.wait_pixel(1200.0, 10.0, [255, 0, 0, 255]);
}

/// A window kept on top (a picture-in-picture video) doesn't cover a
/// fullscreen window that has the focus (a game) on its output: it goes
/// below it, and back above once the fullscreen window loses the focus or
/// leaves fullscreen. One on another output stays above it all.
#[test]
fn a_window_on_top_stays_below_a_focused_fullscreen_window() {
    let mut pila = two_outputs("");
    let client = pila.client();
    pinned_and_other(&mut pila, &client);
    assert_eq!(window_in(&pila.state(), "pin").unwrap()["output"], "A");
    assert_eq!(window_in(&pila.state(), "other").unwrap()["output"], "A");
    pila.combo("Super+f");
    pila.wait("fullscreen above the window on top", |s| {
        window_in(s, "other").unwrap()["fullscreen"] == true && top(s) == "other"
    });
    // The window on top focused: above the fullscreen one again.
    pila.combo("Super+Tab");
    pila.wait_focus("pin");
    pila.wait("the window on top above", |s| top(s) == "pin");
    pila.combo("Super+Tab");
    pila.wait_focus("other");
    pila.wait("the fullscreen window above", |s| top(s) == "other");
    // Out of fullscreen, focused: the window on top is above it.
    pila.combo("Super+f");
    pila.wait("the window on top above", |s| {
        window_in(s, "other").unwrap()["fullscreen"] == false && top(s) == "pin"
    });
    // On the other output, the window on top stays above a fullscreen
    // window focused here.
    pila.combo("Super+Tab");
    pila.wait_focus("pin");
    pila.combo("Super+Shift+o");
    pila.wait("pin on B", |s| {
        window_in(s, "pin").unwrap()["output"] == "B"
    });
    pila.combo("Super+Tab");
    pila.wait_focus("other");
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "other").unwrap()["fullscreen"] == true
    });
    pila.settle();
    assert_eq!(top(&pila.state()), "pin");
}

#[test]
fn a_rule_keeps_a_window_on_top_from_the_start_and_a_reload_leaves_it() {
    let config = "[[window-rule]]\napp-id = \"pin\"\nopen-always-on-top = true\n";
    let mut pila = TestPila::with_config(config);
    let client = pila.client();
    client.window("pin").create();
    pila.wait_focus("pin");
    client.window("other").create();
    pila.wait_focus("other");
    assert_eq!(top(&pila.state()), "pin");
    // Applied when it opens, like the open-* properties.
    pila.write_config("workspaces = 5\n");
    pila.wait_log("config reloaded");
    assert_eq!(
        window_in(&pila.state(), "pin").unwrap()["always_on_top"],
        true
    );
}

#[test]
fn a_window_on_all_workspaces_goes_along_above_what_comes_in() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("two").create();
    pila.wait_focus("two");
    pila.combo("Super+Shift+2");
    pila.wait("moved", |s| window_in(s, "two").unwrap()["workspace"] == 2);
    client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    pila.combo("Super+p");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["all_workspaces"] == true
    });
    let before = pila.geometry("pin");

    pila.combo("Super+2");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    assert_eq!(stacking(&state), ["two", "pin"]);
    assert_eq!(window_in(&state, "pin").unwrap()["mapped"], true);
    assert_eq!(window_in(&state, "pin").unwrap()["workspace"], 2);
    assert_eq!(geometry_in(&state, "pin"), before);
    // The focus goes to the workspace's own window.
    assert_eq!(state["focused"], "two");
    assert_eq!(window_in(&state, "two").unwrap()["mapped"], true);

    pila.combo("Super+3");
    let state = pila.wait("workspace 3", |s| s["workspace"] == 3);
    assert_eq!(stacking(&state), ["pin"]);
    assert_eq!(state["focused"], "pin", "it's all there is");
}

#[test]
fn a_rule_puts_a_window_on_all_workspaces_whatever_else_it_says() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"pin\"\nopen-on-all-workspaces = true\nopen-on-workspace = 3\n",
    );
    let client = pila.client();
    client.window("pin").create();
    pila.wait_focus("pin");
    pila.combo("Super+2");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    assert_eq!(stacking(&state), ["pin"]);
}

#[test]
fn sending_a_window_on_all_workspaces_to_one_leaves_it_there() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("pin").create();
    pila.wait_focus("pin");
    pila.combo("Super+p");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["all_workspaces"] == true
    });
    pila.combo("Super+Shift+3");
    let state = pila.wait("sent", |s| window_in(s, "pin").unwrap()["mapped"] == false);
    let pin = window_in(&state, "pin").unwrap();
    assert_eq!(pin["all_workspaces"], false);
    assert_eq!(pin["workspace"], 3);
}

/// The workspace shown is one as any other to be sent to; a dialog minimized
/// on another comes along.
#[test]
fn sending_a_window_on_all_workspaces_to_the_one_shown_leaves_it_there() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let pin = client.window("pin").create();
    pila.wait_focus("pin");
    let parent = client.toplevel(pin);
    client
        .window("dialog")
        .before_commit(|t| t.set_parent(Some(&parent)))
        .create();
    pila.wait_focus("dialog");
    pila.combo("Super+p");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["all_workspaces"] == true
    });
    pila.combo("Super+n");
    pila.wait_focus("pin");
    pila.combo("Super+2");
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    pila.wait_focus("pin");

    pila.combo("Super+Shift+2");
    let state = pila.wait("on this one alone", |s| {
        window_in(s, "pin").unwrap()["all_workspaces"] == false
    });
    assert_eq!(state["focused"], "pin");
    assert_eq!(window_in(&state, "pin").unwrap()["mapped"], true);
    for window in ["pin", "dialog"] {
        assert_eq!(window_in(&state, window).unwrap()["workspace"], 2);
    }
    pila.combo("Super+1");
    let state = pila.wait("workspace 1", |s| s["workspace"] == 1);
    assert_eq!(window_in(&state, "pin").unwrap()["mapped"], false);
    assert_eq!(window_in(&state, "pin").unwrap()["workspace"], 2);
}

#[test]
fn a_minimized_window_on_all_workspaces_comes_back_where_you_are() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("pin").create();
    pila.wait_focus("pin");
    pila.combo("Super+p");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["all_workspaces"] == true
    });
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "pin").unwrap()["minimized"] == true
    });
    pila.combo("Super+2");
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    pila.combo("Super+Tab");
    let state = pila.wait_focus("pin");
    assert_eq!(state["workspace"], 2);
    assert_eq!(window_in(&state, "pin").unwrap()["mapped"], true);
}

/// A window taken off all workspaces stays on the one shown with its
/// minimized dialog, wherever that was minimized.
#[test]
fn a_minimized_dialog_stays_with_its_window_taken_off_all_workspaces() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let pin = client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    pila.combo("Super+p");
    let parent = client.toplevel(pin);
    client
        .window("dialog")
        .size(200, 150)
        .before_commit(|t| t.set_parent(Some(&parent)))
        .create();
    pila.wait_focus("dialog");
    pila.combo("Super+n");
    pila.wait_focus("pin");
    pila.combo("Super+2");
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    pila.combo("Super+p");
    let state = pila.wait("off all of them", |s| {
        window_in(s, "pin").unwrap()["all_workspaces"] == false
    });
    for app in ["pin", "dialog"] {
        assert_eq!(window_in(&state, app).unwrap()["workspace"], 2, "{app}");
    }
}

#[test]
fn a_dialog_opened_from_a_window_on_all_workspaces_goes_along() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let pin = client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    pila.combo("Super+p");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["all_workspaces"] == true
    });
    let parent = client.toplevel(pin);
    client
        .window("dialog")
        .size(100, 100)
        .before_commit(|t| t.set_parent(Some(&parent)))
        .create();
    pila.wait_focus("dialog");
    pila.combo("Super+2");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    assert_eq!(stacking(&state), ["pin", "dialog"]);
}

#[test]
fn fewer_workspaces_leave_a_window_on_all_of_them_alone() {
    let mut pila = TestPila::with_config("workspaces = 5\n");
    let client = pila.client();
    client.window("pin").create();
    pila.wait_focus("pin");
    pila.combo("Super+p");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["all_workspaces"] == true
    });
    pila.combo("Super+5");
    pila.wait("workspace 5", |s| s["workspace"] == 5);
    pila.write_config("workspaces = 2\n");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    assert_eq!(stacking(&state), ["pin"]);
}

#[test]
fn a_window_on_all_workspaces_stays_put_during_a_slide() {
    let mut pila = TestPila::with_config(&format!(
        "{SLOW}[colors]\nbackground = \"#ffffff\"\n\
         [[window-rule]]\napp-id = \"pin\"\nopen-size = [200, 200]\nopen-position = [540, 300]\n\
         title-bar = false\nopen-on-all-workspaces = true\n\
         [[window-rule]]\napp-id = \"gone\"\nopen-size = [200, 200]\nopen-position = [100, 300]\n\
         title-bar = false\n",
    ));
    let client = pila.client();
    client.window("gone").color([255, 0, 0, 255]).create();
    pila.wait_focus("gone");
    client.window("pin").color([255, 255, 0, 0]).create();
    pila.wait_focus("pin");
    pila.settle();
    pila.combo("Super+2");
    pila.wait_log("starts what=\"workspace\"");
    let started = std::time::Instant::now();
    let mut samples = 0;
    while pila.state()["animations"]["running"] == true {
        assert!(started.elapsed() < TIMEOUT, "it never ended");
        assert_eq!(pila.pixel(640.0, 400.0), [255, 0, 0, 255], "it moved");
        samples += 1;
    }
    assert!(samples > 0, "no slide seen");
    pila.settle();
    assert_eq!(pila.pixel(640.0, 400.0), [255, 0, 0, 255]);
    assert_eq!(
        pila.pixel(200.0, 400.0),
        [255, 255, 255, 255],
        "gone slid away"
    );
}

#[test]
fn a_window_moves_to_the_next_output_and_back_around() {
    let mut pila = two_outputs("");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, w, h) = pila.geometry("a");
    pila.combo("Super+Shift+o");
    let state = pila.wait("on B", |s| window_in(s, "a").unwrap()["output"] == "B");
    assert_eq!(
        geometry_in(&state, "a"),
        (x + 1280, y, w, h),
        "the same place on the other output"
    );
    assert_eq!(state["focused"], "a");
    pila.combo("Super+Shift+o");
    let state = pila.wait("on A", |s| window_in(s, "a").unwrap()["output"] == "A");
    assert_eq!(geometry_in(&state, "a"), (x, y, w, h));
}

#[test]
fn a_bound_action_moves_a_window_to_the_previous_output() {
    let mut pila = two_outputs(
        "[bindings]\n\"Mod+Y\" = \"move-to-output prev\"\n\"Mod+U\" = \"focus-output-prev\"\n",
    );
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+y");
    pila.wait("on B", |s| window_in(s, "a").unwrap()["output"] == "B");
    pila.combo("Super+u");
    pila.wait("the pointer on B", |s| {
        s["pointer"]["x"].as_f64().unwrap() > 1280.0
    });
}

#[test]
fn a_window_too_big_for_the_next_output_stays_on_it() {
    let mut pila = TestPila::start_with(Options {
        config:
            "[[window-rule]]\napp-id = \"a\"\nopen-position = [600, 300]\nopen-size = [600, 400]\n"
                .into(),
        outputs: Some("A:1280x800,B:800x600".into()),
        ..Options::default()
    });
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+o");
    let state = pila.wait("on B", |s| window_in(s, "a").unwrap()["output"] == "B");
    let (x, y, w, h) = geometry_in(&state, "a");
    assert!(x >= 1280 && x + w <= 1280 + 800, "{x} {w}");
    assert!(y >= BAR && y + h <= 600, "{y} {h}");
}

#[test]
fn a_filled_window_fills_the_next_output_and_comes_back_there() {
    for (combo, field) in [("Super+m", "maximized"), ("Super+f", "fullscreen")] {
        let mut pila = two_outputs("");
        let client = pila.client();
        client.window("a").size(400, 300).create();
        pila.wait_focus("a");
        let (x, y, w, h) = pila.geometry("a");
        pila.combo(combo);
        pila.wait("filled", |s| window_in(s, "a").unwrap()[field] == true);
        pila.combo("Super+Shift+o");
        let state = pila.wait("on B", |s| {
            let a = window_in(s, "a").unwrap();
            a["output"] == "B" && a["geometry"]["w"] == 1280
        });
        assert_eq!(window_in(&state, "a").unwrap()[field], true);
        pila.combo(combo);
        let state = pila.wait("back", |s| {
            let a = window_in(s, "a").unwrap();
            a[field] == false && a["geometry"]["w"] == w
        });
        assert_eq!(geometry_in(&state, "a"), (x + 1280, y, w, h), "{field}");
    }
}

#[test]
fn a_snapped_window_snaps_to_the_same_side_of_the_next_output() {
    let mut pila = two_outputs("");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, w, h) = pila.geometry("a");
    pila.combo("Super+Right");
    pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["snapped"] == "right"
    });
    pila.combo("Super+Shift+o");
    let state = pila.wait("on B", |s| {
        let a = window_in(s, "a").unwrap();
        a["output"] == "B" && a["geometry"]["x"] == 1280 + 640
    });
    assert_eq!(window_in(&state, "a").unwrap()["snapped"], "right");
    pila.combo("Super+Right");
    pila.wait("unsnapped", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"].is_null() && rect(&a["geometry"]) == (x + 1280, y, w, h)
    });
}

#[test]
fn a_dialog_goes_to_the_next_output_with_its_window() {
    let mut pila = two_outputs("");
    let client = pila.client();
    let parent = client.window("parent").size(400, 300).create();
    pila.wait_focus("parent");
    let toplevel = client.toplevel(parent);
    client
        .window("dialog")
        .size(100, 100)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    pila.wait_focus("dialog");
    pila.combo("Super+Tab");
    let state = pila.state();
    let before = geometry_in(&state, "dialog");
    pila.combo("Super+Shift+o");
    let state = pila.wait("on B", |s| {
        window_in(s, "dialog").unwrap()["output"] == "B"
            && window_in(s, "parent").unwrap()["output"] == "B"
    });
    let after = geometry_in(&state, "dialog");
    assert_eq!(after.0, before.0 + 1280);
    assert_eq!(after.1, before.1);
}

/// Its minimized dialog too, filled or snapped or not: it comes back on
/// that output, fitted to it, and so do its size and place from before.
#[test]
fn a_minimized_dialog_goes_to_the_next_output_with_its_window() {
    let bar = BAR;
    for (combo, on_b) in [
        (None, None),
        (Some("Super+Right"), Some((1280 + 512, bar, 512, 768 - bar))),
        (Some("Super+m"), Some((1280, bar, 1024, 768 - bar))),
        (Some("Super+f"), Some((1280, 0, 1024, 768))),
    ] {
        let mut pila = TestPila::start_with(Options {
            outputs: Some("A:1280x800,B:1024x768".into()),
            ..Options::default()
        });
        let client = pila.client();
        let parent = client.window("parent").size(400, 300).create();
        pila.wait_focus("parent");
        let toplevel = client.toplevel(parent);
        client
            .window("dialog")
            .size(200, 150)
            .before_commit(|t| t.set_parent(Some(&toplevel)))
            .create();
        pila.wait_focus("dialog");
        let (x, y, w, h) = pila.geometry("dialog");
        if let Some(combo) = combo {
            pila.combo(combo);
            pila.wait("filled or snapped", |s| {
                geometry_in(s, "dialog") != (x, y, w, h)
            });
        }
        pila.combo("Super+n");
        pila.wait_focus("parent");
        pila.combo("Super+Shift+o");
        let state = pila.wait("the window on B", |s| {
            window_in(s, "parent").unwrap()["output"] == "B"
        });
        let dialog = window_in(&state, "dialog").unwrap();
        assert_eq!(dialog["minimized"], true, "{combo:?}: still minimized");
        assert_eq!(dialog["mapped"], false, "{combo:?}: still minimized");

        pila.combo("Super+Tab");
        pila.wait_focus("dialog");
        let floating = (x + 1280, y, w, h);
        let what = format!("{combo:?}: on B");
        pila.wait(&what, |s| {
            window_in(s, "dialog").unwrap()["output"] == "B"
                && geometry_in(s, "dialog") == on_b.unwrap_or(floating)
        });
        if let Some(combo) = combo {
            pila.combo(combo);
            pila.wait(&format!("{combo}: back at its size on B"), |s| {
                geometry_in(s, "dialog") == floating
            });
        }
    }
}

#[test]
fn outputs_of_other_scales_take_a_moved_window() {
    let mut pila = two_outputs("[[output]]\nname = \"B\"\nscale = 2\n");
    let client = pila.client();
    client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+o");
    let state = pila.wait("on B", |s| window_in(s, "a").unwrap()["output"] == "B");
    let (x, _, w, _) = geometry_in(&state, "a");
    assert!(x >= 1280 && x + w <= 1280 + 640, "{x} {w}");
}

#[test]
fn with_one_output_nothing_moves() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.state();
    pila.combo("Super+Shift+o");
    pila.combo("Super+o");
    pila.settle();
    let after = pila.state();
    assert_eq!(after["focused"], "a");
    assert_eq!(after["pointer"]["x"], before["pointer"]["x"]);
    assert_eq!(pila.geometry("a"), geometry_in(&before, "a"));
}

#[test]
fn focusing_an_output_moves_the_pointer_and_takes_its_top_window() {
    let mut pila = two_outputs("");
    let client = pila.client();
    client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+o");
    pila.wait("on B", |s| window_in(s, "a").unwrap()["output"] == "B");
    client.window("b").size(300, 200).create();
    pila.wait_focus("b");
    assert_eq!(pila.window("b")["output"], "A");

    pila.combo("Super+o");
    let state = pila.wait_focus("a");
    assert_eq!(state["pointer"]["x"].as_f64().unwrap(), 1280.0 + 640.0);
    assert_eq!(state["pointer"]["y"].as_f64().unwrap(), 400.0);

    pila.combo("Super+o");
    let state = pila.wait_focus("b");
    assert_eq!(state["pointer"]["x"].as_f64().unwrap(), 640.0);

    // An output without windows: nothing focused.
    pila.combo("Super+Shift+o");
    pila.wait("b on B", |s| window_in(s, "b").unwrap()["output"] == "B");
    let on_a = pila.state()["pointer"]["x"].as_f64().unwrap() < 1280.0;
    assert!(on_a);
    pila.combo("Super+o");
    pila.wait("pointer on B", |s| {
        s["pointer"]["x"].as_f64().unwrap() > 1280.0
    });
    pila.combo("Super+o");
    pila.wait("nothing focused", |s| s["focused"].is_null());
}

#[test]
fn the_quarters_take_a_quarter_of_the_output() {
    let bindings = "[bindings]\n\"Mod+1\" = \"snap-top-left\"\n\"Mod+2\" = \"snap-top-right\"\n\
                    \"Mod+3\" = \"snap-bottom-left\"\n\"Mod+4\" = \"snap-bottom-right\"\n";
    let mut pila = TestPila::with_config(bindings);
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    let (t, b, l, r) = (
        states::TILED_TOP,
        states::TILED_BOTTOM,
        states::TILED_LEFT,
        states::TILED_RIGHT,
    );
    for (combo, side, geometry, has, hasnt) in [
        (
            "Super+1",
            "top-left",
            (0, BAR, 640, 400 - BAR),
            [t, l],
            [b, r],
        ),
        (
            "Super+2",
            "top-right",
            (640, BAR, 640, 400 - BAR),
            [t, r],
            [b, l],
        ),
        (
            "Super+3",
            "bottom-left",
            (0, 400 + BAR, 640, 400 - BAR),
            [b, l],
            [t, r],
        ),
        (
            "Super+4",
            "bottom-right",
            (640, 400 + BAR, 640, 400 - BAR),
            [b, r],
            [t, l],
        ),
    ] {
        pila.combo(combo);
        let state = pila.wait(side, |s| window_in(s, "a").unwrap()["snapped"] == side);
        client.wait_configure(window, side, |c| {
            has.iter().all(|s| c.has(*s)) && !hasnt.iter().any(|s| c.has(*s))
        });
        let _ = state;
        let state = pila.wait("its size", |s| geometry_in(s, "a") == geometry);
        assert_eq!(window_in(&state, "a").unwrap()["snapped"], side);
    }
    // Again: restored to where it was before the first.
    pila.combo("Super+4");
    pila.wait("restored", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"].is_null() && rect(&a["geometry"]) == before
    });
}

/// `snap-left` and `snap-right`, for bindings that go straight to a half
/// (the Mod+arrows step from where the window is instead).
#[test]
fn the_left_and_right_halves_by_their_actions() {
    let bindings = "[bindings]\n\"Mod+1\" = \"snap-left\"\n\"Mod+2\" = \"snap-right\"\n";
    let mut pila = TestPila::with_config(bindings);
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    for (combo, side, geometry, tiled) in [
        (
            "Super+1",
            "left",
            (0, BAR, 640, 800 - BAR),
            states::TILED_LEFT,
        ),
        (
            "Super+2",
            "right",
            (640, BAR, 640, 800 - BAR),
            states::TILED_RIGHT,
        ),
    ] {
        pila.combo(combo);
        pila.wait(side, |s| {
            let a = window_in(s, "a").unwrap();
            a["snapped"] == side && rect(&a["geometry"]) == geometry
        });
        client.wait_configure(window, side, |c| c.has(tiled));
    }
    // Again: restored to where it was before the first.
    pila.combo("Super+2");
    pila.wait("restored", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"].is_null() && rect(&a["geometry"]) == before
    });
}

#[test]
fn the_top_and_bottom_halves_take_half_of_the_output() {
    let bindings = "[bindings]\n\"Mod+1\" = \"snap-top\"\n\"Mod+2\" = \"snap-bottom\"\n";
    let mut pila = TestPila::with_config(bindings);
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    let (t, b, l, r) = (
        states::TILED_TOP,
        states::TILED_BOTTOM,
        states::TILED_LEFT,
        states::TILED_RIGHT,
    );
    for (combo, side, geometry, has, hasnt) in [
        ("Super+1", "top", (0, BAR, 1280, 400 - BAR), [t, l, r], b),
        (
            "Super+2",
            "bottom",
            (0, 400 + BAR, 1280, 400 - BAR),
            [b, l, r],
            t,
        ),
    ] {
        pila.combo(combo);
        pila.wait(side, |s| window_in(s, "a").unwrap()["snapped"] == side);
        client.wait_configure(window, side, |c| {
            has.iter().all(|s| c.has(*s)) && !c.has(hasnt)
        });
        pila.wait("its size", |s| geometry_in(s, "a") == geometry);
    }
    // Again: restored to where it was before the first.
    pila.combo("Super+2");
    pila.wait("restored", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"].is_null() && rect(&a["geometry"]) == before
    });
}

#[test]
fn a_quarter_without_a_title_bar_takes_all_of_it() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"a\"\ntitle-bar = false\n[bindings]\n\"Mod+Y\" = \"snap-bottom-right\"\n",
    );
    let client = pila.client();
    client
        .window("a")
        .decorations(Decorations::Server)
        .size(400, 300)
        .create();
    pila.wait_focus("a");
    pila.combo("Super+y");
    pila.wait("its size", |s| geometry_in(s, "a") == (640, 400, 640, 400));
}

#[test]
fn dragging_to_a_corner_snaps_to_a_quarter_with_a_preview() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to(0.0, 799.0);
    let state = pila.wait("a preview", |s| !s["snap_preview"].is_null());
    assert_eq!(rect(&state["snap_preview"]), (0, 400, 640, 400));
    pila.release("left");
    pila.key_release("Super");
    let state = pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["snapped"] == "bottom-left"
    });
    assert!(state["snap_preview"].is_null());
    pila.wait("its size", |s| {
        geometry_in(s, "a") == (0, 400 + BAR, 640, 400 - BAR)
    });
}

#[test]
fn showing_the_desktop_minimizes_the_windows_and_again_brings_them_back() {
    let mut pila = TestPila::start();
    let client = pila.client();
    for name in ["a", "b", "c"] {
        client.window(name).size(300, 200).create();
        pila.wait_focus(name);
    }
    pila.combo("Super+Tab");
    pila.wait_focus("b");
    let order = stacking(&pila.state());
    pila.combo("Super+h");
    let state = pila.wait("nothing shown", |s| stacking(s).is_empty());
    assert!(state["focused"].is_null());
    for name in ["a", "b", "c"] {
        assert_eq!(window_in(&state, name).unwrap()["minimized"], true);
    }
    pila.combo("Super+h");
    let state = pila.wait_focus("b");
    assert_eq!(stacking(&state), order);
}

/// The window focused when the desktop was shown unmaps itself meanwhile
/// (its client still there): showing the windows again gives the keyboard
/// to one of those shown, not to it. The configure showing the desktop sent
/// it is acked only after it unmapped (as it came on a slow CI runner): an
/// app that unmapped doesn't draw again before it maps anew.
#[test]
fn the_desktop_shown_again_doesnt_focus_a_window_unmapped_meanwhile() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    let b = client.window("b").size(300, 200).create();
    pila.wait_focus("b");
    client.set_auto_ack(b, false);
    pila.combo("Super+h");
    pila.wait("nothing shown", |s| stacking(s).is_empty());
    client.wait("b's configure", |s| s.windows[b.0].unacked.is_some());
    client.unmap(b);
    client.set_auto_ack(b, true);
    client.ack(b);
    pila.settle();
    client.roundtrip();
    pila.wait("b unmapped", |s| {
        window_in(s, "b").is_none_or(|w| w["mapped"] == false)
    });
    pila.combo("Super+h");
    pila.wait("a shown", |s| stacking(s) == ["a"]);
    pila.wait("the keyboard on a", |s| s["keyboard_focus"] == "a");
}

/// A window set on one minimized already (a dialog given its parent
/// late) is shown on its own: showing the desktop minimizes it too, as its
/// parent isn't there to take it along.
#[test]
fn showing_the_desktop_takes_a_window_whose_parent_is_minimized() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    let b = client.window("b").size(300, 200).create();
    pila.wait_focus("b");
    client.request(a, |t| t.set_minimized());
    pila.wait("a minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    let parent = client.toplevel(a);
    client.request(b, |t| t.set_parent(Some(&parent)));
    pila.settle();
    client.roundtrip();
    pila.combo("Super+h");
    pila.wait("nothing shown", |s| stacking(s).is_empty());
}

/// A modal dialog of a minimized window, minimized by showing the desktop,
/// comes back with that window, which could do nothing without it; the
/// desktop left, it's the dialog alone, as before.
#[test]
fn a_modal_dialog_taken_by_the_desktop_comes_back_with_its_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let main = client.window("main").size(300, 200).create();
    pila.wait_focus("main");
    pila.combo("Super+n");
    pila.wait("main minimized", |s| s["focused"].is_null());
    let parent = client.toplevel(main);
    let manager: XdgWmDialogV1 = client.bind("xdg_wm_dialog_v1", 1);
    client
        .window("dialog")
        .size(200, 150)
        .before_commit(|t| {
            t.set_parent(Some(&parent));
            manager
                .get_xdg_dialog(t, &client.qh, "dialog".to_string())
                .set_modal();
        })
        .create();
    pila.wait_focus("dialog");
    let minimized = |s: &Value, app: &str| window_in(s, app).unwrap()["minimized"] == true;
    pila.combo("Super+h");
    pila.wait("the desktop", |s| minimized(s, "dialog"));
    pila.combo("Super+h");
    let state = pila.wait("back", |s| !minimized(s, "dialog"));
    assert!(minimized(&state, "main"), "as it was");
    pila.combo("Super+h");
    pila.wait("the desktop again", |s| minimized(s, "dialog"));
    pila.combo("Super+Tab");
    pila.wait("both back", |s| {
        !minimized(s, "main") && !minimized(s, "dialog")
    });
}

#[test]
fn showing_the_desktop_leaves_what_was_minimized_already() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    client.window("b").create();
    pila.wait_focus("b");
    pila.combo("Super+n");
    pila.wait("b minimized", |s| {
        window_in(s, "b").unwrap()["minimized"] == true
    });
    pila.combo("Super+h");
    pila.wait("a minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    pila.combo("Super+h");
    let state = pila.wait_focus("a");
    assert_eq!(window_in(&state, "b").unwrap()["minimized"], true);
}

#[test]
fn showing_the_desktop_takes_only_this_workspace() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+2");
    pila.wait("moved", |s| window_in(s, "a").unwrap()["workspace"] == 2);
    client.window("b").create();
    pila.wait_focus("b");
    pila.combo("Super+h");
    let state = pila.wait("b minimized", |s| {
        window_in(s, "b").unwrap()["minimized"] == true
    });
    assert_eq!(window_in(&state, "a").unwrap()["minimized"], false);
    // On another workspace the same key starts over there.
    pila.combo("Super+2");
    pila.wait_focus("a");
    pila.combo("Super+h");
    let state = pila.wait("a minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    assert_eq!(window_in(&state, "b").unwrap()["minimized"], true);
}

#[test]
fn a_new_window_ends_a_shown_desktop() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+h");
    pila.wait("a minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    client.window("b").create();
    pila.wait_focus("b");
    // Not a way back: it minimizes what's there.
    pila.combo("Super+h");
    let state = pila.wait("b minimized", |s| {
        window_in(s, "b").unwrap()["minimized"] == true
    });
    assert_eq!(window_in(&state, "a").unwrap()["minimized"], true);
}

#[test]
fn bringing_one_window_back_ends_a_shown_desktop() {
    let mut pila = TestPila::start();
    let client = pila.client();
    for name in ["a", "b"] {
        client.window(name).create();
        pila.wait_focus(name);
    }
    pila.combo("Super+h");
    pila.wait("hidden", |s| stacking(s).is_empty());
    pila.combo("Super+Tab");
    pila.key("Super");
    let state = pila.wait("one back", |s| stacking(s).len() == 1);
    let back = stacking(&state)[0].clone();
    pila.combo("Super+h");
    let state = pila.wait("hidden again", |s| stacking(s).is_empty());
    assert_eq!(window_in(&state, &back).unwrap()["minimized"], true);
}

/// Mod+Tab with the desktop shown, given up with Escape, leaves no trace:
/// `show-desktop` again still brings every window back.
#[test]
fn a_cancelled_switch_keeps_the_desktop_shown() {
    let mut pila = TestPila::start();
    let client = pila.client();
    for name in ["a", "b"] {
        client.window(name).create();
        pila.wait_focus(name);
    }
    pila.combo("Super+h");
    pila.wait("hidden", |s| stacking(s).is_empty());
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait("a pick shown", |s| stacking(s).len() == 1);
    pila.key("Tab");
    pila.wait("the other pick shown", |s| stacking(s).len() == 1);
    pila.key("Escape");
    pila.wait("hidden again", |s| stacking(s).is_empty());
    pila.key_release("Super");
    pila.combo("Super+h");
    let state = pila.wait("both back", |s| stacking(s).len() == 2);
    assert_eq!(stacking(&state), ["a", "b"]);
}

#[test]
fn a_dialog_goes_and_comes_back_with_a_shown_desktop() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let parent = client.window("parent").size(400, 300).create();
    pila.wait_focus("parent");
    let toplevel = client.toplevel(parent);
    client
        .window("dialog")
        .size(100, 100)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    pila.wait_focus("dialog");
    pila.combo("Super+h");
    pila.wait("hidden", |s| stacking(s).is_empty());
    pila.combo("Super+h");
    let state = pila.wait("back", |s| stacking(s).len() == 2);
    assert_eq!(stacking(&state), ["parent", "dialog"]);
}

/// Fewer workspaces after a reload bring the windows of those gone to the
/// last one left: when that's the one shown, they come on screen below a
/// window on top, not above it.
#[test]
fn windows_brought_by_fewer_workspaces_stay_below_one_on_top() {
    let mut pila = TestPila::with_config("workspaces = 2\n");
    let client = pila.client();
    client.window("other").size(600, 400).create();
    pila.wait_focus("other");
    pila.combo("Super+Shift+2");
    pila.wait("other on 2", |s| {
        window_in(s, "other").unwrap()["workspace"] == 2
    });
    client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    pila.combo("Super+t");
    pila.wait("marked", |s| {
        window_in(s, "pin").unwrap()["always_on_top"] == true
    });
    pila.write_config("workspaces = 1\n");
    let state = pila.wait("other here", |s| {
        s["workspaces"] == 1 && stacking(s).contains(&"other".to_string())
    });
    assert_eq!(top(&state), "pin", "{:?}", stacking(&state));
}

/// Found by `random_sequences`: a window opened while locked was mapped on
/// top, and the focus that puts the windows on top back above it went to
/// the lock screen instead.
#[test]
fn a_window_opened_while_locked_stays_below_one_kept_on_top() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pinned_and_other(&mut pila, &client);
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [255, 0, 0, 0]);
    locker.wait_logged("lock", "Locked");
    pila.wait("locked", |s| {
        s["locked"] == true && s["lock_pending"] == false
    });

    client.window("late").size(200, 200).create();
    pila.wait_window("late");
    assert_eq!(stacking(&pila.state()), ["other", "late", "pin"]);
}

/// Moving a focused transient child to another output keeps the child above
/// its parent in the stacking order and refits a filled (maximized) parent
/// to the target output instead of shifting it raw.
#[test]
fn moving_a_transient_child_to_another_output_keeps_it_above_its_filled_parent() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    let parent = client.window("parent").size(400, 300).create();
    pila.wait_focus("parent");
    pila.combo("Super+m");
    pila.wait("parent maximized on A", |s| {
        geometry_in(s, "parent") == (0, BAR, 1280, 800 - BAR)
    });
    let toplevel = client.toplevel(parent);
    client
        .window("dialog")
        .size(200, 150)
        .before_commit(|t| t.set_parent(Some(&toplevel)))
        .create();
    pila.wait_focus("dialog");
    pila.combo("Super+Shift+o");
    let state = pila.wait("both on B", |s| {
        window_in(s, "dialog").is_some_and(|w| w["output"] == "B")
            && window_in(s, "parent").is_some_and(|w| w["output"] == "B")
    });
    assert_eq!(
        stacking(&state),
        ["parent", "dialog"],
        "dialog stays above parent"
    );
    pila.wait("parent refit to B", |s| {
        geometry_in(s, "parent") == (1280, BAR, 1024, 768 - BAR)
    });
}

/// A window that opens on another workspace doesn't deactivate the active
/// fullscreen window on this workspace or drop it below an always-on-top
/// window.
#[test]
fn opening_a_window_on_another_workspace_keeps_an_active_fullscreen_window_on_top() {
    let mut pila =
        TestPila::with_config("[[window-rule]]\napp-id = \"bg\"\nopen-on-workspace = 2\n");
    let client = pila.client();
    client.window("pin").size(300, 200).create();
    pila.wait_focus("pin");
    pila.combo("Super+t");
    pila.wait("pin marked", |s| {
        window_in(s, "pin").unwrap()["always_on_top"] == true
    });
    let fs = client.window("fs").size(400, 300).create();
    pila.wait_focus("fs");
    pila.combo("Super+f");
    pila.wait("fs fullscreen above pin", |s| {
        geometry_in(s, "fs") == (0, 0, 1280, 800) && top(s) == "fs"
    });
    client.wait_configure(fs, "fs active", |c| {
        c.has(states::FULLSCREEN) && c.has(states::ACTIVATED)
    });

    client.window("bg").size(300, 200).create();
    pila.wait("bg parked on workspace 2", |s| {
        window_in(s, "bg").is_some_and(|w| w["workspace"] == 2)
    });
    pila.settle();
    client.roundtrip();
    assert_eq!(top(&pila.state()), "fs", "fs stays above pin");
    assert!(
        client.last_configure(fs).has(states::ACTIVATED),
        "fs stays activated"
    );
}
