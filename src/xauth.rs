//! The cookie X11 apps need to reach Pila's Xwayland. Xwayland runs with
//! `-auth` and a file holding one MIT-MAGIC-COOKIE-1, made anew for each
//! display Pila reserves; what Pila starts gets the file as `XAUTHORITY`.
//! A process that can reach the X socket without the cookie (another user,
//! a sandbox given no X11 permission) is refused, as the socket file's
//! permissions alone would leave to chance.
//!
//! The file is in `$XDG_RUNTIME_DIR`, the user's alone (mode 0600), with an
//! entry for any host (`FamilyWild`, as Flatpak writes them for its
//! sandboxes), so a change of hostname doesn't lock apps out.

use std::{
    io::{self, Read, Write},
    os::unix::{
        fs::OpenOptionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use x11rb::{
    connection::Connection as _,
    protocol::xproto::{SetupRequest, Window},
    rust_connection::{DefaultStream, RustConnection},
    x11_utils::Serialize as _,
};

/// The only kind of cookie Pila makes.
pub const COOKIE_NAME: &[u8] = b"MIT-MAGIC-COOKIE-1";
/// `FamilyWild`: an entry for any address.
const FAMILY_WILD: u16 = 0xffff;

/// The Xauthority file of a display, removed when it's dropped.
#[derive(Debug)]
pub struct Xauthority {
    path: PathBuf,
    cookie: [u8; 16],
}

impl Xauthority {
    /// A new cookie for `display`, written to its file in `runtime_dir`.
    pub fn create(runtime_dir: &Path, display: u32) -> io::Result<Self> {
        let mut cookie = [0; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut cookie)?;
        let path = runtime_dir.join(format!("pila-xauthority-{display}"));
        // A file left by a Pila that crashed may have other permissions,
        // which truncating it would keep.
        match std::fs::remove_file(&path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?
            .write_all(&entry(display, &cookie))?;
        Ok(Self { path, cookie })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn cookie(&self) -> [u8; 16] {
        self.cookie
    }
}

impl Drop for Xauthority {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_file(&self.path) {
            tracing::warn!(?err, path = %self.path.display(), "can't remove the Xauthority file");
        }
    }
}

/// An Xauthority entry for `display` on any host: family, address, display
/// number, cookie name and cookie, each but the family preceded by its
/// length, all big-endian.
fn entry(display: u32, cookie: &[u8]) -> Vec<u8> {
    let mut bytes = FAMILY_WILD.to_be_bytes().to_vec();
    let number = display.to_string();
    for field in [&b""[..], number.as_bytes(), COOKIE_NAME, cookie] {
        #[expect(clippy::expect_used, reason = "each field is a few bytes")]
        let len = u16::try_from(field.len()).expect("a field of a few bytes");
        bytes.extend(len.to_be_bytes());
        bytes.extend(field);
    }
    bytes
}

/// The first MIT-MAGIC-COOKIE-1 in the Xauthority file at `path`.
pub fn read_cookie(path: &Path) -> io::Result<Vec<u8>> {
    let bytes = std::fs::read(path)?;
    let mut rest = &bytes[..];
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "not an Xauthority file");
    let field = |rest: &mut &[u8]| -> io::Result<Vec<u8>> {
        let (len, tail) = rest.split_first_chunk::<2>().ok_or_else(invalid)?;
        let len = usize::from(u16::from_be_bytes(*len));
        let value = tail.get(..len).ok_or_else(invalid)?.to_vec();
        *rest = &tail[len..];
        Ok(value)
    };
    while !rest.is_empty() {
        rest = rest.get(2..).ok_or_else(invalid)?; // the family
        let _address = field(&mut rest)?;
        let _number = field(&mut rest)?;
        let name = field(&mut rest)?;
        let data = field(&mut rest)?;
        if name == COOKIE_NAME {
            return Ok(data);
        }
    }
    Err(invalid())
}

/// Connect to the X display `display` through its socket file with
/// `cookie` (empty: none), as an X11 app does. Pila's own X clients connect
/// with `OwnClient`.
pub fn connect(display: u32, cookie: &[u8]) -> Result<(RustConnection, usize), String> {
    connect_to(Path::new(&format!("/tmp/.X11-unix/X{display}")), cookie)
}

fn connect_to(socket: &Path, cookie: &[u8]) -> Result<(RustConnection, usize), String> {
    let stream =
        UnixStream::connect(socket).map_err(|err| format!("{}: {err}", socket.display()))?;
    let (stream, _) = DefaultStream::from_unix_stream(stream).map_err(|err| err.to_string())?;
    let name = if cookie.is_empty() {
        Vec::new()
    } else {
        COOKIE_NAME.to_vec()
    };
    let conn = RustConnection::connect_to_stream_with_auth_info(stream, 0, name, cookie.to_vec())
        .map_err(|err| err.to_string())?;
    Ok((conn, 0))
}

/// How Pila's own X clients reach the Xwayland that runs: a socket only it
/// listens on. On the apps' socket, which Pila holds open, a connection that
/// Xwayland died without taking would wait forever, and start the next one as
/// an app's does; here it's refused.
#[derive(Debug, Clone)]
pub struct OwnClient {
    socket: PathBuf,
    cookie: [u8; 16],
}

impl OwnClient {
    /// The socket's path goes next to the cookie's file. Its listening end
    /// is for Xwayland alone (`-listenfd`).
    pub fn create(authority: &Xauthority) -> io::Result<(Self, UnixListener)> {
        let socket = authority.path().with_extension("socket");
        match std::fs::remove_file(&socket) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        let listener = UnixListener::bind(&socket)?;
        let cookie = authority.cookie();
        Ok((Self { socket, cookie }, listener))
    }

    pub fn connect(&self) -> Result<RustConnection, String> {
        Ok(connect_to(&self.socket, &self.cookie)?.0)
    }

    /// `connect`, and the root window of its screen: for setting what X
    /// tells its clients (`x11_primary.rs`, `x11_workarea.rs`).
    pub fn connect_root(&self) -> Result<(RustConnection, Window), String> {
        let conn = self.connect()?;
        let root = conn
            .setup()
            .roots
            .first()
            .ok_or("X has no such screen")?
            .root;
        Ok((conn, root))
    }

    /// Whether Xwayland answers a client within `time` (any answer: that it
    /// takes it, or not). Blocks: run off the event loop.
    pub fn answers(&self, time: Duration) -> bool {
        let hello = SetupRequest {
            byte_order: if cfg!(target_endian = "big") {
                b'B'
            } else {
                b'l'
            },
            protocol_major_version: 11,
            protocol_minor_version: 0,
            authorization_protocol_name: COOKIE_NAME.to_vec(),
            authorization_protocol_data: self.cookie.to_vec(),
        };
        let ask = || -> io::Result<()> {
            let mut x = UnixStream::connect(&self.socket)?;
            x.set_read_timeout(Some(time))?;
            x.write_all(&hello.serialize())?;
            x.read_exact(&mut [0])
        };
        ask().is_ok()
    }

    /// Xwayland is gone: nobody listens anymore.
    pub fn remove(&self) {
        if let Err(err) = std::fs::remove_file(&self.socket) {
            tracing::warn!(?err, path = %self.socket.display(), "can't remove Pila's socket to X");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pila-xauth-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_cookie_is_written_for_the_user_alone_and_read_back() {
        let dir = dir();
        let auth = Xauthority::create(&dir, 7).unwrap();
        let mode = std::fs::metadata(auth.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(read_cookie(auth.path()).unwrap(), auth.cookie());
        let path = auth.path().to_path_buf();
        drop(auth);
        assert!(!path.exists(), "removed with it");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_left_behind_is_replaced_with_the_users_alone() {
        let dir = dir();
        let path = dir.join("pila-xauthority-3");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let auth = Xauthority::create(&dir, 3).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(read_cookie(&path).unwrap(), auth.cookie());
        drop(auth);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_display_gets_a_new_cookie() {
        let dir = dir();
        let a = Xauthority::create(&dir, 1).unwrap();
        let b = Xauthority::create(&dir, 2).unwrap();
        assert_ne!(a.cookie(), b.cookie());
        drop((a, b));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_entry_is_as_libxau_writes_one() {
        let bytes = entry(12, &[0xab; 16]);
        let mut expected = vec![0xff, 0xff, 0, 0, 0, 2, b'1', b'2', 0, 18];
        expected.extend(COOKIE_NAME);
        expected.extend([0, 16]);
        expected.extend([0xab; 16]);
        assert_eq!(bytes, expected);
    }
}
