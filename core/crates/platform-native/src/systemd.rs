//! The service manager of most Linux systems, asked through its own commands. Nothing
//! here needs more rights than the person has.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use crate::files::user;
use crate::commands::{Ended, run};

/// Enough for a start or a stop on a machine that is busy. systemd ends a service that
/// does not stop on its own well within it.
const LIMIT: Duration = Duration::from_secs(30);

/// What of systemd there is for this person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Systemd {
    /// Looks after this person's programs.
    Here(User),
    /// Runs, but has nothing running for this person: they never logged in, as with
    /// `su` or `docker exec`.
    NotForThisUser,
    /// The system was started without it, as in most containers.
    None,
}

/// systemd's part for one person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// Where it listens. The shell may not say, and `systemctl` would not find it.
    runtime: PathBuf,
}

/// How systemd sees a service.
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
    pub restarts: u32,
    /// Its file changed since systemd read it.
    pub needs_reload: bool,
}

impl Systemd {
    pub fn find() -> Self {
        // As systemd itself says to find out (`sd_booted`).
        if !Path::new("/run/systemd/system").is_dir() {
            return Self::None;
        }
        let named = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let usual = PathBuf::from(format!("/run/user/{}", user()));
        let mut places = named.into_iter().chain([usual]);
        let answers = |runtime: &PathBuf| {
            let socket = runtime.join("systemd/private");
            UnixStream::connect(socket).is_ok()
        };
        match places.find(answers) {
            Some(runtime) => Self::Here(User { runtime }),
            None => Self::NotForThisUser,
        }
    }
}

impl User {
    fn ask(&self, words: &[&str]) -> io::Result<Ended> {
        let words: Vec<&OsStr> = ["--user"]
            .iter()
            .chain(words)
            .map(|word| OsStr::new(*word))
            .collect();
        let runtime = [("XDG_RUNTIME_DIR", self.runtime.as_os_str())];
        run("systemctl".as_ref(), &words, &runtime, LIMIT)
    }

    /// Does something, and what systemd says about it if it cannot.
    fn tell(&self, words: &[&str]) -> Result<(), String> {
        let ended = self.ask(words).map_err(|error| error.to_string())?;
        if ended.is_good() {
            return Ok(());
        }
        let first = ended.err.lines().next().unwrap_or("systemctl failed");
        Err(first.trim().to_owned())
    }

    /// Reads the files again, starts the service now and at every login.
    pub fn enable(&self, name: &str) -> Result<(), String> {
        self.tell(&["daemon-reload"])?;
        self.tell(&["enable", "--quiet", name])?;
        // Not `start`: one that runs already has the old file.
        self.tell(&["restart", name])
    }

    pub fn disable(&self, name: &str) -> Result<(), String> {
        self.tell(&["disable", "--quiet", "--now", name])?;
        // It would be listed as failed, though nobody can do anything about it.
        let _ = self.tell(&["reset-failed", name]);
        Ok(())
    }

    /// After a unit's file came, went or changed.
    pub fn reload(&self) -> Result<(), String> {
        self.tell(&["daemon-reload"])
    }

    pub fn service(&self, name: &str) -> io::Result<Service> {
        let asked = "--property=LoadState,ActiveState,UnitFileState,MainPID,Result,NRestarts,\
                     NeedDaemonReload";
        Ok(service(&self.ask(&["show", asked, name])?.out))
    }

    /// Whether this person's services run while they are not logged in.
    pub fn lingers(&self) -> bool {
        let id = user().to_string();
        let words = ["show-user", &id, "--property=Linger", "--value"].map(OsStr::new);
        let asked = run("loginctl".as_ref(), &words, &[], LIMIT);
        asked.is_ok_and(|ended| ended.out.trim() == "yes")
    }

    pub fn set_linger(&self, on: bool) -> Result<(), String> {
        let word = if on {
            "enable-linger"
        } else {
            "disable-linger"
        };
        // Never ask for a password in the middle of it.
        let words = ["--no-ask-password", word].map(OsStr::new);
        let ended = run("loginctl".as_ref(), &words, &[], LIMIT);
        let ended = ended.map_err(|error| error.to_string())?;
        if ended.is_good() {
            return Ok(());
        }
        let first = ended.err.lines().next().unwrap_or("loginctl failed");
        Err(first.trim().to_owned())
    }

    /// Somebody logs in at a screen of this machine, so services start and end with
    /// that. Everywhere else they would end with the last terminal.
    pub fn has_screen(&self) -> bool {
        let words = ["is-active", "--quiet", "display-manager.service"].map(OsStr::new);
        let manager = run("systemctl".as_ref(), &words, &[], LIMIT);
        manager.is_ok_and(|ended| ended.is_good())
            || ["WAYLAND_DISPLAY", "DISPLAY"]
                .iter()
                // `ssh -X` sets one too.
                .any(|name| env::var_os(name).is_some() && env::var_os("SSH_CONNECTION").is_none())
    }
}

fn service(shown: &str) -> Service {
    let lines = shown.lines().filter_map(|line| line.split_once('='));
    let of: BTreeMap<&str, &str> = lines.collect();
    let is = |name: &str, value: &str| of.get(name) == Some(&value);
    let number = |name: &str| of.get(name).and_then(|value| value.parse::<u32>().ok());
    Service {
        is_loaded: is("LoadState", "loaded"),
        is_running: is("ActiveState", "active"),
        is_enabled: is("UnitFileState", "enabled"),
        process: number("MainPID").filter(|process| *process != 0),
        trouble: of
            .get("Result")
            .filter(|result| !result.is_empty() && **result != "success")
            .map(|&result| result.to_owned()),
        restarts: number("NRestarts").unwrap_or_default(),
        needs_reload: is("NeedDaemonReload", "yes"),
    }
}

/// A Linux within Windows. It ends with its last window, whatever systemd is told.
pub fn is_in_windows() -> bool {
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    release.to_ascii_lowercase().contains("microsoft")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_as_systemctl_shows_it() {
        let shown = "MainPID=812\nResult=success\nNRestarts=2\nLoadState=loaded\n\
                     ActiveState=active\nUnitFileState=enabled\nNeedDaemonReload=no\n";
        assert_eq!(
            service(shown),
            Service {
                is_loaded: true,
                is_running: true,
                is_enabled: true,
                process: Some(812),
                trouble: None,
                restarts: 2,
                needs_reload: false,
            }
        );
        let failed = "MainPID=0\nResult=exit-code\nLoadState=loaded\nActiveState=activating\n";
        let failed = service(failed);
        assert_eq!(failed.trouble.as_deref(), Some("exit-code"));
        assert_eq!((failed.is_running, failed.process), (false, None));
        assert_eq!(service(""), Service::default());
    }
}
