//! An Xwayland that hangs mustn't take the session with it. While Smithay's
//! window manager (and `x11_focus.rs`) handles what an X11 app asked for, a
//! window opening or a new title, it waits on the event loop for X's answers,
//! with no limit: an Xwayland that hangs without dying just then (its own bug,
//! the GPU driver's) froze Pila for good, the keyboard and VT switches
//! included.
//!
//! A thread watches the event loop while Xwayland runs. One iteration taking
//! `STUCK_FOR`, it asks Xwayland for an answer on a connection of its own
//! (`OwnClient::answers`): without one within `ANSWER_WITHIN`, and the loop
//! still in that iteration, it kills Xwayland. What waits for it then fails,
//! and Pila goes on as after any crash of it (`Pila::xwayland_gone`): the X11
//! apps are gone, the next one starts it again. With an answer it's something
//! else that takes long, and Xwayland is left alone; so is one that hangs with
//! nothing waiting for it, which may still come back.
//!
//! calloop tells `Watchdog` as each iteration starts and ends. The thread
//! sleeps for as long as the loop does, and wakes once in `STUCK_FOR` at most
//! while it works: no timer runs when idle.

use std::{
    os::fd::{AsRawFd, OwnedFd},
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

use smithay::reexports::calloop::{
    self, EventIterator, EventSource, Poll, PostAction, Readiness, Token, TokenFactory,
};
use tracing::warn;

use crate::{sync::Locked, xauth::OwnClient};

/// How long an iteration of the event loop may take before Xwayland is
/// suspected. Long enough for a busy X server: ending it ends its apps.
const STUCK_FOR: Duration = Duration::from_secs(5);
/// How long Xwayland then has to answer.
const ANSWER_WITHIN: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Loop {
    /// When the iteration the event loop is in started; `None` while it
    /// waits for events.
    working_since: Option<Instant>,
    /// The thread waits to be told of the next iteration.
    asleep: bool,
    /// Xwayland is gone: the thread ends.
    over: bool,
}

#[derive(Default)]
struct Shared {
    event_loop: Mutex<Loop>,
    changed: Condvar,
}

/// The event loop's side: an event source with no events, for calloop to
/// tell of each iteration. Dropped, it ends the thread.
pub struct Watchdog(Arc<Shared>);

impl Watchdog {
    /// Watch the event loop, in an iteration now, for waiting on the
    /// Xwayland `process` is (a pidfd).
    pub fn start(process: OwnedFd, own_client: OwnClient) -> std::io::Result<Self> {
        Self::watch(
            STUCK_FOR,
            move || own_client.answers(ANSWER_WITHIN),
            move || kill(&process),
        )
    }

    fn watch(
        stuck_for: Duration,
        answers: impl Fn() -> bool + Send + 'static,
        kill: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared::default());
        shared.event_loop.locked().working_since = Some(Instant::now());
        let watched = shared.clone();
        std::thread::Builder::new()
            .name("pila-x11-watchdog".into())
            .spawn(move || {
                if watched.wait_until_stuck(stuck_for, answers) {
                    kill();
                }
            })?;
        Ok(Self(shared))
    }

    fn iteration_starts(&self) {
        let mut event_loop = self.0.event_loop.locked();
        event_loop.working_since = Some(Instant::now());
        if std::mem::take(&mut event_loop.asleep) {
            self.0.changed.notify_one();
        }
    }

    fn iteration_ends(&self) {
        self.0.event_loop.locked().working_since = None;
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.0.event_loop.locked().over = true;
        self.0.changed.notify_one();
    }
}

impl Shared {
    /// Wait until the event loop is stuck in an iteration with Xwayland not
    /// answering; `false` once there's no Xwayland to watch.
    fn wait_until_stuck(&self, stuck_for: Duration, answers: impl Fn() -> bool) -> bool {
        let mut event_loop = self.event_loop.locked();
        while !event_loop.over {
            let Some(since) = event_loop.working_since else {
                event_loop.asleep = true;
                event_loop = self
                    .changed
                    .wait(event_loop)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let mut wait = stuck_for.saturating_sub(since.elapsed());
            if wait.is_zero() {
                drop(event_loop);
                let answered = answers();
                event_loop = self.event_loop.locked();
                if !answered && !event_loop.over && event_loop.working_since == Some(since) {
                    return true;
                }
                // Something else takes long, or it's over: look again later.
                wait = stuck_for;
            }
            if !event_loop.over {
                event_loop = self
                    .changed
                    .wait_timeout(event_loop, wait)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
        false
    }
}

/// End the Xwayland `process` is: SIGKILL, as one that hangs takes no other.
fn kill(process: &OwnedFd) {
    warn!("Xwayland hangs with Pila waiting for it: ending it, and its X11 apps");
    // SAFETY: a signal to the process of a pidfd of ours; no siginfo.
    let sent = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            process.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if sent != 0 {
        warn!(err = %std::io::Error::last_os_error(), "can't end Xwayland");
    }
}

impl EventSource for Watchdog {
    type Event = ();
    type Metadata = ();
    type Ret = ();
    type Error = std::io::Error;

    const NEEDS_EXTRA_LIFECYCLE_EVENTS: bool = true;

    fn process_events<F>(&mut self, _: Readiness, _: Token, _: F) -> std::io::Result<PostAction>
    where
        F: FnMut((), &mut ()),
    {
        Ok(PostAction::Continue)
    }

    fn register(&mut self, _: &mut Poll, _: &mut TokenFactory) -> calloop::Result<()> {
        Ok(())
    }

    fn reregister(&mut self, _: &mut Poll, _: &mut TokenFactory) -> calloop::Result<()> {
        Ok(())
    }

    fn unregister(&mut self, _: &mut Poll) -> calloop::Result<()> {
        Ok(())
    }

    fn before_sleep(&mut self) -> calloop::Result<Option<(Readiness, Token)>> {
        self.iteration_ends();
        Ok(None)
    }

    fn before_handle_events(&mut self, _: EventIterator<'_>) {
        self.iteration_starts();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};

    const STUCK: Duration = Duration::from_millis(50);
    const LONG: Duration = Duration::from_millis(400);

    /// A watchdog in an iteration, Xwayland answering as `answers`, and what
    /// hears of its kill (disconnected: its thread ended without).
    fn watchdog(answers: impl Fn() -> bool + Send + 'static) -> (Watchdog, Receiver<()>) {
        let (killed, kills) = channel();
        let watchdog = Watchdog::watch(STUCK, answers, move || killed.send(()).unwrap()).unwrap();
        (watchdog, kills)
    }

    #[test]
    fn an_xwayland_that_hangs_the_event_loop_is_killed() {
        let (watchdog, kills) = watchdog(|| false);
        assert_eq!(kills.recv_timeout(Duration::from_secs(10)), Ok(()));
        drop(watchdog);
    }

    #[test]
    fn it_is_killed_too_after_the_loop_was_idle() {
        let (watchdog, kills) = watchdog(|| false);
        watchdog.iteration_ends();
        assert_eq!(kills.recv_timeout(LONG), Err(RecvTimeoutError::Timeout));
        watchdog.iteration_starts();
        assert_eq!(kills.recv_timeout(Duration::from_secs(10)), Ok(()));
    }

    #[test]
    fn an_xwayland_that_answers_isnt_killed_however_long_the_loop_takes() {
        let (_watchdog, kills) = watchdog(|| true);
        assert_eq!(kills.recv_timeout(LONG), Err(RecvTimeoutError::Timeout));
    }

    #[test]
    fn an_xwayland_isnt_killed_once_the_loop_goes_on() {
        // The loop goes on while Xwayland is asked.
        let (asked, asks) = channel();
        let (go_on, gone_on) = channel::<()>();
        let (watchdog, kills) = watchdog(move || {
            asked.send(()).unwrap();
            let _ = gone_on.recv();
            false
        });
        asks.recv().unwrap();
        watchdog.iteration_ends();
        go_on.send(()).unwrap();
        assert_eq!(kills.recv_timeout(LONG), Err(RecvTimeoutError::Timeout));
    }

    #[test]
    fn the_thread_ends_with_xwayland() {
        for idle in [false, true] {
            let (watchdog, kills) = watchdog(|| true);
            if idle {
                watchdog.iteration_ends();
            }
            drop(watchdog);
            assert_eq!(
                kills.recv_timeout(Duration::from_secs(10)),
                Err(RecvTimeoutError::Disconnected)
            );
        }
    }
}
