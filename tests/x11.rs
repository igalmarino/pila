//! X11 windows through pila's Xwayland: mapping and WM_CLASS, focus,
//! closing (WM_DELETE_WINDOW), _NET_WM_STATE requests, minimizing,
//! override-redirect windows, rules, the clipboard and drag and drop (XDND)
//! between X11 and Wayland; Xwayland starting when an app connects, and
//! stopping when none is left.
//! Skipped when Xwayland isn't installed.

mod common;

use std::time::{Duration, Instant};

use common::client::Ev;
use common::x11::*;
use common::*;
use wayland_client::protocol::wl_data_device_manager::DndAction;
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt, EventMask, InputFocus,
            PropMode, Property,
        },
        Event,
    },
    wrapper::ConnectionExt as _,
};

/// Whether `pid` is an Xwayland that `pila` started, running.
fn is_xwayland_of(pila: &TestPila, pid: u32) -> bool {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"));
    status.is_ok_and(|s| {
        s.starts_with("Name:\tXwayland\n")
            && s.contains(&format!("PPid:\t{}\n", pila.pid()))
            && !s.contains("State:\tZ")
    })
}

/// A directory with `script` as its `Xwayland`, and the environment for a
/// Pila that runs it in place of the real one.
fn fake_xwayland(name: &str, script: &str) -> (TempDir, Vec<(String, String)>) {
    let bin = TempDir::new(name);
    let xwayland = bin.join("Xwayland");
    std::fs::write(&xwayland, script).unwrap();
    std::fs::set_permissions(
        &xwayland,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    let env = vec![("PATH".into(), format!("{}:{path}", bin.display()))];
    (bin, env)
}

/// The Xwayland installed.
fn real_xwayland() -> std::path::PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("Xwayland"))
        .find(|path| path.is_file())
        .unwrap()
}

/// The Xwayland that `pila` started, if one runs.
fn find_xwayland(pila: &TestPila) -> Option<u32> {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .find(|pid| is_xwayland_of(pila, *pid))
}

fn xwayland_pid(pila: &TestPila) -> u32 {
    find_xwayland(pila).expect("pila's Xwayland")
}

/// The display pila reserved for X11 apps, as `DISPLAY` names it.
fn reserved_display(pila: &mut TestPila) -> String {
    let state = pila.wait("a reserved X11 display", |s| s["xwayland"].is_number());
    format!(":{}", state["xwayland"].as_u64().unwrap())
}

/// How many files pila has open.
fn open_files(pila: &TestPila) -> usize {
    std::fs::read_dir(format!("/proc/{}/fd", pila.pid()))
        .unwrap()
        .count()
}

#[test]
fn focus_doesnt_land_on_an_x11_menu_on_top() {
    let mut pila = TestPila::start();
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    x11.window("x", (200, 200), 0xff0000);
    pila.wait_focus("x");
    let client = pila.client();
    let w = client.window("w").create();
    pila.wait_focus("w");
    x11.menu((100, 120), (80, 60));
    pila.wait("the menu", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["override_redirect"] == true)
    });
    client.destroy(w);
    client.flush();
    pila.wait_focus("x");
}

/// An X11 menu stays above the windows, even one opening (and raised) while
/// it's shown, with no window kept on top to make Pila restack.
#[test]
fn an_x11_menu_stays_above_a_window_raised_while_its_shown() {
    let mut pila = TestPila::start();
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    x11.window("x", (200, 200), 0xff0000);
    pila.wait_focus("x");
    x11.menu((100, 120), (80, 60));
    let menu_on_top = |s: &Value| {
        let mut windows: Vec<&Value> = s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|w| w["stack"].is_number())
            .collect();
        windows.sort_by_key(|w| w["stack"].as_u64());
        windows
            .last()
            .is_some_and(|w| w["override_redirect"] == true)
    };
    pila.wait("the menu on top", menu_on_top);
    let client = pila.client();
    client.window("w").create();
    pila.wait_focus("w");
    pila.settle();
    let state = pila.state();
    assert!(menu_on_top(&state), "{:?}", stacking(&state));
    wait_x_stacking_agrees(&mut pila, &x11);
}

#[test]
fn an_x11_window_can_stay_on_top() {
    let mut pila = TestPila::start();
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    x11.window("x", (200, 200), 0xff0000);
    pila.wait_focus("x");
    pila.combo("Super+t");
    pila.wait("marked", |s| {
        window_in(s, "x").unwrap()["always_on_top"] == true
    });
    let client = pila.client();
    client.window("w").create();
    pila.wait_focus("w");
    assert_eq!(stacking(&pila.state()), ["w", "x"]);
}

/// A managed X11 popup (a menu or a combo list mapped through the window
/// manager, as Java maps them) stays above a window kept on top, as an
/// override-redirect menu does: else the menu just opened shows under it.
#[test]
fn a_managed_x11_menu_stays_above_a_window_kept_on_top() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let parent = x.window("XParent", (400, 300), 0x0000ff);
    pila.wait_focus("XParent");
    let client = pila.client();
    client.window("pip").size(300, 200).create();
    pila.wait_focus("pip");
    pila.combo("Super+t");
    pila.wait("pip on top", |s| {
        window_in(s, "pip").unwrap()["always_on_top"] == true
    });
    click_x11_parent(&mut pila);
    pila.wait_focus("XParent");
    let popup = x.unmapped_window("XPopup", (150, 100), 0xff0000, false);
    x.set_window_type(popup, "_NET_WM_WINDOW_TYPE_POPUP_MENU");
    x.set_transient_for(popup, parent);
    x.conn.map_window(popup).unwrap();
    x.conn.flush().unwrap();
    pila.wait("the menu shown", |s| {
        window_in(s, "XPopup").is_some_and(|w| w["mapped"] == true)
    });
    pila.stays("the menu above pip", Duration::from_millis(300), |s| {
        stacking(s) == ["XParent", "pip", "XPopup"]
    });
    // A click on its window raises the family, the menu still on top.
    click_x11_parent(&mut pila);
    pila.stays("the menu above pip", Duration::from_millis(300), |s| {
        stacking(s) == ["XParent", "pip", "XPopup"]
    });
    wait_x_stacking_agrees(&mut pila, &x);
}

/// A menu over a fullscreen X11 window, override-redirect or mapped through
/// the window manager (as Java maps its menus and tooltips), leaves the
/// output to that window: the Top layer's panel stays under it.
#[test]
fn an_x11_menu_over_a_fullscreen_window_leaves_the_panel_under_it() {
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
    };
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let panel = pila.client();
    let spec = common::protocols::LayerSpec {
        layer: Layer::Top,
        anchor: Anchor::Top | Anchor::Left | Anchor::Right,
        size: (0, 30),
        exclusive_zone: 30,
        ..Default::default()
    };
    let (bar, _layer) = panel.layer_surface("bar", &spec, [255, 0, 255, 0]);
    panel.wait_surface_configured(bar);
    let parent = x.window("XParent", (400, 300), 0x0000ff);
    pila.wait_focus("XParent");
    x.net_wm_state(parent, true, &["_NET_WM_STATE_FULLSCREEN"]);
    pila.wait("fullscreen", |s| {
        window_in(s, "XParent").unwrap()["fullscreen"] == true
    });
    // Where the panel is, away from the menus.
    let (px, py) = (1270.0, 10.0);
    pila.wait_pixel(px, py, [0, 0, 255, 255]);

    let menu = x.menu((100, 300), (150, 100));
    pila.wait("the override-redirect menu", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["override_redirect"] == true && w["mapped"] == true)
    });
    pila.settle();
    assert_eq!(
        pila.pixel(px, py),
        [0, 0, 255, 255],
        "the panel over the window"
    );
    x.conn.unmap_window(menu).unwrap();
    x.conn.flush().unwrap();

    let popup = x.unmapped_window("XPopup", (150, 100), 0xff0000, false);
    x.set_window_type(popup, "_NET_WM_WINDOW_TYPE_POPUP_MENU");
    x.set_transient_for(popup, parent);
    x.conn.map_window(popup).unwrap();
    x.conn.flush().unwrap();
    pila.wait("the managed menu shown", |s| {
        window_in(s, "XPopup").is_some_and(|w| w["mapped"] == true)
    });
    pila.settle();
    assert_eq!(
        pila.pixel(px, py),
        [0, 0, 255, 255],
        "the panel over the window"
    );
}

/// An X11 window asking to be above (`_NET_WM_STATE_ABOVE`, which any X11
/// app may) doesn't cover a fullscreen window that has the focus (a game):
/// it stays below it until that one loses the focus.
#[test]
fn an_x11_window_above_doesnt_cover_a_focused_fullscreen_window() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("x", (200, 200), 0xff0000);
    pila.wait_focus("x");
    x.net_wm_state(id, true, &["_NET_WM_STATE_ABOVE"]);
    pila.wait("above", |s| {
        window_in(s, "x").unwrap()["always_on_top"] == true
    });
    let client = pila.client();
    client.window("game").create();
    pila.wait_focus("game");
    assert_eq!(stacking(&pila.state()), ["game", "x"]);
    pila.combo("Super+f");
    pila.wait("the fullscreen game above", |s| {
        window_in(s, "game").unwrap()["fullscreen"] == true && stacking(s) == ["x", "game"]
    });
    pila.combo("Super+Tab");
    pila.wait_focus("x");
    pila.wait("the X11 window above again", |s| {
        stacking(s) == ["game", "x"]
    });
}

/// An X11 splash screen (`_NET_WM_WINDOW_TYPE_SPLASH`, shown while an app
/// starts) is shown, but takes neither the keyboard nor a place in Mod+Tab or
/// on taskbars; a window asking to stay off taskbars
/// (`_NET_WM_STATE_SKIP_TASKBAR`, as dialogs do) is off them alone, focused
/// and switched to as any other.
#[test]
fn x11_splash_screens_and_windows_skipping_the_taskbar_stay_off_it() {
    use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    client.window("w").size(300, 300).create();
    pila.wait_focus("w");
    let taskbar = pila.client();
    let _manager: ZwlrForeignToplevelManagerV1 =
        taskbar.bind("zwlr_foreign_toplevel_manager_v1", 3);
    taskbar.wait_logged("wlr_toplevel", "AppId { app_id: \"w\" }");

    let splash = x.unmapped_window("XSplash", (200, 100), 0xff0000, false);
    let (window_type, splash_type) = (
        x.atom("_NET_WM_WINDOW_TYPE"),
        x.atom("_NET_WM_WINDOW_TYPE_SPLASH"),
    );
    x.conn
        .change_property32(
            PropMode::REPLACE,
            splash,
            window_type,
            AtomEnum::ATOM,
            &[splash_type],
        )
        .unwrap();
    x.conn.map_window(splash).unwrap();
    x.conn.flush().unwrap();
    pila.wait("the splash shown, on top", |s| {
        window_in(s, "XSplash").is_some_and(|w| w["mapped"] == true)
            && stacking(s).last().unwrap() == "XSplash"
    });
    pila.stays("the focus on w", Duration::from_millis(300), |s| {
        s["focused"] == "w"
    });

    let palette = x.unmapped_window("XPalette", (100, 100), 0x00ff00, false);
    x.set_net_wm_state(palette, &["_NET_WM_STATE_SKIP_TASKBAR"]);
    x.conn.map_window(palette).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("XPalette");
    x.window("XPlain", (100, 100), 0x0000ff);
    pila.wait_focus("XPlain");
    taskbar.wait_logged("wlr_toplevel", "AppId { app_id: \"XPlain\" }");
    taskbar.roundtrip();
    assert!(!taskbar.has_logged("wlr_toplevel", "XSplash"));
    assert!(!taskbar.has_logged("wlr_toplevel", "XPalette"));

    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait("a switch", |s| s["switch"].is_object());
    pila.key_release("Super");
    assert_eq!(
        state["switch"]["order"],
        serde_json::json!(["XPlain", "XPalette", "w"])
    );
    pila.wait_focus("XPalette");
}

/// An X11 window that takes no input (`WM_HINTS` input False, no
/// `WM_TAKE_FOCUS`: xclock, conky) doesn't take the keyboard from the window
/// that has it, when it opens or is clicked: it's only raised.
#[test]
fn an_x11_window_that_takes_no_input_leaves_the_focus_where_it_is() {
    use x11rb::properties::WmHints;
    let mut pila = TestPila::start();
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    client.window("w").size(300, 300).create();
    pila.wait_focus("w");
    let id = x11.unmapped_window("clock", (200, 200), 0xff0000, false);
    let mut hints = WmHints::new();
    hints.input = Some(false);
    hints.set(&x11.conn, id).unwrap();
    x11.conn.map_window(id).unwrap();
    x11.conn.flush().unwrap();
    pila.wait("the clock mapped, on top", |s| {
        window_in(s, "clock").is_some_and(|w| w["mapped"] == true)
            && stacking(s).last().unwrap() == "clock"
    });
    pila.stays("the focus on w", Duration::from_millis(300), |s| {
        s["focused"] == "w"
    });
    pila.combo("Super+Left");
    let (x, y, w, h) = geometry_in(&pila.state(), "w");
    pila.click_at((x + w / 2) as f64, (y + h / 2) as f64);
    pila.wait("w on top", |s| stacking(s).last().unwrap() == "w");
    // Its right part, clear of w snapped to the left half.
    let (x, y, w, _) = geometry_in(&pila.state(), "clock");
    assert!(x + w > 650, "{x} {w}");
    pila.click_at((x + w - 10) as f64, (y + 10) as f64);
    pila.wait("the clock raised", |s| {
        stacking(s).last().unwrap() == "clock"
    });
    pila.stays("the focus on w", Duration::from_millis(300), |s| {
        s["focused"] == "w"
    });
}

/// An X11 window whose app had no input since the focused window's last
/// (`_NET_WM_USER_TIME` older than that one's, read through
/// `_NET_WM_USER_TIME_WINDOW` too) or that asks not to be focused (0) opens
/// just below the focused window, urgent, without the keyboard: a late
/// popup doesn't take what you're typing. One with a newer time, or none
/// at all, takes the focus as before, and so do a dialog of the focused
/// window's and a window a rule opens focused.
#[test]
fn an_x11_window_without_recent_input_opens_behind_the_focused_one() {
    let mut pila =
        TestPila::with_config("[[window-rule]]\napp-id = \"Ruled\"\nopen-focused = true\n");
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let open = |class: &str, time: Option<u32>, indirect: bool| {
        let id = x.unmapped_window(class, (200, 200), 0xff0000, false);
        match (time, indirect) {
            (Some(time), false) => x.set_user_time(id, time),
            (Some(time), true) => x.set_user_time_window(id, time),
            (None, _) => {}
        }
        x.conn.map_window(id).unwrap();
        x.conn.flush().unwrap();
        id
    };
    let busy = open("Busy", Some(5000), false);
    pila.wait_focus("Busy");
    for (class, time, indirect) in [
        ("Late", 1000, false),
        ("Zero", 0, false),
        ("Indirect", 1000, true),
    ] {
        open(class, Some(time), indirect);
        pila.wait(&format!("{class} mapped, urgent"), |s| {
            window_in(s, class).is_some_and(|w| w["mapped"] == true && w["urgent"] == true)
        });
        let state = pila.state();
        assert_eq!(state["focused"], "Busy", "{class}");
        let stack = stacking(&state);
        assert_eq!(
            &stack[stack.len() - 2..],
            [class, "Busy"],
            "{class} just below the focused window"
        );
    }
    // A dialog of the focused window's, with the time of an older click:
    // the app's own.
    let dialog = x.unmapped_window("Dialog", (100, 100), 0x00ff00, false);
    x.set_transient_for(dialog, busy);
    x.set_user_time(dialog, 4000);
    x.conn.map_window(dialog).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("Dialog");
    x.conn.unmap_window(dialog).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("Busy");
    // A rule's `open-focused` wins.
    open("Ruled", Some(1000), false);
    pila.wait_focus("Ruled");
    open("Fresh", Some(6000), false);
    pila.wait_focus("Fresh");
    open("NoTime", None, false);
    pila.wait_focus("NoTime");
    // A Wayland window has no X time to compare with: only 0 keeps the
    // focus where it is.
    let client = pila.client();
    client.window("w").size(200, 200).create();
    pila.wait_focus("w");
    open("Older", Some(1), false);
    pila.wait_focus("Older");
    client.window("w2").size(200, 200).create();
    pila.wait_focus("w2");
    open("Zero2", Some(0), false);
    pila.wait("Zero2 urgent", |s| {
        window_in(s, "Zero2").is_some_and(|w| w["urgent"] == true)
    });
    assert_eq!(pila.state()["focused"], "w2");
}

/// An X11 utility window or toolbar (a palette) opens on top without the
/// keyboard, and takes it when clicked; a dock, a desktop or a notification
/// never takes it.
#[test]
fn x11_utility_windows_open_unfocused_and_docks_never_take_the_focus() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("Main", (300, 300), 0xff0000);
    pila.wait_focus("Main");
    let click = |pila: &mut TestPila, class: &str| {
        let (gx, gy, ..) = rect(&x11_window(&pila.state(), class).unwrap()["geometry"]);
        pila.click_at(gx as f64 + 10.0, gy as f64 + 10.0);
    };
    for (class, kind, at) in [
        ("Palette", "_NET_WM_WINDOW_TYPE_UTILITY", (20, 450)),
        ("Tools", "_NET_WM_WINDOW_TYPE_TOOLBAR", (200, 600)),
        ("Dock", "_NET_WM_WINDOW_TYPE_DOCK", (900, 600)),
        ("Desktop", "_NET_WM_WINDOW_TYPE_DESKTOP", (1100, 600)),
        ("Note", "_NET_WM_WINDOW_TYPE_NOTIFICATION", (900, 100)),
    ] {
        let id = x.unmapped_window(class, (100, 100), 0x00ff00, false);
        x.set_window_type(id, kind);
        let hints = x11rb::properties::WmSizeHints {
            position: Some((
                x11rb::properties::WmSizeHintsSpecification::UserSpecified,
                at.0,
                at.1,
            )),
            ..Default::default()
        };
        hints.set_normal_hints(&x.conn, id).unwrap();
        x.conn
            .configure_window(id, &ConfigureWindowAux::new().x(at.0).y(at.1))
            .unwrap();
        x.conn.map_window(id).unwrap();
        x.conn.flush().unwrap();
        pila.wait(&format!("{class} on top"), |s| {
            stacking(s).last().map(String::as_str) == Some(class)
        });
        let state = pila.state();
        assert_eq!(state["focused"], "Main", "{class} took the focus");
        assert_eq!(
            window_in(&state, class).unwrap()["urgent"],
            false,
            "{class}"
        );
        click(&mut pila, "Main");
        pila.wait("Main on top", |s| {
            stacking(s).last().map(String::as_str) == Some("Main")
        });
        click(&mut pila, class);
        if kind.ends_with("UTILITY") || kind.ends_with("TOOLBAR") {
            pila.wait_focus(class);
            click(&mut pila, "Main");
            pila.wait_focus("Main");
        } else {
            pila.wait(&format!("{class} raised"), |s| {
                stacking(s).last().map(String::as_str) == Some(class)
            });
            pila.stays(
                &format!("Main focused, not {class}"),
                Duration::from_millis(200),
                |s| s["focused"] == "Main",
            );
        }
    }
}

/// `_NET_ACTIVE_WINDOW` from the focused window's app with a time older than
/// that window's last input (`_NET_WM_USER_TIME`) only marks the window
/// urgent: the app asked before the input that came since.
#[test]
fn a_stale_x11_activation_only_marks_the_window_urgent() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let first = x.window("First", (200, 200), 0xff0000);
    pila.wait_focus("First");
    let second = x.window("Second", (200, 200), 0x00ff00);
    pila.wait_focus("Second");
    x.set_user_time(second, 5000);
    x.conn.flush().unwrap();
    x.root_message(first, "_NET_ACTIVE_WINDOW", [1, 1000, second, 0, 0]);
    pila.wait("urgent", |s| {
        window_in(s, "First").unwrap()["urgent"] == true
    });
    assert_eq!(pila.state()["focused"], "Second");
    x.root_message(first, "_NET_ACTIVE_WINDOW", [1, 6000, second, 0, 0]);
    pila.wait_focus("First");
}

/// `_NET_WM_STATE_ABOVE`, `_STICKY` and `_DEMANDS_ATTENTION` an X11 app asks
/// for are Pila's always on top, on all workspaces and urgency.
#[test]
fn x11_state_requests_set_on_top_all_workspaces_and_urgency() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (200, 200), 0xff0000);
    pila.wait_focus("XApp");
    for (state, field) in [
        ("_NET_WM_STATE_ABOVE", "always_on_top"),
        ("_NET_WM_STATE_STICKY", "all_workspaces"),
    ] {
        x.net_wm_state(id, true, &[state]);
        pila.wait(state, |s| window_in(s, "XApp").unwrap()[field] == true);
        x.net_wm_state(id, false, &[state]);
        pila.wait(state, |s| window_in(s, "XApp").unwrap()[field] == false);
    }
    // Urgency: not for the focused window, so another takes the focus.
    let client = pila.client();
    client.window("w").create();
    pila.wait_focus("w");
    x.net_wm_state(id, true, &["_NET_WM_STATE_DEMANDS_ATTENTION"]);
    pila.wait("urgent", |s| {
        window_in(s, "XApp").unwrap()["urgent"] == true
    });
    x.net_wm_state(id, false, &["_NET_WM_STATE_DEMANDS_ATTENTION"]);
    pila.wait("not urgent", |s| {
        window_in(s, "XApp").unwrap()["urgent"] == false
    });
}

/// An X11 window on another workspace asking to be on all of them
/// (`_NET_WM_STATE_STICKY`) shows on the one shown, as it does on all.
#[test]
fn a_parked_x11_window_set_sticky_shows_on_the_workspace_shown() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (200, 200), 0xff0000);
    pila.wait_focus("XApp");
    pila.combo("Super+2");
    pila.wait("parked", |s| {
        s["workspace"] == 2 && x11_window(s, "XApp").unwrap()["mapped"] == false
    });
    x.net_wm_state(id, true, &["_NET_WM_STATE_STICKY"]);
    pila.wait("shown on workspace 2", |s| {
        let w = x11_window(s, "XApp").unwrap();
        w["all_workspaces"] == true && w["mapped"] == true
    });
    wait_x_stacking_agrees(&mut pila, &x);
}

/// `_NET_WM_DESKTOP` set before mapping: all workspaces is taken, as sticky
/// is; one workspace isn't (Pila publishes no `_NET_CURRENT_DESKTOP`, so an
/// app meaning the one shown, as Qt does, names 0): the window opens on the
/// workspace shown.
#[test]
fn x11_apps_put_their_window_on_all_workspaces_before_mapping() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    pila.combo("Super+3");
    pila.wait("on workspace 3", |s| s["workspace"] == 3);
    for (class, desktop) in [("All", u32::MAX), ("Zero", 0), ("Second", 1)] {
        let id = x.unmapped_window(class, (200, 200), 0xff0000, false);
        x.set_desktop(id, desktop);
        x.conn.map_window(id).unwrap();
        x.conn.flush().unwrap();
    }
    pila.wait("on all workspaces, or on the one shown", |s| {
        let on = |class: &str| {
            x11_window(s, class).map(|w| (w["workspace"].clone(), w["all_workspaces"].clone()))
        };
        on("All") == Some((json!(3), json!(true)))
            && on("Zero") == Some((json!(3), json!(false)))
            && on("Second") == Some((json!(3), json!(false)))
    });
}

/// `_NET_WM_DESKTOP` asked once mapped: all workspaces is taken, one isn't.
/// GTK 3 unsticking a window asks to leave sticky and for the current
/// desktop, which without `_NET_CURRENT_DESKTOP` it takes for 0: the window
/// stays on the workspace shown, not taken to the first.
#[test]
fn x11_apps_put_their_window_on_all_workspaces_and_back_where_it_is() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    pila.combo("Super+3");
    pila.wait("on workspace 3", |s| s["workspace"] == 3);
    let id = x.window("XApp", (200, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.root_message(id, "_NET_WM_DESKTOP", [u32::MAX, 1, 0, 0, 0]);
    pila.wait("on all workspaces", |s| {
        x11_window(s, "XApp").unwrap()["all_workspaces"] == true
    });
    x.net_wm_state(id, false, &["_NET_WM_STATE_STICKY"]);
    x.root_message(id, "_NET_WM_DESKTOP", [0, 1, 0, 0, 0]);
    x.root_message(id, "_NET_WM_DESKTOP", [1, 1, 0, 0, 0]);
    // A request after those, to know they were handled.
    x.net_wm_state(id, true, &["_NET_WM_STATE_ABOVE"]);
    pila.wait("on top, on workspace 3 alone", |s| {
        let w = x11_window(s, "XApp").unwrap();
        w["always_on_top"] == true
            && w["workspace"] == 3
            && w["all_workspaces"] == false
            && w["mapped"] == true
    });
    assert_eq!(pila.state()["workspace"], 3);
}

/// Two X11 windows each `WM_TRANSIENT_FOR` the other (any app may say so):
/// showing the desktop still takes them (each has a parent, neither a root),
/// and brings them back.
#[test]
fn showing_the_desktop_takes_x11_windows_transient_for_each_other() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let a = x.window("XA", (200, 200), 0xff0000);
    pila.wait_focus("XA");
    let b = x.window("XB", (200, 200), 0x00ff00);
    pila.wait_focus("XB");
    for (window, parent) in [(a, b), (b, a)] {
        x.set_transient_for(window, parent);
    }
    x.conn.flush().unwrap();
    pila.settle();
    pila.combo("Super+h");
    pila.wait("nothing shown", |s| {
        ["XA", "XB"]
            .iter()
            .all(|name| x11_window(s, name).unwrap()["minimized"] == true)
    });
    pila.combo("Super+h");
    pila.wait("both back", |s| {
        ["XA", "XB"]
            .iter()
            .all(|name| x11_window(s, name).unwrap()["mapped"] == true)
    });
}

/// Wait until X has `state` in a window's `_NET_WM_STATE`, or hasn't.
#[track_caller]
fn wait_net_wm_state(x: &X11, id: u32, state: &str, has: bool) {
    let started = Instant::now();
    while x.net_wm_state_of(id).iter().any(|s| s == state) != has {
        assert!(
            started.elapsed() < TIMEOUT,
            "{state} {} in X: {:?}",
            if has { "not" } else { "still" },
            x.net_wm_state_of(id)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The states Pila wrote to an X11 window's `_NET_WM_STATE` (kept on top, on
/// all workspaces, urgent, hidden when minimized) go when the app withdraws
/// it, as EWMH asks: mapped again, they aren't read back as the app asking.
#[test]
fn x11_states_pila_wrote_dont_come_back_after_a_withdraw() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (200, 200), 0xff0000);
    pila.wait_focus("XApp");
    pila.combo("Super+t");
    pila.combo("Super+p");
    wait_net_wm_state(&x, id, "_NET_WM_STATE_ABOVE", true);
    wait_net_wm_state(&x, id, "_NET_WM_STATE_STICKY", true);
    let client = pila.client();
    let w = client.window("w").create();
    pila.wait_focus("w");
    x.net_wm_state(id, true, &["_NET_WM_STATE_DEMANDS_ATTENTION"]);
    pila.wait("urgent", |s| {
        x11_window(s, "XApp").unwrap()["urgent"] == true
    });
    wait_net_wm_state(&x, id, "_NET_WM_STATE_DEMANDS_ATTENTION", true);
    client.destroy(w);
    let withdraw_and_map = |pila: &mut TestPila| {
        x.conn.unmap_window(id).unwrap();
        x.conn.flush().unwrap();
        pila.wait("XApp withdrawn", |s| x11_window(s, "XApp").is_none());
        for state in [
            "_NET_WM_STATE_ABOVE",
            "_NET_WM_STATE_STICKY",
            "_NET_WM_STATE_DEMANDS_ATTENTION",
            "_NET_WM_STATE_HIDDEN",
        ] {
            wait_net_wm_state(&x, id, state, false);
        }
        x.conn.map_window(id).unwrap();
        x.conn.flush().unwrap();
        pila.wait("XApp mapped again", |s| {
            x11_window(s, "XApp").is_some_and(|w| w["mapped"] == true)
        })
    };
    let state = withdraw_and_map(&mut pila);
    let window = x11_window(&state, "XApp").unwrap();
    assert_eq!(window["always_on_top"], false);
    assert_eq!(window["all_workspaces"], false);
    // Minimized (hidden in X), withdrawn and mapped again (a tray app's
    // window shown again): not minimized.
    pila.wait_focus("XApp");
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["minimized"] == true)
    });
    wait_net_wm_state(&x, id, "_NET_WM_STATE_HIDDEN", true);
    withdraw_and_map(&mut pila);
    pila.wait_focus("XApp");
}

/// Maximized, fullscreen and modal `_NET_WM_STATE` atoms are also cleared when
/// an X11 window is withdrawn, so remapping it doesn't bring back stale fill
/// or modal state.
#[test]
fn x11_maximized_fullscreen_and_modal_dont_come_back_after_a_withdraw() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (200, 200), 0xff0000);
    pila.wait_focus("XApp");
    pila.combo("Super+m");
    wait_net_wm_state(&x, id, "_NET_WM_STATE_MAXIMIZED_VERT", true);
    wait_net_wm_state(&x, id, "_NET_WM_STATE_MAXIMIZED_HORZ", true);
    pila.combo("Super+f");
    wait_net_wm_state(&x, id, "_NET_WM_STATE_FULLSCREEN", true);
    x.net_wm_state(id, true, &["_NET_WM_STATE_MODAL"]);
    wait_net_wm_state(&x, id, "_NET_WM_STATE_MODAL", true);

    x.conn.unmap_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait("XApp withdrawn", |s| x11_window(s, "XApp").is_none());
    for state in [
        "_NET_WM_STATE_MAXIMIZED_VERT",
        "_NET_WM_STATE_MAXIMIZED_HORZ",
        "_NET_WM_STATE_FULLSCREEN",
        "_NET_WM_STATE_MODAL",
    ] {
        wait_net_wm_state(&x, id, state, false);
    }
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    let state = pila.wait("XApp mapped again", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["mapped"] == true)
    });
    let window = x11_window(&state, "XApp").unwrap();
    assert_eq!(window["maximized"], false);
    assert_eq!(window["fullscreen"], false);
}

/// The states Pila keeps for an X11 window go back to X, so a TOGGLE (which
/// X decides from them: `wmctrl -b toggle,above`) turns them off again and
/// the app shows Pila's; and those an app sets before mapping (`mpv
/// --ontop`, an urgency hint) hold from the start.
#[test]
fn x11_state_toggles_and_states_set_before_mapping_hold() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (200, 200), 0xff0000);
    pila.wait_focus("XApp");
    for (state, field) in [
        ("_NET_WM_STATE_ABOVE", "always_on_top"),
        ("_NET_WM_STATE_STICKY", "all_workspaces"),
    ] {
        let toggle = |x: &X11| x.root_message(id, "_NET_WM_STATE", [2, x.atom(state), 0, 1, 0]);
        toggle(&x);
        pila.wait(state, |s| window_in(s, "XApp").unwrap()[field] == true);
        wait_net_wm_state(&x, id, state, true);
        toggle(&x);
        pila.wait(state, |s| window_in(s, "XApp").unwrap()[field] == false);
        wait_net_wm_state(&x, id, state, false);
    }
    // Pila's own toggle reaches X.
    pila.combo("Super+t");
    wait_net_wm_state(&x, id, "_NET_WM_STATE_ABOVE", true);
    pila.combo("Super+t");
    wait_net_wm_state(&x, id, "_NET_WM_STATE_ABOVE", false);
    // Urgency too, and the focus clears it in X as well.
    let client = pila.client();
    let w = client.window("w").create();
    pila.wait_focus("w");
    let other = x.unmapped_window("Other", (200, 200), 0x0000ff, false);
    x.set_pid_to(other, 1);
    x.conn.map_window(other).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("Other");
    x.root_message(id, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    pila.wait("urgent", |s| {
        window_in(s, "XApp").unwrap()["urgent"] == true
    });
    wait_net_wm_state(&x, id, "_NET_WM_STATE_DEMANDS_ATTENTION", true);
    x.conn.unmap_window(other).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("w");
    client.destroy(w);
    pila.wait_focus("XApp");
    wait_net_wm_state(&x, id, "_NET_WM_STATE_DEMANDS_ATTENTION", false);

    // Set before mapping: above and sticky in `_NET_WM_STATE`, and the
    // urgency hint on a window that starts minimized (one focused can't be
    // urgent).
    let early = x.unmapped_window("Early", (200, 200), 0x00ff00, false);
    x.set_net_wm_state(early, &["_NET_WM_STATE_ABOVE", "_NET_WM_STATE_STICKY"]);
    x.conn.map_window(early).unwrap();
    x.conn.flush().unwrap();
    pila.wait("on top and on all workspaces from the start", |s| {
        window_in(s, "Early")
            .is_some_and(|w| w["always_on_top"] == true && w["all_workspaces"] == true)
    });
    let iconic = x.unmapped_window("Iconic", (200, 200), 0xffff00, false);
    // flags StateHint | UrgencyHint, input, initial_state IconicState.
    x.set_wm_hints(iconic, &[2 | 256, 0, 3, 0, 0, 0, 0, 0, 0]);
    x.conn.map_window(iconic).unwrap();
    x.conn.flush().unwrap();
    pila.wait("urgent from the start", |s| {
        window_in(s, "Iconic").is_some_and(|w| w["urgent"] == true)
    });
}

/// `_NET_WM_STATE` removing fullscreen or maximized from an X11 window that
/// is neither changes nothing, as the same request does for a Wayland
/// window: it jumped to two thirds of the output, centered.
#[test]
fn unfilling_an_x11_window_that_isnt_filled_leaves_it_where_it_is() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (400, 300), 0xff0000);
    let focused = pila.wait_focus("XApp");
    let opened = geometry_in(&focused, "XApp");
    pila.combo("Super+Shift+Right");
    pila.combo("Super+Shift+Down");
    // In the bottom right quarter: both corners moved.
    let moved = pila.wait("snapped", |s| {
        let now = geometry_in(s, "XApp");
        now.0 != opened.0 && now.1 != opened.1
    });
    let before = geometry_in(&moved, "XApp");
    x.net_wm_state(id, false, &["_NET_WM_STATE_FULLSCREEN"]);
    x.net_wm_state(
        id,
        false,
        &[
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_MAXIMIZED_HORZ",
        ],
    );
    pila.stays("where it was", Duration::from_millis(300), |s| {
        geometry_in(s, "XApp") == before
    });
}

/// An X11 window unmaximized and made fullscreen before X has resized it
/// comes back from fullscreen at the size it was unmaximized to, not the
/// maximized size X still had: the size Pila last asked for, as for a
/// Wayland window.
#[test]
fn an_x11_window_unmaximized_then_fullscreen_comes_back_at_its_size() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (400, 300), 0xff0000);
    pila.wait_focus("XApp");
    x.net_wm_state(
        id,
        true,
        &[
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_MAXIMIZED_HORZ",
        ],
    );
    pila.wait("maximized", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["maximized"] == true)
    });
    pila.settle();
    // Both in one go: Pila reads the second before X has the first's size.
    let max = [
        x.atom("_NET_WM_STATE_MAXIMIZED_VERT"),
        x.atom("_NET_WM_STATE_MAXIMIZED_HORZ"),
    ];
    let full = x.atom("_NET_WM_STATE_FULLSCREEN");
    let state = x.atom("_NET_WM_STATE");
    for data in [[0, max[0], max[1], 1, 0], [1, full, 0, 1, 0]] {
        x.conn
            .send_event(
                false,
                x.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ClientMessageEvent::new(32, id, state, data),
            )
            .unwrap();
    }
    x.conn.flush().unwrap();
    pila.wait("fullscreen", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["fullscreen"] == true && w["maximized"] == false)
    });
    x.net_wm_state(id, false, &["_NET_WM_STATE_FULLSCREEN"]);
    pila.wait("back at its size", |s| {
        x11_window(s, "XApp").is_some_and(|w| {
            let (_, _, width, height) = rect(&w["geometry"]);
            w["fullscreen"] == false && (width, height) == (400, 300)
        })
    });
}

/// `_NET_ACTIVE_WINDOW`: an X11 app brings a window of its own to the front
/// while one of its windows has the focus; asked for while another app has
/// it, the window is only marked urgent.
#[test]
fn an_x11_app_activates_its_own_window_and_only_marks_another_urgent() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let first = x.window("First", (200, 200), 0xff0000);
    pila.wait_focus("First");
    let second = x.window("Second", (200, 200), 0x00ff00);
    pila.wait_focus("Second");
    // Source 1 (an application), timestamp, the app's active window.
    x.root_message(first, "_NET_ACTIVE_WINDOW", [1, 0, second, 0, 0]);
    pila.wait_focus("First");

    // Another app (another pid) has the focus.
    let other = x.unmapped_window("Other", (200, 200), 0x0000ff, false);
    x.set_pid_to(other, 1);
    x.conn.map_window(other).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("Other");
    x.root_message(second, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    pila.wait("urgent", |s| {
        window_in(s, "Second").unwrap()["urgent"] == true
    });
    assert_eq!(pila.state()["focused"], "Other");
}

/// Over an X11 window that sets no cursor, X shows Pila's arrow (the theme's;
/// in the tests, which have none, the built-in one of 11x17), not its own.
#[test]
fn an_x11_window_without_a_cursor_shows_pilas_arrow() {
    use x11rb::protocol::xfixes::ConnectionExt as _;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let (wx, wy, ..) = pila.geometry("XApp");
    pila.move_to((wx + 100) as f64, (wy + 100) as f64);
    pila.settle();
    x.conn.xfixes_query_version(5, 0).unwrap().reply().unwrap();
    let started = Instant::now();
    loop {
        let image = x.conn.xfixes_get_cursor_image().unwrap().reply().unwrap();
        if (image.width, image.height, image.xhot, image.yhot) == (11, 17, 0, 0) {
            break;
        }
        assert!(
            started.elapsed() < TIMEOUT,
            "X shows a cursor of {}x{} (hotspot {},{})",
            image.width,
            image.height,
            image.xhot,
            image.yhot
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The output X's RandR has as primary, by name; `None` if it has none.
fn x11_primary(x11: &X11) -> Option<String> {
    use x11rb::protocol::randr::ConnectionExt as _;
    let primary = x11
        .conn
        .randr_get_output_primary(x11.root)
        .unwrap()
        .reply()
        .unwrap()
        .output;
    if primary == x11rb::NONE {
        return None;
    }
    // Gone meanwhile (unplugged): none yet.
    let info = x11
        .conn
        .randr_get_output_info(primary, x11rb::CURRENT_TIME)
        .unwrap()
        .reply()
        .ok()?;
    Some(String::from_utf8(info.name).unwrap())
}

/// Wait for X's primary output to be `name`.
fn wait_x11_primary(pila: &mut TestPila, x11: &X11, name: &str) {
    let started = Instant::now();
    loop {
        let primary = x11_primary(x11);
        if primary.as_deref() == Some(name) {
            return;
        }
        assert!(
            started.elapsed() < TIMEOUT,
            "X's primary output is {primary:?}, not {name}:\n{}",
            pila.log_tail()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The root window's `_NET_WORKAREA` (and whether `_NET_SUPPORTED` lists it).
fn x11_workarea(x: &X11) -> (Vec<u32>, bool) {
    let workarea = x.atom("_NET_WORKAREA");
    let value = |property, kind: AtomEnum| -> Vec<u32> {
        x.conn
            .get_property(false, x.root, property, kind, 0, 1024)
            .unwrap()
            .reply()
            .unwrap()
            .value32()
            .into_iter()
            .flatten()
            .collect()
    };
    let supported = value(x.atom("_NET_SUPPORTED"), AtomEnum::ATOM);
    (
        value(workarea, AtomEnum::CARDINAL),
        supported.contains(&workarea),
    )
}

/// X11 apps (Wine, Qt, Java) learn from `_NET_WORKAREA` what panels leave
/// of the screen, and again as a panel comes and goes.
#[test]
fn x11_apps_see_the_work_area_panels_leave() {
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
    };
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let wait_workarea = |want: [u32; 4]| {
        let started = Instant::now();
        loop {
            let (area, supported) = x11_workarea(&x);
            if area == want && supported {
                return;
            }
            assert!(
                started.elapsed() < TIMEOUT,
                "_NET_WORKAREA {area:?} (supported: {supported}), not {want:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait_workarea([0, 0, 1280, 800]);
    let panel = pila.client();
    let spec = common::protocols::LayerSpec {
        layer: Layer::Top,
        anchor: Anchor::Top | Anchor::Left | Anchor::Right,
        size: (0, 30),
        exclusive_zone: 30,
        ..Default::default()
    };
    let (bar, layer) = panel.layer_surface("bar", &spec, [255, 0, 0, 255]);
    panel.wait_surface_configured(bar);
    wait_workarea([0, 30, 1280, 770]);
    layer.destroy();
    panel.flush();
    wait_workarea([0, 0, 1280, 800]);
}

/// X11 apps (Wine, games) learn from RandR which monitor is primary: the
/// one an `[[output]]` section marks `primary`, else the one at the top left
/// of the layout; one plugged in later becomes it once X knows it, and when
/// it goes, the top left one is again.
#[test]
fn x11_apps_see_the_primary_output() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("B:1280x800,A:1280x800".into()),
        config: "[[output]]\nname = \"B\"\nposition = [1280, 0]\n\n\
                 [[output]]\nname = \"A\"\nposition = [0, 0]\n\n\
                 [[output]]\nname = \"C\"\nprimary = true\n"
            .into(),
        ..Default::default()
    });
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    wait_x11_primary(&mut pila, &x11, "A");
    pila.request(serde_json::json!({ "cmd": "output_add", "spec": "C:800x600" }));
    wait_x11_primary(&mut pila, &x11, "C");
    pila.request(serde_json::json!({ "cmd": "output_remove", "name": "C" }));
    wait_x11_primary(&mut pila, &x11, "A");
}

/// With every output gone X is told nothing (it has no output to make
/// primary); the next one plugged in becomes X's primary.
#[test]
fn with_every_output_gone_x_gets_the_next_one_as_primary() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800".into()),
        ..Default::default()
    });
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    wait_x11_primary(&mut pila, &x11, "A");
    pila.request(serde_json::json!({ "cmd": "output_remove", "name": "A" }));
    pila.wait("no output", |s| {
        s["outputs"].as_array().is_some_and(|o| o.is_empty())
    });
    pila.request(serde_json::json!({ "cmd": "output_add", "spec": "B:800x600" }));
    wait_x11_primary(&mut pila, &x11, "B");
    assert!(pila.alive());
}

/// The XSETTINGS X serves (its manager's `_XSETTINGS_SETTINGS`), each
/// setting's name and its value as text; empty while none.
fn xsettings(x11: &X11) -> std::collections::HashMap<String, String> {
    let mut settings = std::collections::HashMap::new();
    let owner = x11
        .conn
        .get_selection_owner(x11.atom("_XSETTINGS_S0"))
        .unwrap()
        .reply()
        .unwrap()
        .owner;
    if owner == x11rb::NONE {
        return settings;
    }
    let atom = x11.atom("_XSETTINGS_SETTINGS");
    let data = x11
        .conn
        .get_property(false, owner, atom, atom, 0, 16384)
        .unwrap()
        .reply()
        .unwrap()
        .value;
    if data.len() < 12 {
        return settings;
    }
    let little = data[0] == 0;
    let u16_at = |i: usize| {
        let b = [data[i], data[i + 1]];
        if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let u32_at = |i: usize| {
        let b = [data[i], data[i + 1], data[i + 2], data[i + 3]];
        if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let pad = |n: usize| n.div_ceil(4) * 4;
    let count = u32_at(8);
    let mut at = 12;
    for _ in 0..count {
        let kind = data[at];
        let name_len = usize::from(u16_at(at + 2));
        let name = String::from_utf8_lossy(&data[at + 4..at + 4 + name_len]).into_owned();
        at += 4 + pad(name_len) + 4;
        let value = match kind {
            0 => {
                at += 4;
                (u32_at(at - 4) as i32).to_string()
            }
            1 => {
                let len = u32_at(at) as usize;
                let text = String::from_utf8_lossy(&data[at + 4..at + 4 + len]).into_owned();
                at += 4 + pad(len);
                text
            }
            _ => {
                at += 8;
                "color".into()
            }
        };
        settings.insert(name, value);
    }
    settings
}

/// X11 apps (GTK on X) get the cursor theme, its size and the DPI they're
/// drawn at through XSETTINGS, a new cursor theme or size once it's
/// reloaded.
#[test]
fn x11_apps_get_the_cursor_and_dpi_through_xsettings() {
    let mut pila = TestPila::start_with(Options {
        config: "[cursor]\ntheme = \"Adwaita\"\nsize = 32\n".into(),
        ..Default::default()
    });
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    let wanted = |theme: &str, size: &str| {
        std::collections::HashMap::from([
            ("Gtk/CursorThemeName".to_string(), theme.to_string()),
            ("Gtk/CursorThemeSize".to_string(), size.to_string()),
            ("Xft/DPI".to_string(), (96 * 1024).to_string()),
        ])
    };
    let started = Instant::now();
    while xsettings(&x11) != wanted("Adwaita", "32") {
        assert!(
            started.elapsed() < TIMEOUT,
            "XSETTINGS: {:?}",
            xsettings(&x11)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    pila.write_config("[cursor]\ntheme = \"Breeze\"\nsize = 48\n");
    let started = Instant::now();
    while xsettings(&x11) != wanted("Breeze", "48") {
        assert!(
            started.elapsed() < TIMEOUT,
            "XSETTINGS after a reload: {:?}",
            xsettings(&x11)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An X11 app launched on one workspace whose window maps after the user
/// went to another opens it where it was launched: its window brings the
/// launch's token in `_NET_STARTUP_ID` (from `DESKTOP_STARTUP_ID`).
#[test]
fn an_x11_window_opens_on_the_workspace_it_was_launched_from() {
    let mut pila = TestPila::with_config(
        "[bindings]\n\"Mod+x\" = \"spawn printf %s \\\"$DESKTOP_STARTUP_ID\\\" > $XDG_RUNTIME_DIR/token\"\n",
    );
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    pila.combo("Super+x");
    let token = pila.wait_file("token");
    pila.combo("Super+2");
    pila.wait("on workspace 2", |s| s["workspace"] == 2);
    let id = x.unmapped_window("Slow", (300, 200), 0xff0000, false);
    let startup_id = x.atom("_NET_STARTUP_ID");
    let utf8 = x.atom("UTF8_STRING");
    x.conn
        .change_property8(PropMode::REPLACE, id, startup_id, utf8, token.as_bytes())
        .unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    let state = pila.wait("the window on workspace 1", |s| {
        x11_window(s, "Slow").is_some_and(|w| w["workspace"] == 1)
    });
    assert_eq!(state["workspace"], 2, "{state}");
}

#[test]
fn xwayland_starts_with_no_signals_blocked() {
    let mut pila = TestPila::start();
    if X11::connect(&mut pila).is_none() {
        return;
    }
    // Xwayland blocks signals for a moment of its own while it starts; a
    // mask inherited from pila stays.
    let pid = xwayland_pid(&pila);
    let started = Instant::now();
    loop {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let blocked = status.lines().find(|l| l.starts_with("SigBlk:")).unwrap();
        if blocked.ends_with("0000000000000000") {
            break;
        }
        assert!(started.elapsed() < TIMEOUT, "{blocked}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Pila holds an X display from startup and starts Xwayland only when an
/// X11 app connects to it; the session doesn't wait for X.
#[test]
fn xwayland_starts_when_an_x11_app_connects() {
    if !xwayland_installed() {
        return;
    }
    let mut pila = TestPila::start_with(Options {
        command: Some("echo $DISPLAY $XAUTHORITY > $XDG_RUNTIME_DIR/ran".into()),
        ..Options::default()
    });
    let display = reserved_display(&mut pila);
    let xauthority = pila.state()["xauthority"].as_str().unwrap().to_string();
    assert_eq!(
        pila.wait_file("ran").trim(),
        format!("{display} {xauthority}")
    );
    pila.stays(
        "no Xwayland until an X11 app comes",
        Duration::from_millis(500),
        |s| s["xwayland_running"] == false,
    );
    assert_eq!(find_xwayland(&pila), None);
    let x11 = X11::connect(&mut pila).unwrap();
    x11.window("first", (200, 200), 0xff0000);
    pila.wait("its window", |s| x11_window(s, "first").is_some());
    assert!(pila.state()["xwayland_running"] == true);
    xwayland_pid(&pila);
}

/// The reserved display listens only on its socket file, whose permissions
/// keep other users out, never on an abstract socket, which any process in
/// the network namespace reaches: a Flatpak with network access and no X11
/// permission, or another user, would get the clipboard and XTEST into X11
/// apps. X11 apps still connect, through the file.
#[test]
fn the_x11_display_has_no_abstract_socket() {
    if !xwayland_installed() {
        return;
    }
    let mut pila = TestPila::start();
    let display = reserved_display(&mut pila);
    let file = format!("/tmp/.X11-unix/X{}", &display[1..]);
    let unix = std::fs::read_to_string("/proc/net/unix").unwrap();
    let names: Vec<&str> = unix
        .lines()
        .filter_map(|line| line.split_whitespace().nth(7))
        .collect();
    assert!(names.contains(&file.as_str()), "no socket file {file}");
    let abstract_name = format!("@{file}");
    assert!(
        !names.contains(&abstract_name.as_str()),
        "the display listens on {abstract_name}"
    );
    let x11 = X11::connect(&mut pila).unwrap();
    x11.window("through-the-file", (200, 200), 0xff0000);
    pila.wait("its window", |s| {
        x11_window(s, "through-the-file").is_some()
    });
}

/// With `idle-timeout`, Xwayland stops once its last X11 client leaves, and
/// the next one starts it again on the same display, time after time.
#[test]
fn xwayland_stops_when_idle_if_asked() {
    if !xwayland_installed() {
        return;
    }
    let mut pila = TestPila::start_with(Options {
        config: "[xwayland]\nidle-timeout = 1\n".into(),
        ..Options::default()
    });
    let display = reserved_display(&mut pila);
    let mut files = Vec::new();
    for round in 0..3 {
        let x11 = X11::connect(&mut pila).unwrap();
        let class = format!("round{round}");
        x11.window(&class, (200, 200), 0xff0000);
        pila.wait("the window", |s| x11_window(s, &class).is_some());
        // A window open: it keeps running past the timeout.
        pila.stays(
            "Xwayland running with a window",
            Duration::from_millis(1500),
            |s| s["xwayland_running"] == true,
        );
        drop(x11);
        pila.wait("Xwayland stopped", |s| {
            s["xwayland_running"] == false && x11_window(s, &class).is_none()
        });
        let started = Instant::now();
        while find_xwayland(&pila).is_some() {
            assert!(started.elapsed() < TIMEOUT, "Xwayland's process stays");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(reserved_display(&mut pila), display);
        let socket = format!("/tmp/.X11-unix/X{}", &display[1..]);
        assert!(std::path::Path::new(&socket).exists(), "{socket} gone");
        files.push(open_files(&pila));
    }
    // Nothing left behind by each Xwayland (its sockets, the idle checks').
    assert_eq!(files[1], files[2], "{files:?}");
}

/// An X11 client with no window (a settings daemon) keeps Xwayland running.
#[test]
fn an_x11_client_without_windows_keeps_xwayland_running() {
    if !xwayland_installed() {
        return;
    }
    let mut pila = TestPila::start_with(Options {
        config: "[xwayland]\nidle-timeout = 1\n".into(),
        ..Options::default()
    });
    let x11 = X11::connect(&mut pila).unwrap();
    pila.wait("Xwayland up", |s| s["xwayland_running"] == true);
    pila.stays(
        "Xwayland running for a client",
        Duration::from_millis(2500),
        |s| s["xwayland_running"] == true,
    );
    drop(x11);
    pila.wait("Xwayland stopped", |s| s["xwayland_running"] == false);
}

#[test]
fn xwayland_comes_back_after_a_crash() {
    let mut pila = TestPila::start();
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    x11.window("old", (200, 200), 0xff0000);
    pila.wait("the window", |s| x11_window(s, "old").is_some());
    let pid = xwayland_pid(&pila);
    // SAFETY: only a signal, to a process of this test's.
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGKILL) }, 0);
    pila.wait("its windows gone", |s| x11_window(s, "old").is_none());
    // Gone: its connection closes as it starts exiting, so the process may
    // take a moment more under load. Another may run already: a connection of
    // Pila's own (the primary output, the work area) left waiting starts it.
    let started = Instant::now();
    while is_xwayland_of(&pila, pid) {
        assert!(started.elapsed() < TIMEOUT, "the killed Xwayland stays");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Started again by the next X11 app, on the same display.
    let x11 = X11::connect(&mut pila).unwrap();
    x11.window("new", (200, 200), 0xff0000);
    pila.wait("a window on the new one", |s| {
        x11_window(s, "new").is_some()
    });
    assert_ne!(xwayland_pid(&pila), pid);
}

/// An Xwayland that hangs, not dying, with Pila waiting for its answer (a
/// window's new title) is ended: Pila goes on, with its Wayland windows, and
/// the next X11 app starts another.
#[test]
fn xwayland_hanging_with_pila_waiting_for_it_is_ended() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("old", (200, 200), 0xff0000);
    pila.wait("the window", |s| x11_window(s, "old").is_some());
    let client = pila.client();
    client.window("wayland").create();
    pila.settle();
    let xwayland = xwayland_pid(&pila) as i32;
    let signal = |pid: i32, signal| {
        // SAFETY: only signals, to processes of this test's.
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
    };
    // Pila hears of the title only once X can't say what it is.
    let pid = pila.pid() as i32;
    signal(pid, libc::SIGSTOP);
    x.conn
        .change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"new",
        )
        .unwrap();
    x.conn.get_input_focus().unwrap().reply().unwrap();
    signal(xwayland, libc::SIGSTOP);
    signal(pid, libc::SIGCONT);
    pila.wait("the X11 window gone", |s| x11_window(s, "old").is_none());
    assert!(pila.log().contains("Xwayland hangs with Pila waiting"));
    assert!(pila.window("wayland")["mapped"].as_bool().unwrap());
    let x = X11::connect(&mut pila).unwrap();
    x.window("after", (200, 200), 0xff0000);
    pila.wait("a window on the next one", |s| {
        x11_window(s, "after").is_some()
    });
}

/// One that hangs with nothing waiting for it is left alone, with its apps:
/// it may go on.
#[test]
fn xwayland_hanging_with_nothing_waiting_for_it_is_left_alone() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("app", (200, 200), 0xff0000);
    pila.wait("the window", |s| x11_window(s, "app").is_some());
    pila.settle();
    let pid = xwayland_pid(&pila);
    // As it starts, X tells Pila of its outputs, maybe after the window, and
    // Pila asks it which is the primary one.
    pila.stop_not_waited_for(pid as i32);
    pila.stays("the X11 window there", Duration::from_secs(7), |s| {
        x11_window(s, "app").is_some()
    });
    // SAFETY: only signals, to a process of this test's.
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGCONT) }, 0);
    x.window("another", (200, 200), 0xff0000);
    pila.wait("its app going on", |s| x11_window(s, "another").is_some());
    assert_eq!(xwayland_pid(&pila), pid);
}

/// An Xwayland that dies as it starts, before taking the connection Pila
/// makes on its event loop, doesn't leave Pila waiting for it; nor is that
/// connection an app's: Xwayland isn't started again for it.
#[test]
fn pilas_own_x_connections_end_with_xwayland() {
    if !xwayland_installed() || !installed("python3") {
        return;
    }
    let real = real_xwayland();
    // The real one, but listening on a socket nobody knows: once the app's
    // connection and then Pila's wait on those it was given, it dies.
    let (bin, env) = fake_xwayland(
        "xwayland-deaf",
        &format!(
            r#"#!/usr/bin/env python3
import os, select, socket, subprocess, sys

args, here = sys.argv[1:], os.path.dirname(sys.argv[0])
if os.path.exists(here + "/died"):
    os.execv({real:?}, ["Xwayland", *args])
unknown = socket.socket(socket.AF_UNIX)
unknown.bind(here + "/unknown")
unknown.listen()
given = []
for i, arg in enumerate(args):
    if arg == "-listenfd":
        fd = int(args[i + 1])
        given.append(socket.socket(fileno=os.dup(fd)))
        os.dup2(unknown.fileno(), fd, inheritable=True)
xwayland = subprocess.Popen([{real:?}, *args], close_fds=False)
app = given[0].accept()
select.select(given, [], [])
open(here + "/died", "w").close()
xwayland.kill()
"#
        ),
    );
    let mut pila = TestPila::start_with(Options {
        env,
        ..Options::default()
    });
    let display = reserved_display(&mut pila);
    let number = display[1..].parse().unwrap();
    let cookie = cookie(&pila.state());
    let _app = pila::xauth::connect(number, &cookie);
    let started = Instant::now();
    while !bin.join("died").exists() {
        assert!(started.elapsed() < TIMEOUT, "Pila never connected");
        std::thread::sleep(Duration::from_millis(10));
    }
    pila.wait_log("Xwayland died");
    // A new start would come at once.
    std::thread::sleep(Duration::from_millis(300));
    let starts = pila.log().matches("starting Xwayland").count();
    assert_eq!(starts, 1, "started again for no app");
    let x = X11::connect(&mut pila).unwrap();
    x.window("after", (200, 200), 0xff0000);
    pila.wait("a window on the next one", |s| {
        x11_window(s, "after").is_some()
    });
}

/// An Xwayland that dies while its window manager asks it for the primary
/// output, just changed, ends X11 apps, not Pila; the next app starts it again.
#[test]
fn xwayland_dying_as_its_primary_output_changes_doesnt_end_pila() {
    if !xwayland_installed() || !installed("python3") {
        return;
    }
    let real = real_xwayland();
    // The real one, but for its window manager's connection going through
    // here: the first time it asks for the outputs (RRGetScreenResourcesCurrent,
    // minor opcode 25 and 8 bytes), which it does only for the primary's name,
    // the server dies instead.
    let (bin, env) = fake_xwayland(
        "xwayland-primary",
        &format!(
            r#"#!/usr/bin/env python3
import os, socket, struct, subprocess, sys, threading

args, died = sys.argv[1:], os.path.join(os.path.dirname(sys.argv[0]), "died")
if os.path.exists(died):
    os.execv({real:?}, ["Xwayland", *args])
wm = args.index("-wm") + 1
pila = socket.socket(fileno=int(args[wm]))
server, theirs = socket.socketpair()
theirs.set_inheritable(True)
args[wm] = str(theirs.fileno())
xwayland = subprocess.Popen([{real:?}, *args], close_fds=False)
theirs.close()

def answers():
    while data := server.recv(65536):
        pila.sendall(data)
    os._exit(1)

def exactly(size):
    data = b""
    while len(data) < size:
        more = pila.recv(size - len(data))
        if not more:
            xwayland.kill()
            os._exit(1)
        data += more
    return data

threading.Thread(target=answers, daemon=True).start()
setup = exactly(12)
name, data = struct.unpack("=HH", setup[6:10])
server.sendall(setup + exactly((name + 3 & ~3) + (data + 3 & ~3)))
while True:
    request = exactly(4)
    size = struct.unpack("=H", request[2:])[0]
    if size == 0:
        request += exactly(4)
        size = struct.unpack("=I", request[4:])[0]
    request += exactly(size * 4 - len(request))
    if request[0] >= 128 and request[1] == 25 and len(request) == 8:
        open(died, "w").close()
        xwayland.kill()
        os._exit(1)
    server.sendall(request)
"#
        ),
    );
    let died = bin.join("died");
    let mut pila = TestPila::start_with(Options {
        env,
        ..Options::default()
    });
    let display = reserved_display(&mut pila);
    // Starts it; whether it gets in before the server dies doesn't matter.
    let number = display[1..].parse().unwrap();
    let cookie = cookie(&pila.state());
    let _app = pila::xauth::connect(number, &cookie);
    let started = Instant::now();
    while !died.exists() {
        assert!(started.elapsed() < TIMEOUT, "never asked for the outputs");
        std::thread::sleep(Duration::from_millis(10));
    }
    pila.wait_log("Xwayland died");
    let x = X11::connect(&mut pila).unwrap();
    x.window("after", (200, 200), 0xff0000);
    pila.wait("a window on the next one", |s| {
        x11_window(s, "after").is_some()
    });
}

/// Two Pilas starting at once never both take the display an X server that's
/// gone left locked: apps of one would reach the other's Xwayland, which
/// refuses their cookie.
#[test]
fn a_display_left_locked_goes_to_one_pila() {
    use smithay::xwayland::XWaylandDisplay;
    // Its own, past the ones Pila looks through (0 to 32).
    let display = 1000 + std::process::id();
    let lock = format!("/tmp/.X{display}-lock");
    // Made by the first Pila that reserves a display.
    drop(TestPila::start());
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    for _ in 0..300 {
        std::fs::write(&lock, format!("{:>10}\n", gone.id())).unwrap();
        let start = std::sync::Barrier::new(6);
        let taken: Vec<_> = std::thread::scope(|scope| {
            let takers: Vec<_> = (0..6)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        XWaylandDisplay::new(Some(display), false)
                    })
                })
                .collect();
            takers
                .into_iter()
                .filter_map(|taker| taker.join().unwrap().ok())
                .collect()
        });
        let count = taken.len();
        drop(taken);
        let _ = std::fs::remove_file(&lock);
        assert_eq!(count, 1, "took the display");
    }
}

/// Whether the X socket of `display` (`:n`) is there.
/// Xwayland runs with `-auth`: a client without the cookie Pila gave its
/// apps (another user, a sandbox without X11 permission that reached the
/// socket) is refused, even while Xwayland runs.
#[test]
fn the_x11_display_takes_only_its_cookie() {
    let mut pila = TestPila::start();
    let Some(_x11) = X11::connect(&mut pila) else {
        return;
    };
    let state = pila.state();
    let display = state["xwayland"].as_u64().unwrap() as u32;
    assert!(pila::xauth::connect(display, &[]).is_err(), "no cookie");
    let mut wrong = cookie(&state);
    wrong[0] ^= 0xff;
    assert!(
        pila::xauth::connect(display, &wrong).is_err(),
        "a wrong one"
    );
    let path = state["xauthority"].as_str().unwrap();
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(path).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600, "{path} is the user's alone");
}

/// An X11 app Pila starts gets in with the cookie, through libXau's reading
/// of `XAUTHORITY` (xdpyinfo, as any Xlib app).
#[test]
fn an_x11_app_pila_starts_gets_in() {
    if !xwayland_installed() || !installed("xdpyinfo") {
        return;
    }
    let pila = TestPila::start_with(Options {
        command: Some(
            "xdpyinfo > $XDG_RUNTIME_DIR/info 2>&1; echo $? > $XDG_RUNTIME_DIR/ran".into(),
        ),
        ..Options::default()
    });
    let status = pila.wait_file("ran");
    let info = pila.wait_file("info");
    assert_eq!(status.trim(), "0", "{info}");
    assert!(info.contains("name of display"), "{info}");
}

/// Its cookie goes with the display: the file is gone once Pila lets the
/// display go, and turned on again, the display gets a new one.
#[test]
fn the_cookie_goes_with_the_display() {
    if !xwayland_installed() {
        return;
    }
    let mut pila = TestPila::start();
    let state = pila.wait("a reserved X11 display", |s| s["xwayland"].is_number());
    let path = state["xauthority"].as_str().unwrap().to_string();
    let first = cookie(&state);
    pila.write_config("[xwayland]\nenabled = false\n");
    pila.wait("the display given back", |s| s["xwayland"].is_null());
    assert!(!std::path::Path::new(&path).exists(), "{path} stays");
    pila.write_config("");
    let state = pila.wait("a reserved X11 display", |s| s["xwayland"].is_number());
    assert_ne!(cookie(&state), first);
}

fn x_socket_exists(display: &str) -> bool {
    std::path::Path::new(&format!("/tmp/.X11-unix/X{}", &display[1..])).exists()
}

/// `[xwayland] enabled = false`: no display reserved, no `DISPLAY` for what
/// Pila starts, no Xwayland.
#[test]
fn xwayland_can_be_turned_off() {
    if !xwayland_installed() {
        return;
    }
    let mut pila = TestPila::start_with(Options {
        config: "[xwayland]\nenabled = false\n".into(),
        command: Some("echo \"[$DISPLAY][$XAUTHORITY]\" > $XDG_RUNTIME_DIR/ran".into()),
        env: vec![("XAUTHORITY".into(), "/somewhere/else".into())],
        ..Options::default()
    });
    assert_eq!(pila.wait_file("ran").trim(), "[][]");
    assert!(pila.state()["xwayland"].is_null());
    assert!(pila.state()["xauthority"].is_null());
    assert!(pila.log().contains("Xwayland is turned off"));
    assert_eq!(find_xwayland(&pila), None);
}

/// Turned on, the display is reserved at once; turned off with no X11 app,
/// it's given back at once.
#[test]
fn xwayland_turned_on_and_off_on_save() {
    if !xwayland_installed() {
        return;
    }
    let mut pila = TestPila::with_config("[xwayland]\nenabled = false\n");
    assert!(pila.state()["xwayland"].is_null());
    pila.write_config("[xwayland]\nenabled = true\n");
    pila.wait_log("config reloaded");
    let display = reserved_display(&mut pila);
    assert!(x_socket_exists(&display));
    pila.write_config("[xwayland]\nenabled = false\n");
    pila.wait("the display given back", |s| s["xwayland"].is_null());
    assert!(!x_socket_exists(&display), "{display}'s socket stays");
    // And on again: an X11 app runs.
    pila.write_config("");
    let x11 = X11::connect(&mut pila).unwrap();
    x11.window("x", (200, 200), 0xff0000);
    pila.wait("its window", |s| x11_window(s, "x").is_some());
}

/// Turned off while X11 apps run, Xwayland stays for them; once it stops
/// (here for being idle) it isn't started again, and new programs get no
/// `DISPLAY` meanwhile.
#[test]
fn xwayland_turned_off_while_running_stays_for_its_apps() {
    if !xwayland_installed() {
        return;
    }
    let bind = "[bindings]\n\"Mod+x\" = \"spawn echo [$DISPLAY] > $XDG_RUNTIME_DIR/env\"\n";
    let mut pila = TestPila::with_config(bind);
    let x11 = X11::connect(&mut pila).unwrap();
    x11.window("x", (200, 200), 0xff0000);
    pila.wait("its window", |s| x11_window(s, "x").is_some());
    let display = reserved_display(&mut pila);
    pila.write_config(&format!(
        "{bind}[xwayland]\nenabled = false\nidle-timeout = 1\n"
    ));
    pila.wait_log("config reloaded");
    pila.stays(
        "Xwayland running for its window",
        Duration::from_millis(1500),
        |s| s["xwayland_running"] == true && x11_window(s, "x").is_some(),
    );
    pila.combo("Super+x");
    assert_eq!(pila.wait_file("env").trim(), "[]");
    drop(x11);
    pila.wait("Xwayland stopped and the display given back", |s| {
        s["xwayland_running"] == false && s["xwayland"].is_null()
    });
    assert!(!x_socket_exists(&display), "{display}'s socket stays");
}

/// The windows X11 apps read off the root (`_NET_CLIENT_LIST` and
/// `_NET_CLIENT_LIST_STACKING`, as pagers and taskbars do), once each.
fn x11_client_list(x: &X11, name: &str) -> Vec<u32> {
    let atom = x.atom(name);
    let reply = x
        .conn
        .get_property(false, x.root, atom, AtomEnum::WINDOW, 0, 1024)
        .unwrap()
        .reply()
        .unwrap();
    reply.value32().into_iter().flatten().collect()
}

/// An X11 window minimized just as it opened (not raised since) and brought
/// back is on top in X as it is in Pila: X hands it the clicks Pila shows it
/// taking. The client lists name each window once.
#[test]
fn an_x11_window_minimized_as_it_opened_comes_back_on_top_in_x_too() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let a = x.window("A", (300, 200), 0xff0000);
    pila.wait_focus("A");
    let b = x.window("B", (300, 200), 0x00ff00);
    pila.wait_focus("B");
    wait_x_stacking_agrees(&mut pila, &x);
    for list in ["_NET_CLIENT_LIST", "_NET_CLIENT_LIST_STACKING"] {
        let mut windows = x11_client_list(&x, list);
        windows.sort_unstable();
        assert_eq!(windows, [a, b], "{list}");
    }
    pila.combo("Super+n");
    pila.wait("B minimized", |s| {
        x11_window(s, "B").is_some_and(|w| w["minimized"] == true)
    });
    wait_x_stacking_agrees(&mut pila, &x);
    pila.combo("Super+Tab");
    pila.wait("B back", |s| s["focused"] == "B" && s["switch"].is_null());
    wait_x_stacking_agrees(&mut pila, &x);
}

/// An X11 window that opens under one kept on top, then goes fullscreen,
/// goes above it in X too, as it does in Pila (`kept_on_top`): X hands it
/// the clicks Pila shows it taking.
#[test]
fn an_x11_window_opened_under_one_on_top_goes_above_it_in_x_when_fullscreen() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let a = x.window("A", (300, 200), 0xff0000);
    pila.wait_focus("A");
    x.net_wm_state(a, true, &["_NET_WM_STATE_ABOVE"]);
    pila.wait("A on top", |s| {
        x11_window(s, "A").is_some_and(|w| w["always_on_top"] == true)
    });
    let b = x.window("B", (300, 200), 0x00ff00);
    pila.wait_focus("B");
    wait_x_stacking_agrees(&mut pila, &x);
    x.net_wm_state(b, true, &["_NET_WM_STATE_FULLSCREEN"]);
    pila.wait("B fullscreen above A", |s| {
        let stack = |class| x11_window(s, class).and_then(|w| w["stack"].as_u64());
        x11_window(s, "B").is_some_and(|w| w["fullscreen"] == true) && stack("B") > stack("A")
    });
    wait_x_stacking_agrees(&mut pila, &x);
}

/// X's stacking order of the X11 windows follows Pila's through whatever
/// changes it: windows opening, clicked, cycled through, minimized and
/// brought back, kept on top, on another workspace and back, lowered, a
/// dialog over its window and a menu over all.
#[test]
fn x_stacks_x11_windows_as_pila_does() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let a = x.window("A", (300, 200), 0xff0000);
    pila.wait_focus("A");
    let b = x.window("B", (300, 200), 0x00ff00);
    pila.wait_focus("B");
    let c = x.window("C", (300, 200), 0x0000ff);
    pila.wait_focus("C");
    // Apart, so that each can be clicked.
    for (id, at) in [(a, (100, 100)), (b, (500, 150)), (c, (900, 200))] {
        x.conn
            .configure_window(id, &ConfigureWindowAux::new().x(at.0).y(at.1))
            .unwrap();
    }
    x.conn.flush().unwrap();
    pila.wait("apart", |s| {
        x11_window(s, "C").is_some_and(|w| w["geometry"]["x"] == 900)
    });
    wait_x_stacking_agrees(&mut pila, &x);
    let click = |pila: &mut TestPila, class: &str, button: &str| {
        let (gx, gy, ..) = rect(&x11_window(&pila.state(), class).unwrap()["geometry"]);
        pila.move_to(gx as f64 + 10.0, gy as f64 + 10.0);
        pila.click(button);
    };
    click(&mut pila, "A", "left");
    pila.wait_focus("A");
    wait_x_stacking_agrees(&mut pila, &x);
    let client = pila.client();
    client.window("w").size(200, 200).create();
    pila.wait_focus("w");
    wait_x_stacking_agrees(&mut pila, &x);
    pila.combo("Super+Tab");
    pila.wait("A again", |s| s["focused"] == "A" && s["switch"].is_null());
    wait_x_stacking_agrees(&mut pila, &x);
    // Minimized and brought back.
    pila.combo("Super+n");
    pila.wait("A minimized", |s| {
        x11_window(s, "A").is_some_and(|w| w["minimized"] == true)
    });
    wait_x_stacking_agrees(&mut pila, &x);
    pila.combo("Super+Tab");
    pila.wait("A back", |s| s["focused"] == "A" && s["switch"].is_null());
    wait_x_stacking_agrees(&mut pila, &x);
    // Kept on top, then another one clicked.
    x.net_wm_state(b, true, &["_NET_WM_STATE_ABOVE"]);
    pila.wait("B on top", |s| {
        x11_window(s, "B").is_some_and(|w| w["always_on_top"] == true)
    });
    wait_x_stacking_agrees(&mut pila, &x);
    click(&mut pila, "C", "left");
    pila.wait_focus("C");
    wait_x_stacking_agrees(&mut pila, &x);
    x.net_wm_state(b, false, &["_NET_WM_STATE_ABOVE"]);
    pila.wait("B not on top", |s| {
        x11_window(s, "B").is_some_and(|w| w["always_on_top"] == false)
    });
    // Another workspace and back.
    pila.combo("Super+Page_Down");
    pila.wait("on workspace 2", |s| {
        x11_window(s, "A").is_some_and(|w| w["mapped"] == false)
    });
    pila.combo("Super+Page_Up");
    pila.wait("back on workspace 1", |s| {
        x11_window(s, "A").is_some_and(|w| w["mapped"] == true)
    });
    wait_x_stacking_agrees(&mut pila, &x);
    // And back with one on all workspaces: those coming back go above it.
    x.net_wm_state(b, true, &["_NET_WM_STATE_STICKY"]);
    pila.wait("B on all workspaces", |s| {
        x11_window(s, "B").is_some_and(|w| w["all_workspaces"] == true)
    });
    click(&mut pila, "A", "left");
    pila.wait_focus("A");
    pila.combo("Super+Page_Down");
    pila.wait("on workspace 2", |s| {
        x11_window(s, "A").is_some_and(|w| w["mapped"] == false)
    });
    pila.combo("Super+Page_Up");
    pila.wait("back on workspace 1", |s| {
        x11_window(s, "A").is_some_and(|w| w["mapped"] == true) && s["focused"] == "A"
    });
    wait_x_stacking_agrees(&mut pila, &x);
    x.net_wm_state(b, false, &["_NET_WM_STATE_STICKY"]);
    pila.wait("B on one workspace", |s| {
        x11_window(s, "B").is_some_and(|w| w["all_workspaces"] == false)
    });
    // One behind maximized by its app, and restored.
    click(&mut pila, "C", "left");
    pila.wait_focus("C");
    let maximized = [
        "_NET_WM_STATE_MAXIMIZED_VERT",
        "_NET_WM_STATE_MAXIMIZED_HORZ",
    ];
    x.net_wm_state(b, true, &maximized);
    pila.wait("B maximized", |s| {
        x11_window(s, "B").is_some_and(|w| w["maximized"] == true)
    });
    wait_x_stacking_agrees(&mut pila, &x);
    // Drawn at each size, which Xwayland does later than Pila gives it: B's
    // large buffer, come after it was restored, took the click on C (CI).
    // Within C, away from the pointer.
    pila.wait_pixel(1100.0, 350.0, [0, 255, 0, 255]);
    x.net_wm_state(b, false, &maximized);
    pila.wait("B restored", |s| {
        x11_window(s, "B").is_some_and(|w| w["maximized"] == false && w["geometry"]["w"] == 300)
    });
    pila.wait_pixel(1100.0, 350.0, [0, 0, 255, 255]);
    wait_x_stacking_agrees(&mut pila, &x);
    click(&mut pila, "C", "left");
    pila.wait_focus("C");
    // Lowered by a middle click on its title bar.
    let (gx, gy, ..) = rect(&x11_window(&pila.state(), "C").unwrap()["geometry"]);
    pila.move_to(gx as f64 + 40.0, gy as f64 - 10.0);
    pila.click("middle");
    pila.wait("C at the bottom", |s| {
        stacking(s).first().map(String::as_str) == Some("C")
    });
    wait_x_stacking_agrees(&mut pila, &x);
    // A dialog over its window.
    let dialog = x.unmapped_window("Dialog", (100, 100), 0xffff00, false);
    x.set_transient_for(dialog, c);
    x.conn.map_window(dialog).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("Dialog");
    wait_x_stacking_agrees(&mut pila, &x);
    click(&mut pila, "A", "left");
    pila.wait_focus("A");
    click(&mut pila, "C", "left");
    pila.wait_focus("C");
    wait_x_stacking_agrees(&mut pila, &x);
    // A menu over all, and a window raised while it shows.
    x.menu((600, 400), (100, 100));
    pila.wait("the menu", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["override_redirect"] == true && w["mapped"] == true)
    });
    wait_x_stacking_agrees(&mut pila, &x);
    click(&mut pila, "B", "left");
    pila.wait_focus("B");
    wait_x_stacking_agrees(&mut pila, &x);
}

/// A hidden X11 window (minimized, or on another workspace) goes to the
/// bottom of X's stack: else, kept at its place there, it would still get
/// the pointer's events over the window below it that Pila shows (hover,
/// tooltips, the wheel, drops), as long as the focus went elsewhere and
/// that window was never raised.
#[test]
fn a_hidden_x11_window_gets_no_pointer_events_over_the_one_below() {
    // Minimized, then sent to another workspace.
    for hide in ["Super+n", "Super+Shift+2"] {
        hidden_x11_window_over_another(hide);
    }
}

/// C (X11) over B (X11), a Wayland window w focused after B and before C:
/// C hidden with `hide` gives the focus to w, and B stays below in X unless
/// Pila tells X otherwise. The pointer over both reaches B, never C.
fn hidden_x11_window_over_another(hide: &str) {
    use x11rb::protocol::xproto::ChangeWindowAttributesAux;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let b = x.window("B", (300, 200), 0x00ff00);
    pila.wait_focus("B");
    let client = pila.client();
    client.window("w").size(100, 100).create();
    pila.wait_focus("w");
    let c = x.window("C", (300, 200), 0x0000ff);
    pila.wait_focus("C");
    let pointer = EventMask::ENTER_WINDOW | EventMask::POINTER_MOTION | EventMask::STRUCTURE_NOTIFY;
    for (id, at) in [(b, (100, 50)), (c, (200, 100))] {
        x.conn
            .configure_window(id, &ConfigureWindowAux::new().x(at.0).y(at.1))
            .unwrap();
        // Checked: X reports the pointer's events before the test moves it.
        x.conn
            .change_window_attributes(id, &ChangeWindowAttributesAux::new().event_mask(pointer))
            .unwrap()
            .check()
            .unwrap();
    }
    pila.wait("placed, w away from both", |s| {
        x11_window(s, "C").is_some_and(|w| w["geometry"]["x"] == 200)
            && x11_window(s, "B").is_some_and(|w| w["geometry"]["x"] == 100)
            && window_in(s, "w").is_some_and(|w| {
                let (wx, wy, ..) = rect(&w["geometry"]);
                wx > 500 || wy > 300
            })
    });
    pila.combo(hide);
    pila.wait("C hidden, the focus on w", |s| {
        x11_window(s, "C").is_some_and(|w| w["mapped"] == false) && s["focused"] == "w"
    });
    pila.settle();
    x.pump();
    x.events.borrow_mut().clear();
    let pointer_on = |id: u32| {
        move |e: &Event| match e {
            Event::EnterNotify(n) => n.event == id,
            Event::MotionNotify(n) => n.event == id,
            _ => false,
        }
    };
    // Over both, where only B shows.
    pila.move_to(300.0, 180.0);
    pila.move_to(310.0, 190.0);
    x.wait_event("the pointer over B", pointer_on(b));
    pila.settle();
    x.pump();
    assert!(
        !x.events.borrow().iter().any(pointer_on(c)),
        "the hidden C got the pointer's events over B ({hide})"
    );
}

#[test]
fn an_x11_window_is_managed_by_its_wm_class() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    let state = pila.wait("the X11 window", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["mapped"] == true)
    });
    let w = x11_window(&state, "XApp").unwrap();
    assert_eq!((rect(&w["geometry"]).2, rect(&w["geometry"]).3), (300, 200));
    assert_eq!(w["title"], "XApp");
    pila.wait_focus("XApp");
    pila.settle();
    let (gx, gy, ..) = rect(&w["geometry"]);
    // Xwayland draws the content. Without a GPU (CI's container, or software
    // rendering here) it may never present the window's background, so it's only
    // checked with one (pila's side, mapping the window, is checked above anyway).
    let software = std::env::var_os("PILA_HEADLESS_DEVICE").is_some_and(|d| d == "software");
    if std::env::var_os("CI").is_none() && !software {
        pila.wait_pixel((gx + 150) as f64, (gy + 100) as f64, [255, 0, 0, 255]);
    }
}

#[test]
fn keys_reach_the_focused_x11_window() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));
    pila.key("a");
    // X keycode = evdev + 8: a is 38.
    x.wait_event(
        "the key",
        |e| matches!(e, Event::KeyPress(k) if k.detail == 38),
    );
}

#[test]
fn mod_shift_q_asks_an_x11_window_to_close() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    pila.combo("Super+Shift+q");
    let delete = x.atom("WM_DELETE_WINDOW");
    x.wait_event(
        "WM_DELETE_WINDOW",
        |e| matches!(e, Event::ClientMessage(m) if m.data.as_data32()[0] == delete),
    );
}

/// An X11 app that takes `_NET_WM_PING` and doesn't answer is marked not
/// responding until it answers, and asked again on a close request; one
/// that doesn't take it isn't asked.
#[test]
fn an_x11_app_that_doesnt_answer_a_ping_is_marked_not_responding() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.unmapped_window("Hung", (300, 200), 0xff0000, false);
    let protocols = [x.atom("WM_DELETE_WINDOW"), x.atom("_NET_WM_PING")];
    x.conn
        .change_property32(
            PropMode::REPLACE,
            id,
            x.atom("WM_PROTOCOLS"),
            AtomEnum::ATOM,
            &protocols,
        )
        .unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("Hung");
    let ping = x.atom("_NET_WM_PING");
    let is_ping = |e: &Event| matches!(e, Event::ClientMessage(m) if m.data.as_data32()[0] == ping);
    // The ping of the focus, not answered.
    x.wait_event("the focus ping", is_ping);
    pila.wait("not responding", |s| {
        x11_window(s, "Hung").is_some_and(|w| w["not_responding"] == true)
    });
    let answer = |x: &X11| {
        let data = x
            .events
            .borrow()
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::ClientMessage(m) if m.data.as_data32()[0] == ping => {
                    Some(m.data.as_data32())
                }
                _ => None,
            })
            .expect("a ping");
        x.root_message(x.root, "WM_PROTOCOLS", data);
    };
    answer(&x);
    pila.wait("responding again", |s| {
        x11_window(s, "Hung").is_some_and(|w| w["not_responding"] == false)
    });
    // Answered: a close request asks again.
    x.events.borrow_mut().clear();
    pila.combo("Super+Shift+q");
    x.wait_event("the close ping", is_ping);

    // Without `_NET_WM_PING`: never marked.
    x.window("Plain", (300, 200), 0x00ff00);
    pila.wait_focus("Plain");
    pila.stays("never marked", Duration::from_secs(6), |s| {
        x11_window(s, "Plain").is_some_and(|w| w["not_responding"] == false)
    });
}

#[test]
fn net_wm_state_requests_maximize_and_fullscreen() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.net_wm_state(
        id,
        true,
        &[
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_MAXIMIZED_HORZ",
        ],
    );
    pila.wait("maximized", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (0, 28, 1280, 772))
    });
    assert!(x
        .net_wm_state_of(id)
        .iter()
        .any(|s| s == "_NET_WM_STATE_MAXIMIZED_VERT"));
    x.net_wm_state(
        id,
        false,
        &[
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_MAXIMIZED_HORZ",
        ],
    );
    pila.wait("restored", |s| {
        x11_window(s, "XApp").unwrap()["geometry"]["w"] == 300
    });
    x.net_wm_state(id, true, &["_NET_WM_STATE_FULLSCREEN"]);
    pila.wait("fullscreen", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (0, 0, 1280, 800))
    });
    // X is told the new geometry directly.
    let geometry = x.conn.get_geometry(id).unwrap().reply().unwrap();
    assert_eq!((geometry.width, geometry.height), (1280, 800));
    x.net_wm_state(id, false, &["_NET_WM_STATE_FULLSCREEN"]);
    pila.wait("out of fullscreen", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["fullscreen"] == false && w["geometry"]["w"] == 300)
    });
}

/// A snapped X11 window that asks for fullscreen and leaves it (a Wine game
/// toggling it) comes back to its half, snapped.
#[test]
fn a_snapped_x11_window_leaving_fullscreen_is_snapped_again() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    pila.combo("Super+Left");
    let state = pila.wait("snapped", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["geometry"]["w"] == 640)
    });
    let half = rect(&x11_window(&state, "XApp").unwrap()["geometry"]);
    x.net_wm_state(id, true, &["_NET_WM_STATE_FULLSCREEN"]);
    pila.wait("fullscreen", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (0, 0, 1280, 800))
    });
    x.net_wm_state(id, false, &["_NET_WM_STATE_FULLSCREEN"]);
    pila.wait("its half again, snapped", |s| {
        x11_window(s, "XApp").is_some_and(|w| {
            rect(&w["geometry"]) == half && w["fullscreen"] == false && !w["snapped"].is_null()
        })
    });
}

/// An X11 window of a fixed size (`WM_NORMAL_HINTS` minimum = maximum) isn't
/// maximized, by its own `_NET_WM_STATE` request or a binding, nor resized
/// from the keyboard.
#[test]
fn an_x11_window_of_a_fixed_size_isnt_maximized() {
    use x11rb::properties::WmSizeHints;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.unmapped_window("XApp", (300, 200), 0xff0000, false);
    let hints = WmSizeHints {
        min_size: Some((300, 200)),
        max_size: Some((300, 200)),
        ..WmSizeHints::default()
    };
    hints.set_normal_hints(&x.conn, id).unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("XApp");
    let before = rect(&x11_window(&pila.state(), "XApp").unwrap()["geometry"]);
    x.net_wm_state(
        id,
        true,
        &[
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_MAXIMIZED_HORZ",
        ],
    );
    pila.combo("Super+m");
    pila.combo("Super+Ctrl+Right");
    pila.stays(
        "not maximized or resized",
        Duration::from_millis(300),
        |s| rect(&x11_window(s, "XApp").unwrap()["geometry"]) == before,
    );
}

#[test]
fn pila_maximizing_an_x11_window_sets_its_state() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        x11_window(s, "XApp").unwrap()["geometry"]["w"] == 1280
    });
    let started = Instant::now();
    while !x
        .net_wm_state_of(id)
        .iter()
        .any(|s| s == "_NET_WM_STATE_MAXIMIZED_HORZ")
    {
        assert!(
            started.elapsed() < TIMEOUT,
            "no _NET_WM_STATE_MAXIMIZED_HORZ"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An X11 app that restores itself maximized sets _NET_WM_STATE before it
/// maps its window: it opens maximized.
#[test]
fn an_x11_window_maximized_before_it_maps_opens_maximized() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.unmapped_window("XApp", (300, 200), 0xff0000, false);
    x.set_net_wm_state(
        id,
        &[
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_MAXIMIZED_HORZ",
        ],
    );
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait("open maximized", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (0, 28, 1280, 772))
    });
}

/// Managed X11 popups (Java's and JetBrains' menus, tooltips and combo
/// lists are mapped through the window manager, set on their window): no
/// title bar, never the focus, above their window, and off Mod+Tab, the
/// overview and taskbars.
#[test]
fn managed_x11_menus_and_tooltips_are_kept_as_popups() {
    use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1;
    for kind in [
        "_NET_WM_WINDOW_TYPE_POPUP_MENU",
        "_NET_WM_WINDOW_TYPE_TOOLTIP",
        "_NET_WM_WINDOW_TYPE_COMBO",
        "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
    ] {
        let mut pila = TestPila::start();
        let Some(x) = X11::connect(&mut pila) else {
            return;
        };
        let taskbar = pila.client();
        let _manager: ZwlrForeignToplevelManagerV1 =
            taskbar.bind("zwlr_foreign_toplevel_manager_v1", 3);
        let parent = x.window("XParent", (400, 300), 0x0000ff);
        pila.wait_focus("XParent");
        taskbar.wait_logged("wlr_toplevel", "AppId { app_id: \"XParent\" }");
        let popup = x.unmapped_window("XPopup", (150, 100), 0xff0000, false);
        x.set_window_type(popup, kind);
        x.set_transient_for(popup, parent);
        x.conn.map_window(popup).unwrap();
        x.conn.flush().unwrap();
        let state = pila.wait("the popup shown, on top", |s| {
            window_in(s, "XPopup").is_some_and(|w| w["mapped"] == true)
                && stacking(s).last().unwrap() == "XPopup"
        });
        assert_eq!(
            window_in(&state, "XPopup").unwrap()["title_bar"],
            false,
            "{kind}"
        );
        pila.stays("the focus on its window", Duration::from_millis(300), |s| {
            s["focused"] == "XParent"
        });
        taskbar.roundtrip();
        assert!(!taskbar.has_logged("wlr_toplevel", "XPopup"), "{kind}");
        // Its window alone is switched to: no switch.
        pila.key_press("Super");
        pila.key("Tab");
        pila.stays("no switch", Duration::from_millis(200), |s| {
            s["switch"].is_null()
        });
        pila.key_release("Super");
        pila.combo("Super+w");
        let state = pila.wait("the overview", |s| s["overview"]["open"] == true);
        let places: Vec<&str> = state["overview"]["slots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["app_id"].as_str().unwrap())
            .collect();
        assert_eq!(places, ["XParent"], "{kind}");
    }
}

/// A managed X11 popup (a tooltip its window shows while another app has
/// the focus) or a window that takes no input opens above its window
/// without raising that window over the focused one, and the focused
/// window stays the active one (Activated), as it keeps the keyboard; a
/// click on the window without input leaves it active too.
#[test]
fn an_x11_popup_or_window_without_input_leaves_the_active_window_active() {
    use common::client::states;
    use x11rb::properties::WmHints;
    for kind in ["tooltip", "no input"] {
        let mut pila = TestPila::start();
        let Some(x) = X11::connect(&mut pila) else {
            return;
        };
        let parent = x.window("XParent", (400, 300), 0x0000ff);
        pila.wait_focus("XParent");
        let client = pila.client();
        let w = client.window("w").size(300, 200).create();
        pila.wait_focus("w");
        client.wait_configure(w, "w activated", |c| c.has(states::ACTIVATED));
        let popup = x.unmapped_window("XPopup", (150, 100), 0xff0000, false);
        x.set_transient_for(popup, parent);
        if kind == "tooltip" {
            x.set_window_type(popup, "_NET_WM_WINDOW_TYPE_TOOLTIP");
        } else {
            let mut hints = WmHints::new();
            hints.input = Some(false);
            hints.set(&x.conn, popup).unwrap();
        }
        x.conn.map_window(popup).unwrap();
        x.conn.flush().unwrap();
        pila.wait(&format!("the {kind} window shown"), |s| {
            window_in(s, "XPopup").is_some_and(|w| w["mapped"] == true)
        });
        pila.stays(
            &format!("w focused, above XParent ({kind})"),
            Duration::from_millis(300),
            |s| s["focused"] == "w" && stacking(s) == ["XParent", "w", "XPopup"],
        );
        client.roundtrip();
        assert!(
            client.last_configure(w).has(states::ACTIVATED),
            "w deactivated by the {kind} window"
        );
        wait_x_stacking_agrees(&mut pila, &x);
        if kind == "no input" {
            let (gx, gy, gw, gh) = rect(&x11_window(&pila.state(), "XPopup").unwrap()["geometry"]);
            pila.click_at((gx + gw - 5) as f64, (gy + gh - 5) as f64);
            pila.stays("w focused", Duration::from_millis(300), |s| {
                s["focused"] == "w"
            });
            client.roundtrip();
            assert!(
                client.last_configure(w).has(states::ACTIVATED),
                "w deactivated by a click on the window without input"
            );
        }
    }
}

/// An X11 window that opens maximized while there's no output at all fills
/// the next one plugged, as a Wayland one does.
#[test]
fn an_x11_window_maximized_with_no_output_fills_the_next_one() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    pila.request(json!({ "cmd": "output_remove", "name": "HEADLESS-1" }));
    pila.wait("no output", |s| s["outputs"].as_array().unwrap().is_empty());
    let id = x.unmapped_window("XApp", (300, 200), 0xff0000, false);
    x.set_net_wm_state(
        id,
        &[
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_MAXIMIZED_HORZ",
        ],
    );
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait("mapped", |s| x11_window(s, "XApp").is_some());
    pila.request(json!({ "cmd": "output_add", "spec": "OTHER:1024x768" }));
    pila.wait("filling OTHER", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (0, 28, 1024, 740))
    });
}

/// Snapping a maximized X11 window tells X it's no longer maximized: an app
/// that reads its state (to draw its own maximize button) doesn't think it is.
#[test]
fn snapping_a_maximized_x11_window_unsets_its_maximized_state() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        x11_window(s, "XApp").unwrap()["geometry"]["w"] == 1280
    });
    let maximized = |x: &X11| {
        x.net_wm_state_of(id)
            .iter()
            .any(|s| s == "_NET_WM_STATE_MAXIMIZED_HORZ")
    };
    let started = Instant::now();
    while !maximized(&x) {
        assert!(started.elapsed() < TIMEOUT, "never maximized for X");
        std::thread::sleep(Duration::from_millis(10));
    }
    pila.combo("Super+Left");
    pila.wait("the left half", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (0, 28, 640, 772))
    });
    let started = Instant::now();
    while maximized(&x) {
        assert!(started.elapsed() < TIMEOUT, "still maximized for X");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An override-redirect window (a menu, a tooltip) that moves itself is
/// drawn where it went.
#[test]
fn an_override_redirect_window_that_moves_is_followed() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let menu = x.menu((100, 120), (80, 60));
    let menu_geometry = |s: &Value| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["override_redirect"] == true)
            .map(|w| rect(&w["geometry"]))
    };
    pila.wait("the menu", |s| menu_geometry(s) == Some((100, 120, 80, 60)));
    x.conn
        .configure_window(menu, &ConfigureWindowAux::new().x(300).y(250))
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("the menu where it moved", |s| {
        menu_geometry(s) == Some((300, 250, 80, 60))
    });
}

#[test]
fn an_iconify_request_minimizes() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    // WM_CHANGE_STATE IconicState (3).
    x.root_message(id, "WM_CHANGE_STATE", [3, 0, 0, 0, 0]);
    pila.wait("minimized", |s| {
        x11_window(s, "XApp").unwrap()["minimized"] == true
    });
    let started = Instant::now();
    while !x
        .net_wm_state_of(id)
        .iter()
        .any(|s| s == "_NET_WM_STATE_HIDDEN")
    {
        assert!(started.elapsed() < TIMEOUT, "no _NET_WM_STATE_HIDDEN");
        std::thread::sleep(Duration::from_millis(10));
    }
    pila.combo("Super+Tab");
    pila.wait("back", |s| {
        x11_window(s, "XApp").unwrap()["minimized"] == false
    });
}

/// A minimized X11 window that asks for NormalState (`WM_CHANGE_STATE` 1,
/// as an app raising itself from a tray icon does) comes back.
#[test]
fn a_normal_state_request_restores_a_minimized_x11_window() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.root_message(id, "WM_CHANGE_STATE", [3, 0, 0, 0, 0]);
    pila.wait("minimized", |s| {
        x11_window(s, "XApp").unwrap()["minimized"] == true
    });
    x.root_message(id, "WM_CHANGE_STATE", [1, 0, 0, 0, 0]);
    pila.wait("back and focused", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["minimized"] == false && w["mapped"] == true)
            && s["keyboard_focus"]
                .as_str()
                .is_some_and(|f| f.contains("XApp"))
    });
}

/// Restored from another workspace, it brings the user to its own, as a
/// taskbar's unminimize does: not onto the workspace shown.
#[test]
fn a_normal_state_request_from_another_workspace_switches_to_its_workspace() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.root_message(id, "WM_CHANGE_STATE", [3, 0, 0, 0, 0]);
    pila.wait("minimized", |s| {
        x11_window(s, "XApp").unwrap()["minimized"] == true
    });
    pila.combo("Super+2");
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    x.root_message(id, "WM_CHANGE_STATE", [1, 0, 0, 0, 0]);
    let state = pila.wait("back", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["minimized"] == false)
    });
    assert_eq!(state["workspace"], 1);
    assert_eq!(x11_window(&state, "XApp").unwrap()["workspace"], 1);
    pila.wait_focus("XApp");
}

/// While locked a NormalState request brings nothing back: the window stays
/// minimized, as a taskbar's unminimize does then.
#[test]
fn a_normal_state_request_while_locked_leaves_it_minimized() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.root_message(id, "WM_CHANGE_STATE", [3, 0, 0, 0, 0]);
    pila.wait("minimized", |s| {
        x11_window(s, "XApp").unwrap()["minimized"] == true
    });
    let locker = pila.client();
    let lock = locker.lock_session();
    let surf = locker.lock_surface(&lock, "HEADLESS-1", [0, 0, 255, 255]);
    locker.wait_surface_configured(surf);
    locker.wait_logged("lock", "Locked");
    pila.wait("locked", |s| {
        s["locked"] == true && s["lock_pending"] == false
    });
    x.root_message(id, "WM_CHANGE_STATE", [1, 0, 0, 0, 0]);
    pila.stays("still minimized", Duration::from_millis(300), |s| {
        x11_window(s, "XApp").unwrap()["minimized"] == true
    });
}

#[test]
fn a_transient_x11_window_stays_above_its_parent() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let parent = x.window("XParent", (400, 300), 0xff0000);
    pila.wait_focus("XParent");
    let child = x.window("XChild", (100, 100), 0x00ff00);
    pila.wait_focus("XChild");
    x.set_transient_for(child, parent);
    x.conn.flush().unwrap();
    // Set while the child is above: nothing to see yet. Focusing the parent
    // must not bury the child; a cycle (the parent on the child) must not hang.
    x.set_transient_for(parent, child);
    x.conn.flush().unwrap();
    x.conn
        .delete_property(parent, AtomEnum::WM_TRANSIENT_FOR.into())
        .unwrap();
    x.conn.flush().unwrap();
    let state = pila.wait_focus("XChild");
    let geometry = rect(&x11_window(&state, "XParent").unwrap()["geometry"]);
    pila.stays(
        "the transient set",
        std::time::Duration::from_millis(100),
        |_| true,
    );
    pila.click_at(geometry.0 as f64 + 5.0, geometry.1 as f64 + 5.0);
    let state = pila.wait_focus("XParent");
    assert_eq!(stacking(&state), vec!["XParent", "XChild"]);
    wait_x_stacking_agrees(&mut pila, &x);
}

/// A family minimized together whose app then makes a cycle of
/// `WM_TRANSIENT_FOR` among the children that went with it: restoring the
/// youngest finds the window it went with without walking the cycle forever.
#[test]
fn restoring_a_minimized_x11_window_whose_ancestors_make_a_cycle_does_not_hang() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let set_parent = |child: u32, parent: u32| {
        x.set_transient_for(child, parent);
        x.conn.flush().unwrap();
    };
    let w = x.window("W", (400, 300), 0xff0000);
    pila.wait_focus("W");
    let p = x.window("P", (300, 200), 0x00ff00);
    pila.wait_focus("P");
    set_parent(p, w);
    let g = x.window("G", (200, 150), 0x0000ff);
    pila.wait_focus("G");
    set_parent(g, p);
    let h = x.window("H", (100, 100), 0xffff00);
    pila.wait_focus("H");
    set_parent(h, g);
    pila.settle();
    // W minimized: P, G and H go with it.
    x.root_message(w, "WM_CHANGE_STATE", [3, 0, 0, 0, 0]);
    pila.wait("the family minimized", |s| {
        ["W", "P", "G", "H"]
            .iter()
            .all(|name| x11_window(s, name).is_some_and(|w| w["minimized"] == true))
    });
    // P on G, G on P: a cycle among windows that went with their parent.
    set_parent(p, g);
    pila.settle();
    x.root_message(h, "WM_CHANGE_STATE", [1, 0, 0, 0, 0]);
    pila.wait("H back", |s| {
        x11_window(s, "H").is_some_and(|w| w["minimized"] == false)
    });
}

/// A parent and a dialog set on it (`WM_TRANSIENT_FOR`), modal from the start
/// (`_NET_WM_STATE_MODAL` set before mapping) if `modal`; the dialog has the
/// focus.
fn x11_parent_and_dialog(pila: &mut TestPila, x: &X11, modal: bool) -> (u32, u32) {
    let parent = x.window("XParent", (400, 300), 0xff0000);
    pila.wait_focus("XParent");
    let dialog = x.unmapped_window("XDialog", (100, 100), 0x00ff00, false);
    x.set_transient_for(dialog, parent);
    if modal {
        x.set_net_wm_state(dialog, &["_NET_WM_STATE_MODAL"]);
    }
    x.conn.map_window(dialog).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("XDialog");
    (parent, dialog)
}

/// Clicks a corner of the parent, which the centered dialog doesn't cover.
fn click_x11_parent(pila: &mut TestPila) {
    let (gx, gy, ..) = rect(&x11_window(&pila.state(), "XParent").unwrap()["geometry"]);
    pila.click_at(gx as f64 + 5.0, gy as f64 + 5.0);
}

#[test]
fn clicking_the_parent_of_a_modal_x11_dialog_focuses_the_dialog() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x11_parent_and_dialog(&mut pila, &x, true);
    let client = pila.client();
    client.window("other").size(100, 100).create();
    pila.wait_focus("other");
    click_x11_parent(&mut pila);
    let state = pila.wait_focus("XDialog");
    assert_eq!(stacking(&state), vec!["other", "XParent", "XDialog"]);
}

/// An X11 dialog closed gives the focus back to its window, though another
/// one was focused in between.
#[test]
fn a_closed_x11_dialog_gives_the_focus_to_its_window() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let (_, dialog) = x11_parent_and_dialog(&mut pila, &x, false);
    let client = pila.client();
    client.window("other").size(100, 100).create();
    pila.wait_focus("other");
    pila.combo("Super+Tab");
    pila.wait("back on the dialog", |s| {
        s["focused"] == "XDialog" && s["switch"].is_null()
    });
    x.conn.unmap_window(dialog).unwrap();
    x.conn.flush().unwrap();
    let state = pila.wait_focus("XParent");
    assert_eq!(stacking(&state).last().map(String::as_str), Some("XParent"));
}

/// An X11 dialog closed whose window takes no input (`WM_HINTS` input
/// False, no `WM_TAKE_FOCUS`) gives the focus to the window focused before
/// it, not to nothing.
#[test]
fn a_closed_x11_dialog_of_a_window_without_input_gives_the_focus_back() {
    use x11rb::properties::WmHints;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    client.window("w").size(300, 300).create();
    pila.wait_focus("w");
    let parent = x.unmapped_window("XParent", (400, 300), 0xff0000, false);
    let mut hints = WmHints::new();
    hints.input = Some(false);
    hints.set(&x.conn, parent).unwrap();
    x.conn.map_window(parent).unwrap();
    x.conn.flush().unwrap();
    pila.wait("the parent mapped", |s| {
        x11_window(s, "XParent").is_some_and(|w| w["mapped"] == true)
    });
    let dialog = x.unmapped_window("XDialog", (100, 100), 0x00ff00, false);
    x.set_transient_for(dialog, parent);
    x.conn.map_window(dialog).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("XDialog");
    x.conn.unmap_window(dialog).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("w");
}

/// A modal X11 dialog set on its group's leader, an unmapped window (as Qt
/// does for a dialog without a parent, and Java with its shared owner frame),
/// belongs to the group's main window: clicking that one focuses the dialog,
/// which stays above it.
#[test]
fn a_modal_x11_dialog_on_its_groups_leader_belongs_to_the_main_window() {
    use x11rb::properties::WmHints;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    // The leader: never mapped.
    let leader = x.unmapped_window("XLeader", (10, 10), 0, false);
    let mut group = WmHints::new();
    group.window_group = Some(leader);
    let main = x.unmapped_window("XParent", (400, 300), 0xff0000, false);
    group.set(&x.conn, main).unwrap();
    x.conn.map_window(main).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("XParent");
    let dialog = x.unmapped_window("XDialog", (100, 100), 0x00ff00, false);
    group.set(&x.conn, dialog).unwrap();
    x.set_transient_for(dialog, leader);
    x.set_net_wm_state(dialog, &["_NET_WM_STATE_MODAL"]);
    x.conn.map_window(dialog).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("XDialog");
    let client = pila.client();
    client.window("other").size(100, 100).create();
    pila.wait_focus("other");
    click_x11_parent(&mut pila);
    let state = pila.wait_focus("XDialog");
    assert_eq!(stacking(&state), vec!["other", "XParent", "XDialog"]);
}

#[test]
fn an_x11_dialog_that_isnt_modal_lets_the_parent_have_the_focus() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x11_parent_and_dialog(&mut pila, &x, false);
    click_x11_parent(&mut pila);
    pila.wait_focus("XParent");
}

/// Where `window` (its frame, for a managed one) is in X's stacking order of
/// the root's children, back to front.
fn x_stack_position(x: &X11, mut window: u32) -> usize {
    loop {
        let tree = x.conn.query_tree(window).unwrap().reply().unwrap();
        if tree.parent == x.root {
            break;
        }
        window = tree.parent;
    }
    let root = x.conn.query_tree(x.root).unwrap().reply().unwrap().children;
    root.iter().position(|w| *w == window).unwrap()
}

/// Wait until X stacks the hidden `hidden` below the shown `shown`.
#[track_caller]
fn wait_x_below(x: &X11, hidden: u32, shown: u32, what: &str) {
    let started = Instant::now();
    while x_stack_position(x, hidden) > x_stack_position(x, shown) {
        assert!(
            started.elapsed() < TIMEOUT,
            "{what}: X stacks the hidden window above the shown one"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A dialog minimized alone stays below the windows shown in X's stacking
/// order when its family is raised (its window focused, clicked, or kept on
/// top): else X hands it the pointer over the window Pila shows there.
#[test]
fn a_minimized_x11_dialog_stays_hidden_from_x_when_its_window_is_raised() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let (parent, dialog) = x11_parent_and_dialog(&mut pila, &x, false);
    pila.combo("Super+n");
    pila.wait("the dialog minimized alone, the focus on its window", |s| {
        x11_window(s, "XDialog").is_some_and(|w| w["minimized"] == true)
            && s["focused"] == "XParent"
    });
    wait_x_below(&x, dialog, parent, "minimized");
    let client = pila.client();
    client.window("w").size(100, 100).create();
    pila.wait_focus("w");
    click_x11_parent(&mut pila);
    pila.wait_focus("XParent");
    pila.settle();
    wait_x_stacking_agrees(&mut pila, &x);
    assert!(
        x_stack_position(&x, dialog) < x_stack_position(&x, parent),
        "its window clicked: X stacks the minimized dialog above it"
    );
    // Its app keeps the minimized dialog on top: the family is marked.
    x.net_wm_state(dialog, true, &["_NET_WM_STATE_ABOVE"]);
    pila.wait("on top", |s| {
        x11_window(s, "XParent").is_some_and(|w| w["always_on_top"] == true)
    });
    pila.settle();
    assert!(
        x_stack_position(&x, dialog) < x_stack_position(&x, parent),
        "kept on top: X stacks the minimized dialog above its window"
    );
}

/// `_NET_WM_STATE_MODAL` asked for after mapping takes the focus from the
/// parent and shows in the window's `_NET_WM_STATE`; taken back, the parent
/// can have the focus again.
#[test]
fn an_x11_dialog_turning_modal_takes_the_focus_from_its_parent() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let (_, dialog) = x11_parent_and_dialog(&mut pila, &x, false);
    click_x11_parent(&mut pila);
    pila.wait_focus("XParent");
    x.net_wm_state(dialog, true, &["_NET_WM_STATE_MODAL"]);
    pila.wait_focus("XDialog");
    assert!(x
        .net_wm_state_of(dialog)
        .iter()
        .any(|s| s == "_NET_WM_STATE_MODAL"));
    x.net_wm_state(dialog, false, &["_NET_WM_STATE_MODAL"]);
    let started = Instant::now();
    while x
        .net_wm_state_of(dialog)
        .iter()
        .any(|s| s == "_NET_WM_STATE_MODAL")
    {
        assert!(started.elapsed() < TIMEOUT, "the modal state stayed");
        std::thread::sleep(Duration::from_millis(10));
    }
    click_x11_parent(&mut pila);
    pila.wait_focus("XParent");
}

#[test]
fn clicking_an_x11_window_focuses_it() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let client = pila.client();
    client.window("wayland").size(200, 100).create();
    pila.wait_focus("wayland");
    let (gx, gy, ..) = pila.geometry("XApp");
    pila.click_at((gx + 5) as f64, (gy + 5) as f64);
    pila.wait_focus("XApp");
    x.wait_event("the click", |e| matches!(e, Event::ButtonPress(_)));
}

/// An X11 window on an output placed left of the origin (at a negative x)
/// gets its clicks, where they are in it: the layout is shifted to start at
/// 0,0, as X's screen does.
#[test]
fn an_x11_window_on_an_output_at_a_negative_x_gets_its_clicks() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        config: "[[output]]\nname = \"A\"\nposition = [-1280, 0]\n\n\
                 [[output]]\nname = \"B\"\nposition = [0, 0]\n\n\
                 [[window-rule]]\napp-id = \"Left\"\nopen-on-output = \"A\"\nopen-position = [50, 60]\n"
            .into(),
        ..Default::default()
    });
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let state = pila.state();
    let output_x = |name: &str| {
        state["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == name)
            .unwrap()["geometry"]["x"]
            .as_i64()
            .unwrap()
    };
    assert_eq!((output_x("A"), output_x("B")), (0, 1280));
    let client = pila.client();
    client.window("w").size(200, 100).create();
    pila.wait_focus("w");
    let id = x.window("Left", (300, 200), 0xff0000);
    pila.wait_focus("Left");
    let state = pila.settle();
    let (gx, gy, ..) = rect(&x11_window(&state, "Left").unwrap()["geometry"]);
    assert!(gx + 300 < 1280, "not on A: {gx}");
    let (wx, wy, ..) = geometry_in(&state, "w");
    pila.click_at((wx + 10) as f64, (wy + 10) as f64);
    pila.wait_focus("w");
    x.pump();
    x.events.borrow_mut().clear();
    pila.click_at((gx + 30) as f64, (gy + 20) as f64);
    pila.wait_focus("Left");
    x.wait_event("the click, where it is in the window", |e| {
        matches!(e, Event::ButtonPress(b) if b.event == id && (b.event_x, b.event_y) == (30, 20))
    });
}

/// An X11 app may ask to start minimized (`WM_HINTS` IconicState): it maps
/// minimized, and the window that had the focus keeps it.
#[test]
fn an_x11_window_can_start_minimized() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.window_in_state("Iconic", (300, 200), 0x00ff00, true);
    let state = pila.wait("Iconic minimized", |s| {
        window_in(s, "Iconic").is_some_and(|w| w["minimized"] == true)
    });
    assert_eq!(state["focused"], "XApp");
}

#[test]
fn an_override_redirect_window_goes_where_x_puts_it_and_isnt_switched_to() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.menu((100, 120), (80, 60));
    let state = pila.wait("the menu", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["override_redirect"] == true)
    });
    let menu = state["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["override_redirect"] == true)
        .unwrap();
    assert_eq!(rect(&menu["geometry"]), (100, 120, 80, 60));
    assert_eq!(state["focused"], "XApp");
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.settle();
    assert!(state["switch"].is_null(), "only one switchable window");
    pila.key_release("Super");
}

/// A launcher like dmenu: an override-redirect window with no menu type
/// that grabs the keyboard on the root window. X only gets keys while one of
/// Xwayland's surfaces has the keyboard, so the launcher takes it from the
/// Wayland window that had it, and gives it back when it closes (issue #5).
#[test]
fn an_x11_launcher_takes_the_keyboard_from_a_wayland_window() {
    use x11rb::protocol::xproto::GrabMode;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    let _w = client.window("w").create();
    pila.wait_focus("w");
    let grabbed = x
        .conn
        .grab_keyboard(
            true,
            x.root,
            x11rb::CURRENT_TIME,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .unwrap()
        .reply()
        .unwrap();
    assert_eq!(grabbed.status, x11rb::protocol::xproto::GrabStatus::SUCCESS);
    let launcher = x.override_redirect((0, 0), (400, 30), None);
    pila.wait("the launcher", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["override_redirect"] == true)
    });
    pila.settle();
    pila.key("a");
    // X keycode = evdev + 8: a is 38.
    x.wait_event(
        "the key",
        |e| matches!(e, Event::KeyPress(k) if k.detail == 38),
    );
    x.conn.ungrab_keyboard(x11rb::CURRENT_TIME).unwrap();
    x.conn.unmap_window(launcher).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("w");
}

/// Two launchers stacked (a launcher's own popup that takes the keyboard
/// too): the one on top closing gives the keyboard back to the one below,
/// still open, not to the window under both; that one closing, to the
/// window.
#[test]
fn a_launcher_over_another_gives_the_keyboard_back_to_it() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    let _w = client.window("w").create();
    pila.wait_focus("w");
    let below = x.override_redirect((0, 0), (400, 30), None);
    // Override-redirect windows without WM_CLASS: named "" by the state.
    pila.wait("the first launcher has the keyboard", |s| {
        s["keyboard_focus"] == ""
    });
    let above = x.override_redirect((0, 40), (400, 300), None);
    pila.wait("the second launcher", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|w| w["override_redirect"] == true)
            .count()
            == 2
    });
    pila.settle();
    x.pump();
    x.events.borrow_mut().clear();
    x.conn.unmap_window(above).unwrap();
    x.conn.flush().unwrap();
    pila.wait("the second launcher gone", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|w| w["override_redirect"] == true)
            .count()
            == 1
    });
    pila.stays(
        "the keyboard with the first launcher",
        Duration::from_millis(300),
        |s| s["keyboard_focus"] == "",
    );
    x.wait_event(
        "the first launcher focused again",
        |e| matches!(e, Event::FocusIn(f) if f.event == below),
    );
    x.conn.unmap_window(below).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("w");
}

/// A launcher mapped while the session is locked leaves the keyboard with
/// the lock surface.
#[test]
fn an_x11_launcher_doesnt_take_the_keyboard_while_locked() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let locker = pila.client();
    let lock = locker.lock_session();
    let surf = locker.lock_surface(&lock, "HEADLESS-1", [0, 0, 255, 255]);
    locker.wait_surface_configured(surf);
    locker.wait_logged("lock", "Locked");
    pila.wait("locked", |s| {
        s["locked"] == true && s["lock_pending"] == false
    });
    x.override_redirect((0, 0), (400, 30), None);
    pila.wait("the launcher", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["override_redirect"] == true)
    });
    assert_eq!(pila.settle()["keyboard_focus"], "lock");
}

/// Wine's menus and tooltips are override-redirect windows typed NORMAL or
/// DIALOG, with the globally active input model: those transient for a
/// window (`WM_TRANSIENT_FOR`), or whose app asks not to be focused
/// (`_NET_WM_USER_TIME` 0), leave the keyboard where it is, even in a
/// Wayland window. A launcher like dmenu, with neither, still takes it.
#[test]
fn wines_override_redirect_popups_leave_the_keyboard_where_it_is() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let wine = x.window("WineApp", (300, 200), 0xff0000);
    pila.wait_focus("WineApp");
    let client = pila.client();
    let _w = client.window("w").create();
    pila.wait_focus("w");
    // Globally active: WM_HINTS input False, and WM_TAKE_FOCUS.
    let globally_active = |id: u32| {
        let hints = [1, 0, 0, 0, 0, 0, 0, 0, 0];
        x.set_wm_hints(id, &hints);
        let (protocols, take_focus) = (x.atom("WM_PROTOCOLS"), x.atom("WM_TAKE_FOCUS"));
        x.conn
            .change_property32(
                PropMode::REPLACE,
                id,
                protocols,
                AtomEnum::ATOM,
                &[take_focus],
            )
            .unwrap();
    };
    let override_redirect_count = |s: &Value| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|w| w["override_redirect"] == true)
            .count()
    };
    let popups = [
        ("_NET_WM_WINDOW_TYPE_NORMAL", true),
        ("_NET_WM_WINDOW_TYPE_DIALOG", true),
        ("_NET_WM_WINDOW_TYPE_NORMAL", false),
        ("_NET_WM_WINDOW_TYPE_DIALOG", false),
    ];
    for (n, (kind, transient)) in popups.into_iter().enumerate() {
        let popup = x.unmapped_override_redirect(
            (50, 50 + 40 * n as i16),
            (100, 30),
            Some(kind),
            Some(std::process::id()),
            transient.then_some(wine),
        );
        globally_active(popup);
        if !transient {
            x.set_user_time(popup, 0);
        }
        x.conn.map_window(popup).unwrap();
        x.conn.flush().unwrap();
        pila.wait("the popup", |s| override_redirect_count(s) == n + 1);
        pila.stays("the keyboard in w", Duration::from_millis(200), |s| {
            s["keyboard_focus"] == "w"
        });
    }
    // A launcher: neither transient nor asking not to be focused.
    let launcher = x.unmapped_override_redirect((400, 0), (400, 30), None, None, None);
    globally_active(launcher);
    x.conn.map_window(launcher).unwrap();
    x.conn.flush().unwrap();
    pila.wait("the launcher has the keyboard", |s| {
        s["keyboard_focus"] == ""
    });
}

/// An X11 menu (override-redirect, typed as one) leaves the keyboard where
/// it is: its app's own window keeps it.
#[test]
fn an_x11_menu_leaves_the_keyboard_where_it_is() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    let _w = client.window("w").create();
    pila.wait_focus("w");
    for kind in [
        "_NET_WM_WINDOW_TYPE_POPUP_MENU",
        "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
        "_NET_WM_WINDOW_TYPE_TOOLTIP",
        "_NET_WM_WINDOW_TYPE_COMBO",
    ] {
        x.override_redirect((0, 0), (100, 30), Some(kind));
    }
    pila.wait("the menus", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|w| w["override_redirect"] == true)
            .count()
            == 4
    });
    pila.stays("the focus on w", Duration::from_millis(300), |s| {
        s["focused"] == "w"
    });
}

#[test]
fn rules_size_and_fill_x11_windows() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"Sized\"\nopen-size = [500, 300]\n\n\
         [[window-rule]]\napp-id = \"Full\"\nopen-fullscreen = true\n",
    );
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("Sized", (100, 100), 0xff0000);
    pila.wait("sized", |s| {
        x11_window(s, "Sized")
            .is_some_and(|w| w["geometry"]["w"] == 500 && w["geometry"]["h"] == 300)
    });
    x.window("Full", (100, 100), 0x00ff00);
    pila.wait("fullscreen", |s| {
        x11_window(s, "Full").is_some_and(|w| rect(&w["geometry"]) == (0, 0, 1280, 800))
    });
    // Maximized before mapping, its rule's fullscreen on top of that, as
    // for a Wayland window.
    let id = x.unmapped_window("Full", (100, 100), 0x0000ff, false);
    x.set_net_wm_state(
        id,
        &[
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_MAXIMIZED_HORZ",
        ],
    );
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait("maximized and fullscreen", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["x11_window"] == id && w["fullscreen"] == true && w["maximized"] == true)
    });
}

/// An X11 app sets the urgency hint (`WM_HINTS` UrgencyHint) when it wants
/// attention: the window is urgent until it has the focus.
#[test]
fn an_x11_urgency_hint_makes_the_window_urgent() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let client = pila.client();
    client.window("editor").create();
    pila.wait_focus("editor");
    // flags UrgencyHint, then unused fields.
    x.set_wm_hints(id, &[256, 0, 0, 0, 0, 0, 0, 0, 0]);
    x.conn.flush().unwrap();
    pila.wait("XApp urgent", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["urgent"] == true)
    });
    x.set_wm_hints(id, &[0; 9]);
    x.conn.flush().unwrap();
    pila.wait("XApp no longer urgent", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["urgent"] == false)
    });
}

/// `WM_HINTS` rewritten without the urgency flag doesn't clear urgency that
/// came from elsewhere (a window that opened behind the focused one): only
/// the hint going from set to unset clears it.
#[test]
fn x11_hints_rewritten_keep_urgency_from_elsewhere() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let busy = x.window("Busy", (300, 200), 0x0000ff);
    pila.wait_focus("Busy");
    let late = x.unmapped_window("Late", (200, 200), 0xff0000, false);
    x.set_user_time(late, 0);
    x.conn.map_window(late).unwrap();
    x.conn.flush().unwrap();
    pila.wait("Late opened behind, urgent", |s| {
        x11_window(s, "Late").is_some_and(|w| w["mapped"] == true && w["urgent"] == true)
    });
    // flags InputHint, input True: no urgency.
    let hints = |x: &X11, flags: u32| {
        x.set_wm_hints(late, &[flags, 1, 0, 0, 0, 0, 0, 0, 0]);
        x.conn.flush().unwrap();
    };
    hints(&x, 1);
    pila.stays("Late still urgent", Duration::from_millis(300), |s| {
        x11_window(s, "Late").is_some_and(|w| w["urgent"] == true)
    });
    // Looked at (focused), then the hint set and unset: that clears it.
    x.root_message(late, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    pila.wait_focus("Late");
    x.root_message(busy, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    pila.wait_focus("Busy");
    hints(&x, 1 | 256);
    pila.wait("Late urgent by its hint", |s| {
        x11_window(s, "Late").is_some_and(|w| w["urgent"] == true)
    });
    hints(&x, 1);
    pila.wait("Late no longer urgent", |s| {
        x11_window(s, "Late").is_some_and(|w| w["urgent"] == false)
    });
}

/// An X11 title (which X lets be 8 KiB) and class are cut to 1 KiB, on a
/// character's boundary, where Pila reads them: a taskbar's message stays
/// short enough for an old libwayland (4 KiB), and the title bar doesn't
/// measure kilobytes each frame.
#[test]
fn a_long_x11_title_and_class_are_cut_for_taskbars() {
    use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1;
    use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let taskbar = pila.client();
    let _list: ExtForeignToplevelListV1 = taskbar.bind("ext_foreign_toplevel_list_v1", 1);
    let _manager: ZwlrForeignToplevelManagerV1 =
        taskbar.bind("zwlr_foreign_toplevel_manager_v1", 3);
    taskbar.roundtrip();
    // 6001 bytes: a byte, then two-byte characters, so 1024 falls inside one.
    let title = format!("a{}", "é".repeat(3000));
    let class = "C".repeat(6000);
    let id = x.unmapped_window("XApp", (200, 200), 0xff0000, false);
    let utf8 = x.atom("UTF8_STRING");
    x.conn
        .change_property8(
            PropMode::REPLACE,
            id,
            x.atom("_NET_WM_NAME"),
            utf8,
            title.as_bytes(),
        )
        .unwrap();
    x.conn
        .change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            format!("{class}\0{class}\0").as_bytes(),
        )
        .unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    let cut = format!("a{}", "é".repeat(511));
    for tag in ["ext_toplevel", "wlr_toplevel"] {
        taskbar.wait_logged(tag, &format!("Title {{ title: \"{cut}\" }}"));
        taskbar.wait_logged(tag, &format!("AppId {{ app_id: \"{}\" }}", &class[..1024]));
    }
    assert_eq!(taskbar.error(), None);
    let state = pila.state();
    let window = &state["windows"][0];
    assert_eq!(window["title"], cut.as_str(), "{window}");
}

/// An X11 window's new title redraws its title bar's output, not the
/// others, as a Wayland window's does.
#[test]
fn an_x11_title_redraws_only_its_windows_output() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800@144,B:1024x768@144".into()),
        config: "[[window-rule]]\napp-id = \"XApp\"\nopen-on-output = \"B\"\n".into(),
        ..Default::default()
    });
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    // An output's frames drawn and redraws with nothing new.
    let redraws = |state: &Value, name: &str| {
        let output = state["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == name)
            .unwrap()
            .clone();
        (
            output["frames"].as_u64().unwrap(),
            output["idle"].as_u64().unwrap(),
        )
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let before = pila.settle();
    x.conn
        .change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"renamed",
        )
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("the new title drawn on B", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["title"] == "renamed")
            && s["redraw_pending"] == false
            && redraws(s, "B").0 > redraws(&before, "B").0
    });
    let after = pila.settle();
    assert_eq!(
        redraws(&after, "A"),
        redraws(&before, "A"),
        "A was redrawn for a title on B"
    );
}

/// A rule on an X11 window's title follows its `WM_NAME`.
#[test]
fn rules_follow_an_x11_title() {
    let mut pila = TestPila::with_config("[[window-rule]]\ntitle = \"two\"\nopacity = 0.3\n");
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    let state = pila.wait_focus("XApp");
    assert!(x11_window(&state, "XApp").unwrap()["opacity"].is_null());
    x.conn
        .change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"two",
        )
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("the title rule applied", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["opacity"] == 0.3)
    });
}

#[test]
fn an_x11_window_on_another_workspace_is_hidden_from_x_too() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    pila.combo("Super+2");
    pila.wait("2", |s| s["workspace"] == 2);
    pila.combo("Super+1");
    pila.wait_focus("XApp");
    // Still a working X window afterwards.
    let geometry = x.conn.get_geometry(id).unwrap().reply().unwrap();
    assert_eq!((geometry.width, geometry.height), (300, 200));
}

/// A mapped X11 window that takes no input (`WM_HINTS` input False: xclock).
fn x11_window_without_input(pila: &mut TestPila, x: &X11, class: &str) -> u32 {
    use x11rb::properties::WmHints;
    let id = x.unmapped_window(class, (150, 150), 0xff0000, false);
    let mut hints = WmHints::new();
    hints.input = Some(false);
    hints.set(&x.conn, id).unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait(&format!("{class} mapped"), |s| {
        x11_window(s, class).is_some_and(|w| w["mapped"] == true)
    });
    id
}

/// Switching to a workspace whose only window takes no input leaves no
/// window focused: the keyboard used to stay on the window left behind, on
/// the workspace you left.
#[test]
fn a_workspace_with_only_a_window_without_input_gets_no_focus() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XTerm", (300, 200), 0x0000ff);
    pila.wait_focus("XTerm");
    pila.combo("Super+2");
    pila.wait("on 2, nothing focused", |s| {
        s["workspace"] == 2 && s["focused"].is_null()
    });
    x11_window_without_input(&mut pila, &x, "XClock");
    pila.combo("Super+1");
    pila.wait_focus("XTerm");
    pila.combo("Super+2");
    pila.wait("on 2", |s| s["workspace"] == 2);
    pila.stays("the keyboard on nothing", Duration::from_millis(300), |s| {
        s["keyboard_focus"].is_null()
    });
}

/// A window that takes no input isn't a Mod+Tab entry (switching to it
/// can't give it the keyboard) and never becomes the most recent window,
/// so the focused window minimized gives the focus to none rather than
/// leaving the keyboard on the window minimized.
#[test]
fn mod_tab_skips_an_x11_window_without_input() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    x11_window_without_input(&mut pila, &x, "XClock");
    pila.key_press("Super");
    pila.key("Tab");
    pila.key_release("Super");
    pila.stays("a focused, no switch", Duration::from_millis(300), |s| {
        s["focused"] == "a" && s["switch"].is_null()
    });
    pila.combo("Super+n");
    pila.wait("a minimized", |s| {
        window_in(s, "a").is_some_and(|w| w["minimized"] == true)
    });
    pila.stays("the keyboard on nothing", Duration::from_millis(300), |s| {
        s["keyboard_focus"].is_null()
    });
}

/// A focused window lowered (a middle click on its title bar) gives the
/// focus to the window now on top that takes input, not to one that takes
/// none, which would only be raised with the keyboard left on the window
/// lowered.
#[test]
fn a_lowered_window_gives_the_focus_to_one_that_takes_input() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("A", (300, 200), 0x0000ff);
    pila.wait_focus("A");
    x.window("B", (300, 200), 0x00ff00);
    pila.wait_focus("B");
    x11_window_without_input(&mut pila, &x, "XClock");
    pila.wait("the clock on top", |s| {
        stacking(s).last().map(String::as_str) == Some("XClock")
    });
    // Its title bar's left end, clear of the clock's edges.
    let (gx, gy, ..) = rect(&x11_window(&pila.state(), "B").unwrap()["geometry"]);
    pila.move_to(gx as f64 + 10.0, gy as f64 - 10.0);
    pila.click("middle");
    pila.wait("B at the bottom", |s| {
        stacking(s).first().map(String::as_str) == Some("B")
    });
    pila.wait("the keyboard on A", |s| s["keyboard_focus"] == "A");
}

/// Going to another output (`focus-output`) focuses the top window there
/// that takes input, not one that takes none, which would only be raised
/// with the keyboard left on the other output.
#[test]
fn focus_output_skips_a_window_without_input() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    pila.move_to(1920.0, 400.0);
    x.window("XB", (300, 200), 0x00ff00);
    pila.wait_focus("XB");
    x11_window_without_input(&mut pila, &x, "XClock");
    pila.move_to(640.0, 400.0);
    let client = pila.client();
    client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    let state = pila.state();
    for class in ["XB", "XClock"] {
        assert_eq!(window_in(&state, class).unwrap()["output"], "B", "{class}");
    }
    pila.combo("Super+o");
    pila.wait("the keyboard on XB", |s| s["keyboard_focus"] == "XB");
}

#[test]
fn a_moved_x11_window_is_told_where_it_is() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let (gx, gy, ..) = pila.geometry("XApp");
    pila.combo("Super+Shift+Left");
    pila.wait("moved", |s| {
        x11_window(s, "XApp").unwrap()["geometry"]["x"] == gx - 40
    });
    let started = Instant::now();
    loop {
        let g = x.conn.get_geometry(id).unwrap().reply().unwrap();
        let t = x
            .conn
            .translate_coordinates(id, x.root, 0, 0)
            .unwrap()
            .reply()
            .unwrap();
        if (t.dst_x as i64, t.dst_y as i64) == (gx - 40, gy) && g.width == 300 {
            break;
        }
        assert!(
            started.elapsed() < TIMEOUT,
            "X thinks it's at {},{}",
            t.dst_x,
            t.dst_y
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_clipboard_goes_from_wayland_to_a_focused_x11_app() {
    clipboard_from_wayland_to_x11(true);
}

/// Xwayland starts after a Wayland client set the clipboard: X gets it too.
#[test]
fn the_clipboard_set_before_xwayland_starts_reaches_x11_apps() {
    clipboard_from_wayland_to_x11(false);
}

fn clipboard_from_wayland_to_x11(x11_first: bool) {
    if !xwayland_installed() {
        return;
    }
    let mut pila = TestPila::start();
    let x11 = x11_first.then(|| X11::connect(&mut pila).unwrap());
    let source_client = pila.client();
    source_client.window("source").create();
    pila.wait_focus("source");
    let device = source_client.data_device("device");
    let source = source_client.data_source("source", "to X");
    // As real apps do: X11's UTF8_STRING is text/plain;charset=utf-8.
    source.offer("text/plain;charset=utf-8".into());
    device.set_selection(Some(&source), source_client.last_serial());
    source_client.flush();
    source_client.roundtrip();
    let x = x11.unwrap_or_else(|| {
        assert!(pila.state()["xwayland_running"] == false);
        X11::connect(&mut pila).unwrap()
    });
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));
    assert_eq!(x11_reads(&x, id, "CLIPBOARD"), "to X");
}

/// An X11 app reads a Wayland clipboard larger than a chunk to its end, a
/// chunk at a time (INCR: it deletes the property, Pila sets the next).
#[test]
fn an_x11_app_reads_a_large_wayland_clipboard_in_chunks() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let source_client = pila.client();
    source_client.window("source").create();
    pila.wait_focus("source");
    let device = source_client.data_device("device");
    let text: String = (0..(4 << 20))
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    let source = source_client.data_source("source", &text);
    source.offer("text/plain;charset=utf-8".into());
    device.set_selection(Some(&source), source_client.last_serial());
    source_client.flush();
    source_client.roundtrip();
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));

    let selection = x.atom("CLIPBOARD");
    let utf8 = x.atom("UTF8_STRING");
    let property = x.atom("PILA_TEST");
    let incr = x.atom("INCR");
    x.conn
        .convert_selection(id, selection, utf8, property, x11rb::CURRENT_TIME)
        .unwrap();
    x.conn.flush().unwrap();
    x.wait_event("SelectionNotify", |e| {
        matches!(e, Event::SelectionNotify(_))
    });
    let take = |x: &X11| {
        let reply = x
            .conn
            .get_property(true, id, property, AtomEnum::ANY, 0, u32::MAX / 4)
            .unwrap()
            .reply()
            .unwrap();
        x.conn.flush().unwrap();
        reply
    };
    x.events.borrow_mut().clear();
    assert_eq!(take(&x).type_, incr, "an INCR transfer");
    let mut read = Vec::new();
    loop {
        x.wait_event("the next chunk", |e| {
            matches!(e, Event::PropertyNotify(p) if p.atom == property && p.state == Property::NEW_VALUE)
        });
        x.events.borrow_mut().clear();
        let chunk = take(&x);
        if chunk.value.is_empty() {
            break;
        }
        read.extend_from_slice(&chunk.value);
    }
    assert_eq!(read.len(), text.len());
    assert!(
        read == text.as_bytes(),
        "the text read isn't the one copied"
    );
}

/// The resident memory of process `pid`, in KiB.
fn rss_kib(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap()
}

/// An X11 app that asks for a large Wayland clipboard and then never takes
/// its chunks (INCR, never deleting the property) doesn't make Pila hold
/// all of it: Pila stops reading from the source until it takes the one
/// waiting.
#[test]
fn an_x11_app_that_stops_taking_a_large_clipboard_doesnt_grow_pilas_memory() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let source_client = pila.client();
    source_client.window("source").create();
    pila.wait_focus("source");
    let device = source_client.data_device("device");
    let big = "x".repeat(64 << 20);
    let source = source_client.data_source("source", &big);
    source.offer("text/plain;charset=utf-8".into());
    device.set_selection(Some(&source), source_client.last_serial());
    source_client.flush();
    source_client.roundtrip();
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));
    let before = rss_kib(pila.pid());

    let selection = x.atom("CLIPBOARD");
    let utf8 = x.atom("UTF8_STRING");
    let property = x.atom("PILA_TEST");
    x.conn
        .convert_selection(id, selection, utf8, property, x11rb::CURRENT_TIME)
        .unwrap();
    x.conn.flush().unwrap();
    x.wait_event("SelectionNotify", |e| {
        matches!(e, Event::SelectionNotify(_))
    });
    let incr = x.atom("INCR");
    let reply = x
        .conn
        .get_property(false, id, property, AtomEnum::ANY, 0, 1)
        .unwrap()
        .reply()
        .unwrap();
    assert_eq!(reply.type_, incr, "an INCR transfer");
    // The property never deleted: the source could write all of it by now.
    std::thread::sleep(Duration::from_secs(2));
    let grown = rss_kib(pila.pid()).saturating_sub(before);
    assert!(grown < 16 << 10, "Pila grew by {grown} KiB");
    pila.settle();
}

/// The text the X11 window `id` reads from `selection` (`CLIPBOARD` or
/// `PRIMARY`) as UTF8_STRING, asking again until there is some.
fn x11_reads(x: &X11, id: u32, selection: &str) -> String {
    let selection = x.atom(selection);
    let utf8 = x.atom("UTF8_STRING");
    let property = x.atom("PILA_TEST");
    let started = Instant::now();
    loop {
        x.conn
            .convert_selection(id, selection, utf8, property, x11rb::CURRENT_TIME)
            .unwrap();
        x.conn.flush().unwrap();
        x.wait_event("SelectionNotify", |e| {
            matches!(e, Event::SelectionNotify(_))
        });
        let reply = x
            .conn
            .get_property(true, id, property, AtomEnum::ANY, 0, 1024)
            .unwrap()
            .reply()
            .unwrap();
        if !reply.value.is_empty() {
            return String::from_utf8_lossy(&reply.value).to_string();
        }
        x.events.borrow_mut().clear();
        assert!(started.elapsed() < TIMEOUT, "no selection for X");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_clipboard_goes_from_x11_to_a_wayland_client() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let answering = X11Selection::own(x, id, "CLIPBOARD", "from X");

    let reader = pila.client();
    let _device = reader.data_device("device");
    reader.window("reader").create();
    pila.wait_focus("reader");
    reader.wait("an offer", |s| s.data_offer.is_some());
    let offer = reader.lock().data_offer.clone().unwrap();
    let text = reader.receive(|fd| offer.receive("text/plain;charset=utf-8".into(), fd));
    drop(answering);
    assert_eq!(text, "from X");
}

/// While locked, an X11 app (nothing of it focused, none can be) can't take
/// the clipboard: a Wayland app pasting after the unlock doesn't get what
/// it put there.
#[test]
fn an_x11_app_cant_take_the_clipboard_while_locked() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let locker = pila.client();
    let lock = locker.lock_session();
    let surf = locker.lock_surface(&lock, "HEADLESS-1", [0, 0, 255, 255]);
    locker.wait_surface_configured(surf);
    locker.wait_logged("lock", "Locked");
    pila.wait("locked", |s| {
        s["locked"] == true && s["lock_pending"] == false
    });
    let answering = X11Selection::own(x, id, "CLIPBOARD", "from X");
    // Its TARGETS asked and answered, or refused.
    pila.stays("locked", Duration::from_millis(300), |s| {
        s["locked"] == true
    });
    lock.unlock_and_destroy();
    locker.roundtrip();
    pila.wait("unlocked", |s| s["locked"] == false);

    let reader = pila.client();
    let _device = reader.data_device("device");
    reader.window("reader").create();
    pila.wait_focus("reader");
    reader.roundtrip();
    pila.settle();
    reader.roundtrip();
    drop(answering);
    assert!(
        reader.lock().data_offer.is_none(),
        "the X11 app's clipboard reached the app"
    );
}

/// An X11 app slow to answer what its clipboard holds (TARGETS) while the
/// focus goes to a Wayland window meanwhile: that window still gets the
/// clipboard, once the app answers.
#[test]
fn the_clipboard_of_a_slow_x11_app_reaches_the_window_focused_meanwhile() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let reader = pila.client();
    let _device = reader.data_device("device");
    reader.roundtrip();
    let answering =
        X11Selection::own_slow(x, id, "CLIPBOARD", "from X", Duration::from_millis(400));
    reader.window("reader").create();
    pila.wait_focus("reader");
    reader.wait("an offer", |s| s.data_offer.is_some());
    let offer = reader.lock().data_offer.clone().unwrap();
    let text = reader.receive(|fd| offer.receive("text/plain;charset=utf-8".into(), fd));
    drop(answering);
    assert_eq!(text, "from X");
}

/// A Wayland client reads an X11 app's clipboard larger than a chunk whole
/// (INCR: Pila deletes the property, the app sets the next). Pila deleted it
/// twice a chunk, losing the next one, or taking its lack for the end.
#[test]
fn a_wayland_client_reads_a_large_x11_clipboard_whole() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let text: String = (0..(3 << 20))
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    let answering = X11Selection::own(x, id, "CLIPBOARD", text.clone());

    let reader = pila.client();
    let _device = reader.data_device("device");
    reader.window("reader").create();
    pila.wait_focus("reader");
    reader.wait("an offer", |s| s.data_offer.is_some());
    let offer = reader.lock().data_offer.clone().unwrap();
    let before = open_files(&pila);
    // One that gives up after the first bytes: nothing of it stays.
    let (gives_up, theirs) = std::io::pipe().unwrap();
    offer.receive(
        "text/plain;charset=utf-8".into(),
        std::os::fd::AsFd::as_fd(&theirs),
    );
    reader.flush();
    drop(theirs);
    std::io::Read::read_exact(&mut &gives_up, &mut [0; 10]).unwrap();
    drop(gives_up);
    for _ in 0..3 {
        let read = reader.receive(|fd| offer.receive("text/plain;charset=utf-8".into(), fd));
        assert_eq!(read.len(), text.len());
        assert!(read == text, "the text read isn't the one copied");
    }
    let started = Instant::now();
    while open_files(&pila) > before {
        assert!(started.elapsed() < TIMEOUT, "a transfer never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(answering);
}

/// The X11 app Xwayland starts for takes a selection at once (`xclip`): it's
/// what Wayland apps paste, and Pila doesn't put the one copied before back
/// over it.
#[test]
fn a_selection_taken_as_xwayland_starts_is_kept() {
    for copied_before in [false, true] {
        let mut pila = TestPila::start();
        let source_client = pila.client();
        source_client.window("source").create();
        pila.wait_focus("source");
        let device = source_client.data_device("device");
        let source = source_client.data_source("source", "copied before");
        source.offer("text/plain;charset=utf-8".into());
        if copied_before {
            device.set_selection(Some(&source), source_client.last_serial());
            source_client.roundtrip();
        }
        let Some(x) = X11::connect(&mut pila) else {
            return;
        };
        let id = x.conn.generate_id().unwrap();
        x.conn
            .create_window(
                0,
                id,
                x.root,
                0,
                0,
                1,
                1,
                0,
                x11rb::protocol::xproto::WindowClass::INPUT_ONLY,
                0,
                &Default::default(),
            )
            .unwrap();
        let answering = X11Selection::own(x, id, "CLIPBOARD", "from X");

        let reader = pila.client();
        let _device = reader.data_device("device");
        reader.window("reader").create();
        pila.wait_focus("reader");
        let started = Instant::now();
        let mut read = String::new();
        while read != "from X" {
            assert!(
                started.elapsed() < TIMEOUT,
                "copied before: {copied_before}; pasted {read:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
            reader.roundtrip();
            let offer = reader.lock().data_offer.clone();
            if let Some(offer) = offer {
                read = reader.receive(|fd| offer.receive("text/plain;charset=utf-8".into(), fd));
            }
        }
        drop(answering);
    }
}

/// A Wayland app clearing the clipboard (`wl-copy --clear`) clears an X11
/// app's too, for X11 apps as well.
#[test]
fn clearing_the_clipboard_clears_an_x11_apps() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let clipboard = x.atom("CLIPBOARD");
    let answering = X11Selection::own(x, id, "CLIPBOARD", "from X");
    let clearer = pila.client();
    let device = clearer.data_device("device");
    clearer.window("clearer").create();
    pila.wait_focus("clearer");
    clearer.wait("an offer", |s| s.data_offer.is_some());
    device.set_selection(None, clearer.last_serial());
    clearer.roundtrip();
    let other = X11::connect(&mut pila).unwrap();
    let started = Instant::now();
    let owner = || {
        let asked = other.conn.get_selection_owner(clipboard).unwrap();
        asked.reply().unwrap().owner
    };
    while owner() != x11rb::NONE {
        assert!(started.elapsed() < TIMEOUT, "an X11 app still owns it");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(answering);
}

/// An X11 app owning `selection` with `text` (UTF8_STRING), answering
/// requests for it from a thread while a Wayland client reads, in chunks
/// (INCR) if it's long; until dropped.
struct X11Selection {
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl X11Selection {
    /// The most sent whole, and the size of a chunk past it.
    const CHUNK: usize = 200_000;

    fn own(x: X11, id: u32, selection: &str, text: impl Into<String>) -> Self {
        Self::own_slow(x, id, selection, text, Duration::ZERO)
    }

    /// `own`, answering each request only after `delay` (a busy app).
    fn own_slow(
        x: X11,
        id: u32,
        selection: &str,
        text: impl Into<String>,
        delay: Duration,
    ) -> Self {
        use x11rb::protocol::xproto::{
            ChangeWindowAttributesAux, SelectionNotifyEvent, SELECTION_NOTIFY_EVENT,
        };
        let text: String = text.into();
        let incr = x.atom("INCR");
        let selection = x.atom(selection);
        let utf8 = x.atom("UTF8_STRING");
        let targets = x.atom("TARGETS");
        x.conn
            .set_selection_owner(id, selection, x11rb::CURRENT_TIME)
            .unwrap();
        x.conn.flush().unwrap();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread = {
            let done = done.clone();
            std::thread::spawn(move || {
                // What's left to send, by the window and property it goes to.
                let mut sending = std::collections::HashMap::new();
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    while let Some(event) = x.conn.poll_for_event().unwrap() {
                        if let Event::PropertyNotify(taken) = &event {
                            let to = (taken.window, taken.atom);
                            if taken.state != Property::DELETE || !sending.contains_key(&to) {
                                continue;
                            }
                            let left: &[u8] = sending[&to];
                            let (chunk, left) = left.split_at(left.len().min(Self::CHUNK));
                            x.conn
                                .change_property8(PropMode::REPLACE, to.0, to.1, utf8, chunk)
                                .unwrap();
                            x.conn.flush().unwrap();
                            if chunk.is_empty() {
                                sending.remove(&to);
                            } else {
                                sending.insert(to, left);
                            }
                            continue;
                        }
                        let Event::SelectionRequest(request) = event else {
                            continue;
                        };
                        std::thread::sleep(delay);
                        if request.target == targets {
                            x.conn
                                .change_property32(
                                    PropMode::REPLACE,
                                    request.requestor,
                                    request.property,
                                    AtomEnum::ATOM,
                                    &[targets, utf8],
                                )
                                .unwrap();
                        } else if text.len() > Self::CHUNK {
                            let to = (request.requestor, request.property);
                            let events = ChangeWindowAttributesAux::new()
                                .event_mask(EventMask::PROPERTY_CHANGE);
                            x.conn.change_window_attributes(to.0, &events).unwrap();
                            x.conn
                                .change_property32(
                                    PropMode::REPLACE,
                                    to.0,
                                    to.1,
                                    incr,
                                    &[text.len() as u32],
                                )
                                .unwrap();
                            sending.insert(to, text.as_bytes());
                        } else {
                            x.conn
                                .change_property8(
                                    PropMode::REPLACE,
                                    request.requestor,
                                    request.property,
                                    request.target,
                                    text.as_bytes(),
                                )
                                .unwrap();
                        }
                        let notify = SelectionNotifyEvent {
                            response_type: SELECTION_NOTIFY_EVENT,
                            sequence: 0,
                            time: request.time,
                            requestor: request.requestor,
                            selection: request.selection,
                            target: request.target,
                            property: request.property,
                        };
                        x.conn
                            .send_event(false, request.requestor, EventMask::NO_EVENT, notify)
                            .unwrap();
                        x.conn.flush().unwrap();
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        X11Selection {
            done,
            thread: Some(thread),
        }
    }
}

impl Drop for X11Selection {
    fn drop(&mut self) {
        self.done.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The primary selection (middle-click paste) goes from an X11 app to a
/// Wayland one, and from a Wayland app to an X11 one, as the clipboard does.
#[test]
fn the_primary_selection_goes_between_x11_and_wayland() {
    use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let answering = X11Selection::own(x, id, "PRIMARY", "selected in X");

    let wayland = pila.client();
    let manager: ZwpPrimarySelectionDeviceManagerV1 =
        wayland.bind("zwp_primary_selection_device_manager_v1", 1);
    let device = manager.get_device(&wayland.seat(), &wayland.qh, "primary".into());
    wayland.window("wayland").create();
    pila.wait_focus("wayland");
    wayland.wait("a primary offer", |s| s.primary_offer.is_some());
    let offer = wayland.lock().primary_offer.clone().unwrap();
    let text = wayland.receive(|fd| offer.receive("text/plain;charset=utf-8".into(), fd));
    drop(answering);
    assert_eq!(text, "selected in X");

    // Back the other way, to a new X11 client.
    let source = manager.create_source(
        &wayland.qh,
        common::protocols::SourceText {
            tag: "primary_source".into(),
            text: "selected in Wayland".into(),
        },
    );
    source.offer("text/plain;charset=utf-8".into());
    device.set_selection(Some(&source), wayland.last_serial());
    wayland.flush();
    wayland.roundtrip();
    let x = X11::connect(&mut pila).unwrap();
    let id = x.window("XReader", (300, 200), 0x00ff00);
    pila.wait_focus("XReader");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));
    assert_eq!(x11_reads(&x, id, "PRIMARY"), "selected in Wayland");
}

#[test]
fn an_unfocused_x11_app_cant_read_the_clipboard() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let source_client = pila.client();
    source_client.window("source").create();
    pila.wait_focus("source");
    let device = source_client.data_device("device");
    let source = source_client.data_source("source", "secret");
    source.offer("text/plain;charset=utf-8".into());
    device.set_selection(Some(&source), source_client.last_serial());
    source_client.flush();
    source_client.roundtrip();
    let clipboard = x.atom("CLIPBOARD");
    let utf8 = x.atom("UTF8_STRING");
    let property = x.atom("PILA_TEST");
    x.conn
        .convert_selection(id, clipboard, utf8, property, x11rb::CURRENT_TIME)
        .unwrap();
    x.conn.flush().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let reply = x
        .conn
        .get_property(false, id, property, AtomEnum::ANY, 0, 1024)
        .unwrap()
        .reply()
        .unwrap();
    assert_ne!(String::from_utf8_lossy(&reply.value), "secret");
}

/// An X11 app that asks what was copied only as the selection changes hands
/// (FreeRDP, to tell the remote computer) is refused then, the app copied
/// from having the keyboard: it's told again as an X11 window gets the
/// keyboard, and may read then.
#[test]
fn an_x11_app_refused_a_selection_is_told_of_it_again_with_the_keyboard() {
    use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1;
    use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.conn.xfixes_query_version(5, 0).unwrap().reply().unwrap();
    let targets = x.atom("TARGETS");
    let property = x.atom("PILA_TEST");
    // Told that `selection` changed hands, ask once what it holds: whether
    // Pila answers.
    let told_and_answered = |selection: u32| {
        x.wait_event(
            "the selection's owner",
            |e| matches!(e, Event::XfixesSelectionNotify(n) if n.selection == selection),
        );
        x.events.borrow_mut().clear();
        x.conn
            .convert_selection(id, selection, targets, property, x11rb::CURRENT_TIME)
            .unwrap();
        x.conn.flush().unwrap();
        x.wait_event("an answer", |e| matches!(e, Event::SelectionNotify(_)));
        x.events
            .borrow()
            .iter()
            .any(|e| matches!(e, Event::SelectionNotify(n) if n.property != x11rb::NONE))
    };

    let wayland = pila.client();
    let manager: ZwpPrimarySelectionDeviceManagerV1 =
        wayland.bind("zwp_primary_selection_device_manager_v1", 1);
    let primary_device = manager.get_device(&wayland.seat(), &wayland.qh, "primary".into());
    let device = wayland.data_device("device");
    for name in ["CLIPBOARD", "PRIMARY"] {
        let selection = x.atom(name);
        x.conn
            .xfixes_select_selection_input(id, selection, SelectionEventMask::SET_SELECTION_OWNER)
            .unwrap()
            .check()
            .unwrap();
        wayland.window(name).size(100, 80).create();
        pila.wait_focus(name);
        let text = "text/plain;charset=utf-8";
        if name == "CLIPBOARD" {
            let source = wayland.data_source("source", "copied");
            source.offer(text.into());
            device.set_selection(Some(&source), wayland.last_serial());
        } else {
            let source = manager.create_source(
                &wayland.qh,
                common::protocols::SourceText {
                    tag: "primary_source".into(),
                    text: "copied".into(),
                },
            );
            source.offer(text.into());
            primary_device.set_selection(Some(&source), wayland.last_serial());
        }
        wayland.flush();
        wayland.roundtrip();
        assert!(!told_and_answered(selection), "{name} read unfocused");
        x.events.borrow_mut().clear();
        // Its corner: the smaller Wayland windows are over the rest.
        let (left, top, ..) = pila.geometry("XApp");
        pila.click_at((left + 5) as f64, (top + 5) as f64);
        pila.wait_focus("XApp");
        assert!(
            told_and_answered(selection),
            "{name} refused with the keyboard"
        );
    }
}

/// An Xwayland that dies before it's ready (a broken install, a crash)
/// leaves X11 apps out, not the session: the startup command runs, apps
/// fail rather than hang, and after a few tries pila stops starting it.
#[test]
fn a_broken_xwayland_stops_being_started() {
    let (_bin, env) = fake_xwayland("xwayland-dies", "#!/bin/sh\nkill -ABRT $$\n");
    let mut pila = TestPila::start_with(Options {
        command: Some("echo started > $XDG_RUNTIME_DIR/ran".into()),
        env,
        ..Options::default()
    });
    assert_eq!(pila.wait_file("ran"), "started\n");
    let display = reserved_display(&mut pila);
    // Each try fails the app waiting; after the last one it's refused.
    let started = Instant::now();
    while !pila.log().contains("Xwayland keeps failing") {
        assert!(started.elapsed() < TIMEOUT, "Xwayland never given up on");
        assert!(x11rb::connect(Some(&display)).is_err());
    }
    pila.wait("no display left", |s| s["xwayland"].is_null());
    assert!(pila.log().contains("Xwayland failed to start"));
}

/// What Xwayland writes to its stderr (why it failed, a missing GPU
/// driver) goes to Pila's log, line by line, and a flood of it only so
/// fast.
#[test]
fn xwaylands_messages_go_to_the_log() {
    let (_bin, env) = fake_xwayland(
        "xwayland-talks",
        "#!/bin/sh\necho 'no screens found, says Xwayland' >&2\n\
         i=0; while [ $i -lt 500 ]; do echo \"line $i\" >&2; i=$((i+1)); done\nexit 1\n",
    );
    let mut pila = TestPila::start_with(Options {
        env,
        ..Options::default()
    });
    let display = reserved_display(&mut pila);
    assert!(x11rb::connect(Some(&display)).is_err());
    pila.wait_log("no screens found, says Xwayland");
    pila.wait_log("Xwayland's messages dropped");
    let log = pila.log();
    assert!(!log.contains("line 499"), "every line of a flood logged");
}

/// Mod+right drag resizes an X11 window too: from the top-left quarter its
/// top-left corner follows the pointer and the bottom-right one stays.
#[test]
fn mod_right_drag_resizes_an_x11_window_from_its_corner() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let (gx, gy, gw, gh) = pila.geometry("XApp");
    pila.move_to((gx + 30) as f64, (gy + 30) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(-40.0, -30.0);
    pila.wait("resized up and left", |s| {
        x11_window(s, "XApp")
            .is_some_and(|w| rect(&w["geometry"]) == (gx - 40, gy - 30, gw + 40, gh + 30))
    });
    pila.release("right");
    pila.key_release("Super");
    pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
}

/// An X11 window maximized in the middle of its resize stays maximized.
#[test]
fn an_x11_window_maximized_mid_resize_stays_so() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let (gx, gy, ..) = pila.geometry("XApp");
    pila.move_to((gx + 30) as f64, (gy + 30) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(-40.0, -30.0);
    pila.key("m");
    let placed = (0, BAR, 1280, 800 - BAR);
    let is_placed =
        move |s: &Value| x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == placed);
    pila.wait("maximized", is_placed);
    pila.move_by(-20.0, -20.0);
    pila.release("right");
    pila.key_release("Super");
    pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    pila.stays("maximized", Duration::from_millis(200), is_placed);
}

/// An X11 window with resize increments (`WM_NORMAL_HINTS`: a terminal's
/// cells) is resized by whole steps from its base size, with the pointer
/// and the keyboard: never to a size between two.
#[test]
fn an_x11_window_is_resized_by_its_increments() {
    use x11rb::properties::WmSizeHints;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    // 20 columns of 15 and 11 rows of 18, plus the base.
    let id = x.unmapped_window("XApp", (305, 200), 0xff0000, false);
    let hints = WmSizeHints {
        base_size: Some((5, 2)),
        size_increment: Some((15, 18)),
        ..WmSizeHints::default()
    };
    hints.set_normal_hints(&x.conn, id).unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("XApp");
    let (gx, gy, gw, gh) = pila.geometry("XApp");
    assert_eq!((gw, gh), (305, 200));

    // 40 more each way: 2 more columns (30) and 2 more rows (36).
    pila.combo("Super+Ctrl+Right");
    pila.combo("Super+Ctrl+Down");
    pila.wait("whole steps larger", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (gx, gy, 335, 236))
    });

    // 52 more with the pointer: 3 columns (45), 2 rows (36).
    pila.move_to((gx + 300) as f64, (gy + 200) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    pila.move_by(52.0, 52.0);
    pila.wait("whole steps larger again", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (gx, gy, 380, 272))
    });
    pila.release("right");
    pila.key_release("Super");
    pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    let sizes = configured_sizes(&x, id);
    assert!(
        sizes
            .iter()
            .all(|(w, h)| (w - 5) % 15 == 0 && (h - 2) % 18 == 0),
        "a size between steps: {sizes:?}"
    );
}

/// `force-close` on an X11 window ends its X client (as `xkill` does), not
/// Xwayland: another X11 app's window stays, and so does its connection.
#[test]
fn force_close_kills_the_x11_client() {
    let mut pila = TestPila::start();
    let Some(other) = X11::connect(&mut pila) else {
        return;
    };
    other.window("XOther", (200, 200), 0x00ff00);
    pila.wait_focus("XOther");
    let x = X11::connect(&mut pila).unwrap();
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    assert!(pila.msg(&["action", "force-close"]).status.success());
    pila.wait("XApp gone", |s| x11_window(s, "XApp").is_none());
    let started = Instant::now();
    while x
        .conn
        .get_input_focus()
        .map_err(|_| ())
        .and_then(|c| c.reply().map_err(|_| ()))
        .is_ok()
    {
        assert!(
            started.elapsed() < TIMEOUT,
            "its X connection is still open"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(x11_window(&pila.state(), "XOther").is_some());
    other.conn.get_input_focus().unwrap().reply().unwrap();
}

/// The sizes of the ConfigureNotify events `window` got.
fn configured_sizes(x: &X11, window: u32) -> Vec<(u16, u16)> {
    x.pump();
    let mut sizes = Vec::new();
    for event in x.events.borrow().iter() {
        if let Event::ConfigureNotify(c) = event {
            if c.window == window && sizes.last() != Some(&(c.width, c.height)) {
                sizes.push((c.width, c.height));
            }
        }
    }
    sizes
}

/// The value of the last `_NET_WM_SYNC_REQUEST` `window` got, once it has.
fn wait_sync_request(x: &X11, window: u32, after: i64) -> i64 {
    let kind = x.atom("_NET_WM_SYNC_REQUEST");
    let last = || {
        x.pump();
        x.events
            .borrow()
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::ClientMessage(m) if m.window == window => {
                    let data = m.data.as_data32();
                    (data[0] == kind)
                        .then(|| (i64::from(data[3] as i32) << 32) | i64::from(data[2]))
                }
                _ => None,
            })
    };
    let started = Instant::now();
    loop {
        if let Some(value) = last().filter(|v| *v > after) {
            return value;
        }
        assert!(started.elapsed() < TIMEOUT, "no _NET_WM_SYNC_REQUEST");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An X11 app that takes `_NET_WM_SYNC_REQUEST` (Steam, Electron, Java,
/// Wine) is resized one size at a time: however fast the pointer moves, the
/// next size waits until the app has drawn the last; and the window moves
/// with the size it has drawn, its bottom right corner staying put.
#[test]
fn an_x11_window_is_resized_in_step_with_its_drawing() {
    use x11rb::protocol::sync::{ConnectionExt as _, Int64};
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.unmapped_window("Synced", (300, 200), 0xff0000, false);
    x.conn.sync_initialize(3, 1).unwrap().reply().unwrap();
    let counter = x.conn.generate_id().unwrap();
    x.conn
        .sync_create_counter(counter, Int64 { hi: 0, lo: 0 })
        .unwrap();
    let property = x.atom("_NET_WM_SYNC_REQUEST_COUNTER");
    x.conn
        .change_property32(
            PropMode::REPLACE,
            id,
            property,
            AtomEnum::CARDINAL,
            &[counter],
        )
        .unwrap();
    let protocols = [x.atom("WM_DELETE_WINDOW"), x.atom("_NET_WM_SYNC_REQUEST")];
    let wm_protocols = x.atom("WM_PROTOCOLS");
    x.conn
        .change_property32(
            PropMode::REPLACE,
            id,
            wm_protocols,
            AtomEnum::ATOM,
            &protocols,
        )
        .unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("Synced");
    let (gx, gy, gw, gh) = pila.geometry("Synced");
    x.pump();
    x.events.borrow_mut().clear();

    // From the top-left quarter: the top left corner follows the pointer.
    pila.move_to((gx + 30) as f64, (gy + 30) as f64);
    pila.key_press("Super");
    pila.press("right");
    pila.wait("a resize grab", |s| s["pointer"]["grab"] == "resize");
    for _ in 0..3 {
        pila.move_by(-10.0, -10.0);
        pila.settle();
    }
    let first = wait_sync_request(&x, id, 0);
    // A round trip: what X sent before it is in.
    x.conn.sync_query_counter(counter).unwrap().reply().unwrap();
    // One size sent, the window where it was until the app has drawn it.
    pila.stays(
        "nothing more until the app draws",
        Duration::from_millis(300),
        |s| x11_window(s, "Synced").is_some_and(|w| rect(&w["geometry"]) == (gx, gy, gw, gh)),
    );
    assert_eq!(
        configured_sizes(&x, id).len(),
        1,
        "{:?}",
        configured_sizes(&x, id)
    );
    // Drawn: the next size the pointer asked for, the last, goes then.
    let mut value = first;
    let started = Instant::now();
    loop {
        x.conn
            .sync_set_counter(
                counter,
                Int64 {
                    hi: (value >> 32) as i32,
                    lo: value as u32,
                },
            )
            .unwrap();
        x.conn.flush().unwrap();
        let state = pila.state();
        if x11_window(&state, "Synced")
            .is_some_and(|w| rect(&w["geometry"]) == (gx - 30, gy - 30, gw + 30, gh + 30))
        {
            break;
        }
        assert!(started.elapsed() < TIMEOUT, "{state}");
        value = wait_sync_request(&x, id, value - 1);
    }
    let sizes = configured_sizes(&x, id);
    assert_eq!(
        sizes.last(),
        Some(&((gw + 30) as u16, (gh + 30) as u16)),
        "{sizes:?}"
    );
    assert!(sizes.len() <= 3, "a size at a time: {sizes:?}");
    pila.release("right");
    pila.key_release("Super");
    pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
}

/// An X11 window's own opacity (`_NET_WM_WINDOW_OPACITY`, as compositing
/// apps and `xprop`/`picom-trans` set it) over the background, with the
/// window rule `config` (none, or rounded corners).
fn x11_opacity_shows(config: &str) {
    let mut pila = TestPila::with_config(config);
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.unmapped_window("Translucent", (300, 200), 0xff0000, false);
    let opacity = x.atom("_NET_WM_WINDOW_OPACITY");
    x.conn
        .change_property32(
            PropMode::REPLACE,
            id,
            opacity,
            AtomEnum::CARDINAL,
            &[u32::MAX / 2],
        )
        .unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    let state = pila.wait("the window", |s| x11_window(s, "Translucent").is_some());
    let (wx, wy, w, h) = rect(&x11_window(&state, "Translucent").unwrap()["geometry"]);
    // Red at half over the background ([31, 33, 38]): about [143, 16, 19].
    pila.wait_pixel_is(
        (wx + w / 2) as f64,
        (wy + h / 2) as f64,
        "red at half opacity over the background",
        |[r, g, b, _]| (130..=156).contains(&r) && g < 30 && b < 30,
    );
}

#[test]
fn an_x11_windows_own_opacity_shows() {
    x11_opacity_shows("");
}

#[test]
fn an_x11_windows_own_opacity_shows_with_rounded_corners() {
    x11_opacity_shows("[[window-rule]]\napp-id = \"Translucent\"\ncorner-radius = 24\n");
}

/// An X11 window its app unmaps while its title bar is held doesn't come
/// back into the focus history as the workspace is switched: the keyboard
/// goes to the window there.
#[test]
fn an_x11_window_unmapped_mid_drag_doesnt_take_the_focus_on_another_workspace() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    pila.combo("Super+2");
    client.window("there").size(400, 300).create();
    pila.wait_focus("there");
    pila.combo("Super+1");
    let window = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let (left, top, ..) = rect(&x11_window(&pila.state(), "XApp").unwrap()["geometry"]);
    pila.move_to((left + 100) as f64, (top + 100) as f64);
    pila.key_press("Super_L");
    pila.press("left");
    pila.wait("move grab", |s| s["pointer"]["grab"] == "move");
    x.conn.unmap_window(window).unwrap();
    x.conn.flush().unwrap();
    pila.wait("unmapped", |s| x11_window(s, "XApp").is_none());
    pila.key("2");
    let state = pila.wait("workspace 2", |s| s["workspace"] == 2);
    assert_eq!(state["focused"], "there");
    pila.release("left");
    pila.key_release("Super_L");
}

/// An X11 app that grabs the keyboard (a VM, a remote desktop: XGrabKeyboard,
/// which Xwayland turns into xwayland-keyboard-grab) gets Pila's bindings'
/// keys while it has the focus, as with keyboard-shortcuts-inhibit; ungrabbed,
/// they're Pila's again.
#[test]
fn an_x11_keyboard_grab_gets_pilas_keys_while_focused() {
    use x11rb::protocol::xproto::GrabMode;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let window = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));
    let grabbed = x
        .conn
        .grab_keyboard(
            false,
            window,
            x11rb::CURRENT_TIME,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .unwrap()
        .reply()
        .unwrap();
    assert_eq!(grabbed.status, x11rb::protocol::xproto::GrabStatus::SUCCESS);
    pila.wait("the grab", |s| s["shortcuts_inhibited"] == true);
    // Super+m maximizes no more: m goes to the app (X keycode = evdev + 8).
    pila.combo("Super+m");
    x.wait_event("m", |e| matches!(e, Event::KeyPress(k) if k.detail == 58));
    assert_eq!(
        x11_window(&pila.settle(), "XApp").unwrap()["maximized"],
        false
    );
    // Ungrabbed: Pila's again.
    x.conn.ungrab_keyboard(x11rb::CURRENT_TIME).unwrap();
    x.conn.flush().unwrap();
    pila.wait("no grab", |s| s["shortcuts_inhibited"] == false);
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["maximized"] == true)
    });
}

/// `toggle-shortcuts-inhibit` (Mod+Escape) gets Pila's keys back from an X11
/// app holding a keyboard grab, and gives them to it again.
#[test]
fn toggle_shortcuts_inhibit_escapes_an_x11_keyboard_grab() {
    use x11rb::protocol::xproto::GrabMode;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let window = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));
    x.conn
        .grab_keyboard(
            false,
            window,
            x11rb::CURRENT_TIME,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .unwrap()
        .reply()
        .unwrap();
    pila.wait("the grab", |s| s["shortcuts_inhibited"] == true);
    pila.combo("Super+Escape");
    pila.wait("Pila's keys", |s| s["shortcuts_inhibited"] == false);
    pila.combo("Super+m");
    pila.wait("maximized", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["maximized"] == true)
    });
    pila.combo("Super+Escape");
    pila.wait("the app's keys again", |s| s["shortcuts_inhibited"] == true);
}

/// An X11 keyboard grab doesn't hold the focus: a click on another window
/// takes it, and Pila's bindings work there.
#[test]
fn an_x11_keyboard_grab_doesnt_keep_the_focus() {
    use x11rb::protocol::xproto::GrabMode;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    client.window("b").size(300, 200).create();
    pila.wait_focus("b");
    let window = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));
    x.conn
        .grab_keyboard(
            false,
            window,
            x11rb::CURRENT_TIME,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .unwrap()
        .reply()
        .unwrap();
    pila.wait("the grab", |s| s["shortcuts_inhibited"] == true);
    // The Wayland window, clear of the X11 one.
    let state = pila.settle();
    let (bx, by, bw, bh) = geometry_in(&state, "b");
    let (xx, xy, xw, xh) = rect(&x11_window(&state, "XApp").unwrap()["geometry"]);
    let spot = [
        (bx + 5, by + 5),
        (bx + bw - 5, by + bh - 5),
        (bx + 5, by + bh - 5),
        (bx + bw - 5, by + 5),
    ]
    .into_iter()
    .find(|&(px, py)| !(xx..xx + xw).contains(&px) || !(xy..xy + xh).contains(&py))
    .expect("a part of b the X11 window doesn't cover");
    pila.click_at(spot.0 as f64, spot.1 as f64);
    pila.wait_focus("b");
    assert_eq!(pila.state()["shortcuts_inhibited"], false);
    pila.combo("Super+m");
    pila.wait("b maximized", |s| {
        window_in(s, "b").is_some_and(|w| w["maximized"] == true)
    });
}

/// An X11 app resizing and moving its own window (`ConfigureWindow`, as
/// xterm does for an escape sequence, a game for a new resolution, Wine for
/// its windows): it gets both, though Pila's title bar stays on the output
/// (5, 5 asked for, the window goes below its bar).
/// An X11 window moving itself across two outputs whose tops differ keeps
/// Pila's title bar on the output it's mostly on: it was kept on the first
/// output that overlapped, and the title bar went above the second's top.
#[test]
fn an_x11_window_moving_across_outputs_keeps_its_title_bar_on_the_one_its_mostly_on() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: "[[output]]\nname = \"B\"\nposition = [1280, 200]\n".into(),
        ..Options::default()
    });
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    // 80 px on A, 420 on B; its top above B's.
    x.conn
        .configure_window(
            id,
            &ConfigureWindowAux::new()
                .x(1200)
                .y(150)
                .width(500)
                .height(300),
        )
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("moved under B's top", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (1200, 228, 500, 300))
    });
}

#[test]
fn an_x11_window_can_resize_and_move_itself() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.conn
        .configure_window(
            id,
            &ConfigureWindowAux::new().x(5).y(5).width(500).height(350),
        )
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("resized and moved", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (5, 28, 500, 350))
    });
    wait_x11_at(&x, id, (5, 28));
    let started = Instant::now();
    while x.conn.get_geometry(id).unwrap().reply().unwrap().width != 500 {
        assert!(started.elapsed() < TIMEOUT, "X wasn't told the new size");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Only a size: it stays where it is.
    x.conn
        .configure_window(id, &ConfigureWindowAux::new().width(400))
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("resized in place", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (5, 28, 400, 350))
    });
    // Off every output: the move is refused, not the size.
    x.conn
        .configure_window(id, &ConfigureWindowAux::new().x(5000).y(5000).width(300))
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("resized, not moved", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (5, 28, 300, 350))
    });
    wait_x11_at(&x, id, (5, 28));
}

/// Wait until X has `id`'s top-left corner at `at` (root coordinates).
#[track_caller]
fn wait_x11_at(x: &X11, id: u32, at: (i64, i64)) {
    let started = Instant::now();
    loop {
        let t = x
            .conn
            .translate_coordinates(id, x.root, 0, 0)
            .unwrap()
            .reply()
            .unwrap();
        if (i64::from(t.dst_x), i64::from(t.dst_y)) == at {
            return;
        }
        assert!(
            started.elapsed() < TIMEOUT,
            "X has it at {},{}, not {at:?}",
            t.dst_x,
            t.dst_y
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A window whose app gives a position (`WM_NORMAL_HINTS` USPosition, as
/// `xterm -geometry +100+150` does, or PPosition) opens there, not centered;
/// one that gives none is centered as before.
#[test]
fn an_x11_window_with_a_position_opens_there() {
    use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    for (class, spec) in [
        ("User", WmSizeHintsSpecification::UserSpecified),
        ("Program", WmSizeHintsSpecification::ProgramSpecified),
    ] {
        let id = x.unmapped_window(class, (300, 200), 0xff0000, false);
        x.conn
            .configure_window(id, &ConfigureWindowAux::new().x(100).y(150))
            .unwrap();
        let hints = WmSizeHints {
            position: Some((spec, 100, 150)),
            ..WmSizeHints::default()
        };
        hints.set_normal_hints(&x.conn, id).unwrap();
        x.conn.map_window(id).unwrap();
        x.conn.flush().unwrap();
        pila.wait_focus(class);
        assert_eq!(
            rect(&x11_window(&pila.state(), class).unwrap()["geometry"]),
            (100, 150, 300, 200)
        );
        wait_x11_at(&x, id, (100, 150));
    }
    // No position given: centered on the output, below its title bar.
    let id = x.unmapped_window("Centered", (300, 200), 0x00ff00, false);
    x.conn
        .configure_window(id, &ConfigureWindowAux::new().x(100).y(150))
        .unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("Centered");
    let (gx, gy, ..) = rect(&x11_window(&pila.state(), "Centered").unwrap()["geometry"]);
    assert_eq!((gx, gy), ((1280 - 300) / 2, (800 - 200 - 28) / 2 + 28));
}

/// An X11 window that gives a position on another output than the
/// pointer's and maps fullscreen or maximized (a game set to the second
/// monitor, an app restoring a maximized window there) fills the output it
/// asked for, and goes back to the place and size it gave when restored.
#[test]
fn an_x11_window_filled_from_the_start_fills_the_output_it_asked_for() {
    use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    pila.move_to(640.0, 400.0);
    for (class, states, filled) in [
        (
            "Game",
            &["_NET_WM_STATE_FULLSCREEN"][..],
            (1280, 0, 1280, 800),
        ),
        (
            "Office",
            &[
                "_NET_WM_STATE_MAXIMIZED_VERT",
                "_NET_WM_STATE_MAXIMIZED_HORZ",
            ][..],
            (1280, 28, 1280, 772),
        ),
    ] {
        let id = x.unmapped_window(class, (300, 200), 0xff0000, false);
        x.conn
            .configure_window(id, &ConfigureWindowAux::new().x(1280 + 100).y(150))
            .unwrap();
        let hints = WmSizeHints {
            position: Some((WmSizeHintsSpecification::ProgramSpecified, 1280 + 100, 150)),
            ..WmSizeHints::default()
        };
        hints.set_normal_hints(&x.conn, id).unwrap();
        x.set_net_wm_state(id, states);
        x.conn.map_window(id).unwrap();
        x.conn.flush().unwrap();
        pila.wait(&format!("{class} fills B"), |s| {
            x11_window(s, class).is_some_and(|w| rect(&w["geometry"]) == filled)
        });
        x.net_wm_state(id, false, states);
        pila.wait(&format!("{class} restored where it asked"), |s| {
            x11_window(s, class).is_some_and(|w| rect(&w["geometry"]) == (1380, 150, 300, 200))
        });
    }
}

/// A borderless window of its output's size (a game of the SDL 1 days, which
/// asks to be at 0,0 once it has mapped) covers the output, panels
/// included: no title bar pushes it down.
#[test]
fn a_borderless_output_sized_x11_window_goes_to_the_corner_it_asks_for() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    // A panel along the top, which the window covers.
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
    };
    let panel = pila.client();
    let spec = common::protocols::LayerSpec {
        layer: Layer::Top,
        anchor: Anchor::Top | Anchor::Left | Anchor::Right,
        size: (0, 30),
        exclusive_zone: 30,
        ..Default::default()
    };
    let (bar, _) = panel.layer_surface("bar", &spec, [255, 0, 0, 255]);
    panel.wait_surface_configured(bar);
    pila.settle();
    let id = x.unmapped_window("Game", (1280, 800), 0xff0000, false);
    // `_MOTIF_WM_HINTS`: flags decorations, functions, decorations none.
    let motif = x.atom("_MOTIF_WM_HINTS");
    x.conn
        .change_property32(PropMode::REPLACE, id, motif, motif, &[2, 0, 0, 0, 0])
        .unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("Game");
    x.conn
        .configure_window(id, &ConfigureWindowAux::new().x(0).y(0))
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("at the corner", |s| {
        x11_window(s, "Game")
            .is_some_and(|w| rect(&w["geometry"]) == (0, 0, 1280, 800) && w["title_bar"] == false)
    });
    wait_x11_at(&x, id, (0, 0));
}

/// An X11 window that drops Pila's title bar (`_MOTIF_WM_HINTS`, no
/// decorations) has the bar's place redrawn, on whichever output it was:
/// here A, above B, which the window itself is on. Measured without the bar
/// it no longer has, the window redrew B alone, and A kept showing the bar.
#[test]
fn an_x11_window_dropping_its_title_bar_redraws_it_on_another_output() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        // No shadow to reach past the window: what's redrawn around it is
        // the window alone.
        config: "[shadow]\nenabled = false\nsize = 0\noffset = [0, 0]\n\
                 [[output]]\nname = \"B\"\nposition = [0, 800]\n"
            .into(),
        ..Options::default()
    });
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let geometry =
        |pila: &mut TestPila| rect(&x11_window(&pila.state(), "XApp").unwrap()["geometry"]);
    let (wx, wy, _, _) = geometry(&mut pila);
    // Its bar's top on A, the window on B, 10 px below A. Dragged with Mod,
    // by its middle: by its bar, it would be dropped at the edge A and B
    // share, and snap.
    pila.move_to((wx + 50) as f64, (wy + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.move_by(20.0, 0.0);
    pila.wait("a move grab", |s| s["pointer"]["grab"] == "move");
    pila.move_to((wx + 70) as f64, 910.0);
    pila.release("left");
    pila.key_release("Super");
    pila.wait("the window on B, its bar on A", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]).1 == 810)
    });
    let (bx, by) = ((wx + 40) as f64, 795.0);
    // The pointer away on B: left on the bar, its cursor would redraw A.
    pila.move_to(1200.0, 1500.0);
    pila.settle();
    let bar = pila.pixel(bx, by);
    let motif = x.atom("_MOTIF_WM_HINTS");
    x.conn
        .change_property32(PropMode::REPLACE, id, motif, motif, &[2, 0, 0, 0, 0])
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("no title bar", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["title_bar"] == false)
    });
    pila.wait_pixel_is(bx, by, "not the bar", |px| px != bar);
}

/// An X11 app that resizes its own window while it's fullscreen, maximized
/// or snapped (a game changing resolution) keeps the size Pila gave it: it
/// would otherwise be smaller and still marked fullscreen. X is told the
/// size it keeps.
#[test]
fn a_filled_x11_window_keeps_its_size_when_it_asks_for_another() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let ask = |x: &X11| {
        x.conn
            .configure_window(id, &ConfigureWindowAux::new().width(500).height(350))
            .unwrap();
        x.conn.flush().unwrap();
    };
    let x_size = |x: &X11| {
        let geometry = x.conn.get_geometry(id).unwrap().reply().unwrap();
        (geometry.width, geometry.height)
    };
    for (how, filled) in [
        ("fullscreen", (0, 0, 1280, 800)),
        ("maximized", (0, 28, 1280, 772)),
        ("snapped", (0, 28, 640, 772)),
    ] {
        match how {
            "fullscreen" => x.net_wm_state(id, true, &["_NET_WM_STATE_FULLSCREEN"]),
            "maximized" => pila.combo("Super+m"),
            _ => pila.combo("Super+Left"),
        }
        pila.wait(how, |s| {
            x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == filled)
        });
        ask(&x);
        pila.settle();
        x.conn.get_input_focus().unwrap().reply().unwrap();
        pila.stays(
            &format!("{how}, at its size"),
            Duration::from_millis(300),
            |s| x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == filled),
        );
        assert_eq!(
            x_size(&x),
            (filled.2 as u16, filled.3 as u16),
            "{how}: X keeps the size"
        );
        match how {
            "fullscreen" => x.net_wm_state(id, false, &["_NET_WM_STATE_FULLSCREEN"]),
            "maximized" => pila.combo("Super+m"),
            _ => pila.combo("Super+Right"),
        }
        pila.wait("back", |s| {
            x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) != filled)
        });
    }
}

/// An X11 app's `_GTK_FRAME_EXTENTS` as large as X allows (each side
/// `i32::MAX`, past its window's size) is a shadow bigger than the window:
/// mapping, moving and snapping it don't overflow Pila's arithmetic (which
/// ended debug builds).
#[test]
fn an_x11_window_with_absurd_frame_extents_is_still_managed() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.unmapped_window("XApp", (340, 240), 0xff0000, false);
    let extents = x.atom("_GTK_FRAME_EXTENTS");
    x.conn
        .change_property32(
            PropMode::REPLACE,
            id,
            extents,
            AtomEnum::CARDINAL,
            &[0x7fff_ffff; 4],
        )
        .unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("XApp");
    x.conn
        .configure_window(id, &ConfigureWindowAux::new().x(100).y(100))
        .unwrap();
    x.conn.flush().unwrap();
    pila.settle();
    pila.combo("Super+Left");
    pila.wait("snapped", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["snapped"] == "left")
    });
    pila.combo("Super+Up");
    pila.settle();
    assert!(pila.alive());
}

/// An X11 window that draws its own shadow (`_GTK_FRAME_EXTENTS`, GTK on
/// X11) fills the half it's snapped to and the output it's maximized on with
/// what it shows: X gets the rectangle with the shadow around it.
#[test]
fn an_x11_window_with_a_shadow_fills_with_what_it_shows() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.unmapped_window("XApp", (340, 240), 0xff0000, false);
    let extents = x.atom("_GTK_FRAME_EXTENTS");
    // left, right, top, bottom
    x.conn
        .change_property32(
            PropMode::REPLACE,
            id,
            extents,
            AtomEnum::CARDINAL,
            &[20, 20, 20, 20],
        )
        .unwrap();
    x.conn.map_window(id).unwrap();
    x.conn.flush().unwrap();
    pila.wait_focus("XApp");
    pila.combo("Super+Left");
    let state = pila.wait("snapped", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["snapped"] == "left" && w["geometry"]["w"] != 300)
    });
    assert_eq!(
        rect(&x11_window(&state, "XApp").unwrap()["geometry"]),
        (0, 28, 640, 772)
    );
    let on_root = |x: &X11| {
        let g = x.conn.get_geometry(id).unwrap().reply().unwrap();
        let at = x
            .conn
            .translate_coordinates(id, x.root, 0, 0)
            .unwrap()
            .reply()
            .unwrap();
        (at.dst_x, at.dst_y, g.width, g.height)
    };
    assert_eq!(
        on_root(&x),
        (-20, 8, 680, 812),
        "X has the window where it's drawn, its shadow around what it shows"
    );
    // The shadow dropped, as GTK does when tiled: what it shows fills the
    // half again.
    x.conn
        .change_property32(
            PropMode::REPLACE,
            id,
            extents,
            AtomEnum::CARDINAL,
            &[0, 0, 0, 0],
        )
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("the half again, without a shadow", |s| {
        x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == (0, 28, 640, 772))
    });
    let started = Instant::now();
    loop {
        let g = on_root(&x);
        if g == (0, 28, 640, 772) {
            break;
        }
        assert!(started.elapsed() < TIMEOUT, "X: {g:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Press the left button at (x, y), on an X11 window, and wait for the app
/// to see it.
fn press_on_x11(pila: &mut TestPila, x: &X11, at: (i64, i64)) {
    let presses = |x: &X11| {
        x.events
            .borrow()
            .iter()
            .filter(|e| matches!(e, Event::ButtonPress(_)))
            .count()
    };
    x.pump();
    let before = presses(x);
    pila.move_to(at.0 as f64, at.1 as f64);
    pila.press("left");
    let started = Instant::now();
    loop {
        x.pump();
        if presses(x) > before {
            break;
        }
        assert!(started.elapsed() < TIMEOUT, "X11: no button press");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An X11 app with a title bar or handles of its own (Electron, Chrome,
/// Steam) hands a drag of them to the window manager with
/// `_NET_WM_MOVERESIZE` while the button is held: Pila moves or resizes the
/// window until it's released, from the edge the app named.
#[test]
fn an_x11_app_can_start_a_move_or_resize_of_its_window() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let (gx, gy, gw, gh) = pila.geometry("XApp");
    // `_NET_WM_MOVERESIZE`: x_root, y_root, direction, button, source (an app).
    let drag = |pila: &mut TestPila, at: (i64, i64), direction: u32, by: (f64, f64)| {
        press_on_x11(pila, &x, at);
        x.root_message(
            id,
            "_NET_WM_MOVERESIZE",
            [at.0 as u32, at.1 as u32, direction, 1, 1],
        );
        let kind = if direction == 8 { "move" } else { "resize" };
        pila.wait(kind, |s| s["pointer"]["grab"] == kind);
        pila.move_by(by.0, by.1);
    };
    let geometry_is = |pila: &mut TestPila, what: &str, want: (i64, i64, i64, i64)| {
        pila.wait(what, |s| {
            x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == want)
        });
        pila.release("left");
        pila.wait("the grab ends", |s| s["pointer"]["grabbed"] == false);
    };

    // Moved (direction 8), by the top of the window.
    drag(&mut pila, (gx + 50, gy + 10), 8, (60.0, 40.0));
    let (gx, gy) = (gx + 60, gy + 40);
    geometry_is(&mut pila, "moved", (gx, gy, gw, gh));
    // Resized from the bottom right corner (4): the top left stays.
    drag(&mut pila, (gx + gw - 5, gy + gh - 5), 4, (50.0, 30.0));
    let (gw, gh) = (gw + 50, gh + 30);
    geometry_is(&mut pila, "resized from the bottom right", (gx, gy, gw, gh));
    // From the top left corner (0): the bottom right stays.
    drag(&mut pila, (gx + 5, gy + 5), 0, (-30.0, -20.0));
    let (gx, gy, gw, gh) = (gx - 30, gy - 20, gw + 30, gh + 20);
    geometry_is(&mut pila, "resized from the top left", (gx, gy, gw, gh));

    // Every other edge an app may name: only that edge (or corner) follows
    // the pointer, which moves by (20, 10) each time.
    // (direction, where on the window, the new geometry from the old one)
    type Grow = fn((i64, i64, i64, i64)) -> (i64, i64, i64, i64);
    let edges: [(u32, &str, (i64, i64), Grow); 6] = [
        (1, "top", (50, 3), |(x, y, w, h)| (x, y + 10, w, h - 10)),
        (2, "top right", (-5, 3), |(x, y, w, h)| {
            (x, y + 10, w + 20, h - 10)
        }),
        (3, "right", (-3, 50), |(x, y, w, h)| (x, y, w + 20, h)),
        (5, "bottom", (50, -3), |(x, y, w, h)| (x, y, w, h + 10)),
        (6, "bottom left", (5, -3), |(x, y, w, h)| {
            (x + 20, y, w - 20, h + 10)
        }),
        (7, "left", (3, 50), |(x, y, w, h)| (x + 20, y, w - 20, h)),
    ];
    let mut geometry = (gx, gy, gw, gh);
    for (direction, edge, (dx, dy), grow) in edges {
        let (x, y, w, h) = geometry;
        // Negative offsets count from the right or bottom edge.
        let at = (
            if dx < 0 { x + w + dx } else { x + dx },
            if dy < 0 { y + h + dy } else { y + dy },
        );
        drag(&mut pila, at, direction, (20.0, 10.0));
        geometry = grow(geometry);
        geometry_is(&mut pila, &format!("resized from the {edge}"), geometry);
    }
}

/// An X11 app outside a sandbox asking to share the screen (no app id) is
/// named by the X11 window it says it asks from (`parent_window`
/// `x11:<id>`): its class.
#[test]
fn an_x11_app_is_named_by_its_window_in_the_share_picker() {
    use common::pipewire::{Daemon, Portal};
    let bus = notifications::Bus::start();
    let pipewire = Daemon::start();
    let mut pila = TestPila::start_with(Options {
        env: vec![bus.env(), pipewire.env()],
        ..Options::default()
    });
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait("the X11 window", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["mapped"] == true)
    });
    let mut portal = Portal::connect(&bus.address);
    portal.parent_window = format!("x11:{id:x}");
    let started = portal.request("x11named", "", 1);
    let state = pila.wait("the picker", |s| s["share_picker"]["shown"] == true);
    assert_eq!(state["share_picker"]["app"], "XApp");
    pila.key("Escape");
    assert_eq!(started.answer().0, 1);
}

/// A game through Xwayland hides its cursor (XFixes) and warps the pointer
/// within its window: Xwayland locks the pointer and hints where its cursor
/// is, which Pila's pointer follows (the window found by its surface, an
/// X11 window having no toplevel), so it doesn't jump back when the cursor
/// shows again and the lock goes.
#[test]
fn an_x11_game_hiding_its_cursor_locks_the_pointer_where_it_warps_it() {
    use x11rb::protocol::xfixes::ConnectionExt as _;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("Game", (400, 300), 0x0000ff);
    pila.wait_focus("Game");
    let (gx, gy, _, _) = pila.geometry("Game");
    pila.move_to((gx + 50) as f64, (gy + 50) as f64);
    pila.wait("the pointer over the game", |s| {
        s["pointer"]["focus"] == "Game"
    });

    x.conn.xfixes_query_version(5, 0).unwrap().reply().unwrap();
    x.conn.xfixes_hide_cursor(id).unwrap();
    x.conn
        .warp_pointer(x11rb::NONE, id, 0, 0, 0, 0, 200, 150)
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("locked where the game put it", |s| {
        s["pointer"]["constrained"] == true
            && s["pointer"]["x"] == (gx + 200) as f64
            && s["pointer"]["y"] == (gy + 150) as f64
    });

    x.conn.xfixes_show_cursor(id).unwrap();
    x.conn.flush().unwrap();
    let state = pila.wait("unlocked", |s| s["pointer"]["constrained"] == false);
    assert_eq!(
        (state["pointer"]["x"].clone(), state["pointer"]["y"].clone()),
        (
            serde_json::json!((gx + 200) as f64),
            serde_json::json!((gy + 150) as f64)
        ),
        "the pointer stays where the game's cursor was"
    );
    // And moves again from there.
    pila.move_by(10.0, 5.0);
    pila.wait("moved from the hint", |s| {
        s["pointer"]["x"] == (gx + 210) as f64 && s["pointer"]["y"] == (gy + 155) as f64
    });
}

/// A menu of an X11 app a rule blocks out of captures (an override-redirect
/// window of the same program, unmatched by the rule itself) is black in
/// them too.
#[test]
fn an_x11_menu_of_a_blocked_app_is_black_in_captures() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"Secret\"\nblock-out-from = \"capture\"\n",
    );
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    // Another app, not blocked, a program of its own (another pid).
    const OTHER_PID: u32 = 1;
    let plain = x11.unmapped_window("Plain", (300, 200), 0x0000ff, false);
    x11.set_pid_to(plain, OTHER_PID);
    x11.conn.map_window(plain).unwrap();
    x11.conn.flush().unwrap();
    pila.wait_focus("Plain");
    let secret = x11.window("Secret", (300, 200), 0xff0000);
    pila.wait_focus("Secret");
    // The blocked app's menus: one by its pid, one transient for it alone.
    x11.menu((900, 500), (100, 80));
    x11.override_redirect_of(
        (900, 100),
        (100, 80),
        Some("_NET_WM_WINDOW_TYPE_POPUP_MENU"),
        None,
        Some(secret),
    );
    // The other app's: by its pid, and transient for it alone.
    x11.override_redirect_of(
        (700, 500),
        (100, 80),
        Some("_NET_WM_WINDOW_TYPE_POPUP_MENU"),
        Some(OTHER_PID),
        None,
    );
    x11.override_redirect_of(
        (700, 100),
        (100, 80),
        Some("_NET_WM_WINDOW_TYPE_POPUP_MENU"),
        None,
        Some(plain),
    );
    for (x, y) in [
        (950.0, 540.0),
        (950.0, 140.0),
        (750.0, 540.0),
        (750.0, 140.0),
    ] {
        pila.wait_pixel(x, y, [0, 255, 0, 255]);
    }
    pila.settle();

    let client = pila.client();
    let (_frame, file) = client.screencopy("HEADLESS-1", "copy");
    let pixel = |x, y| common::protocols::read_pixel(&file, 1280, x, y);
    assert_eq!(
        pixel(950, 540),
        [0, 0, 0],
        "the blocked app's menu, by its pid"
    );
    assert_eq!(
        pixel(950, 140),
        [0, 0, 0],
        "the blocked app's menu, transient"
    );
    assert_eq!(
        pixel(750, 540),
        [0, 255, 0],
        "the other app's menu, by its pid"
    );
    assert_eq!(
        pixel(750, 140),
        [0, 255, 0],
        "the other app's menu, transient"
    );
}

/// An X11 menu already open when its app's title begins (or stops) matching
/// a `block-out-from = "capture"` rule follows it in captures.
#[test]
fn an_open_x11_menu_follows_its_apps_block_out_rule_on_title_change() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\ntitle = \"Secret\"\nblock-out-from = \"capture\"\n",
    );
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    let app = x11.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x11.menu((900, 500), (100, 80));
    x11.override_redirect_of(
        (900, 100),
        (100, 80),
        Some("_NET_WM_WINDOW_TYPE_POPUP_MENU"),
        None,
        Some(app),
    );
    for (x, y) in [(950.0, 540.0), (950.0, 140.0)] {
        pila.wait_pixel(x, y, [0, 255, 0, 255]);
    }
    pila.settle();

    let client = pila.client();
    let (_frame, file) = client.screencopy("HEADLESS-1", "copy_before");
    let pixel = |file, x, y| common::protocols::read_pixel(file, 1280, x, y);
    assert_eq!(pixel(&file, 950, 540), [0, 255, 0], "pid menu before");
    assert_eq!(pixel(&file, 950, 140), [0, 255, 0], "transient menu before");

    x11.conn
        .change_property8(
            PropMode::REPLACE,
            app,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"Secret",
        )
        .unwrap();
    x11.conn.flush().unwrap();
    pila.wait("title changed to Secret", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["title"] == "Secret")
    });
    pila.settle();

    let (_frame, file) = client.screencopy("HEADLESS-1", "copy_blocked");
    assert_eq!(pixel(&file, 950, 540), [0, 0, 0], "pid menu once blocked");
    assert_eq!(
        pixel(&file, 950, 140),
        [0, 0, 0],
        "transient menu once blocked"
    );

    x11.conn
        .change_property8(
            PropMode::REPLACE,
            app,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"Plain",
        )
        .unwrap();
    x11.conn.flush().unwrap();
    pila.wait("title changed to Plain", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["title"] == "Plain")
    });
    pila.settle();

    let (_frame, file) = client.screencopy("HEADLESS-1", "copy_unblocked");
    assert_eq!(
        pixel(&file, 950, 540),
        [0, 255, 0],
        "pid menu once unblocked"
    );
    assert_eq!(
        pixel(&file, 950, 140),
        [0, 255, 0],
        "transient menu once unblocked"
    );
}

// --- Drag and drop between X11 and Wayland (XDND) -------------------------
//
// Smithay's window manager bridges XDND: a Wayland drag over an X11 window
// becomes XdndEnter/Position/Drop sent to it from the window manager's own
// window, and an X11 app owning `XdndSelection` while the left button is
// held starts a drag in Pila, its XDND messages answered by a window the
// size of the screen that the window manager maps above X's others (its
// proxy for every Wayland window). The X11 apps below play a toolkit's part
// on a thread, as its event loop would (GTK 3, Qt): XDND version 5, a type
// list past three types, one XdndPosition at a time until its XdndStatus.

/// What an X11 app taking part in a drag and drop saw and did, in order.
#[derive(Clone, Default)]
struct XdndLog(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl XdndLog {
    fn push(&self, entry: String) {
        self.0.lock().unwrap().push(entry);
    }

    fn has(&self, text: &str) -> bool {
        self.0.lock().unwrap().iter().any(|e| e.contains(text))
    }

    fn entries(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    /// Whether a dragging app is over a window it entered (and hasn't left).
    fn in_a_window(&self) -> bool {
        let entries = self.0.lock().unwrap();
        let mut moves = entries
            .iter()
            .filter(|e| e.starts_with("entered") || e.as_str() == "left");
        moves.next_back().is_some_and(|e| e.starts_with("entered"))
    }

    #[track_caller]
    fn wait(&self, text: &str) {
        let started = Instant::now();
        while !self.has(text) {
            assert!(
                started.elapsed() < TIMEOUT,
                "X11: no {text:?} in {:?}",
                self.entries()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// The XDND atoms, interned once.
struct XdndAtoms {
    selection: u32,
    aware: u32,
    proxy: u32,
    type_list: u32,
    enter: u32,
    position: u32,
    status: u32,
    leave: u32,
    drop: u32,
    finished: u32,
    copy: u32,
    targets: u32,
    utf8: u32,
    property: u32,
}

impl XdndAtoms {
    fn new(x: &X11) -> Self {
        XdndAtoms {
            selection: x.atom("XdndSelection"),
            aware: x.atom("XdndAware"),
            proxy: x.atom("XdndProxy"),
            type_list: x.atom("XdndTypeList"),
            enter: x.atom("XdndEnter"),
            position: x.atom("XdndPosition"),
            status: x.atom("XdndStatus"),
            leave: x.atom("XdndLeave"),
            drop: x.atom("XdndDrop"),
            finished: x.atom("XdndFinished"),
            copy: x.atom("XdndActionCopy"),
            targets: x.atom("TARGETS"),
            utf8: x.atom("UTF8_STRING"),
            property: x.atom("PILA_DND"),
        }
    }
}

/// The XDND version these apps speak, the newest.
const XDND_VERSION: u32 = 5;

/// What GTK 3 offers for a text drag: past the three types an XdndEnter
/// holds, so in `XdndTypeList`.
const TEXT_TYPES: [&str; 6] = [
    "UTF8_STRING",
    "COMPOUND_TEXT",
    "TEXT",
    "STRING",
    "text/plain;charset=utf-8",
    "text/plain",
];

/// A client message of `kind` with `data` to `window`, as XDND sends them.
fn xdnd_send(x: &X11, window: u32, kind: u32, data: [u32; 5]) {
    let event = ClientMessageEvent::new(32, window, kind, data);
    x.conn
        .send_event(false, window, EventMask::NO_EVENT, event)
        .unwrap();
    x.conn.flush().unwrap();
}

fn atom_name(x: &X11, atom: u32) -> String {
    String::from_utf8_lossy(&x.conn.get_atom_name(atom).unwrap().reply().unwrap().name).to_string()
}

/// An X11 app's side of a drag and drop, answering X's events on a thread
/// until dropped (or `kill`ed, its connection closed as a crash would).
struct XdndApp {
    log: XdndLog,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl XdndApp {
    fn spawn(x: X11, run: impl FnOnce(X11, &XdndLog, &dyn Fn() -> bool) + Send + 'static) -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        let log = XdndLog::default();
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let thread = {
            let (log, done) = (log.clone(), done.clone());
            std::thread::spawn(move || run(x, &log, &|| !done.load(Ordering::Relaxed)))
        };
        XdndApp {
            log,
            done,
            thread: Some(thread),
        }
    }

    /// An app dragging `text` from its `window` (mapped, focused): it
    /// starts at the pointer's first move with the left button held on it,
    /// takes the pointer and `XdndSelection` then, and finds the window to
    /// talk to under the pointer at each move (the first down from the root
    /// that is `XdndAware`, or its `XdndProxy`). Released over a window that
    /// accepted, it drops; Escape cancels.
    fn source(x: X11, window: u32, text: &'static str) -> Self {
        use x11rb::protocol::xproto::{ChangeWindowAttributesAux, GrabMode};
        // Checked (a round trip): X has the button's motion selected before
        // the test presses. A press that comes first takes the implicit grab
        // with the window's mask then, and that grab never reports motion.
        x.conn
            .change_window_attributes(
                window,
                &ChangeWindowAttributesAux::new().event_mask(
                    EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::BUTTON_MOTION
                        | EventMask::KEY_PRESS
                        | EventMask::FOCUS_CHANGE,
                ),
            )
            .unwrap()
            .check()
            .unwrap();
        Self::spawn(x, move |x, log, go_on| {
            let a = XdndAtoms::new(&x);
            let types: Vec<u32> = TEXT_TYPES.iter().map(|t| x.atom(t)).collect();
            // The press's time, from the press to the drag's end.
            let mut pressed: Option<u32> = None;
            let mut dragging = false;
            // The window under the pointer and where its messages go.
            let mut target: Option<(u32, u32)> = None;
            let mut waiting_status = false;
            let mut pending: Option<(i16, i16, u32)> = None;
            let mut accepted = false;
            let mut released: Option<u32> = None;
            let target_at = |rx: i16, ry: i16| -> Option<(u32, u32)> {
                let mut parent = x.root;
                loop {
                    let child = x
                        .conn
                        .translate_coordinates(x.root, parent, rx, ry)
                        .ok()?
                        .reply()
                        .ok()?
                        .child;
                    if child == x11rb::NONE {
                        return None;
                    }
                    let aware = x
                        .conn
                        .get_property(false, child, a.aware, AtomEnum::ATOM, 0, 1)
                        .ok()?
                        .reply()
                        .ok()?;
                    if aware.value32().and_then(|mut v| v.next()).is_some() {
                        let proxy = x
                            .conn
                            .get_property(false, child, a.proxy, AtomEnum::WINDOW, 0, 1)
                            .ok()?
                            .reply()
                            .ok()?;
                        let to = proxy.value32().and_then(|mut v| v.next());
                        return Some((child, to.unwrap_or(child)));
                    }
                    parent = child;
                }
            };
            let send_position = |to: u32, at: (i16, i16, u32)| {
                let (rx, ry, time) = at;
                let spot = ((rx as u32) << 16) | (ry as u32 & 0xffff);
                xdnd_send(&x, to, a.position, [window, 0, spot, time, a.copy]);
            };
            let end = |target: Option<(u32, u32)>, accepted: bool, time: u32| match target {
                Some((_, to)) if accepted => {
                    xdnd_send(&x, to, a.drop, [window, 0, time, 0, 0]);
                    log.push("dropped".into());
                }
                Some((_, to)) => {
                    xdnd_send(&x, to, a.leave, [window, 0, 0, 0, 0]);
                    log.push("released where nothing accepted".into());
                }
                None => log.push("released over nothing".into()),
            };
            while go_on() {
                let Ok(event) = x.conn.poll_for_event() else {
                    return;
                };
                let Some(event) = event else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                match event {
                    Event::ButtonPress(e) if e.detail == 1 => {
                        pressed = Some(e.time);
                        log.push("pressed".into());
                    }
                    Event::MotionNotify(e) if pressed.is_some() => {
                        if !dragging {
                            dragging = true;
                            x.conn
                                .grab_pointer(
                                    false,
                                    window,
                                    EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                                    GrabMode::ASYNC,
                                    GrabMode::ASYNC,
                                    x11rb::NONE,
                                    x11rb::NONE,
                                    e.time,
                                )
                                .unwrap();
                            x.conn
                                .change_property32(
                                    PropMode::REPLACE,
                                    window,
                                    a.type_list,
                                    AtomEnum::ATOM,
                                    &types,
                                )
                                .unwrap();
                            let time = pressed.unwrap();
                            x.conn
                                .set_selection_owner(window, a.selection, time)
                                .unwrap();
                            x.conn.flush().unwrap();
                            log.push("dragging".into());
                        }
                        let under = target_at(e.root_x, e.root_y);
                        if under != target {
                            if let Some((_, to)) = target {
                                xdnd_send(&x, to, a.leave, [window, 0, 0, 0, 0]);
                                log.push("left".into());
                            }
                            if let Some((id, to)) = under {
                                let version_and_list = (XDND_VERSION << 24) | 1;
                                let data = [window, version_and_list, types[0], types[1], types[2]];
                                xdnd_send(&x, to, a.enter, data);
                                log.push(format!("entered {id:#x}"));
                            }
                            target = under;
                            accepted = false;
                            waiting_status = false;
                            pending = None;
                        }
                        if let Some((_, to)) = target {
                            let at = (e.root_x, e.root_y, e.time);
                            if waiting_status {
                                pending = Some(at);
                            } else {
                                send_position(to, at);
                                waiting_status = true;
                            }
                        }
                    }
                    Event::ClientMessage(m) if m.type_ == a.status => {
                        let data = m.data.as_data32();
                        if target.is_none_or(|(id, _)| id != data[0]) {
                            continue;
                        }
                        waiting_status = false;
                        let now = data[1] & 1 == 1;
                        if now != accepted {
                            log.push(if now { "accepted" } else { "refused" }.into());
                        }
                        accepted = now;
                        if let Some(time) = released.take() {
                            end(target.take(), accepted, time);
                        } else if let (Some(at), Some((_, to))) = (pending.take(), target) {
                            send_position(to, at);
                            waiting_status = true;
                        }
                    }
                    Event::ButtonRelease(e) if e.detail == 1 && dragging => {
                        dragging = false;
                        pressed = None;
                        x.conn.ungrab_pointer(e.time).unwrap();
                        x.conn.flush().unwrap();
                        if waiting_status {
                            released = Some(e.time);
                        } else {
                            end(target.take(), accepted, e.time);
                        }
                    }
                    Event::ButtonRelease(e) if e.detail == 1 => pressed = None,
                    // Escape (its keycode in X's evdev keymap) cancels.
                    Event::KeyPress(e) if e.detail == 9 && dragging => {
                        dragging = false;
                        pressed = None;
                        if let Some((_, to)) = target.take() {
                            xdnd_send(&x, to, a.leave, [window, 0, 0, 0, 0]);
                        }
                        x.conn.ungrab_pointer(e.time).unwrap();
                        x.conn.flush().unwrap();
                        log.push("cancelled".into());
                    }
                    Event::SelectionRequest(request) if request.selection == a.selection => {
                        use x11rb::protocol::xproto::{
                            SelectionNotifyEvent, SELECTION_NOTIFY_EVENT,
                        };
                        let mut property = request.property;
                        if request.target == a.targets {
                            let mut offered = vec![a.targets];
                            offered.extend(&types);
                            x.conn
                                .change_property32(
                                    PropMode::REPLACE,
                                    request.requestor,
                                    request.property,
                                    AtomEnum::ATOM,
                                    &offered,
                                )
                                .unwrap();
                        } else if types.contains(&request.target) {
                            x.conn
                                .change_property8(
                                    PropMode::REPLACE,
                                    request.requestor,
                                    request.property,
                                    request.target,
                                    text.as_bytes(),
                                )
                                .unwrap();
                            log.push(format!("sent {}", atom_name(&x, request.target)));
                        } else {
                            property = x11rb::NONE;
                        }
                        let notify = SelectionNotifyEvent {
                            response_type: SELECTION_NOTIFY_EVENT,
                            sequence: 0,
                            time: request.time,
                            requestor: request.requestor,
                            selection: request.selection,
                            target: request.target,
                            property,
                        };
                        x.conn
                            .send_event(false, request.requestor, EventMask::NO_EVENT, notify)
                            .unwrap();
                        x.conn.flush().unwrap();
                    }
                    Event::ClientMessage(m) if m.type_ == a.finished => {
                        let data = m.data.as_data32();
                        log.push(format!("finished, accepted: {}", data[1] & 1 == 1));
                    }
                    _ => {}
                }
            }
        })
    }

    /// An app whose `window` takes drops (`XdndAware`): it accepts a copy
    /// of any drag over it and, dropped on, reads it as UTF8_STRING and
    /// says it's done.
    fn target(x: X11, window: u32) -> Self {
        let aware = x.atom("XdndAware");
        x.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                aware,
                AtomEnum::ATOM,
                &[XDND_VERSION],
            )
            .unwrap();
        x.conn.flush().unwrap();
        Self::spawn(x, move |x, log, go_on| {
            let a = XdndAtoms::new(&x);
            let mut source: Option<u32> = None;
            while go_on() {
                let Ok(event) = x.conn.poll_for_event() else {
                    return;
                };
                let Some(event) = event else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                match event {
                    Event::ClientMessage(m) if m.window == window => {
                        let data = m.data.as_data32();
                        if m.type_ == a.enter {
                            source = Some(data[0]);
                            let mut types: Vec<u32> = data[2..].to_vec();
                            if data[1] & 1 == 1 {
                                let list = x
                                    .conn
                                    .get_property(
                                        false,
                                        data[0],
                                        a.type_list,
                                        AtomEnum::ATOM,
                                        0,
                                        1024,
                                    )
                                    .unwrap()
                                    .reply()
                                    .unwrap();
                                types = list.value32().into_iter().flatten().collect();
                            }
                            let names: Vec<String> = types
                                .into_iter()
                                .filter(|&t| t != x11rb::NONE)
                                .map(|t| atom_name(&x, t))
                                .collect();
                            let version = data[1] >> 24;
                            log.push(format!("enter, version {version}, types {names:?}"));
                        } else if source != Some(data[0]) {
                            continue;
                        } else if m.type_ == a.position {
                            let (rx, ry) = (data[2] >> 16, data[2] & 0xffff);
                            log.push(format!("position {rx},{ry}"));
                            xdnd_send(&x, data[0], a.status, [window, 1, 0, 0, a.copy]);
                        } else if m.type_ == a.leave {
                            source = None;
                            log.push("leave".into());
                        } else if m.type_ == a.drop {
                            log.push("drop".into());
                            x.conn
                                .convert_selection(window, a.selection, a.utf8, a.property, data[2])
                                .unwrap();
                            x.conn.flush().unwrap();
                        }
                    }
                    Event::SelectionNotify(n) if n.selection == a.selection => {
                        let Some(to) = source.take() else {
                            continue;
                        };
                        let got = n.property != x11rb::NONE;
                        if got {
                            let reply = x
                                .conn
                                .get_property(true, window, a.property, AtomEnum::ANY, 0, 1024)
                                .unwrap()
                                .reply()
                                .unwrap();
                            let text = String::from_utf8_lossy(&reply.value).to_string();
                            log.push(format!("data {text:?}"));
                        } else {
                            log.push("no data".into());
                        }
                        let action = if got { a.copy } else { x11rb::NONE };
                        xdnd_send(&x, to, a.finished, [window, u32::from(got), action, 0, 0]);
                    }
                    _ => {}
                }
            }
        })
    }

    /// Stop answering and close the app's connection, as a crash would: X
    /// destroys its windows.
    fn kill(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.done.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for XdndApp {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A point of `rect` (x, y, w, h) 10 px in from one of its corners, outside
/// `covered`.
fn uncovered_corner(rect: (i64, i64, i64, i64), covered: (i64, i64, i64, i64)) -> (f64, f64) {
    let (x, y, w, h) = rect;
    let (cx, cy, cw, ch) = covered;
    [
        (x + 10, y + 10),
        (x + w - 10, y + 10),
        (x + 10, y + h - 10),
        (x + w - 10, y + h - 10),
    ]
    .into_iter()
    .find(|&(px, py)| !(cx..cx + cw).contains(&px) || !(cy..cy + ch).contains(&py))
    .map(|(px, py)| (px as f64, py as f64))
    .expect("a corner not covered")
}

/// Move the pointer about `at` until `done`, as a hand does: a drag reaches
/// a window at the pointer's next move once both ends have said what they
/// need to (an X11 app's XdndEnter, its XdndStatus).
#[track_caller]
fn move_about_until(pila: &mut TestPila, at: (f64, f64), what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    for i in 0.. {
        pila.move_to(at.0 + (i % 2) as f64, at.1);
        if done() {
            return;
        }
        assert!(started.elapsed() < TIMEOUT, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// An X11 app dragging text out of its window over a Wayland window, which
/// it entered: the Wayland app has the drag's offer.
struct X11DragOverWayland {
    pila: TestPila,
    target: Client,
    source: XdndApp,
    /// Where on the Wayland window the pointer is.
    spot: (f64, f64),
}

/// `X11DragOverWayland`, if Xwayland is installed.
fn x11_drag_over_wayland() -> Option<X11DragOverWayland> {
    let mut pila = TestPila::start();
    let x = X11::connect(&mut pila)?;
    let target = pila.client();
    let _device = target.data_device("dnd");
    target.window("target").size(400, 300).create();
    pila.wait_focus("target");
    let id = x.window("XSource", (300, 200), 0xff0000);
    pila.wait_focus("XSource");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));
    let source_rect = pila.geometry("XSource");
    let spot = uncovered_corner(pila.geometry("target"), source_rect);
    let source = XdndApp::source(x, id, "dragged from X");

    let (sx, sy, sw, sh) = source_rect;
    pila.move_to((sx + sw / 2) as f64, (sy + sh / 2) as f64);
    pila.press("left");
    source.log.wait("pressed");
    pila.move_by(10.0, 0.0);
    source.log.wait("dragging");
    // The app finds the window manager's proxy there, once it's back over
    // a Wayland window (it's hidden while the pointer is over X's).
    move_about_until(&mut pila, spot, "the drag over the Wayland window", || {
        target.lock().dnd_offer.is_some() && source.log.in_a_window()
    });
    Some(X11DragOverWayland {
        pila,
        target,
        source,
        spot,
    })
}

/// Text dragged out of an X11 app (XDND) onto a Wayland window: the Wayland
/// app is offered the X11 app's types as MIME types and, once it accepts,
/// the X11 app hears so; dropped, it reads the text from the X11 app, which
/// hears the drop went through. Nothing holds the pointer after.
#[test]
fn a_drag_from_an_x11_app_drops_on_a_wayland_window() {
    let Some(X11DragOverWayland {
        mut pila,
        target,
        source,
        spot,
    }) = x11_drag_over_wayland()
    else {
        return;
    };
    assert!(
        target.has_logged("wl_data_offer", "\"text/plain;charset=utf-8\""),
        "offered: {:?}",
        target.logged("wl_data_offer")
    );
    let (offer, serial) = target.lock().dnd_offer.clone().unwrap();
    offer.accept(serial, Some("text/plain;charset=utf-8".into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    target.flush();
    target.roundtrip();
    move_about_until(&mut pila, spot, "the X11 app told it's accepted", || {
        source.log.has("accepted")
    });

    pila.release("left");
    target.wait_logged("dnd", "Drop");
    source.log.wait("dropped");
    let text = target.receive(|fd| offer.receive("text/plain;charset=utf-8".into(), fd));
    assert_eq!(text, "dragged from X");
    offer.finish();
    target.flush();
    source.log.wait("finished, accepted: true");
    pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
}

/// A Wayland app dragging text (as GTK offers it) out of its window over an
/// X11 window that takes drops (`XdndAware`), which X11 heard it enter.
struct WaylandDragOverX11 {
    pila: TestPila,
    target: XdndApp,
    source: Client,
    /// Where on the X11 window the pointer is.
    over: (f64, f64),
}

/// `WaylandDragOverX11`, if Xwayland is installed.
fn wayland_drag_over_x11() -> Option<WaylandDragOverX11> {
    let mut pila = TestPila::start();
    let x = X11::connect(&mut pila)?;
    let id = x.window("XTarget", (400, 300), 0x00ff00);
    pila.wait_focus("XTarget");
    let target = XdndApp::target(x, id);
    // The source opens above it (and stays there, raised by the press).
    let source = pila.client();
    let source_window = source.window("source").size(300, 200).create();
    pila.wait_focus("source");
    let source_rect = pila.geometry("source");
    let over = uncovered_corner(pila.geometry("XTarget"), source_rect);

    let (sx, sy, sw, sh) = source_rect;
    pila.move_to((sx + sw / 2) as f64, (sy + sh / 2) as f64);
    pila.press("left");
    source.wait_pressed();
    let data = source.data_source("drag", "dragged to X");
    data.offer("text/plain;charset=utf-8".into());
    data.set_actions(DndAction::Copy);
    source.start_drag(&data, source_window, None);
    // Pila has the drag before the pointer moves (tests/CLAUDE.md).
    source.roundtrip();
    pila.move_to(over.0, over.1);
    target.log.wait("enter");
    Some(WaylandDragOverX11 {
        pila,
        target,
        source,
        over,
    })
}

/// Text dragged out of a Wayland app onto an X11 window that takes drops
/// (`XdndAware`): the X11 app gets XdndEnter with the text's types, then
/// XdndPosition where the pointer is; it accepts, and dropped on, reads the
/// text and says so (XdndFinished), which the Wayland app hears.
#[test]
fn a_drag_from_a_wayland_app_drops_on_an_x11_window() {
    let Some(WaylandDragOverX11 {
        mut pila,
        target,
        source,
        over,
    }) = wayland_drag_over_x11()
    else {
        return;
    };
    assert!(
        target.log.has(&format!("enter, version {XDND_VERSION}"))
            && target.log.has("\"UTF8_STRING\""),
        "X11 entered: {:?}",
        target.log.entries()
    );
    // Where the pointer is, in X's coordinates (Xwayland's root is Pila's
    // layout, at scale 1).
    pila.move_by(5.0, 4.0);
    target
        .log
        .wait(&format!("position {},{}", over.0 + 5.0, over.1 + 4.0));

    pila.release("left");
    target.log.wait("drop");
    target.log.wait("data \"dragged to X\"");
    source.wait_logged("drag", "DndFinished");
    assert!(!source.has_logged("drag", "Cancelled"));
    pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
}

/// Xwayland dies while a Wayland app's drag is over an X11 window: the
/// drag leaves it (with no window manager to tell X any more) and goes on
/// over what's under the pointer then; Pila goes on, released it ends.
#[test]
fn xwayland_dying_under_a_wayland_drag_leaves_pila_running() {
    let Some(WaylandDragOverX11 {
        mut pila,
        target: _target,
        source: _source,
        ..
    }) = wayland_drag_over_x11()
    else {
        return;
    };
    assert_eq!(
        // SAFETY: only a signal, to a process of this test's.
        unsafe { libc::kill(xwayland_pid(&pila) as i32, libc::SIGKILL) },
        0
    );
    pila.wait("the X11 window gone", |s| {
        x11_window(s, "XTarget").is_none()
    });
    pila.move_by(5.0, 4.0);
    pila.release("left");
    pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
}

/// The X11 app dragging dies halfway (its connection gone, its windows
/// with it): the drag ends, the Wayland window it was over told it left,
/// Pila goes on, and clicks reach windows again once the button is up.
#[test]
fn an_x11_app_dying_mid_drag_ends_it() {
    let Some(X11DragOverWayland {
        mut pila,
        target,
        source,
        spot,
    }) = x11_drag_over_wayland()
    else {
        return;
    };
    source.kill();
    move_about_until(&mut pila, spot, "the drag leaving", || {
        target.has_logged("dnd", "Leave")
    });
    pila.release("left");
    pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
    assert!(!target.has_logged("dnd", "Drop"));
    assert!(pila.alive());

    pila.click("left");
    target.wait("the click", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
}

/// Escape cancels an X11 app's drag (it tells the window under the pointer
/// it left, XdndLeave, and lets go of the pointer, as GTK and Qt do): the
/// Wayland window under it is told the drag left, the button's release
/// drops nothing, and clicks reach windows again.
#[test]
fn escape_cancels_an_x11_apps_drag_over_a_wayland_window() {
    let Some(X11DragOverWayland {
        mut pila,
        target,
        source,
        spot,
    }) = x11_drag_over_wayland()
    else {
        return;
    };
    let (offer, serial) = target.lock().dnd_offer.clone().unwrap();
    offer.accept(serial, Some("text/plain;charset=utf-8".into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    target.flush();
    target.roundtrip();
    move_about_until(&mut pila, spot, "the X11 app told it's accepted", || {
        source.log.has("accepted")
    });

    pila.key("Escape");
    source.log.wait("cancelled");
    move_about_until(&mut pila, spot, "the drag leaving", || {
        target.has_logged("dnd", "Leave")
    });
    pila.release("left");
    pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
    target.roundtrip();
    assert!(
        !target.has_logged("dnd", "Drop"),
        "dropped: {:?}",
        target.logged("dnd")
    );
    assert!(!source.log.has("dropped"));

    pila.click("left");
    target.wait("the click", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
}

/// An X11 app's drag released over a Wayland window that never accepted
/// it: the X11 app drops nothing (the window manager's proxy may go before
/// the release reaches it, which it then sees over nothing), the Wayland
/// window is told the drag left with nothing dropped, and clicks reach
/// windows again.
#[test]
fn an_x11_drag_released_where_nothing_accepts_drops_nothing() {
    let Some(X11DragOverWayland {
        mut pila,
        target,
        source,
        ..
    }) = x11_drag_over_wayland()
    else {
        return;
    };
    pila.release("left");
    source.log.wait("released");
    assert!(!source.log.has("dropped"), "{:?}", source.log.entries());
    target.wait_logged("dnd", "Leave");
    pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
    target.roundtrip();
    assert!(
        !target.has_logged("dnd", "Drop"),
        "dropped: {:?}",
        target.logged("dnd")
    );

    pila.click("left");
    target.wait("the click", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, Ev::Button { pressed: false, .. }))
    });
}

/// A drag between two X11 apps stays X's: over an X11 window the window
/// manager's proxy for Wayland windows gets out of the way, so the app
/// dragging finds the other app's window and they speak XDND to each
/// other, the drop and the text going straight between them; nothing
/// holds the pointer after.
#[test]
fn a_drag_between_two_x11_apps_goes_on_in_x() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XTarget", (400, 300), 0x00ff00);
    pila.wait_focus("XTarget");
    let target = XdndApp::target(x, id);
    let x = X11::connect(&mut pila).unwrap();
    let source_id = x.window("XSource", (300, 200), 0xff0000);
    pila.wait_focus("XSource");
    x.wait_event("focus in", |e| matches!(e, Event::FocusIn(_)));
    let source_rect = pila.geometry("XSource");
    let spot = uncovered_corner(pila.geometry("XTarget"), source_rect);
    let source = XdndApp::source(x, source_id, "between X apps");

    let (sx, sy, sw, sh) = source_rect;
    pila.move_to((sx + sw / 2) as f64, (sy + sh / 2) as f64);
    pila.press("left");
    source.log.wait("pressed");
    pila.move_by(10.0, 0.0);
    source.log.wait("dragging");
    // The window manager takes the drag once it sees the app's
    // XdndSelection; its proxy for Wayland windows is mapped over all then,
    // and gets out of the way at the pointer's next move over an X11
    // window. Over the other app before that, a drop could find the proxy.
    pila.wait("the drag's grab", |s| s["pointer"]["grab"] == "drag");
    let entered = format!("entered {id:#x}");
    move_about_until(&mut pila, spot, "the drag over the other X11 app", || {
        source.log.has(&entered)
    });
    target.log.wait("enter, version 5");
    move_about_until(&mut pila, spot, "the X11 app told it's accepted", || {
        source.log.has("accepted")
    });

    pila.release("left");
    source.log.wait("dropped");
    target.log.wait("data \"between X apps\"");
    source.log.wait("finished, accepted: true");
    pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
}

/// The pointer doesn't move over a Wayland window while X11 windows come
/// and go above it: one opening over it takes the pointer, one starting
/// minimized there doesn't, and when Xwayland dies the window below gets
/// it back at once (the pointer-focus sweeps of `windows.rs`).
#[test]
fn the_still_pointer_follows_x11_windows_coming_and_going_under_it() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let client = pila.client();
    client.window("w").size(600, 500).create();
    pila.wait_focus("w");
    pila.settle();
    client.roundtrip();
    pila.move_to(640.0, 440.0);
    client.wait("the pointer in w", |s| {
        s.pointer_name.as_deref() == Some("w")
    });

    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    pila.wait("an X11 window opened: Pila's pointer focus on it", |s| {
        s["pointer"]["entered"] == "XApp" && s["pointer"]["focus"] == "XApp"
    });
    client.wait("an X11 window opened: w told the pointer left", |s| {
        s.pointer_name.is_none()
    });

    x.window_in_state("Iconic", (300, 200), 0x00ff00, true);
    pila.wait("Iconic minimized", |s| {
        window_in(s, "Iconic").is_some_and(|w| w["minimized"] == true)
    });
    pila.stays(
        "an X11 window started minimized: the pointer stays in XApp",
        Duration::from_millis(100),
        |s| s["pointer"]["entered"] == "XApp",
    );

    assert_eq!(
        // SAFETY: only a signal, to a process of this test's.
        unsafe { libc::kill(xwayland_pid(&pila) as i32, libc::SIGKILL) },
        0
    );
    pila.wait("Xwayland died: Pila's pointer focus back on w", |s| {
        s["pointer"]["entered"] == "w" && s["pointer"]["focus"] == "w"
    });
    client.wait("Xwayland died: w told the pointer is back", |s| {
        s.pointer_name.as_deref() == Some("w")
    });
}

/// Several X11 menus open at once leave Pila idle: keeping them above the
/// windows restacks them in X, whose ConfigureNotify must not raise them
/// again (each raise reorders the others, a loop of redraws that never
/// settles).
#[test]
fn several_x11_menus_open_leave_pila_idle() {
    let mut pila = TestPila::start();
    let Some(x11) = X11::connect(&mut pila) else {
        return;
    };
    x11.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    for (x, y) in [(700, 100), (900, 100), (700, 500), (900, 500)] {
        x11.menu((x, y), (100, 80));
    }
    pila.wait_pixel(950.0, 540.0, [0, 255, 0, 255]);
    let state = pila.settle();
    let frames = |s: &Value| s["outputs"][0]["frames"].as_u64().unwrap();
    let before = frames(&state);
    pila.stays("no more frames", Duration::from_secs(1), |s| {
        frames(s) == before
    });
}

/// `_NET_CLOSE_WINDOW` (a taskbar's close, `wmctrl -c`) asks the window to
/// close as the user closing it would (WM_DELETE_WINDOW), and the root
/// window's `_NET_SUPPORTED` says it's taken.
#[test]
fn net_close_window_asks_an_x11_window_to_close() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    assert!(
        x.supports("_NET_CLOSE_WINDOW"),
        "_NET_SUPPORTED lacks _NET_CLOSE_WINDOW"
    );
    x.root_message(id, "_NET_CLOSE_WINDOW", [0, 2, 0, 0, 0]);
    let delete = x.atom("WM_DELETE_WINDOW");
    x.wait_event(
        "WM_DELETE_WINDOW",
        |e| matches!(e, Event::ClientMessage(m) if m.data.as_data32()[0] == delete),
    );
}

/// An X11 window made as large as X allows (`wmctrl -e` with a negative
/// height, a menu 60000 px tall): kept within the size Pila draws, or not
/// drawn. Its buffer past the limit disconnected Xwayland, and with it
/// every X11 app. In software: a GPU whose textures are smaller than 32768 px
/// (16384 on AMD's Renoir) has Xwayland refuse the size itself (BadAlloc).
#[test]
fn an_x11_window_of_an_extreme_size_doesnt_take_the_others_down() {
    let mut pila = TestPila::start_with(Options {
        env: vec![
            ("PILA_HEADLESS_DEVICE".into(), "software".into()),
            ("LIBGL_ALWAYS_SOFTWARE".into(), "1".into()),
        ],
        ..Options::default()
    });
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("Other", (200, 200), 0x00ff00);
    pila.wait_focus("Other");
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.conn
        .configure_window(id, &ConfigureWindowAux::new().width(1).height(65535))
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("as tall as may be", |s| {
        let (_, _, w, h) = rect(&x11_window(s, "XApp").unwrap()["geometry"]);
        (w, h) == (1, 32768)
    });
    let menu = x.menu((0, 0), (1, 60000));
    pila.wait("the menu", |s| s["windows"].as_array().unwrap().len() == 3);
    pila.settle();
    x.conn.destroy_window(menu).unwrap();
    x.conn
        .configure_window(id, &ConfigureWindowAux::new().width(300).height(200))
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("its size again, and all there", |s| {
        let size = |class| x11_window(s, class).map(|w| rect(&w["geometry"]).2);
        size("XApp") == Some(300) && size("Other") == Some(200)
    });
}

/// A menu an X11 app opens as an override-redirect window with no type and
/// set on nothing (LibreOffice's own, old toolkits'): it looks like a
/// launcher, but its app has the keyboard already. It leaves it with the
/// app's window: LibreOffice closes a menu as that loses it.
#[test]
fn an_untyped_menu_of_the_focused_x11_app_leaves_the_keyboard_with_its_window() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.override_redirect((100, 100), (150, 200), None);
    pila.wait("the menu", |s| s["windows"].as_array().unwrap().len() == 2);
    assert_eq!(pila.settle()["keyboard_focus"], "XApp");
    // Another app's, a launcher, takes it.
    let other = X11::connect(&mut pila).unwrap();
    other.override_redirect((0, 0), (400, 30), None);
    pila.wait("the launcher has the keyboard", |s| {
        s["keyboard_focus"] == ""
    });
}

/// An X11 window that drops its title bar or takes one (`_MOTIF_WM_HINTS`)
/// while maximized or snapped fills its place again; a floating one at the
/// top of the output that takes one moves down, its bar in reach.
#[test]
fn an_x11_window_fits_its_place_again_as_its_title_bar_comes_and_goes() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let motif = x.atom("_MOTIF_WM_HINTS");
    let decorated = |on: u32| {
        x.conn
            .change_property32(PropMode::REPLACE, id, motif, motif, &[2, 0, on, 0, 0])
            .unwrap();
        x.conn.flush().unwrap();
    };
    let wait_at = |pila: &mut TestPila, what: &str, at: (i64, i64, i64, i64)| {
        pila.wait(what, |s| {
            x11_window(s, "XApp").is_some_and(|w| rect(&w["geometry"]) == at)
        });
    };
    for (key, w) in [("Super+m", 1280), ("Super+Left", 640)] {
        pila.combo(key);
        wait_at(&mut pila, key, (0, BAR, w, 800 - BAR));
        decorated(0);
        wait_at(&mut pila, "no bar", (0, 0, w, 800));
        decorated(1);
        wait_at(&mut pila, "a bar again", (0, BAR, w, 800 - BAR));
        pila.combo(key);
        pila.wait("floating", |s| {
            x11_window(s, "XApp").is_some_and(|x| rect(&x["geometry"]).2 == 300)
        });
    }
    decorated(0);
    x.conn
        .configure_window(id, &ConfigureWindowAux::new().x(0).y(0))
        .unwrap();
    x.conn.flush().unwrap();
    wait_at(&mut pila, "at the corner", (0, 0, 300, 200));
    decorated(1);
    wait_at(&mut pila, "under its bar", (0, BAR, 300, 200));
    wait_x11_at(&x, id, (0, BAR));
}

/// `_NET_WM_WINDOW_OPACITY` set on a window shown: it's drawn with it at
/// once, not at the next change.
#[test]
fn an_x11_window_fades_as_its_app_asks() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    let state = pila.wait_focus("XApp");
    let (wx, wy, ..) = rect(&x11_window(&state, "XApp").unwrap()["geometry"]);
    let at = ((wx + 100) as f64, (wy + 100) as f64);
    pila.move_to(1.0, 1.0);
    pila.wait_pixel_is(at.0, at.1, "red", |px| px == [255, 0, 0, 255]);
    pila.settle();
    let opacity = x.atom("_NET_WM_WINDOW_OPACITY");
    x.conn
        .change_property32(
            PropMode::REPLACE,
            id,
            opacity,
            AtomEnum::CARDINAL,
            &[u32::MAX / 4],
        )
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait_pixel_is(at.0, at.1, "see-through", |px| px[0] < 200);
    // Opaque again as the property goes.
    x.conn.delete_property(id, opacity).unwrap();
    x.conn.flush().unwrap();
    pila.wait_pixel_is(at.0, at.1, "opaque", |px| px == [255, 0, 0, 255]);
}

/// An X11 app that sets X's focus itself (`XSetInputFocus`: Java, Tk, SDL)
/// doesn't take the keyboard from another app, nor leaves it nowhere; to
/// another window of the app that has it, Pila's focus goes along. X's focus
/// changed behind Pila's back: the keys went to a window Pila didn't show
/// focused, even after a click on the one it did.
#[test]
fn an_x11_app_setting_the_focus_itself_only_moves_it_within_the_app() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let other = x.window("Other", (200, 150), 0x0000ff);
    x.set_pid_to(other, 1);
    pila.wait_focus("Other");
    let app = X11::connect(&mut pila).unwrap();
    let first = app.window("First", (200, 150), 0xff0000);
    pila.wait_focus("First");
    let second = app.window("Second", (200, 150), 0x00ff00);
    pila.wait_focus("Second");
    let focus = || {
        x.conn
            .get_input_focus()
            .unwrap()
            .reply()
            .expect("X's focus")
            .focus
    };
    let set = |x: &X11, window: u32| {
        x.conn
            .set_input_focus(InputFocus::NONE, window, x11rb::CURRENT_TIME)
            .unwrap();
        x.conn.flush().unwrap();
        // Handled, and what Pila does about it too.
        x.conn.get_input_focus().unwrap().reply().unwrap();
    };
    let wait_x_focus = |pila: &mut TestPila, window: u32, what: &str| {
        let started = Instant::now();
        while focus() != window {
            assert!(
                started.elapsed() < TIMEOUT,
                "{what}: X's focus never came back"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        pila.settle();
        assert_eq!(focus(), window, "{what}");
    };
    wait_x_focus(&mut pila, second, "opened");

    set(&x, other);
    wait_x_focus(&mut pila, second, "taken by another app");
    assert_eq!(pila.state()["focused"], "Second");
    for (nowhere, what) in [
        (u32::from(InputFocus::NONE), "given to no window"),
        (u32::from(InputFocus::POINTER_ROOT), "following the pointer"),
    ] {
        set(&x, nowhere);
        wait_x_focus(&mut pila, second, what);
    }

    set(&app, first);
    pila.wait_focus("First");
    wait_x_focus(&mut pila, first, "moved by the app itself");

    // Nor from a Wayland window.
    let wayland = pila.client();
    wayland.window("wayland").create();
    pila.wait_focus("wayland");
    set(&app, second);
    wait_x_focus(&mut pila, x11rb::NONE, "taken from a Wayland window");
    assert_eq!(pila.state()["focused"], "wayland");
}

/// An app that takes X's focus again each time it's put back doesn't keep Pila
/// going round with it: it's left with it, and Pila's focus stays.
#[test]
fn an_x11_app_that_keeps_taking_the_focus_is_left_with_it() {
    let mut pila = TestPila::start();
    let Some(app) = X11::connect(&mut pila) else {
        return;
    };
    let greedy = app.window("Greedy", (200, 150), 0xff0000);
    pila.wait_focus("Greedy");
    let wayland = pila.client();
    wayland.window("wayland").create();
    pila.wait_focus("wayland");
    let focus = || {
        let asked = app.conn.get_input_focus().unwrap();
        asked.reply().expect("X's focus").focus
    };
    let started = Instant::now();
    while focus() != x11rb::NONE {
        assert!(started.elapsed() < TIMEOUT, "X's focus never left it");
        std::thread::sleep(Duration::from_millis(10));
    }
    // That loss isn't one it answers.
    while app.conn.poll_for_event().unwrap().is_some() {}

    let take = || {
        app.conn
            .set_input_focus(InputFocus::NONE, greedy, x11rb::CURRENT_TIME)
            .unwrap();
        app.conn.flush().unwrap();
    };
    take();
    let (started, mut last, mut lost) = (Instant::now(), Instant::now(), 0);
    while last.elapsed() < Duration::from_millis(500) {
        assert!(
            started.elapsed() < TIMEOUT,
            "still put back, {lost} times by now"
        );
        match app.conn.poll_for_event().unwrap() {
            Some(Event::FocusOut(_)) => {
                lost += 1;
                last = Instant::now();
                take();
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    assert!(lost > 0, "never put back");
    assert_eq!(focus(), greedy);
    assert_eq!(pila.state()["focused"], "wayland");

    // Another X11 window focused by Pila has it.
    let other = app.window("Other", (200, 150), 0x0000ff);
    pila.wait_focus("Other");
    let started = Instant::now();
    while focus() != other {
        assert!(started.elapsed() < TIMEOUT, "X's focus never came");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A window made override-redirect, or no longer, after it was created and
/// before it maps (Tk, Wine) opens at the size and place it was given since.
#[test]
fn an_x11_window_changing_its_mind_about_being_managed_opens_where_it_says() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("HEADLESS-1:1280x800".into()),
        ..Options::default()
    });
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let set = |window: u32, override_redirect: u32, (px, py, w, h): (i32, i32, u32, u32)| {
        // Pila knows it as it was created.
        x.conn.get_input_focus().unwrap().reply().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        x.conn
            .change_window_attributes(
                window,
                &x11rb::protocol::xproto::ChangeWindowAttributesAux::new()
                    .override_redirect(override_redirect),
            )
            .unwrap();
        x.conn
            .configure_window(
                window,
                &ConfigureWindowAux::new().x(px).y(py).width(w).height(h),
            )
            .unwrap();
        x.conn.map_window(window).unwrap();
        x.conn.flush().unwrap();
    };
    let was_a_menu = x.unmapped_override_redirect((0, 0), (120, 60), None, None, None);
    x.conn
        .change_property8(
            PropMode::REPLACE,
            was_a_menu,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"managed\0Managed\0",
        )
        .unwrap();
    set(was_a_menu, 0, (50, 60, 600, 400));
    let state = pila.wait_focus("Managed");
    let (_, _, w, h) = rect(&x11_window(&state, "Managed").unwrap()["geometry"]);
    assert_eq!((w, h), (600, 400));

    let was_managed = x.unmapped_window("Menu", (120, 60), 0xff00ff, false);
    x.set_window_type(was_managed, "_NET_WM_WINDOW_TYPE_POPUP_MENU");
    set(was_managed, 1, (700, 500, 200, 100));
    pila.wait("the menu where it says", |s| {
        x11_window(s, "Menu").is_some_and(|w| rect(&w["geometry"]) == (700, 500, 200, 100))
    });
}

/// A title in COMPOUND_TEXT (Motif, LibreOffice without `_NET_WM_NAME`) is
/// shown, and `_NET_SUPPORTED` names `_NET_WM_NAME`, whose lack made
/// LibreOffice write no other.
#[test]
fn an_x11_title_in_compound_text_is_read() {
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    let compound = x.atom("COMPOUND_TEXT");
    x.conn
        .change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_NAME,
            compound,
            "Untitled 1 \x1b%G\u{2013}\x1b%@ Writer".as_bytes(),
        )
        .unwrap();
    x.conn.flush().unwrap();
    pila.wait("the title", |s| {
        x11_window(s, "XApp").is_some_and(|w| w["title"] == "Untitled 1 \u{2013} Writer")
    });
    assert!(x.supports("_NET_WM_NAME"));
}

/// `_NET_WM_STATE` messages: both states of one count (always on top and
/// on all workspaces), and a window asking to stay off taskbars leaves them.
#[test]
fn x11_states_asked_once_open_are_all_taken() {
    use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1;
    let mut pila = TestPila::start();
    let Some(x) = X11::connect(&mut pila) else {
        return;
    };
    let id = x.window("XApp", (300, 200), 0xff0000);
    pila.wait_focus("XApp");
    x.net_wm_state(id, true, &["_NET_WM_STATE_ABOVE", "_NET_WM_STATE_STICKY"]);
    pila.wait("both taken", |s| {
        x11_window(s, "XApp")
            .is_some_and(|w| w["always_on_top"] == true && w["all_workspaces"] == true)
    });
    let taskbar = pila.client();
    let _manager: ZwlrForeignToplevelManagerV1 =
        taskbar.bind("zwlr_foreign_toplevel_manager_v1", 3);
    taskbar.wait_logged("wlr_toplevel", "AppId { app_id: \"XApp\" }");
    x.net_wm_state(id, true, &["_NET_WM_STATE_SKIP_TASKBAR"]);
    taskbar.wait_logged("wlr_toplevel", "Closed");
    taskbar.lock().log.clear();
    x.net_wm_state(id, false, &["_NET_WM_STATE_SKIP_TASKBAR"]);
    taskbar.wait_logged("wlr_toplevel", "AppId { app_id: \"XApp\" }");
}
