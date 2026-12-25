//! Layer shell: placement and sizing, exclusive zones and what they do to
//! windows, stacking with windows, keyboard interactivity, outputs.

mod common;

use common::client::Client;
use common::protocols::{LayerSpec, Placement, Surf};
use common::*;
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::Layer,
    zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

const RED: [u8; 4] = [255, 255, 0, 0];
const GREEN: [u8; 4] = [255, 0, 255, 0];
const BLUE: [u8; 4] = [255, 0, 0, 255];
const YELLOW: [u8; 4] = [255, 255, 255, 0];

fn layer_in<'a>(state: &'a Value, namespace: &str) -> Option<&'a Value> {
    state["layers"]
        .as_array()?
        .iter()
        .find(|l| l["namespace"] == namespace)
}

fn top_bar(height: u32) -> LayerSpec {
    LayerSpec {
        layer: Layer::Top,
        anchor: Anchor::Top | Anchor::Left | Anchor::Right,
        size: (0, height),
        exclusive_zone: height as i32,
        ..LayerSpec::default()
    }
}

fn wait_layer(pila: &mut TestPila, namespace: &str) -> Value {
    // Its size comes with its first buffer.
    let state = pila.wait(&format!("layer {namespace}"), |s| {
        layer_in(s, namespace).is_some_and(|l| l["geometry"]["w"].as_i64().unwrap_or(0) > 0)
    });
    layer_in(&state, namespace).unwrap().clone()
}

#[test]
fn a_bar_is_stretched_and_takes_its_exclusive_zone() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (bar, _) = client.layer_surface("bar", &top_bar(30), BLUE);
    assert_eq!(client.wait_surface_configured(bar), (0, 0, 1280, 30));
    let l = wait_layer(&mut pila, "bar");
    assert_eq!(rect(&l["geometry"]), (0, 0, 1280, 30));
    assert_eq!(l["layer"], "top");
    assert_eq!(l["exclusive_zone"], 30);
    let state = pila.wait("the usable area", |s| {
        rect(&s["outputs"][0]["usable"]) == (0, 30, 1280, 770)
    });
    assert_eq!(state["outputs"][0]["name"], "HEADLESS-1");
}

/// A move can't take a window's title bar under a top bar's exclusive zone,
/// where the pointer couldn't grab it again: it stops at the zone's edge, as
/// on other desktops, while the pointer goes on; lower down it follows the
/// pointer again.
#[test]
fn a_moved_window_keeps_its_title_bar_below_a_top_bar() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.layer_surface("bar", &top_bar(40), BLUE);
    pila.wait("the usable area", |s| {
        rect(&s["outputs"][0]["usable"]).1 == 40
    });
    client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, _, _) = rect(&w["geometry"]);
    pila.move_to((x + 20) as f64, (y - BAR / 2) as f64);
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    // Up into the bar (short of the top edge, which would maximize).
    pila.move_to((x + 20) as f64, 20.0);
    pila.wait("stopped below the bar", |s| {
        geometry_in(s, "a") == (x, 40 + BAR, 400, 300)
    });
    pila.move_to((x + 60) as f64, 200.0);
    pila.wait("following again", |s| {
        geometry_in(s, "a") == (x + 40, 200 + BAR / 2, 400, 300)
    });
    pila.move_to((x + 20) as f64, 20.0);
    pila.release("left");
    let state = pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
    let a = window_in(&state, "a").unwrap();
    assert_eq!(rect(&a["geometry"]), (x, 40 + BAR, 400, 300));
    assert_eq!(a["maximized"], false);
}

#[test]
fn windows_open_and_maximize_inside_the_usable_area() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.layer_surface("bar", &top_bar(30), BLUE);
    pila.wait("the usable area", |s| {
        rect(&s["outputs"][0]["usable"]).1 == 30
    });
    client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    // 30 + (770 - 300 - 28) / 2 + 28.
    assert_eq!(rect(&w["geometry"]), (440, 30 + 221 + BAR, 400, 300));
    pila.combo("Super+m");
    pila.wait("maximized below the bar", |s| {
        geometry_in(s, "a") == (0, 30 + BAR, 1280, 770 - BAR)
    });
    // Fullscreen takes the whole output anyway.
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| geometry_in(s, "a") == (0, 0, 1280, 800));
}

#[test]
fn maximized_windows_refit_when_the_zone_changes_or_goes() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (bar, layer) = client.layer_surface("bar", &top_bar(30), BLUE);
    client.wait_surface_configured(bar);
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["y"] == 30 + BAR
    });
    layer.set_size(0, 60);
    layer.set_exclusive_zone(60);
    client.wl_surface_of(bar).commit();
    client.flush();
    pila.wait("refit to the taller bar", |s| {
        geometry_in(s, "a") == (0, 60 + BAR, 1280, 740 - BAR)
    });
    layer.destroy();
    client.wl_surface_of(bar).destroy();
    client.flush();
    pila.wait("refit to the whole output", |s| {
        geometry_in(s, "a") == (0, BAR, 1280, 800 - BAR)
    });
}

/// A refit leaves the windows where they are in the stack: a maximized one
/// behind another stays behind it.
#[test]
fn a_refit_keeps_the_stacking_order() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["y"] == BAR
    });
    client.window("b").size(300, 200).create();
    pila.wait_focus("b");
    let (bar, _) = client.layer_surface("bar", &top_bar(30), BLUE);
    client.wait_surface_configured(bar);
    let state = pila.wait("refit below the bar", |s| {
        window_in(s, "a").unwrap()["geometry"]["y"] == 30 + BAR
    });
    assert_eq!(stacking(&state), ["a", "b"]);
    assert_eq!(state["focused"], "b");
}

/// A bar that comes after a window snapped to a half (an app restored at
/// login before waybar is up) doesn't cover it: the half is refit below it.
#[test]
fn snapped_windows_refit_when_the_zone_changes() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        geometry_in(s, "a") == (0, BAR, 640, 800 - BAR)
    });
    // Another window in front of it, which the refit leaves there.
    client.window("b").create();
    pila.wait_focus("b");
    let (bar, _) = client.layer_surface("bar", &top_bar(30), BLUE);
    client.wait_surface_configured(bar);
    let state = pila.wait("refit below the bar", |s| {
        geometry_in(s, "a") == (0, 30 + BAR, 640, 770 - BAR)
    });
    let stack = |app: &str| window_in(&state, app).unwrap()["stack"].as_u64().unwrap();
    assert!(stack("a") < stack("b"), "a stays behind b");
    assert_eq!(state["focused"], "b");
}

/// A snapped window that was minimized when the bar came goes back to its
/// half below the bar.
#[test]
fn hidden_snapped_windows_refit_when_the_zone_changes() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        geometry_in(s, "a") == (0, BAR, 640, 800 - BAR)
    });
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    let (bar, _) = client.layer_surface("bar", &top_bar(30), BLUE);
    client.wait_surface_configured(bar);
    pila.wait("the usable area", |s| {
        rect(&s["outputs"][0]["usable"]).1 == 30
    });
    pila.combo("Super+Tab");
    pila.wait("back, below the bar", |s| {
        let w = window_in(s, "a").unwrap();
        w["minimized"] == false && rect(&w["geometry"]) == (0, 30 + BAR, 640, 770 - BAR)
    });
}

/// A maximized window off the screen (minimized, or on another workspace)
/// when the bar comes is refit too, not left under it when it's back.
#[test]
fn hidden_maximized_windows_refit_when_the_zone_changes() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        geometry_in(s, "a") == (0, BAR, 1280, 800 - BAR)
    });
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    let (bar, _) = client.layer_surface("bar", &top_bar(30), BLUE);
    client.wait_surface_configured(bar);
    pila.wait("the usable area", |s| {
        rect(&s["outputs"][0]["usable"]).1 == 30
    });
    pila.combo("Super+Tab");
    pila.wait("back, below the bar", |s| {
        let w = window_in(s, "a").unwrap();
        w["minimized"] == false && rect(&w["geometry"]) == (0, 30 + BAR, 1280, 770 - BAR)
    });
}

#[test]
fn layers_stack_around_windows() {
    let mut pila = TestPila::start();
    let client = pila.client();
    // Bottom: the whole output; Top and Overlay: overlapping squares.
    let everywhere = Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right;
    let (bottom, _) = client.layer_surface(
        "bottom",
        &LayerSpec {
            layer: Layer::Bottom,
            anchor: everywhere,
            size: (0, 0),
            ..LayerSpec::default()
        },
        GREEN,
    );
    client.wait_surface_configured(bottom);
    client.window("a").size(400, 300).color(RED).create();
    let w = pila.wait_window("a");
    let (x, y, ..) = rect(&w["geometry"]);
    let square = |layer| LayerSpec {
        layer,
        anchor: Anchor::Top | Anchor::Left,
        size: (100, 100),
        margin: (y as i32, 0, 0, x as i32),
        ..LayerSpec::default()
    };
    let (top, _) = client.layer_surface("top", &square(Layer::Top), BLUE);
    client.wait_surface_configured(top);
    let mut overlay_spec = square(Layer::Overlay);
    overlay_spec.margin.0 += 50;
    overlay_spec.margin.3 += 50;
    let (overlay, _) = client.layer_surface("overlay", &overlay_spec, YELLOW);
    client.wait_surface_configured(overlay);
    pila.settle();
    // Bottom shows around the window; the window over Bottom; Top over the
    // window; Overlay over Top.
    assert_eq!(pila.pixel(5.0, 795.0), rgba(GREEN));
    assert_eq!(pila.pixel((x + 300) as f64, (y + 200) as f64), rgba(RED));
    assert_eq!(pila.pixel((x + 10) as f64, (y + 10) as f64), rgba(BLUE));
    assert_eq!(pila.pixel((x + 90) as f64, (y + 90) as f64), rgba(YELLOW));
    // A fullscreen window covers Top but not Overlay.
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "a").unwrap()["geometry"]["h"] == 800
    });
    pila.settle();
    assert_eq!(pila.pixel((x + 10) as f64, (y + 10) as f64), rgba(RED));
    assert_eq!(pila.pixel((x + 90) as f64, (y + 90) as f64), rgba(YELLOW));
}

#[test]
fn a_fullscreen_window_only_covers_the_top_layer_of_its_own_output() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    pila.move_to(1500.0, 300.0);
    client.window("b").size(400, 300).color(RED).create();
    let w = pila.wait_window("b");
    assert_eq!(w["output"], "B");
    let (x, y, ..) = rect(&w["geometry"]);
    let (panel, _) = client.layer_surface(
        "panel",
        &LayerSpec {
            layer: Layer::Top,
            output: Some("B".into()),
            anchor: Anchor::Top | Anchor::Left,
            size: (100, 100),
            margin: (y as i32, 0, 0, x as i32 - 1280),
            ..LayerSpec::default()
        },
        BLUE,
    );
    client.wait_surface_configured(panel);
    // Once the client has drawn it, after that configure.
    pila.wait_pixel((x + 10) as f64, (y + 10) as f64, rgba(BLUE));

    pila.move_to(300.0, 300.0);
    client.window("a").size(400, 300).color(GREEN).create();
    pila.wait_focus("a");
    pila.combo("Super+f");
    pila.wait("fullscreen", |s| {
        window_in(s, "a").unwrap()["geometry"]["h"] == 800
    });
    pila.settle();
    assert_eq!(pila.pixel((x + 10) as f64, (y + 10) as f64), rgba(BLUE));
}

/// A fullscreen window whose minimum size is larger than the output it was
/// moved onto still covers that output's `Top` layer (and not the larger
/// neighbor output its overflow mostly overlaps).
#[test]
fn a_fullscreen_window_moved_to_a_smaller_output_covers_that_outputs_top_layer() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:640x480,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    let (panel_a, _) = client.layer_surface(
        "panel-a",
        &LayerSpec {
            layer: Layer::Top,
            output: Some("A".into()),
            anchor: Anchor::Top | Anchor::Left,
            size: (100, 100),
            ..LayerSpec::default()
        },
        RED,
    );
    client.wait_surface_configured(panel_a);
    pila.wait_pixel(20.0, 20.0, rgba(RED));

    let (panel_b, _) = client.layer_surface(
        "panel-b",
        &LayerSpec {
            layer: Layer::Top,
            output: Some("B".into()),
            anchor: Anchor::Top | Anchor::Left,
            size: (100, 100),
            ..LayerSpec::default()
        },
        BLUE,
    );
    client.wait_surface_configured(panel_b);
    pila.wait_pixel(660.0, 20.0, rgba(BLUE));

    pila.move_to(1000.0, 300.0);
    let w = client.window("w").size(1280, 800).color(GREEN).create();
    pila.wait_focus("w");
    pila.combo("Super+f");
    pila.wait("fullscreen on B", |s| {
        geometry_in(s, "w") == (640, 0, 1280, 800)
    });
    pila.wait_pixel(660.0, 20.0, rgba(GREEN));

    // Keep the old 1280x800 buffer while moving from B (1280x800) to A
    // (640x480): the buffer still overlaps B more than A, yet the window is
    // fullscreen on A and must cover A's Top layer, not B's.
    client.set_auto_draw(w, false);
    pila.combo("Super+Shift+o");
    pila.wait("moved to A", |s| geometry_in(s, "w") == (0, 0, 1280, 800));
    pila.settle();
    assert_eq!(pila.pixel(20.0, 20.0), rgba(GREEN));
    assert_eq!(pila.pixel(660.0, 20.0), rgba(BLUE));
}

/// A window "a", and over it a launcher (an overlay layer surface taking
/// the keyboard exclusively) that has the keyboard.
fn launcher_over_a_window() -> (TestPila, Client, Surf, ZwlrLayerSurfaceV1) {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (launcher, layer) = client.layer_surface(
        "launcher",
        &LayerSpec {
            layer: Layer::Overlay,
            keyboard: KeyboardInteractivity::Exclusive,
            ..LayerSpec::default()
        },
        BLUE,
    );
    client.wait_surface_configured(launcher);
    pila.wait("the launcher has the keyboard", |s| {
        s["keyboard_focus"] == "layer:launcher"
    });
    (pila, client, launcher, layer)
}

#[test]
fn an_exclusive_keyboard_layer_keeps_the_keyboard() {
    let (mut pila, client, launcher, layer) = launcher_over_a_window();
    client.wait("the client sees it", |s| {
        s.keyboard_name.as_deref() == Some("launcher")
    });
    // A new window is raised but doesn't take the keyboard.
    client.window("b").create();
    let state = pila.wait_window("b");
    let _ = state;
    let state = pila.settle();
    assert_eq!(state["keyboard_focus"], "layer:launcher");
    assert_eq!(stacking(&state), vec!["a", "b"]);
    // Keys go to the launcher.
    pila.key("a");
    client.wait("the key", |s| {
        s.events.iter().any(|e| {
            *e == common::client::Ev::Key {
                key: 30,
                pressed: false,
            }
        })
    });
    // Gone: the keyboard goes back to a window.
    layer.destroy();
    client.wl_surface_of(launcher).destroy();
    client.flush();
    pila.wait("a window has the keyboard", |s| s["focused"].is_string());
}

#[test]
fn an_on_demand_layer_gets_the_keyboard_when_clicked() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (panel, _) = client.layer_surface(
        "panel",
        &LayerSpec {
            layer: Layer::Top,
            anchor: Anchor::Bottom,
            size: (300, 40),
            keyboard: KeyboardInteractivity::OnDemand,
            ..LayerSpec::default()
        },
        BLUE,
    );
    client.wait_surface_configured(panel);
    let l = wait_layer(&mut pila, "panel");
    assert_eq!(rect(&l["geometry"]), (490, 760, 300, 40));
    // It took the keyboard when it showed up; the window takes it back.
    pila.wait("the panel has the keyboard", |s| {
        s["keyboard_focus"] == "layer:panel"
    });
    let (x, y, ..) = pila.geometry("a");
    pila.click_at((x + 10) as f64, (y + 10) as f64);
    pila.wait_focus("a");
    pila.click_at(600.0, 780.0);
    pila.wait("the panel has the keyboard", |s| {
        s["keyboard_focus"] == "layer:panel"
    });
    let (x, y, ..) = pila.geometry("a");
    pila.click_at((x + 10) as f64, (y + 10) as f64);
    pila.wait_focus("a");
}

#[test]
fn clicking_a_background_layer_clears_focus() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (wallpaper, _) = client.layer_surface(
        "wallpaper",
        &LayerSpec {
            layer: Layer::Background,
            anchor: Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            size: (0, 0),
            ..LayerSpec::default()
        },
        GREEN,
    );
    client.wait_surface_configured(wallpaper);
    client.window("a").create();
    pila.wait_focus("a");
    pila.click_at(5.0, 795.0);
    pila.wait("no focus", |s| s["focused"].is_null());
}

#[test]
fn a_layer_goes_on_the_output_it_asks_for() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    let mut spec = top_bar(25);
    spec.output = Some("B".into());
    let (bar, _) = client.layer_surface("bar", &spec, BLUE);
    assert_eq!(client.wait_surface_configured(bar), (0, 0, 1024, 25));
    let l = wait_layer(&mut pila, "bar");
    assert_eq!(l["output"], "B");
    assert_eq!(rect(&l["geometry"]), (1280, 0, 1024, 25));
    let state = pila.settle();
    assert_eq!(rect(&state["outputs"][0]["usable"]), (0, 0, 1280, 800));
    assert_eq!(rect(&state["outputs"][1]["usable"]), (1280, 25, 1024, 743));
}

/// A layer surface that names no output goes on the one under the pointer,
/// and enters it: a shell may map such a surface to learn which monitor is
/// the current one, and open its panels there.
#[test]
fn a_layer_without_an_output_goes_under_the_pointer() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    pila.move_to(1500.5, 300.25);
    let (probe, _) = client.layer_surface("probe", &LayerSpec::default(), BLUE);
    client.wait_surface_configured(probe);
    assert_eq!(wait_layer(&mut pila, "probe")["output"], "B");
    client.wait("the probe entered B", |s| {
        s.surfaces
            .iter()
            .any(|d| d.name == "probe" && d.outputs == ["B"])
    });

    pila.move_to(100.5, 300.25);
    let (second, _) = client.layer_surface("second", &LayerSpec::default(), BLUE);
    client.wait_surface_configured(second);
    assert_eq!(wait_layer(&mut pila, "second")["output"], "A");
    client.wait("the second probe entered A", |s| {
        s.surfaces
            .iter()
            .any(|d| d.name == "second" && d.outputs == ["A"])
    });
}

/// A layer surface can change layers (layer-shell v2's set_layer): a shell
/// may move its bar between top and overlay.
#[test]
fn a_layer_surface_moves_to_another_layer() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (bar, layer) = client.layer_surface("bar", &top_bar(25), BLUE);
    client.wait_surface_configured(bar);
    assert_eq!(wait_layer(&mut pila, "bar")["layer"], "top");
    layer.set_layer(Layer::Overlay);
    client.surface_data(bar, |d| d.surface.commit());
    client.flush();
    pila.wait("the bar on the overlay layer", |s| {
        layer_in(s, "bar").is_some_and(|l| l["layer"] == "overlay")
    });
    layer.set_layer(Layer::Top);
    client.surface_data(bar, |d| d.surface.commit());
    client.flush();
    pila.wait("the bar back on top", |s| {
        layer_in(s, "bar").is_some_and(|l| l["layer"] == "top")
    });
}

#[test]
fn margins_and_anchors_place_a_layer() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (corner, _) = client.layer_surface(
        "corner",
        &LayerSpec {
            anchor: Anchor::Bottom | Anchor::Right,
            size: (100, 50),
            margin: (0, 20, 10, 0),
            ..LayerSpec::default()
        },
        BLUE,
    );
    client.wait_surface_configured(corner);
    let l = wait_layer(&mut pila, "corner");
    assert_eq!(
        rect(&l["geometry"]),
        (1280 - 20 - 100, 800 - 10 - 50, 100, 50)
    );
}

#[test]
fn a_layer_rule_matches_by_namespace() {
    let mut pila = TestPila::with_config(
        "[animations]\nenabled = true\n\n[[layer-rule]]\nnamespace = \"quiet-*\"\nanimations = false\n",
    );
    let client = pila.client();
    let (quiet, _) = client.layer_surface("quiet-launcher", &LayerSpec::default(), BLUE);
    client.wait_surface_configured(quiet);
    pila.wait_log("off by rule what=\"layer-in\" id=\"quiet-launcher\"");
    let (loud, _) = client.layer_surface("launcher", &LayerSpec::default(), BLUE);
    client.wait_surface_configured(loud);
    pila.wait_log("starts what=\"layer-in\" id=\"launcher\"");
}

#[test]
fn layer_surfaces_on_a_removed_output_are_closed() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    let mut spec = top_bar(25);
    spec.output = Some("B".into());
    let (bar, _): (Surf, _) = client.layer_surface("bar", &spec, BLUE);
    client.wait_surface_configured(bar);
    wait_layer(&mut pila, "bar");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    client.wait_surface_closed(bar);
    pila.wait("no layer", |s| layer_in(s, "bar").is_none());
}

/// Qt hides a layer shell window by destroying its role object, then
/// committing the bare surface with no buffer (a launcher may do it each
/// time it closes): that must not cost the client its connection.
#[test]
fn a_surface_committed_after_its_layer_surface_is_destroyed_keeps_the_client() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let spec = LayerSpec {
        layer: Layer::Overlay,
        anchor: Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
        keyboard: KeyboardInteractivity::Exclusive,
        exclusive_zone: -1,
        ..LayerSpec::default()
    };
    let (launcher, layer) = client.layer_surface("launcher", &spec, BLUE);
    client.wait_surface_configured(launcher);
    wait_layer(&mut pila, "launcher");
    let surface = client.wl_surface_of(launcher);
    layer.destroy();
    surface.attach(None, 0, 0);
    surface.commit();
    client.roundtrip();
    pila.wait("no layer", |s| layer_in(s, "launcher").is_none());
    assert_eq!(client.error(), None);
}

/// A layer surface hidden with a null commit goes back to its state right
/// after creation; the configure that maps it again answers the client's new
/// initial commit, not the hiding one (wlr-layer-shell; what niri does).
#[test]
fn a_layer_surface_hidden_and_shown_again_maps_again() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let spec = top_bar(30);
    let (bar, layer) = client.layer_surface("bar", &spec, BLUE);
    client.wait_surface_configured(bar);
    wait_layer(&mut pila, "bar");
    let surface = client.wl_surface_of(bar);
    client.surface_data(bar, |s| s.auto_draw = false);
    surface.attach(None, 0, 0);
    surface.commit();
    client.roundtrip();
    client.roundtrip();
    let configures = client.surface_data(bar, |s| s.configures.len());
    assert_eq!(configures, 1, "a configure answered the hiding commit");

    // Shown again: its state anew, then a new initial commit.
    client.surface_data(bar, |s| s.auto_draw = true);
    layer.set_size(spec.size.0, spec.size.1);
    layer.set_anchor(spec.anchor);
    layer.set_exclusive_zone(spec.exclusive_zone);
    surface.commit();
    client.flush();
    client.wait("the configure answering it", |s| {
        s.surfaces[bar.0].configures.len() == 2
    });
    wait_layer(&mut pila, "bar");
    assert_eq!(client.error(), None);
}

/// A Top or Overlay surface that takes the keyboard on demand gets it when it
/// shows up (a launcher, a welcome dialog), as on niri and COSMIC, and gives it
/// back when it goes; one below the windows doesn't take it.
#[test]
fn an_on_demand_layer_gets_the_keyboard_when_it_maps() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let on_demand = |layer| LayerSpec {
        layer,
        anchor: Anchor::Bottom,
        size: (300, 40),
        keyboard: KeyboardInteractivity::OnDemand,
        ..LayerSpec::default()
    };
    let (dock, _) = client.layer_surface("dock", &on_demand(Layer::Bottom), GREEN);
    client.wait_surface_configured(dock);
    wait_layer(&mut pila, "dock");
    pila.stays(
        "the window keeps the keyboard",
        std::time::Duration::from_millis(100),
        |s| s["keyboard_focus"] == "a",
    );
    let (launcher, layer) = client.layer_surface("launcher", &on_demand(Layer::Overlay), BLUE);
    client.wait_surface_configured(launcher);
    pila.wait("the launcher has the keyboard", |s| {
        s["keyboard_focus"] == "layer:launcher"
    });
    layer.destroy();
    client.wl_surface_of(launcher).destroy();
    client.flush();
    pila.wait("the window has it back", |s| s["keyboard_focus"] == "a");
}

/// A window whose title bar a rule hides (`title-bar = false`), dragged by its
/// own header, stops at the top bar's edge itself: no room is kept above it for
/// a bar it doesn't have.
#[test]
fn a_moved_window_without_a_title_bar_stops_at_a_top_bar() {
    let mut pila = TestPila::with_config("[[window-rule]]\napp-id = \"a\"\ntitle-bar = false\n");
    let client = pila.client();
    client.layer_surface("bar", &top_bar(40), BLUE);
    pila.wait("the usable area", |s| {
        rect(&s["outputs"][0]["usable"]).1 == 40
    });
    client.window("a").size(400, 300).gtk_drag().create();
    let w = pila.wait_window("a");
    let (x, y, _, _) = rect(&w["geometry"]);
    pila.move_to((x + 100) as f64, (y + 10) as f64);
    pila.press("left");
    client.wait_pressed();
    pila.move_to((x + 100) as f64, (y + 30) as f64);
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    // Up past the bar (short of the top edge, which would maximize).
    pila.move_to((x + 100) as f64, 20.0);
    pila.wait("stopped at the bar's edge", |s| geometry_in(s, "a").1 == 40);
    pila.release("left");
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
}

/// Mod + left drag takes a window past the top as past any other edge, its
/// title bar under a top bar and off the screen: what it's held by stays on
/// the screen, so it can be taken back the same way (issue 97).
#[test]
fn a_mod_drag_takes_a_window_past_the_top() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.layer_surface("bar", &top_bar(40), BLUE);
    pila.wait("the usable area", |s| {
        rect(&s["outputs"][0]["usable"]).1 == 40
    });
    client.window("a").size(400, 300).create();
    let w = pila.wait_window("a");
    let (x, y, _, _) = rect(&w["geometry"]);
    let mut drag = |from: (i64, i64), to: (i64, i64), place: (i64, i64)| {
        pila.move_to(from.0 as f64, from.1 as f64);
        pila.key_press("Super");
        pila.press("left");
        pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
        pila.move_to(to.0 as f64, to.1 as f64);
        let place = (place.0, place.1, 400, 300);
        pila.wait("moved", |s| geometry_in(s, "a") == place);
        pila.release("left");
        pila.key_release("Super");
        let state = pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
        let a = window_in(&state, "a").unwrap();
        assert_eq!(rect(&a["geometry"]), place);
        assert_eq!(a["maximized"], false);
    };
    // Held near its bottom: its title bar ends above the output.
    drag((x + 100, y + 250), (x + 100, 100), (x, -150));
    drag((x + 100, 100), (x + 100, 350), (x, 100));
}

/// A focused layer surface that switches to no keyboard interactivity gives
/// the keyboard back to a window at once, with no new buffer and no click.
#[test]
fn a_layer_that_stops_taking_the_keyboard_gives_it_back() {
    let (mut pila, client, launcher, layer) = launcher_over_a_window();
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    client.wl_surface_of(launcher).commit();
    client.flush();
    pila.wait("the window has it back", |s| s["keyboard_focus"] == "a");
}

/// A bar that takes the keyboard on demand only while its menu is open (as
/// Noctalia's tray menu does) and goes back to none once the menu closes
/// leaves the keyboard to a window, not to itself.
#[test]
fn a_bar_back_to_no_keyboard_after_its_menu_gives_the_keyboard_back() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (bar, layer) = client.layer_surface("bar", &top_bar(30), BLUE);
    client.wait_surface_configured(bar);
    wait_layer(&mut pila, "bar");
    layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
    client.wl_surface_of(bar).commit();
    client.flush();
    pila.settle();
    client.roundtrip();
    // A press on the bar opens its menu, which grabs.
    pila.move_to(640.0, 15.0);
    pila.press("left");
    client.wait_pressed();
    let placement = Placement {
        size: (100, 200),
        anchor_rect: (0, 30, 1, 1),
        ..Placement::default()
    };
    let (menu, _) = client.popup("menu", Err(bar), &placement, true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the grab", |s| s["keyboard_grabbed"] == true);
    // A click outside closes it; the bar takes no keyboard again.
    pila.click_at(5.0, 795.0);
    client.wait_surface_closed(menu);
    pila.wait("the grab is gone", |s| s["keyboard_grabbed"] == false);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    client.wl_surface_of(bar).commit();
    client.flush();
    pila.wait("a window has the keyboard", |s| s["keyboard_focus"] == "a");
}

/// A Top surface that takes the keyboard on demand, shown while an Overlay
/// one has it, leaves it there: what maps below the focused layer surface
/// doesn't take the keyboard from it.
#[test]
fn a_top_layer_shown_on_demand_leaves_the_keyboard_to_an_overlay_one() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let on_demand = |layer, anchor| LayerSpec {
        layer,
        anchor,
        size: (300, 40),
        keyboard: KeyboardInteractivity::OnDemand,
        ..LayerSpec::default()
    };
    let (launcher, _) =
        client.layer_surface("launcher", &on_demand(Layer::Overlay, Anchor::Bottom), BLUE);
    client.wait_surface_configured(launcher);
    pila.wait("the launcher has the keyboard", |s| {
        s["keyboard_focus"] == "layer:launcher"
    });
    let (dialog, _) = client.layer_surface("dialog", &on_demand(Layer::Top, Anchor::Top), GREEN);
    client.wait_surface_configured(dialog);
    wait_layer(&mut pila, "dialog");
    pila.stays(
        "the launcher keeps the keyboard",
        std::time::Duration::from_millis(200),
        |s| s["keyboard_focus"] == "layer:launcher",
    );
}

/// `opacity` in a layer rule blends the surface (its popups too) with
/// what's behind it, and a reload changes it on the screen; a surface
/// the rule doesn't match stays as drawn.
#[test]
fn a_layer_rule_opacity_blends_the_surface_with_whats_behind() {
    let mut pila =
        TestPila::with_config("[[layer-rule]]\nnamespace = \"glass-*\"\nopacity = 0.5\n");
    let client = pila.client();
    let spec = |anchor| LayerSpec {
        layer: Layer::Top,
        anchor,
        size: (200, 100),
        ..LayerSpec::default()
    };
    let (glass, _) = client.layer_surface("glass-panel", &spec(Anchor::Left), RED);
    client.wait_surface_configured(glass);
    let (solid, _) = client.layer_surface("panel", &spec(Anchor::Right), RED);
    client.wait_surface_configured(solid);
    // A popup of the glass panel, at its right, over the background too.
    let (popup, _) = client.popup(
        "glass-popup",
        Err(glass),
        &Placement {
            size: (100, 50),
            anchor_rect: (200, 0, 1, 1),
            ..Placement::default()
        },
        false,
        RED,
    );
    client.wait_surface_configured(popup);
    // Below the windows, whose popups are drawn apart, above them.
    let (low, _) = client.layer_surface(
        "glass-dock",
        &LayerSpec {
            layer: Layer::Bottom,
            ..spec(Anchor::Bottom)
        },
        RED,
    );
    client.wait_surface_configured(low);
    let (low_popup, _) = client.popup(
        "glass-dock-popup",
        Err(low),
        &Placement {
            size: (100, 50),
            anchor_rect: (200, 0, 1, 1),
            ..Placement::default()
        },
        false,
        RED,
    );
    client.wait_surface_configured(low_popup);
    let state = pila.settle();
    let left = layer_in(&state, "glass-panel").unwrap()["geometry"].clone();
    let right = layer_in(&state, "panel").unwrap()["geometry"].clone();
    let middle = |g: &Value| {
        (
            g["x"].as_f64().unwrap() + 100.0,
            g["y"].as_f64().unwrap() + 50.0,
        )
    };
    // The background, where nothing is.
    let background = pila.pixel(640.0, 100.0);
    let half_red = [
        (255 + background[0] as i32) / 2,
        background[1] as i32 / 2,
        background[2] as i32 / 2,
    ];
    let about =
        |px: [u8; 4], expected: [i32; 3]| (0..3).all(|c| (px[c] as i32 - expected[c]).abs() <= 3);
    let (x, y) = middle(&left);
    let px = pila.pixel(x, y);
    assert!(about(px, half_red), "{px:?} is not about {half_red:?}");
    let px = pila.pixel(x + 150.0, y - 25.0);
    assert!(
        about(px, half_red),
        "the popup: {px:?} is not about {half_red:?}"
    );
    let dock = layer_in(&state, "glass-dock").unwrap()["geometry"].clone();
    let (x, y) = middle(&dock);
    let px = pila.pixel(x, y);
    assert!(
        about(px, half_red),
        "the dock: {px:?} is not about {half_red:?}"
    );
    let px = pila.pixel(x + 150.0, y - 25.0);
    assert!(
        about(px, half_red),
        "the dock's popup: {px:?} is not about {half_red:?}"
    );
    let (x, y) = middle(&right);
    let px = pila.pixel(x, y);
    assert!(about(px, [255, 0, 0]), "{px:?} isn't red");

    pila.write_config("[[layer-rule]]\nnamespace = \"glass-*\"\nopacity = 1.0\n");
    let (x, y) = middle(&left);
    let started = std::time::Instant::now();
    while !about(pila.pixel(x, y), [255, 0, 0]) {
        assert!(
            started.elapsed() < TIMEOUT,
            "the glass panel stays see-through"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A `Top` layer surface pushed behind a fullscreen window keeps its popups
/// behind that fullscreen window too (neither drawn nor hit above it).
#[test]
fn a_popup_of_a_fullscreen_covered_top_layer_stays_below_the_fullscreen_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (bar, _) = client.layer_surface(
        "bar",
        &LayerSpec {
            layer: Layer::Top,
            anchor: Anchor::Top | Anchor::Left | Anchor::Right,
            size: (0, 30),
            exclusive_zone: 30,
            ..LayerSpec::default()
        },
        RED,
    );
    client.wait_surface_configured(bar);
    let (popup, _) = client.popup(
        "bar-popup",
        Err(bar),
        &Placement {
            size: (120, 120),
            anchor_rect: (100, 30, 1, 1),
            ..Placement::default()
        },
        false,
        BLUE,
    );
    client.wait_surface_configured(popup);
    pila.wait_pixel(150.0, 80.0, rgba(BLUE));

    let app = pila.client();
    app.window("fs").fullscreen().color(GREEN).create();
    pila.wait_focus("fs");
    pila.wait("fullscreen", |s| geometry_in(s, "fs") == (0, 0, 1280, 800));
    pila.settle();
    assert_eq!(
        pila.pixel(150.0, 80.0),
        rgba(GREEN),
        "covered Top layer popup stays drawn below fullscreen window"
    );
    let app_before = app.buttons().len();
    pila.click_at(150.0, 80.0);
    app.wait("click reaches fullscreen window", |s| {
        s.events
            .iter()
            .filter(|e| matches!(e, common::client::Ev::Button { .. }))
            .count()
            > app_before
    });
}
