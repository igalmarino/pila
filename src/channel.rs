//! A channel whose receiving end is an event-loop source, as calloop's
//! (`calloop::channel`), but made without panicking: calloop's `channel`
//! expects the eventfd that wakes the loop, and out of file descriptors (a
//! client holding many, the limit reached) that ended the session at the
//! first capture or tray icon. `channel` here gives the error instead, for
//! its caller to do without (clippy turns calloop's away: `clippy.toml`).

use std::{io, sync::mpsc};

use smithay::reexports::calloop::{
    ping::{make_ping, Ping, PingError, PingSource},
    EventSource, Poll, PostAction, Readiness, Token, TokenFactory,
};

pub use smithay::reexports::calloop::channel::Event;

/// At most this many messages a dispatch, then the loop's other sources
/// get their turn (calloop's own limit).
const MAX_EVENTS_CHECK: usize = 1024;

/// A channel: what threads send on the `Sender` comes out of the `Channel`
/// inserted in the event loop, one `Event::Msg` each, then `Event::Closed`
/// once every sender is gone. Fails only when its eventfd can't be made.
pub fn channel<T>() -> io::Result<(Sender<T>, Channel<T>)> {
    let (sender, receiver) = mpsc::channel();
    let (ping, source) = make_ping()?;
    Ok((
        Sender {
            sender,
            ping: PingOnDrop(ping.clone()),
        },
        Channel {
            receiver,
            ping,
            source,
        },
    ))
}

/// Wakes the channel's source when the last sender goes, so it sees the
/// channel closed.
#[derive(Debug)]
struct PingOnDrop(Ping);

impl Drop for PingOnDrop {
    fn drop(&mut self) {
        self.0.ping();
    }
}

/// The sending end, for any thread (if `T` is `Send`).
#[derive(Debug)]
pub struct Sender<T> {
    sender: mpsc::Sender<T>,
    // Dropped after `sender`: the source is woken once it's disconnected.
    ping: PingOnDrop,
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            ping: PingOnDrop(self.ping.0.clone()),
        }
    }
}

impl<T> Sender<T> {
    /// Send `message`; it comes back if the channel's source is gone.
    pub fn send(&self, message: T) -> Result<(), mpsc::SendError<T>> {
        self.sender.send(message)?;
        self.ping.0.ping();
        Ok(())
    }
}

/// The receiving end, an event source.
#[derive(Debug)]
pub struct Channel<T> {
    receiver: mpsc::Receiver<T>,
    ping: Ping,
    source: PingSource,
}

impl<T> EventSource for Channel<T> {
    type Event = Event<T>;
    type Metadata = ();
    type Ret = ();
    type Error = PingError;

    fn process_events<C>(
        &mut self,
        readiness: Readiness,
        token: Token,
        mut callback: C,
    ) -> Result<PostAction, Self::Error>
    where
        C: FnMut(Self::Event, &mut Self::Metadata) -> Self::Ret,
    {
        let receiver = &self.receiver;
        let mut emptied = false;
        let mut disconnected = false;
        let action = self
            .source
            .process_events(readiness, token, |(), &mut ()| {
                for _ in 0..MAX_EVENTS_CHECK {
                    match receiver.try_recv() {
                        Ok(message) => callback(Event::Msg(message), &mut ()),
                        Err(mpsc::TryRecvError::Empty) => {
                            emptied = true;
                            break;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            callback(Event::Closed, &mut ());
                            disconnected = true;
                            break;
                        }
                    }
                }
            })?;
        if disconnected {
            Ok(PostAction::Remove)
        } else if emptied {
            Ok(action)
        } else {
            // More than a dispatch takes: woken again for the rest.
            self.ping.ping();
            Ok(PostAction::Continue)
        }
    }

    fn register(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> smithay::reexports::calloop::Result<()> {
        self.source.register(poll, token_factory)
    }

    fn reregister(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> smithay::reexports::calloop::Result<()> {
        self.source.reregister(poll, token_factory)
    }

    fn unregister(&mut self, poll: &mut Poll) -> smithay::reexports::calloop::Result<()> {
        self.source.unregister(poll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::calloop::EventLoop;

    #[test]
    fn messages_come_out_in_order_then_closed() {
        let mut event_loop: EventLoop<Vec<Option<u32>>> = EventLoop::try_new().unwrap();
        let (sender, channel) = channel().unwrap();
        event_loop
            .handle()
            .insert_source(channel, |event, _, seen| {
                seen.push(match event {
                    Event::Msg(n) => Some(n),
                    Event::Closed => None,
                })
            })
            .unwrap();
        let thread = std::thread::spawn(move || {
            for n in 0..3 {
                sender.send(n).unwrap();
            }
        });
        thread.join().unwrap();
        let mut seen = Vec::new();
        while seen.last() != Some(&None) {
            event_loop
                .dispatch(Some(std::time::Duration::from_secs(5)), &mut seen)
                .unwrap();
        }
        assert_eq!(seen, [Some(0), Some(1), Some(2), None]);
    }

    #[test]
    fn more_than_a_dispatch_takes_comes_out_at_the_next() {
        let mut event_loop: EventLoop<usize> = EventLoop::try_new().unwrap();
        let (sender, channel) = channel().unwrap();
        event_loop
            .handle()
            .insert_source(channel, |event, _, count| {
                if let Event::Msg(()) = event {
                    *count += 1;
                }
            })
            .unwrap();
        for _ in 0..MAX_EVENTS_CHECK + 10 {
            sender.send(()).unwrap();
        }
        let mut count = 0;
        event_loop
            .dispatch(Some(std::time::Duration::ZERO), &mut count)
            .unwrap();
        assert_eq!(count, MAX_EVENTS_CHECK);
        event_loop
            .dispatch(Some(std::time::Duration::ZERO), &mut count)
            .unwrap();
        assert_eq!(count, MAX_EVENTS_CHECK + 10);
    }

    #[test]
    fn a_send_after_the_channel_is_gone_gives_the_message_back() {
        let (sender, channel) = channel::<u32>().unwrap();
        drop(channel);
        assert_eq!(sender.send(7).unwrap_err().0, 7);
    }
}
