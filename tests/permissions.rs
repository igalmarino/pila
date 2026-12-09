//! Direct Wayland screen capture permissions (`[permissions]`, `[[permission]]`,
//! modal prompt, and `pila msg` management).

mod common;

use common::protocols::read_pixel;
use common::*;
use std::time::Duration;
use wayland_client::protocol::wl_shm::Format;
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options as CaptureOptions},
    ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

const RED: [u8; 4] = [255, 255, 0, 0];

fn current_exe() -> String {
    std::env::current_exe()
        .expect("current_exe")
        .to_string_lossy()
        .into_owned()
}

fn start_ext_session(client: &Client, output: &str, tag: &str) -> ExtImageCopyCaptureSessionV1 {
    let source = client.output_source(output);
    let manager: ExtImageCopyCaptureManagerV1 = client.bind("ext_image_copy_capture_manager_v1", 1);
    let session = manager.create_session(&source, CaptureOptions::empty(), &client.qh, tag.into());
    client.flush();
    session
}

/// Wait for the prompt to be shown and take answers: Allow does nothing
/// for a moment after it appears (`permissions::ALLOW_DELAY`).
fn wait_armed(pila: &mut TestPila) -> Value {
    pila.wait("permission prompt shown and armed", |s| {
        s["capture_permission"]["shown"]["text"] == true
            && s["capture_permission"]["shown"]["armed"] == true
    })
}

fn center(rect: &Value) -> (f64, f64) {
    let (x, y, w, h) = common::rect(rect);
    (x as f64 + w as f64 / 2.0, y as f64 + h as f64 / 2.0)
}

fn click_at(pila: &mut TestPila, x: f64, y: f64) {
    pila.move_to(x, y);
    pila.click("left");
}

#[test]
fn capture_permissions_off_by_default_allows_both_protocols() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pila.settle();

    let _session = start_ext_session(&client, "HEADLESS-1", "ext");
    client.wait_logged("ext", "Done");

    let (_frame, _file) = client.start_screencopy("HEADLESS-1", "sc");
    client.wait_logged("sc", "Ready");

    let state = pila.state();
    assert_eq!(state["capture_permission"]["enforce"], false);
    assert!(state["capture_permission"]["shown"].is_null());
}

#[test]
fn allow_and_deny_rules_control_screencopy_and_ext_capture() {
    let exe = current_exe();
    // Wildcard rule denying everything, overridden by a later allow rule matching us.
    let allow_cfg = format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = \"*\"\naccess = \"deny\"\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"allow\"\n"
    );
    let mut pila = TestPila::with_config(&allow_cfg);
    let client = pila.client();
    pila.settle();

    let _session = start_ext_session(&client, "HEADLESS-1", "ext");
    client.wait_logged("ext", "Done");
    let (_frame, _file) = client.start_screencopy("HEADLESS-1", "sc");
    client.wait_logged("sc", "Ready");
    assert!(pila.state()["capture_permission"]["shown"].is_null());

    // Last matching rule wins: wildcard deny after allow denies both protocols without prompting.
    let deny_cfg = format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"allow\"\n\
         [[permission]]\nexecutable = \"*permissions*\"\naccess = \"deny\"\n"
    );
    let mut pila = TestPila::with_config(&deny_cfg);
    let client = pila.client();
    pila.settle();

    let _session = start_ext_session(&client, "HEADLESS-1", "ext");
    client.wait_logged("ext", "Stopped");
    let (_frame, _file) = client.start_screencopy("HEADLESS-1", "sc");
    client.wait_logged("sc", "Failed");
    assert!(pila.state()["capture_permission"]["shown"].is_null());
}

#[test]
fn prompt_allows_and_denies_capture_and_blocks_app_input() {
    let mut pila = TestPila::with_config(
        "[permissions]\nenforce = true\n\
         [[window-rule]]\napp-id = \"app\"\ntitle-bar = false\n\
         size = [400, 300]\nposition = [440, 250]\n",
    );
    let client = pila.client();
    client.window("app").color(RED).create();
    pila.wait_focus("app");
    pila.settle();

    // Unlisted client requests ext-image-copy-capture -> modal prompt opens.
    let _session = start_ext_session(&client, "HEADLESS-1", "denied_ext");
    let state = pila.wait("permission prompt shown", |s| {
        s["capture_permission"]["shown"]["text"] == true
    });
    assert_eq!(
        state["capture_permission"]["shown"]["executable"],
        current_exe()
    );
    assert!(!client.has_logged("denied_ext", "Done"));
    assert!(!client.has_logged("denied_ext", "Stopped"));

    // Modal: keys and clicks outside the buttons never reach the focused window.
    client.clear_events();
    pila.key("a");
    click_at(&mut pila, 10.0, 10.0);
    pila.settle();
    client.roundtrip();
    assert!(
        client.events().is_empty(),
        "input leaked to app while prompt was open: {:?}",
        client.events()
    );

    // Escape denies the session cleanly.
    pila.key("Escape");
    client.wait_logged("denied_ext", "Stopped");
    pila.wait("prompt closed", |s| {
        s["capture_permission"]["shown"].is_null()
    });

    // Denied for this connection: its next request fails without asking
    // again (a program retrying would bring the modal prompt back forever).
    let (_frame, _file) = client.start_screencopy("HEADLESS-1", "denied_again");
    client.wait_logged("denied_again", "Failed");
    assert!(pila.state()["capture_permission"]["shown"].is_null());

    // The same program connecting again is asked again.
    let client = pila.client();
    let (_frame, file) = client.start_screencopy("HEADLESS-1", "allowed_sc");
    wait_armed(&mut pila);

    // Enter allows it; the captured frame must show the red window cleanly (no prompt dim).
    pila.key("Return");
    client.wait_logged("allowed_sc", "Ready");
    pila.wait("prompt closed after allow", |s| {
        s["capture_permission"]["shown"].is_null()
    });
    let [r, g, b] = read_pixel(&file, 1280, 640, 400);
    assert!(
        r > 230 && g < 20 && b < 20,
        "captured pixel should be the red window without the prompt dim: {r},{g},{b}"
    );

    // Subsequent captures in the same session succeed without prompting again.
    let _session2 = start_ext_session(&client, "HEADLESS-1", "session_granted");
    client.wait_logged("session_granted", "Done");
    assert!(pila.state()["capture_permission"]["shown"].is_null());

    // Granted to the program for the session.
    let state = pila.state();
    let grants = state["capture_permission"]["grants"].as_array().unwrap();
    assert_eq!(grants.len(), 1, "{grants:?}");
    assert_eq!(grants[0]["executable"], current_exe());
}

/// Allow lasts until Pila exits (the user logs out), for the program
/// whatever connection it captures from, unless a deny rule takes it back;
/// nothing is written to keep it.
#[test]
fn a_permission_lasts_until_pila_restarts() {
    let state_dir = std::env::temp_dir().join(format!(
        "pila-perm-state-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&state_dir);
    std::fs::create_dir_all(&state_dir).unwrap();
    let state_env = vec![(
        "XDG_STATE_HOME".to_string(),
        state_dir.to_string_lossy().into_owned(),
    )];
    let options = || Options {
        config: "[permissions]\nenforce = true\n".into(),
        env: state_env.clone(),
        ..Default::default()
    };

    {
        let mut pila = TestPila::start_with(options());
        let client = pila.client();
        pila.settle();
        let _session = start_ext_session(&client, "HEADLESS-1", "first");
        let state = wait_armed(&mut pila);
        let (ax, ay) = center(&state["capture_permission"]["shown"]["allow"]);
        click_at(&mut pila, ax, ay);
        client.wait_logged("first", "Done");

        // The program connecting again isn't asked.
        let again = pila.client();
        let _active = start_ext_session(&again, "HEADLESS-1", "again");
        again.wait_logged("again", "Done");
        assert!(pila.state()["capture_permission"]["shown"].is_null());

        // A deny rule takes it back at once, stopping its captures.
        pila.write_config(&format!(
            "[permissions]\nenforce = true\n\
             [[permission]]\nexecutable = {:?}\naccess = \"deny\"\n",
            current_exe()
        ));
        again.wait_logged("again", "Stopped");
    }

    // A Pila started again asks again: nothing was kept.
    {
        let mut pila = TestPila::start_with(options());
        let client = pila.client();
        pila.settle();
        let _session = start_ext_session(&client, "HEADLESS-1", "restarted");
        wait_armed(&mut pila);
        assert!(!client.has_logged("restarted", "Done"));
        pila.key("Escape");
        client.wait_logged("restarted", "Stopped");
    }
    assert!(
        !state_dir.join("pila/capture-permissions.json").exists(),
        "a permission was written"
    );

    let _ = std::fs::remove_dir_all(&state_dir);
}

/// Only the config keeps a permission across restarts: the file 0.9.8's
/// Remember saved grants nothing, and the program is asked.
#[test]
fn a_saved_permissions_file_grants_nothing() {
    let exe = current_exe();
    let state_dir = std::env::temp_dir().join(format!(
        "pila-perm-old-file-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(state_dir.join("pila")).unwrap();
    std::fs::write(
        state_dir.join("pila/capture-permissions.json"),
        serde_json::json!({
            "version": 1,
            "grants": [{ "id": "remembered", "executable": exe }],
        })
        .to_string(),
    )
    .unwrap();
    let mut pila = TestPila::start_with(Options {
        config: "[permissions]\nenforce = true\n".into(),
        env: vec![(
            "XDG_STATE_HOME".to_string(),
            state_dir.to_string_lossy().into_owned(),
        )],
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();

    let _session = start_ext_session(&client, "HEADLESS-1", "asked");
    let state = pila.wait("permission prompt shown", |s| {
        !s["capture_permission"]["shown"].is_null()
    });
    assert_eq!(state["capture_permission"]["shown"]["executable"], exe);
    assert!(!client.has_logged("asked", "Done"));
    assert_eq!(state["capture_permission"]["grants"], serde_json::json!([]));

    let _ = std::fs::remove_dir_all(&state_dir);
}

#[test]
fn locking_screen_cancels_open_permission_prompt() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();

    let _session = start_ext_session(&client, "HEADLESS-1", "locked_ext");
    pila.wait("prompt shown", |s| {
        s["capture_permission"]["shown"]["text"] == true
    });

    let locker = pila.client();
    let lock = locker.lock_session();
    let surf = locker.lock_surface(&lock, "HEADLESS-1", [255, 10, 20, 30]);
    locker.wait_surface_configured(surf);
    locker.wait_logged("lock", "Locked");
    pila.wait("locked and prompt closed", |s| {
        s["locked"] == true && s["capture_permission"]["shown"].is_null()
    });
    client.wait_logged("locked_ext", "Stopped");

    // Requests arriving while locked without an allow rule are denied immediately.
    let _while_locked = start_ext_session(&client, "HEADLESS-1", "while_locked");
    client.wait_logged("while_locked", "Stopped");
    assert!(pila.state()["capture_permission"]["shown"].is_null());
}

#[test]
fn config_reload_updates_capture_permissions() {
    let exe = current_exe();
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();

    // Open a prompt, then reload config allowing this executable -> prompt closes and capture proceeds.
    let _session = start_ext_session(&client, "HEADLESS-1", "reloaded");
    pila.wait("prompt shown", |s| {
        s["capture_permission"]["shown"]["text"] == true
    });
    pila.write_config(&format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"allow\"\n"
    ));
    client.wait_logged("reloaded", "Done");
    pila.wait("prompt closed by reload", |s| {
        s["capture_permission"]["shown"].is_null()
    });

    // Reloading with a deny rule stops the active capture session immediately.
    pila.write_config(&format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"deny\"\n"
    ));
    client.wait_logged("reloaded", "Stopped");
}

#[test]
fn permission_prompt_opened_before_fonts_load_gets_its_text() {
    let mut pila = TestPila::start_with(Options {
        config: "[permissions]\nenforce = true\n".into(),
        hold_fonts: true,
        ..Default::default()
    });
    let client = pila.client();
    let _session = start_ext_session(&client, "HEADLESS-1", "early");
    pila.wait("prompt open without text", |s| {
        !s["capture_permission"]["shown"].is_null()
            && s["capture_permission"]["shown"]["text"] == false
    });
    pila.release_fonts();
    pila.wait("prompt text arrived", |s| {
        s["capture_permission"]["shown"]["text"] == true
    });
    pila.key("Escape");
    client.wait_logged("early", "Stopped");
}

/// A prompt that pops up while the user is typing mustn't take an Enter
/// meant for the app as an Allow: Allow does nothing for a moment after the
/// prompt shows, by key or click; Deny works at once.
#[test]
fn allow_waits_a_moment_after_the_prompt_shows() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();

    // Deny needs no wait.
    let _session = start_ext_session(&client, "HEADLESS-1", "denied");
    let state = pila.wait("prompt shown, not armed yet", |s| {
        s["capture_permission"]["shown"]["text"] == true
    });
    assert_eq!(state["capture_permission"]["shown"]["armed"], false);
    pila.key("Escape");
    client.wait_logged("denied", "Stopped");

    // Allow does (a denial is the connection's: another asks again).
    let other = pila.client();
    let _session = start_ext_session(&other, "HEADLESS-1", "early");
    let state = pila.wait("prompt drawn, not armed yet", |s| {
        s["capture_permission"]["shown"]["text"] == true && s["redraw_pending"] == false
    });
    assert_eq!(state["capture_permission"]["shown"]["armed"], false);
    // Allow looks it: veiled until it takes input, then lit (a redraw then,
    // with nothing else changing).
    let (bx, by, _, bh) = rect(&state["capture_permission"]["shown"]["allow"]);
    let (px, _, _, _) = rect(&state["capture_permission"]["shown"]["panel"]);
    let edge = ((bx + 4) as f64, (by + bh / 2) as f64);
    let background = ((px + 12) as f64, edge.1);
    let veiled = pila.pixel(edge.0, edge.1);
    let (ax, ay) = center(&state["capture_permission"]["shown"]["allow"]);
    pila.key("Return");
    click_at(&mut pila, ax, ay);
    pila.settle();
    other.roundtrip();
    assert!(!other.has_logged("early", "Done"));
    assert!(!pila.state()["capture_permission"]["shown"].is_null());

    wait_armed(&mut pila);
    pila.wait_pixel_is(edge.0, edge.1, "Allow lit", |px| px != veiled);
    let (lit, background) = (
        pila.pixel(edge.0, edge.1),
        pila.pixel(background.0, background.1),
    );
    assert!(
        is_veiled(veiled, lit, background, 0.55),
        "Allow veiled: {veiled:?}, lit {lit:?}, panel {background:?}"
    );
    pila.key("Return");
    other.wait_logged("early", "Done");
}

/// A program capturing every output (grim) asks once: its requests share one
/// prompt, and one answer settles them all.
#[test]
fn one_prompt_for_a_programs_captures_of_several_outputs() {
    let mut pila = TestPila::start_with(Options {
        config: "[permissions]\nenforce = true\n".into(),
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();
    let _a = start_ext_session(&client, "A", "a");
    let _b = start_ext_session(&client, "B", "b");
    let state = pila.wait("one prompt with both requests", |s| {
        s["capture_permission"]["shown"]["requests"] == 2
    });
    assert_eq!(state["capture_permission"]["waiting"], 0);
    wait_armed(&mut pila);
    pila.key("Return");
    client.wait_logged("a", "Done");
    client.wait_logged("b", "Done");
    assert!(pila.state()["capture_permission"]["shown"].is_null());
}

/// A request given up while its prompt is shown leaves the prompt up while a
/// connection that asked is still there: a client with a timeout (a shell
/// waits a second for a screenshot's frame) gives up before anyone can
/// answer, and the answer still counts, for its next request. Once every
/// connection that asked is gone, the prompt goes.
#[test]
fn a_request_given_up_leaves_its_prompt_while_its_program_is_connected() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let first = pila.client();
    let second = pila.client();
    pila.settle();
    let session = start_ext_session(&first, "HEADLESS-1", "first");
    pila.wait("first prompt", |s| {
        !s["capture_permission"]["shown"].is_null()
    });
    // Same program, but its own connection's request: it joins the shown
    // prompt (the key is the executable).
    let (frame, _file) = second.start_screencopy("HEADLESS-1", "second");
    pila.wait("both requests on the prompt", |s| {
        s["capture_permission"]["shown"]["requests"] == 2
    });
    session.destroy();
    first.flush();
    frame.destroy();
    second.flush();
    pila.wait("both given up", |s| {
        s["capture_permission"]["shown"]["requests"] == 0
    });
    pila.stays(
        "the prompt, its connections there",
        std::time::Duration::from_millis(300),
        |s| !s["capture_permission"]["shown"].is_null(),
    );
    drop(first);
    pila.stays(
        "the prompt, one connection there",
        std::time::Duration::from_millis(300),
        |s| !s["capture_permission"]["shown"].is_null(),
    );
    drop(second);
    pila.wait("prompt gone with its connections", |s| {
        s["capture_permission"]["shown"].is_null()
    });

    // Allowed once given up: the next request is allowed at once.
    let third = pila.client();
    let (frame, _file) = third.start_screencopy("HEADLESS-1", "given-up");
    pila.wait("third prompt", |s| {
        !s["capture_permission"]["shown"].is_null()
    });
    frame.destroy();
    third.flush();
    pila.wait("given up", |s| {
        s["capture_permission"]["shown"]["requests"] == 0
    });
    wait_armed(&mut pila);
    pila.key("Return");
    pila.wait("allowed", |s| s["capture_permission"]["shown"].is_null());
    let (_frame, _file) = third.start_screencopy("HEADLESS-1", "again");
    third.wait_logged("again", "Ready");
    assert!(pila.state()["capture_permission"]["shown"].is_null());
}

/// A program gone with its request still on the prompt takes the prompt
/// away: its request ends with it.
#[test]
fn a_program_gone_with_its_request_waiting_takes_its_prompt_away() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();
    let _session = start_ext_session(&client, "HEADLESS-1", "asked");
    pila.wait("the prompt", |s| {
        s["capture_permission"]["shown"]["requests"] == 1
    });
    drop(client);
    pila.wait("prompt gone with its program", |s| {
        s["capture_permission"]["shown"].is_null()
    });
}

/// On an output narrower than the prompt, the prompt and its buttons stay
/// on it.
#[test]
fn the_prompt_fits_a_narrow_output() {
    let mut pila = TestPila::start_with(Options {
        config: "[permissions]\nenforce = true\n".into(),
        outputs: Some("NARROW:480x800".into()),
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();
    let _session = start_ext_session(&client, "NARROW", "s");
    let state = wait_armed(&mut pila);
    let shown = &state["capture_permission"]["shown"];
    for part in ["panel", "allow", "deny"] {
        let (x, y, w, h) = common::rect(&shown[part]);
        assert!(
            x >= 0 && y >= 0 && x + w <= 480 && y + h <= 800,
            "{part} off the output: {:?}",
            (x, y, w, h)
        );
    }
    let (ax, ay) = center(&shown["allow"]);
    click_at(&mut pila, ax, ay);
    client.wait_logged("s", "Done");
}

/// A program allowed by a rule (a locker capturing the screen for its
/// background) still captures while locked; one that would be asked is
/// refused without a prompt (`locking_screen_cancels_open_permission_prompt`).
#[test]
fn an_allowed_program_captures_while_locked() {
    let exe = current_exe();
    let mut pila = TestPila::with_config(&format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"allow\"\n"
    ));
    let locker = pila.client();
    let lock = locker.lock_session();
    let surf = locker.lock_surface(&lock, "HEADLESS-1", [255, 10, 20, 30]);
    locker.wait_surface_configured(surf);
    locker.wait_logged("lock", "Locked");
    let client = pila.client();
    let _session = start_ext_session(&client, "HEADLESS-1", "locked");
    client.wait_logged("locked", "Done");
    let (_frame, _file) = client.start_screencopy("HEADLESS-1", "sc");
    client.wait_logged("sc", "Ready");
    assert!(pila.state()["capture_permission"]["shown"].is_null());
}

/// A program allowed once may capture the screen and any window: a window
/// capture's prompt says so, as a screen capture's does.
#[test]
fn a_window_capture_asks_about_the_screen() {
    use wayland_protocols::ext::{
        foreign_toplevel_list::v1::client::{
            ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
            ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1,
        },
        image_capture_source::v1::client::ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
    };
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    client.window("shared").color(RED).create();
    pila.wait_focus("shared");
    pila.settle();
    let _list: ExtForeignToplevelListV1 = client.bind("ext_foreign_toplevel_list_v1", 1);
    let text = "AppId { app_id: \"shared\" }";
    client.wait_logged("ext_toplevel", text);
    let handle: ExtForeignToplevelHandleV1 = client.object("ext_toplevel", text);
    let sources: ExtForeignToplevelImageCaptureSourceManagerV1 =
        client.bind("ext_foreign_toplevel_image_capture_source_manager_v1", 1);
    let source = sources.create_source(&handle, &client.qh, "source".into());
    let manager: ExtImageCopyCaptureManagerV1 = client.bind("ext_image_copy_capture_manager_v1", 1);
    let _window = manager.create_session(&source, CaptureOptions::empty(), &client.qh, "w".into());
    client.flush();
    let asks = |s: &Value| {
        s["capture_permission"]["shown"]["title"]
            .as_str()
            .is_some_and(|title| title.ends_with("to capture your screen?"))
    };
    pila.wait("asked about the screen", asks);
    let _screen = start_ext_session(&client, "HEADLESS-1", "screen");
    pila.wait("the same prompt", |s| {
        asks(s) && s["capture_permission"]["shown"]["requests"] == 2
    });
    wait_armed(&mut pila);
    pila.key("Return");
    client.wait_logged("w", "Done");
    client.wait_logged("screen", "Done");
}

/// A `deny` rule loaded while a screencopy waits for damage fails it.
#[test]
fn a_deny_rule_reloaded_fails_a_waiting_screencopy() {
    let exe = current_exe();
    let mut pila = TestPila::with_config(&format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"allow\"\n"
    ));
    let client = pila.client();
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    let first = manager.capture_output(0, &output, &client.qh, "first".into());
    client.flush();
    client.wait_logged("first", "BufferDone");
    let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    first.copy_with_damage(&buffer);
    client.flush();
    client.wait_logged("first", "Ready");
    // Nothing changes: the next one waits.
    let second = manager.capture_output(0, &output, &client.qh, "second".into());
    client.flush();
    client.wait_logged("second", "BufferDone");
    let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    second.copy_with_damage(&buffer);
    client.flush();
    pila.settle();
    client.roundtrip();
    assert!(!client.has_logged("second", "Ready"));
    pila.write_config(&format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"deny\"\n"
    ));
    client.wait_logged("second", "Failed");
}

/// A reload that denies both the program asked about and one waiting its
/// turn shows neither: the waiting one isn't brought up when the first
/// prompt closes, before the new rules are checked (an Allow there would
/// have let it capture).
#[test]
fn a_deny_rule_reloaded_takes_away_the_prompt_waiting_too() {
    let Ok(grim) = which("grim") else {
        eprintln!("no grim: skipped");
        return;
    };
    let exe = current_exe();
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();
    let _session = start_ext_session(&client, "HEADLESS-1", "asked");
    pila.wait("the first prompt", |s| {
        s["capture_permission"]["shown"]["executable"] == exe.as_str()
    });
    // Another program asks: it waits its turn.
    let mut child = std::process::Command::new(&grim)
        .arg(pila.dir.join("shot.png"))
        .env("XDG_RUNTIME_DIR", &pila.dir)
        .env("WAYLAND_DISPLAY", &pila.display)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    pila.wait("grim waiting", |s| s["capture_permission"]["waiting"] == 1);

    pila.write_config(&format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"deny\"\n\
         [[permission]]\nexecutable = {grim:?}\naccess = \"deny\"\n"
    ));
    client.wait_logged("asked", "Stopped");
    pila.stays("no prompt, none waiting", Duration::from_millis(300), |s| {
        s["capture_permission"]["shown"].is_null() && s["capture_permission"]["waiting"] == 0
    });
    // Its session stopped, grim waits on (as it does for a deny rule from
    // the start): it took no screenshot.
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        !pila.dir.join("shot.png").exists(),
        "grim took its screenshot"
    );
}

/// A prompt closed by a deny rule reloaded isn't the user's Deny: with the
/// rule gone, the connection that asked is asked again.
#[test]
fn a_deny_rule_reloaded_is_forgotten_with_the_rule() {
    let exe = current_exe();
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();
    let _session = start_ext_session(&client, "HEADLESS-1", "asked");
    pila.wait("the prompt", |s| {
        !s["capture_permission"]["shown"].is_null()
    });
    pila.write_config(&format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"deny\"\n"
    ));
    client.wait_logged("asked", "Stopped");
    pila.write_config("[permissions]\nenforce = true\n");
    let started = std::time::Instant::now();
    while pila.log().matches("config reloaded").count() < 2 {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no second reload"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let _session = start_ext_session(&client, "HEADLESS-1", "again");
    pila.wait("asked again", |s| {
        !s["capture_permission"]["shown"].is_null()
    });
    assert!(!client.has_logged("again", "Stopped"));
}

/// Where `program` is on `PATH`, resolved as `/proc/<pid>/exe` would be.
fn which(program: &str) -> Result<String, ()> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|dir| dir.join(program))
        .find(|path| path.is_file())
        .and_then(|path| path.canonicalize().ok())
        .map(|path| path.to_string_lossy().into_owned())
        .ok_or(())
}

/// Turning `enforce` on with a reload keeps a capture a rule allows going:
/// one started while `enforce` was off never had its executable read.
#[test]
fn enforce_turned_on_keeps_an_allowed_capture() {
    let exe = current_exe();
    let mut pila = TestPila::with_config("[permissions]\nenforce = false\n");
    let client = pila.client();
    pila.settle();
    let _session = start_ext_session(&client, "HEADLESS-1", "running");
    client.wait_logged("running", "Done");
    pila.write_config(&format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"allow\"\n"
    ));
    pila.wait("reloaded", |s| s["capture_permission"]["enforce"] == true);
    // The executable is read on a thread.
    pila.stays("no prompt", Duration::from_millis(300), |s| {
        s["capture_permission"]["shown"].is_null()
    });
    pila.settle();
    client.roundtrip();
    assert!(!client.has_logged("running", "Stopped"));
}

/// Turning `enforce` on with a reload stops a capture a rule denies, once
/// its executable is read.
#[test]
fn enforce_turned_on_stops_a_denied_capture() {
    let exe = current_exe();
    let mut pila = TestPila::with_config("[permissions]\nenforce = false\n");
    let client = pila.client();
    pila.settle();
    let _session = start_ext_session(&client, "HEADLESS-1", "running");
    client.wait_logged("running", "Done");
    pila.write_config(&format!(
        "[permissions]\nenforce = true\n\
         [[permission]]\nexecutable = {exe:?}\naccess = \"deny\"\n"
    ));
    client.wait_logged("running", "Stopped");
}

/// A program can't answer its own prompt with a virtual keyboard: Enter from
/// one does nothing, and only the user's keys (or clicks) answer.
#[test]
fn a_virtual_keyboard_cant_answer_the_prompt() {
    use common::protocols::{keymap_of, virtual_keyboard};
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    client.window("app").create();
    pila.wait_focus("app");
    pila.settle();
    let _session = start_ext_session(&client, "HEADLESS-1", "typed");
    wait_armed(&mut pila);
    let keyboard = virtual_keyboard(&client, &keymap_of(&client));
    // Enter (28).
    for (time, key, state) in [(1, 28, 1), (2, 28, 0)] {
        keyboard.key(time, key, state);
    }
    client.flush();
    pila.stays("still asking", Duration::from_millis(300), |s| {
        !s["capture_permission"]["shown"].is_null()
    });
    client.roundtrip();
    assert!(!client.has_logged("typed", "Done"));
    pila.key("Escape");
    client.wait_logged("typed", "Stopped");
}

/// The prompt shown on a monitor unplugged moves to another, and answers
/// there.
#[test]
fn the_prompt_on_a_monitor_unplugged_moves_to_another() {
    let mut pila = TestPila::start_with(Options {
        config: "[permissions]\nenforce = true\n".into(),
        outputs: Some("A:640x480,B:640x480".into()),
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();
    pila.move_to(900.0, 200.0);
    let _session = start_ext_session(&client, "A", "moved");
    pila.wait("asked on B", |s| {
        s["capture_permission"]["shown"]["output"] == "B"
            && s["capture_permission"]["shown"]["text"] == true
    });
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    let state = pila.wait("asked on A", |s| {
        s["capture_permission"]["shown"]["output"] == "A"
            && s["capture_permission"]["shown"]["armed"] == true
    });
    let (x, y, w, h) = rect(&state["capture_permission"]["shown"]["deny"]);
    assert!(x >= 0 && y >= 0 && x + w <= 640 && y + h <= 480, "off A");
    click_at(&mut pila, (x + w / 2) as f64, (y + h / 2) as f64);
    client.wait_logged("moved", "Stopped");
}

/// The hot corner does nothing while the prompt is shown: it's modal, and
/// the overview would open behind it.
#[test]
fn the_hot_corner_does_nothing_while_the_prompt_is_shown() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();
    pila.move_to(100.0, 100.0);
    let _session = start_ext_session(&client, "HEADLESS-1", "cornered");
    wait_armed(&mut pila);
    pila.move_to(0.0, 0.0);
    pila.stays("no overview", Duration::from_millis(300), |s| {
        s["overview"]["open"] == false
    });
    pila.key("Escape");
    client.wait_logged("cornered", "Stopped");
}

#[test]
fn the_quit_dialog_and_a_capture_prompt_wait_for_each_other() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();

    // Asked while the quit dialog is shown, the prompt waits for it.
    pila.combo("Super+Shift+e");
    pila.wait("the quit dialog", |s| {
        s["quit_dialog"]["shown"]["text"] == true
    });
    let _session = start_ext_session(&client, "HEADLESS-1", "waits");
    pila.stays("the prompt waiting", Duration::from_millis(300), |s| {
        s["capture_permission"]["shown"].is_null()
    });
    pila.key("Escape");
    pila.wait("the prompt shown once the dialog closed", |s| {
        s["quit_dialog"]["shown"].is_null() && s["capture_permission"]["shown"]["text"] == true
    });

    // While the prompt asks, `confirm-quit` shows nothing.
    assert!(pila.msg(&["action", "confirm-quit"]).status.success());
    pila.settle();
    assert!(pila.state()["quit_dialog"]["shown"].is_null());
    pila.key("Escape");
    client.wait_logged("waits", "Stopped");
}

/// Show the quit dialog (Mod+Shift+E): a capture prompt asked for then
/// waits behind it.
fn quit_dialog_shown(pila: &mut TestPila) {
    pila.combo("Super+Shift+e");
    pila.wait("the quit dialog", |s| {
        s["quit_dialog"]["shown"]["text"] == true
    });
}

/// Captures a program asks for while its prompt waits behind the quit
/// dialog wait in that one prompt: once allowed, both go on.
#[test]
fn captures_asked_for_behind_the_quit_dialog_share_one_prompt() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();
    quit_dialog_shown(&mut pila);
    let _first = start_ext_session(&client, "HEADLESS-1", "first");
    let _second = start_ext_session(&client, "HEADLESS-1", "second");
    client.roundtrip();
    pila.stays("waiting", Duration::from_millis(200), |s| {
        s["capture_permission"]["shown"].is_null()
    });
    pila.key("Escape");
    wait_armed(&mut pila);
    pila.key("Return");
    client.wait_logged("first", "Done");
    client.wait_logged("second", "Done");
    pila.wait("no prompt left", |s| {
        s["capture_permission"]["shown"].is_null()
    });
}

/// A capture waiting behind the quit dialog for its prompt is refused when
/// the session locks: no prompt over the lock screen, nor after it.
#[test]
fn locking_denies_a_capture_waiting_behind_the_quit_dialog() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();
    quit_dialog_shown(&mut pila);
    let _session = start_ext_session(&client, "HEADLESS-1", "waits");
    client.roundtrip();
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [0, 0, 0, 255]);
    locker.wait_logged("lock", "Locked");
    client.wait_logged("waits", "Stopped");
    pila.stays("no prompt", Duration::from_millis(200), |s| {
        s["capture_permission"]["shown"].is_null()
    });
}

/// `enforce` turned off at a reload allows what its prompts asked: the one
/// shown and one waiting behind the quit dialog.
#[test]
fn enforce_turned_off_allows_what_its_prompts_asked() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();
    let _shown = start_ext_session(&client, "HEADLESS-1", "shown");
    pila.wait("the prompt", |s| {
        s["capture_permission"]["shown"]["text"] == true
    });
    pila.write_config("[permissions]\nenforce = false\n");
    client.wait_logged("shown", "Done");
    pila.wait("the prompt closed", |s| {
        s["capture_permission"]["shown"].is_null()
    });

    pila.write_config("[permissions]\nenforce = true\n");
    pila.wait("enforced", |s| s["capture_permission"]["enforce"] == true);
    let other = pila.client();
    quit_dialog_shown(&mut pila);
    let _queued = start_ext_session(&other, "HEADLESS-1", "queued");
    other.roundtrip();
    pila.write_config("[permissions]\nenforce = false\n");
    other.wait_logged("queued", "Done");
    assert!(!other.has_logged("queued", "Stopped"));
}

/// A `[[permission]]` allow rule added at a reload lets a capture waiting
/// behind the quit dialog through, without a prompt.
#[test]
fn an_allow_rule_reloaded_lets_a_queued_capture_through() {
    let mut pila = TestPila::with_config("[permissions]\nenforce = true\n");
    let client = pila.client();
    pila.settle();
    quit_dialog_shown(&mut pila);
    let _session = start_ext_session(&client, "HEADLESS-1", "queued");
    client.roundtrip();
    pila.write_config(&format!(
        "[permissions]\nenforce = true\n\n[[permission]]\nexecutable = {:?}\naccess = \"allow\"\n",
        current_exe()
    ));
    client.wait_logged("queued", "Done");
    pila.key("Escape");
    pila.stays("no prompt", Duration::from_millis(200), |s| {
        s["capture_permission"]["shown"].is_null()
    });
}
