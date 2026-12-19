//! Hearing from the system that files changed, so that nobody has to keep looking.
//!
//! The plain interface of each system, and not the `notify` crate: all that is needed
//! is which paths changed, and what matters is in the parts it hides. How long the
//! system may join changes together, what happens when no more folders may be
//! watched, and on which drives there would be silence.

#[cfg(target_os = "linux")]
mod inotify;
#[cfg(target_os = "linux")]
use inotify::watch;

#[cfg(target_os = "macos")]
mod fsevents;
#[cfg(target_os = "macos")]
use fsevents::watch;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use pacer_ports::{OnChange, PlatformError, WatchGuard, Watcher};

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemWatcher;

impl Watcher for SystemWatcher {
    fn watch(&self, roots: &[PathBuf], changed: OnChange) -> Result<WatchGuard, PlatformError> {
        watch(roots, changed)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn watch(_: &[PathBuf], _: OnChange) -> Result<WatchGuard, PlatformError> {
    Err(PlatformError::Unavailable("not built for this system"))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
const OTHER_COMPUTERS: PlatformError =
    PlatformError::Unavailable("the folder is on a drive that does not say what changes on it");

#[cfg(unix)]
fn failed(what: &'static str) -> PlatformError {
    PlatformError::Failed {
        what,
        code: std::io::Error::last_os_error().raw_os_error(),
    }
}
