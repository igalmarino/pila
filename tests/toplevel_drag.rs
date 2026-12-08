//! Windows carried by a drag (xdg-toplevel-drag-v1): a tab dragged out of a
//! browser's window as a window of its own, or a whole window dragged by it.

mod common;

use common::client::{Ev, Window};
use common::*;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;
use wayland_client::protocol::{
    wl_data_device::WlDataDevice,
    wl_data_device_manager::{DndAction, WlDataDeviceManager},
    wl_data_source::WlDataSource,
};
use wayland_protocols::xdg::toplevel_drag::v1::client::{
    xdg_toplevel_drag_manager_v1::{Error as ManagerError, XdgToplevelDragManagerV1},
    xdg_toplevel_drag_v1::{Error as DragError, XdgToplevelDragV1},
};

/// A drag with its toplevel drag object, not started yet.
struct Drag {
    source: WlDataSource,
    device: WlDataDevice,
    drag: XdgToplevelDragV1,
}

/// Press the left button at `(x, y)`, on `client`'s window, and make the
/// data source and the drag object a drag from there needs.
fn press_and_prepare(pila: &mut TestPila, client: &Client, x: f64, y: f64) -> Drag {
    pila.move_to(x, y);
    pila.press("left");
    client.wait_pressed();
    let source = client.data_source("drag", "a tab");
    source.set_actions(DndAction::Move);
    let manager: WlDataDeviceManager = client.bind("wl_data_device_manager", 3);
    let device = manager.get_data_device(&client.seat(), &client.qh, "src".into());
    let drags: XdgToplevelDragManagerV1 = client.bind("xdg_toplevel_drag_manager_v1", 1);
    let drag = drags.get_xdg_toplevel_drag(&source, &client.qh, "toplevel drag".into());
    client.flush();
    Drag {
        source,
        device,
        drag,
    }
}

/// Start the drag from `window`, and wait until Pila has it: input and
/// requests come over separate sockets (tests/CLAUDE.md).
fn start(client: &Client, drag: &Drag, window: Window) {
    let serial = client.last_serial();
    drag.device
        .start_drag(Some(&drag.source), &client.surface(window), None, serial);
    client.flush();
    client.roundtrip();
}

fn wait_at(pila: &mut TestPila, app_id: &str, x: i64, y: i64) {
    pila.wait(&format!("{app_id} at {x},{y}"), |s| {
        window_in(s, app_id).is_some_and(|w| {
            let (wx, wy, ..) = rect(&w["geometry"]);
            (wx, wy) == (x, y)
        })
    });
}

/// A window attached before its drag starts follows the pointer at its
/// offset, and stays where the drop leaves it.
#[test]
fn a_window_attached_to_a_drag_follows_the_pointer_and_stays_where_dropped() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("app").size(300, 200).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let drag = press_and_prepare(&mut pila, &client, x as f64 + 40.0, y as f64 + 30.0);
    drag.drag.attach(&client.toplevel(window), 40, 30);
    start(&client, &drag, window);

    pila.move_to(x as f64 + 240.0, y as f64 + 130.0);
    wait_at(&mut pila, "app", x + 200, y + 100);
    pila.move_by(-50.0, 20.0);
    wait_at(&mut pila, "app", x + 150, y + 120);
    // Nothing takes it: the drag is cancelled, the window stays.
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
    pila.move_by(100.0, 100.0);
    pila.stays(
        "the window where it was dropped",
        Duration::from_millis(100),
        |s| rect(&window_in(s, "app").unwrap()["geometry"]).0 == x + 150,
    );
}

/// A window picked up by a drag of its only tab is raised with its dialogs
/// still above it, as a click or a move keeps them.
#[test]
fn a_window_picked_up_by_a_drag_keeps_its_dialogs_above_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("app").size(400, 300).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let parent = client.toplevel(window);
    client
        .window("dialog")
        .size(100, 80)
        .before_commit(|t| t.set_parent(Some(&parent)))
        .create();
    pila.wait_focus("dialog");
    pila.settle();
    client.roundtrip();
    // The tab, in the window's corner, away from the dialog.
    let drag = press_and_prepare(&mut pila, &client, x as f64 + 10.0, y as f64 + 10.0);
    assert_eq!(stacking(&pila.state()), ["app", "dialog"]);
    drag.drag.attach(&client.toplevel(window), 10, 10);
    start(&client, &drag, window);
    pila.move_to(x as f64 + 110.0, y as f64 + 60.0);
    wait_at(&mut pila, "app", x + 100, y + 50);
    assert_eq!(stacking(&pila.state()), ["app", "dialog"]);
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
}

/// IPC events keep a carried window where it was, as for a move, and say
/// where it went once, at the drop (docs/IPC.md).
#[test]
fn ipc_events_hold_a_carried_window_until_the_drop() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("app").size(300, 200).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let (mut writer, mut reader) = pila.ipc_connect();
    writeln!(
        writer,
        "{}",
        json!({ "request": "subscribe", "events": ["windows"] })
    )
    .unwrap();
    assert_eq!(next_line(&mut reader).unwrap()["ok"], true);
    let before = ipc_place(&next_line(&mut reader).unwrap());

    let drag = press_and_prepare(&mut pila, &client, x as f64 + 40.0, y as f64 + 30.0);
    drag.drag.attach(&client.toplevel(window), 40, 30);
    start(&client, &drag, window);
    pila.move_to(x as f64 + 240.0, y as f64 + 130.0);
    wait_at(&mut pila, "app", x + 200, y + 100);
    pila.move_by(-50.0, 20.0);
    wait_at(&mut pila, "app", x + 150, y + 120);
    let carried = lines_during(&mut reader, Duration::from_millis(300));
    assert!(carried.is_empty(), "{carried:?}");

    pila.release("left");
    client.wait_logged("drag", "Cancelled");
    let dropped = lines_during(&mut reader, Duration::from_millis(500));
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert_eq!(ipc_place(&dropped[0]), (before.0 + 150, before.1 + 120));
    let out = pila.msg(&["--json", "windows"]);
    let now: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(ipc_place(&now), ipc_place(&dropped[0]));
}

/// The next line of an IPC connection, or `None` if none comes in time.
fn next_line(reader: &mut BufReader<UnixStream>) -> Option<Value> {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(n) if n > 0 => Some(serde_json::from_str(&line).unwrap()),
        _ => None,
    }
}

/// The lines that come within `time`.
fn lines_during(reader: &mut BufReader<UnixStream>, time: Duration) -> Vec<Value> {
    reader.get_ref().set_read_timeout(Some(time)).unwrap();
    std::iter::from_fn(|| next_line(reader)).collect()
}

/// Where a `windows` event or answer puts the window "app".
fn ipc_place(answer: &Value) -> (i64, i64) {
    let windows = answer["windows"].as_array().unwrap();
    let app = windows.iter().find(|w| w["app_id"] == "app").unwrap();
    (app["x"].as_i64().unwrap(), app["y"].as_i64().unwrap())
}

/// A tab dragged out: a new window attached before it maps opens under the
/// pointer at its offset and follows it. Always under the pointer, it's no
/// drop target: the window beneath gets the drag and the drop.
#[test]
fn a_new_window_attached_to_a_drag_opens_under_the_pointer_and_the_drop_lands_beneath_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let browser = client.window("browser").size(400, 300).create();
    pila.wait_focus("browser");
    let target_client = pila.client();
    target_client.window("target").size(400, 300).create();
    let state = pila.wait_focus("target");
    let manager: WlDataDeviceManager = target_client.bind("wl_data_device_manager", 3);
    let _device = manager.get_data_device(&target_client.seat(), &target_client.qh, "dnd".into());
    target_client.flush();

    // The target opens cascaded from the browser: grab the browser's
    // visible corner (the press raises it).
    let (bx, by, ..) = rect(&window_in(&state, "browser").unwrap()["geometry"]);
    let (tx, ty, tw, th) = rect(&window_in(&state, "target").unwrap()["geometry"]);
    let drag = press_and_prepare(&mut pila, &client, bx as f64 + 8.0, by as f64 + 8.0);
    start(&client, &drag, browser);

    // Out of the browser, the tab becomes a window.
    pila.move_to(bx as f64 + 20.0, by as f64 + 40.0);
    client.roundtrip();
    let tab_drag = drag.drag.clone();
    client
        .window("tab")
        .size(200, 150)
        .decorations(common::client::Decorations::Client)
        .before_commit(move |toplevel| tab_drag.attach(toplevel, 10, 10))
        .create();
    wait_at(&mut pila, "tab", bx + 10, by + 30);

    // Over the target's far corner, which the browser (and its resize
    // border) leaves uncovered.
    let (px, py) = (tx + tw - 8, ty + th - 8);
    pila.move_to(px as f64, py as f64);
    wait_at(&mut pila, "tab", px - 10, py - 10);
    target_client.wait("the drag entering the target", |s| s.dnd_offer.is_some());
    let (offer, serial) = target_client.lock().dnd_offer.clone().unwrap();
    offer.accept(serial, Some("text/plain".into()));
    offer.set_actions(DndAction::Move, DndAction::Move);
    target_client.flush();
    target_client.roundtrip();
    // The tab is under the pointer now, and the drag stays on the target.
    pila.move_by(-2.0, -2.0);
    wait_at(&mut pila, "tab", px - 12, py - 12);
    pila.release("left");
    target_client.wait_logged("dnd", "Drop");
    let state = pila.settle();
    let (x, y, ..) = rect(&window_in(&state, "tab").unwrap()["geometry"]);
    assert_eq!(
        (x, y),
        (px - 12, py - 12),
        "the tab stays where it was dropped"
    );
}

/// Unmapping the window detaches it: the drag goes on without it, and
/// another window can then be attached.
#[test]
fn an_unmapped_window_is_let_go_and_another_can_be_attached() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let other = client.window("other").size(300, 200).create();
    pila.wait_focus("other");
    let window = client.window("app").size(300, 200).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let drag = press_and_prepare(&mut pila, &client, x as f64 + 40.0, y as f64 + 30.0);
    drag.drag.attach(&client.toplevel(window), 40, 30);
    start(&client, &drag, window);
    pila.move_to(x as f64 + 140.0, y as f64 + 130.0);
    wait_at(&mut pila, "app", x + 100, y + 100);

    client.unmap(window);
    pila.wait("app unmapped", |s| {
        window_in(s, "app").is_none_or(|w| w["mapped"] == false)
    });
    drag.drag.attach(&client.toplevel(other), 5, 5);
    client.flush();
    client.roundtrip();
    pila.move_by(10.0, 10.0);
    wait_at(&mut pila, "other", x + 145, y + 135);
    assert!(client.error().is_none(), "{:?}", client.error());
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
}

/// A window carried by a drag comes along to another workspace, as one
/// moved by its title bar does.
#[test]
fn a_window_carried_by_a_drag_comes_along_to_another_workspace() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("app").size(300, 200).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let drag = press_and_prepare(&mut pila, &client, x as f64 + 40.0, y as f64 + 30.0);
    drag.drag.attach(&client.toplevel(window), 40, 30);
    start(&client, &drag, window);
    pila.move_by(30.0, 30.0);
    wait_at(&mut pila, "app", x + 30, y + 30);
    pila.combo("Super+2");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    let app = window_in(&state, "app").unwrap();
    assert_eq!(app["mapped"], true);
    assert_eq!(app["workspace"], 2);
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
}

/// An offset far off is only a hint: the window goes where windows can be,
/// with no overflow.
#[test]
fn an_offset_far_off_moves_the_window_without_overflow() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("app").size(300, 200).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let drag = press_and_prepare(&mut pila, &client, x as f64 + 40.0, y as f64 + 30.0);
    drag.drag
        .attach(&client.toplevel(window), i32::MIN, i32::MAX);
    start(&client, &drag, window);
    pila.move_by(10.0, 10.0);
    pila.wait("the window moved", |s| {
        rect(&window_in(s, "app").unwrap()["geometry"]).0 != x
    });
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
}

#[test]
fn a_data_source_takes_one_toplevel_drag() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("app").size(300, 200).create();
    pila.wait_focus("app");
    let source = client.data_source("drag", "a tab");
    let drags: XdgToplevelDragManagerV1 = client.bind("xdg_toplevel_drag_manager_v1", 1);
    client.expect_error();
    drags.get_xdg_toplevel_drag(&source, &client.qh, "first".into());
    drags.get_xdg_toplevel_drag(&source, &client.qh, "second".into());
    client.flush();
    let error = client.wait_error();
    assert!(
        error.contains(&format!(
            "Protocol error {} on object xdg_toplevel_drag_manager_v1",
            ManagerError::InvalidSource as u32
        )),
        "{error}"
    );
}

#[test]
fn attaching_a_second_window_while_one_is_attached_is_an_error() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let first = client.window("first").size(300, 200).create();
    pila.wait_window("first");
    let second = client.window("second").size(300, 200).create();
    pila.wait_window("second");
    let source = client.data_source("drag", "a tab");
    let drags: XdgToplevelDragManagerV1 = client.bind("xdg_toplevel_drag_manager_v1", 1);
    let drag = drags.get_xdg_toplevel_drag(&source, &client.qh, "drag".into());
    drag.attach(&client.toplevel(first), 0, 0);
    // The same one again only changes its offset.
    drag.attach(&client.toplevel(first), 5, 5);
    client.roundtrip();
    client.expect_error();
    drag.attach(&client.toplevel(second), 0, 0);
    client.flush();
    let error = client.wait_error();
    assert!(
        error.contains(&format!(
            "Protocol error {} on object xdg_toplevel_drag_v1@",
            DragError::ToplevelAttached as u32
        )),
        "{error}"
    );
}

#[test]
fn destroying_the_drag_object_before_its_drag_ends_is_an_error() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("app").size(300, 200).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let drag = press_and_prepare(&mut pila, &client, x as f64 + 40.0, y as f64 + 30.0);
    start(&client, &drag, window);
    client.expect_error();
    drag.drag.destroy();
    client.flush();
    // (The client forgot the object it destroyed: it's no longer named.)
    let error = client.wait_error();
    assert!(
        error.contains(&format!(
            "Protocol error {} on object",
            DragError::OngoingDrag as u32
        )),
        "{error}"
    );
    pila.release("left");
}

/// Once the drag is over, destroying the drag object is fine.
#[test]
fn the_drag_object_can_go_once_its_drag_ends() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("app").size(300, 200).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let drag = press_and_prepare(&mut pila, &client, x as f64 + 40.0, y as f64 + 30.0);
    drag.drag.attach(&client.toplevel(window), 40, 30);
    start(&client, &drag, window);
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
    drag.drag.destroy();
    client.roundtrip();
    assert!(client.error().is_none(), "{:?}", client.error());
}

/// A window attached to the drag object once its drag has ended isn't
/// carried or placed by it: the drag is over, and the client would place
/// its next window under the pointer whenever it liked.
#[test]
fn a_window_attached_after_the_drag_ends_opens_where_windows_do() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("app").size(300, 200).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let drag = press_and_prepare(&mut pila, &client, x as f64 + 40.0, y as f64 + 30.0);
    start(&client, &drag, window);
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
    pila.move_to(900.0, 600.0);
    pila.settle();
    let late = drag.drag.clone();
    client
        .window("late")
        .size(200, 150)
        .before_commit(move |toplevel| late.attach(toplevel, 10, 10))
        .create();
    let late = pila.wait_window("late");
    let (lx, ly, ..) = rect(&late["geometry"]);
    assert_ne!((lx, ly), (890, 590), "placed by a drag that had ended");
    assert!(client.error().is_none(), "{:?}", client.error());
}

/// Pila answers a drag's start at once, before the client's next roundtrip
/// and with the pointer still: the pointer leaves the window it started
/// from and the drag enters the surface under it. kitty waits for that
/// around a `wl_display.sync`, takes a drag that sends nothing as ignored,
/// and cancels it by destroying its drag object, which ends it: Pila took
/// that for a protocol error and closed kitty's connection.
#[test]
fn a_drag_is_answered_before_the_clients_next_roundtrip() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("app").size(300, 200).create();
    let state = pila.wait_focus("app");
    let (x, y, ..) = rect(&window_in(&state, "app").unwrap()["geometry"]);
    let drag = press_and_prepare(&mut pila, &client, x as f64 + 40.0, y as f64 + 30.0);
    // (No window attached: one carried isn't under the pointer for the
    // drag to enter.)
    // `start` ends with a roundtrip: what comes after it came too late.
    start(&client, &drag, window);
    let events = client.events();
    let press = events
        .iter()
        .rposition(|e| matches!(e, Ev::Button { pressed: true, .. }))
        .unwrap();
    assert!(
        events[press..]
            .iter()
            .any(|e| matches!(e, Ev::PointerLeave(_))),
        "no pointer leave by the drag's start: {:?}",
        &events[press..]
    );
    assert!(
        client.has_logged("src", "Enter"),
        "no drag enter by the drag's start: {:?}",
        client.logged("src")
    );
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
}
