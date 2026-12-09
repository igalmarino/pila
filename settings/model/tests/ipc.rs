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
    assert_eq!(ipc::config_path_at(&socket), Some(pila.config.clone()));
    assert_eq!(ipc::windows_at(&socket).unwrap(), []);
    let refused =
        ipc::request_at(&socket, &json!({ "request": "no-such-request" })).expect_err("refused");
    assert!(refused.to_string().contains("no-such-request"), "{refused}");

    let nobody = pila.dir.join("pila-nobody.sock");
    assert_eq!(ipc::config_path_at(&nobody), None);
    assert!(ipc::windows_at(&nobody).is_err());
}
