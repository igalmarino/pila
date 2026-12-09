//! A client of Pila's socket (`pila msg`, `docs/IPC.md`): one JSON request
//! per line, one answer per line.

use std::{
    ffi::OsString,
    io::{self, BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{json, Value};

/// How long to wait for a Pila that doesn't answer.
const TIMEOUT: Duration = Duration::from_secs(5);

/// `PILA_SOCKET`, or the socket of the Pila on `WAYLAND_DISPLAY`.
pub fn socket_path() -> Option<PathBuf> {
    socket_path_from(
        std::env::var_os("PILA_SOCKET"),
        std::env::var_os("WAYLAND_DISPLAY"),
        std::env::var_os("XDG_RUNTIME_DIR"),
    )
}

/// `socket_path` for these values of `PILA_SOCKET`, `WAYLAND_DISPLAY` and
/// `XDG_RUNTIME_DIR`.
pub fn socket_path_from(
    socket: Option<OsString>,
    display: Option<OsString>,
    runtime: Option<OsString>,
) -> Option<PathBuf> {
    if let Some(path) = socket.filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    let display = display.filter(|d| !d.is_empty())?;
    let runtime = runtime?;
    // WAYLAND_DISPLAY may be a path; the socket's named after its last part.
    let display = PathBuf::from(display);
    let mut name = OsString::from("pila-");
    name.push(display.file_name()?);
    name.push(".sock");
    Some(PathBuf::from(runtime).join(name))
}

fn not_in_pila() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "no Pila socket: not in Pila")
}

/// Send `request` to the Pila at `socket` and wait for its answer; Pila's
/// refusal is an error.
pub fn request_at(socket: &Path, request: &Value) -> io::Result<Value> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    writeln!(stream, "{request}")?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let answer: Value = serde_json::from_str(&line).map_err(io::Error::other)?;
    if answer["ok"] == false {
        let error = answer["error"].as_str().unwrap_or("refused").to_string();
        return Err(io::Error::other(error));
    }
    Ok(answer)
}

/// The config file the running Pila reads, if it says.
pub fn config_path() -> Option<PathBuf> {
    config_path_at(&socket_path()?)
}

/// The config file the Pila at `socket` reads, if it says.
pub fn config_path_at(socket: &Path) -> Option<PathBuf> {
    let answer = request_at(socket, &json!({ "request": "config" })).ok()?;
    answer["config"]["path"].as_str().map(PathBuf::from)
}

/// The windows open now: their app ids and titles.
pub fn windows() -> io::Result<Vec<Window>> {
    windows_at(&socket_path().ok_or_else(not_in_pila)?)
}

/// The windows open in the Pila at `socket`.
pub fn windows_at(socket: &Path) -> io::Result<Vec<Window>> {
    let answer = request_at(socket, &json!({ "request": "windows" }))?;
    Ok(answer["windows"]
        .as_array()
        .map(|windows| {
            windows
                .iter()
                .map(|w| Window {
                    app_id: w["app_id"].as_str().unwrap_or_default().to_string(),
                    title: w["title"].as_str().unwrap_or_default().to_string(),
                })
                .collect()
        })
        .unwrap_or_default())
}

/// A window, as `windows` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub app_id: String,
    pub title: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_is_pila_socket_else_the_displays() {
        let some = |s: &str| Some(OsString::from(s));
        assert_eq!(
            socket_path_from(some("/run/p.sock"), some("wayland-1"), some("/run/u")),
            Some(PathBuf::from("/run/p.sock"))
        );
        assert_eq!(
            socket_path_from(some(""), some("wayland-1"), some("/run/u")),
            Some(PathBuf::from("/run/u/pila-wayland-1.sock"))
        );
        // A display given as a path: named after its last part.
        assert_eq!(
            socket_path_from(None, some("/run/u/wayland-2"), some("/run/u")),
            Some(PathBuf::from("/run/u/pila-wayland-2.sock"))
        );
        assert_eq!(socket_path_from(None, some(""), some("/run/u")), None);
        assert_eq!(socket_path_from(None, some("wayland-1"), None), None);
        assert_eq!(socket_path_from(None, None, some("/run/u")), None);
    }
}
