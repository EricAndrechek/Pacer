//! In-memory versions of every interface, and [`conformance`], the tests each
//! store must pass. For tests only: turn on the `testing` feature in
//! `[dev-dependencies]`.

mod answers;
pub mod conformance;
mod fakes;
mod generate;
mod memory;

pub use fakes::{
    Asked, FlatRules, ListSource, ManualClock, ManualWatcher, MemoryCredentials, MemoryKeychain,
    MemoryVault, RecordingNotifier, SetForecasts, SetSpend,
};
pub use generate::request;
pub use memory::MemoryStore;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// A test that failed while holding a lock has already reported why.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
