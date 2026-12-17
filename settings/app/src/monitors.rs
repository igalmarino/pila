//! The monitors connected, as Pila tells of them (`outputs::watch`, on a
//! thread for the app's life from the first time a page asks): the Displays
//! page shows them, the Rules page offers their names.

use std::{cell::RefCell, rc::Rc};

use gtk::glib;
use pila_settings_model::outputs::{self, Head};

/// What `outputs::watch` said last: nothing yet, the monitors, or why
/// there are none.
pub type Seen = Option<Result<Vec<Head>, String>>;

struct Monitors {
    seen: RefCell<Seen>,
    /// Told after each change; a listener returning false is dropped.
    listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
}

thread_local! {
    static MONITORS: Rc<Monitors> = Monitors::start();
}

impl Monitors {
    fn start() -> Rc<Monitors> {
        let monitors = Rc::new(Monitors {
            seen: RefCell::new(None),
            listeners: RefCell::new(Vec::new()),
        });
        let (send, receive) = async_channel::unbounded::<Result<Vec<Head>, String>>();
        std::thread::spawn(move || {
            let result = outputs::watch(None, |heads| send.send_blocking(Ok(heads)).is_ok());
            if let Err(err) = result {
                let _ = send.send_blocking(Err(err));
            }
        });
        let weak = Rc::downgrade(&monitors);
        glib::spawn_future_local(async move {
            while let Ok(seen) = receive.recv().await {
                let Some(monitors) = weak.upgrade() else {
                    return;
                };
                *monitors.seen.borrow_mut() = Some(seen);
                monitors
                    .listeners
                    .borrow_mut()
                    .retain(|listener| listener());
            }
        });
        monitors
    }
}

/// Call `listener` after each change, until it returns false.
pub fn listen(listener: impl Fn() -> bool + 'static) {
    MONITORS.with(|m| m.listeners.borrow_mut().push(Box::new(listener)));
}

pub fn seen() -> Seen {
    MONITORS.with(|m| m.seen.borrow().clone())
}

pub fn heads() -> Vec<Head> {
    seen().and_then(Result::ok).unwrap_or_default()
}

/// The monitors connected, as a rule names one (by make, model and
/// serial where there's a serial, else by connector), and what to call
/// them. None until Pila has told of them.
pub fn names() -> Vec<(String, String)> {
    heads()
        .into_iter()
        .map(|h| {
            let label = if h.description.is_empty() {
                h.monitor.connector.clone()
            } else {
                h.description.clone()
            };
            (h.monitor.section_name(), label)
        })
        .collect()
}
