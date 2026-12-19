//! Whatever keeps programs running for one person on this system: systemd, or launchd on a
//! Mac. Each is asked through its own commands, and they look the same from here.

use std::io;
use std::path::Path;

use crate::commands::Ended;

#[cfg(target_os = "macos")]
use crate::launchd as system;
#[cfg(not(target_os = "macos"))]
use crate::systemd as system;

pub use system::{NAME, User, has_screen, lingers, set_linger};

/// What of it there is for this person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Manager<U = User> {
    /// Looks after this person's programs.
    Here(U),
    /// Runs, but has nothing running for this person: they never logged in, as with
    /// `su` or `docker exec`, or on a Mac not at its screen.
    NotForThisUser,
    /// The system was started without it, as in most containers.
    None,
}

impl Manager {
    pub fn find() -> Self {
        system::find()
    }
}

/// How it sees a service.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Service {
    /// Its file was found and can be used.
    pub is_loaded: bool,
    pub is_running: bool,
    /// Starts when the person logs in, or with the machine if they linger.
    pub is_enabled: bool,
    pub process: Option<u32>,
    /// How the last run ended, if not well: `exit-code`, `signal`, `oom-kill`…
    pub trouble: Option<String>,
    /// The code that the last run ended with, if it ended by itself.
    pub ended_with: Option<i32>,
    /// It failed, and is not started again by itself. launchd never gives up.
    pub is_given_up: bool,
    pub restarts: u32,
    /// Its file changed since it was read. launchd does not say, so there the old one is let
    /// go first ([`User::let_go`]).
    pub needs_reload: bool,
}

/// What a command says about it when it could not.
pub(crate) fn said(ended: io::Result<Ended>) -> Result<Ended, String> {
    let ended = ended.map_err(|error| error.to_string())?;
    if ended.is_good() {
        return Ok(ended);
    }
    let first = ended.err.lines().next().unwrap_or("it gave no reason");
    Err(first.trim().trim_end_matches('.').to_owned())
}

/// One file can have two names: through a link, as where somebody keeps their settings in a
/// repository.
pub(crate) fn is_same(one: &Path, other: &Path) -> bool {
    let real = || Some(one.canonicalize().ok()? == other.canonicalize().ok()?);
    one == other || real().unwrap_or(false)
}
