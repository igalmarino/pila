//! Protocols about input: idle notifications and inhibitors, pointer
//! constraints and relative motion, keyboard-shortcuts inhibitors, the
//! virtual keyboard, xdg-activation.

mod common;

use std::time::Duration;

use wayland_client::protocol::{wl_region::WlRegion, wl_surface::WlSurface};

use common::client::Ev;
use common::protocols::{keymap_of, memfd_with, virtual_keyboard, LayerSpec};
use common::*;
use wayland_protocols::{
    ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1,
    wp::{
        idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
        keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1,
        pointer_constraints::zv1::client::{
            zwp_confined_pointer_v1::ZwpConfinedPointerV1,
            zwp_locked_pointer_v1::ZwpLockedPointerV1,
            zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
        },
        relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
    },
    xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1,
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;

// --- Idle --------------------------------------------------------------------

#[test]
fn idle_notifications_fire_after_the_timeout_and_resume_on_input() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let notifier: ExtIdleNotifierV1 = client.bind("ext_idle_notifier_v1", 1);
    let _n = notifier.get_idle_notification(100, &client.seat(), &client.qh, "idle".into());
    client.flush();
    client.wait_logged("idle", "Idled");
    pila.move_by(5.0, 5.0);
    client.wait_logged("idle", "Resumed");
}

#[test]
fn an_idle_inhibitor_on_a_shown_window_stops_idling() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("video").create();
    pila.wait_window("video");
    let manager: ZwpIdleInhibitManagerV1 = client.bind("zwp_idle_inhibit_manager_v1", 1);
    let inhibitor =
        manager.create_inhibitor(&client.surface(window), &client.qh, "inhibitor".into());
    let notifier: ExtIdleNotifierV1 = client.bind("ext_idle_notifier_v1", 1);
    let _n = notifier.get_idle_notification(100, &client.seat(), &client.qh, "idle".into());
    client.flush();
    std::thread::sleep(Duration::from_millis(400));
    client.roundtrip();
    assert!(
        !client.has_logged("idle", "Idled"),
        "idled despite the inhibitor"
    );
    inhibitor.destroy();
    client.flush();
    client.wait_logged("idle", "Idled");
}

/// Two inhibitors on one surface (a page's video and its call): one gone,
/// the other still counts.
#[test]
fn a_surfaces_second_idle_inhibitor_outlives_the_first() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("video").create();
    pila.wait_window("video");
    let manager: ZwpIdleInhibitManagerV1 = client.bind("zwp_idle_inhibit_manager_v1", 1);
    let surface = client.surface(window);
    let first = manager.create_inhibitor(&surface, &client.qh, "first".into());
    let second = manager.create_inhibitor(&surface, &client.qh, "second".into());
    first.destroy();
    client.roundtrip();
    let notifier: ExtIdleNotifierV1 = client.bind("ext_idle_notifier_v1", 1);
    let _n = notifier.get_idle_notification(100, &client.seat(), &client.qh, "idle".into());
    client.flush();
    std::thread::sleep(Duration::from_millis(400));
    client.roundtrip();
    assert!(
        !client.has_logged("idle", "Idled"),
        "idled despite the second inhibitor"
    );
    second.destroy();
    client.flush();
    client.wait_logged("idle", "Idled");
}

#[test]
fn an_inhibitor_on_a_minimized_window_doesnt_count() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("video").create();
    pila.wait_focus("video");
    let manager: ZwpIdleInhibitManagerV1 = client.bind("zwp_idle_inhibit_manager_v1", 1);
    let _inhibitor =
        manager.create_inhibitor(&client.surface(window), &client.qh, "inhibitor".into());
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "video").unwrap()["minimized"] == true
    });
    let notifier: ExtIdleNotifierV1 = client.bind("ext_idle_notifier_v1", 1);
    let _n = notifier.get_idle_notification(100, &client.seat(), &client.qh, "idle".into());
    client.flush();
    client.wait_logged("idle", "Idled");
}

/// Pila on a session bus of the test's own, where it serves
/// `org.freedesktop.ScreenSaver` (`screensaver.rs`), and a client.
fn on_a_bus() -> (TestPila, notifications::Bus, Client) {
    let bus = notifications::Bus::start();
    let pila = TestPila::start_with(Options {
        env: vec![bus.env()],
        ..Default::default()
    });
    let client = pila.client();
    (pila, bus, client)
}

/// An app on `bus`, as Firefox calls the screensaver.
fn app_on(bus: &notifications::Bus) -> zbus::Connection {
    zbus::block_on(zbus::connection::Builder::address(bus.address.as_str()).build()).unwrap()
}

/// `Inhibit` at `path`: tried again until Pila has taken the name.
fn inhibit(app: &zbus::Connection, path: &str) -> u32 {
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let reply = zbus::block_on(app.call_method(
            Some("org.freedesktop.ScreenSaver"),
            path,
            Some("org.freedesktop.ScreenSaver"),
            "Inhibit",
            &("Firefox", "video-playing"),
        ));
        match reply {
            Ok(reply) => return reply.body().deserialize().unwrap(),
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => panic!("no screensaver on the bus: {err}"),
        }
    }
}

fn uninhibit(app: &zbus::Connection, path: &str, cookie: u32) {
    zbus::block_on(app.call_method(
        Some("org.freedesktop.ScreenSaver"),
        path,
        Some("org.freedesktop.ScreenSaver"),
        "UnInhibit",
        &(cookie,),
    ))
    .unwrap();
}

/// `method` of the screensaver at its full path, with `body`.
fn screensaver_call<B>(
    app: &zbus::Connection,
    method: &str,
    body: &B,
) -> zbus::Result<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    zbus::block_on(app.call_method(
        Some("org.freedesktop.ScreenSaver"),
        "/org/freedesktop/ScreenSaver",
        Some("org.freedesktop.ScreenSaver"),
        method,
        body,
    ))
}

/// `GetActive`'s answer.
fn screensaver_active(app: &zbus::Connection) -> bool {
    screensaver_call(app, "GetActive", &())
        .unwrap()
        .body()
        .deserialize()
        .unwrap()
}

/// An idle notification of 100 ms.
fn idle_notification(
    client: &Client,
) -> wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::ExtIdleNotificationV1
{
    let notifier: ExtIdleNotifierV1 = client.bind("ext_idle_notifier_v1", 1);
    let n = notifier.get_idle_notification(100, &client.seat(), &client.qh, "idle".into());
    client.flush();
    n
}

#[test]
fn a_dbus_screensaver_inhibit_stops_idling() {
    let (mut pila, bus, client) = on_a_bus();
    let app = app_on(&bus);
    for path in ["/org/freedesktop/ScreenSaver", "/ScreenSaver"] {
        let cookie = inhibit(&app, path);
        let state = pila.wait("inhibited", |s| s["idle_inhibited"] == true);
        assert_eq!(state["idle_inhibitors"][0]["app"], "Firefox");
        assert_eq!(state["idle_inhibitors"][0]["reason"], "video-playing");
        let _n = idle_notification(&client);
        std::thread::sleep(Duration::from_millis(400));
        client.roundtrip();
        assert!(
            !client.has_logged("idle", "Idled"),
            "idled despite the inhibit at {path}"
        );
        uninhibit(&app, path, cookie);
        client.wait_logged("idle", "Idled");
        pila.wait("not inhibited", |s| s["idle_inhibited"] == false);
        client.lock().log.clear();
    }
}

#[test]
fn a_dbus_inhibit_ends_when_its_app_leaves_the_bus() {
    let (mut pila, bus, client) = on_a_bus();
    let app = app_on(&bus);
    inhibit(&app, "/org/freedesktop/ScreenSaver");
    pila.wait("inhibited", |s| s["idle_inhibited"] == true);
    drop(app);
    pila.wait("not inhibited", |s| {
        s["idle_inhibited"] == false && s["idle_inhibitors"] == serde_json::json!([])
    });
    let _n = idle_notification(&client);
    client.wait_logged("idle", "Idled");
}

/// The session bus going away (its daemon gone) takes every app's inhibit
/// with it: none is left keeping the screen on forever.
#[test]
fn a_dbus_inhibit_ends_when_the_bus_goes_away() {
    let (mut pila, bus, client) = on_a_bus();
    let app = app_on(&bus);
    inhibit(&app, "/org/freedesktop/ScreenSaver");
    pila.wait("inhibited", |s| s["idle_inhibited"] == true);
    drop(bus);
    pila.wait("not inhibited", |s| {
        s["idle_inhibited"] == false && s["idle_inhibitors"] == serde_json::json!([])
    });
    let _n = idle_notification(&client);
    client.wait_logged("idle", "Idled");
}

#[test]
fn a_dbus_inhibit_cookie_is_given_back_only_by_its_app() {
    let (mut pila, bus, _client) = on_a_bus();
    let app = app_on(&bus);
    let other = app_on(&bus);
    let cookie = inhibit(&app, "/org/freedesktop/ScreenSaver");
    pila.wait("inhibited", |s| s["idle_inhibited"] == true);
    uninhibit(&other, "/org/freedesktop/ScreenSaver", cookie);
    pila.stays("inhibited", Duration::from_millis(300), |s| {
        s["idle_inhibited"] == true
    });
    uninhibit(&app, "/org/freedesktop/ScreenSaver", cookie);
    pila.wait("not inhibited", |s| s["idle_inhibited"] == false);
}

/// Apps that call `Inhibit` and leave the bus at once, without waiting for
/// the answer: their leaving may reach Pila before their call is served,
/// and no cookie of theirs is left keeping the screen on.
#[test]
fn a_dbus_inhibit_from_an_app_already_gone_doesnt_stay() {
    let (mut pila, bus, client) = on_a_bus();
    // Served once an inhibit gets through.
    let first = app_on(&bus);
    let cookie = inhibit(&first, "/org/freedesktop/ScreenSaver");
    uninhibit(&first, "/org/freedesktop/ScreenSaver", cookie);
    for _ in 0..40 {
        let app = app_on(&bus);
        let call = zbus::Message::method_call("/org/freedesktop/ScreenSaver", "Inhibit")
            .destination("org.freedesktop.ScreenSaver")
            .interface("org.freedesktop.ScreenSaver")
            .build(&("Firefox", "video-playing"))
            .unwrap();
        zbus::block_on(async {
            app.send(&call).await.unwrap();
            app.close().await.unwrap();
        });
    }
    pila.wait("not inhibited", |s| {
        s["idle_inhibited"] == false && s["idle_inhibitors"] == serde_json::json!([])
    });
    pila.stays("not inhibited", Duration::from_millis(300), |s| {
        s["idle_inhibited"] == false
    });
    let _n = idle_notification(&client);
    client.wait_logged("idle", "Idled");
}

/// One connection holds at most `MAX_PER_APP` cookies: the next is
/// refused, until it gives one back; another app's still get through.
#[test]
fn a_dbus_app_holds_a_limited_number_of_inhibits() {
    let (mut pila, bus, _client) = on_a_bus();
    let max = pila::screensaver::MAX_PER_APP;
    let app = app_on(&bus);
    let cookies: Vec<u32> = (0..max)
        .map(|_| inhibit(&app, "/org/freedesktop/ScreenSaver"))
        .collect();
    let refused = screensaver_call(&app, "Inhibit", &("Firefox", "one too many"));
    assert!(
        matches!(&refused, Err(zbus::Error::FDO(err)) if matches!(**err, zbus::fdo::Error::LimitsExceeded(_))),
        "not refused: {refused:?}"
    );
    let state = pila.wait("every cookie listed", |s| {
        s["idle_inhibitors"].as_array().map(Vec::len) == Some(max)
    });
    assert_eq!(state["idle_inhibited"], true);

    let other = app_on(&bus);
    inhibit(&other, "/org/freedesktop/ScreenSaver");
    uninhibit(&app, "/org/freedesktop/ScreenSaver", cookies[0]);
    inhibit(&app, "/org/freedesktop/ScreenSaver");
    pila.wait("both apps' cookies listed", |s| {
        s["idle_inhibitors"].as_array().map(Vec::len) == Some(max + 1)
    });
}

/// `SimulateUserActivity` counts as activity: an idle client resumes.
#[test]
fn a_dbus_simulate_user_activity_counts_as_activity() {
    let (_pila, bus, client) = on_a_bus();
    let app = app_on(&bus);
    // Served once an inhibit gets through.
    let cookie = inhibit(&app, "/org/freedesktop/ScreenSaver");
    uninhibit(&app, "/org/freedesktop/ScreenSaver", cookie);
    let _n = idle_notification(&client);
    client.wait_logged("idle", "Idled");
    screensaver_call(&app, "SimulateUserActivity", &()).unwrap();
    client.wait_logged("idle", "Resumed");
}

/// While the session is locked it doesn't: an app can't keep a locked
/// screen awake (the monitors on) with it.
#[test]
fn a_dbus_simulate_user_activity_doesnt_count_while_locked() {
    let (mut pila, bus, client) = on_a_bus();
    let app = app_on(&bus);
    let cookie = inhibit(&app, "/org/freedesktop/ScreenSaver");
    uninhibit(&app, "/org/freedesktop/ScreenSaver", cookie);
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [0, 0, 0, 255]);
    locker.wait_logged("lock", "Locked");
    let _n = idle_notification(&client);
    client.wait_logged("idle", "Idled");
    screensaver_call(&app, "SimulateUserActivity", &()).unwrap();
    pila.stays("still idle", Duration::from_millis(300), |_| true);
    client.roundtrip();
    assert!(
        !client.has_logged("idle", "Resumed"),
        "{:?}",
        client.logged("idle")
    );
}

/// All apps together hold at most `MAX_HELD` cookies (each connection
/// `MAX_PER_APP`): one app connecting again and again can't add more.
#[test]
fn dbus_apps_together_hold_a_limited_number_of_inhibits() {
    let (mut pila, bus, _client) = on_a_bus();
    let (per_app, max) = (pila::screensaver::MAX_PER_APP, pila::screensaver::MAX_HELD);
    let apps: Vec<_> = (0..max / per_app).map(|_| app_on(&bus)).collect();
    for app in &apps {
        for _ in 0..per_app {
            inhibit(app, "/org/freedesktop/ScreenSaver");
        }
    }
    pila.wait("every cookie listed", |s| {
        s["idle_inhibitors"].as_array().map(Vec::len) == Some(max)
    });
    let one_more = app_on(&bus);
    let refused = screensaver_call(&one_more, "Inhibit", &("Firefox", "one too many"));
    assert!(
        matches!(&refused, Err(zbus::Error::FDO(err)) if matches!(**err, zbus::fdo::Error::LimitsExceeded(_))),
        "not refused: {refused:?}"
    );
}

/// An inhibitor's app name and reason are kept at most 256 characters
/// long: an app can't fill Pila's memory, or `pila msg`, with them.
#[test]
fn a_dbus_inhibitors_texts_are_cut_short() {
    let (mut pila, bus, _client) = on_a_bus();
    let app = app_on(&bus);
    // Served once an inhibit gets through.
    let cookie = inhibit(&app, "/org/freedesktop/ScreenSaver");
    uninhibit(&app, "/org/freedesktop/ScreenSaver", cookie);
    let long = "é".repeat(100_000);
    screensaver_call(&app, "Inhibit", &(long.as_str(), long.as_str())).unwrap();
    let state = pila.wait("listed", |s| {
        s["idle_inhibitors"].as_array().map(Vec::len) == Some(1)
    });
    let listed = &state["idle_inhibitors"][0];
    for field in ["app", "reason"] {
        let text = listed[field].as_str().unwrap();
        assert_eq!(text.chars().count(), 256, "{field}");
        assert!(long.starts_with(text));
    }
}

/// `GetActive` answers whether the screen is locked.
#[test]
fn the_dbus_screensaver_is_active_while_the_session_is_locked() {
    let (mut pila, bus, _client) = on_a_bus();
    let app = app_on(&bus);
    let cookie = inhibit(&app, "/org/freedesktop/ScreenSaver");
    uninhibit(&app, "/org/freedesktop/ScreenSaver", cookie);
    assert!(!screensaver_active(&app));
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [0, 0, 0, 255]);
    locker.wait_logged("lock", "Locked");
    pila.wait("locked", |s| s["locked"] == true);
    assert!(screensaver_active(&app));
    lock.unlock_and_destroy();
    locker.flush();
    pila.wait("unlocked", |s| s["locked"] == false);
    assert!(!screensaver_active(&app));
}

/// `pila msg idle-inhibitors` lists what keeps the screen on: an app's
/// D-Bus cookie, a visible window's Wayland inhibitor, not a minimized one's.
#[test]
fn pila_msg_lists_what_keeps_the_screen_on() {
    let (mut pila, bus, client) = on_a_bus();
    let listed = |pila: &TestPila| -> serde_json::Value {
        let out = pila.msg(&["--json", "idle-inhibitors"]);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["idle_inhibitors"].clone()
    };
    assert_eq!(listed(&pila), serde_json::json!([]));
    let out = pila.msg(&["idle-inhibitors"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "nothing keeps the screen on"
    );

    let app = app_on(&bus);
    let cookie = inhibit(&app, "/org/freedesktop/ScreenSaver");
    let manager: ZwpIdleInhibitManagerV1 = client.bind("zwp_idle_inhibit_manager_v1", 1);
    let video = client.window("video").create();
    pila.wait_window("video");
    let _shown = manager.create_inhibitor(&client.surface(video), &client.qh, "shown".into());
    let hidden = client.window("hidden").create();
    pila.wait_focus("hidden");
    let _hidden = manager.create_inhibitor(&client.surface(hidden), &client.qh, "hidden".into());
    client.flush();
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "hidden").unwrap()["minimized"] == true
    });
    let expected = serde_json::json!([
        { "source": "dbus", "app": "Firefox", "reason": "video-playing" },
        { "source": "wayland", "app": "video", "reason": null },
    ]);
    let deadline = std::time::Instant::now() + TIMEOUT;
    while listed(&pila) != expected {
        assert!(std::time::Instant::now() < deadline, "{}", listed(&pila));
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = String::from_utf8_lossy(&pila.msg(&["idle-inhibitors"]).stdout).to_string();
    assert_eq!(out.trim(), "dbus  Firefox  (video-playing)\nwayland  video");

    uninhibit(&app, "/org/freedesktop/ScreenSaver", cookie);
    let deadline = std::time::Instant::now() + TIMEOUT;
    while listed(&pila)[0]["source"] != "wayland" {
        assert!(std::time::Instant::now() < deadline, "{}", listed(&pila));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Another program has `org.freedesktop.ScreenSaver`: Pila leaves it to
/// them, and serves nothing at its paths on its own connection either.
#[test]
fn a_screensaver_name_someone_else_has_leaves_no_objects_behind() {
    let bus = notifications::Bus::start();
    let other = app_on(&bus);
    zbus::block_on(other.request_name("org.freedesktop.ScreenSaver")).unwrap();
    let mut pila = TestPila::start_with(Options {
        env: vec![bus.env()],
        ..Default::default()
    });
    // Logged once the screensaver's serving is over.
    pila.wait_log("portal: serving ScreenCast");
    let app = app_on(&bus);
    let reply = zbus::block_on(app.call_method(
        Some("org.freedesktop.impl.portal.desktop.pila"),
        "/org/freedesktop/ScreenSaver",
        Some("org.freedesktop.ScreenSaver"),
        "Inhibit",
        &("Firefox", "video-playing"),
    ));
    assert!(
        matches!(&reply, Err(zbus::Error::FDO(err))
            if matches!(**err, zbus::fdo::Error::UnknownObject(_))),
        "{reply:?}"
    );
    // The other program still has the name.
    let owner = zbus::block_on(async {
        zbus::fdo::DBusProxy::new(&app)
            .await?
            .get_name_owner("org.freedesktop.ScreenSaver".try_into().unwrap())
            .await
    })
    .unwrap();
    assert_eq!(owner.as_str(), other.unique_name().unwrap().as_str());
}

// --- Pointer constraints -----------------------------------------------------

/// The pointer locked on `surface`, its events logged as `locked`.
fn lock_pointer(client: &Client, surface: &WlSurface, lifetime: Lifetime) -> ZwpLockedPointerV1 {
    let constraints: ZwpPointerConstraintsV1 = client.bind("zwp_pointer_constraints_v1", 1);
    let locked = constraints.lock_pointer(
        surface,
        &client.pointer(),
        None,
        lifetime,
        &client.qh,
        "locked".into(),
    );
    client.flush();
    locked
}

/// The pointer confined to `region` of `surface` (all of it: `None`), for
/// as long as the constraint lives, its events logged as `tag`.
fn confine_pointer(
    client: &Client,
    surface: &WlSurface,
    region: Option<&WlRegion>,
    tag: &str,
) -> ZwpConfinedPointerV1 {
    let constraints: ZwpPointerConstraintsV1 = client.bind("zwp_pointer_constraints_v1", 1);
    let confined = constraints.confine_pointer(
        surface,
        &client.pointer(),
        region,
        Lifetime::Persistent,
        &client.qh,
        tag.to_string(),
    );
    client.flush();
    confined
}

#[test]
fn a_locked_pointer_stays_put_and_gets_relative_motion() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, ..) = pila.geometry("game");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    client.wait("pointer enter", |s| {
        s.pointer_name.as_deref() == Some("game")
    });
    let relative: ZwpRelativePointerManagerV1 = client.bind("zwp_relative_pointer_manager_v1", 1);
    let _rel = relative.get_relative_pointer(&client.pointer(), &client.qh, "relative".into());
    let _locked = lock_pointer(&client, &client.surface(window), Lifetime::Persistent);
    client.wait_logged("locked", "Locked");
    pila.wait("constrained", |s| s["pointer"]["constrained"] == true);
    pila.move_by(50.0, 30.0);
    client.wait_logged("relative", "RelativeMotion");
    assert!(client.has_logged("relative", "dx: 50.0"));
    let state = pila.state();
    assert_eq!(
        (
            state["pointer"]["x"].as_f64().unwrap(),
            state["pointer"]["y"].as_f64().unwrap()
        ),
        ((x + 100) as f64, (y + 100) as f64)
    );
    // Mod+Tab to another window releases it.
    let other = pila.client();
    other.window("other").create();
    pila.wait_focus("other");
    client.wait_logged("locked", "Unlocked");
    pila.wait("released", |s| s["pointer"]["constrained"] == false);
}

/// A lock asked for while Pila moves the window (a Mod+drag) waits for the
/// move to end: the pointer moves the window, not a locked client.
#[test]
fn a_pointer_lock_asked_during_a_move_waits_for_it_to_end() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, ..) = pila.geometry("game");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    client.wait("pointer enter", |s| {
        s.pointer_name.as_deref() == Some("game")
    });
    pila.key_press("Super");
    pila.press("left");
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    let _locked = lock_pointer(&client, &client.surface(window), Lifetime::Persistent);
    client.roundtrip();
    pila.settle();
    pila.move_by(40.0, 20.0);
    pila.wait("moved", |s| geometry_in(s, "game").0 == x + 40);
    client.roundtrip();
    assert!(
        !client.has_logged("locked", "Locked"),
        "locked during the move"
    );
    pila.release("left");
    pila.key_release("Super");
    pila.wait("the move over", |s| s["pointer"]["grab"].is_null());
}

#[test]
fn going_to_another_output_leaves_a_locked_pointer_where_it_is() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, ..) = pila.geometry("game");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    client.wait("pointer enter", |s| {
        s.pointer_name.as_deref() == Some("game")
    });
    let _locked = lock_pointer(&client, &client.surface(window), Lifetime::Persistent);
    client.wait_logged("locked", "Locked");
    pila.wait("constrained", |s| s["pointer"]["constrained"] == true);
    pila.combo("Super+o");
    pila.wait("focus on the other output", |s| s["focused"].is_null());
    assert_eq!(
        pila.state()["pointer"]["x"].as_f64().unwrap(),
        (x + 100) as f64
    );
}

#[test]
fn a_lock_only_activates_on_the_focused_window_under_the_pointer() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    // The pointer is elsewhere.
    pila.move_to(5.0, 5.0);
    let _locked = lock_pointer(&client, &client.surface(window), Lifetime::Persistent);
    client.roundtrip();
    assert!(!client.has_logged("locked", "Locked"));
    let (x, y, ..) = pila.geometry("game");
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    client.wait_logged("locked", "Locked");
}

/// A window confining the pointer puts a subsurface under it and confines
/// the pointer to that: the subsurface's constraint activates, and the
/// window's is deactivated, not left active with Pila no longer holding it.
#[test]
fn a_subsurface_constraint_taking_over_deactivates_the_one_before() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let parent = client.surface(window);
    let (x, y, ..) = pila.geometry("game");
    pila.move_to((x + 20) as f64, (y + 20) as f64);
    let _confined = confine_pointer(&client, &parent, None, "confined");
    client.wait_logged("confined", "Confined");
    // A subsurface under the pointer, confining it in turn.
    let (sub, _subsurface) =
        client.subsurface(&parent, "sub", (0, 0), (100, 100), [255, 255, 0, 0]);
    client.draw(window, None);
    client.roundtrip();
    pila.settle();
    let _sub_confined = confine_pointer(&client, &client.wl_surface_of(sub), None, "sub_confined");
    client.wait_logged("sub_confined", "Confined");
    client.wait_logged("confined", "Unconfined");
}

#[test]
fn a_confined_pointer_stays_inside_the_surface() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, w, h) = pila.geometry("game");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    let _confined = confine_pointer(&client, &client.surface(window), None, "confined");
    client.wait_logged("confined", "Confined");
    pila.move_by(1000.0, 1000.0);
    let state = pila.settle();
    let (px, py) = (
        state["pointer"]["x"].as_f64().unwrap(),
        state["pointer"]["y"].as_f64().unwrap(),
    );
    assert!(
        px < (x + w) as f64 && py < (y + h) as f64 && px >= x as f64 && py >= y as f64,
        "pointer at {px},{py} left {x},{y} {w}x{h}"
    );
}

/// A window confining the pointer shrinks away from under it (a game leaves
/// fullscreen with Alt+Enter): the next motion brings the pointer back
/// inside it, instead of leaving it free while the client thinks it's
/// confined.
#[test]
fn a_confined_pointer_left_outside_a_shrinking_window_comes_back_in() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    client.request(window, |t| t.set_fullscreen(None));
    pila.wait("fullscreen", |s| {
        geometry_in(s, "game") == (0, 0, 1280, 800)
    });
    pila.move_to(1200.0, 750.0);
    let _confined = confine_pointer(&client, &client.surface(window), None, "confined");
    client.wait_logged("confined", "Confined");
    client.request(window, |t| t.unset_fullscreen());
    let state = pila.wait("restored", |s| {
        window_in(s, "game").unwrap()["geometry"]["w"] == 400
    });
    let (x, y, w, h) = geometry_in(&state, "game");
    assert!(x + w < 1200 || y + h < 750, "still under the pointer");
    pila.move_by(5.0, 5.0);
    let state = pila.settle();
    let (px, py) = (
        state["pointer"]["x"].as_f64().unwrap(),
        state["pointer"]["y"].as_f64().unwrap(),
    );
    assert!(
        px < (x + w) as f64 && py < (y + h) as f64 && px >= x as f64 && py >= y as f64,
        "pointer at {px},{py} outside {x},{y} {w}x{h}"
    );
    assert!(!client.has_logged("confined", "Unconfined"));
}

/// Opening the overview or a modal panel (here the quit dialog) over a window
/// confining the pointer releases the constraint so the pointer isn't pulled
/// back into the hidden window's rectangle on every move.
#[test]
fn a_pointer_constraint_releases_for_the_overview_and_modal_panels() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, ..) = pila.geometry("game");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    let _confined = confine_pointer(&client, &client.surface(window), None, "confined");
    client.wait_logged("confined", "Confined");

    // Overview releases the constraint and lets the pointer leave the window.
    pila.combo("Super+w");
    pila.wait("overview open", |s| s["overview"]["open"] == true);
    client.wait_logged("confined", "Unconfined");
    pila.move_by(-500.0, -400.0);
    let state = pila.settle();
    let (px, py) = (
        state["pointer"]["x"].as_f64().unwrap(),
        state["pointer"]["y"].as_f64().unwrap(),
    );
    assert!(
        px < x as f64 && py < y as f64,
        "pointer at {px},{py} trapped inside {x},{y}"
    );
    pila.key("Escape");
    pila.wait("overview closed", |s| s["overview"]["open"] == false);

    // Moving back inside re-activates the persistent constraint.
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    client.wait("confined again", |s| {
        s.log
            .iter()
            .filter(|l| l.tag == "confined" && l.event.contains("Confined"))
            .count()
            >= 2
    });

    // A modal panel (quit dialog) also releases the constraint so the pointer
    // can reach its buttons outside the window.
    pila.combo("Super+Shift+e");
    pila.wait("quit dialog", |s| !s["quit_dialog"]["shown"].is_null());
    client.wait("unconfined again", |s| {
        s.log
            .iter()
            .filter(|l| l.tag == "confined" && l.event.contains("Unconfined"))
            .count()
            >= 2
    });
    pila.move_by(-500.0, -400.0);
    let state = pila.settle();
    let (px, py) = (
        state["pointer"]["x"].as_f64().unwrap(),
        state["pointer"]["y"].as_f64().unwrap(),
    );
    assert!(
        px < x as f64 && py < y as f64,
        "pointer at {px},{py} trapped inside {x},{y}"
    );
    pila.key("Escape");
    pila.wait("quit dialog closed", |s| {
        s["quit_dialog"]["shown"].is_null()
    });
}

/// A confined pointer that would leave goes as far as the edge, and slides
/// along it with what's left of the motion (a game scrolling at the screen's
/// edge): it doesn't stop short. Inside a region too.
#[test]
fn a_confined_pointer_reaches_the_edge_and_slides_along_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, w, h) = pila.geometry("game");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    let confined = confine_pointer(&client, &client.surface(window), None, "confined");
    client.wait_logged("confined", "Confined");
    let at = |pila: &mut TestPila| {
        let state = pila.settle();
        (
            state["pointer"]["x"].as_f64().unwrap(),
            state["pointer"]["y"].as_f64().unwrap(),
        )
    };
    let near = |(px, py): (f64, f64), (ex, ey): (i64, i64)| {
        (px - ex as f64).abs() <= 1.0 && (py - ey as f64).abs() <= 1.0
    };
    // Past the right edge, a little down: at the edge, and down.
    pila.move_by(1000.0, 30.0);
    let p = at(&mut pila);
    assert!(
        near(p, (x + w - 1, y + 130)),
        "{p:?}, window {x},{y} {w}x{h}"
    );
    // Past the bottom-right corner: in the corner.
    pila.move_by(1000.0, 1000.0);
    let p = at(&mut pila);
    assert!(
        near(p, (x + w - 1, y + h - 1)),
        "{p:?}, window {x},{y} {w}x{h}"
    );

    // A region (50,50 100x100): the same at its edges.
    confined.destroy();
    client.flush();
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    let compositor = client.lock().compositor.clone().unwrap();
    let region = compositor.create_region(&client.qh, "region".into());
    region.add(50, 50, 100, 100);
    let _confined = confine_pointer(&client, &client.surface(window), Some(&region), "region");
    client.wait_logged("region", "Confined");
    pila.move_by(-1000.0, 20.0);
    let p = at(&mut pila);
    assert!(near(p, (x + 50, y + 120)), "{p:?}, window {x},{y}");
}

/// A locked client draws its own cursor and may say where it is
/// (`set_cursor_position_hint`, applied on commit): Pila's pointer goes
/// there, so unlocking doesn't jump, but never outside the window.
#[test]
fn a_locked_pointer_follows_the_clients_hint_within_its_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, _, h) = pila.geometry("game");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    let locked = lock_pointer(&client, &client.surface(window), Lifetime::Persistent);
    client.wait_logged("locked", "Locked");
    let at = |s: &Value| (s["pointer"]["x"].as_f64(), s["pointer"]["y"].as_f64());
    locked.set_cursor_position_hint(50.0, 60.0);
    client.surface(window).commit();
    client.flush();
    pila.wait("the pointer at the hint", |s| {
        at(s) == (Some((x + 50) as f64), Some((y + 60) as f64))
    });
    // Past the window's edges: its last pixels.
    locked.set_cursor_position_hint(-20.0, 5000.0);
    client.surface(window).commit();
    client.flush();
    pila.wait("the pointer clamped to the window", |s| {
        at(s) == (Some(x as f64), Some((y + h - 1) as f64))
    });
}

/// A subsurface (a game's or a browser's drawing area inside its window)
/// can lock the pointer too: its hint is in its own coordinates, and is
/// kept within it.
#[test]
fn a_subsurface_locking_the_pointer_follows_its_hint_within_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, ..) = pila.geometry("game");
    let parent = client.surface(window);
    let (sub, _subsurface) =
        client.subsurface(&parent, "sub", (20, 30), (200, 150), [255, 255, 0, 0]);
    client.draw(window, None);
    client.roundtrip();
    pila.settle();
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    let surface = client.wl_surface_of(sub);
    let locked = lock_pointer(&client, &surface, Lifetime::Persistent);
    client.wait_logged("locked", "Locked");
    let at = |s: &Value| (s["pointer"]["x"].as_f64(), s["pointer"]["y"].as_f64());
    locked.set_cursor_position_hint(50.0, 60.0);
    surface.commit();
    client.flush();
    pila.wait("the pointer at the hint", |s| {
        at(s) == (Some((x + 20 + 50) as f64), Some((y + 30 + 60) as f64))
    });
    locked.set_cursor_position_hint(5000.0, -20.0);
    surface.commit();
    client.flush();
    pila.wait("the pointer clamped to the subsurface", |s| {
        at(s) == (Some((x + 20 + 199) as f64), Some((y + 30) as f64))
    });
}

/// A layer surface with the keyboard (a full-screen overlay, a game's
/// launcher) can lock the pointer too, and its cursor hint moves Pila's
/// pointer from the layer surface's own origin, kept on it.
#[test]
fn a_layer_surface_can_lock_the_pointer_and_hint_where_it_is() {
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::KeyboardInteractivity,
    };
    let mut pila = TestPila::start();
    let client = pila.client();
    let (overlay, _layer) = client.layer_surface(
        "overlay",
        &LayerSpec {
            layer: Layer::Overlay,
            keyboard: KeyboardInteractivity::Exclusive,
            size: (300, 200),
            ..LayerSpec::default()
        },
        [255, 0, 0, 255],
    );
    client.wait_surface_configured(overlay);
    let state = pila.wait("the overlay with the keyboard", |s| {
        s["keyboard_focus"] == "layer:overlay"
    });
    let geometry = |s: &Value| {
        s["layers"]
            .as_array()
            .and_then(|l| l.iter().find(|l| l["namespace"] == "overlay"))
            .map(|l| rect(&l["geometry"]))
    };
    let state = if geometry(&state).is_some_and(|g| g.2 > 0) {
        state
    } else {
        pila.wait("its size", |s| geometry(s).is_some_and(|g| g.2 > 0))
    };
    let (x, y, w, h) = geometry(&state).unwrap();
    assert_eq!((w, h), (300, 200));
    pila.move_to((x + 10) as f64, (y + 10) as f64);
    client.wait("pointer enter", |s| {
        s.pointer_name.as_deref() == Some("overlay")
    });

    let surface = client.wl_surface_of(overlay);
    let locked = lock_pointer(&client, &surface, Lifetime::Persistent);
    client.wait_logged("locked", "Locked");
    let at = |s: &Value| (s["pointer"]["x"].as_f64(), s["pointer"]["y"].as_f64());
    locked.set_cursor_position_hint(120.0, 80.0);
    surface.commit();
    client.flush();
    pila.wait("the pointer at the hint", |s| {
        at(s) == (Some((x + 120) as f64), Some((y + 80) as f64))
    });
    locked.set_cursor_position_hint(5000.0, -20.0);
    surface.commit();
    client.flush();
    pila.wait("the pointer kept on the overlay", |s| {
        at(s) == (Some((x + w - 1) as f64), Some(y as f64))
    });
}

#[test]
fn switching_to_an_empty_workspace_releases_a_locked_pointer() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, ..) = pila.geometry("game");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    let _locked = lock_pointer(&client, &client.surface(window), Lifetime::Persistent);
    client.wait_logged("locked", "Locked");
    pila.combo("Super+2");
    client.wait_logged("locked", "Unlocked");
    pila.move_by(100.0, 0.0);
    let state = pila.wait("the pointer moves", |s| {
        s["pointer"]["constrained"] == false
    });
    assert_eq!(state["pointer"]["x"].as_f64(), Some((x + 200) as f64));
}

#[test]
fn a_oneshot_lock_ends_when_released() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("game").size(400, 300).create();
    pila.wait_focus("game");
    let (x, y, ..) = pila.geometry("game");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    let _locked = lock_pointer(&client, &client.surface(window), Lifetime::Oneshot);
    client.wait_logged("locked", "Locked");
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "game").unwrap()["minimized"] == true
    });
    client.wait_logged("locked", "Unlocked");
    pila.combo("Super+Tab");
    pila.wait_focus("game");
    pila.move_by(1.0, 1.0);
    client.roundtrip();
    assert_eq!(
        client
            .logged("locked")
            .iter()
            .filter(|e| e.contains("Locked"))
            .count(),
        1,
        "a oneshot lock activated again"
    );
}

// --- Shortcuts inhibitor -----------------------------------------------------

#[test]
fn an_inhibitor_gets_the_bindings_keys_but_not_quit() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("vm").create();
    pila.wait_focus("vm");
    let manager: ZwpKeyboardShortcutsInhibitManagerV1 =
        client.bind("zwp_keyboard_shortcuts_inhibit_manager_v1", 1);
    let inhibitor = manager.inhibit_shortcuts(
        &client.surface(window),
        &client.seat(),
        &client.qh,
        "inhibitor".into(),
    );
    client.flush();
    client.wait_logged("inhibitor", "Active");
    pila.combo("Super+Shift+q");
    client.wait("q to reach the client", |s| {
        s.events.iter().any(|e| {
            *e == Ev::Key {
                key: 16,
                pressed: false,
            }
        })
    });
    assert!(!client.with_window(window, |w| w.close_requested));
    // Destroyed: bindings work again.
    inhibitor.destroy();
    client.flush();
    client.roundtrip();
    pila.combo("Super+Shift+q");
    client.wait("close request", |s| s.windows[window.0].close_requested);
}

#[test]
fn an_inhibitor_keeps_a_mod_tap_from_running() {
    let mut pila = TestPila::with_config("launcher = \"exec sleep 600\"\n");
    let client = pila.client();
    let window = client.window("vm").create();
    pila.wait_focus("vm");
    let manager: ZwpKeyboardShortcutsInhibitManagerV1 =
        client.bind("zwp_keyboard_shortcuts_inhibit_manager_v1", 1);
    let inhibitor = manager.inhibit_shortcuts(
        &client.surface(window),
        &client.seat(),
        &client.qh,
        "inhibitor".into(),
    );
    client.flush();
    client.wait_logged("inhibitor", "Active");
    pila.key("Super");
    assert_eq!(pila.state()["children"], 0);
    inhibitor.destroy();
    client.flush();
    client.roundtrip();
    pila.key("Super");
    assert_eq!(pila.state()["children"], 1);
}

/// Mod+click and Mod+drag are the client's too while it inhibits shortcuts
/// (a virtual machine gets Alt+click): no move or resize starts, and the
/// buttons reach it.
#[test]
fn an_inhibitor_gets_mod_clicks_and_no_move_or_resize_starts() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("vm").create();
    pila.wait_focus("vm");
    let manager: ZwpKeyboardShortcutsInhibitManagerV1 =
        client.bind("zwp_keyboard_shortcuts_inhibit_manager_v1", 1);
    let _inhibitor = manager.inhibit_shortcuts(
        &client.surface(window),
        &client.seat(),
        &client.qh,
        "inhibitor".into(),
    );
    client.flush();
    client.wait_logged("inhibitor", "Active");
    let (x, y, w, h) = geometry_in(&pila.state(), "vm");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    for button in ["left", "right"] {
        pila.press(button);
        pila.move_by(-30.0, 20.0);
        pila.stays("no move or resize", Duration::from_millis(100), |s| {
            !matches!(s["pointer"]["grab"].as_str(), Some("move" | "resize"))
        });
        pila.release(button);
        pila.move_by(30.0, -20.0);
    }
    pila.key_release("Super");
    pila.settle();
    client.roundtrip();
    assert_eq!(geometry_in(&pila.state(), "vm"), (x, y, w, h));
    assert_eq!(client.buttons().len(), 4, "{:?}", client.buttons());
}

#[test]
fn quit_still_works_with_an_inhibitor() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("vm").create();
    pila.wait_focus("vm");
    let manager: ZwpKeyboardShortcutsInhibitManagerV1 =
        client.bind("zwp_keyboard_shortcuts_inhibit_manager_v1", 1);
    let _inhibitor = manager.inhibit_shortcuts(
        &client.surface(window),
        &client.seat(),
        &client.qh,
        "inhibitor".into(),
    );
    client.flush();
    client.wait_logged("inhibitor", "Active");
    // Its dialog opens, and takes the keys from the inhibiting window.
    pila.combo("Super+Shift+e");
    pila.wait("the quit dialog", |s| {
        s["quit_dialog"]["shown"]["text"] == true
    });
    pila.key("Return");
    assert!(pila.wait_exit().success());
}

/// The way out of a window that inhibits shortcuts (a VM, a remote desktop):
/// `toggle-shortcuts-inhibit` (Mod+Escape) gets past the inhibitor, gives
/// Pila its keys back and, pressed again, gives them to the window again.
#[test]
fn toggle_shortcuts_inhibit_escapes_an_inhibitor_and_restores_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("vm").create();
    pila.wait_focus("vm");
    let manager: ZwpKeyboardShortcutsInhibitManagerV1 =
        client.bind("zwp_keyboard_shortcuts_inhibit_manager_v1", 1);
    let _inhibitor = manager.inhibit_shortcuts(
        &client.surface(window),
        &client.seat(),
        &client.qh,
        "inhibitor".into(),
    );
    client.flush();
    client.wait_logged("inhibitor", "Active");
    pila.wait("inhibited", |s| s["shortcuts_inhibited"] == true);
    pila.combo("Super+Escape");
    client.wait_logged("inhibitor", "Inactive");
    pila.wait("Pila's keys", |s| s["shortcuts_inhibited"] == false);
    pila.combo("Super+Shift+q");
    client.wait("close request", |s| s.windows[window.0].close_requested);
    pila.combo("Super+Escape");
    client.wait("the inhibitor active again", |s| {
        s.logged("inhibitor")
            .iter()
            .filter(|event| event.contains("Active"))
            .count()
            == 2
    });
    pila.wait("inhibited again", |s| s["shortcuts_inhibited"] == true);
}

#[test]
fn an_inhibitor_only_counts_while_its_surface_has_focus() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let vm = client.window("vm").create();
    pila.wait_focus("vm");
    let manager: ZwpKeyboardShortcutsInhibitManagerV1 =
        client.bind("zwp_keyboard_shortcuts_inhibit_manager_v1", 1);
    let _inhibitor = manager.inhibit_shortcuts(
        &client.surface(vm),
        &client.seat(),
        &client.qh,
        "inhibitor".into(),
    );
    client.flush();
    client.wait_logged("inhibitor", "Active");
    let other = client.window("other").create();
    pila.wait_focus("other");
    pila.combo("Super+Shift+q");
    client.wait("other asked to close", |s| {
        s.windows[other.0].close_requested
    });
}

// --- Drag and drop -------------------------------------------------------------

/// A client drags text from its window and drops it on another client's:
/// the target is offered it while the pointer is over it (told when it
/// leaves), gets the drop and reads the text.
#[test]
fn a_drag_reaches_another_window_follows_the_pointer_and_drops() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    let mut pila = TestPila::start();
    let source_client = pila.client();
    let source_window = source_client.window("source").size(400, 300).create();
    pila.wait_focus("source");
    let target_client = pila.client();
    target_client.window("target").size(400, 300).create();
    let state = pila.wait_focus("target");
    let _device = target_client.data_device("dnd");
    target_client.flush();

    // The target opens cascaded from the source: grab the source's visible corner.
    let (sx, sy, ..) = geometry_in(&state, "source");
    let (tx, ty, tw, th) = geometry_in(&state, "target");
    pila.move_to(sx as f64 + 8.0, sy as f64 + 8.0);
    pila.press("left");
    source_client.wait_pressed();
    let source = source_client.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    source_client.start_drag(&source, source_window, None);
    // Pila has the drag before the pointer moves: input and requests come
    // over separate sockets (tests/CLAUDE.md).
    source_client.roundtrip();

    // Pressing raised the source: the target shows past its far corner.
    pila.move_to((tx + tw - 8) as f64, (ty + th - 8) as f64);
    target_client.wait("the drag entering", |s| s.dnd_offer.is_some());
    let (offer, enter_serial) = target_client.lock().dnd_offer.clone().unwrap();
    offer.accept(enter_serial, Some("text/plain".into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    target_client.flush();
    // (Smithay never sends the source `wl_data_source.target`.)
    target_client.roundtrip();
    // Moving over it: the target follows where the drag is, in its own
    // coordinates, to show where it would drop.
    pila.move_by(-20.0, -15.0);
    target_client.wait_logged("dnd", &format!("x: {}.0, y: {}.0", tw - 28, th - 23));
    // Out over the source and back: the target is told the drag left, then
    // offered it again.
    pila.move_to(sx as f64 + 8.0, sy as f64 + 8.0);
    target_client.wait_logged("dnd", "Leave");
    target_client.lock().dnd_offer = None;
    pila.move_to((tx + tw - 28) as f64, (ty + th - 23) as f64);
    target_client.wait("the drag entering again", |s| s.dnd_offer.is_some());
    let (offer, enter_serial) = target_client.lock().dnd_offer.clone().unwrap();
    offer.accept(enter_serial, Some("text/plain".into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    target_client.flush();
    target_client.roundtrip();
    pila.release("left");
    target_client.wait_logged("dnd", "Drop");
    let text = target_client.receive(|fd| offer.receive("text/plain".into(), fd));
    assert_eq!(text, "dragged text");
}

/// A source window and a target window (with a data device tagged "dnd"),
/// the left button pressed on the source's visible corner and a drag
/// started from it with `source` (`Some(text)`: a source offering it as
/// text/plain; `None`: a drag within the app, with no source): the clients,
/// the target's geometry.
struct Dragging {
    pila: TestPila,
    source_client: Client,
    target_client: Client,
    target_window: common::client::Window,
    target: (i64, i64, i64, i64),
    /// Where the drag started, on the source.
    start: (f64, f64),
}

fn dragging(source: Option<&str>) -> Dragging {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    let mut pila = TestPila::start();
    let source_client = pila.client();
    let source_window = source_client.window("source").size(400, 300).create();
    pila.wait_focus("source");
    let target_client = pila.client();
    let target_window = target_client.window("target").size(400, 300).create();
    let state = pila.wait_focus("target");
    let _device = target_client.data_device("dnd");
    target_client.flush();
    let (sx, sy, ..) = geometry_in(&state, "source");
    let target = geometry_in(&state, "target");
    pila.move_to(sx as f64 + 8.0, sy as f64 + 8.0);
    pila.press("left");
    source_client.wait_pressed();
    let data_source = source.map(|text| {
        let data_source = source_client.data_source("drag", text);
        data_source.set_actions(DndAction::Copy);
        data_source
    });
    let device = source_client.data_device("src");
    let serial = source_client.last_serial();
    device.start_drag(
        data_source.as_ref(),
        &source_client.surface(source_window),
        None,
        serial,
    );
    source_client.flush();
    source_client.roundtrip();
    pila.wait("the drag's grab", |s| s["pointer"]["grabbed"] == true);
    Dragging {
        pila,
        source_client,
        target_client,
        target_window,
        target,
        start: (sx as f64 + 8.0, sy as f64 + 8.0),
    }
}

/// After a drag ended: no grab, and a click on the target reaches it.
fn clicks_reach_the_target(
    pila: &mut TestPila,
    target_client: &Client,
    target: (i64, i64, i64, i64),
) {
    pila.wait("the drag over", |s| s["pointer"]["grabbed"] == false);
    let (tx, ty, tw, th) = target;
    pila.move_to((tx + tw - 8) as f64, (ty + th - 8) as f64);
    let releases = |s: &common::client::Shared| {
        s.events
            .iter()
            .filter(|e| matches!(e, Ev::Button { pressed: false, .. }))
            .count()
    };
    let before = releases(&target_client.lock());
    pila.click("left");
    target_client.wait("the click", |s| releases(s) > before);
}

/// A drag with no source (within the app, as the protocol allows) is
/// offered to no other app, and ends with the release.
#[test]
fn a_drag_with_no_source_stays_within_its_app_and_ends() {
    let Dragging {
        mut pila,
        source_client: _source_client,
        target_client,
        target,
        ..
    } = dragging(None);
    let (tx, ty, tw, th) = target;
    pila.move_to((tx + tw - 8) as f64, (ty + th - 8) as f64);
    pila.move_by(-5.0, -5.0);
    pila.release("left");
    clicks_reach_the_target(&mut pila, &target_client, target);
    target_client.roundtrip();
    assert!(
        !target_client.has_logged("dnd", "Enter"),
        "offered to another app: {:?}",
        target_client.logged("dnd")
    );
}

/// The source's app dying mid-drag: the target hears the drag leave, and
/// the drag's grab is over.
#[test]
fn a_drag_whose_source_app_dies_ends() {
    let Dragging {
        mut pila,
        mut source_client,
        target_client,
        target,
        ..
    } = dragging(Some("dragged text"));
    let (tx, ty, tw, th) = target;
    pila.move_to((tx + tw - 8) as f64, (ty + th - 8) as f64);
    target_client.wait("the drag entering", |s| s.dnd_offer.is_some());
    source_client.disconnect();
    target_client.wait_logged("dnd", "Leave");
    pila.release("left");
    clicks_reach_the_target(&mut pila, &target_client, target);
}

/// The target's app dying under the drag: the drop is on nothing, the
/// source hears it cancelled, and clicks reach windows again.
#[test]
fn a_drag_whose_target_app_dies_under_it_is_cancelled() {
    let Dragging {
        mut pila,
        source_client,
        mut target_client,
        target,
        start,
        ..
    } = dragging(Some("dragged text"));
    let (tx, ty, tw, th) = target;
    pila.move_to((tx + tw - 8) as f64, (ty + th - 8) as f64);
    target_client.wait("the drag entering", |s| s.dnd_offer.is_some());
    target_client.disconnect();
    pila.wait("the target gone", |s| window_in(s, "target").is_none());
    pila.release("left");
    source_client.wait_logged("drag", "Cancelled");
    pila.wait("the drag over", |s| s["pointer"]["grabbed"] == false);
    // A click reaches the source again.
    pila.move_to(start.0, start.1);
    let releases = |s: &common::client::Shared| {
        s.events
            .iter()
            .filter(|e| matches!(e, Ev::Button { pressed: false, .. }))
            .count()
    };
    let before = releases(&source_client.lock());
    pila.click("left");
    source_client.wait("the click", |s| releases(s) > before);
}

/// An offer the drag left is void: the source hears no action chosen any
/// more, and the target reading the old offer gets nothing. An offer
/// dropped on and destroyed unfinished cancels the drag for the source.
#[test]
fn an_offer_the_drag_left_is_void_and_one_dropped_unfinished_cancels() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    let Dragging {
        mut pila,
        source_client,
        target_client,
        target,
        start,
        ..
    } = dragging(Some("dragged text"));
    let (tx, ty, tw, th) = target;
    // The source's last `action` event.
    let last_action = |s: &common::client::Shared| {
        s.log
            .iter()
            .rev()
            .find(|l| l.tag == "drag" && l.event.starts_with("Action"))
            .map(|l| l.event.clone())
    };
    pila.move_to((tx + tw - 8) as f64, (ty + th - 8) as f64);
    target_client.wait("the drag entering", |s| s.dnd_offer.is_some());
    let (offer, enter_serial) = target_client.lock().dnd_offer.clone().unwrap();
    offer.accept(enter_serial, Some("text/plain".into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    target_client.flush();
    target_client.roundtrip();
    source_client.wait("copy chosen", |s| {
        last_action(s).is_some_and(|a| a.contains("Copy"))
    });
    // Off the target: the source is told nothing would be done.
    pila.move_to(start.0, start.1);
    target_client.wait_logged("dnd", "Leave");
    source_client.wait("no action now", |s| {
        last_action(s).is_some_and(|a| !a.contains("Copy"))
    });
    let text = target_client.receive(|fd| offer.receive("text/plain".into(), fd));
    assert_eq!(text, "", "the offer the drag left still gave its data");

    target_client.lock().dnd_offer = None;
    pila.move_to((tx + tw - 8) as f64, (ty + th - 8) as f64);
    target_client.wait("the drag entering again", |s| s.dnd_offer.is_some());
    let (offer, enter_serial) = target_client.lock().dnd_offer.clone().unwrap();
    offer.accept(enter_serial, Some("text/plain".into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    target_client.flush();
    target_client.roundtrip();
    pila.release("left");
    target_client.wait_logged("dnd", "Drop");
    offer.destroy();
    target_client.flush();
    source_client.wait_logged("drag", "Cancelled");
}

/// Dropped on a subsurface of the target (a video over a page, a canvas):
/// the target gets the drop and the data.
#[test]
fn a_drop_on_a_subsurface_reaches_its_window() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    let Dragging {
        mut pila,
        source_client: _source_client,
        target_client,
        target_window,
        target,
        start,
    } = dragging(Some("dragged text"));
    let (tx, ty, ..) = target;
    // The source, raised by the press, covers the target but past its far
    // corner (400x300, from 8 px into it): the subsurface goes there.
    let (sx, sy) = (start.0 as i64 - 8, start.1 as i64 - 8);
    let at = ((sx + 404 - tx) as i32, (sy + 304 - ty) as i32);
    let parent = target_client.surface(target_window);
    let (sub, _subsurface) =
        target_client.subsurface(&parent, "sub", at, (20, 20), [255, 0, 255, 0]);
    let sub_id = format!(
        "wl_surface@{}",
        wayland_client::Proxy::id(&target_client.wl_surface_of(sub)).protocol_id()
    );
    parent.commit();
    target_client.flush();
    target_client.roundtrip();
    pila.settle();
    pila.move_to(
        (tx + at.0 as i64 + 10) as f64,
        (ty + at.1 as i64 + 10) as f64,
    );
    target_client.wait("the drag entering", |s| s.dnd_offer.is_some());
    assert!(
        target_client.has_logged("dnd", &sub_id),
        "not entered on the subsurface ({sub_id}): {:?}",
        target_client.logged("dnd")
    );
    let (offer, serial) = target_client.lock().dnd_offer.clone().unwrap();
    offer.accept(serial, Some("text/plain".into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    target_client.flush();
    target_client.roundtrip();
    pila.move_by(-2.0, -2.0);
    pila.release("left");
    target_client.wait_logged("dnd", "Drop");
    let text = target_client.receive(|fd| offer.receive("text/plain".into(), fd));
    assert_eq!(text, "dragged text");
}

/// A client that stops reading for a while (stalled, or busy) while events
/// pile up for it, as a fast mouse's motions do, keeps its connection: what
/// it hasn't read waits for it, up to a megabyte, rather than libwayland's
/// default 4 KiB past what the socket holds.
#[test]
fn a_client_that_stops_reading_a_while_keeps_its_connection() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    let state = pila.wait_focus("a");
    let (x, y, ..) = geometry_in(&state, "a");
    pila.move_to(x as f64 + 10.0, y as f64 + 10.0);
    pila.settle();
    client.roundtrip();
    {
        // Its thread waits for this lock before reading again.
        let _stalled = client.lock();
        // A motion and a frame, 28 bytes each time: some 420 KB, past the
        // socket's own room (some 200 KB) and well within a megabyte.
        for i in 0..15_000 {
            let dx = (i % 200) as f64;
            pila.move_to(x as f64 + 10.0 + dx, y as f64 + 10.0);
        }
        pila.settle();
    }
    client.roundtrip();
    assert!(client.lock().error.is_none(), "{:?}", client.lock().error);
    // And it gets what comes after.
    client.clear_events();
    pila.move_to(x as f64 + 20.0, y as f64 + 20.0);
    client.wait("a motion after", |s| {
        s.events.iter().any(|e| matches!(e, Ev::Motion { .. }))
    });
}

/// A move asked for with the serial of the press that started a drag (as
/// GTK can, a header bar's drag turning into a move) doesn't take the drag
/// over: the window stays where it is while the drag goes on.
#[test]
fn a_move_with_a_drags_serial_leaves_the_window_in_place() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("source").size(400, 300).create();
    let state = pila.wait_focus("source");
    let (x, y, ..) = geometry_in(&state, "source");
    pila.move_to(x as f64 + 50.0, y as f64 + 50.0);
    pila.press("left");
    client.wait_pressed();
    let source = client.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    // The move asked for with the drag's own serial.
    let serial = client.last_serial();
    client.start_drag(&source, window, None);
    client.toplevel(window)._move(&client.seat(), serial);
    client.flush();
    client.roundtrip();

    pila.move_by(120.0, 80.0);
    pila.stays("the window in place", Duration::from_millis(300), |state| {
        geometry_in(state, "source").0 == x
    });
    pila.release("left");
    let state = pila.settle();
    assert_eq!(geometry_in(&state, "source").0, x, "{state}");
}

/// A drop nobody accepted cancels the drag: the source hears it, the window
/// under the pointer gets no drop, and clicks reach windows again.
#[test]
fn a_drop_nobody_accepts_is_cancelled_and_clicks_work_again() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    let mut pila = TestPila::start();
    let source_client = pila.client();
    let source_window = source_client.window("source").size(400, 300).create();
    pila.wait_focus("source");
    let target_client = pila.client();
    target_client.window("target").size(400, 300).create();
    let state = pila.wait_focus("target");
    let _device = target_client.data_device("dnd");
    target_client.flush();

    let (sx, sy, ..) = geometry_in(&state, "source");
    let (tx, ty, tw, th) = geometry_in(&state, "target");
    pila.move_to(sx as f64 + 8.0, sy as f64 + 8.0);
    pila.press("left");
    source_client.wait_pressed();
    let source = source_client.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    source_client.start_drag(&source, source_window, None);
    // Pila has the drag before the pointer moves: input and requests come
    // over separate sockets (tests/CLAUDE.md).
    source_client.roundtrip();

    // Over the target, which never accepts.
    let (fx, fy) = ((tx + tw - 8) as f64, (ty + th - 8) as f64);
    pila.move_to(fx, fy);
    target_client.wait("the drag entering", |s| s.dnd_offer.is_some());
    pila.release("left");
    source_client.wait_logged("drag", "Cancelled");
    target_client.roundtrip();
    assert!(
        !target_client.has_logged("dnd", "Drop"),
        "a drop: {:?}",
        target_client.logged("dnd")
    );

    // The drag's grab is over: a click goes to the target again.
    pila.click("left");
    target_client.wait("the click", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
}

/// A drag's icon follows the pointer while it lasts, over the windows, and
/// goes with the drop.
/// A drag that ends some other way than a release (here the session locked
/// in the middle of it) is cancelled: the source hears it and its icon is
/// gone once the screen is back.
#[test]
fn locking_cancels_a_drag_and_takes_its_icon_away() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    const ICON: [u8; 4] = [255, 255, 0, 255]; // magenta
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("source").size(400, 300).create();
    let state = pila.wait_focus("source");
    let (x, y, ..) = geometry_in(&state, "source");
    pila.move_to(x as f64 + 50.0, y as f64 + 50.0);
    pila.press("left");
    client.wait_pressed();
    let source = client.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    let icon = client.painted_surface(ICON, (20, 20));
    client.start_drag(&source, window, Some(&icon));
    // Pila has the drag before the pointer moves: input and requests come
    // over separate sockets (tests/CLAUDE.md).
    client.roundtrip();
    pila.move_to(x as f64 + 150.0, y as f64 + 120.0);
    client.roundtrip();
    pila.settle();
    assert_eq!(
        pila.pixel(x as f64 + 160.0, y as f64 + 130.0),
        [255, 0, 255, 255]
    );

    let locker = pila.client();
    let lock = locker.lock_session();
    let _surface = locker.lock_surface(&lock, "HEADLESS-1", [255, 10, 20, 30]);
    locker.wait_logged("lock", "Locked");
    client.wait_logged("drag", "Cancelled");
    lock.unlock_and_destroy();
    locker.flush();
    pila.wait("unlocked", |s| s["locked"] == false);
    pila.release("left");
    pila.settle();
    assert_ne!(
        pila.pixel(x as f64 + 160.0, y as f64 + 130.0),
        [255, 0, 255, 255],
        "the drag's icon stayed on screen"
    );
}

#[test]
fn a_drag_shows_its_icon_under_the_pointer() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    const ICON: [u8; 4] = [255, 255, 0, 255]; // magenta
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("source").size(400, 300).create();
    let state = pila.wait_focus("source");
    let (x, y, ..) = geometry_in(&state, "source");
    pila.move_to(x as f64 + 50.0, y as f64 + 50.0);
    pila.press("left");
    client.wait_pressed();
    let source = client.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    let icon = client.painted_surface(ICON, (20, 20));
    client.start_drag(&source, window, Some(&icon));
    // Pila has the drag before the pointer moves: input and requests come
    // over separate sockets (tests/CLAUDE.md).
    client.roundtrip();

    pila.move_to(x as f64 + 150.0, y as f64 + 120.0);
    client.roundtrip();
    pila.settle();
    // Its top-left at the pointer.
    assert_eq!(
        pila.pixel(x as f64 + 160.0, y as f64 + 130.0),
        [255, 0, 255, 255]
    );
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
    pila.settle();
    assert_ne!(
        pila.pixel(x as f64 + 160.0, y as f64 + 130.0),
        [255, 0, 255, 255]
    );
}

/// A drag's icon reaching onto the next output is drawn there too as the
/// pointer moves and the icon changes, and leaves it when the pointer goes
/// away.
#[test]
fn a_drags_icon_shows_on_every_output_it_reaches() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    const ICON: [u8; 4] = [255, 255, 0, 255];
    const CHANGED: [u8; 4] = [255, 0, 255, 0];
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    pila.move_to(300.0, 300.0);
    let client = pila.client();
    let window = client.window("source").size(400, 300).create();
    let state = pila.wait_focus("source");
    let (x, y, ..) = geometry_in(&state, "source");
    pila.move_to(x as f64 + 50.0, y as f64 + 50.0);
    pila.press("left");
    client.wait_pressed();
    let source = client.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    let icon = client.painted_surface(ICON, (100, 100));
    client.start_drag(&source, window, Some(&icon));
    client.roundtrip();
    pila.settle();
    let desktop = pila.pixel(1300.0, 420.0);

    // The pointer stays on A; the icon goes 60 pixels into B.
    pila.move_to(1240.0, 400.0);
    pila.wait_pixel(1300.0, 420.0, rgba(ICON));
    let shm = client.lock().shm.clone().unwrap();
    common::client::paint(&shm, &client.qh, &icon, CHANGED, (100, 100));
    client.flush();
    pila.wait_pixel(1300.0, 420.0, rgba(CHANGED));
    pila.move_to(1000.0, 400.0);
    pila.wait_pixel(1300.0, 420.0, desktop);
    pila.release("left");
    client.wait_logged("drag", "Cancelled");
}

// --- Virtual keyboard ----------------------------------------------------------

#[test]
fn a_virtual_keyboard_types_into_the_focused_window() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &keymap_of(&app));
    keyboard.key(1, 16, 1);
    keyboard.key(2, 16, 0);
    typist.flush();
    app.wait("q from the virtual keyboard", |s| {
        s.events.iter().any(|e| {
            *e == Ev::Key {
                key: 16,
                pressed: false,
            }
        })
    });
}

/// While one of Pila's modal panels is shown, a virtual keyboard can't hold
/// modifiers down for the user's keys: the quit dialog's Escape still
/// cancels it, as a plain Escape, with Ctrl set by another program.
#[test]
fn a_virtual_keyboards_modifiers_dont_reach_a_modal_panel() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &keymap_of(&app));
    typist.roundtrip();
    pila.combo("Super+Shift+e");
    pila.wait("the quit dialog", |s| {
        s["quit_dialog"]["shown"]["text"] == true
    });
    // Ctrl (mask 4) held, from now on.
    keyboard.modifiers(4, 0, 0, 0);
    typist.flush();
    typist.roundtrip();
    pila.settle();
    pila.key("Escape");
    pila.wait("the dialog closed", |s| s["quit_dialog"]["shown"].is_null());
    assert!(pila.alive());
}

/// A virtual keyboard is a keyboard: an on-screen one can use pila's
/// bindings, and its keys that make one never reach the client.
#[test]
fn a_virtual_keyboard_runs_bindings() {
    let mut pila = TestPila::start();
    let app = pila.client();
    let window = app.window("editor").create();
    pila.wait_focus("editor");
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &keymap_of(&app));
    // Super (125) + Shift (42) + q (16): Mod+Shift+Q, close.
    for (time, key, state) in [
        (1, 125, 1),
        (2, 42, 1),
        (3, 16, 1),
        (4, 16, 0),
        (5, 42, 0),
        (6, 125, 0),
    ] {
        keyboard.key(time, key, state);
    }
    typist.flush();
    app.wait("the close request", |s| s.windows[window.0].close_requested);
    assert!(!app.saw_key(16, true));
}

/// A virtual keyboard's modifiers (`wtype -M ctrl`, an on-screen keyboard's
/// Shift latched) are the keyboard's: the focused app is told, and a key
/// typed with them makes the binding they make.
#[test]
fn a_virtual_keyboards_modifiers_reach_the_app_and_bindings() {
    // In xkb's masks of the US keymap: Shift 1, Control 4, Mod4 (Super) 64.
    const SHIFT: u32 = 1;
    const CONTROL: u32 = 4;
    const SUPER: u32 = 64;
    let mut pila = TestPila::start();
    let app = pila.client();
    let window = app.window("editor").create();
    pila.wait_focus("editor");
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &keymap_of(&app));

    keyboard.modifiers(CONTROL, 0, 0, 0);
    typist.flush();
    app.wait("Control held", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Modifiers { depressed, .. } if *depressed == CONTROL))
    });
    keyboard.modifiers(0, 0, 0, 0);
    typist.flush();
    app.wait("Control released", |s| {
        matches!(
            s.events
                .iter()
                .rev()
                .find(|e| matches!(e, Ev::Modifiers { .. })),
            Some(Ev::Modifiers { depressed: 0, .. })
        )
    });

    // Super and Shift as modifiers, then q: Mod+Shift+Q, close.
    keyboard.modifiers(SUPER | SHIFT, 0, 0, 0);
    keyboard.key(1, 16, 1);
    keyboard.key(2, 16, 0);
    keyboard.modifiers(0, 0, 0, 0);
    typist.flush();
    app.wait("the close request", |s| s.windows[window.0].close_requested);
    assert!(!app.saw_key(16, true));
}

/// A virtual keyboard on the seat's keymap that holds a modifier with
/// `modifiers` (`wtype -M ctrl`) and goes away (destroyed, or its program
/// killed) lets go of it: Control doesn't stay held for every key after.
/// One the user held before isn't let go.
#[test]
fn a_virtual_keyboard_going_away_lets_go_of_its_modifiers() {
    const SHIFT: u32 = 1;
    const CONTROL: u32 = 4;
    let last_depressed = |s: &common::client::Shared| {
        s.events.iter().rev().find_map(|e| match e {
            Ev::Modifiers { depressed, .. } => Some(*depressed),
            _ => None,
        })
    };
    for killed in [false, true] {
        let mut pila = TestPila::start();
        let app = pila.client();
        app.window("editor").create();
        pila.wait_focus("editor");
        pila.key_press("Shift_L");
        app.wait("Shift held", |s| last_depressed(s) == Some(SHIFT));
        let mut typist = pila.client();
        let keyboard = virtual_keyboard(&typist, &keymap_of(&app));
        keyboard.modifiers(SHIFT | CONTROL, 0, 0, 0);
        typist.flush();
        app.wait("Control held", |s| {
            last_depressed(s) == Some(SHIFT | CONTROL)
        });
        if killed {
            typist.disconnect();
        } else {
            keyboard.destroy();
            typist.flush();
        }
        app.wait("Control let go, Shift still held", |s| {
            last_depressed(s) == Some(SHIFT)
        });
        pila.key_release("Shift_L");
        app.wait("Shift let go", |s| last_depressed(s) == Some(0));
    }
}

/// Typing on a virtual keyboard (an on-screen one) is the user being active.
#[test]
fn a_virtual_keyboard_counts_as_activity() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let notifier: ExtIdleNotifierV1 = app.bind("ext_idle_notifier_v1", 1);
    let _n = notifier.get_idle_notification(100, &app.seat(), &app.qh, "idle".into());
    app.flush();
    app.wait_logged("idle", "Idled");
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &keymap_of(&app));
    keyboard.key(1, 16, 1);
    keyboard.key(2, 16, 0);
    typist.flush();
    app.wait_logged("idle", "Resumed");
}

/// A key the user holds stays held when a virtual keyboard (an input method
/// passing keys through) presses and releases the same key.
#[test]
fn a_virtual_release_doesnt_release_a_held_key() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let keymap = keymap_of(&app);
    pila.key_press("a");
    app.wait("a pressed", |s| {
        s.events.iter().any(|e| {
            *e == Ev::Key {
                key: 30,
                pressed: true,
            }
        })
    });
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &keymap);
    keyboard.key(1, 30, 1);
    keyboard.key(2, 30, 0);
    typist.roundtrip();
    app.roundtrip();
    assert!(!app.saw_key(30, false), "released while held");
    pila.key_release("a");
    app.wait("a released", |s| {
        s.events.iter().any(|e| {
            *e == Ev::Key {
                key: 30,
                pressed: false,
            }
        })
    });
}

/// `keymap` with its keycodes section renamed, so a client can tell it apart.
fn marked(keymap: &(u32, String)) -> (u32, String) {
    let (head, tail) = keymap
        .1
        .split_once("xkb_keycodes")
        .expect("a keycodes section");
    let tail = tail.replacen('"', "\"pilavk", 1);
    (keymap.0, format!("{head}xkb_keycodes{tail}"))
}

fn has_marked_keymap(s: &common::client::Shared) -> bool {
    s.keymap.as_ref().is_some_and(|(_, k)| k.contains("pilavk"))
}

/// When the virtual keyboard goes (wtype exits), so does its keymap.
#[test]
fn removing_a_virtual_keyboard_restores_the_keymap() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &marked(&keymap_of(&app)));
    keyboard.key(1, 16, 1);
    keyboard.key(2, 16, 0);
    typist.flush();
    app.wait("the virtual keyboard's keymap", has_marked_keymap);
    keyboard.destroy();
    typist.flush();
    app.wait("the configured keymap back", |s| {
        s.keymap.is_some() && !has_marked_keymap(s)
    });
}

/// A keyboard layout xkbcommon doesn't know, saved while a virtual
/// keyboard's keymap is in place: the keymap kept is the user's, not the
/// virtual keyboard's.
#[test]
fn a_bad_layout_saved_under_a_virtual_keymap_keeps_the_configured_one() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &marked(&keymap_of(&app)));
    keyboard.key(1, 16, 1);
    keyboard.key(2, 16, 0);
    typist.flush();
    app.wait("the virtual keyboard's keymap", has_marked_keymap);
    pila.write_config("[keyboard]\nlayout = \"nosuchlayout\"\n");
    pila.wait_log("invalid keyboard config");
    pila.key("a");
    app.wait("the configured keymap back", |s| {
        s.keymap.is_some() && !has_marked_keymap(s)
    });
}

/// Swapping keymaps resets xkb's state; the user's layout and Num Lock
/// survive a virtual keyboard's turn.
#[test]
fn a_virtual_keyboard_keeps_the_layout_and_locks() {
    let mut pila = TestPila::start_with(Options {
        config: "[keyboard]\nlayout = \"us,de\"\noptions = \"grp:caps_toggle\"\n".into(),
        ..Options::default()
    });
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let keymap = keymap_of(&app);
    pila.key("code:66"); // Caps Lock: the next layout here
    pila.key("Num_Lock");
    let num_lock = 16; // Mod2
    let is_users =
        |e: &Ev| matches!(e, Ev::Modifiers { locked, group: 1, .. } if locked & num_lock != 0);
    app.wait("layout 2 and Num Lock", |s| {
        s.events.last().is_some_and(is_users)
    });

    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &marked(&keymap));
    keyboard.key(1, 16, 1);
    keyboard.key(2, 16, 0);
    typist.flush();
    app.wait("the virtual keyboard's keymap", has_marked_keymap);
    app.clear_events();
    pila.key("a");
    app.wait("the configured keymap back", |s| {
        s.keymap.is_some() && !has_marked_keymap(s)
    });
    app.wait("layout 2 and Num Lock again", |s| {
        s.events
            .iter()
            .rfind(|e| matches!(e, Ev::Modifiers { .. }))
            .is_some_and(is_users)
    });
}

/// While a virtual keyboard's keymap is in place, `pila msg keyboard` still
/// tells the physical keyboard's layouts, and a switch changes the one it
/// comes back to.
#[test]
fn a_virtual_keyboard_doesnt_change_the_layouts_told() {
    let mut pila = TestPila::start_with(Options {
        config: "[keyboard]\nlayout = \"us,de\"\n".into(),
        ..Options::default()
    });
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let keymap = keymap_of(&app);
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &marked(&keymap));
    keyboard.key(1, 16, 1);
    keyboard.key(2, 16, 0);
    typist.flush();
    app.wait("the virtual keyboard's keymap", has_marked_keymap);
    let msg = |args: &[&str]| {
        let out = pila.msg(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap_or(Value::Null)
    };
    let layouts = msg(&["--json", "keyboard"])["layouts"].clone();
    assert_eq!(layouts[0]["name"], "English (US)", "{layouts}");
    assert_eq!(layouts[1]["name"], "German", "{layouts}");
    assert_eq!(layouts[0]["active"], true, "{layouts}");
    msg(&["action", "switch-layout", "next"]);
    assert_eq!(msg(&["--json", "keyboard"])["layouts"][1]["active"], true);
    app.clear_events();
    pila.key("a");
    app.wait("the configured keymap back, in German", |s| {
        s.keymap.is_some()
            && !has_marked_keymap(s)
            && s.events
                .iter()
                .rfind(|e| matches!(e, Ev::Modifiers { .. }))
                .is_some_and(|e| matches!(e, Ev::Modifiers { group: 1, .. }))
    });
}

/// Keys from a virtual keyboard are read with its own keymap, which the
/// focused client gets while it types; the next physical key brings the
/// configured keymap back.
#[test]
fn a_virtual_keyboards_keymap_lasts_until_a_physical_key() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let typist = pila.client();
    let keyboard = virtual_keyboard(&typist, &marked(&keymap_of(&app)));
    keyboard.key(1, 16, 1);
    keyboard.key(2, 16, 0);
    typist.flush();
    app.wait("the virtual keyboard's keymap", has_marked_keymap);
    pila.key("a");
    app.wait("the configured keymap back", |s| {
        s.keymap.is_some() && !has_marked_keymap(s)
    });
}

// --- Activation ----------------------------------------------------------------

#[test]
fn a_focused_client_can_activate_another_window() {
    let mut pila = TestPila::start();
    let other = pila.client();
    let target = other.window("target").create();
    pila.wait_focus("target");
    let client = pila.client();
    client.window("launcher").create();
    pila.wait_focus("launcher");
    // A key press gives it a fresh serial.
    pila.key("a");
    client.wait("the key", |s| {
        s.events.iter().any(|e| {
            *e == Ev::Key {
                key: 30,
                pressed: false,
            }
        })
    });
    let activation: XdgActivationV1 = client.bind("xdg_activation_v1", 1);
    let token = activation.get_activation_token(&client.qh, "token".into());
    token.set_serial(client.last_serial(), &client.seat());
    token.commit();
    client.flush();
    client.wait_logged("token", "Done");
    let text = client.logged("token")[0].clone();
    let token_string = text.split('"').nth(1).expect("a token string").to_string();
    // The other client activates its window with it.
    let other_activation: XdgActivationV1 = other.bind("xdg_activation_v1", 1);
    other_activation.activate(token_string, &other.surface(target));
    other.flush();
    pila.wait_focus("target");
}

/// A program Pila starts gets an activation token in XDG_ACTIVATION_TOKEN
/// (and DESKTOP_STARTUP_ID, which older toolkits read): an app already
/// running that it hands the launch to (a single-instance app) brings its
/// window to the front with it.
#[test]
fn a_started_program_gets_an_activation_token() {
    let mut pila = TestPila::with_config(
        "[bindings]\n\"Mod+x\" = \"spawn printf '%s %s' \\\"$XDG_ACTIVATION_TOKEN\\\" \\\"$DESKTOP_STARTUP_ID\\\" > $XDG_RUNTIME_DIR/token\"\n",
    );
    let app = pila.client();
    let window = app.window("app").create();
    pila.wait_focus("app");
    let other = pila.client();
    other.window("other").create();
    pila.wait_focus("other");
    pila.combo("Super+x");
    let file = pila.wait_file("token");
    let (token, startup_id) = file.split_once(' ').expect("two values");
    assert!(!token.is_empty(), "no XDG_ACTIVATION_TOKEN");
    assert_eq!(token, startup_id);
    let activation: XdgActivationV1 = app.bind("xdg_activation_v1", 1);
    activation.activate(token.to_string(), &app.surface(window));
    app.flush();
    pila.wait_focus("app");
}

/// A token a client got: `serial` of its `seat`, the string once done.
fn token_for(client: &Client, serial: u32) -> String {
    let activation: XdgActivationV1 = client.bind("xdg_activation_v1", 1);
    let token = activation.get_activation_token(&client.qh, "token".into());
    token.set_serial(serial, &client.seat());
    token.commit();
    client.flush();
    client.wait_logged("token", "Done");
    let text = client.logged("token").last().unwrap().clone();
    text.split('"').nth(1).expect("a token string").to_string()
}

/// A notification takes no keyboard, but clicking it is user input: its
/// client may pass the click on as an activation token (open the app).
#[test]
fn a_clicked_notification_can_activate_a_window() {
    use common::protocols::LayerSpec;
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
    };
    let mut pila = TestPila::start();
    let app = pila.client();
    let target = app.window("target").size(300, 200).create();
    pila.wait_window("target");
    let editor = pila.client();
    editor.window("editor").size(300, 200).create();
    pila.wait_focus("editor");
    let notifier = pila.client();
    let spec = LayerSpec {
        layer: Layer::Top,
        anchor: Anchor::Top | Anchor::Right,
        size: (200, 60),
        ..LayerSpec::default()
    };
    let (note, _) = notifier.layer_surface("notification", &spec, [255, 0, 0, 255]);
    notifier.wait_surface_configured(note);
    // Drawn, not only listed: a layer surface is mapped as it's created,
    // and takes no click before its first buffer.
    pila.wait_pixel(1180.0, 30.0, [0, 0, 255, 255]);
    pila.move_to(1180.0, 30.0);
    pila.click("left");
    notifier.wait("the click", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
    let token = token_for(&notifier, notifier.last_serial());
    let activation: XdgActivationV1 = app.bind("xdg_activation_v1", 1);
    activation.activate(token, &app.surface(target));
    app.flush();
    pila.wait_focus("target");
}

/// The pointer's serial only counts for the client under the pointer: one
/// whose surface it left can't use it to take the focus.
#[test]
fn a_pointer_serial_of_another_surface_doesnt_activate() {
    let mut pila = TestPila::start();
    let thief = pila.client();
    let window = thief.window("thief").size(300, 200).create();
    let state = pila.wait_focus("thief");
    let (x, y, ..) = geometry_in(&state, "thief");
    pila.move_to(x as f64 + 20.0, y as f64 + 20.0);
    pila.click("left");
    thief.wait("the click", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
    let serial = thief.last_serial();
    let owner = pila.client();
    owner.window("owner").size(300, 200).create();
    pila.wait_focus("owner");
    pila.move_to(5.0, 790.0); // the desktop: nobody's surface
    let token = token_for(&thief, serial);
    let activation: XdgActivationV1 = thief.bind("xdg_activation_v1", 1);
    activation.activate(token, &thief.surface(window));
    thief.flush();
    pila.stays("owner keeps focus", Duration::from_millis(200), |s| {
        s["focused"] == "owner"
    });
}

/// The pointer only resting on a window isn't the user asking for it: the
/// serial of its enter can't activate it, or an app could take the keyboard
/// (and what's typed next) whenever the pointer passes over it.
#[test]
fn hovering_a_window_doesnt_let_it_take_the_focus() {
    let mut pila = TestPila::start();
    let thief = pila.client();
    let window = thief.window("thief").size(800, 600).create();
    pila.wait_focus("thief");
    let owner = pila.client();
    owner.window("owner").size(200, 100).create();
    let state = pila.wait_focus("owner");
    let (x, y, ..) = geometry_in(&state, "thief");
    pila.move_to(x as f64 + 10.0, y as f64 + 10.0);
    thief.wait("the pointer's enter", |s| s.pointer_enter_serial != 0);
    let serial = thief.lock().pointer_enter_serial;
    let token = token_for(&thief, serial);
    let activation: XdgActivationV1 = thief.bind("xdg_activation_v1", 1);
    activation.activate(token, &thief.surface(window));
    thief.flush();
    pila.stays("owner keeps focus", Duration::from_millis(200), |s| {
        s["focused"] == "owner"
    });
}

/// A click counts until the keyboard focus moves on: the app clicked, then
/// another window focused with the pointer left on the app, can't use that
/// click to take the focus back.
#[test]
fn a_click_before_the_focus_moved_on_doesnt_activate() {
    let mut pila = TestPila::start();
    let thief = pila.client();
    let window = thief.window("thief").size(800, 600).create();
    let state = pila.wait_focus("thief");
    let (x, y, ..) = geometry_in(&state, "thief");
    pila.move_to(x as f64 + 10.0, y as f64 + 10.0);
    pila.click("left");
    thief.wait("the click", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
    let serial = thief.last_serial();
    let owner = pila.client();
    owner.window("owner").size(200, 100).create();
    pila.wait_focus("owner");
    let token = token_for(&thief, serial);
    let activation: XdgActivationV1 = thief.bind("xdg_activation_v1", 1);
    activation.activate(token, &thief.surface(window));
    thief.flush();
    pila.stays("owner keeps focus", Duration::from_millis(200), |s| {
        s["focused"] == "owner"
    });
}

#[test]
fn an_unfocused_client_cant_steal_focus() {
    let mut pila = TestPila::start();
    let thief = pila.client();
    let window = thief.window("thief").create();
    pila.wait_focus("thief");
    let serial = thief.last_serial();
    let owner = pila.client();
    owner.window("owner").create();
    pila.wait_focus("owner");
    let activation: XdgActivationV1 = thief.bind("xdg_activation_v1", 1);
    let token = activation.get_activation_token(&thief.qh, "token".into());
    token.set_serial(serial, &thief.seat());
    token.commit();
    thief.flush();
    thief.wait_logged("token", "Done");
    let text = thief.logged("token")[0].clone();
    let token_string = text.split('"').nth(1).unwrap().to_string();
    activation.activate(token_string, &thief.surface(window));
    thief.flush();
    pila.stays("owner keeps focus", Duration::from_millis(200), |s| {
        s["focused"] == "owner"
    });
}

#[test]
fn activation_brings_a_window_from_another_workspace_or_minimized() {
    let mut pila = TestPila::start();
    let other = pila.client();
    let target = other.window("target").create();
    pila.wait_focus("target");
    pila.combo("Super+Shift+3");
    pila.wait("target on 3", |s| {
        window_in(s, "target").unwrap()["workspace"] == 3
    });
    let client = pila.client();
    client.window("launcher").create();
    pila.wait_focus("launcher");
    pila.key("a");
    client.wait("the key", |s| {
        s.events.iter().any(|e| {
            *e == Ev::Key {
                key: 30,
                pressed: false,
            }
        })
    });
    let activation: XdgActivationV1 = client.bind("xdg_activation_v1", 1);
    let token = activation.get_activation_token(&client.qh, "token".into());
    token.set_serial(client.last_serial(), &client.seat());
    token.commit();
    client.flush();
    client.wait_logged("token", "Done");
    let text = client.logged("token")[0].clone();
    let token_string = text.split('"').nth(1).unwrap().to_string();
    let other_activation: XdgActivationV1 = other.bind("xdg_activation_v1", 1);
    other_activation.activate(token_string, &other.surface(target));
    other.flush();
    let state = pila.wait_focus("target");
    assert_eq!(state["workspace"], 3);
}

/// A client from before wl_keyboard 7 maps the keymap file with write
/// access, so it gets a plain file (not the sealed one) and reads the keymap
/// in it as a C string: the file ends in a NUL, counted in the size (a fix of
/// Smithay's, 33323a91).
#[test]
fn an_older_client_gets_a_keymap_that_ends_in_nul() {
    let pila = TestPila::start();
    let client = pila.client();
    for version in [1, 6, 7, 9] {
        let tag = format!("keyboard-v{version}");
        let _keyboard = client.keyboard_at_seat_version(version, &tag);
        client.wait_logged(&tag, "Keymap");
        let keymap = client
            .logged(&tag)
            .into_iter()
            .find(|e| e.starts_with("Keymap"))
            .unwrap();
        assert!(
            keymap.contains("nul_terminated=true"),
            "v{version}: {keymap}"
        );
    }
}

/// A virtual keyboard's keymap whose fd is shorter than the size it gives
/// (a bad client, or a file truncated under it) is refused: reading past the
/// file's end must not end the session (SIGBUS on the mapped pages).
#[test]
fn a_virtual_keyboard_keymap_shorter_than_its_size_is_refused() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("editor").create();
    pila.wait_focus("editor");
    let typist = pila.client();
    let manager: ZwpVirtualKeyboardManagerV1 = typist.bind("zwp_virtual_keyboard_manager_v1", 1);
    let keyboard = manager.create_virtual_keyboard(&typist.seat(), &typist.qh, "vk".into());
    let fd = memfd_with("xkb_keyma");
    use std::os::fd::AsFd;
    keyboard.keymap(1, fd.as_fd(), 1 << 20);
    typist.flush();
    pila.settle();
    assert!(pila.alive(), "pila died on a short keymap");
    // And a good keymap after it still types.
    let keyboard = virtual_keyboard(&typist, &keymap_of(&app));
    keyboard.key(1, 16, 1);
    keyboard.key(2, 16, 0);
    typist.flush();
    app.wait("q from the virtual keyboard", |s| {
        s.events.iter().any(|e| {
            *e == Ev::Key {
                key: 16,
                pressed: false,
            }
        })
    });
}

// --- Key repeat: Pila's, for wl_seat 10 ------------------------------------

/// Quick repeats.
const QUICK_REPEAT: &str = "[keyboard]\nrepeat-delay = 150\nrepeat-rate = 20\n";
const KEY_A: u32 = 30;
const KEY_B: u32 = 48;

/// A window "a" focused, its client with keyboards of wl_seat 10 ("kb10")
/// and 9 ("kb9") that have the focus.
fn keyboards_in_a(config: &str) -> (TestPila, Client) {
    let mut pila = TestPila::with_config(config);
    let app = pila.client();
    app.window("a").create();
    pila.wait_focus("a");
    app.keyboard_at_seat_version(10, "kb10");
    app.keyboard_at_seat_version(9, "kb9");
    app.wait_logged("kb10", "Enter");
    app.wait_logged("kb9", "Enter");
    (pila, app)
}

/// Pila repeats a held key: a client of wl_seat 10 is told a rate of 0 and
/// gets the repeats, at the keyboard's delay and rate, until the key is
/// released; an older one is told the rate and repeats keys itself.
#[test]
fn pila_repeats_a_held_key_for_clients_of_wl_seat_10() {
    let (mut pila, app) = keyboards_in_a(QUICK_REPEAT);
    app.wait_logged("kb10", "RepeatInfo { rate: 0, delay: 150 }");
    app.wait_logged("kb9", "RepeatInfo { rate: 20, delay: 150 }");
    pila.key_press("a");
    app.wait("three repeats", |s| {
        s.logged("kb10")
            .iter()
            .filter(|e| e.contains("Repeated"))
            .count()
            >= 3
    });
    pila.key_release("a");
    app.assert_repeats_stopped("kb10");
    assert!(app.repeats("kb10").iter().all(|&k| k == KEY_A));
    assert!(app.repeats("kb9").is_empty(), "{:?}", app.logged("kb9"));
    assert!(app.has_logged("kb9", "state: Value(Released)"));
}

/// The last key pressed that repeats is the one repeating; a modifier
/// pressed alone repeats nothing and doesn't stop it, as xkb repeats keys.
#[test]
fn the_last_key_pressed_repeats_and_a_modifier_doesnt() {
    let (mut pila, app) = keyboards_in_a(QUICK_REPEAT);
    pila.key_press("Shift");
    std::thread::sleep(Duration::from_millis(400));
    app.roundtrip();
    assert!(app.repeats("kb10").is_empty(), "Shift repeated");
    pila.key_press("a");
    app.wait("a repeating", |s| s.has_logged("kb10", "Repeated"));
    pila.key_release("Shift");
    pila.key_press("Control");
    let before = app.repeats("kb10").len();
    app.wait("a repeating on", |s| {
        s.logged("kb10")
            .iter()
            .filter(|e| e.contains("Repeated"))
            .count()
            >= before + 2
    });
    pila.key_release("Control");
    pila.key_press("b");
    app.wait("b repeating", |s| {
        s.logged("kb10")
            .iter()
            .any(|e| e.contains("Repeated") && e.contains(&format!("key: {KEY_B},")))
    });
    // b's release, not a's, stops it.
    pila.key_release("a");
    let before = app.repeats("kb10").len();
    app.wait("b repeating on", |s| {
        s.logged("kb10")
            .iter()
            .filter(|e| e.contains("Repeated"))
            .count()
            >= before + 2
    });
    pila.key_release("b");
    app.assert_repeats_stopped("kb10");
    let keys = app.repeats("kb10");
    let first_b = keys.iter().position(|&k| k == KEY_B).unwrap();
    assert!(keys[..first_b].iter().all(|&k| k == KEY_A), "{keys:?}");
    assert!(keys[first_b..].iter().all(|&k| k == KEY_B), "{keys:?}");
}

/// A held key stops repeating when its window loses the keyboard, as a
/// client repeating it itself stops; the window that gets it doesn't get
/// the repeats either.
#[test]
fn a_key_stops_repeating_when_the_focus_moves() {
    let (mut pila, app) = keyboards_in_a(QUICK_REPEAT);
    pila.key_press("a");
    app.wait("a repeating", |s| s.has_logged("kb10", "Repeated"));
    let other = pila.client();
    other.keyboard_at_seat_version(10, "kb10");
    other.window("b").create();
    pila.wait_focus("b");
    other.wait_logged("kb10", "Enter");
    app.assert_repeats_stopped("kb10");
    std::thread::sleep(Duration::from_millis(300));
    other.roundtrip();
    assert!(
        other.repeats("kb10").is_empty(),
        "{:?}",
        other.logged("kb10")
    );
    pila.key_release("a");
}

/// `repeat-rate = 0` turns repeat off: Pila repeats nothing, and tells
/// older clients so too.
#[test]
fn no_key_repeats_at_a_rate_of_0() {
    let (mut pila, app) = keyboards_in_a("[keyboard]\nrepeat-rate = 0\n");
    app.wait_logged("kb9", "RepeatInfo { rate: 0,");
    pila.key_press("a");
    std::thread::sleep(Duration::from_millis(800));
    app.roundtrip();
    assert!(app.repeats("kb10").is_empty(), "{:?}", app.logged("kb10"));
    pila.key_release("a");
}

/// What takes the keys, shown while a key repeats for a window (from
/// elsewhere: a modal panel, the window menu, the overview), stops it.
#[test]
fn what_takes_the_keys_stops_a_key_repeating_for_a_window() {
    for (action, shown) in [
        ("confirm-quit", "/quit_dialog/shown"),
        ("window-menu", "/window_menu"),
        ("overview", "/overview/open"),
    ] {
        let (mut pila, app) = keyboards_in_a(QUICK_REPEAT);
        pila.key_press("a");
        app.wait("a repeating", |s| s.has_logged("kb10", "Repeated"));
        assert!(pila.msg(&["action", action]).status.success());
        pila.wait(action, |s| {
            s.pointer(shown)
                .is_some_and(|v| !v.is_null() && *v != false)
        });
        app.assert_repeats_stopped("kb10");
        pila.key_release("a");
    }
}
