//! What the operating system does for Pacer. One module for each thing, behind
//! the interface `pacer-ports` has for it; nothing else in Pacer starts a
//! process or asks for the time.

#[cfg(unix)]
pub mod background;
pub mod blas;
mod clock;
pub mod commands;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod copies;
#[cfg(unix)]
pub mod files;
pub mod git;
mod host;
#[cfg(unix)]
pub mod keychain;
#[cfg(unix)]
pub mod launchd;
mod locations;
pub mod memory;
mod notices;
pub mod process;
mod programs;
#[cfg(unix)]
pub mod services;
pub mod signals;
#[cfg(unix)]
pub mod systemd;
mod watch;
mod zone;

pub use clock::SystemClock;
pub use host::ThisHost;
pub use locations::{Locations, SETTINGS_FILE, Unclear};
pub use notices::{SystemNotifier, hear_presses_during, open_app};
pub use programs::{ask, version_of};
pub use watch::SystemWatcher;
pub use zone::local_zone;
