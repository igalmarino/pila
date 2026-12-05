//! Apps that stopped answering: Pila pings a window's app when it's asked to
//! close and when it's focused; one that doesn't answer within 5 s is marked
//! not responding (its title bar, the state, `pila msg windows`) until it
//! answers. (X11's `_NET_WM_PING` is in `x11.rs`.)

mod common;

use common::*;
use std::time::Duration;

fn not_responding(state: &Value, app_id: &str) -> bool {
    window_in(state, app_id).is_some_and(|w| w["not_responding"] == true)
}

#[test]
fn an_app_that_doesnt_answer_a_close_is_marked_not_responding_until_it_answers() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("hung").size(400, 300).create();
    pila.wait_focus("hung");
    client.wait("the focus ping answered", |s| s.pings >= 1);
    pila.settle();
    client.hold_pings();

    pila.combo("Super+Shift+q");
    client.wait("close request", |s| s.windows[window.0].close_requested);
    client.wait("a ping", |s| {
        s.held_pings.as_ref().is_some_and(|h| !h.is_empty())
    });
    // Not before its time is up.
    pila.stays("responding for a while", Duration::from_secs(3), |s| {
        !not_responding(s, "hung")
    });
    pila.wait("not responding", |s| not_responding(s, "hung"));
    let listed = pila.msg(&["windows"]);
    assert!(
        String::from_utf8_lossy(&listed.stdout).contains("not-responding"),
        "{}",
        String::from_utf8_lossy(&listed.stdout)
    );

    client.answer_pings();
    pila.wait("responding again", |s| !not_responding(s, "hung"));
}

#[test]
fn an_app_that_answers_stays_responding() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("fine").size(400, 300).create();
    pila.wait_focus("fine");
    pila.combo("Super+Shift+q");
    client.wait("close request", |s| s.windows[window.0].close_requested);
    client.wait("pinged", |s| s.pings >= 1);
    pila.stays("responding", Duration::from_secs(6), |s| {
        window_in(s, "fine").is_some_and(|w| w["not_responding"] == false)
    });
}

/// One answer clears every window of the app: a Wayland app answers for all
/// of them at once.
#[test]
fn one_answer_clears_every_window_of_the_app() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("first").size(300, 200).create();
    pila.wait_focus("first");
    client.window("second").size(300, 200).create();
    pila.wait_focus("second");
    pila.settle();
    client.roundtrip();
    client.hold_pings();
    // Each focused in turn while the app doesn't answer.
    for app_id in ["first", "second"] {
        let id = pila.window(app_id)["id"].as_str().unwrap().to_string();
        assert!(pila.msg(&["focus", &id]).status.success());
        pila.wait_focus(app_id);
    }
    pila.wait("both not responding", |s| {
        not_responding(s, "first") && not_responding(s, "second")
    });
    client.answer_pings();
    pila.wait("both responding", |s| {
        !not_responding(s, "first") && !not_responding(s, "second")
    });
}

/// The title bar says so: what it draws changes when the window is marked,
/// and goes back when it answers, the app committing nothing meanwhile.
#[test]
fn the_title_bar_shows_a_window_not_responding() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("hung").title("hung").size(500, 300).create();
    pila.wait_focus("hung");
    client.wait("the focus ping answered", |s| s.pings >= 1);
    pila.settle();
    let geometry = pila.window("hung")["geometry"].clone();
    let (x, y, w) = (
        geometry["x"].as_i64().unwrap(),
        geometry["y"].as_i64().unwrap(),
        geometry["w"].as_i64().unwrap(),
    );
    let bar = |pila: &mut TestPila| {
        pila.request(json!({ "cmd": "pixels", "x": x, "y": y - 28, "w": w, "h": 28 }))["rgba"]
            .clone()
    };
    let responding = bar(&mut pila);
    client.hold_pings();
    pila.combo("Super+Shift+q");
    pila.wait("not responding", |s| not_responding(s, "hung"));
    pila.settle();
    assert_ne!(bar(&mut pila), responding, "the title bar didn't change");
    client.answer_pings();
    pila.wait("responding again", |s| !not_responding(s, "hung"));
    pila.settle();
    assert_eq!(bar(&mut pila), responding, "the title bar didn't go back");
}
