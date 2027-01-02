//! What's drawn, by pixels: title bars (focused or not, buttons on hover),
//! rounded corners with a bar and when maximized, the bell flash, the snap
//! preview, blur behind layer surfaces and windows.

mod common;

use common::client::{damaged_pixel, Decorations, Window};
use common::protocols::{LayerSpec, Placement, Surf};
use common::*;
use std::time::Duration;
use wayland_client::protocol::{wl_compositor::WlCompositor, wl_surface::WlSurface};
use wayland_protocols::ext::background_effect::v1::client::{
    ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
    ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::Layer,
    zwlr_layer_surface_v1::{Anchor, ZwlrLayerSurfaceV1},
};

const BAR_FOCUSED: [u8; 4] = [47, 49, 54, 255];
const BAR_UNFOCUSED: [u8; 4] = [38, 39, 43, 255];
const RED: [u8; 4] = [255, 255, 0, 0];
const GREEN: [u8; 4] = [255, 0, 255, 0];

#[test]
fn the_title_bar_shows_focus() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.settle();
    let px = pila.pixel((x + 4) as f64, (y - BAR / 2) as f64);
    assert!(near(px, BAR_FOCUSED, 2), "{px:?}");
    pila.click_at(5.0, 795.0);
    pila.wait("unfocused", |s| s["focused"].is_null());
    pila.settle();
    let px = pila.pixel((x + 4) as f64, (y - BAR / 2) as f64);
    assert!(near(px, BAR_UNFOCUSED, 2), "{px:?}");
}

#[test]
fn a_client_side_decorated_window_has_nothing_above_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client
        .window("a")
        .size(400, 300)
        .decorations(Decorations::Client)
        .create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.settle();
    assert_eq!(pila.pixel((x + 4) as f64, (y - BAR / 2) as f64), BACKGROUND);
}

#[test]
fn hovering_the_close_button_highlights_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, w, _) = pila.geometry("a");
    // A corner of the close button, away from its icon.
    let (bx, by) = ((x + w - 3) as f64, (y - BAR + 3) as f64);
    pila.settle();
    let before = pila.pixel(bx, by);
    pila.move_to(bx, by);
    pila.settle();
    let after = pila.pixel(bx, by);
    assert!(
        near(after, [196, 43, 28, 255], 3),
        "{before:?} -> {after:?}"
    );
}

/// A close button `button-layout` puts at the left end lights up there when
/// hovered, cut by the bar's rounded top-left corner, not the top-right.
#[test]
fn a_close_button_at_the_left_end_is_lit_there_with_the_corner_cut() {
    let mut pila =
        TestPila::with_config("corner-radius = 8\nbutton-layout = \"close:minimize,maximize\"\n");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, w, _) = pila.geometry("a");
    pila.move_to((x + BUTTON / 2) as f64, (y - BAR / 2) as f64);
    pila.settle();
    // Lit across its cell, below the corner's curve.
    let lit = pila.pixel((x + BUTTON - 3) as f64, (y - BAR + 3) as f64);
    assert!(near(lit, [196, 43, 28, 255], 3), "{lit:?}");
    let lit = pila.pixel((x + 3) as f64, (y - 3) as f64);
    assert!(near(lit, [196, 43, 28, 255], 3), "{lit:?}");
    // The corner itself shows what's behind.
    assert_eq!(pila.pixel(x as f64, (y - BAR) as f64), BACKGROUND);
    // The right end has maximize, unlit.
    let right = pila.pixel((x + w - 3) as f64, (y - 3) as f64);
    assert!(near(right, BAR_FOCUSED, 2), "{right:?}");
}

/// A title bar button held down sinks (a darker background) while the
/// pointer is on it, and no other button lights up meanwhile.
#[test]
fn a_held_title_bar_button_is_lit_only_while_the_pointer_is_on_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, w, _) = pila.geometry("a");
    // Corners of the close and minimize buttons, away from their icons.
    let close = ((x + w - 3) as f64, (y - BAR + 3) as f64);
    let minimize = ((x + w - 3 * BUTTON + 3) as f64, (y - BAR + 3) as f64);
    pila.settle();
    let (close_off, minimize_off) = (
        pila.pixel(close.0, close.1),
        pila.pixel(minimize.0, minimize.1),
    );

    pila.move_to(close.0, close.1);
    pila.press("left");
    pila.wait("close held", |s| s["pointer"]["grab"] == "button");
    pila.settle();
    let lit = pila.pixel(close.0, close.1);
    // `close-hover`, darker (`decoration::SUNKEN`).
    assert!(near(lit, [157, 34, 22, 255], 3), "{close_off:?} -> {lit:?}");

    pila.move_to(minimize.0, minimize.1);
    pila.settle();
    assert_eq!(pila.pixel(close.0, close.1), close_off);
    assert_eq!(pila.pixel(minimize.0, minimize.1), minimize_off);

    pila.move_to(close.0, close.1);
    pila.settle();
    assert_eq!(pila.pixel(close.0, close.1), lit);
    pila.release("left");
}

/// The defaults: GTK's own windows' corners, 8 px at the top, square at the
/// bottom; the bar's top corners are the window's.
#[test]
fn by_default_only_the_top_corners_are_rounded_as_gtks() {
    let example = pila::config::Config::from_toml("", &|_| None).unwrap();
    assert_eq!(example.corner_radius, 8);
    // The harness squares corners unless the test sets a radius: the
    // example's, so `rounded-corners` is the example's too.
    let mut pila = TestPila::with_config("corner-radius = 8\n");
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, w, h) = pila.geometry("a");
    pila.settle();
    assert_eq!(pila.pixel((x + 1) as f64, (y - BAR + 1) as f64), BACKGROUND);
    assert_eq!(
        pila.pixel((x + w - 2) as f64, (y - BAR + 1) as f64),
        BACKGROUND
    );
    for (cx, cy) in [(x + 1, y + h - 2), (x + w - 2, y + h - 2)] {
        assert_eq!(
            pila.pixel(cx as f64, cy as f64),
            [255, 0, 0, 255],
            "bottom corner at {cx},{cy}"
        );
    }
}

#[test]
fn rounded_corners_include_the_bar_and_go_square_when_maximized() {
    let mut pila = TestPila::with_config("corner-radius = 12\nrounded-corners = \"all\"\n");
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, w, h) = pila.geometry("a");
    pila.settle();
    // The bar's top corners and the window's bottom ones are cut.
    assert_eq!(pila.pixel((x + 1) as f64, (y - BAR + 1) as f64), BACKGROUND);
    assert_eq!(
        pila.pixel((x + w - 2) as f64, (y - BAR + 1) as f64),
        BACKGROUND
    );
    assert_eq!(pila.pixel((x + 1) as f64, (y + h - 2) as f64), BACKGROUND);
    // The window's top corners, under the bar, aren't.
    assert_eq!(pila.pixel((x + 1) as f64, (y + 1) as f64), [255, 0, 0, 255]);
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["geometry"]["w"] == 1280
    });
    pila.settle();
    assert!(near(pila.pixel(1.0, 1.0), BAR_FOCUSED, 2));
    assert_eq!(pila.pixel(1.0, 798.0), [255, 0, 0, 255]);
}

#[test]
fn the_bell_flash_lightens_the_window() {
    let mut pila = TestPila::with_config("[animations]\nenabled = true\nslowness = 4\n");
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .color([255, 40, 40, 40])
        .create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.settle();
    let base = pila.pixel((x + 200) as f64, (y + 150) as f64);
    use wayland_protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1;
    let bell: XdgSystemBellV1 = client.bind("xdg_system_bell_v1", 1);
    bell.ring(Some(&client.surface(a)));
    client.flush();
    let mut lighter = false;
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_millis(400) && !lighter {
        let px = pila.pixel((x + 200) as f64, (y + 150) as f64);
        lighter = px[0] > base[0] + 10;
    }
    assert!(lighter, "no flash over {base:?}");
    pila.wait("the flash ends", |s| {
        window_in(s, "a").unwrap()["flashing"] == false
    });
    pila.settle();
    assert_eq!(pila.pixel((x + 200) as f64, (y + 150) as f64), base);
}

/// A flash whose time is up shows until Pila draws without it, and is said
/// to be on until then.
#[test]
fn a_bell_flash_is_said_to_be_over_once_its_off_the_screen() {
    use wayland_protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1;
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .color([255, 40, 40, 40])
        .create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    let (x, y) = ((x + 200) as f64, (y + 150) as f64);
    pila.settle();
    let base = pila.pixel(x, y);
    let bell: XdgSystemBellV1 = client.bind("xdg_system_bell_v1", 1);
    bell.ring(Some(&client.surface(a)));
    client.flush();
    pila.wait("the flash drawn", |s| {
        window_in(s, "a").unwrap()["flashing"] == true && s["redraw_pending"] == false
    });
    let [state, pixel] = pila.requests_after_a_stop(
        Duration::from_millis(300),
        [
            json!({ "cmd": "state" }),
            json!({ "cmd": "pixels", "x": x, "y": y, "w": 1, "h": 1 }),
        ],
    );
    let drawn = pixel["rgba"][0] != base[0];
    let said = window_in(&state, "a").unwrap()["flashing"] == true;
    assert_eq!(said, drawn, "said to be flashing, drawn flashing");
    pila.wait("the flash over", |s| {
        window_in(s, "a").unwrap()["flashing"] == false
    });
    pila.settle();
    assert_eq!(pila.pixel(x, y), base);
}

/// `color` at `alpha` over `under`.
fn blend(color: [u8; 3], alpha: f32, under: [u8; 4]) -> [u8; 4] {
    let mix = |i: usize| {
        (f32::from(color[i]) * alpha + f32::from(under[i]) * (1.0 - alpha)).round() as u8
    };
    [mix(0), mix(1), mix(2), 255]
}

/// See-through solids with rounded corners are as strong as their opacity
/// says: a title bar whose window has one, and the bell's flash over a
/// window with a title bar.
#[test]
fn rounded_solids_keep_their_opacity() {
    use wayland_protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1;
    let mut pila = TestPila::with_config(
        "corner-radius = 8\n[colors]\nbar = \"#ffffff\"\n[[window-rule]]\napp-id = \"half\"\nopacity = 0.5\n",
    );
    let client = pila.client();
    client
        .window("half")
        .size(400, 300)
        .decorations(Decorations::Server)
        .create();
    pila.wait_focus("half");
    let (x, y, ..) = pila.geometry("half");
    pila.settle();
    let px = pila.pixel((x + 8) as f64, (y - BAR / 2) as f64);
    let expected = blend([255; 3], 0.5, BACKGROUND);
    assert!(near(px, expected, 2), "the bar: {px:?}, not {expected:?}");

    let rings = client
        .window("rings")
        .size(400, 300)
        .color([255, 40, 40, 40])
        .decorations(Decorations::Server)
        .create();
    pila.wait_focus("rings");
    let (x, y, ..) = pila.geometry("rings");
    pila.settle();
    let bell: XdgSystemBellV1 = client.bind("xdg_system_bell_v1", 1);
    bell.ring(Some(&client.surface(rings)));
    client.flush();
    let expected = blend([255; 3], 0.18, [40, 40, 40, 255]);
    pila.wait_pixel_is(
        (x + 200) as f64,
        (y + 150) as f64,
        &format!("the flash, {expected:?}"),
        |px| near(px, expected, 2),
    );
}

#[test]
fn the_snap_preview_is_drawn_while_dragging_to_an_edge() {
    let mut pila = TestPila::with_config("corner-radius = 8\n");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to(0.0, 400.0);
    pila.wait("a preview", |s| !s["snap_preview"].is_null());
    pila.settle();
    // `snap-preview`'s color as strong as it says (#6b9be64d).
    let px = pila.pixel(300.0, 100.0);
    let expected = blend([107, 155, 230], 77.0 / 255.0, BACKGROUND);
    assert!(near(px, expected, 2), "{px:?}, not {expected:?}");
    pila.release("left");
    pila.key_release("Super");
}

/// Two Bottom layers, red on the left half and green on the right; a
/// transparent Top layer of 200x200 across the middle, named `namespace`.
fn halves_and_a_glass(pila: &mut TestPila, client: &Client, namespace: &str) {
    two_halves(client);
    let (glass, _) = client.layer_surface(
        namespace,
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    pila.settle();
}

/// A red left half and a green right half of a 1280x800 output, below windows.
fn two_halves(client: &Client) {
    for (name, anchor, color) in [
        (
            "left",
            Anchor::Top | Anchor::Bottom | Anchor::Left,
            [255, 255, 0, 0],
        ),
        (
            "right",
            Anchor::Top | Anchor::Bottom | Anchor::Right,
            [255, 0, 255, 0],
        ),
    ] {
        let (surf, _) = client.layer_surface(
            name,
            &LayerSpec {
                layer: Layer::Bottom,
                anchor,
                size: (640, 0),
                ..LayerSpec::default()
            },
            color,
        );
        client.wait_surface_configured(surf);
    }
}

#[test]
fn a_blur_rule_blurs_whats_behind_a_layer() {
    let mut pila = TestPila::with_config("[[layer-rule]]\nnamespace = \"glass\"\nblur = true\n");
    let client = pila.client();
    halves_and_a_glass(&mut pila, &client, "glass");
    // Just left of the red/green edge, under the glass: a mix (once the
    // glass has been drawn with what's behind it).
    wait_mixed(&mut pila, 636.0, 400.0);
    // Outside the glass: sharp.
    assert_eq!(pila.pixel(636.0, 100.0), [255, 0, 0, 255]);
}

#[test]
fn without_blur_the_glass_is_clear() {
    let mut pila = TestPila::start();
    let client = pila.client();
    halves_and_a_glass(&mut pila, &client, "glass");
    assert_eq!(pila.pixel(636.0, 400.0), [255, 0, 0, 255]);
}

#[test]
fn a_client_can_ask_for_blur_behind_a_region() {
    let mut pila = TestPila::start();
    let client = pila.client();
    halves_and_a_glass(&mut pila, &client, "glass");
    set_blur_region(&mut pila, &client, Surf(2), &[(0, 0, 200, 200)]);
    wait_mixed(&mut pila, 636.0, 400.0);
}

const BLUE: [u8; 4] = [255, 0, 0, 255];

/// A red background layer on `output` and an empty glass over its center,
/// blurred by rule.
fn red_wallpaper_and_a_glass(pila: &mut TestPila, client: &Client, output: Option<&str>) {
    let (wallpaper, _) = client.layer_surface(
        "wallpaper",
        &LayerSpec {
            layer: Layer::Background,
            anchor: Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            size: (0, 0),
            output: output.map(str::to_string),
            ..LayerSpec::default()
        },
        RED,
    );
    client.wait_surface_configured(wallpaper);
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            output: output.map(str::to_string),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    pila.settle();
}

/// Wait until the pixel is `color`, more or less: a blur takes a frame.
#[track_caller]
fn wait_near(pila: &mut TestPila, x: f64, y: f64, color: [u8; 4]) {
    pila.wait_pixel_is(x, y, &format!("near {color:?}"), |px| near(px, color, 3));
}

/// Wait until the pixel is a mix of red and green: blurred across the edge
/// between them.
#[track_caller]
fn wait_mixed(pila: &mut TestPila, x: f64, y: f64) {
    pila.wait_pixel_is(x, y, "a mix of red and green", mixed);
}

fn mixed(px: [u8; 4]) -> bool {
    px[0] > 20 && px[1] > 20
}

const GLASS_RULE: &str = "[[layer-rule]]\nnamespace = \"glass\"\nblur = true\n";

#[test]
fn a_blur_shows_a_window_mapped_after_the_surface() {
    let mut pila = TestPila::with_config(GLASS_RULE);
    let client = pila.client();
    red_wallpaper_and_a_glass(&mut pila, &client, None);
    wait_near(&mut pila, 640.0, 400.0, [255, 0, 0, 255]);
    client.window("a").maximized().color(BLUE).create();
    pila.wait_focus("a");
    pila.settle();
    wait_near(&mut pila, 640.0, 400.0, [0, 0, 255, 255]);
}

#[test]
fn a_blur_shows_a_window_mapped_before_the_surface() {
    let mut pila = TestPila::with_config(GLASS_RULE);
    let client = pila.client();
    client.window("a").maximized().color(BLUE).create();
    pila.wait_focus("a");
    red_wallpaper_and_a_glass(&mut pila, &client, None);
    wait_near(&mut pila, 640.0, 400.0, [0, 0, 255, 255]);
}

#[test]
fn a_blur_shows_a_window_with_rounded_corners() {
    let mut pila = TestPila::with_config(&format!("corner-radius = 12\n{GLASS_RULE}"));
    let client = pila.client();
    client.window("a").size(800, 600).color(BLUE).create();
    pila.wait_focus("a");
    red_wallpaper_and_a_glass(&mut pila, &client, None);
    wait_near(&mut pila, 640.0, 400.0, [0, 0, 255, 255]);
}

#[test]
fn a_blur_on_a_second_output_shows_its_window() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        config: GLASS_RULE.into(),
        ..Default::default()
    });
    let client = pila.client();
    pila.move_to(1920.0, 400.0);
    red_wallpaper_and_a_glass(&mut pila, &client, Some("B"));
    wait_near(&mut pila, 1920.0, 400.0, [255, 0, 0, 255]);
    client.window("a").maximized().color(BLUE).create();
    pila.wait_focus("a");
    pila.settle();
    let (x, ..) = pila.geometry("a");
    assert!(x >= 1280, "on output B");
    wait_near(&mut pila, 1920.0, 400.0, [0, 0, 255, 255]);
}

#[test]
fn a_blur_keeps_to_the_clients_region() {
    let mut pila = TestPila::start();
    let client = pila.client();
    halves_and_a_glass(&mut pila, &client, "glass");
    // The glass is at 540,300. Two strips, as a client tessellates a rounded
    // shape: their bounding box covers the whole glass, they don't.
    let (surface, effect) = set_blur_region(
        &mut pila,
        &client,
        Surf(2),
        &[(150, 0, 50, 20), (0, 20, 200, 180)],
    );
    // Inside the region, by the red/green edge: mixed.
    wait_mixed(&mut pila, 636.0, 400.0);
    // The cut corner, in the strips' bounding box and by the same edge: sharp.
    assert_eq!(pila.pixel(636.0, 305.0), [255, 0, 0, 255]);
    // Another shape, with nothing changed behind it: the corner is covered,
    // the one at the bottom is cut.
    reshape_blur(
        &mut pila,
        &client,
        &surface,
        &effect,
        &[(0, 0, 200, 180), (150, 180, 50, 20)],
    );
    wait_mixed(&mut pila, 636.0, 305.0);
    assert_eq!(pila.pixel(636.0, 495.0), [255, 0, 0, 255]);
}

/// A client that destroys its background effect object loses the blur at
/// its next commit: what's behind is sharp again.
#[test]
fn destroying_the_background_effect_takes_the_blur_away() {
    let mut pila = TestPila::start();
    let client = pila.client();
    halves_and_a_glass(&mut pila, &client, "glass");
    let (surface, effect) = set_blur_region(&mut pila, &client, Surf(2), &[(0, 0, 200, 200)]);
    wait_mixed(&mut pila, 636.0, 400.0);
    effect.destroy();
    surface.commit();
    client.flush();
    pila.wait_pixel(636.0, 400.0, [255, 0, 0, 255]);
}

/// A red wallpaper and a glass on both outputs, as a shell does.
fn glasses_on_two_outputs(config: &str) -> (TestPila, Client) {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        config: config.into(),
        ..Default::default()
    });
    let client = pila.client();
    red_wallpaper_and_a_glass(&mut pila, &client, Some("A"));
    red_wallpaper_and_a_glass(&mut pila, &client, Some("B"));
    wait_near(&mut pila, 640.0, 400.0, [255, 0, 0, 255]);
    wait_near(&mut pila, 1920.0, 400.0, [255, 0, 0, 255]);
    (pila, client)
}

#[test]
fn blurs_on_two_outputs_show_their_windows() {
    let (mut pila, client) = glasses_on_two_outputs(GLASS_RULE);
    pila.move_to(1920.0, 100.0);
    client.window("a").maximized().color(BLUE).create();
    pila.wait_focus("a");
    pila.settle();
    wait_near(&mut pila, 1920.0, 400.0, [0, 0, 255, 255]);
    wait_near(&mut pila, 640.0, 400.0, [255, 0, 0, 255]);
}

#[test]
fn blurs_on_two_outputs_show_a_window_that_opens_animated() {
    let config = format!("{GLASS_RULE}\n[animations]\nenabled = true\n");
    let (mut pila, client) = glasses_on_two_outputs(&config);
    pila.move_to(1920.0, 100.0);
    client.window("a").maximized().color(BLUE).create();
    pila.wait_focus("a");
    pila.settle();
    wait_near(&mut pila, 1920.0, 400.0, [0, 0, 255, 255]);
}

#[test]
fn blurs_on_two_outputs_keep_their_backdrops() {
    // A backdrop is allocated once per surface and output.
    let (mut pila, _client) = glasses_on_two_outputs(GLASS_RULE);
    for x in 0..20 {
        pila.move_to(100.0 + x as f64, 100.0);
        pila.move_to(1400.0 + x as f64, 100.0);
    }
    let state = pila.settle();
    assert_eq!(state["blur"]["allocated"], 2, "backdrops allocated");
}

/// Red on the left half, green on the right and blue across the bottom half,
/// and a glass blurred by rule over the center, 200x200: the corners of a
/// glass of any size up to 290 have a color of their own behind them, far
/// enough from the others not to blur with them.
fn three_colors_and_a_glass(pila: &mut TestPila, client: &Client) -> (Surf, ZwlrLayerSurfaceV1) {
    two_halves(client);
    let (blue, _) = client.layer_surface(
        "blue",
        &LayerSpec {
            layer: Layer::Bottom,
            anchor: Anchor::Bottom | Anchor::Left | Anchor::Right,
            size: (0, 400),
            ..LayerSpec::default()
        },
        BLUE,
    );
    client.wait_surface_configured(blue);
    let (glass, layer) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    pila.settle();
    (glass, layer)
}

/// Make the centered glass of `three_colors_and_a_glass` `size` square.
fn resize_glass(
    pila: &mut TestPila,
    client: &Client,
    (glass, layer): &(Surf, ZwlrLayerSurfaceV1),
    size: i32,
) {
    layer.set_size(size as u32, size as u32);
    client.wl_surface_of(*glass).commit();
    client.flush();
    client.wait("the glass's new size", |s| {
        s.surfaces[glass.0]
            .configures
            .last()
            .is_some_and(|c| (c.2, c.3) == (size, size))
    });
    client.roundtrip();
    pila.settle();
}

/// The corners of the centered glass, `size` square, show what's behind them:
/// none is cut, flipped or mixed with what's past the glass.
#[track_caller]
fn glass_corners_show_their_colors(pila: &mut TestPila, size: i32) {
    let (x0, y0) = ((1280 - size) / 2, (800 - size) / 2);
    let (x1, y1) = (x0 + size - 3, y0 + size - 3);
    let (x0, y0) = (x0 + 2, y0 + 2);
    for (x, y, color, corner) in [
        (x0, y0, [255, 0, 0, 255], "top left"),
        (x1, y0, [0, 255, 0, 255], "top right"),
        (x0, y1, [0, 0, 255, 255], "bottom left"),
        (x1, y1, [0, 0, 255, 255], "bottom right"),
    ] {
        wait_near(pila, x as f64, y as f64, color);
        let px = pila.pixel(x as f64, y as f64);
        assert!(near(px, color, 3), "{corner} of {size}: {px:?}");
    }
}

#[test]
fn a_growing_blur_keeps_its_backdrop() {
    // A panel animating its size: one allocation, not one per frame.
    let mut pila = TestPila::with_config(GLASS_RULE);
    let client = pila.client();
    let glass = three_colors_and_a_glass(&mut pila, &client);
    glass_corners_show_their_colors(&mut pila, 200);
    for size in (202..=240).step_by(2) {
        resize_glass(&mut pila, &client, &glass, size);
    }
    glass_corners_show_their_colors(&mut pila, 240);
    let state = pila.settle();
    let allocated = state["blur"]["allocated"].as_u64().unwrap_or(0);
    assert!(allocated <= 2, "backdrops allocated: {allocated}");
    // Smaller again, in the same textures: what's past it now isn't shown.
    resize_glass(&mut pila, &client, &glass, 170);
    glass_corners_show_their_colors(&mut pila, 170);
    assert_eq!(pila.settle()["blur"]["allocated"], allocated);
}

#[test]
fn a_fast_growing_blur_gets_room_to_grow() {
    // A shell's control center opening, more than `BLUR_ALLOC_STEP` a frame:
    // each time it outgrows its backdrop, the next one has room for more.
    let mut pila = TestPila::with_config(GLASS_RULE);
    let client = pila.client();
    let glass = three_colors_and_a_glass(&mut pila, &client);
    resize_glass(&mut pila, &client, &glass, 50);
    let before = pila.settle()["blur"]["allocated"].as_u64().unwrap_or(0);
    for size in [210, 320, 410, 530] {
        resize_glass(&mut pila, &client, &glass, size);
    }
    let allocated = pila.settle()["blur"]["allocated"].as_u64().unwrap_or(0) - before;
    assert!(
        allocated <= 2,
        "backdrops allocated while growing: {allocated}"
    );
}

#[test]
fn a_blur_that_shrinks_a_lot_lets_its_backdrop_go() {
    let mut pila = TestPila::with_config(GLASS_RULE);
    let client = pila.client();
    let glass = three_colors_and_a_glass(&mut pila, &client);
    resize_glass(&mut pila, &client, &glass, 700);
    let allocated = pila.settle()["blur"]["allocated"].as_u64().unwrap_or(0);
    resize_glass(&mut pila, &client, &glass, 100);
    glass_corners_show_their_colors(&mut pila, 100);
    // At least once: under load a frame can show the glass already moved for
    // its new size with its old buffer, cut off by the output.
    let after = pila.settle()["blur"]["allocated"].as_u64().unwrap_or(0);
    assert!(
        after > allocated,
        "a backdrop seven times too big is let go"
    );
}

#[test]
fn a_resized_windows_backdrop_keeps_its_rounded_corners() {
    // The window's left edge is just left of the red/green edge: its left
    // corners are cut over red, and stay where they are as it grows.
    let radius = "corner-radius = 20\nblur = true";
    let mut pila = TestPila::with_config(&format!(
        "rounded-corners = \"all\"\n{}",
        glass_window_rule(638, 300, radius)
    ));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    wait_mixed(&mut pila, 639.0, 400.0);
    pila.move_to(828.0, 490.0);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    for _ in 0..10 {
        pila.move_by(2.0, 2.0);
        pila.settle();
        client.roundtrip();
    }
    pila.release("right");
    pila.key_release("Super");
    client.wait_configure(window, "the resize's end", |c| c.size == (220, 220));
    client.roundtrip();
    pila.settle();
    wait_mixed(&mut pila, 639.0, 400.0);
    assert_eq!(pila.pixel(639.0, 301.0), CLEAR, "top left");
    assert_eq!(pila.pixel(639.0, 518.0), CLEAR, "bottom left");
    assert!(mixed(pila.pixel(639.0, 330.0)), "below the corner");
    assert!(mixed(pila.pixel(639.0, 490.0)), "above the corner");
    let allocated = pila.settle()["blur"]["allocated"].as_u64().unwrap_or(0);
    assert!(allocated <= 2, "backdrops allocated: {allocated}");
}

/// Ask for blur behind `rects` of a surface, in this order: its background
/// effect object, for later changes (`reshape_blur`).
fn set_blur_region(
    pila: &mut TestPila,
    client: &Client,
    glass: Surf,
    rects: &[(i32, i32, i32, i32)],
) -> (WlSurface, ExtBackgroundEffectSurfaceV1) {
    set_blur_region_of(pila, client, client.wl_surface_of(glass), rects)
}

/// `set_blur_region` on a surface of any kind.
fn set_blur_region_of(
    pila: &mut TestPila,
    client: &Client,
    surface: WlSurface,
    rects: &[(i32, i32, i32, i32)],
) -> (WlSurface, ExtBackgroundEffectSurfaceV1) {
    let manager: ExtBackgroundEffectManagerV1 = client.bind("ext_background_effect_manager_v1", 1);
    let effect = manager.get_background_effect(&surface, &client.qh, "effect".into());
    reshape_blur(pila, client, &surface, &effect, rects);
    (surface, effect)
}

/// Give a surface's blur a new region, `rects`.
fn reshape_blur(
    pila: &mut TestPila,
    client: &Client,
    surface: &WlSurface,
    effect: &ExtBackgroundEffectSurfaceV1,
    rects: &[(i32, i32, i32, i32)],
) {
    let compositor: WlCompositor = client.lock().compositor.clone().unwrap();
    let region = compositor.create_region(&client.qh, "region".into());
    for (x, y, w, h) in rects {
        region.add(*x, *y, *w, *h);
    }
    effect.set_blur_region(Some(&region));
    surface.commit();
    client.flush();
    pila.settle();
}

#[test]
fn a_blur_has_no_gaps_at_a_fractional_scale() {
    // 1024x640 logical: red and green halves, the glass at 412,220, which is
    // the physical pixel 515,275.
    let mut pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 1.25\n");
    let client = pila.client();
    for (name, anchor, color) in [
        ("left", Anchor::Left, [255, 255, 0, 0]),
        ("right", Anchor::Right, [255, 0, 255, 0]),
    ] {
        let (surf, _) = client.layer_surface(
            name,
            &LayerSpec {
                layer: Layer::Bottom,
                anchor: Anchor::Top | Anchor::Bottom | anchor,
                size: (512, 0),
                ..LayerSpec::default()
            },
            color,
        );
        client.wait_surface_configured(surf);
    }
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    // One logical row at a time, as a client tessellates a rounded shape.
    let rows: Vec<_> = (0..200).map(|y| (0, y, 200, 1)).collect();
    set_blur_region(&mut pila, &client, glass, &rows);
    // By the red/green edge, every physical row of the glass is mixed.
    wait_mixed(&mut pila, 510.0, 320.0);
    for row in 276..524 {
        let px = pila.pixel(510.0, row as f64 / 1.25);
        assert!(mixed(px), "the physical row {row} is sharp: {px:?}");
    }
}

#[test]
fn a_blur_follows_a_change_of_scale() {
    // A glass over the whole output, whose physical size doesn't change.
    let mut pila = TestPila::with_config(&format!(
        "[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n{GLASS_RULE}"
    ));
    let client = pila.client();
    let (left, _) = client.layer_surface(
        "left",
        &LayerSpec {
            layer: Layer::Bottom,
            anchor: Anchor::Top | Anchor::Bottom | Anchor::Left,
            size: (320, 0),
            ..LayerSpec::default()
        },
        [255, 255, 0, 0],
    );
    client.wait_surface_configured(left);
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            anchor: Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            size: (0, 0),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    pila.settle();
    // 320 logical pixels are half of the screen, 640x400 here.
    wait_near(&mut pila, 100.0, 200.0, [255, 0, 0, 255]);
    pila.write_config(&format!(
        "[[output]]\nname = \"HEADLESS-1\"\nscale = 1\n{GLASS_RULE}"
    ));
    pila.wait("the new scale", |s| s["outputs"][0]["scale"] == 1.0);
    pila.settle();
    // And a quarter of it now: drawn at the old scale, it would be half.
    wait_near(&mut pila, 100.0, 400.0, [255, 0, 0, 255]);
    wait_near(&mut pila, 900.0, 400.0, BACKGROUND);
    let px = pila.pixel(500.0, 400.0);
    assert!(near(px, BACKGROUND, 3), "the red goes too far: {px:?}");
}

#[test]
fn damage_far_from_the_region_doesnt_blur_again() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(100, 100).color(BLUE).create();
    pila.wait_focus("a");
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            anchor: Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            size: (0, 0),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    // Bars at the top and the bottom; the window is in the middle, between
    // them, in their bounding box.
    set_blur_region(
        &mut pila,
        &client,
        glass,
        &[(0, 0, 1280, 20), (0, 780, 1280, 20)],
    );
    let blurred = pila.settle()["blur"]["blurred"].as_u64().unwrap();
    assert!(blurred > 0);
    for _ in 0..5 {
        client.draw(a, None);
        client.roundtrip();
        pila.settle();
    }
    assert_eq!(pila.settle()["blur"]["blurred"].as_u64().unwrap(), blurred);
}

#[test]
fn an_output_turned_off_gives_its_backdrops_up() {
    use wayland_protocols_wlr::output_power_management::v1::client::{
        zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, zwlr_output_power_v1::Mode,
    };
    let (mut pila, client) = glasses_on_two_outputs(GLASS_RULE);
    pila.wait("both backdrops", |s| s["blur"]["entries"] == 2);
    let manager: ZwlrOutputPowerManagerV1 = client.bind("zwlr_output_power_manager_v1", 1);
    let power = manager.get_output_power(&client.output("B"), &client.qh, "power".into());
    power.set_mode(Mode::Off);
    client.flush();
    pila.wait("only one left", |s| s["blur"]["entries"] == 1);
    power.set_mode(Mode::On);
    client.flush();
    pila.wait("back", |s| s["blur"]["entries"] == 2);
}

#[test]
fn a_blur_keeps_to_the_clients_region_on_a_scaled_output() {
    // 640x400 logical: red and green halves, the glass at 220,100.
    let mut pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n");
    let client = pila.client();
    for (name, anchor, color) in [
        ("left", Anchor::Left, [255, 255, 0, 0]),
        ("right", Anchor::Right, [255, 0, 255, 0]),
    ] {
        let (surf, _) = client.layer_surface(
            name,
            &LayerSpec {
                layer: Layer::Bottom,
                anchor: Anchor::Top | Anchor::Bottom | anchor,
                size: (320, 0),
                ..LayerSpec::default()
            },
            color,
        );
        client.wait_surface_configured(surf);
    }
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    set_blur_region(
        &mut pila,
        &client,
        glass,
        &[(150, 0, 50, 20), (0, 20, 200, 180)],
    );
    wait_mixed(&mut pila, 318.0, 200.0);
    assert_eq!(pila.pixel(318.0, 105.0), [255, 0, 0, 255]);
}

/// On a rotated output (800x1280 logical) the blur shows what's behind it
/// where it is: the background is drawn unrotated offscreen and turned
/// with the rest, so red and green halves come out on their sides.
#[test]
fn a_blur_shows_whats_behind_it_on_a_rotated_output() {
    let mut pila = TestPila::with_config(&format!(
        "{GLASS_RULE}\n[[output]]\nname = \"HEADLESS-1\"\ntransform = \"90\"\n"
    ));
    let client = pila.client();
    for (name, anchor, color) in [
        ("left", Anchor::Left, [255, 255, 0, 0]),
        ("right", Anchor::Right, [255, 0, 255, 0]),
    ] {
        let (surf, _) = client.layer_surface(
            name,
            &LayerSpec {
                layer: Layer::Bottom,
                anchor: Anchor::Top | Anchor::Bottom | anchor,
                size: (400, 0),
                ..LayerSpec::default()
            },
            color,
        );
        client.wait_surface_configured(surf);
    }
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    let state = pila.settle();
    assert_eq!(rect(&state["outputs"][0]["geometry"]), (0, 0, 800, 1280));
    // Outside the glass: the halves as they are.
    pila.wait_pixel(100.0, 640.0, [255, 0, 0, 255]);
    pila.wait_pixel(700.0, 640.0, [0, 255, 0, 255]);
    // Inside it (300..500 across): mixed over the edge, each side's own
    // color further in.
    wait_mixed(&mut pila, 400.0, 640.0);
    let red_side = pila.pixel(305.0, 640.0);
    let green_side = pila.pixel(495.0, 640.0);
    assert!(red_side[0] > 150 && red_side[1] < 100, "{red_side:?}");
    assert!(green_side[1] > 150 && green_side[0] < 100, "{green_side:?}");
}

/// A rule for a 200x200 window with no title bar, at `x`,`y`; `rest` are more
/// lines of it.
fn glass_window_rule(x: i32, y: i32, rest: &str) -> String {
    format!(
        "[[window-rule]]\napp-id = \"glass\"\ntitle-bar = false\nopen-size = [200, 200]\n\
         open-position = [{x}, {y}]\n{rest}\n"
    )
}

/// The red and green halves and, over the edge between them at `x`,`y`, a
/// clear window `glass`.
fn halves_and_a_glass_window(pila: &mut TestPila, client: &Client) -> Window {
    two_halves(client);
    let window = client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    pila.settle();
    window
}

const CLEAR: [u8; 4] = [255, 0, 0, 255];

#[test]
fn a_blur_rule_blurs_whats_behind_a_window() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "blur = true"));
    let client = pila.client();
    halves_and_a_glass_window(&mut pila, &client);
    wait_mixed(&mut pila, 636.0, 400.0);
    // Outside it: sharp.
    assert_eq!(pila.pixel(636.0, 100.0), CLEAR);
}

/// Seen on a TTY, on battery: back on a workspace, a blurred window's
/// backdrop was made anew (textures allocated, everything blurred again), and
/// that frame missed a refresh. It's kept while the window is on another
/// workspace or minimized.
#[test]
fn a_blurred_windows_backdrop_is_kept_while_it_is_hidden() {
    let config = format!(
        "workspaces = 2\n{}",
        glass_window_rule(540, 300, "blur = true")
    );
    let mut pila = TestPila::with_config(&config);
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    wait_mixed(&mut pila, 636.0, 400.0);
    let allocated = |pila: &mut TestPila| pila.settle()["blur"]["allocated"].as_u64().unwrap_or(0);
    let before = allocated(&mut pila);
    pila.combo("Super+2");
    pila.wait("on workspace 2", |s| s["workspace"] == 2);
    pila.settle();
    pila.combo("Super+1");
    pila.wait("back on workspace 1", |s| s["workspace"] == 1);
    wait_mixed(&mut pila, 636.0, 400.0);
    assert_eq!(allocated(&mut pila), before, "back from another workspace");
    client.request(window, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "glass").is_some_and(|w| w["minimized"] == true)
    });
    pila.settle();
    let id = pila.window("glass")["id"].as_str().unwrap().to_string();
    assert!(pila.msg(&["focus", &id]).status.success());
    pila.wait("restored", |s| {
        window_in(s, "glass").is_some_and(|w| w["minimized"] == false)
    });
    wait_mixed(&mut pila, 636.0, 400.0);
    assert_eq!(allocated(&mut pila), before, "restored");
}

/// 4/3: a title bar is 37.33 physical pixels tall, so the rows its edges
/// round to depend on where the window is.
const THIRDS: f64 = 4.0 / 3.0;

/// Windows `w0`, `w1` and `w2` of `color`, one below another on an output at
/// scale 4/3, each a logical row further from a whole physical pixel: every way
/// the edges of a title bar round there. Over the edge, at 480, between a red
/// half and the background. `height` tall; `top` goes at the top of the config, `rule` in each
/// one's window rule. With their first and last physical rows (without the bar).
fn windows_at_thirds(
    height: i32,
    top: &str,
    rule: &str,
    color: [u8; 4],
) -> (TestPila, Client, [(i32, i32); 3]) {
    let rules: String = (0..3)
        .map(|i| {
            format!(
                "[[window-rule]]\napp-id = \"w{i}\"\nopen-size = [200, {height}]\n\
                 open-position = [380, {}]\n{rule}\n",
                40 + 181 * i
            )
        })
        .collect();
    let mut pila = TestPila::with_config(&format!(
        "{top}[[output]]\nname = \"HEADLESS-1\"\nscale = {THIRDS}\n{rules}"
    ));
    let client = pila.client();
    let (half, _) = client.layer_surface(
        "half",
        &LayerSpec {
            layer: Layer::Bottom,
            anchor: Anchor::Top | Anchor::Bottom | Anchor::Left,
            size: (480, 0),
            ..LayerSpec::default()
        },
        RED,
    );
    client.wait_surface_configured(half);
    let rows = [0, 1, 2].map(|i| {
        let app = format!("w{i}");
        client.window(&app).color(color).create();
        pila.wait_focus(&app);
        let (x, y, w, h) = pila.geometry(&app);
        assert_eq!((x, w, h), (380, 200, height.into()));
        let first = (y as f64 * THIRDS).round() as i32;
        (first, first + (h as f64 * THIRDS).round() as i32 - 1)
    });
    pila.settle();
    (pila, client, rows)
}

/// The physical pixel `row` at the logical `x`.
fn at_row(pila: &mut TestPila, x: f64, row: i32) -> [u8; 4] {
    pila.pixel(x, f64::from(row) / THIRDS)
}

/// Seen in a screenshot at scale 1.3333: a bright line between a title bar and a
/// translucent terminal, at some heights only. The bar's height was rounded
/// rather than its bottom edge, which could fall a row short of the window.
#[test]
fn a_title_bar_reaches_its_window_at_a_fractional_scale() {
    let (mut pila, _client, rows) = windows_at_thirds(120, "", "", GREEN);
    for (first, _) in rows {
        for row in first - 4..first + 4 {
            let px = at_row(&mut pila, 440.0, row);
            let bar = near(px, BAR_FOCUSED, 2) || near(px, BAR_UNFOCUSED, 2);
            let window = near(px, [0, 255, 0, 255], 2);
            assert!(
                if row < first { bar } else { window },
                "the physical row {row} of the window that starts at {first}: {px:?}"
            );
        }
    }
}

/// The same at the other end: the rounded shape ended a row before the window,
/// whose last row was left with square corners.
#[test]
fn rounded_corners_reach_a_windows_last_row_at_a_fractional_scale() {
    // 120: where the shape's own height, rounded, could end a row short.
    let (mut pila, _client, rows) = windows_at_thirds(
        120,
        "corner-radius = 12\nrounded-corners = \"all\"\n",
        "",
        GREEN,
    );
    for (_, last) in rows {
        let middle = at_row(&mut pila, 440.0, last);
        assert!(near(middle, [0, 255, 0, 255], 2), "row {last}: {middle:?}");
        let corner = at_row(&mut pila, 381.0, last);
        assert_eq!(corner, CLEAR, "the corner at row {last}");
    }
}

/// And its backdrop: blurred to the window's last row, no further.
#[test]
fn a_blurred_window_is_blurred_to_its_last_row_at_a_fractional_scale() {
    for rule in ["blur = true", "blur = true\ntitle-bar = false"] {
        let (mut pila, _client, rows) = windows_at_thirds(121, "", rule, [0, 0, 0, 0]);
        // By the red half's edge: sharp, it's plain red.
        for (first, last) in rows {
            for (row, blurred) in [(first, true), (last, true), (last + 1, false)] {
                let px = at_row(&mut pila, 478.0, row);
                assert_eq!(
                    !near(px, CLEAR, 2),
                    blurred,
                    "{rule}: the physical row {row} of a window from {first} to {last}: {px:?}"
                );
            }
        }
    }
}

#[test]
fn without_blur_a_clear_window_is_clear() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, ""));
    let client = pila.client();
    halves_and_a_glass_window(&mut pila, &client);
    assert_eq!(pila.pixel(636.0, 400.0), CLEAR);
    assert_eq!(pila.state()["blur"]["entries"], 0);
}

#[test]
fn a_window_can_ask_for_blur_behind_a_region() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, ""));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    // Only its upper half.
    set_blur_region_of(
        &mut pila,
        &client,
        client.surface(window),
        &[(0, 0, 200, 100)],
    );
    wait_mixed(&mut pila, 636.0, 350.0);
    assert_eq!(pila.pixel(636.0, 450.0), CLEAR);
}

#[test]
fn a_rule_can_refuse_a_window_its_blur() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "blur = false"));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    set_blur_region_of(
        &mut pila,
        &client,
        client.surface(window),
        &[(0, 0, 200, 200)],
    );
    assert_eq!(pila.pixel(636.0, 400.0), CLEAR);
    assert_eq!(pila.state()["blur"]["entries"], 0);
}

#[test]
fn a_reload_takes_a_windows_blur_away() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "blur = true"));
    let client = pila.client();
    halves_and_a_glass_window(&mut pila, &client);
    wait_mixed(&mut pila, 636.0, 400.0);
    pila.write_config(&glass_window_rule(540, 300, ""));
    pila.wait_log("config reloaded");
    pila.wait_pixel(636.0, 400.0, CLEAR);
    pila.wait("no backdrop kept", |s| s["blur"]["entries"] == 0);
}

#[test]
fn an_opaque_window_needs_no_backdrop() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "blur = true"));
    let client = pila.client();
    two_halves(&client);
    client.window("glass").color(BLUE).create();
    pila.wait_focus("glass");
    let state = pila.settle();
    assert_eq!(state["blur"]["allocated"], 0);
}

#[test]
fn an_opaque_window_at_half_opacity_has_a_backdrop() {
    let mut pila =
        TestPila::with_config(&glass_window_rule(540, 300, "blur = true\nopacity = 0.5"));
    let client = pila.client();
    two_halves(&client);
    client.window("glass").color(BLUE).create();
    pila.wait_focus("glass");
    let state = pila.settle();
    assert_eq!(state["blur"]["entries"], 1);
}

#[test]
fn an_opaque_window_its_client_fades_has_a_backdrop() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "blur = true"));
    let client = pila.client();
    two_halves(&client);
    let glass = client.window("glass").color(BLUE).create();
    pila.wait_focus("glass");
    let state = pila.settle();
    assert_eq!(state["blur"]["entries"], 0);
    let surface = client.surface(glass);
    client.fade(&surface, 0.5);
    surface.commit();
    client.flush();
    pila.wait("its backdrop", |s| s["blur"]["entries"] == 1);
}

#[test]
fn opacity_doesnt_fade_a_windows_backdrop() {
    let blurred = |rule: &str| {
        let mut pila = TestPila::with_config(&glass_window_rule(540, 300, rule));
        let client = pila.client();
        halves_and_a_glass_window(&mut pila, &client);
        wait_mixed(&mut pila, 636.0, 400.0);
        pila.settle();
        pila.pixel(636.0, 400.0)
    };
    let whole = blurred("blur = true");
    let half = blurred("blur = true\nopacity = 0.5");
    assert!(near(whole, half, 3), "{whole:?} and {half:?}");
}

#[test]
fn a_windows_backdrop_has_its_rounded_corners() {
    // The edge between the halves runs through the corners: of its left side,
    // over red, with the window almost all right of the edge...
    let radius = "corner-radius = 20\nblur = true";
    let mut pila = TestPila::with_config(&format!(
        "rounded-corners = \"all\"\n{}",
        glass_window_rule(638, 300, radius)
    ));
    let client = pila.client();
    halves_and_a_glass_window(&mut pila, &client);
    wait_mixed(&mut pila, 639.0, 400.0);
    pila.settle();
    assert_eq!(pila.pixel(639.0, 301.0), CLEAR, "top left");
    assert_eq!(pila.pixel(639.0, 498.0), CLEAR, "bottom left");
    assert!(mixed(pila.pixel(639.0, 330.0)), "below the corner");
    drop(pila);
    // ... and of its right side, with the window just right of it, over green.
    let mut pila = TestPila::with_config(&format!(
        "rounded-corners = \"all\"\n{}",
        glass_window_rule(442, 300, radius)
    ));
    let client = pila.client();
    halves_and_a_glass_window(&mut pila, &client);
    wait_mixed(&mut pila, 641.0, 400.0);
    pila.settle();
    let green = [0, 255, 0, 255];
    assert_eq!(pila.pixel(641.0, 301.0), green, "top right");
    assert_eq!(pila.pixel(641.0, 498.0), green, "bottom right");
}

#[test]
fn a_rounded_backdrop_cut_off_by_the_output_keeps_the_right_corners() {
    // Off the bottom of the output, where its corners aren't.
    let radius = "corner-radius = 20\nblur = true";
    let mut pila = TestPila::with_config(&glass_window_rule(638, 700, radius));
    let client = pila.client();
    two_halves(&client);
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    let (_, y, ..) = pila.geometry("glass");
    if y != 700 {
        eprintln!("placed at {y}, not off the output: skipped");
        return;
    }
    wait_mixed(&mut pila, 639.0, 790.0);
    pila.settle();
    assert_eq!(pila.pixel(639.0, 701.0), CLEAR, "the top left corner");
    assert!(mixed(pila.pixel(639.0, 799.0)), "the output's edge");
}

#[test]
fn a_windows_backdrop_follows_it_and_whats_behind_it() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "blur = true"));
    let client = pila.client();
    halves_and_a_glass_window(&mut pila, &client);
    wait_mixed(&mut pila, 636.0, 400.0);
    // Dragged all the way onto the green half: no red left in it.
    pila.move_to(640.0, 400.0);
    pila.key_press("Super");
    pila.press("left");
    pila.move_by(300.0, 0.0);
    pila.release("left");
    pila.key_release("Super");
    pila.wait_pixel(636.0, 400.0, CLEAR);
    wait_near(&mut pila, 936.0, 400.0, [0, 255, 0, 255]);
}

#[test]
fn a_window_behind_a_blur_shows_and_goes() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "blur = true"));
    let client = pila.client();
    two_halves(&client);
    let behind = client.window("behind").maximized().color(BLUE).create();
    pila.wait_focus("behind");
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    pila.settle();
    wait_near(&mut pila, 636.0, 400.0, [0, 0, 255, 255]);
    client.destroy(behind);
    wait_mixed(&mut pila, 636.0, 400.0);
}

#[test]
fn a_window_seen_through_a_blur_keeps_its_frame_rate() {
    let mut pila = TestPila::with_config(&format!(
        "{}\n[[window-rule]]\napp-id = \"glass\"\nblur = true\n",
        "[[window-rule]]\napp-id = \"glass\"\ntitle-bar = false\n"
    ));
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    client
        .window("glass")
        .fullscreen()
        .color([0, 0, 0, 0])
        .create();
    pila.wait("the glass", |s| {
        window_in(s, "glass").is_some_and(|w| rect(&w["geometry"]) == (0, 0, 1280, 800))
    });
    pila.settle();
    let surface = client.surface(window);
    let started = std::time::Instant::now();
    for done in 0..6 {
        let tag = format!("frame{done}");
        let _frame = surface.frame(&client.qh, tag.clone());
        client.draw(window, None);
        client.wait_logged(&tag, "Done");
    }
    // Hidden, it would get one a second: at least 5 s, however fast the
    // machine. A slow one drawing every frame stays well under the limit.
    let took = started.elapsed();
    assert!(
        took < Duration::from_secs(4),
        "6 frame callbacks in {took:?}"
    );
}

#[test]
fn nothing_is_blurred_under_an_opaque_window() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "blur = true"));
    let client = pila.client();
    two_halves(&client);
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    wait_mixed(&mut pila, 636.0, 400.0);
    client.window("cover").fullscreen().color(BLUE).create();
    pila.wait_focus("cover");
    let blurred = pila.settle()["blur"]["blurred"].as_u64().unwrap();
    let cover = client.window("wiggle").size(100, 100).color(BLUE).create();
    pila.settle();
    client.destroy(cover);
    let state = pila.settle();
    assert_eq!(state["blur"]["blurred"].as_u64().unwrap(), blurred);
    // Kept for when it shows again.
    assert_eq!(state["blur"]["entries"], 1);
}

#[test]
fn stacked_blurs_keep_what_each_has_behind() {
    let rules = format!(
        "{}[[window-rule]]\napp-id = \"front\"\ntitle-bar = false\nopen-size = [200, 200]\n\
         open-position = [540, 300]\nblur = true\n{GLASS_RULE}",
        glass_window_rule(540, 300, "blur = true"),
    );
    let mut pila = TestPila::with_config(&rules);
    let client = pila.client();
    halves_and_a_glass_window(&mut pila, &client);
    client.window("front").color([0, 0, 0, 0]).create();
    pila.wait_focus("front");
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    pila.wait("three backdrops", |s| s["blur"]["entries"] == 3);
    wait_mixed(&mut pila, 636.0, 400.0);
}

#[test]
fn a_blurred_window_across_two_outputs_has_a_backdrop_on_each() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        config: glass_window_rule(1180, 300, "blur = true"),
        ..Default::default()
    });
    let client = pila.client();
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    pila.wait("two backdrops", |s| s["blur"]["entries"] == 2);
}

/// Read the row of pixels at `y` until `done`; whether one was a mix of red and
/// green, past the first frames: those can still be of before the change. A whole
/// row in one request: what's mixed may be moving.
fn was_mixed(pila: &mut TestPila, y: f64, done: impl Fn(&mut TestPila) -> bool) -> bool {
    let started = std::time::Instant::now();
    let mut seen = false;
    while !done(pila) {
        assert!(started.elapsed() < TIMEOUT, "it never ended");
        if started.elapsed() > Duration::from_millis(100) {
            let row = pila.request(json!({ "cmd": "pixels", "x": 0, "y": y, "w": 1280, "h": 1 }));
            let row: Vec<u8> = row["rgba"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as u8)
                .collect();
            seen |= row.as_chunks::<4>().0.iter().any(|px| mixed(*px));
        }
    }
    seen
}

const SLOW: &str = "[animations]\nenabled = true\nslowness = 4\n";

#[test]
fn a_blurred_window_opens_with_its_backdrop() {
    let mut pila = TestPila::with_config(&format!(
        "{SLOW}{}",
        glass_window_rule(540, 300, "blur = true")
    ));
    let client = pila.client();
    two_halves(&client);
    pila.settle();
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait("animating", |s| {
        window_in(s, "glass").is_some_and(|w| w["animating"] == true)
    });
    let seen = was_mixed(&mut pila, 400.0, |pila| {
        pila.state()["animations"]["running"] == false
    });
    assert!(seen, "no blur while it opened");
    wait_mixed(&mut pila, 636.0, 400.0);
}

#[test]
fn a_blurred_window_closes_with_its_backdrop() {
    let mut pila = TestPila::with_config(&format!(
        "{SLOW}{}",
        glass_window_rule(540, 300, "blur = true")
    ));
    let client = pila.client();
    two_halves(&client);
    let window = client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    pila.settle();
    wait_mixed(&mut pila, 636.0, 400.0);
    client.destroy(window);
    pila.wait("no window", |s| window_in(s, "glass").is_none());
    let seen = was_mixed(&mut pila, 400.0, |pila| {
        pila.state()["animations"]["running"] == false
    });
    assert!(seen, "no blur while it closed");
    pila.wait_pixel(636.0, 400.0, CLEAR);
}

#[test]
fn a_blurred_window_slides_away_with_its_backdrop() {
    let mut pila = TestPila::with_config(&format!(
        "{SLOW}{}",
        glass_window_rule(540, 300, "blur = true")
    ));
    let client = pila.client();
    two_halves(&client);
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    pila.settle();
    wait_mixed(&mut pila, 636.0, 400.0);
    pila.combo("Super+2");
    let seen = was_mixed(&mut pila, 400.0, |pila| {
        pila.state()["animations"]["running"] == false
    });
    assert!(seen, "no blur while it slid");
    pila.wait_pixel(636.0, 400.0, CLEAR);
    pila.combo("Super+1");
    pila.settle();
    wait_mixed(&mut pila, 636.0, 400.0);
}

/// An app that draws its own shadow (GTK) draws its own corners too: the
/// global `corner-radius` leaves it square, or Pila's rounded cut and the
/// app's shadow would make a double corner. A rule's `corner-radius` still
/// rounds it, as asked for that app.
#[test]
fn corner_radius_leaves_an_app_that_draws_its_own_shadow_to_it() {
    for (config, rounded) in [
        ("corner-radius = 30\n", false),
        (
            "corner-radius = 30\n[[window-rule]]\napp-id = \"a\"\ncorner-radius = 30\n",
            true,
        ),
    ] {
        let mut pila = TestPila::with_config(config);
        let client = pila.client();
        client
            .window("a")
            .size(400, 300)
            .color(RED)
            .decorations(common::client::Decorations::Client)
            .csd_shadow(20)
            .create();
        pila.wait_focus("a");
        let (x, y, ..) = pila.geometry("a");
        pila.settle();
        let corner = pila.pixel((x + 2) as f64, (y + 2) as f64);
        if rounded {
            assert_ne!(corner, [255, 0, 0, 255], "a rule's radius rounds it");
        } else {
            assert_eq!(
                corner,
                [255, 0, 0, 255],
                "the global radius leaves its corner to it"
            );
        }
    }
}

/// A window that draws its own shadow (GTK) keeps its own corners under the
/// global radius, but a blur behind it still has them rounded: a square
/// backdrop would show in the corners the app leaves clear.
#[test]
fn the_backdrop_of_an_app_that_draws_its_own_shadow_has_rounded_corners() {
    let config = format!(
        "corner-radius = 20\nrounded-corners = \"all\"\n{}",
        glass_window_rule(638, 300, "blur = true")
    );
    let mut pila = TestPila::with_config(&config);
    let client = pila.client();
    two_halves(&client);
    client
        .window("glass")
        .color([0, 0, 0, 0])
        .decorations(Decorations::Client)
        .csd_shadow(20)
        .create();
    pila.wait_focus("glass");
    let (x, y, _, h) = pila.geometry("glass");
    assert_eq!((x, y), (638, 300));
    wait_mixed(&mut pila, 639.0, 400.0);
    pila.settle();
    assert_eq!(pila.pixel(639.0, 301.0), CLEAR, "top left");
    assert_eq!(pila.pixel(639.0, (y + h - 2) as f64), CLEAR, "bottom left");
    assert!(mixed(pila.pixel(639.0, 330.0)), "below the corner");
}

/// With the windows' top corners only (the default), the backdrop of an app
/// that draws its own corners still has all four rounded: such an app
/// (libadwaita's) rounds its bottom corners too, and a square backdrop would
/// show there.
#[test]
fn the_backdrop_of_an_app_that_draws_its_own_corners_is_rounded_at_the_bottom_too() {
    let config = format!(
        "corner-radius = 20\n{}",
        glass_window_rule(638, 300, "blur = true")
    );
    let mut pila = TestPila::with_config(&config);
    let client = pila.client();
    two_halves(&client);
    client
        .window("glass")
        .color([0, 0, 0, 0])
        .decorations(Decorations::Client)
        .csd_shadow(20)
        .create();
    pila.wait_focus("glass");
    let (_, y, _, h) = pila.geometry("glass");
    wait_mixed(&mut pila, 639.0, 400.0);
    pila.settle();
    assert_eq!(pila.pixel(639.0, 301.0), CLEAR, "top left");
    assert_eq!(pila.pixel(639.0, (y + h - 2) as f64), CLEAR, "bottom left");
}

/// A clear popup of `parent` at 10,10 of it, of `size`: over the red/green
/// edge when its parent is the glass window at 540,300.
fn clear_popup(client: &Client, parent: Result<Window, Surf>, size: (i32, i32)) -> Surf {
    let placement = Placement {
        size,
        ..Placement::default()
    };
    let (popup, _) = client.popup("glass-popup", parent, &placement, false, [0, 0, 0, 0]);
    client.wait_surface_configured(popup);
    popup
}

#[test]
fn a_popup_can_ask_for_blur_behind_it() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, ""));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    let popup = clear_popup(&client, Ok(window), (200, 180));
    pila.wait("the popup", |s| !s["popups"].as_array().unwrap().is_empty());
    pila.settle();
    assert_eq!(pila.pixel(636.0, 400.0), CLEAR, "sharp until it asks");
    set_blur_region(&mut pila, &client, popup, &[(0, 0, 200, 180)]);
    wait_mixed(&mut pila, 636.0, 400.0);
    // Its window, outside it: still clear.
    assert_eq!(pila.pixel(636.0, 305.0), CLEAR);
}

#[test]
fn a_popups_blur_shows_its_window() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, ""));
    let client = pila.client();
    two_halves(&client);
    let window = client.window("glass").color(BLUE).create();
    pila.wait_focus("glass");
    pila.settle();
    // From over the window (to 740) to over the green half.
    let popup = clear_popup(&client, Ok(window), (400, 80));
    set_blur_region(&mut pila, &client, popup, &[(0, 0, 400, 80)]);
    // Just inside the window's edge: its blue blurred with the green.
    pila.wait_pixel_is(737.0, 350.0, "a mix of blue and green", |px| {
        px[1] > 20 && px[2] > 20
    });
}

#[test]
fn a_popups_blur_shows_the_popup_its_over() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, ""));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    // A blue menu from 550 to 650, and a clear submenu over its right edge.
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), false, BLUE);
    client.wait_surface_configured(menu);
    let submenu = clear_popup(&client, Err(menu), (200, 60));
    set_blur_region(&mut pila, &client, submenu, &[(0, 0, 200, 60)]);
    pila.wait_pixel_is(647.0, 340.0, "a mix of blue and green", |px| {
        px[1] > 20 && px[2] > 20
    });
}

#[test]
fn a_layer_surfaces_popup_can_ask_for_blur_behind_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    two_halves(&client);
    let (panel, _) = client.layer_surface(
        "panel",
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(panel);
    let popup = clear_popup(&client, Err(panel), (200, 180));
    set_blur_region(&mut pila, &client, popup, &[(0, 0, 200, 180)]);
    wait_mixed(&mut pila, 636.0, 400.0);
}

#[test]
fn a_candidate_window_can_ask_for_blur_behind_it() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, ""));
    let app = pila.client();
    halves_and_a_glass_window(&mut pila, &app);
    let ime = pila.client();
    let input_method = ime.input_method();
    let text_input = app.text_input();
    app.wait_logged("text_input", "Enter");
    // Below the text cursor: from 630,370, over the red/green edge.
    app.enable_text_input(&text_input, (90, 50, 2, 20));
    ime.wait_logged("input_method", "Activate");
    let (candidates, _popup) = ime.ime_popup(&input_method, [0, 0, 0, 0], (200, 50));
    pila.wait("the candidate window", |s| {
        !s["input_method"]["popups"].as_array().unwrap().is_empty()
    });
    pila.settle();
    assert_eq!(pila.pixel(636.0, 400.0), CLEAR, "sharp until it asks");
    set_blur_region(&mut pila, &ime, candidates, &[(0, 0, 200, 50)]);
    wait_mixed(&mut pila, 636.0, 400.0);
}

/// `popup-blur = true` blurs behind a window's popups that don't ask (GTK's
/// menus), over their geometry: not behind the shadow the app draws around it.
#[test]
fn a_popup_blur_rule_blurs_behind_a_windows_popups() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "popup-blur = true"));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    // Its geometry from 550,310 to 750,490, in a 20 px shadow.
    let popup = clear_popup(&client, Ok(window), (240, 220));
    client.set_popup_geometry(popup, (20, 20, 200, 180));
    wait_mixed(&mut pila, 636.0, 400.0);
    pila.settle();
    assert_eq!(pila.pixel(636.0, 302.0), CLEAR, "in its shadow");
    // Its window, outside it: still clear.
    assert_eq!(pila.pixel(560.0, 305.0), CLEAR);
}

/// A popup's corners are the app's own (a GTK 4 menu's are rounded): a square
/// backdrop would show in them, so `popup-corner-radius` rounds it.
#[test]
fn popup_corner_radius_rounds_the_blur_behind_popups() {
    for (rest, rounded) in [
        ("popup-blur = true", false),
        ("popup-blur = true\npopup-corner-radius = 20", true),
    ] {
        let mut pila = TestPila::with_config(&glass_window_rule(628, 300, rest));
        let client = pila.client();
        let window = halves_and_a_glass_window(&mut pila, &client);
        // From 638,310, over the red/green edge.
        clear_popup(&client, Ok(window), (200, 180));
        wait_mixed(&mut pila, 639.0, 400.0);
        pila.settle();
        let corner = pila.pixel(639.0, 311.0);
        if rounded {
            assert_eq!(corner, CLEAR, "rounded off");
        } else {
            assert!(mixed(corner), "square: {corner:?}");
        }
    }
}

/// GTK gives a popover's shape (its arrow, its rounded corners) as its input
/// region: `popup-blur = true` blurs behind that, not all of its geometry.
#[test]
fn a_popup_blur_rule_follows_the_shape_a_popup_takes_input_in() {
    let mut pila = TestPila::with_config(&glass_window_rule(628, 300, "popup-blur = true"));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    // From 638,310, over the red/green edge: an arrow on top, then its body.
    let popup = clear_popup(&client, Ok(window), (200, 180));
    let compositor: WlCompositor = client.lock().compositor.clone().unwrap();
    let region = compositor.create_region(&client.qh, "region".into());
    region.add(90, 0, 20, 20);
    region.add(0, 20, 200, 160);
    let surface = client.wl_surface_of(popup);
    surface.set_input_region(Some(&region));
    surface.commit();
    client.flush();
    wait_mixed(&mut pila, 639.0, 400.0);
    pila.settle();
    assert_eq!(pila.pixel(639.0, 311.0), CLEAR, "beside its arrow");
}

/// An input method's candidate window is a popup of the window it types into:
/// `popup-blur = true` blurs behind all of it.
#[test]
fn a_popup_blur_rule_blurs_behind_a_candidate_window() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "popup-blur = true"));
    let app = pila.client();
    halves_and_a_glass_window(&mut pila, &app);
    let ime = pila.client();
    let input_method = ime.input_method();
    let text_input = app.text_input();
    app.wait_logged("text_input", "Enter");
    // Below the text cursor: from 630,370, over the red/green edge.
    app.enable_text_input(&text_input, (90, 50, 2, 20));
    ime.wait_logged("input_method", "Activate");
    ime.ime_popup(&input_method, [0, 0, 0, 0], (200, 50));
    wait_mixed(&mut pila, 636.0, 400.0);
    // Its window, outside it: still clear.
    assert_eq!(pila.pixel(560.0, 305.0), CLEAR);
}

#[test]
fn a_popup_blur_rule_can_refuse_what_popups_ask() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "popup-blur = false"));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    let popup = clear_popup(&client, Ok(window), (200, 180));
    set_blur_region(&mut pila, &client, popup, &[(0, 0, 200, 180)]);
    assert_eq!(pila.pixel(636.0, 400.0), CLEAR);
    assert_eq!(pila.state()["blur"]["entries"], 0);
}

/// `popup-blur` is the popups' alone: with it, `blur = false` refuses the
/// window its blur but not them theirs.
#[test]
fn a_popup_blur_rule_beats_a_windows_blur_false() {
    let mut pila = TestPila::with_config(&glass_window_rule(
        540,
        300,
        "blur = false\npopup-blur = true",
    ));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    clear_popup(&client, Ok(window), (200, 180));
    wait_mixed(&mut pila, 636.0, 400.0);
    assert_eq!(pila.state()["blur"]["entries"], 1, "the popup's alone");
}

#[test]
fn a_rule_refusing_a_window_its_blur_refuses_its_popups_theirs() {
    let mut pila = TestPila::with_config(&glass_window_rule(540, 300, "blur = false"));
    let client = pila.client();
    let window = halves_and_a_glass_window(&mut pila, &client);
    let popup = clear_popup(&client, Ok(window), (200, 180));
    set_blur_region(&mut pila, &client, popup, &[(0, 0, 200, 180)]);
    assert_eq!(pila.pixel(636.0, 400.0), CLEAR);
    assert_eq!(pila.state()["blur"]["entries"], 0);
}

/// `PILA_DEBUG_DAMAGE=1`: a frame tints red what it redraws, and only that.
#[test]
fn debug_damage_tints_what_a_frame_redraws() {
    let mut pila = TestPila::start_with(Options {
        env: vec![("PILA_DEBUG_DAMAGE".into(), "1".into())],
        ..Options::default()
    });
    let client = pila.client();
    let window = client
        .window("a")
        .size(300, 200)
        .color([0xff, 0, 0, 0xff])
        .create();
    pila.wait_focus("a");
    client.roundtrip();
    pila.settle();
    let (x, y, ..) = pila.geometry("a");
    let at = |px: i64, py: i64| ((x + px) as f64, (y + py) as f64);
    let (cx, cy) = at(200, 150);
    let px = pila.pixel(cx, cy);
    assert!(
        px[0] > 50 && px[2] < 200,
        "the window just drawn is tinted: {px:?}"
    );

    // A new buffer with only its top-left corner damaged.
    client.draw_damaged(window, &[(0, 0, 100, 100)], [0, 0, 0xff]);
    client.roundtrip();
    pila.settle();
    let [r, g, b, _] = damaged_pixel(50, 50);
    let tinted = |c: u8, tint: f64| (tint + f64::from(c) * 0.75).round() as i64;
    let expected = [tinted(r, 63.75), tinted(g, 0.0), tinted(b, 0.0)];
    let (dx, dy) = at(50, 50);
    let px = pila.pixel(dx, dy);
    for (got, want) in px.iter().zip(expected) {
        assert!(
            (i64::from(*got) - want).abs() <= 2,
            "the damage is tinted: {px:?}, not {expected:?}"
        );
    }
    assert_eq!(
        pila.pixel(cx, cy),
        [0, 0, 255, 255],
        "the rest isn't any more"
    );
}

/// A blurred surface over the bare desktop background re-blurs when
/// `[colors] background` changes on config reload (even with no elements
/// behind it).
#[test]
fn blur_over_bare_background_updates_when_background_color_changes() {
    let mut pila = TestPila::with_config(
        "[colors]\nbackground = \"#ff0000\"\n\n[[layer-rule]]\nnamespace = \"glass\"\nblur = true\n",
    );
    let client = pila.client();
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            anchor: Anchor::Top | Anchor::Left,
            size: (200, 200),
            margin: (100, 0, 0, 100),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    wait_near(&mut pila, 200.0, 200.0, [255, 0, 0, 255]);

    pila.write_config(
        "[colors]\nbackground = \"#0000ff\"\n\n[[layer-rule]]\nnamespace = \"glass\"\nblur = true\n",
    );
    wait_near(&mut pila, 200.0, 200.0, [0, 0, 255, 255]);
}

/// The pixels of the global rectangle given, as last drawn.
fn pixels_in(pila: &mut TestPila, (x, y, w, h): (i32, i32, i32, i32)) -> Vec<u8> {
    let answer = pila.request(json!({ "cmd": "pixels", "x": x, "y": y, "w": w, "h": h }));
    let rgba = answer["rgba"].as_array().unwrap();
    rgba.iter().map(|v| v.as_u64().unwrap() as u8).collect()
}

/// What an app that draws at a whole scale changes is drawn smoothed on an
/// output of another, a little past what it changed: that's redrawn too, or
/// a trace of what was there stays around it (a terminal's cursor that
/// moved). Also with corners rounded, and as a thumbnail in the overview.
#[test]
fn a_change_in_a_scaled_window_leaves_no_trace_around_it() {
    for (scale, corners, overview) in [
        (1.5, 0, false),
        (1.25, 0, false),
        (0.75, 0, false),
        (3.0, 0, false),
        (1.5, 40, false),
        (1.0, 0, true),
    ] {
        let what = format!("scale {scale}, corners {corners}, overview {overview}");
        let mut pila = TestPila::with_config(&format!(
            "corner-radius = {corners}\nrounded-corners = \"all\"\n\
             [animations]\nenabled = false\n[shadow]\nenabled = false\n\
             [[output]]\nname = \"HEADLESS-1\"\nscale = {scale}\n"
        ));
        let client = pila.client();
        let size = if overview { (1200, 700) } else { (301, 201) };
        let window = client
            .window("a")
            .size(size.0, size.1)
            .color([0xff; 4])
            .create();
        pila.wait_window("a");
        let mut place = pila.geometry("a");
        if overview {
            pila.combo("Super+w");
            let state = pila.wait("the overview", |s| s["overview"]["open"] == true);
            place = rect(&state["overview"]["slots"][0]["rect"]);
            assert!(place.2 < 1200, "{what}: a thumbnail, {place:?}");
        }
        pila.settle();
        let (x, y, ..) = place;
        let around = (x as i32, y as i32, 140, 90);
        let white = pixels_in(&mut pila, around);

        // Spots, the whole window drawn with them, then only them white
        // again: what's left is a trace.
        let spots = [(3, 4, 7, 9), (51, 43, 11, 17), (120, 77, 8, 5)];
        client.commit_damaged(window, &[(0, 0, size.0, size.1)], |x, y| {
            let hit = spots
                .iter()
                .any(|&(sx, sy, w, h)| (sx..sx + w).contains(&x) && (sy..sy + h).contains(&y));
            if hit {
                [0; 3]
            } else {
                [0xff; 3]
            }
        });
        client.roundtrip();
        pila.settle();
        assert_ne!(pixels_in(&mut pila, around), white, "{what}: spots");
        client.commit_damaged(window, &spots, |_, _| [0xff; 3]);
        client.roundtrip();
        pila.settle();
        let left = pixels_in(&mut pila, around);
        let traces = left.iter().zip(&white).filter(|(a, b)| a != b).count();
        assert_eq!(traces, 0, "{what}: of a trace left");
    }
}
