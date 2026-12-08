//! A client of Pila's socket (`pila msg`, `docs/IPC.md`): one JSON request
//! per line, one answer per line.

use std::{
    io::{self, BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

use serde_json::{json, Value};

/// How long to wait for a Pila that doesn't answer.
const TIMEOUT: Duration = Duration::from_secs(5);

/// `PILA_SOCKET`, or the socket of the Pila on `WAYLAND_DISPLAY`.
pub fn socket_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PILA_SOCKET").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    let display = std::env::var_os("WAYLAND_DISPLAY").filter(|d| !d.is_empty())?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    // WAYLAND_DISPLAY may be a path; the socket's named after its last part.
    let display = PathBuf::from(display);
    let mut name = std::ffi::OsString::from("pila-");
    name.push(display.file_name()?);
    name.push(".sock");
    Some(PathBuf::from(runtime).join(name))
}

fn connect() -> io::Result<UnixStream> {
    let path = socket_path()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no Pila socket: not in Pila"))?;
    let stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(stream)
}

/// Send `request` and wait for its answer; Pila's refusal is an error.
pub fn request(request: &Value) -> io::Result<Value> {
    let mut stream = connect()?;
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
    let answer = request(&json!({ "request": "config" })).ok()?;
    answer["config"]["path"].as_str().map(PathBuf::from)
}

/// The windows open now: their app ids and titles.
pub fn windows() -> io::Result<Vec<Window>> {
    let answer = request(&json!({ "request": "windows" }))?;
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

/// Events of the kinds asked for, as they come; each line read blocks (no
/// timeout), so read them on a thread of their own.
pub struct Subscription {
    reader: BufReader<UnixStream>,
}

/// Subscribe to `kinds` (`config`, `outputs`): the current state comes first.
pub fn subscribe(kinds: &[&str]) -> io::Result<Subscription> {
    let mut stream = connect()?;
    writeln!(
        stream,
        "{}",
        json!({ "request": "subscribe", "events": kinds })
    )?;
    stream.set_read_timeout(None)?;
    Ok(Subscription {
        reader: BufReader::new(stream),
    })
}

impl Iterator for Subscription {
    type Item = Value;

    /// The next event; `None` once Pila is gone.
    fn next(&mut self) -> Option<Value> {
        loop {
            let mut line = String::new();
            if self.reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
            let Ok(event) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if event["ok"] == false {
                return None;
            }
            return Some(event);
        }
    }
}
