//! Pila's socket as the app asks it (`ipc.rs`), against a headless Pila.

// A failed test is meant to panic, its helpers too.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::Headless;
use pila_settings_model::ipc;
use serde_json::json;

/// The socket of the headless Pila, as the app finds it from its display.
fn socket(pila: &Headless) -> std::path::PathBuf {
    ipc::socket_path_from(
        None,
        Some(pila.socket.clone().into_os_string()),
        Some(pila.dir.clone().into_os_string()),
    )
    .unwrap()
}

/// The app's questions answered: the config Pila reads, the windows open
/// (none); a request Pila doesn't know is its error; a socket no Pila is
/// on answers nothing.
#[test]
fn pila_says_its_config_and_windows() {
    let pila = Headless::start("ipc", "HEADLESS-1:640x480", "# Pila's.\n");
    let socket = socket(&pila);
    assert_eq!(ipc::config_path_at(&socket).unwrap(), pila.config);
    assert_eq!(ipc::windows_at(&socket).unwrap(), []);
    let refused =
        ipc::request_at(&socket, &json!({ "request": "no-such-request" })).expect_err("refused");
    assert!(refused.to_string().contains("no-such-request"), "{refused}");

    let nobody = pila.dir.join("pila-nobody.sock");
    assert!(ipc::is_nobody(&ipc::config_path_at(&nobody).unwrap_err()));
    // A socket left by a Pila that's gone: no one either.
    let gone = pila.dir.join("pila-gone.sock");
    drop(std::os::unix::net::UnixListener::bind(&gone).unwrap());
    assert!(ipc::is_nobody(&ipc::config_path_at(&gone).unwrap_err()));
    // A Pila that doesn't answer is something wrong, not no one.
    let silent = pila.dir.join("pila-silent.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&silent).unwrap();
    let err = ipc::config_path_at(&silent).unwrap_err();
    assert!(!ipc::is_nobody(&err), "{err:?}");
    assert!(ipc::windows_at(&nobody).is_err());
}

/// What `screen-shares.json` holds for the shares below: one kept until
/// forgotten of each kind.
const KEPT_SHARES: &str = r#"{"grants": {
    "00aa": {"app_id": "org.example.Recorder", "app": "Recorder",
             "shared": {"kind": "output", "output": "HEADLESS-1"}},
    "00bb": {"app_id": "org.example.Recorder", "app": "Recorder",
             "shared": {"kind": "region", "output": "HEADLESS-1",
                        "x": 100, "y": 50, "width": 200, "height": 120}},
    "00cc": {"app_id": "", "app": "Browser",
             "shared": {"kind": "window", "app_id": "org.example.Editor", "title": "notes.txt"}}
}}"#;

/// The screen shares apps remembered, as Pila lists them (read once it
/// serves the portal, on a bus of its own), by app; one forgotten is gone
/// from the list and from the file, an unknown one is Pila's error.
#[test]
fn pila_lists_and_forgets_remembered_shares() {
    let bus = common::Bus::start();
    let pila = Headless::start_with(
        "ipc-shares",
        "HEADLESS-1:640x480",
        "",
        &[("state/pila/screen-shares.json", KEPT_SHARES)],
        &[("DBUS_SESSION_BUS_ADDRESS", &bus.address)],
    );
    let socket = socket(&pila);
    // Read on the portal's thread, a moment after Pila starts.
    let started = std::time::Instant::now();
    let shares = loop {
        let shares = ipc::screen_shares_at(&socket).unwrap();
        if !shares.is_empty() || started.elapsed() > common::TIMEOUT {
            break shares;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let share = |id: &str, app: &str, app_id: &str, shared| ipc::ScreenShare {
        id: id.into(),
        app: app.into(),
        app_id: app_id.into(),
        shared,
        persistent: true,
    };
    assert_eq!(
        shares,
        [
            share(
                "00cc",
                "Browser",
                "",
                ipc::Shared::Window {
                    app_id: "org.example.Editor".into(),
                    title: "notes.txt".into(),
                },
            ),
            share(
                "00aa",
                "Recorder",
                "org.example.Recorder",
                ipc::Shared::Output {
                    output: "HEADLESS-1".into(),
                },
            ),
            share(
                "00bb",
                "Recorder",
                "org.example.Recorder",
                ipc::Shared::Region {
                    output: "HEADLESS-1".into(),
                    x: 100,
                    y: 50,
                    width: 200,
                    height: 120,
                },
            ),
        ],
        "{}",
        pila.log()
    );

    ipc::forget_screen_share_at(&socket, "00aa").unwrap();
    let ids: Vec<String> = ipc::screen_shares_at(&socket)
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, ["00cc", "00bb"]);
    let file = pila.dir.join("state/pila/screen-shares.json");
    let started = std::time::Instant::now();
    while std::fs::read_to_string(&file).unwrap().contains("00aa") {
        assert!(started.elapsed() < common::TIMEOUT, "still in the file");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let unknown = ipc::forget_screen_share_at(&socket, "0123").expect_err("unknown");
    assert!(unknown.to_string().contains("0123"), "{unknown}");
}

/// Without a portal (no session bus), Pila hasn't read the shares: the list
/// is empty and forgetting fails, saying why.
#[test]
fn no_shares_without_a_portal() {
    let pila = Headless::start("ipc-no-portal", "HEADLESS-1:640x480", "");
    let socket = socket(&pila);
    assert_eq!(ipc::screen_shares_at(&socket).unwrap(), []);
    let refused = ipc::forget_screen_share_at(&socket, "00aa").expect_err("refused");
    assert!(refused.to_string().contains("not read yet"), "{refused}");
}
