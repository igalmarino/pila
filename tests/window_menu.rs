//! The window menu: opened by a right click on pila's title bar or by an app
//! (`xdg_toplevel.show_window_menu`), run with the pointer or the keyboard.

mod common;

use common::client::Ev;
use common::*;

/// The open menu (`window_menu` in the state), or Null.
fn menu(state: &Value) -> &Value {
    &state["window_menu"]
}

/// The middle of row `index` of the open menu.
fn row(state: &Value, index: i64) -> (f64, f64) {
    let (x, y, w, _) = rect(&menu(state)["geometry"]);
    ((x + w / 2) as f64, (y + 4 + index * 28 + 14) as f64)
}

/// Window `a` (400x300), focused; its geometry.
fn one_window() -> (
    TestPila,
    Client,
    common::client::Window,
    (i64, i64, i64, i64),
) {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).create();
    let state = pila.wait_focus("a");
    let geometry = geometry_in(&state, "a");
    (pila, client, a, geometry)
}

/// Right-click `a`'s title bar; the state with the menu open.
fn open_from_title_bar(pila: &mut TestPila, (x, y, ..): (i64, i64, i64, i64)) -> Value {
    pila.move_to(x as f64 + 60.0, y as f64 - 14.0);
    pila.click("right");
    pila.wait("the menu", |s| !menu(s).is_null())
}

#[test]
fn right_clicking_a_title_bar_opens_the_window_menu() {
    let (mut pila, _client, _a, geometry) = one_window();
    let state = open_from_title_bar(&mut pila, geometry);
    assert_eq!(menu(&state)["window"], "a");
    assert_eq!(
        menu(&state)["items"],
        json!([
            "Minimize",
            "Maximize",
            "Always on top",
            "On all workspaces",
            "Force close",
            "Close"
        ])
    );
    let (mx, my) = row(&state, 0);
    pila.move_to(mx, my);
    pila.wait("Minimize under the pointer", |s| menu(s)["hover"] == 0);
    pila.click("left");
    let state = pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    assert!(menu(&state).is_null());
}

#[test]
fn the_window_menu_runs_from_the_keyboard() {
    let (mut pila, client, _a, geometry) = one_window();
    open_from_title_bar(&mut pila, geometry);
    client.clear_events();
    pila.key("Escape");
    pila.wait("closed", |s| menu(s).is_null());
    client.roundtrip();
    assert!(
        !client.events().iter().any(|e| matches!(e, Ev::Key { .. })),
        "the app saw the menu's key"
    );
    open_from_title_bar(&mut pila, geometry);
    pila.key("Down");
    pila.key("Down");
    pila.wait("Maximize picked", |s| menu(s)["hover"] == 1);
    pila.key("Return");
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == true
    });
}

/// Behind one of Pila's modal panels, which takes every key and click, the
/// menu doesn't open: it would cover the panel, and take nothing.
#[test]
fn the_window_menu_doesnt_open_over_a_modal_panel() {
    let (mut pila, _client, _a, _) = one_window();
    assert!(pila.msg(&["action", "confirm-quit"]).status.success());
    pila.wait("the quit dialog", |s| !s["quit_dialog"]["shown"].is_null());
    pila.msg(&["action", "window-menu"]);
    pila.stays("no menu", std::time::Duration::from_millis(200), |s| {
        menu(s).is_null()
    });
    pila.key("Escape");
    pila.wait("the dialog closed", |s| s["quit_dialog"]["shown"].is_null());
    pila.msg(&["action", "window-menu"]);
    pila.wait("the menu", |s| !menu(s).is_null());
}

/// Up with nothing picked goes to the last item and wraps backwards;
/// "On all workspaces" puts the window on every workspace.
#[test]
fn up_starts_from_the_bottom_and_all_workspaces_runs() {
    let (mut pila, _client, _a, geometry) = one_window();
    open_from_title_bar(&mut pila, geometry);
    pila.key("Up");
    pila.wait("Close picked", |s| menu(s)["hover"] == 5);
    pila.key("Up");
    pila.key("Up");
    pila.wait("On all workspaces picked", |s| menu(s)["hover"] == 3);
    pila.key("Return");
    let state = pila.wait("on all workspaces", |s| {
        window_in(s, "a").unwrap()["all_workspaces"] == true
    });
    assert!(menu(&state).is_null());
}

/// "Close" asks the app to close; a toggle that's on (here "Always on top")
/// is marked at its row's end, where an item that's off has nothing.
#[test]
fn close_runs_and_a_toggle_thats_on_is_marked() {
    let (mut pila, client, a, geometry) = one_window();
    open_from_title_bar(&mut pila, geometry);
    for _ in 0..3 {
        pila.key("Down");
    }
    pila.wait("Always on top picked", |s| menu(s)["hover"] == 2);
    pila.key("Return");
    pila.wait("on top", |s| {
        window_in(s, "a").unwrap()["always_on_top"] == true
    });

    let state = open_from_title_bar(&mut pila, geometry);
    assert_eq!(
        menu(&state)["checked"],
        json!([false, false, true, false, false, false])
    );
    // The mark: 8 pixels square, 12 from the row's right end.
    let (x, _, w, _) = rect(&menu(&state)["geometry"]);
    let mark_x = (x + w - 12 - 4) as f64;
    let (_, on_y) = row(&state, 2);
    let (_, off_y) = row(&state, 3);
    pila.settle();
    let (on, off) = (pila.pixel(mark_x, on_y), pila.pixel(mark_x, off_y));
    assert_ne!(
        on, off,
        "no mark: {on:?} on the checked row, {off:?} off it"
    );

    let (cx, cy) = row(&state, 5);
    pila.move_to(cx, cy);
    pila.wait("Close under the pointer", |s| menu(s)["hover"] == 5);
    pila.click("left");
    client.wait("the close request", |s| s.windows[a.0].close_requested);
    pila.wait("closed", |s| menu(s).is_null());
}

#[test]
fn a_click_outside_the_window_menu_closes_it_and_reaches_nothing() {
    let (mut pila, _client, _a, geometry) = one_window();
    let other = pila.client();
    other.window("b").size(300, 200).create();
    let state = pila.wait_focus("b");
    let (bx, by, ..) = geometry_in(&state, "b");
    pila.click_at(geometry.0 as f64 + 10.0, geometry.1 as f64 + 10.0);
    pila.wait_focus("a");
    open_from_title_bar(&mut pila, geometry);
    other.clear_events();
    // b's far corner, outside the menu.
    pila.click_at(bx as f64 + 290.0, by as f64 + 190.0);
    let state = pila.wait("closed", |s| menu(s).is_null());
    assert_eq!(state["focused"], "a");
    other.roundtrip();
    assert!(
        !other
            .events()
            .iter()
            .any(|e| matches!(e, Ev::Button { .. })),
        "the click went through"
    );
}

/// A press outside the window menu (on the menu's own window, which covers
/// b here), its release coming after the pointer moved on: the release
/// reaches no window either, which would get it without its press.
#[test]
fn a_press_outside_the_window_menu_released_after_a_motion_reaches_nothing() {
    let (mut pila, client, _a, geometry) = one_window();
    open_from_title_bar(&mut pila, geometry);
    pila.settle();
    client.roundtrip();
    client.clear_events();
    pila.move_to(geometry.0 as f64 + 300.0, geometry.1 as f64 + 250.0);
    pila.press("left");
    pila.wait("closed", |s| menu(s).is_null());
    pila.move_by(-5.0, -5.0);
    pila.settle();
    pila.release("left");
    pila.move_by(-5.0, -5.0);
    pila.settle();
    client.roundtrip();
    assert!(
        !client
            .events()
            .iter()
            .any(|e| matches!(e, Ev::Button { .. })),
        "the release went through: {:?}",
        client.events()
    );
}

/// While that press is held, a menu opened from the keyboard stays open:
/// the closed menu's grab, which waits for the release, takes nothing with
/// it.
#[test]
fn a_menu_opened_while_a_press_outside_the_last_one_is_held_stays_open() {
    let (mut pila, _client, _a, geometry) = one_window();
    open_from_title_bar(&mut pila, geometry);
    pila.move_to(geometry.0 as f64 + 300.0, geometry.1 as f64 + 250.0);
    pila.press("left");
    pila.wait("closed", |s| menu(s).is_null());
    assert!(pila.msg(&["action", "window-menu"]).status.success());
    pila.wait("the new menu", |s| !menu(s).is_null());
    pila.release("left");
    pila.stays("still open", std::time::Duration::from_millis(200), |s| {
        !menu(s).is_null()
    });
}

#[test]
fn an_app_can_open_its_window_menu() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .decorations(common::client::Decorations::Client)
        .create();
    let state = pila.wait_focus("a");
    let (x, y, ..) = geometry_in(&state, "a");
    // A right press on its own title bar; it asks with that press's serial.
    pila.move_to(x as f64 + 50.0, y as f64 + 10.0);
    pila.press("right");
    client.wait_pressed();
    let serial = client.last_serial();
    let seat = client.seat();
    client.request(a, |t| t.show_window_menu(&seat, serial, 50, 10));
    let state = pila.wait("the menu", |s| !menu(s).is_null());
    assert_eq!(rect(&menu(&state)["geometry"]).0, x + 50);
    assert_eq!(rect(&menu(&state)["geometry"]).1, y + 10);
    // Releasing where it opened runs nothing.
    pila.release("right");
    let (mx, my) = row(&state, 2);
    pila.move_to(mx, my);
    pila.click("left");
    pila.wait("on top", |s| {
        window_in(s, "a").unwrap()["always_on_top"] == true
    });
    // Its mark shows the next time.
    pila.move_to(x as f64 + 50.0, y as f64 + 10.0);
    pila.press("right");
    client.wait("another press", |s| {
        s.events
            .iter()
            .filter(|e| matches!(e, Ev::Button { pressed: true, .. }))
            .count()
            == 2
    });
    let serial = client.last_serial();
    client.request(a, |t| t.show_window_menu(&seat, serial, 50, 10));
    let state = pila.wait("the menu again", |s| !menu(s).is_null());
    assert_eq!(
        menu(&state)["checked"],
        json!([false, false, true, false, false, false])
    );
}

#[test]
fn a_window_menu_needs_a_real_press() {
    let (mut pila, client, a, _) = one_window();
    let seat = client.seat();
    client.request(a, |t| t.show_window_menu(&seat, 12345, 10, 10));
    client.roundtrip();
    pila.stays("no menu", std::time::Duration::from_millis(100), |s| {
        menu(s).is_null()
    });
}

/// With the menu open, a right click elsewhere is still a right click: on
/// another title bar it opens that window's menu, in an app it reaches the
/// app (its own menu, or one it asks pila for).
#[test]
fn a_right_click_elsewhere_closes_the_window_menu_and_counts() {
    let (mut pila, client, _a, (ax, ay, ..)) = one_window();
    let other = pila.client();
    other.window("b").size(300, 200).create();
    let state = pila.wait_focus("b");
    let (bx, by, ..) = geometry_in(&state, "b");
    pila.move_to(bx as f64 + 10.0, by as f64 - 14.0);
    pila.click("right");
    pila.wait("b's menu", |s| menu(s)["window"] == "b");
    // a's title bar, left of b (cascaded).
    pila.move_to(ax as f64 + 10.0, ay as f64 - 14.0);
    pila.click("right");
    pila.wait("a's menu", |s| menu(s)["window"] == "a");
    // Inside a, away from the menu: the app gets the press, and its
    // release, which came with it (a quick click): the press isn't left
    // held, the pointer in its grab.
    client.clear_events();
    pila.move_to(ax as f64 + 350.0, ay as f64 + 250.0);
    pila.click("right");
    pila.wait("closed", |s| menu(s).is_null());
    client.wait("the app's right press, then its release", |s| {
        let buttons: Vec<bool> = s
            .events
            .iter()
            .filter_map(|e| match e {
                Ev::Button {
                    button: 0x111,
                    pressed,
                    ..
                } => Some(*pressed),
                _ => None,
            })
            .collect();
        buttons == [true, false]
    });
    pila.wait("no grab left", |s| s["pointer"]["grabbed"] == false);
}

/// GTK asks for the menu when it handles the press, often after the release
/// arrived (a quick click): the serial of that press, from that client,
/// still opens it. A press of someone else, or an old one, doesn't.
#[test]
fn an_app_can_open_its_window_menu_after_a_quick_click() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .decorations(common::client::Decorations::Client)
        .create();
    let state = pila.wait_focus("a");
    let (x, y, ..) = geometry_in(&state, "a");
    pila.move_to(x as f64 + 50.0, y as f64 + 10.0);
    pila.click("right");
    client.wait("the release", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
    let press = client
        .events()
        .iter()
        .find_map(|e| match e {
            Ev::Button {
                pressed: true,
                serial,
                ..
            } => Some(*serial),
            _ => None,
        })
        .expect("the press");
    let seat = client.seat();
    client.request(a, |t| t.show_window_menu(&seat, press, 50, 10));
    let state = pila.wait("the menu", |s| !menu(s).is_null());
    assert_eq!(rect(&menu(&state)["geometry"]).0, x + 50);
    pila.key("Escape");
    pila.wait("closed", |s| menu(s).is_null());
    // A later click makes that press old.
    pila.click("left");
    client.roundtrip();
    client.request(a, |t| t.show_window_menu(&seat, press, 50, 10));
    client.roundtrip();
    pila.stays("no menu", std::time::Duration::from_millis(100), |s| {
        menu(s).is_null()
    });
}

/// The release of the right click that opened the menu, a few pixels away
/// (a hand on a touchpad), lands on its first item: that's not a choice.
#[test]
fn the_release_of_the_opening_click_runs_nothing() {
    let (mut pila, _client, _a, (x, y, ..)) = one_window();
    pila.move_to(x as f64 + 60.0, y as f64 - 14.0);
    pila.press("right");
    pila.wait("the menu", |s| !menu(s).is_null());
    pila.move_to(x as f64 + 66.0, y as f64 - 6.0);
    pila.wait("over its first item", |s| menu(s)["hover"] == 0);
    pila.release("right");
    let state = pila.settle();
    assert!(!menu(&state).is_null(), "the menu closed");
    assert_eq!(window_in(&state, "a").unwrap()["minimized"], false);
    // A real click on it still runs it.
    pila.click("left");
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
}

/// A real pointer sits between pixels: the menu opens at its position rounded
/// to a pixel, and the press that opened it must not count as one outside it
/// (it reopened the menu in a loop, which never showed).
#[test]
fn a_menu_opened_between_pixels_stays_open() {
    let (mut pila, _client, _a, (x, y, ..)) = one_window();
    pila.move_to(x as f64 + 60.6, y as f64 - 13.6);
    pila.click("right");
    let state = pila.wait("the menu", |s| !menu(s).is_null());
    let opened = menu(&state)["geometry"].clone();
    let state = pila.settle();
    assert_eq!(menu(&state)["geometry"], opened, "the menu was reopened");
    let (mx, my, ..) = rect(&opened);
    assert!((mx as f64) <= x as f64 + 60.6 && (my as f64) <= y as f64 - 13.6);
}

/// The menu is drawn in front of Pila's other panels: the cheatsheet shown
/// (by `pila msg action`, say) while it's open doesn't cover it.
#[test]
fn the_window_menu_is_drawn_in_front_of_the_cheatsheet() {
    let (mut pila, _client, _a, geometry) = one_window();
    let state = open_from_title_bar(&mut pila, geometry);
    let (mx, my, mw, _) = rect(&menu(&state)["geometry"]);
    let (x, y) = ((mx + mw - 30) as f64, row(&state, 5).1);
    pila.move_to(x, y);
    pila.wait("Close under the pointer", |s| menu(s)["hover"] == 5);
    let desktop = pila.pixel(5.0, 5.0);
    let actions = pila.request(json!({ "cmd": "actions" }))["actions"].clone();
    let index = actions
        .as_array()
        .unwrap()
        .iter()
        .position(|a| a == "ShowShortcuts")
        .unwrap();
    pila.request(json!({ "cmd": "action", "index": index }));
    let state = pila.wait("the cheatsheet", |s| s["shortcuts_view"]["shown"] == true);
    let (sx, sy, sw, sh) = rect(&state["shortcuts_view"]["rect"]);
    assert!(
        (sx..sx + sw).contains(&(x as i64)) && (sy..sy + sh).contains(&(y as i64)),
        "the row isn't over the cheatsheet {:?} {:?}",
        (sx, sy, sw, sh),
        (mx, my)
    );
    assert!(!menu(&state).is_null(), "the menu still open");
    // Drawn once its text is there.
    pila.wait_pixel_is((sx + 5) as f64, (sy + 5) as f64, "the cheatsheet", |p| {
        p != desktop
    });
    // The accent, the row under the pointer's.
    assert_eq!(pila.pixel(x, y), ACCENT);
}

/// The menu is drawn as Pila's other panels: on `bar-inactive` with a
/// border of `hover`, the row under the pointer on the accent.
#[test]
fn the_window_menu_looks_like_pilas_other_panels() {
    let (mut pila, _client, _a, geometry) = one_window();
    let state = open_from_title_bar(&mut pila, geometry);
    let (x, y, w, h) = rect(&menu(&state)["geometry"]);
    let (_, row_y) = row(&state, 4);
    pila.move_to((x + w - 30) as f64, row_y);
    pila.wait("Close under the pointer", |s| menu(s)["hover"] == 4);
    pila.settle();
    assert_eq!(pila.pixel((x + w - 30) as f64, row_y), ACCENT, "the hover");
    assert_eq!(
        pila.pixel((x + w - 30) as f64, (y + 2) as f64),
        [0x26, 0x27, 0x2b, 255],
        "the background: bar-inactive"
    );
    assert_eq!(
        pila.pixel((x - 1) as f64, (y + h / 2) as f64),
        [0x3f, 0x42, 0x49, 255],
        "the border: hover"
    );
}

/// The menu's rows follow its window while it's open, and are redrawn
/// when they change though nothing else on screen does: its window
/// minimized, then maximized by its app (Maximize becomes Restore).
#[test]
fn the_window_menu_is_redrawn_when_its_window_changes_out_of_sight() {
    let (mut pila, client, a, _) = one_window();
    pila.combo("Alt+space");
    let state = pila.wait("the menu", |s| !menu(s).is_null());
    assert_eq!(menu(&state)["items"][1], "Maximize", "{}", menu(&state));
    client.request(a, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    let state = pila.settle();
    assert!(!menu(&state).is_null(), "still open");
    client.request(a, |t| t.set_maximized());
    pila.wait("maximized", |s| {
        window_in(s, "a").unwrap()["maximized"] == true
    });
    let state = pila.wait("Restore", |s| menu(s)["items"][1] == "Restore");
    // Drawn as it is: the check of redraws (`PILA_HEADLESS_CHECK_REDRAWS`)
    // finds nothing changed that no redraw was asked for.
    for _ in 0..5 {
        pila.settle();
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(pila.alive());
    let _ = state;
}

/// Alt+Space (`window-menu`) opens the focused window's menu from the
/// keyboard, as on other desktops, at the top-left of its contents; it runs
/// with the keys, and the app sees neither the space nor them (108: Down).
/// With no window focused it opens nothing.
#[test]
fn alt_space_opens_the_focused_windows_menu() {
    const KEY_SPACE: u32 = 57;
    let (mut pila, client, _a, (x, y, _, _)) = one_window();
    client.clear_events();
    pila.combo("Alt+space");
    let state = pila.wait("the menu", |s| !menu(s).is_null());
    assert_eq!(menu(&state)["window"], "a");
    let (mx, my, _, _) = rect(&menu(&state)["geometry"]);
    assert_eq!((mx, my), (x, y));
    pila.key("Down");
    pila.wait("Minimize picked", |s| menu(s)["hover"] == 0);
    pila.key("Return");
    // The only window gone: nothing is focused.
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true && s["focused"].is_null()
    });
    client.roundtrip();
    assert!(
        !client
            .events()
            .iter()
            .any(|e| matches!(e, Ev::Key { key, .. } if *key == KEY_SPACE || *key == 108)),
        "the app saw the menu's keys: {:?}",
        client.events()
    );

    pila.combo("Alt+space");
    pila.stays("no menu", std::time::Duration::from_millis(200), |s| {
        menu(s).is_null()
    });
}

/// A window pushed partly off the left of the screen gets its `window-menu`
/// on the screen: with the window's top-left corner on no output, the menu
/// is kept inside the first one (`Pila::output_at`).
#[test]
fn the_window_menu_of_a_window_partly_off_screen_stays_on_it() {
    let (mut pila, _client, _a, (x, y, _, _)) = one_window();
    pila.move_to((x + 300) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to(100.0, (y + 100) as f64);
    pila.wait("partly off the left", |s| geometry_in(s, "a").0 < 0);
    pila.release("left");
    pila.key_release("Super");
    pila.wait("the grab to end", |s| s["pointer"]["grabbed"] == false);
    pila.combo("Alt+space");
    let state = pila.wait("the menu", |s| !menu(s).is_null());
    let (mx, my, _, _) = rect(&menu(&state)["geometry"]);
    assert!(mx >= 0 && my >= 0, "the menu at {mx},{my}");
}

/// A window of a fixed size (minimum = maximum) can't be maximized: its
/// menu has no Maximize, as its title bar has no maximize button.
#[test]
fn a_fixed_size_windows_menu_has_no_maximize() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client
        .window("a")
        .size(400, 300)
        .min_size(400, 300)
        .max_size(400, 300)
        .create();
    pila.wait_focus("a");
    pila.combo("Alt+space");
    let state = pila.wait("the menu", |s| !menu(s).is_null());
    assert_eq!(
        menu(&state)["items"],
        json!([
            "Minimize",
            "Always on top",
            "On all workspaces",
            "Force close",
            "Close"
        ])
    );
    // Its rows run what they show.
    pila.key("Down");
    pila.key("Down");
    pila.wait("Always on top picked", |s| menu(s)["hover"] == 1);
    pila.key("Return");
    pila.wait("on top", |s| {
        window_in(s, "a").unwrap()["always_on_top"] == true
    });
}

/// "Force close" ends the window's app, for one that's hung and ignores
/// Close: a Wayland app is disconnected, and its other windows go with it;
/// another app's windows stay.
#[test]
fn force_close_disconnects_the_app() {
    let (mut pila, client, a, geometry) = one_window();
    let other = pila.client();
    other.window("other").size(200, 200).create();
    pila.wait_window("other");
    client.window("a2").size(200, 200).create();
    pila.wait_focus("a2");
    client.expect_error();
    open_from_title_bar(&mut pila, geometry);
    for _ in 0..2 {
        pila.key("Up");
    }
    pila.wait("Force close picked", |s| menu(s)["hover"] == 4);
    pila.key("Return");
    client.wait_error();
    pila.wait("its windows gone", |s| {
        window_in(s, "a").is_none() && window_in(s, "a2").is_none()
    });
    assert!(window_in(&pila.state(), "other").is_some());
    other.roundtrip();
    assert_eq!(other.error(), None);
    // It was never asked to close: it wouldn't have.
    assert!(!client.with_window(a, |w| w.close_requested));
}

/// The menu opened again while one is open (an app asking again with the
/// same press, `window-menu` from `pila msg`) takes its place: the new one
/// stays open, and the output the old one showed on is redrawn without it
/// (the headless check of redraws fails otherwise).
#[test]
fn a_window_menu_opened_again_replaces_the_open_one() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .decorations(common::client::Decorations::Client)
        .create();
    let state = pila.wait_focus("a");
    let (x, y, w, _) = geometry_in(&state, "a");
    assert!(x + w <= 1280, "a is on A alone");
    // A right press on it; it asks for the menu on B first, where nothing
    // else of it shows, then again on A.
    pila.move_to((x + 50) as f64, (y + 10) as f64);
    pila.press("right");
    client.wait_pressed();
    let serial = client.last_serial();
    let seat = client.seat();
    let on_b = (1280 + 100 - x) as i32;
    client.request(a, |t| t.show_window_menu(&seat, serial, on_b, 10));
    let state = pila.wait("the menu on B", |s| !menu(s).is_null());
    assert_eq!(rect(&menu(&state)["geometry"]).0, 1280 + 100);
    pila.settle();
    client.request(a, |t| t.show_window_menu(&seat, serial, 10, 10));
    let state = pila.wait("the menu again, on A", |s| {
        !menu(s).is_null() && rect(&menu(s)["geometry"]).0 == x + 10
    });
    assert_eq!(menu(&state)["window"], "a");
    pila.settle();
}

/// From the keyboard, Enter with no row picked yet and a key the menu
/// doesn't use do nothing: the menu stays open, no row runs, and the app
/// sees none of those keys.
#[test]
fn enter_with_nothing_selected_and_other_keys_do_nothing() {
    let (mut pila, client, _a, _) = one_window();
    pila.combo("Alt+space");
    let state = pila.wait("the menu", |s| !menu(s).is_null());
    assert!(menu(&state)["hover"].is_null());
    // Alt+space's own keys reach the app before the menu opens: let them
    // arrive before clearing, or a slow run sees them after.
    pila.settle();
    client.roundtrip();
    client.clear_events();
    pila.key("Return");
    pila.key("a");
    pila.stays(
        "still open, nothing picked",
        std::time::Duration::from_millis(200),
        |s| !menu(s).is_null() && menu(s)["hover"].is_null(),
    );
    let a = window_in(&pila.state(), "a").unwrap().clone();
    assert_eq!(a["minimized"], false);
    assert_eq!(a["maximized"], false);
    assert_eq!(a["always_on_top"], false);
    client.roundtrip();
    assert!(
        !client.events().iter().any(|e| matches!(e, Ev::Key { .. })),
        "the app saw the menu's keys: {:?}",
        client.events()
    );
    pila.key("Escape");
    pila.wait("closed", |s| menu(s).is_null());
}

/// A right press outside the open menu, held, closes it and reaches the app
/// under it as a press alone: its release comes when the button is let go,
/// not with it (unlike a quick click).
#[test]
fn a_right_press_held_outside_the_menu_reaches_the_app_without_its_release() {
    let (mut pila, client, _a, geometry) = one_window();
    let (x, y, ..) = geometry;
    open_from_title_bar(&mut pila, geometry);
    client.clear_events();
    pila.move_to(x as f64 + 350.0, y as f64 + 250.0);
    pila.press("right");
    pila.wait("closed", |s| menu(s).is_null());
    let right_buttons = |s: &common::client::Shared| -> Vec<bool> {
        s.events
            .iter()
            .filter_map(|e| match e {
                Ev::Button {
                    button: 0x111,
                    pressed,
                    ..
                } => Some(*pressed),
                _ => None,
            })
            .collect()
    };
    client.wait("the app's right press", |s| right_buttons(s) == [true]);
    pila.settle();
    client.roundtrip();
    assert_eq!(right_buttons(&client.lock()), [true], "no release yet");
    pila.release("right");
    client.wait("then its release", |s| right_buttons(s) == [true, false]);
    pila.wait("no grab left", |s| s["pointer"]["grabbed"] == false);
}

/// An app can't open its window menu while the session is locked, even
/// with the serial of a press it got before.
#[test]
fn an_app_cant_open_its_window_menu_while_locked() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .decorations(common::client::Decorations::Client)
        .create();
    let state = pila.wait_focus("a");
    let (x, y, ..) = geometry_in(&state, "a");
    pila.move_to(x as f64 + 50.0, y as f64 + 10.0);
    pila.press("right");
    client.wait_pressed();
    let serial = client.last_serial();
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [0, 0, 0, 255]);
    locker.wait_logged("lock", "Locked");
    let seat = client.seat();
    client.request(a, |t| t.show_window_menu(&seat, serial, 50, 10));
    client.roundtrip();
    pila.stays("no menu", std::time::Duration::from_millis(200), |s| {
        menu(s).is_null()
    });
    pila.release("right");
}

/// Scrolling or a touchpad gesture while the window menu is open changes
/// nothing: the menu stays open on the same row, and the app under it gets
/// none of it.
#[test]
fn a_scroll_or_gesture_while_the_window_menu_is_open_changes_nothing() {
    use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;
    let (mut pila, client, _a, geometry) = one_window();
    let gestures: ZwpPointerGesturesV1 = client.bind("zwp_pointer_gestures_v1", 3);
    let pointer = client.pointer();
    gestures.get_swipe_gesture(&pointer, &client.qh, "swipe".into());
    gestures.get_pinch_gesture(&pointer, &client.qh, "pinch".into());
    gestures.get_hold_gesture(&pointer, &client.qh, "hold".into());
    client.flush();
    client.roundtrip();
    let state = open_from_title_bar(&mut pila, geometry);
    let (mx, my) = row(&state, 1);
    pila.move_to(mx, my);
    pila.wait("Maximize hovered", |s| menu(s)["hover"] == 1);
    client.clear_events();
    pila.scroll("wheel", 0.0, 15.0);
    for kind in ["swipe", "pinch", "hold"] {
        pila.gesture(json!({ "kind": kind, "phase": "begin", "fingers": 2 }));
        if kind == "swipe" {
            pila.gesture(json!({ "kind": kind, "phase": "update", "dx": 0.0, "dy": 10.0 }));
        } else if kind == "pinch" {
            pila.gesture(json!({ "kind": kind, "phase": "update", "scale": 1.5, "rotation": 0.0 }));
        }
        pila.gesture(json!({ "kind": kind, "phase": "end" }));
    }
    pila.stays(
        "still open on Maximize",
        std::time::Duration::from_millis(200),
        |s| menu(s)["hover"] == 1,
    );
    client.roundtrip();
    assert!(
        !client.events().iter().any(|e| matches!(e, Ev::Axis { .. })),
        "the app got the scroll"
    );
    for kind in ["swipe", "pinch", "hold"] {
        assert!(client.logged(kind).is_empty(), "the app got a {kind}");
    }
}

/// Removing an output while the window menu is open closes the menu and
/// releases its pointer grab so keys and clicks aren't swallowed off-screen.
#[test]
fn removing_an_output_closes_an_open_window_menu() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Options::default()
    });
    let client = pila.client();
    pila.move_to(1500.0, 300.0);
    let _a = client.window("a").size(400, 300).create();
    let state = pila.wait_focus("a");
    let geometry = geometry_in(&state, "a");
    assert_eq!(window_in(&state, "a").unwrap()["output"], "B");
    open_from_title_bar(&mut pila, geometry);

    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("menu closed and grab released", |s| {
        s["outputs"].as_array().unwrap().len() == 1
            && menu(s).is_null()
            && s["pointer"]["grabbed"] == false
    });
    client.clear_events();
    pila.key("a");
    client.wait("key reached a", |s| {
        s.events.iter().any(|e| matches!(e, Ev::Key { .. }))
    });
}
