//! Locks that can't panic. A mutex is poisoned only when a thread panicked
//! holding it. Pila's are shared with its threads too (fonts, screenshots,
//! the portal's): one that panicked has been logged by the panic hook, and
//! its lock is taken anyway (`PoisonError::into_inner`), logged once, so the
//! session goes on with what the thread left rather than ending on a
//! `lock().unwrap()`.

use std::sync::{Mutex, MutexGuard, PoisonError};

pub trait Locked<T> {
    /// `lock`, taking the value even from a poisoned mutex.
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T> Locked<T> for Mutex<T> {
    #[track_caller]
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|poisoned: PoisonError<_>| {
            tracing::error!(
                at = %std::panic::Location::caller(),
                "a lock whose thread panicked: taken as it was left"
            );
            // Logged once: the next lock is a plain one.
            self.clear_poison();
            poisoned.into_inner()
        })
    }
}
