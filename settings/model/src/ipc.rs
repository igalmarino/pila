//! A client of Pila's socket (`pila msg`, `docs/IPC.md`): one JSON request
//! per line, one answer per line.

use std::{
    ffi::OsString,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{json, Value};

/// How long to wait for a Pila that doesn't answer.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The longest answer read (bytes).
const MAX_ANSWER: usize = 1 << 20;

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
    let mut line = Vec::new();
    // One past the most: a line that long has no end in time.
    BufReader::new(stream)
        .take(MAX_ANSWER as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if line.len() > MAX_ANSWER {
        return Err(io::Error::other("Pila's answer is too long"));
    }
    let answer: Value = serde_json::from_slice(&line).map_err(io::Error::other)?;
    // Every answer of Pila's says whether it did it (docs/IPC.md).
    if answer["ok"] != true {
        let error = answer["error"].as_str().unwrap_or("refused").to_string();
        return Err(io::Error::other(error));
    }
    Ok(answer)
}

/// The config file the running Pila reads: `None` outside Pila (no
/// socket, or one no Pila is on); an error when Pila is there and didn't
/// say (no answer in time, refused), which isn't to go unnoticed: the
/// file edited then may not be the one it reads.
pub fn config_path() -> io::Result<Option<PathBuf>> {
    let Some(socket) = socket_path() else {
        return Ok(None);
    };
    match config_path_at(&socket) {
        Ok(path) => Ok(Some(path)),
        Err(err) if is_nobody(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Whether `err` says no Pila is on the socket: none there, or one left
/// by a Pila that's gone.
pub fn is_nobody(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// The config file the Pila at `socket` reads.
pub fn config_path_at(socket: &Path) -> io::Result<PathBuf> {
    let answer = request_at(socket, &json!({ "request": "config" }))?;
    answer["config"]["path"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("Pila's answer names no config file"))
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

/// The screen shares apps have remembered through the portal (Remember in
/// Pila's picker), by app.
pub fn screen_shares() -> io::Result<Vec<ScreenShare>> {
    screen_shares_at(&socket_path().ok_or_else(not_in_pila)?)
}

/// The screen shares remembered in the Pila at `socket`.
pub fn screen_shares_at(socket: &Path) -> io::Result<Vec<ScreenShare>> {
    let answer = request_at(socket, &json!({ "request": "screen-shares" }))?;
    let text = |value: &Value, name: &str| value[name].as_str().unwrap_or_default().to_string();
    let number = |value: &Value, name: &str| {
        value[name]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .unwrap_or_default()
    };
    Ok(answer["screen_shares"]
        .as_array()
        .map(|shares| {
            shares
                .iter()
                .map(|share| {
                    let shared = &share["target"];
                    ScreenShare {
                        id: text(share, "id"),
                        app: text(share, "app"),
                        app_id: text(share, "app_id"),
                        shared: match shared["kind"].as_str() {
                            Some("output") => Shared::Output {
                                output: text(shared, "output"),
                            },
                            Some("region") => Shared::Region {
                                output: text(shared, "output"),
                                x: number(shared, "x"),
                                y: number(shared, "y"),
                                width: number(shared, "width"),
                                height: number(shared, "height"),
                            },
                            Some("window") => Shared::Window {
                                app_id: text(shared, "app_id"),
                                title: text(shared, "title"),
                            },
                            _ => Shared::Other,
                        },
                        persistent: share["persistent"].as_bool().unwrap_or(true),
                    }
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Forget the screen share remembered as `id`: its app is asked again.
pub fn forget_screen_share(id: &str) -> io::Result<()> {
    forget_screen_share_at(&socket_path().ok_or_else(not_in_pila)?, id)
}

/// Forget screen share `id` in the Pila at `socket`.
pub fn forget_screen_share_at(socket: &Path, id: &str) -> io::Result<()> {
    request_at(
        socket,
        &json!({ "request": "forget-screen-share", "id": id }),
    )
    .map(drop)
}

/// A screen share an app remembered, as `screen-shares` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenShare {
    /// What forgets it (a secret between Pila and the portal: not shown).
    pub id: String,
    /// The app, as the picker named it.
    pub app: String,
    pub app_id: String,
    pub shared: Shared,
    /// Kept until forgotten, or only while the app runs.
    pub persistent: bool,
}

/// What a remembered share shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shared {
    /// A monitor, by name.
    Output { output: String },
    /// A part of a monitor, local to it, in logical pixels.
    Region {
        output: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    /// A window, by its app id and title.
    Window { app_id: String, title: String },
    /// A kind this app doesn't know yet.
    Other,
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

    /// A socket at a path of its own answering one request with `answer`.
    fn answering(name: &str, answer: Vec<u8>) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("pila-settings-ipc-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let _ = stream.write_all(&answer);
        });
        path
    }

    /// Only an answer saying it's done (`"ok": true`) is one: anything else
    /// is Pila (or what's on the socket) not doing it.
    #[test]
    fn an_answer_is_taken_only_when_it_says_ok() {
        let request = json!({ "request": "windows" });
        let ok = answering("ok", b"{\"ok\":true,\"windows\":[]}\n".to_vec());
        assert!(request_at(&ok, &request).is_ok());
        for (name, answer) in [
            ("no-ok", "{\"windows\":[]}"),
            ("text", "{\"ok\":\"false\"}"),
        ] {
            let socket = answering(name, format!("{answer}\n").into_bytes());
            assert!(request_at(&socket, &request).is_err(), "{answer}");
            let _ = std::fs::remove_file(&socket);
        }
        let _ = std::fs::remove_file(&ok);
    }

    /// An answer past any Pila gives (a line of megabytes) is refused, not
    /// read into memory whole.
    #[test]
    fn an_answer_too_long_is_refused() {
        let mut answer = b"{\"ok\":true,\"x\":\"".to_vec();
        answer.extend(std::iter::repeat_n(b'a', 2 * MAX_ANSWER));
        answer.extend(b"\"}\n");
        let socket = answering("long", answer);
        assert!(request_at(&socket, &json!({ "request": "windows" })).is_err());
        let _ = std::fs::remove_file(&socket);
    }
}
