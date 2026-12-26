//! Popups (menus): placement against the parent, keeping them on the
//! output, grabs and what dismisses them, nested popups, popups of layer
//! surfaces.

mod common;

use common::client::Ev;
use common::protocols::{LayerSpec, Placement, Surf};
use common::*;
use wayland_protocols::xdg::shell::client::xdg_popup::XdgPopup;
use wayland_protocols::xdg::shell::client::xdg_positioner::{
    Anchor, ConstraintAdjustment, Gravity,
};

const BLUE: [u8; 4] = [255, 0, 0, 255];

fn popup_of<'a>(state: &'a Value, owner: &str) -> Option<&'a Value> {
    state["popups"]
        .as_array()?
        .iter()
        .find(|p| p["owner"] == owner)
}

/// Whether `owner` has a popup with a buffer (a size).
fn mapped_popup(state: &Value, owner: &str) -> bool {
    popup_of(state, owner).is_some_and(|p| p["geometry"]["w"] != 0)
}

fn window_at_its_place() -> (
    TestPila,
    Client,
    common::client::Window,
    (i64, i64, i64, i64),
) {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let geometry = pila.geometry("a");
    (pila, client, window, geometry)
}

/// Press (and hold) the left button inside the window, for a grab serial.
fn press_in(pila: &mut TestPila, client: &Client, x: i64, y: i64) {
    pila.move_to(x as f64, y as f64);
    pila.press("left");
    client.wait_pressed();
}

/// The serial of the first press since `client`'s events were cleared.
fn press_serial(client: &Client) -> u32 {
    client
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
        .expect("a press")
}

#[test]
fn a_popup_over_the_title_bar_gets_the_pointer() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    let placement = Placement {
        anchor_rect: (10, -20, 1, 1),
        ..Placement::default()
    };
    let (menu, _) = client.popup("menu", Ok(window), &placement, false, BLUE);
    client.wait_surface_configured(menu);
    pila.wait("the popup", |s| mapped_popup(s, "a"));
    pila.settle();
    // Drawn over the title bar, so that's what the pointer is on.
    pila.move_to((x + 20) as f64, (y - 10) as f64);
    client.wait("the pointer on the menu", |s| {
        s.pointer_name.as_deref() == Some("menu")
    });
}

#[test]
fn a_popup_goes_where_its_positioner_says() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), false, BLUE);
    assert_eq!(client.wait_surface_configured(menu), (10, 10, 100, 80));
    let state = pila.wait("the popup", |s| mapped_popup(s, "a"));
    assert_eq!(
        rect(&popup_of(&state, "a").unwrap()["geometry"]),
        (x + 10, y + 10, 100, 80)
    );
    pila.settle();
    assert_eq!(
        pila.pixel((x + 50) as f64, (y + 50) as f64),
        [0, 0, 255, 255]
    );
}

/// `xdg_popup.reposition`, as GTK 4 moves a popover that stays open: the
/// popup is told it was repositioned (the client's token), configured at its
/// new place and shown there.
#[test]
fn a_popup_can_be_repositioned() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    let (menu, popup) = client.popup("menu", Ok(window), &Placement::default(), false, BLUE);
    assert_eq!(client.wait_surface_configured(menu), (10, 10, 100, 80));
    pila.wait("the popup", |s| mapped_popup(s, "a"));

    let moved = Placement {
        size: (120, 90),
        anchor_rect: (60, 40, 1, 1),
        ..Placement::default()
    };
    client.reposition_popup(&popup, &moved, 7);
    client.wait_logged("popup:menu", "Repositioned { token: 7 }");
    client.wait("configured at its new place", |s| {
        s.surfaces[menu.0].configures.last() == Some(&(60, 40, 120, 90))
    });
    let state = pila.wait("shown there", |s| {
        popup_of(s, "a").is_some_and(|p| rect(&p["geometry"]) == (x + 60, y + 40, 120, 90))
    });
    assert!(mapped_popup(&state, "a"));
    pila.settle();
    assert_eq!(
        pila.pixel((x + 170) as f64, (y + 120) as f64),
        [0, 0, 255, 255]
    );
}

#[test]
fn a_popup_slides_back_onto_the_output_when_allowed() {
    let (_pila, client, window, (x, ..)) = window_at_its_place();
    // Anchored near the window's right edge, 500 wide: past the output.
    let placement = Placement {
        size: (500, 80),
        anchor_rect: (380, 10, 1, 1),
        constraints: ConstraintAdjustment::SlideX,
        ..Placement::default()
    };
    let (menu, _) = client.popup("menu", Ok(window), &placement, false, BLUE);
    let (px, ..) = client.wait_surface_configured(menu);
    assert_eq!(
        x + px as i64 + 500,
        1280,
        "slid to end at the output's edge"
    );
}

/// A window of 400x300 on two outputs side by side (A and B, 1280x800
/// each), moved with Mod+drag: grabbed `grab` from its left edge and
/// dropped with the pointer at `to_x` (away from the edges, where it would
/// snap).
fn window_moved_on_two_outputs(
    grab: i64,
    to_x: i64,
) -> (TestPila, Client, common::client::Window, i64) {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + grab) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to(to_x as f64, (y + 100) as f64);
    pila.release("left");
    pila.key_release("Super");
    let state = pila.wait("moved", |s| s["pointer"]["grabbed"] == false);
    let x = geometry_in(&state, "a").0;
    (pila, client, window, x)
}

/// A popup of a window across two outputs is kept on the output it opens
/// on, not on the one the window's corner is on: a menu opened on the part
/// on B stays there.
#[test]
fn a_popup_stays_on_the_output_it_opens_on() {
    let (_pila, client, window, x) = window_moved_on_two_outputs(100, 1200);
    assert!(x < 1280 && x + 400 > 1280, "across both outputs: {x}");
    let anchor = 1280 - x as i32 + 50;
    let placement = Placement {
        size: (300, 80),
        anchor_rect: (anchor, 10, 1, 1),
        constraints: ConstraintAdjustment::SlideX,
        ..Placement::default()
    };
    let (menu, _) = client.popup("menu", Ok(window), &placement, false, BLUE);
    let (px, ..) = client.wait_surface_configured(menu);
    assert_eq!(px, anchor, "on B, where it fits, and not slid onto A");
}

/// So is one anchored at the edge the two outputs share (a maximized
/// window's menu button at its end): the anchor rectangle is on A, though
/// its right edge is where B starts.
#[test]
fn a_popup_anchored_at_the_outputs_edge_stays_on_it() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    let window = client.window("a").maximized().create();
    pila.wait_focus("a");
    let (x, _, w, _) = pila.geometry("a");
    assert_eq!((x, w), (0, 1280), "all of A's width");
    let placement = Placement {
        size: (300, 80),
        anchor_rect: (1240, 0, 40, 30),
        anchor: Anchor::BottomRight,
        gravity: Gravity::BottomRight,
        constraints: ConstraintAdjustment::SlideX,
    };
    let (menu, _) = client.popup("menu", Ok(window), &placement, false, BLUE);
    let (px, ..) = client.wait_surface_configured(menu);
    assert_eq!(px, 1280 - 300, "slid back onto A, not on B");
}

/// A popup of a window whose corner is off every output is still kept on
/// the output.
#[test]
fn a_popup_of_a_window_partly_off_the_outputs_is_kept_on_them() {
    let (_pila, client, window, x) = window_moved_on_two_outputs(380, 60);
    assert!(x < 0, "partly off the left edge: {x}");
    let placement = Placement {
        anchor_rect: (-(x as i32) - 50, 10, 1, 1),
        constraints: ConstraintAdjustment::SlideX,
        ..Placement::default()
    };
    let (menu, _) = client.popup("menu", Ok(window), &placement, false, BLUE);
    let (px, ..) = client.wait_surface_configured(menu);
    assert_eq!(x + px as i64, 0, "slid onto the output");
}

#[test]
fn a_popup_flips_when_allowed_and_that_fits() {
    let (_pila, client, window, (_, y, _, h)) = window_at_its_place();
    // From the window's bottom edge (y + h - 1 = 563) down, 300 tall: past
    // the output's bottom (800). Flipped up, it fits (263..563).
    let placement = Placement {
        size: (100, 300),
        anchor_rect: (10, h as i32 - 1, 1, 1),
        anchor: Anchor::BottomLeft,
        gravity: Gravity::BottomRight,
        constraints: ConstraintAdjustment::FlipY,
    };
    let (menu, _) = client.popup("menu", Ok(window), &placement, false, BLUE);
    assert_eq!(
        client.wait_surface_configured(menu),
        (10, h as i32 - 1 - 300, 100, 300)
    );
    assert!(y + h - 1 - 300 >= 0);
}

/// A window's menu flips away from a panel's exclusive zone (a bottom bar
/// on the Top layer would cover it) as from the output's edge.
#[test]
fn a_popup_flips_away_from_a_panel() {
    let (mut pila, client, window, (_, y, _, h)) = window_at_its_place();
    let panels = pila.client();
    let (bar, _) = panels.layer_surface(
        "panel",
        &LayerSpec {
            anchor: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Bottom
                | wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Left
                | wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Right,
            size: (0, 100),
            exclusive_zone: 100,
            ..LayerSpec::default()
        },
        BLUE,
    );
    panels.wait_surface_configured(bar);
    panels.roundtrip();
    pila.settle();
    // From the window's bottom edge down, 200 tall: on the output (800)
    // but into the panel (700..800). Flipped up, it's clear of it.
    assert!(y + h - 1 + 200 > 700 && y + h - 1 + 200 <= 800, "{y} {h}");
    let placement = Placement {
        size: (100, 200),
        anchor_rect: (10, h as i32 - 1, 1, 1),
        anchor: Anchor::BottomLeft,
        gravity: Gravity::BottomRight,
        constraints: ConstraintAdjustment::FlipY,
    };
    let (menu, _) = client.popup("menu", Ok(window), &placement, false, BLUE);
    assert_eq!(
        client.wait_surface_configured(menu),
        (10, h as i32 - 1 - 200, 100, 200)
    );
}

#[test]
fn a_popup_doesnt_flip_when_flipped_wouldnt_fit_either() {
    let (_pila, client, window, (_, _, _, h)) = window_at_its_place();
    // 600 tall: out of the output down (to 1163) and up (to -37).
    let placement = Placement {
        size: (100, 600),
        anchor_rect: (10, h as i32 - 1, 1, 1),
        anchor: Anchor::BottomLeft,
        gravity: Gravity::BottomRight,
        constraints: ConstraintAdjustment::FlipY,
    };
    let (menu, _) = client.popup("menu", Ok(window), &placement, false, BLUE);
    assert_eq!(
        client.wait_surface_configured(menu),
        (10, h as i32, 100, 600)
    );
}

#[test]
fn without_adjustments_a_popup_stays_where_asked() {
    let (_pila, client, window, _) = window_at_its_place();
    let placement = Placement {
        size: (500, 80),
        anchor_rect: (380, 10, 1, 1),
        ..Placement::default()
    };
    let (menu, _) = client.popup("menu", Ok(window), &placement, false, BLUE);
    assert_eq!(client.wait_surface_configured(menu), (380, 10, 500, 80));
}

/// An app closing its window with a menu open (the menu destroyed first,
/// in the same go) gives the focus to the window under it, as closing it
/// without one does.
#[test]
fn a_window_closed_with_its_menu_open_gives_the_focus_back() {
    let mut pila = TestPila::start();
    let other = pila.client();
    other.window("b").create();
    pila.wait_focus("b");
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, popup) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the grab", |s| s["keyboard_focus"] == "popup:a");
    popup.destroy();
    client.destroy(window);
    pila.wait_focus("b");
}

#[test]
fn a_grabbing_popup_takes_the_keyboard_and_a_click_outside_dismisses_it() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    let state = pila.wait("the grab", |s| s["keyboard_grabbed"] == true);
    assert_eq!(state["keyboard_focus"], "popup:a");
    client.wait("the popup has the keyboard", |s| {
        s.keyboard_name.as_deref() == Some("menu")
    });
    pila.click_at(5.0, 795.0);
    client.wait_surface_closed(menu);
    pila.wait("the grab is gone", |s| s["keyboard_grabbed"] == false);
}

/// A popover an item of a menu opens, asked for once the menu is gone and Pila
/// has given the keyboard back to the window: its serial is the click's on
/// the item, older than the keyboard's return, but of the user's in the same
/// app all along (Nautilus's Rename, issue 98).
#[test]
fn a_popover_opened_from_a_menus_item_after_the_menu_closed_takes_the_grab() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    let (from_x, from_y) = ((x + 200) as f64, (y + 200) as f64);
    pila.move_to(from_x, from_y);
    pila.click("right");
    client.wait_pressed();
    let (menu, popup) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    let state = pila.wait("the menu's grab", |s| {
        s["pointer"]["grab"] == "popup" && mapped_popup(s, "a")
    });
    let (mx, my, mw, mh) = rect(&popup_of(&state, "a").unwrap()["geometry"]);
    client.clear_events();
    pila.click_at((mx + mw / 2) as f64, (my + mh / 2) as f64);
    client.wait_pressed();
    let press = press_serial(&client);
    client.hide_popup_keeping_surface(menu, &popup);
    pila.wait("the menu's grab is gone", |s| {
        s["pointer"]["grab"] != "popup" && s["keyboard_focus"] == "a"
    });
    client.wait("the window has the keyboard again", |s| {
        s.keyboard_name.as_deref() == Some("a")
    });
    // GTK sends its last press's serial, not its last event's.
    client.lock().last_serial = press;
    let (popover, _) = client.popup("popover", Ok(window), &Placement::default(), true, BLUE);
    client.wait("the popover has the keyboard", |s| {
        s.keyboard_name.as_deref() == Some("popover")
    });
    let state = pila.wait("the popover's grab", |s| {
        s["pointer"]["grab"] == "popup" && mapped_popup(s, "a")
    });
    assert_eq!(state["keyboard_focus"], "popup:a");
    // It's a grab like any other's: a click outside dismisses it.
    pila.click_at(5.0, 795.0);
    client.wait_surface_closed(popover);
    pila.wait("the grab is gone", |s| s["keyboard_grabbed"] == false);
}

/// Another app asking for a menu grab while one app's menu holds it gets
/// its menu dismissed, and stays connected: the topmost-popup rule (a
/// protocol error) is about an app's own menus (found by
/// `random_sequences`).
#[test]
fn another_apps_menu_grab_while_a_menu_has_one_is_dismissed() {
    let mut pila = TestPila::start();
    let other = pila.client();
    let b = other.window("b").size(300, 200).create();
    pila.wait_focus("b");
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the grab", |s| s["keyboard_grabbed"] == true);
    let (b_menu, _) = other.popup("b-menu", Ok(b), &Placement::default(), true, BLUE);
    other.wait_surface_closed(b_menu);
    other.roundtrip();
    assert!(
        window_in(&pila.state(), "b").is_some(),
        "b's app disconnected"
    );
    let state = pila.state();
    assert_eq!(state["keyboard_focus"], "popup:a");
}

/// A window destroyed under its grabbing popup (the popup left) ends the
/// grab: Smithay ends a popup grab whose root isn't alive
/// (`KeyboardFocus`'s `IsAlive`), and the keyboard is free again.
#[test]
fn a_window_destroyed_under_its_grabbing_popup_ends_the_grab() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the grab", |s| s["keyboard_grabbed"] == true);
    client.destroy(window);
    pila.wait("closed", |s| window_in(s, "a").is_none());
    pila.key("a");
    pila.wait("the grab is gone", |s| s["keyboard_grabbed"] == false);
}

/// A menu asking for a grab with no press behind it (the app's last
/// serial is its keyboard focus's), then a new window: no grab is left
/// without its menu (found by `random_sequences`).
#[test]
fn a_new_window_dismisses_a_menu_grabbing_without_a_press_and_its_grab() {
    let (mut pila, client, window, _) = window_at_its_place();
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.roundtrip();
    pila.settle();
    client.window("b").create();
    pila.wait_focus("b");
    client.wait_surface_closed(menu);
    pila.stays(
        "no grab without a menu",
        std::time::Duration::from_millis(700),
        |s| s["pointer"]["grab"] != "popup" && s["keyboard_grabbed"] == false,
    );
}

/// A window destroyed under its grabbing menu, the menu left alive: the
/// pointer's grab ends too, with no input after (found by
/// `random_sequences`).
#[test]
fn a_window_destroyed_under_its_grabbing_menu_frees_the_pointer() {
    let (mut pila, client, window, _) = window_at_its_place();
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.wait("the menu's grab", |s| s["pointer"]["grab"] == "popup");
    client.destroy(window);
    pila.wait("closed", |s| window_in(s, "a").is_none());
    pila.stays(
        "no grab without a window",
        std::time::Duration::from_millis(700),
        |s| s["pointer"]["grab"] != "popup" && s["keyboard_grabbed"] == false,
    );
}

/// A window its app unmaps (a null buffer) under its grabbing menu: the
/// menu is dismissed and the grab ends with no input after (found by
/// `random_sequences`).
#[test]
fn a_window_unmapped_under_its_grabbing_menu_frees_the_pointer() {
    let (mut pila, client, window, _) = window_at_its_place();
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.wait("the menu's grab", |s| s["pointer"]["grab"] == "popup");
    client.unmap(window);
    pila.wait("unmapped", |s| window_in(s, "a").is_none());
    client.wait_surface_closed(menu);
    pila.stays(
        "no grab without a window",
        std::time::Duration::from_millis(700),
        |s| s["pointer"]["grab"] != "popup" && s["keyboard_grabbed"] == false,
    );
}

/// A menu asking for a grab on a minimized window, which shows nowhere:
/// refused (dismissed), nothing grabbed.
#[test]
fn a_menu_of_a_minimized_window_takes_no_grab() {
    let (mut pila, client, window, _) = window_at_its_place();
    client.request(window, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_closed(menu);
    pila.stays(
        "nothing grabbed",
        std::time::Duration::from_millis(300),
        |s| s["pointer"]["grabbed"] == false && s["keyboard_grabbed"] == false,
    );
}

#[test]
fn a_new_window_dismisses_a_grabbing_popup() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the grab", |s| s["keyboard_grabbed"] == true);
    let other = pila.client();
    other.window("b").create();
    pila.wait_focus("b");
    client.wait_surface_closed(menu);
}

#[test]
fn mod_tab_dismisses_a_grabbing_popup() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("b").create();
    pila.wait_focus("b");
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the grab", |s| s["keyboard_grabbed"] == true);
    pila.combo("Super+Tab");
    // Bindings still run during a menu grab: Mod+Tab switches and closes it.
    pila.wait_focus("b");
    client.wait_surface_closed(menu);
}

#[test]
fn a_popup_of_a_popup_is_placed_against_its_parent() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), false, BLUE);
    client.wait_surface_configured(menu);
    let placement = Placement {
        size: (60, 40),
        anchor_rect: (100, 0, 1, 1),
        ..Placement::default()
    };
    let (submenu, _) = client.popup("submenu", Err(menu), &placement, false, BLUE);
    assert_eq!(client.wait_surface_configured(submenu), (100, 0, 60, 40));
    let state = pila.wait("both popups", |s| {
        s["popups"]
            .as_array()
            .is_some_and(|p| p.len() == 2 && p.iter().all(|p| p["geometry"]["w"] != 0))
    });
    let rects: Vec<_> = state["popups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| rect(&p["geometry"]))
        .collect();
    assert!(rects.contains(&(x + 10, y + 10, 100, 80)), "{rects:?}");
    assert!(rects.contains(&(x + 110, y + 10, 60, 40)), "{rects:?}");
}

#[test]
fn a_layer_surface_can_have_popups() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (panel, _) = client.layer_surface(
        "panel",
        &LayerSpec {
            anchor:
                wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Top,
            size: (300, 40),
            ..LayerSpec::default()
        },
        BLUE,
    );
    client.wait_surface_configured(panel);
    let placement = Placement {
        size: (100, 200),
        anchor_rect: (0, 40, 1, 1),
        ..Placement::default()
    };
    let (menu, _) = client.popup("menu", Err(panel), &placement, false, BLUE);
    client.wait_surface_configured(menu);
    let state = pila.wait("the popup", |s| mapped_popup(s, "panel"));
    // The panel is centered at the top: x = (1280 - 300) / 2.
    assert_eq!(
        rect(&popup_of(&state, "panel").unwrap()["geometry"]),
        (490, 40, 100, 200)
    );
}

/// A panel on the Bottom layer (waybar's own default) opens its menus above
/// the windows: drawn on top of a window that covers the panel, and the
/// click on them reaches the panel's client, not the window's.
#[test]
fn a_bottom_layer_popup_is_above_the_windows() {
    let mut pila = TestPila::start();
    let apps = pila.client();
    apps.window("a").size(1200, 780).create();
    pila.wait_focus("a");
    let geometry = pila.geometry("a");
    let panels = pila.client();
    let (panel, _) = panels.layer_surface(
        "panel",
        &LayerSpec {
            layer: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer::Bottom,
            anchor:
                wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Bottom,
            size: (300, 40),
            ..LayerSpec::default()
        },
        BLUE,
    );
    panels.wait_surface_configured(panel);
    // Up from the panel's top-left corner: (490, 560) to (590, 760).
    let placement = Placement {
        size: (100, 200),
        anchor_rect: (0, 0, 1, 1),
        gravity: Gravity::TopRight,
        ..Placement::default()
    };
    let (menu, _) = panels.popup("menu", Err(panel), &placement, false, BLUE);
    panels.wait_surface_configured(menu);
    pila.wait("the popup", |s| mapped_popup(s, "panel"));
    let (x, y, w, h) = geometry;
    assert!(
        x < 490 && y < 560 && x + w > 590 && y + h > 760,
        "{geometry:?}"
    );
    pila.settle();
    assert_eq!(pila.pixel(540.0, 650.0), [0, 0, 255, 255]);
    pila.move_to(540.0, 650.0);
    pila.click("left");
    panels.wait("the click on the menu", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: true, .. }))
    });
    assert!(
        !apps
            .lock()
            .events
            .iter()
            .any(|e| matches!(e, Ev::Button { .. })),
        "the window got the click"
    );
}

#[test]
fn a_popup_closes_with_its_window() {
    let (mut pila, client, window, _) = window_at_its_place();
    let (menu, popup) = client.popup("menu", Ok(window), &Placement::default(), false, BLUE);
    client.wait_surface_configured(menu);
    pila.wait("the popup", |s| mapped_popup(s, "a"));
    popup.destroy();
    client.destroy(window);
    pila.wait("nothing left", |s| {
        s["popups"].as_array().unwrap().is_empty() && window_in(s, "a").is_none()
    });
}

/// A popup hidden with a null commit is gone (Smithay drops its parent, so
/// it can't map again): its hiding commit isn't answered with a configure.
#[test]
fn a_popup_hidden_with_a_null_commit_isnt_configured_again() {
    let (mut pila, client, window, _) = window_at_its_place();
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), false, BLUE);
    client.wait_surface_configured(menu);
    pila.wait("the popup", |s| mapped_popup(s, "a"));
    let surface = client.wl_surface_of(menu);
    client.surface_data(menu, |s| s.auto_draw = false);
    surface.attach(None, 0, 0);
    surface.commit();
    client.roundtrip();
    client.roundtrip();
    pila.wait("no popup shown", |s| !mapped_popup(s, "a"));
    let configures = client.surface_data(menu, |s| s.configures.len());
    assert_eq!(configures, 1, "a configure answered the hiding commit");
    assert_eq!(client.error(), None);
}

/// GTK 4 keeps a popover's surface when it hides it (role objects
/// destroyed, a null commit) and opens the next popover on it: that popup
/// is new, gets its initial configure and shows, and a click outside ends
/// its grab. It once got no configure and never showed, and its grab kept
/// every click from the app until a key was pressed.
#[test]
fn a_popup_on_the_surface_of_a_hidden_one_is_configured_and_shows() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, popup) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the first popup, with its grab", |s| {
        mapped_popup(s, "a") && s["pointer"]["grab"] == "popup"
    });
    client.hide_popup_keeping_surface(menu, &popup);
    pila.wait("the first popup hidden, no grab", |s| {
        popup_of(s, "a").is_none()
            && s["pointer"]["grabbed"] == false
            && s["keyboard_grabbed"] == false
    });

    client.clear_events();
    press_in(&mut pila, &client, x + 20, y + 20);
    client.popup_on(menu, Ok(window), &Placement::default(), true);
    client.wait("the second popup's configure", |s| {
        s.surfaces[menu.0].configures.len() == 2
    });
    pila.release("left");
    pila.wait("the second popup, with its grab", |s| {
        mapped_popup(s, "a") && s["pointer"]["grab"] == "popup"
    });
    pila.click_at(5.0, 795.0);
    client.wait_surface_closed(menu);
    pila.wait("the grab is gone", |s| {
        s["pointer"]["grabbed"] == false && s["keyboard_grabbed"] == false
    });
    assert_eq!(client.error(), None);
}

/// While a menu is open (its grab holds the pointer), a scroll over it and
/// touchpad gestures (pinch, and swipes and holds no binding takes) reach
/// it: a long menu scrolls, and the grab passes them on.
#[test]
fn a_menu_open_gets_the_scroll_and_gestures_over_it() {
    use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    let gestures: ZwpPointerGesturesV1 = client.bind("zwp_pointer_gestures_v1", 3);
    let pointer = client.lock().pointer.clone().expect("a pointer");
    gestures.get_swipe_gesture(&pointer, &client.qh, "swipe".into());
    gestures.get_pinch_gesture(&pointer, &client.qh, "pinch".into());
    gestures.get_hold_gesture(&pointer, &client.qh, "hold".into());
    client.flush();
    client.roundtrip();

    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    let state = pila.wait("the menu's grab", |s| {
        s["pointer"]["grab"] == "popup" && mapped_popup(s, "a")
    });
    let (mx, my, mw, mh) = rect(&popup_of(&state, "a").unwrap()["geometry"]);
    pila.move_to((mx + mw / 2) as f64, (my + mh / 2) as f64);
    client.wait("the pointer on the menu", |s| {
        s.pointer_name.as_deref() == Some("menu")
    });

    client.clear_events();
    pila.scroll("wheel", 0.0, 15.0);
    client.wait("the menu's scroll", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Axis { horizontal: false, value } if *value > 0.0))
    });
    pila.gesture(json!({ "kind": "pinch", "phase": "begin", "fingers": 2 }));
    pila.gesture(json!({ "kind": "pinch", "phase": "update", "scale": 1.5, "rotation": 0.0 }));
    pila.gesture(json!({ "kind": "pinch", "phase": "end" }));
    client.wait_logged("pinch", "End");
    assert!(client.has_logged("pinch", "scale: 1.5"));
    // Two fingers: `[gestures]` binds swipes of three and four alone.
    pila.gesture(json!({ "kind": "swipe", "phase": "begin", "fingers": 2 }));
    pila.gesture(json!({ "kind": "swipe", "phase": "update", "dx": 0.0, "dy": 12.0 }));
    pila.gesture(json!({ "kind": "swipe", "phase": "end" }));
    client.wait_logged("swipe", "End");
    assert!(client.has_logged("swipe", "dy: 12.0"));
    pila.gesture(json!({ "kind": "hold", "phase": "begin", "fingers": 2 }));
    pila.gesture(json!({ "kind": "hold", "phase": "end", "cancelled": true }));
    client.wait_logged("hold", "End");
    assert_eq!(
        pila.state()["pointer"]["grab"],
        "popup",
        "the menu is still open"
    );
}

/// A context menu used in one gesture: the right button pressed in the
/// window opens a menu grabbing on that press, the pointer goes to an item
/// with the button held, and the release there picks it. The menu gets the
/// motion and the release, the window none of them, and closing the menu
/// leaves no grab.
#[test]
fn a_context_menu_opened_by_a_press_takes_the_drag_and_the_release() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    let (from_x, from_y) = ((x + 200) as f64, (y + 200) as f64);
    pila.move_to(from_x, from_y);
    pila.press("right");
    client.wait_pressed();
    let (menu, popup) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    let state = pila.wait("the menu's grab", |s| {
        s["pointer"]["grab"] == "popup" && mapped_popup(s, "a")
    });
    let (mx, my, mw, mh) = rect(&popup_of(&state, "a").unwrap()["geometry"]);
    client.clear_events();
    // Up and left to the menu's middle, in steps, the button held.
    let (to_x, to_y) = ((mx + mw / 2) as f64, (my + mh / 2) as f64);
    for step in 1..=5 {
        let t = f64::from(step) / 5.0;
        pila.move_to(from_x + (to_x - from_x) * t, from_y + (to_y - from_y) * t);
    }
    client.wait("the pointer on the menu", |s| {
        s.pointer_name.as_deref() == Some("menu")
    });
    pila.release("right");
    client.wait("the release", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
    assert_eq!(client.lock().pointer_name.as_deref(), Some("menu"));
    let events = client.events();
    let on_menu = events
        .iter()
        .position(|e| matches!(e, Ev::PointerEnter { window: None, .. }))
        .expect("the menu entered");
    // Over the window on the way (its own app's surface, as a menu grab
    // allows), then the menu's from the enter on: motion and release, and
    // the window entered no more.
    let on_menu = &events[on_menu..];
    assert!(
        on_menu.iter().any(|e| matches!(e, Ev::Motion { .. }))
            && on_menu
                .iter()
                .any(|e| matches!(e, Ev::Button { pressed: false, .. })),
        "{events:?}"
    );
    assert!(
        !on_menu.iter().any(|e| matches!(
            e,
            Ev::PointerEnter {
                window: Some(_),
                ..
            } | Ev::PointerLeave(None)
        )),
        "{events:?}"
    );
    // The item picked, the app closes its menu.
    client.hide_popup_keeping_surface(menu, &popup);
    pila.wait("no grab left", |s| {
        s["pointer"]["grab"] != "popup" && s["keyboard_grabbed"] == false && !mapped_popup(s, "a")
    });
}

/// Windows `b` (left half, its own app: the second client) and `a` (right
/// half, focused).
fn two_windows_side_by_side() -> (TestPila, Client, Client, common::client::Window) {
    let mut pila = TestPila::start();
    let other = pila.client();
    other.window("b").size(400, 300).create();
    pila.wait_focus("b");
    pila.combo("Super+Left");
    pila.wait("b snapped", |s| {
        window_in(s, "b").unwrap()["snapped"] == "left"
    });
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.combo("Super+Right");
    pila.wait("a snapped", |s| {
        window_in(s, "a").unwrap()["snapped"] == "right"
    });
    pila.settle();
    client.roundtrip();
    other.roundtrip();
    (pila, client, other, window)
}

/// A click in `b`'s middle, outside an open menu: it closes the menu, and `b`
/// gets the click, the keyboard and the top of the stack.
fn click_in_b_takes_the_focus(pila: &mut TestPila, other: &Client) {
    let (x, y, w, h) = pila.geometry("b");
    pila.click_at((x + w / 2) as f64, (y + h / 2) as f64);
    other.wait("b gets the click", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: true, .. }))
    });
    pila.wait("the grab is gone", |s| s["keyboard_grabbed"] == false);
    let state = pila.wait("b has the keyboard", |s| s["keyboard_focus"] == "b");
    assert_eq!(stacking(&state).last().map(String::as_str), Some("b"));
    other.wait("b's app has the keyboard", |s| {
        s.keyboard_name.as_deref() == Some("b")
    });
}

/// A click outside a window's menu, on another window, focuses and raises
/// that window as any click on it does: what's typed next goes to it.
#[test]
fn a_click_outside_a_menu_on_another_window_focuses_it() {
    let (mut pila, client, other, window) = two_windows_side_by_side();
    let (x, y, ..) = pila.geometry("a");
    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the grab", |s| s["keyboard_grabbed"] == true);
    click_in_b_takes_the_focus(&mut pila, &other);
    client.wait_surface_closed(menu);
}

/// A panel that takes no keyboard, its app and its menu open by a press on it
/// (its grab taken).
fn panel_with_its_menu_open(pila: &mut TestPila) -> (Client, Surf, Surf, XdgPopup) {
    let panels = pila.client();
    let (bar, _) = panels.layer_surface(
        "bar",
        &LayerSpec {
            anchor:
                wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Top,
            size: (300, 30),
            ..LayerSpec::default()
        },
        BLUE,
    );
    panels.wait_surface_configured(bar);
    pila.wait("the bar", |s| {
        s["layers"]
            .as_array()
            .is_some_and(|l| l.iter().any(|l| l["namespace"] == "bar"))
    });
    pila.settle();
    panels.roundtrip();
    pila.move_to(640.0, 15.0);
    pila.press("left");
    panels.wait_pressed();
    let (menu, popup) = panels.popup("menu", Err(bar), &panel_menu_placement(), true, BLUE);
    panels.wait_surface_configured(menu);
    pila.release("left");
    pila.wait("the grab", |s| s["keyboard_grabbed"] == true);
    (panels, bar, menu, popup)
}

/// Below the panel, at its left.
fn panel_menu_placement() -> Placement {
    Placement {
        size: (100, 200),
        anchor_rect: (0, 30, 1, 1),
        ..Placement::default()
    }
}

/// The same with a panel's menu (a bar that takes no keyboard): the window
/// clicked outside it gets the keyboard, not the one focused before.
#[test]
fn a_click_outside_a_panel_menu_on_a_window_focuses_it() {
    let (mut pila, _client, other, _) = two_windows_side_by_side();
    let (panels, _, menu, _) = panel_with_its_menu_open(&mut pila);
    click_in_b_takes_the_focus(&mut pila, &other);
    panels.wait_surface_closed(menu);
}

/// An item of a panel's menu clicked, the menu closed by its app and the
/// keyboard back on the window `a`: the panel's app, whose next grab is with
/// that click's serial, and the panel.
fn panel_menu_item_clicked(pila: &mut TestPila) -> (Client, Surf) {
    let (panels, bar, menu, popup) = panel_with_its_menu_open(pila);
    let state = pila.wait("the menu", |s| mapped_popup(s, "bar"));
    let (mx, my, mw, mh) = rect(&popup_of(&state, "bar").unwrap()["geometry"]);
    panels.clear_events();
    pila.click_at((mx + mw / 2) as f64, (my + mh / 2) as f64);
    panels.wait_pressed();
    let press = press_serial(&panels);
    panels.hide_popup_keeping_surface(menu, &popup);
    pila.wait("the window has the keyboard again", |s| {
        s["pointer"]["grab"] != "popup" && s["keyboard_focus"] == "a"
    });
    panels.roundtrip();
    panels.lock().last_serial = press;
    (panels, bar)
}

/// The user gone elsewhere since that click, to another window or with a
/// click outside the panel, it opens no popover any more.
#[test]
fn a_panel_menus_click_grabs_nothing_once_the_user_went_elsewhere() {
    for click in [false, true] {
        let (mut pila, _client, _other, _) = two_windows_side_by_side();
        let (panels, bar) = panel_menu_item_clicked(&mut pila);
        let focused = if click {
            let (x, y, w, h) = pila.geometry("a");
            pila.click_at((x + w / 2) as f64, (y + h / 2) as f64);
            "a"
        } else {
            pila.combo("Alt+Tab");
            "b"
        };
        pila.wait_focus(focused);
        let (popover, _) = panels.popup("popover", Err(bar), &panel_menu_placement(), true, BLUE);
        panels.wait_surface_closed(popover);
        pila.settle();
        let state = pila.state();
        assert_eq!(state["keyboard_focus"], focused);
        assert_eq!(state["keyboard_grabbed"], false);
    }
}

/// Another app the pointer only passes over after a click on the panel: its
/// serial (the pointer's enter) is newer than the click, which wasn't its own.
#[test]
fn a_click_on_a_panel_lets_no_other_app_grab() {
    let (mut pila, _client, other, _) = two_windows_side_by_side();
    let _panel = panel_menu_item_clicked(&mut pila);
    let (x, y, w, h) = pila.geometry("b");
    pila.move_to((x + w / 2) as f64, (y + h / 2) as f64);
    other.wait("the pointer on b", |s| {
        s.pointer_name.as_deref() == Some("b")
    });
    let window = Ok(common::client::Window(0));
    let (menu, _) = other.popup("b-menu", window, &Placement::default(), true, BLUE);
    other.wait_surface_closed(menu);
    pila.settle();
    assert_eq!(pila.state()["keyboard_focus"], "a");
}

/// A panel's menu dismissed by a click outside it: its press grabs nothing
/// more.
#[test]
fn a_panel_menu_dismissed_by_a_click_outside_cant_grab_again() {
    let (mut pila, _client, other, _) = two_windows_side_by_side();
    let (panels, bar, menu, _) = panel_with_its_menu_open(&mut pila);
    let press = press_serial(&panels);
    click_in_b_takes_the_focus(&mut pila, &other);
    panels.wait_surface_closed(menu);
    panels.lock().last_serial = press;
    let (again, _) = panels.popup("again", Err(bar), &panel_menu_placement(), true, BLUE);
    panels.wait_surface_closed(again);
    pila.settle();
    assert_eq!(pila.state()["keyboard_focus"], "b");
}

/// A popover a panel's menu item opens, asked for once the menu is gone and
/// the keyboard back on the window: the click on the item is the user's last
/// say, though the keyboard moved since (Pila's doing, not the user's).
#[test]
fn a_popover_opened_from_a_panel_menus_item_after_the_menu_closed_takes_the_grab() {
    let (mut pila, _client, _other, _) = two_windows_side_by_side();
    let (panels, bar) = panel_menu_item_clicked(&mut pila);
    let (popover, _) = panels.popup("popover", Err(bar), &panel_menu_placement(), true, BLUE);
    panels.wait("the popover has the keyboard", |s| {
        s.keyboard_name.as_deref() == Some("popover")
    });
    pila.click_at(5.0, 795.0);
    panels.wait_surface_closed(popover);
    pila.wait("the grab is gone", |s| s["keyboard_grabbed"] == false);
}

/// An app whose window isn't focused asks for a menu grab with the last
/// serial it got (its old keyboard focus's), with no input behind it: the
/// menu is dismissed, and the keyboard (and with it the clipboard) stays on
/// the focused window.
#[test]
fn an_unfocused_apps_menu_grab_with_no_input_is_dismissed() {
    let (mut pila, client, other, _) = two_windows_side_by_side();
    let (b_menu, _) = other.popup(
        "b-menu",
        Ok(common::client::Window(0)),
        &Placement::default(),
        true,
        BLUE,
    );
    other.wait_surface_closed(b_menu);
    pila.settle();
    let state = pila.state();
    assert_eq!(state["keyboard_focus"], "a");
    assert_eq!(state["keyboard_grabbed"], false);
    client.roundtrip();
    assert_eq!(client.lock().keyboard_name.as_deref(), Some("a"));
}

/// The same app, clicked and then left with Mod+Tab: the press is older
/// than the keyboard's move away, so its serial grabs nothing either.
#[test]
fn a_menu_grab_with_a_press_older_than_the_focus_is_dismissed() {
    let (mut pila, client, other, _) = two_windows_side_by_side();
    let (x, y, w, h) = pila.geometry("b");
    pila.click_at((x + w / 2) as f64, (y + h / 2) as f64);
    pila.wait_focus("b");
    pila.combo("Alt+Tab");
    pila.wait_focus("a");
    other.roundtrip();
    let (b_menu, _) = other.popup(
        "b-menu",
        Ok(common::client::Window(0)),
        &Placement::default(),
        true,
        BLUE,
    );
    other.wait_surface_closed(b_menu);
    pila.settle();
    assert_eq!(pila.state()["keyboard_focus"], "a");
    client.roundtrip();
    assert_eq!(client.lock().keyboard_name.as_deref(), Some("a"));
}

/// A launcher's layer surface holding the keyboard: a press on a window
/// behind it (which doesn't take the keyboard from the launcher) can't open a
/// grabbing menu that would.
#[test]
fn a_menu_grab_doesnt_take_the_keyboard_from_an_exclusive_layer() {
    let (mut pila, client, window, (x, y, ..)) = window_at_its_place();
    let launcher = pila.client();
    let (layer, _) = launcher.layer_surface(
        "launcher",
        &LayerSpec {
            layer: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer::Overlay,
            keyboard: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
            size: (100, 50),
            anchor: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor::Bottom,
            ..LayerSpec::default()
        },
        BLUE,
    );
    launcher.wait_surface_configured(layer);
    pila.wait("the launcher has the keyboard", |s| {
        s["keyboard_focus"] == "layer:launcher"
    });
    press_in(&mut pila, &client, x + 20, y + 20);
    let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
    client.wait_surface_closed(menu);
    pila.release("left");
    pila.settle();
    let state = pila.state();
    assert_eq!(state["keyboard_focus"], "layer:launcher");
    assert_eq!(state["keyboard_grabbed"], false);
}

/// Behind Pila's quit dialog or the overview, which take the input, the
/// focused app's menu takes no grab.
#[test]
fn no_menu_grab_behind_a_modal_panel_or_the_overview() {
    for action in [&["confirm-quit"][..], &["overview", "open"][..]] {
        let (mut pila, client, window, _) = window_at_its_place();
        let mut args = vec!["action"];
        args.extend_from_slice(action);
        assert!(pila.msg(&args).status.success());
        pila.wait("the panel", |s| {
            !s["quit_dialog"]["shown"].is_null() || s["overview"]["open"] == true
        });
        client.roundtrip();
        let (menu, _) = client.popup("menu", Ok(window), &Placement::default(), true, BLUE);
        client.wait_surface_closed(menu);
        pila.settle();
        let state = pila.state();
        assert_eq!(state["keyboard_grabbed"], false, "{action:?}");
        assert_ne!(state["pointer"]["grab"], "popup", "{action:?}");
    }
}
