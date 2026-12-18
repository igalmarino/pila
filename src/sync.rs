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

#[cfg(test)]
mod tests {
    use super::*;

    /// A lock whose thread panicked holding it is taken with what the thread
    /// left, and is a plain lock again afterwards: the session goes on.
    #[test]
    fn a_lock_whose_thread_panicked_is_taken_as_it_was_left() {
        let mutex = std::sync::Arc::new(Mutex::new(1));
        let held = mutex.clone();
        let panicked = std::thread::spawn(move || {
            let mut value = held.locked();
            *value = 2;
            panic!("a thread panicking with the lock");
        })
        .join();
        assert!(panicked.is_err());
        assert!(mutex.is_poisoned());
        assert_eq!(*mutex.locked(), 2);
        assert!(!mutex.is_poisoned(), "logged once");
    }
}
