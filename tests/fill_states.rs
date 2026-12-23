//! Maximize and fullscreen: client requests, restore geometry, windows that
//! open filled, fullscreen on a chosen output, refits.

mod common;

use common::client::states;
use common::client::Decorations;
use common::*;
use std::time::Duration;

#[test]
fn a_client_can_maximize_and_unmaximize_itself() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    client.request(a, |t| t.set_maximized());
    client.wait_configure(a, "maximized", |c| {
        c.has(states::MAXIMIZED) && c.size == (1280, 772)
    });
    pila.wait("maximized", |s| {
        geometry_in(s, "a") == (0, BAR, 1280, 800 - BAR)
    });
    client.request(a, |t| t.unset_maximized());
    client.wait_configure(a, "restored", |c| {
        !c.has(states::MAXIMIZED) && c.size == (400, 300)
    });
    pila.wait("restored", |s| geometry_in(s, "a") == before);
}

#[test]
fn a_client_can_go_fullscreen_and_back() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    client.request(a, |t| t.set_fullscreen(None));
    client.wait_configure(a, "fullscreen", |c| {
        c.has(states::FULLSCREEN) && c.size == (1280, 800)
    });
    pila.wait("fullscreen", |s| geometry_in(s, "a") == (0, 0, 1280, 800));
    client.request(a, |t| t.unset_fullscreen());
    pila.wait("back", |s| geometry_in(s, "a") == before);
}

#[test]
fn fullscreen_over_maximized_comes_back_maximized() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "a").unwrap()["geometry"]["h"] == 800
    });
    let c = client.last_configure(a);
    assert!(c.has(states::FULLSCREEN));
    pila.combo("Super+f");
    pila.wait("maximized again", |s| {
        geometry_in(s, "a") == (0, BAR, 1280, 800 - BAR)
    });
    pila.combo("Super+m");
    pila.wait("its own size", |s| geometry_in(s, "a") == before);
}

#[test]
fn a_window_that_opens_maximized_is_restored_to_two_thirds_centered() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).maximized().create();
    let w = pila.wait_window("a");
    assert_eq!(w["maximized"], true);
    // Its first configure is already maximized.
    assert!(client.configures(a)[0].has(states::MAXIMIZED));
    pila.wait("maximized size", |s| {
        geometry_in(s, "a") == (0, BAR, 1280, 800 - BAR)
    });
    pila.combo("Super+m");
    // 2/3 of 1280x800 is 853x533, centered with its bar:
    // ((1280 - 853) / 2, (800 - 533 - 28) / 2 + 28).
    pila.wait("two thirds", |s| {
        geometry_in(s, "a") == (213, 119 + BAR, 853, 533)
    });
}

#[test]
fn a_window_that_opens_fullscreen_fills_the_output() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").fullscreen().create();
    pila.wait_window("a");
    pila.wait("fullscreen", |s| geometry_in(s, "a") == (0, 0, 1280, 800));
}

/// Maximized, a window fills the output it is mostly on, the one it is
/// listed on, even when its middle falls where no output is (beside a
/// shorter one), which used to send it to the first output.
#[test]
fn maximizing_fills_the_output_the_window_is_mostly_on() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x720,B:1920x1080".into()),
        config: "[[window-rule]]\napp-id = \"a\"\ntitle-bar = false\n\
                 open-size = [1400, 300]\nopen-position = [400, 700]\n"
            .into(),
        ..Options::default()
    });
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    // 880 x 20 on A, 520 x 300 on B; its middle (1100, 850) on neither.
    let state = pila.wait("placed across both", |s| {
        geometry_in(s, "a") == (400, 700, 1400, 300)
    });
    assert_eq!(window_in(&state, "a").unwrap()["output"], "B");
    client.request(a, |t| t.set_maximized());
    let state = pila.wait("maximized and drawn so", |s| {
        let window = window_in(s, "a").unwrap();
        window["maximized"] == true && rect(&window["geometry"]).2 != 1400
    });
    assert_eq!(
        geometry_in(&state, "a"),
        (1280, 0, 1920, 1080),
        "maximized on B"
    );
}

#[test]
fn fullscreen_on_a_named_output() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let output_b = client
        .lock()
        .outputs
        .iter()
        .find(|(_, name)| name == "B")
        .map(|(o, _)| o.clone())
        .expect("output B");
    client.request(a, |t| t.set_fullscreen(Some(&output_b)));
    let state = pila.wait("fullscreen on B", |s| {
        geometry_in(s, "a") == (1280, 0, 1024, 768)
    });
    assert_eq!(window_in(&state, "a").unwrap()["output"], "B");
}

/// A window without the focus that its app maximizes (a taskbar's maximize
/// too) is raised but not made the active one: the focused window keeps
/// its activated state and the keyboard.
#[test]
fn maximizing_a_window_without_the_focus_leaves_the_focused_one_active() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let b = client.window("b").size(400, 300).create();
    pila.wait_focus("b");
    // a gets the focus back: b is behind, unfocused.
    let (x, y, ..) = pila.geometry("a");
    pila.click_at((x + 5) as f64, (y + 5) as f64);
    pila.wait_focus("a");
    client.wait_configure(a, "a active", |c| c.has(states::ACTIVATED));
    client.wait_configure(b, "b inactive", |c| !c.has(states::ACTIVATED));
    client.request(b, |t| t.set_maximized());
    client.wait_configure(b, "b maximized", |c| c.has(states::MAXIMIZED));
    pila.settle();
    client.roundtrip();
    assert!(
        !client.last_configure(b).has(states::ACTIVATED),
        "b made active"
    );
    assert!(
        client.last_configure(a).has(states::ACTIVATED),
        "a made inactive"
    );
    assert_eq!(pila.state()["focused"], "a");
}

/// A window asking before it maps to be fullscreen on an output (mpv's
/// `--fs-screen`, an SDL game) opens there, not on the pointer's output at
/// that output's size.
#[test]
fn a_window_fullscreen_on_a_named_output_from_the_start_opens_there() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    let output_b = client
        .lock()
        .outputs
        .iter()
        .find(|(_, name)| name == "B")
        .map(|(o, _)| o.clone())
        .expect("output B");
    client
        .window("a")
        .size(400, 300)
        .before_commit(|t| t.set_fullscreen(Some(&output_b)))
        .create();
    pila.wait_window("a");
    let state = pila.wait("fullscreen on B", |s| {
        let a = window_in(s, "a").unwrap();
        a["fullscreen"] == true && rect(&a["geometry"]) == (1280, 0, 1024, 768)
    });
    assert_eq!(window_in(&state, "a").unwrap()["output"], "B");
    // Mapped there, not first on A at B's size until its next commit.
    pila.wait_log("mapping window app_id=\"a\" location=Point<smithay::utils::geometry::Logical> { x: 1280, y: 0 }");
}

/// A fullscreen window sent to a smaller output that commits a frame more
/// at its old size before taking the new one (an app busy drawing) stays
/// on the output it was sent to: that frame, mostly over the other output,
/// didn't take it back there.
#[test]
fn fullscreen_moved_to_a_smaller_output_stays_there_through_a_late_frame() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x720,B:2560x1440".into()),
        ..Options::default()
    });
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let output = |name: &str| {
        client
            .lock()
            .outputs
            .iter()
            .find(|(_, n)| n == name)
            .map(|(o, _)| o.clone())
            .expect("the output")
    };
    let (output_a, output_b) = (output("A"), output("B"));
    client.request(a, |t| t.set_fullscreen(Some(&output_b)));
    pila.wait("fullscreen on B", |s| {
        geometry_in(s, "a") == (1280, 0, 2560, 1440)
    });
    pila.settle();
    client.roundtrip();
    client.set_auto_ack(a, false);
    client.request(a, |t| t.set_fullscreen(Some(&output_a)));
    client.wait_configure(a, "A's size", |c| c.size == (1280, 720));
    // A frame at the old size, before the configure is acked.
    client.draw(a, Some((2560, 1440)));
    client.roundtrip();
    pila.settle();
    client.ack(a);
    client.set_auto_ack(a, true);
    let state = pila.wait("on A at its size", |s| geometry_in(s, "a").2 == 1280);
    let window = window_in(&state, "a").unwrap();
    assert_eq!(rect(&window["geometry"]), (0, 0, 1280, 720), "filling A");
    assert_eq!(window["output"], "A");
}

#[test]
fn maximized_windows_refit_when_the_output_changes_mode() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\nmode = \"1024x768\"\n");
    client.wait_configure(a, "the new size", |c| c.size == (1024, 768 - 28));
    pila.wait("refit", |s| {
        geometry_in(s, "a") == (0, BAR, 1024, 768 - BAR)
    });
}

#[test]
fn a_maximized_window_keeps_its_restore_geometry_across_workspaces() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    pila.combo("Super+Shift+2");
    pila.wait("on 2", |s| window_in(s, "a").unwrap()["workspace"] == 2);
    pila.combo("Super+2");
    pila.wait_focus("a");
    pila.combo("Super+m");
    pila.wait("restored", |s| geometry_in(s, "a") == before);
}

#[test]
fn maximizing_a_snapped_window_restores_to_before_the_snap() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 640
    });
    pila.combo("Super+m");
    let state = pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    assert!(window_in(&state, "a").unwrap()["snapped"].is_null());
    pila.combo("Super+m");
    pila.wait("restored", |s| geometry_in(s, "a") == before);
}

/// A snapped window the app puts fullscreen (a video in a browser on half
/// the screen) comes back to its half, snapped, as it leaves fullscreen.
#[test]
fn a_snapped_window_leaving_fullscreen_is_snapped_again() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    pila.combo("Super+Left");
    let state = pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 640
    });
    let half = geometry_in(&state, "a");
    client.request(a, |t| t.set_fullscreen(None));
    pila.wait("fullscreen", |s| geometry_in(s, "a") == (0, 0, 1280, 800));
    client.request(a, |t| t.unset_fullscreen());
    let state = pila.wait("its half again", |s| geometry_in(s, "a") == half);
    assert!(!window_in(&state, "a").unwrap()["snapped"].is_null());
    let c = client.last_configure(a);
    assert!(c.has(states::TILED_LEFT) && !c.has(states::FULLSCREEN));
    // Unsnapped, it goes back to where it was before the snap.
    pila.combo("Super+Left");
    pila.wait("restored", |s| geometry_in(s, "a") == before);
}

/// A snapped window that went fullscreen, was snapped from there and then
/// floated isn't snapped again by its next time in fullscreen: the side it
/// had is forgotten once it's placed otherwise.
#[test]
fn a_window_floated_after_fullscreen_isnt_snapped_by_the_next() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let floating = pila.geometry("a");
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 640
    });
    client.request(a, |t| t.set_fullscreen(None));
    pila.wait("fullscreen", |s| geometry_in(s, "a") == (0, 0, 1280, 800));
    // Snapped from fullscreen, then floated.
    pila.combo("Super+Left");
    pila.wait("snapped from fullscreen", |s| {
        let a = window_in(s, "a").unwrap();
        a["fullscreen"] == false && a["geometry"]["w"] == 640
    });
    pila.combo("Super+Left");
    pila.wait("floating where it was", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"].is_null() && rect(&a["geometry"]) == floating
    });
    client.request(a, |t| t.set_fullscreen(None));
    pila.wait("fullscreen again", |s| {
        geometry_in(s, "a") == (0, 0, 1280, 800)
    });
    client.request(a, |t| t.unset_fullscreen());
    pila.wait("back where it floated, not snapped", |s| {
        let a = window_in(s, "a").unwrap();
        a["fullscreen"] == false && a["snapped"].is_null() && rect(&a["geometry"]) == floating
    });
}

#[test]
fn toplevel_bounds_are_the_usable_area() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_window("a");
    client.wait("bounds", |s| s.windows[a.0].bounds.is_some());
    let bounds = client.with_window(a, |w| w.bounds).unwrap();
    assert!(bounds.0 <= 1280 && bounds.1 <= 800, "{bounds:?}");
}

/// A window Pila draws a title bar on is told the room under the bar: one
/// that fills its bounds (Qt, kitty) keeps its bottom edge on the screen.
/// One that draws its own decorations gets the whole area.
#[test]
fn toplevel_bounds_leave_room_for_pilas_title_bar() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let ssd = client
        .window("ssd")
        .decorations(Decorations::Server)
        .create();
    pila.wait_window("ssd");
    let csd = client
        .window("csd")
        .decorations(Decorations::Client)
        .create();
    pila.wait_window("csd");
    client.roundtrip();
    assert_eq!(
        client.with_window(ssd, |w| w.bounds),
        Some((1280, 800 - 28))
    );
    assert_eq!(client.with_window(csd, |w| w.bounds), Some((1280, 800)));
}

/// A click on a snapped or maximized window's title bar, without moving,
/// leaves it where it is: only a drag brings it back to its old size.
#[test]
fn a_click_on_the_title_bar_of_a_filled_window_doesnt_restore_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");

    pila.combo("Super+Left");
    let snapped = pila.wait("snapped", |s| {
        let a = window_in(s, "a").unwrap();
        a["snapped"] == "left" && a["geometry"]["w"] == 640
    });
    let (x, y, w, h) = geometry_in(&snapped, "a");
    pila.click_at((x + w / 2) as f64, (y - BAR / 2) as f64);
    pila.stays(
        "snapped after a click on its title bar",
        Duration::from_millis(300),
        |s| {
            let a = window_in(s, "a").unwrap();
            a["snapped"] == "left" && rect(&a["geometry"]) == (x, y, w, h)
        },
    );

    pila.combo("Super+m");
    let maximized = pila.wait("maximized", |s| {
        let a = window_in(s, "a").unwrap();
        a["maximized"] == true && a["geometry"]["w"] == 1280
    });
    let (x, y, w, h) = geometry_in(&maximized, "a");
    pila.click_at((x + w / 2) as f64, (y - BAR / 2) as f64);
    pila.stays(
        "maximized after a click on its title bar",
        Duration::from_millis(300),
        |s| {
            let a = window_in(s, "a").unwrap();
            a["maximized"] == true && rect(&a["geometry"]) == (x, y, w, h)
        },
    );

    // Mod + a click anywhere in it: the same.
    pila.key_press("Super_L");
    pila.click_at((x + w / 2) as f64, (y + h / 2) as f64);
    pila.key_release("Super_L");
    pila.stays(
        "maximized after a Mod+click in it",
        Duration::from_millis(300),
        |s| {
            let a = window_in(s, "a").unwrap();
            a["maximized"] == true && rect(&a["geometry"]) == (x, y, w, h)
        },
    );
}

/// Unfullscreen or unmaximize asked of a window that is neither changes
/// nothing: GTK 4 unsets fullscreen as a drag on its own title bar starts,
/// and the window jumped to two thirds of the output, centered.
#[test]
fn unfilling_a_window_that_isnt_filled_leaves_it_where_it_is() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+Right");
    pila.combo("Super+Shift+Down");
    let before = pila.wait("moved", |s| geometry_in(s, "a").0 != 440);
    let before = geometry_in(&before, "a");
    let configures = client.configures(a).len();
    client.request(a, |t| t.unset_fullscreen());
    client.request(a, |t| t.unset_maximized());
    // Each still answered with a configure, as the protocol says.
    client.wait("two configures", |s| {
        s.windows[a.0].configures.len() >= configures + 2
    });
    pila.stays("where it was", Duration::from_millis(300), |s| {
        geometry_in(s, "a") == before
    });
}

/// Asking to go fullscreen when it is already is still answered with a
/// configure, as the protocol says (the client waits for one).
#[test]
fn going_fullscreen_again_is_answered_with_a_configure() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    client.request(a, |t| t.set_fullscreen(None));
    pila.wait("fullscreen", |s| {
        window_in(s, "a").unwrap()["fullscreen"] == true
    });
    pila.settle();
    client.roundtrip();
    let configures = client.configures(a).len();
    client.request(a, |t| t.set_fullscreen(None));
    client.wait("a configure", |s| {
        s.windows[a.0].configures.len() > configures
    });
}

/// A client asking twice to maximize or go fullscreen, then undoing it,
/// gets its window back where it was: the second request doesn't take the
/// filled rect for the one to come back to.
#[test]
fn asking_twice_to_fill_then_undoing_it_comes_back_where_it_was() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.combo("Super+Shift+Right");
    pila.combo("Super+Shift+Down");
    let moved = pila.wait("moved", |s| geometry_in(s, "a").0 != 440);
    let before = geometry_in(&moved, "a");
    for key in ["maximized", "fullscreen"] {
        for _ in 0..2 {
            if key == "maximized" {
                client.request(a, |t| t.set_maximized());
            } else {
                client.request(a, |t| t.set_fullscreen(None));
            }
            pila.wait(key, |s| window_in(s, "a").unwrap()[key] == true);
        }
        if key == "maximized" {
            client.request(a, |t| t.unset_maximized());
        } else {
            client.request(a, |t| t.unset_fullscreen());
        }
        pila.wait(&format!("back from {key}"), |s| {
            let w = window_in(s, "a").unwrap();
            w[key] == false && rect(&w["geometry"]) == before
        });
    }
}

/// Maximized and back, then fullscreen and back, faster than the app draws:
/// what it comes back to is the size Pila asked for, not one the app hadn't
/// caught up with (it came back at the maximized size).
#[test]
fn a_fill_before_the_app_redraws_comes_back_to_the_size_asked_for() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    // The app acks configures but doesn't draw yet.
    client.set_auto_draw(a, false);
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == true
    });
    pila.combo("Super+m");
    pila.wait("not maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == false
    });
    // It draws the maximized size now, late.
    client.wait("two configures", |s| s.windows[a.0].configures.len() >= 3);
    client.draw(a, Some((1280, 800 - 28)));
    pila.wait("the late maximized buffer", |s| {
        geometry_in(s, "a").2 == 1280
    });
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "a").unwrap()["fullscreen"] == true
    });
    pila.combo("Super+f");
    pila.wait("not fullscreen", |s| {
        window_in(s, "a").unwrap()["fullscreen"] == false
    });
    // Now it draws what it's asked.
    client.set_auto_draw(a, true);
    client.draw(a, None);
    pila.wait("back to the size asked for", |s| {
        let g = geometry_in(s, "a");
        (g.2, g.3) == (before.2, before.3)
    });
}

/// A window of a fixed size (its minimum is its maximum: a dialog that can't
/// be resized) isn't maximized or snapped, by a binding, a double click on
/// its title bar, a drag to the top edge or its own request (answered with
/// a configure all the same); fullscreen still works. Its title bar has no
/// maximize button: the minimize one is in its place.
#[test]
fn a_window_of_a_fixed_size_isnt_maximized_or_snapped() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .min_size(400, 300)
        .max_size(400, 300)
        .create();
    pila.wait_focus("a");
    let before = pila.geometry("a");
    let (x, y, _, _) = before;
    let unchanged = |s: &Value| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == false && w["snapped"].is_null() && rect(&w["geometry"]) == before
    };
    pila.combo("Super+m");
    pila.combo("Super+Left");
    pila.combo("Super+Up");
    let (bar_x, bar_y) = ((x + 20) as f64, (y - BAR / 2) as f64);
    pila.click_at(bar_x, bar_y);
    pila.click_at(bar_x, bar_y);
    pila.settle();
    let state = pila.state();
    assert!(unchanged(&state), "{}", window_in(&state, "a").unwrap());
    let configures = client.lock().windows[a.0].configures.len();
    client.request(a, |t| t.set_maximized());
    client.wait("a configure all the same", |s| {
        s.windows[a.0].configures.len() > configures
    });
    // Dragged by its title bar to the top edge.
    pila.move_to(bar_x, bar_y);
    pila.press("left");
    pila.move_to(640.0, 0.0);
    pila.release("left");
    pila.settle();
    pila.wait("back where it was dropped", |s| {
        let w = window_in(s, "a").unwrap();
        w["maximized"] == false && w["snapped"].is_null()
    });
    assert!(!client.lock().windows[a.0]
        .configures
        .iter()
        .any(|c| c.has(states::MAXIMIZED)));
    // Its title bar: close, then minimize where maximize would be.
    let (x, y, w, _) = pila.geometry("a");
    pila.click_at((x + w - 36 - 18) as f64, (y - BAR / 2) as f64);
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
}

/// Fullscreen still fills the output for a window of a fixed size.
#[test]
fn a_window_of_a_fixed_size_still_goes_fullscreen() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .min_size(400, 300)
        .max_size(400, 300)
        .create();
    pila.wait_focus("a");
    client.request(a, |t| t.set_fullscreen(None));
    client.wait_configure(a, "fullscreen", |c| {
        c.has(states::FULLSCREEN) && c.size == (1280, 800)
    });
}

/// A fullscreen window that stays smaller than the output (a game of a
/// fixed size) is centered on it, with black around it, as xdg-shell asks;
/// a click on the black reaches no window below.
#[test]
fn a_fullscreen_window_smaller_than_the_output_is_centered_on_black() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client
        .window("below")
        .size(1000, 700)
        .color([0xff, 0x20, 0x80, 0x20])
        .create();
    pila.wait_focus("below");
    let a = client
        .window("a")
        .size(400, 300)
        .min_size(400, 300)
        .max_size(400, 300)
        .create();
    pila.wait_focus("a");
    // It keeps drawing at its own size, whatever the configure says.
    client.set_auto_draw(a, false);
    client.request(a, |t| t.set_fullscreen(None));
    client.wait_configure(a, "fullscreen", |c| c.has(states::FULLSCREEN));
    client.draw(a, Some((400, 300)));
    pila.wait("a centered", |s| {
        geometry_in(s, "a") == (440, 250, 400, 300)
    });
    pila.wait_pixel(10.0, 10.0, [0, 0, 0, 255]);
    pila.wait_pixel(1270.0, 790.0, [0, 0, 0, 255]);
    pila.settle();
    client.roundtrip();
    pila.click_at(10.0, 10.0);
    pila.stays(
        "a keeps the focus",
        std::time::Duration::from_millis(300),
        |s| s["focused"] == "a",
    );
    // A game that changes its resolution is centered again, and once it
    // fills the output, there's no black left.
    client.draw(a, Some((640, 480)));
    pila.wait("a centered again", |s| {
        geometry_in(s, "a") == (320, 160, 640, 480)
    });
    pila.wait_pixel(10.0, 10.0, [0, 0, 0, 255]);
    client.draw(a, Some((1280, 800)));
    pila.wait("a fills the output", |s| {
        geometry_in(s, "a") == (0, 0, 1280, 800)
    });
    pila.wait_pixel_is(10.0, 10.0, "a's own", |px| px != [0, 0, 0, 255]);
    client.draw(a, Some((400, 300)));
    pila.wait_pixel(10.0, 10.0, [0, 0, 0, 255]);
    // Back out of fullscreen: no black left behind.
    client.set_auto_draw(a, true);
    client.request(a, |t| t.unset_fullscreen());
    pila.wait_pixel_is(10.0, 10.0, "not black", |px| px != [0, 0, 0, 255]);
}

/// A window whose minimum size grew while it was maximized (an app showing
/// a panel it needs room for) is restored at least that big, and inside the
/// output, not at its old size spilling past the edge.
#[test]
fn a_window_restored_after_its_minimum_grew_gets_that_minimum() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    // Near the bottom-right corner.
    pila.combo("Super+m");
    client.wait_configure(a, "maximized", |c| c.has(states::MAXIMIZED));
    pila.settle();
    client.request(a, |t| t.set_min_size(900, 700));
    client.surface(a).commit();
    client.roundtrip();
    pila.settle();
    pila.combo("Super+m");
    client.wait_configure(a, "restored at the new minimum", |c| {
        !c.has(states::MAXIMIZED) && c.size.0 >= 900 && c.size.1 >= 700
    });
    let state = pila.wait("restored", |s| {
        window_in(s, "a").unwrap()["maximized"] == false
            && window_in(s, "a").unwrap()["geometry"]["w"] == 900
    });
    let (x, y, w, h) = geometry_in(&state, "a");
    assert!(
        x >= 0 && y >= BAR && x + w <= 1280 && y + h <= 800,
        "{x},{y} {w}x{h}"
    );
}

/// A window whose minimum is more than half of the screen, snapped, is at
/// that size against the edges of its side: over the other half, not off
/// the screen nor onto the next output.
#[test]
fn a_window_wider_than_a_half_is_snapped_inside_the_screen() {
    let mut pila = TestPila::start_with(Options {
        config: "[bindings]\nF1 = \"snap-right\"\nF2 = \"snap-bottom-right\"\n\
                 F3 = \"snap-bottom\"\nF4 = \"snap-left\"\nF5 = \"snap-top-left\"\n"
            .into(),
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    client
        .window("a")
        .size(900, 500)
        .min_size(900, 500)
        .create();
    pila.wait_focus("a");
    for (key, side, at) in [
        ("F1", "right", (380, BAR, 900, 800 - BAR)),
        ("F2", "bottom-right", (380, 300, 900, 500)),
        ("F3", "bottom", (0, 300, 1280, 500)),
        ("F4", "left", (0, BAR, 900, 800 - BAR)),
        ("F5", "top-left", (0, BAR, 900, 500)),
    ] {
        pila.key(key);
        pila.wait(side, |s| {
            let a = window_in(s, "a").unwrap();
            a["snapped"] == side && geometry_in(s, "a") == at
        });
    }
}

/// The preview at the right edge of a window wider than a half shows where
/// it lands, not the half.
#[test]
fn the_snap_preview_of_a_window_wider_than_a_half_is_where_it_lands() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client
        .window("a")
        .size(900, 300)
        .min_size(900, 200)
        .create();
    let (x, y, ..) = geometry_in(&pila.wait_focus("a"), "a");
    pila.move_to((x + 50) as f64, (y - BAR / 2) as f64);
    pila.press("left");
    pila.move_to(1279.0, 400.0);
    let state = pila.wait("a preview", |s| !s["snap_preview"].is_null());
    assert_eq!(rect(&state["snap_preview"]), (380, 0, 900, 800));
    pila.release("left");
    pila.wait("snapped", |s| {
        geometry_in(s, "a") == (380, BAR, 900, 800 - BAR)
    });
}

/// A maximized window that answers every configure with a buffer a little
/// larger than asked (Chromium does, by a pixel or two): each configure,
/// one per focus change, still asks for the maximized size, not for what it
/// last drew, so it never grows a step at a time.
#[test]
fn a_maximized_window_drawing_a_little_larger_each_time_doesnt_grow() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("other").create();
    pila.wait_focus("other");
    let a = client.window("a").maximized().create();
    pila.wait_focus("a");
    let full = client
        .wait_configure(a, "maximized", |c| c.has(states::MAXIMIZED))
        .size;
    client.set_auto_draw(a, false);
    client.draw(a, Some((full.0 + 2, full.1 + 2)));
    for _ in 0..10 {
        let before = client.configures(a).len();
        pila.combo("Super+Tab");
        client.wait("a configure for the focus change", |s| {
            s.windows[a.0].configures.len() > before
        });
        let (w, h) = client.last_configure(a).size;
        client.draw(a, Some((w + 2, h + 2)));
    }
    client.roundtrip();
    pila.settle();
    for configure in client.configures(a) {
        assert!(
            !configure.has(states::MAXIMIZED) || configure.size == full,
            "{:?} instead of {full:?}",
            configure.size
        );
    }
    let (_, _, w, h) = pila.geometry("a");
    assert!(
        w <= i64::from(full.0) + 2 && h <= i64::from(full.1) + 2,
        "grew to {w}x{h} from {full:?}"
    );
}
