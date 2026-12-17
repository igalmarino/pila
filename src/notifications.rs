//! Desktop notifications from Pila (an invalid config, a program that isn't
//! installed): sent over D-Bus to the notification daemon (mako, dunst, a
//! shell's own), `org.freedesktop.Notifications.Notify`, so no notify-send.
//!
//! The event loop never waits for the bus: `Notifier::send` hands the
//! notification to a thread of its own, started with the first one, which
//! connects to the session bus Pila's programs get (`[environment]`'s
//! `DBUS_SESSION_BUS_ADDRESS`, else Pila's own) and keeps the connection.
//! Without a bus or a daemon they don't show; the log says why, once, and the
//! next notification tries again (a daemon started later, by `autostart`, or
//! by the bus when the first one asks for it).
//!
//! A notification sent with a `Replace` key takes the place of the last one
//! sent with that key, if the daemon still shows it (`replaces_id`): the
//! config's reloads, one at each save of a settings app, stay one on screen.

use std::{collections::HashMap, sync::mpsc};

use tracing::warn;
use zbus::{Connection, Variant};

/// A notification to send, with the bus to send it on.
struct Notification {
    bus: Option<String>,
    summary: String,
    body: String,
    milliseconds: u32,
    replace: Option<Replace>,
}

/// Notifications that replace the last one of their kind on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Replace {
    /// The config read again, whether it went well or not.
    ConfigReload,
}

/// The way to the notifications' thread, started with the first one.
#[derive(Default)]
pub struct Notifier {
    sender: Option<mpsc::Sender<Notification>>,
}

impl Notifier {
    /// Send a notification on the session bus at `bus` (`None`: there's
    /// none), shown for `milliseconds`, in place of the last one sent with
    /// the same `replace`; it doesn't wait.
    pub fn send(
        &mut self,
        bus: Option<String>,
        summary: &str,
        body: &str,
        milliseconds: u32,
        replace: Option<Replace>,
    ) {
        let notification = Notification {
            bus,
            summary: summary.to_string(),
            body: body.to_string(),
            milliseconds,
            replace,
        };
        let notification = match &self.sender {
            Some(sender) => match sender.send(notification) {
                Ok(()) => return,
                // The thread is gone (it can't panic, but if it did): a new one.
                Err(mpsc::SendError(notification)) => notification,
            },
            None => notification,
        };
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("notifications".into())
            .spawn(move || run(receiver));
        if let Err(err) = spawned {
            warn!(?err, "can't start the notifications' thread");
            return;
        }
        // The receiver is alive: the thread just took it.
        let _ = sender.send(notification);
        self.sender = Some(sender);
    }
}

/// The notifications' thread: each one sent as it comes, on the bus it names.
fn run(receiver: mpsc::Receiver<Notification>) {
    let mut connection: Option<(String, Connection)> = None;
    // The daemon's id of the last notification sent with each key, on
    // `connection`'s bus.
    let mut shown: HashMap<Replace, u32> = HashMap::new();
    let mut warned = false;
    for notification in receiver {
        let result = match &notification.bus {
            None => Err("no D-Bus session bus".to_string()),
            Some(bus) => {
                let mut refused = None;
                if connection
                    .as_ref()
                    .is_none_or(|(address, _)| address != bus)
                {
                    connection = connect(bus)
                        .map(|c| (bus.clone(), c))
                        .map_err(|err| refused = Some(err))
                        .ok();
                    shown.clear();
                }
                match &connection {
                    None => Err(format!(
                        "can't connect to the session bus at {bus}: {}",
                        refused.map(|err| err.to_string()).unwrap_or_default()
                    )),
                    Some((_, bus)) => {
                        let replaces = notification.replace.and_then(|r| shown.get(&r).copied());
                        notify(bus, &notification, replaces.unwrap_or(0)).map(|id| {
                            if let Some(replace) = notification.replace {
                                shown.insert(replace, id);
                            }
                        })
                    }
                }
            }
        };
        if let Err(err) = result {
            // Connect again next time: the bus may have been restarted.
            connection = None;
            shown.clear();
            if !warned {
                warned = true;
                warn!(
                    err,
                    "no desktop notifications: none shows without a notification daemon \
                     (such as mako) on the session bus"
                );
            }
        }
    }
}

fn connect(address: &str) -> zbus::Result<Connection> {
    zbus::block_on(crate::session_bus::builder(address).build())
}

/// `Notify`, as notify-send calls it: app name `pila`, no icon or actions,
/// in place of `replaces` (0: none); the daemon's id for it.
fn notify(bus: &Connection, notification: &Notification, replaces: u32) -> Result<u32, String> {
    let hints: HashMap<&str, Variant<'_>> = HashMap::new();
    let timeout = i32::try_from(notification.milliseconds).unwrap_or(i32::MAX);
    zbus::block_on(bus.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &(
            "pila",
            replaces,
            "",
            notification.summary.as_str(),
            notification.body.as_str(),
            Vec::<&str>::new(),
            hints,
            timeout,
        ),
    ))
    .and_then(|reply| reply.body().deserialize::<u32>())
    .map_err(|err| err.to_string())
}
