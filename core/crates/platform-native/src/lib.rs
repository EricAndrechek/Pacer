//! What the operating system does for Pacer. One module for each thing, behind
//! the interface `pacer-ports` has for it; nothing else in Pacer starts a
//! process or asks for the time.

mod clock;
pub mod git;
mod host;
mod locations;
pub mod signals;
mod watch;
mod zone;

pub use clock::SystemClock;
pub use host::ThisHost;
pub use locations::Locations;
pub use watch::SystemWatcher;
pub use zone::local_zone;
