//! Limits on the sizes and places a client gives its surfaces: past
//! `surface_limits::MAX_EXTENT` (32768 logical px) the client gets a protocol
//! error, and Pila never works with the numbers (adding a position to a size
//! near `i32::MAX` overflows all over the layout and drawing code).

mod common;

use common::protocols::{LayerSpec, Placement};
use common::*;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor;

const RED: [u8; 4] = [255, 255, 0, 0];

/// The client got a protocol error for `what` past the limit, and Pila goes
/// on.
#[track_caller]
fn refused(pila: &mut TestPila, client: &Client, what: &str) {
    let err = client.wait_error();
    assert!(
        err.contains("Protocol error 2 on object wl_surface"),
        "{err}"
    );
    pila.wait_log(&format!("{what} "));
    pila.wait_log("is past the limit of 32768 px");
    assert!(pila.alive());
    let other = pila.client();
    other.window("b").create();
    pila.wait_window("b");
}

#[test]
fn a_window_geometry_past_the_limit_is_an_error() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    client.expect_error();
    client.with_window(window, |w| {
        w.xdg_surface.set_window_geometry(0, 0, 40_000, 100)
    });
    client.surface(window).commit();
    client.flush();
    refused(&mut pila, &client, "a window geometry of");
}

#[test]
fn a_subsurface_placed_past_the_limit_is_an_error() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    client.expect_error();
    // Its own commit (a desynchronized subsurface) applies the position.
    client.subsurface(
        &client.surface(window),
        "sub",
        (i32::MAX - 10, 10),
        (1, 1),
        RED,
    );
    refused(&mut pila, &client, "a subsurface at");
}

/// Each subsurface is within the limit of its parent, but together they
/// place the third one past it.
#[test]
fn nested_subsurfaces_cant_add_up_past_the_limit() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    let mut parent = client.surface(window);
    for i in 0..3 {
        if i == 2 {
            client.expect_error();
        }
        let (surf, _) = client.subsurface(&parent, &format!("sub{i}"), (16_000, 0), (1, 1), RED);
        parent = client.surface_data(surf, |s| s.surface.clone());
        if i < 2 {
            client.roundtrip();
        }
    }
    refused(&mut pila, &client, "a subsurface at");
}

/// A subsurface's position applies on its parent's commit: one moved back
/// near its parent but not yet applied doesn't make room for a child placed
/// far from where it still is.
#[test]
fn a_subsurface_moved_back_but_not_applied_makes_no_room_for_its_child() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    // The window commits when the test says, never on a frame callback:
    // that commit would apply sub1's move back.
    client.set_auto_draw(window, false);
    let root = client.surface(window);
    let (sub1, sub1_object) = client.subsurface(&root, "sub1", (30_000, 0), (1, 1), RED);
    // The window's commit applies sub1's place.
    root.commit();
    client.roundtrip();
    pila.settle();
    let sub1 = client.surface_data(sub1, |s| s.surface.clone());
    // Moved back, applied only on the window's next commit, which never
    // comes.
    sub1_object.set_position(0, 0);
    client.expect_error();
    // sub2's own commit is refused: once sub1's commit applies its place,
    // it would be 60000 from the window. Nothing written after it (a write
    // to the closed connection would lose the error, tests/CLAUDE.md).
    client.subsurface(&sub1, "sub2", (30_000, 0), (1, 1), RED);
    refused(&mut pila, &client, "a subsurface as far as");
}

#[test]
fn a_buffer_past_the_limit_is_an_error() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    client.expect_error();
    client.draw(window, Some((40_000, 1)));
    refused(&mut pila, &client, "a buffer of");
}

#[test]
fn a_viewport_past_the_limit_is_an_error() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    let viewporter: WpViewporter = client.bind("wp_viewporter", 1);
    let surface = client.surface(window);
    client.expect_error();
    let viewport = viewporter.get_viewport(&surface, &client.qh, "viewport".into());
    viewport.set_destination(i32::MAX, 100);
    surface.commit();
    client.flush();
    refused(&mut pila, &client, "a viewport of");
}

#[test]
fn a_layer_surface_past_the_limit_is_an_error() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.expect_error();
    client.layer_surface(
        "huge",
        &LayerSpec {
            // Past i32::MAX, Smithay's own debug assertion would stop it
            // first (a negative `Size`), in debug builds only.
            size: (40_000, 30),
            margin: (i32::MAX, 0, 0, 0),
            exclusive_zone: i32::MAX,
            anchor: Anchor::Top,
            ..Default::default()
        },
        RED,
    );
    refused(&mut pila, &client, "a layer surface of");
}

#[test]
fn a_popup_placed_past_the_limit_is_an_error() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    client.expect_error();
    client.popup(
        "menu",
        Ok(window),
        &Placement {
            anchor_rect: (i32::MAX - 10, i32::MAX - 10, 1, 1),
            ..Default::default()
        },
        false,
        RED,
    );
    refused(&mut pila, &client, "an anchor rectangle of");
}

/// Input regions are often "everything" (`INT32_MAX` wide): not an error.
#[test]
fn an_input_region_past_the_limit_is_fine() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    let compositor = client.lock().compositor.clone().unwrap();
    let region = compositor.create_region(&client.qh, "wl_region".into());
    region.add(1, 1, i32::MAX, i32::MAX);
    let surface = client.surface(window);
    surface.set_input_region(Some(&region));
    surface.set_opaque_region(Some(&region));
    surface.commit();
    client.flush();
    client.roundtrip();
    let (x, y, ..) = rect(&pila.window("a")["geometry"]);
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    client.wait("the pointer on the window", |s| s.pointer_name.is_some());
    pila.settle();
    assert!(pila.alive());
}

// --- Other requests carrying a client's numbers -------------------------------

/// The region of a screencopy is a client's rectangle: a negative size or a
/// place past the limit fails the frame (wlr-screencopy has no error for it).
#[test]
fn a_screencopy_region_past_the_limit_fails_the_frame() {
    use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;
    let mut pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    for (i, (x, y, w, h)) in [
        (10, 10, -5, 100),
        (i32::MAX, 0, 100, 100),
        (0, 0, i32::MAX, i32::MAX),
    ]
    .into_iter()
    .enumerate()
    {
        let tag = format!("copy{i}");
        manager.capture_output_region(0, &output, x, y, w, h, &client.qh, tag.clone());
        client.flush();
        client.wait_logged(&tag, "Failed");
    }
    pila.settle();
    assert!(pila.alive());
}

/// A cursor's hotspot, set with the cursor or moved by its buffer's
/// offsets (which add up over commits), is a client's point: far off, Pila
/// goes on drawing (Smithay's point arithmetic saturates).
#[test]
fn a_cursor_hotspot_far_off_is_drawn_without_overflow() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = rect(&pila.window("a")["geometry"]);
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));
    let serial = client.lock().pointer_enter_serial;
    let cursor = client.painted_surface([255, 255, 255, 255], (16, 16));
    let pointer = client.lock().pointer.clone().expect("a pointer");
    pointer.set_cursor(serial, Some(&cursor), i32::MAX, i32::MIN);
    client.flush();
    pila.wait("a surface cursor", |s| s["pointer"]["cursor"] == "surface");
    pila.move_by(5.0, 5.0);
    pila.settle();
    // Offsets add up over commits.
    pointer.set_cursor(serial, Some(&cursor), 0, 0);
    for i in 0..70_000 {
        cursor.offset(-32768, 32768);
        cursor.commit();
        if i % 1000 == 0 {
            client.roundtrip();
        }
    }
    client.roundtrip();
    pila.move_by(5.0, 5.0);
    pila.settle();
    assert!(pila.alive());
}

/// Where an app asks for its window menu is its point: far off, the menu
/// stays on the output.
#[test]
fn a_window_menu_asked_for_far_off_stays_on_the_output() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .decorations(common::client::Decorations::Client)
        .create();
    let state = pila.wait_focus("a");
    let (x, y, ..) = rect(&window_in(&state, "a").unwrap()["geometry"]);
    pila.move_to(x as f64 + 50.0, y as f64 + 10.0);
    pila.press("right");
    client.wait("the press", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, common::client::Ev::Button { pressed: true, .. }))
    });
    let serial = client.last_serial();
    let seat = client.seat();
    client.request(a, |t| t.show_window_menu(&seat, serial, i32::MAX, i32::MAX));
    let state = pila.wait("the menu", |s| !s["window_menu"].is_null());
    let (mx, my, mw, mh) = rect(&state["window_menu"]["geometry"]);
    assert!(
        mx >= 0 && my >= 0 && mx + mw <= 1280 && my + mh <= 800,
        "{state}"
    );
    pila.release("right");
    assert!(pila.alive());
}

/// An app's text cursor rectangle (text-input-v3) is a place and size a
/// client gives too, any at all: far off and huge, Pila places the
/// candidate window by it and goes on (adding them overflowed: a panic in a
/// debug build). It's kept within the output's width.
#[test]
fn a_text_cursor_far_off_and_huge_places_the_candidate_window_without_overflow() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let ime = pila.client();
    let input_method = ime.input_method();
    let text_input = app.text_input();
    app.wait_logged("text_input", "Enter");
    let far = (i32::MAX - 1, i32::MAX - 1, i32::MAX, i32::MAX);
    app.enable_text_input(&text_input, far);
    ime.wait_logged("input_method", "Activate");
    let _popup = ime.ime_popup(&input_method, RED, (200, 50));
    let state = pila.wait("the candidate window", |s| {
        s["input_method"]["popups"][0]["geometry"].is_array()
    });
    let x = state["input_method"]["popups"][0]["geometry"][0]
        .as_i64()
        .unwrap();
    assert_eq!(x, 1280 - 200, "{state}");
    // And far off the other way.
    app.move_text_cursor(&text_input, (i32::MIN, i32::MIN, i32::MAX, i32::MAX));
    pila.settle();
    assert!(pila.alive());
}

/// A drag icon moves by its buffer's offsets, which add up over commits:
/// far off, Pila goes on drawing (Smithay's point arithmetic saturates).
#[test]
fn a_drag_icon_offset_adding_up_far_off_is_drawn_without_overflow() {
    use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("source").size(400, 300).create();
    let state = pila.wait_focus("source");
    let (x, y, ..) = rect(&window_in(&state, "source").unwrap()["geometry"]);
    pila.move_to(x as f64 + 50.0, y as f64 + 50.0);
    pila.press("left");
    client.wait("the press", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, common::client::Ev::Button { pressed: true, .. }))
    });
    let source = client.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    let manager: WlDataDeviceManager = client.bind("wl_data_device_manager", 3);
    let device = manager.get_data_device(&client.seat(), &client.qh, "src".into());
    let icon = client.painted_surface(RED, (20, 20));
    device.start_drag(
        Some(&source),
        &client.surface(window),
        Some(&icon),
        client.last_serial(),
    );
    client.flush();
    for i in 0..70_000 {
        icon.offset(32768, -32768);
        icon.commit();
        if i % 1000 == 0 {
            client.roundtrip();
        }
    }
    client.roundtrip();
    pila.move_by(10.0, 10.0);
    pila.settle();
    pila.release("left");
    assert!(pila.alive());
}

/// Damage with a negative width or height (found by `fuzz/`'s protocol
/// target): Smithay's wl_surface handler made a `Size` of it, whose
/// `debug_assert` crashed a debug build of Pila before Pila saw the request.
/// Smithay now drops such damage.
#[test]
fn damage_of_a_negative_size_harms_nothing() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    let surface = client.surface(window);
    surface.damage(0, 0, 10, -10);
    surface.damage_buffer(0, 0, -10, 10);
    surface.commit();
    client.roundtrip();
    assert!(pila.alive());
}

/// Out of file descriptors (a client holding thousands of shm pools), the
/// clients that connect meanwhile are turned away; Pila goes on, without
/// spinning on the connection it can't take, and takes new clients again once
/// descriptors are free.
#[test]
fn running_out_of_file_descriptors_turns_clients_away_and_goes_on() {
    let mut pila = TestPila::start();
    let socket = pila.dir.join(&pila.display);
    pila.limit_open_files(8);
    let streams: Vec<_> = (0..40)
        .map(|_| std::os::unix::net::UnixStream::connect(&socket).unwrap())
        .collect();
    pila.wait_log("out of file descriptors: a Wayland client was turned away");
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(pila.alive(), "{}", pila.log_tail());
    let warnings = pila.log().matches("out of file descriptors").count();
    assert!(warnings < 10, "{warnings} warnings: {}", pila.log_tail());
    drop(streams);
    pila.settle();
    let client = pila.client();
    client.window("a").create();
    pila.wait_window("a");
}

/// A chain of subsurfaces each the child of the last, deeper than any app
/// nests them, is a protocol error: applying a commit down such a chain
/// takes time that grows with its depth's cube (a thousand levels froze the
/// desktop for seconds).
#[test]
fn a_deep_chain_of_subsurfaces_is_an_error() {
    many_subsurfaces(true, 33, "deeper than 32 levels");
}

/// So is a tree of more subsurfaces than any app uses: each commit of it
/// takes time that grows with its count's square.
#[test]
fn a_tree_of_too_many_subsurfaces_is_an_error() {
    many_subsurfaces(false, 257, "more than 256 subsurfaces");
}

/// A chain built from the bottom up (each new surface made the parent of
/// the last chain's top, the whole put on the window at the end) is as deep
/// as one built from the top down: past 32 levels it's an error too.
#[test]
fn a_chain_of_subsurfaces_built_from_the_bottom_is_too_deep_too() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    let (compositor, sub) = subcompositor(&client);
    client.expect_error();
    let mut top = compositor.create_surface(&client.qh, ());
    for _ in 0..40 {
        let parent = compositor.create_surface(&client.qh, ());
        sub.get_subsurface(&top, &parent, &client.qh, "wl_subsurface".into());
        top = parent;
    }
    sub.get_subsurface(
        &top,
        &client.surface(window),
        &client.qh,
        "wl_subsurface".into(),
    );
    client.flush();
    let err = client.wait_error();
    assert!(err.contains("on object wl_surface"), "{err}");
    pila.wait_log("a surface tree deeper than");
    assert!(pila.alive());
}

/// A subsurface placed above or below itself is no sibling of its own: a
/// protocol error, not a crash.
#[test]
#[ignore = "bug: Smithay's PrivateSurfaceData::reorder (wayland/compositor/tree.rs) takes a surface placed relative to itself as a sibling and inserts it past the end of its parent's children: a panic that ends the session (found by the protocol fuzz target): the fix goes in the fork"]
fn a_subsurface_placed_above_itself_is_an_error() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    let (compositor, sub) = subcompositor(&client);
    let surface = compositor.create_surface(&client.qh, ());
    let subsurface = sub.get_subsurface(
        &surface,
        &client.surface(window),
        &client.qh,
        "wl_subsurface".into(),
    );
    client.roundtrip();
    client.expect_error();
    subsurface.place_above(&surface);
    client.flush();
    let err = client.wait_error();
    assert!(err.contains("on object wl_subsurface"), "{err}");
    assert!(pila.alive());
    let other = pila.client();
    other.window("b").create();
    pila.wait_window("b");
}

/// Up to the limits all is fine: 32 levels deep, 256 in a tree.
#[test]
fn subsurfaces_up_to_the_limits_are_fine() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    let (compositor, sub) = subcompositor(&client);
    let mut parent = client.surface(window);
    for i in 0..256 {
        let surface = compositor.create_surface(&client.qh, ());
        let parent_now = if i < 32 {
            parent.clone()
        } else {
            client.surface(window)
        };
        sub.get_subsurface(&surface, &parent_now, &client.qh, "wl_subsurface".into());
        if i < 32 {
            parent = surface;
        }
    }
    client.surface(window).commit();
    client.roundtrip();
    assert!(pila.alive());
    pila.wait_window("a");
}

fn subcompositor(
    client: &Client,
) -> (
    wayland_client::protocol::wl_compositor::WlCompositor,
    wayland_client::protocol::wl_subcompositor::WlSubcompositor,
) {
    let compositor = client.lock().compositor.clone().unwrap();
    (compositor, client.bind("wl_subcompositor", 1))
}

/// `count` subsurfaces on a window, each the child of the last (`chain`) or
/// all of the window: the last is past a limit, which the error names.
fn many_subsurfaces(chain: bool, count: usize, what: &str) {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").color(RED).create();
    pila.wait_focus("a");
    let (compositor, sub) = subcompositor(&client);
    client.expect_error();
    let mut parent = client.surface(window);
    for _ in 0..count {
        let surface = compositor.create_surface(&client.qh, ());
        sub.get_subsurface(&surface, &parent, &client.qh, "wl_subsurface".into());
        if chain {
            parent = surface;
        }
    }
    client.flush();
    let err = client.wait_error();
    assert!(err.contains("on object wl_surface"), "{err}");
    pila.wait_log(what);
    assert!(pila.alive());
    let other = pila.client();
    other.window("b").create();
    pila.wait_window("b");
}
