//! Taking connections on a listening socket (Wayland's, a sandbox's, the
//! IPC's) when Pila is out of file descriptors.
//!
//! `accept` then fails and leaves the connection pending, so a level-triggered
//! source wakes for it again at once, forever. A spare descriptor, kept open
//! for this alone, is given up to take that connection and close it (the
//! client is turned away), then taken again: the socket goes quiet with no
//! timer. Failures are logged on the 1st, 2nd, 4th, ... time.
//!
//! `Spare` is for a socket Pila accepts on itself, `SparedSource` for one a
//! source of Smithay's does.

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;

use smithay::reexports::calloop::{
    self, EventSource, Poll, PostAction, Readiness, Token, TokenFactory,
};
use tracing::warn;

pub struct Spare {
    fd: Option<OwnedFd>,
    /// Connections turned away so far, for the log.
    refused: u64,
    /// What the socket is for, in the log: "a Wayland client".
    what: &'static str,
}

impl Spare {
    pub fn new(what: &'static str) -> Self {
        Self {
            fd: open_spare().ok(),
            refused: 0,
            what,
        }
    }

    /// After `accept` failed with `err`: whether the accept loop goes on.
    /// Out of descriptors, the spare one is given up to call `accept` once
    /// more (`Ok(true)` if it took a connection, which is then closed), and
    /// opened again. Linux fails `accept` that way before it looks for a
    /// connection, so there may be none: then the loop ends.
    pub fn failed(
        &mut self,
        err: &std::io::Error,
        accept: impl FnOnce() -> std::io::Result<bool>,
    ) -> bool {
        let out_of_fds = matches!(err.raw_os_error(), Some(libc::EMFILE) | Some(libc::ENFILE));
        if !out_of_fds {
            // A connection that went away before it was taken: the next.
            if err.kind() == std::io::ErrorKind::ConnectionAborted {
                return true;
            }
            warn!(%err, what = self.what, "accept failed");
            return false;
        }
        // Without a spare (it couldn't be opened), a connection stays
        // pending; nothing more can be done without descriptors.
        let Some(spare) = self.fd.take() else {
            self.fd = open_spare().ok();
            self.turned_away(err);
            return false;
        };
        drop(spare);
        let taken = accept();
        self.fd = open_spare().ok();
        match taken {
            Ok(true) => {
                self.turned_away(err);
                true
            }
            Ok(false) => false,
            Err(err) => {
                if err.kind() != std::io::ErrorKind::WouldBlock {
                    warn!(%err, what = self.what, "accept failed");
                }
                false
            }
        }
    }

    /// A connection closed for lack of descriptors: logged on the 1st, 2nd,
    /// 4th, ... time. Also for one taken whose setup then ran out of them.
    pub fn turned_away(&mut self, err: &std::io::Error) {
        self.refused += 1;
        if self.refused.is_power_of_two() {
            warn!(
                %err,
                refused = self.refused,
                "out of file descriptors: {} was turned away", self.what
            );
        }
    }
}

/// `source`, which accepts connections itself and tries again at once when it
/// can't (Smithay's for a sandbox's socket), with a `Spare` given up while it
/// does: it then always has a descriptor to accept with, and gets to the end
/// of the connections pending.
pub struct SparedSource<S> {
    source: S,
    spare: Spare,
}

impl<S> SparedSource<S> {
    pub fn new(source: S, what: &'static str) -> Self {
        Self {
            source,
            spare: Spare::new(what),
        }
    }
}

impl<S> EventSource for SparedSource<S>
where
    S: EventSource<Event = UnixStream, Metadata = (), Ret = ()>,
{
    type Event = UnixStream;
    type Metadata = ();
    type Ret = ();
    type Error = S::Error;

    fn process_events<F>(
        &mut self,
        readiness: Readiness,
        token: Token,
        mut callback: F,
    ) -> Result<PostAction, Self::Error>
    where
        F: FnMut(UnixStream, &mut ()),
    {
        let Self { source, spare } = self;
        spare.fd = None;
        let action = source.process_events(readiness, token, |stream, ()| {
            // The connection may have taken the spare's place: it's kept only
            // if there's another left, held meanwhile, to accept the next.
            match open_spare() {
                Ok(_held) => callback(stream, &mut ()),
                Err(err) => spare.turned_away(&err),
            }
        });
        spare.fd = open_spare().ok();
        action
    }

    fn register(&mut self, poll: &mut Poll, tokens: &mut TokenFactory) -> calloop::Result<()> {
        self.source.register(poll, tokens)
    }

    fn reregister(&mut self, poll: &mut Poll, tokens: &mut TokenFactory) -> calloop::Result<()> {
        self.source.reregister(poll, tokens)
    }

    fn unregister(&mut self, poll: &mut Poll) -> calloop::Result<()> {
        self.source.unregister(poll)
    }
}

fn open_spare() -> std::io::Result<OwnedFd> {
    std::fs::File::open("/dev/null").map(OwnedFd::from)
}
