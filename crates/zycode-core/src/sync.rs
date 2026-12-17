//! Locks that stay usable after a panic.
//!
//! `zypi` runs pi-rust in its own process with `panic = "unwind"`, and the agent catches a panic
//! of one call or one turn ([`crate::panic_scope`]). A `std::sync::Mutex` that a thread held when
//! it panicked is poisoned: `lock().unwrap()` then panics on every later call, so one caught panic
//! would fail every later call of every session until `zypi` restarts. The agent's locks guard
//! state that each holder leaves whole between its statements (maps, counters, buffers), so the
//! agent takes the guard of a poisoned lock and goes on.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// [`Mutex::lock`] that gives the guard also when the lock is poisoned.
pub trait LockExt<T: ?Sized> {
    /// Lock the mutex. A poisoned mutex (a holder panicked) is locked as if it were not.
    fn lock_ignore_poison(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> LockExt<T> for Mutex<T> {
    fn lock_ignore_poison(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poisoned_mutex_still_locks() {
        let mutex = std::sync::Arc::new(Mutex::new(1));
        let held = mutex.clone();
        let _ = std::thread::spawn(move || {
            let mut guard = held.lock_ignore_poison();
            *guard = 2;
            panic!("a holder panics");
        })
        .join();
        assert!(mutex.is_poisoned());
        *mutex.lock_ignore_poison() += 1;
        assert_eq!(*mutex.lock_ignore_poison(), 3);
    }
}
