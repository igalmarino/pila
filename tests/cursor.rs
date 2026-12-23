//! Shake to find the pointer (`shake_cursor.rs`): the cursor grows while
//! it's shaken and shrinks back after, drawn bigger around its hotspot. The
//! cursor hidden while typing or after a while without pointer input
//! (`cursor_hide.rs`).

mod common;

use common::*;
use serde_json::Value;
use std::time::Duration;

const ON: &str = "[cursor]\nshake-to-find = true\n";
/// Animations off, but the cursor stays big four times as long (1.6 s), so
/// a test sees it before it shrinks.
const LONG_HOLD: &str = "[animations]\nenabled = false\nslowness = 4\n";
const WHITE: [u8; 4] = [255, 255, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// Pila with `config`.
fn start(config: &str) -> TestPila {
    TestPila::with_config(config)
}

fn magnification(state: &Value) -> f64 {
    state["pointer"]["magnification"].as_f64().unwrap()
}

#[test]
fn shaking_the_pointer_makes_the_cursor_bigger_for_a_moment() {
    let mut pila = start(&format!("{ON}{LONG_HOLD}"));
    pila.move_to(640.0, 400.0);
    assert_eq!(magnification(&pila.state()), 1.0);
    pila.shake_pointer(640.0, 400.0);
    pila.wait("magnified 3 times", |s| magnification(s) == 3.0);
    // Where the pointer is doesn't change, only how big it's drawn.
    let state = pila.state();
    assert_eq!(state["pointer"]["x"], 640.0);
    assert_eq!(state["pointer"]["y"], 400.0);
    pila.wait("back to its size", |s| magnification(s) == 1.0);
}

#[test]
fn moving_without_shaking_leaves_the_cursor_alone() {
    let mut pila = start(&format!("{ON}{LONG_HOLD}"));
    // Each way of moving apart: a shake is told by the last second of motion.
    let apart = Duration::from_millis(1100);
    let at_its_size = |s: &Value| magnification(s) == 1.0;
    // Across the screen and back, once.
    for i in 0..=40 {
        pila.move_to(100.0 + 25.0 * i as f64, 100.0 + 15.0 * i as f64);
    }
    for i in 0..=40 {
        pila.move_to(1100.0 - 25.0 * i as f64, 700.0 - 15.0 * i as f64);
    }
    pila.stays("at its size after a line", apart, at_its_size);
    // Round, once (round and round fast enough is a shake too).
    for i in 0..=40 {
        let angle = i as f64 / 40.0 * std::f64::consts::TAU;
        pila.move_to(640.0 + 200.0 * angle.cos(), 400.0 + 200.0 * angle.sin());
    }
    pila.stays("at its size after a circle", apart, at_its_size);
    // A hand's tremor: back and forth, 10 px.
    for i in 0..=60 {
        pila.move_to(640.0 + 10.0 * (i % 2) as f64, 400.0);
    }
    pila.stays("at its size after a tremor", apart, at_its_size);
}

#[test]
fn it_grows_while_shaken_and_shrinks_back_gradually() {
    // Growing all the way takes 2 s of shaking at speed 4, more than the shake.
    let mut pila = start(&format!("{ON}[animations]\nenabled = true\nslowness = 4\n"));
    pila.move_to(640.0, 400.0);
    pila.shake_pointer(640.0, 400.0);
    let grown = magnification(&pila.state());
    assert!(grown > 1.0 && grown < 3.0, "{grown}");
    // Not growing any more with the pointer still.
    pila.stays(
        "as big as the shake made it",
        Duration::from_millis(300),
        |s| magnification(s) == grown,
    );
    pila.wait("shrinking", |s| magnification(s) < grown);
    pila.wait("back to its size", |s| magnification(s) == 1.0);
}

#[test]
fn how_much_it_grows_is_set_and_it_can_be_turned_off() {
    let mut pila = start(&format!("{LONG_HOLD}[cursor]\nshake-magnification = 2.0\n"));
    pila.move_to(640.0, 400.0);
    pila.shake_pointer(640.0, 400.0);
    pila.wait("magnified twice", |s| magnification(s) == 2.0);
    // Turned off while it's big: back at once, not shrinking after the hold.
    pila.write_config(&format!("{LONG_HOLD}[cursor]\nshake-to-find = false\n"));
    pila.wait("back to its size", |s| magnification(s) == 1.0);
    assert!(!pila.log().contains("cursor shaking stopped"));
    pila.shake_pointer(640.0, 400.0);
    pila.stays("at its size", Duration::from_millis(300), |s| {
        magnification(s) == 1.0
    });
}

#[test]
fn a_magnified_named_cursor_is_drawn_bigger_around_its_hotspot() {
    let mut pila = start(&format!("{ON}{LONG_HOLD}"));
    pila.move_to(640.0, 400.0);
    pila.settle();
    // Headless, as nested, a named cursor at its own size is the host's to
    // draw: nothing of it here.
    let background = pila.pixel(641.0, 440.0);
    assert_ne!(background, BLACK);
    pila.shake_pointer(640.0, 400.0);
    pila.wait("magnified", |s| magnification(s) == 3.0);
    // The built-in arrow (no theme in the tests), 11x17 px, three times:
    // its tip at the pointer, its left edge 40 px down, its white inside.
    pila.wait_pixel(641.0, 440.0, BLACK);
    assert_eq!(pila.pixel(650.0, 431.0), WHITE);
    assert_eq!(pila.pixel(639.0, 420.0), background);
    // Gone again once it's back to its size.
    pila.wait_pixel(641.0, 440.0, background);
}

/// Two outputs in one place (mirrored) both show the pointer: on both the
/// cursor goes back to its size. The harness checks each change is redrawn.
#[test]
fn a_magnified_cursor_shrinks_on_every_output_that_shows_it() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        config: format!(
            "{ON}{LONG_HOLD}[[output]]\nname = \"A\"\nposition = [0, 0]\n\
             [[output]]\nname = \"B\"\nposition = [0, 0]\n"
        ),
        ..Options::default()
    });
    pila.move_to(640.0, 400.0);
    pila.shake_pointer(640.0, 400.0);
    pila.wait("magnified", |s| magnification(s) == 3.0);
    pila.wait("back to its size", |s| magnification(s) == 1.0);
    pila.stays("nothing left to redraw", Duration::from_millis(300), |s| {
        magnification(s) == 1.0
    });
}

#[test]
fn a_client_cursor_surface_is_drawn_bigger_too() {
    let mut pila = start(&format!("{ON}{LONG_HOLD}"));
    let client = pila.client();
    let (px, py, window) = white_cursor_over_a_window(&mut pila, &client);
    assert_ne!(window, WHITE);
    // Within the window, so the cursor stays the client's.
    pila.shake_pointer(px, py);
    pila.wait("magnified", |s| magnification(s) == 3.0);
    // 16 px, three times: 48 px from the hotspot.
    pila.wait_pixel(px + 30.0, py + 30.0, WHITE);
    assert_eq!(pila.pixel(px + 47.0, py + 47.0), WHITE);
    assert_eq!(pila.pixel(px + 50.0, py + 50.0), window);
    pila.wait_pixel(px + 30.0, py + 30.0, window);
}

/// A client's cursor surface destroyed while it's the cursor: the default
/// arrow takes its place at the next frame (`Pila::before_output_frame`),
/// and what was the client's isn't drawn anymore.
#[test]
fn a_destroyed_cursor_surface_falls_back_to_the_default_arrow() {
    let mut pila = start("");
    let client = pila.client();
    client.window("a").size(500, 400).create();
    pila.wait_focus("a");
    let (x, y, ..) = rect(&pila.window("a")["geometry"]);
    let (px, py) = ((x + 300) as f64, (y + 150) as f64);
    pila.move_to(px, py);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));
    // The window drawn there first: its first frame may come after the
    // pointer's enter.
    let window = rgba([255, 200, 50, 50]);
    pila.wait_pixel(px + 30.0, py + 30.0, window);
    let serial = client.lock().pointer_enter_serial;
    let surface = {
        let compositor = client.lock().compositor.clone().unwrap();
        let surface = compositor.create_surface(&client.qh, ());
        let shm = client.lock().shm.clone().unwrap();
        common::client::paint(&shm, &client.qh, &surface, WHITE, (40, 40));
        surface
    };
    let pointer = client.lock().pointer.clone().expect("a pointer");
    pointer.set_cursor(serial, Some(&surface), 0, 0);
    client.flush();
    pila.wait("a surface cursor", |s| cursor(s) == "surface");
    pila.wait_pixel(px + 30.0, py + 30.0, WHITE);
    surface.destroy();
    client.flush();
    pila.wait("the default arrow", |s| cursor(s) == "default");
    // The arrow is smaller than 30 px: the window shows there again.
    pila.wait_pixel(px + 30.0, py + 30.0, window);
}

/// `[cursor] theme` and `size` are the cursor Pila draws, before
/// `XCURSOR_THEME` and `XCURSOR_SIZE`, and the ones of the apps it starts
/// (those that draw their own cursor read them); a reload changes them.
#[test]
fn the_cursor_theme_and_size_come_from_the_config_and_reach_spawned_apps() {
    let spawn_env = "[bindings]\n\"Mod+x\" = \"spawn env > $XDG_RUNTIME_DIR/env\"\n";
    let mut pila = start(&format!(
        "{spawn_env}[cursor]\ntheme = \"Adwaita\"\nsize = 32\n"
    ));
    let state = pila.state();
    assert_eq!(state["pointer"]["cursor_theme"], "Adwaita");
    assert_eq!(state["pointer"]["cursor_size"], 32);
    pila.combo("Super+x");
    let env = pila.wait_file("env");
    assert!(env.lines().any(|l| l == "XCURSOR_THEME=Adwaita"), "{env}");
    assert!(env.lines().any(|l| l == "XCURSOR_SIZE=32"), "{env}");
    pila.write_config(&format!(
        "{spawn_env}[cursor]\ntheme = \"Bibata\"\nsize = 48\n"
    ));
    pila.wait("the new cursor", |s| {
        s["pointer"]["cursor_theme"] == "Bibata" && s["pointer"]["cursor_size"] == 48
    });
}

/// A theme named that has no cursors (not installed, misspelled) is said,
/// not only drawn as the built-in arrow; the default one, unset, isn't.
#[test]
fn a_cursor_theme_with_no_cursors_is_warned_of() {
    let mut pila = start("[cursor]\ntheme = \"no-such-theme\"\n");
    pila.wait_log("the cursor theme has no cursors");
    assert!(pila.log().contains("no-such-theme"), "{}", pila.log_tail());
    let mut pila = start("");
    pila.wait_log("cursor theme loaded");
    assert!(
        !pila.log().contains("has no cursors"),
        "{}",
        pila.log_tail()
    );
}

/// Unset, the theme is the default one at 24, as with no XCURSOR_* (the
/// tests start Pila without them).
#[test]
fn the_cursor_theme_and_size_have_defaults() {
    let state = start("").state();
    assert_eq!(state["pointer"]["cursor_theme"], "default");
    assert_eq!(state["pointer"]["cursor_size"], 24);
}

/// A window and, over it at the returned point, a client's cursor surface:
/// 16 px of white from the hotspot. The window's color at 30 px from it.
fn white_cursor_over_a_window(pila: &mut TestPila, client: &Client) -> (f64, f64, [u8; 4]) {
    client.window("a").size(500, 400).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    let (px, py) = ((x + 300) as f64, (y + 150) as f64);
    pila.move_to(px, py);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));
    let serial = client.lock().pointer_enter_serial;
    let cursor = {
        let compositor = client.lock().compositor.clone().unwrap();
        let surface = compositor.create_surface(&client.qh, ());
        let shm = client.lock().shm.clone().unwrap();
        common::client::paint(&shm, &client.qh, &surface, WHITE, (16, 16));
        surface
    };
    let pointer = client.lock().pointer.clone().expect("a pointer");
    pointer.set_cursor(serial, Some(&cursor), 0, 0);
    client.flush();
    pila.wait("a surface cursor", |s| s["pointer"]["cursor"] == "surface");
    pila.wait_pixel(px + 8.0, py + 8.0, WHITE);
    let window = pila.pixel(px + 30.0, py + 30.0);
    (px, py, window)
}

fn cursor(state: &Value) -> &str {
    state["pointer"]["cursor"].as_str().unwrap()
}

/// `hide-when-typing`: a key that reaches a window (not a modifier alone)
/// hides the cursor, drawn or not; the pointer moving shows it again, as
/// the client last set it.
#[test]
fn typing_hides_the_cursor_until_the_pointer_moves() {
    let mut pila = start("[cursor]\nhide-when-typing = true\n");
    let client = pila.client();
    let (px, py, window) = white_cursor_over_a_window(&mut pila, &client);
    pila.key("Shift");
    pila.stays("shown after a modifier", Duration::from_millis(200), |s| {
        cursor(s) == "surface"
    });
    pila.key("a");
    pila.wait("hidden", |s| cursor(s) == "hidden");
    pila.wait_pixel(px + 8.0, py + 8.0, window);
    pila.move_by(1.0, 0.0);
    pila.wait("shown", |s| cursor(s) == "surface");
    pila.wait_pixel(px + 9.0, py + 8.0, WHITE);
    // Hidden again, the client's change waits for it to show.
    pila.key("a");
    pila.wait("hidden again", |s| cursor(s) == "hidden");
    let serial = client.lock().pointer_enter_serial;
    let pointer = client.lock().pointer.clone().expect("a pointer");
    pointer.set_cursor(serial, None, 0, 0);
    client.flush();
    client.roundtrip();
    pila.move_by(1.0, 0.0);
    pila.stays(
        "the client's hidden cursor",
        Duration::from_millis(200),
        |s| cursor(s) == "hidden",
    );
    pila.wait_pixel(px + 10.0, py + 8.0, window);
}

#[test]
fn typing_leaves_the_cursor_by_default() {
    let mut pila = start("");
    let client = pila.client();
    white_cursor_over_a_window(&mut pila, &client);
    pila.key("a");
    pila.stays("shown", Duration::from_millis(300), |s| {
        cursor(s) == "surface"
    });
}

/// `hide-after-inactive`: no pointer input for that long hides the
/// cursor; the pointer moving shows it again, and starts counting anew.
#[test]
fn the_cursor_hides_after_the_pointer_rests() {
    let mut pila = start("[cursor]\nhide-after-inactive = 400\n");
    pila.move_to(640.0, 400.0);
    pila.wait("hidden", |s| cursor(s) == "hidden");
    pila.move_by(5.0, 0.0);
    pila.wait("shown", |s| cursor(s) == "default");
    // Moving keeps it shown.
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(150));
        pila.move_by(5.0, 0.0);
        assert_eq!(cursor(&pila.state()), "default");
    }
    pila.wait("hidden after resting", |s| cursor(s) == "hidden");
}

/// `hide-after-inactive` counts from the start too: a pointer never used
/// since hides.
#[test]
fn the_cursor_hides_after_resting_since_the_start() {
    let mut pila = start("[cursor]\nhide-after-inactive = 400\n");
    pila.wait("hidden", |s| cursor(s) == "hidden");
}

/// A reload that shortens `hide-after-inactive` counts the new time, not
/// the rest of the old one.
#[test]
fn a_reload_shortening_the_rest_before_hiding_applies_at_once() {
    let mut pila = start("[cursor]\nhide-after-inactive = 600000\n");
    pila.move_to(640.0, 400.0);
    pila.write_config("[cursor]\nhide-after-inactive = 400\n");
    pila.wait("hidden", |s| cursor(s) == "hidden");
}
