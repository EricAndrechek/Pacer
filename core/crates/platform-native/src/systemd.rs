//! The service manager of most Linux systems, asked through its own commands. Nothing
//! here needs more rights than the person has.

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::commands::{Ended, run};
use crate::files::user;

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
    /// The code that the last run ended with, if it ended by itself.
    pub ended_with: Option<i32>,
    /// It failed, and systemd does not start it again by itself.
    pub is_given_up: bool,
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
        // Not tried, as systemd writes a line into its log for each one who only knocks.
        let is_there = |runtime: &PathBuf| runtime.join("systemd/private").exists();
        match places.find(is_there) {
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

    fn tell(&self, words: &[&str]) -> Result<(), String> {
        said(self.ask(words)).map(drop)
    }

    /// Whether what it knows by this name is this file. It looks in the folders of the person
    /// as it started, and a shell can say that home or the settings are elsewhere.
    pub fn knows(&self, name: &str, file: &Path) -> Result<bool, String> {
        let shown = said(self.ask(&["show", "--property=FragmentPath", "--value", name]))?;
        let known = Path::new(shown.out.trim());
        // Through a link, as where somebody keeps their settings in a repository.
        let is_same = || Some(known.canonicalize().ok()? == file.canonicalize().ok()?);
        Ok(known == file || is_same().unwrap_or(false))
    }

    /// Reads the files again, starts the service now and at every login.
    pub fn enable(&self, name: &str) -> Result<(), String> {
        self.tell(&["daemon-reload"])?;
        self.tell(&["enable", "--quiet", name])?;
        // One that failed too often is not started, however often somebody asks.
        let _ = self.tell(&["reset-failed", name]);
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
                     NeedDaemonReload,ExecMainCode,ExecMainStatus";
        Ok(service(&self.ask(&["show", asked, name])?.out))
    }

    /// The last lines of what it wrote, and of what systemd wrote about it.
    pub fn log(&self, name: &str) -> io::Result<String> {
        let words = [
            "--user",
            "--quiet",
            "--no-pager",
            "-o",
            "cat",
            "-n",
            "60",
            "-u",
            name,
        ];
        let runtime = [("XDG_RUNTIME_DIR", self.runtime.as_os_str())];
        Ok(run(
            "journalctl".as_ref(),
            &words.map(OsStr::new),
            &runtime,
            LIMIT,
        )?
        .out)
    }
}

/// Whether this person's services run while they are not logged in. Not so for one that
/// systemd knows nothing of.
pub fn lingers() -> bool {
    let id = user().to_string();
    let words = ["show-user", &id, "--property=Linger", "--value"].map(OsStr::new);
    let asked = run("loginctl".as_ref(), &words, &[], LIMIT);
    asked.is_ok_and(|ended| ended.out.trim() == "yes")
}

/// Turns that on or off. Where nobody is logged in, turning it on starts systemd's part
/// for this person.
pub fn set_linger(on: bool) -> Result<(), String> {
    let word = if on {
        "enable-linger"
    } else {
        "disable-linger"
    };
    // Without the number it means whose session this is, and there may be none. And never
    // ask for a password in the middle of it.
    let id = user().to_string();
    let words = ["--no-ask-password", word, &id].map(OsStr::new);
    said(run("loginctl".as_ref(), &words, &[], LIMIT)).map(drop)
}

/// Somebody logs in at a screen of this machine, so services start and end with that.
/// Everywhere else they would end with the last terminal.
pub fn has_screen() -> bool {
    let words = ["is-active", "--quiet", "display-manager.service"].map(OsStr::new);
    let manager = run("systemctl".as_ref(), &words, &[], LIMIT);
    // `ssh -X` sets one too.
    let is_remote = env::var_os("SSH_CONNECTION").is_some();
    let named = ["WAYLAND_DISPLAY", "DISPLAY"].map(|name| env::var_os(name).is_some());
    manager.is_ok_and(|ended| ended.is_good()) || named.contains(&true) && !is_remote
}

/// What a command says about it when it could not.
fn said(ended: io::Result<Ended>) -> Result<Ended, String> {
    let ended = ended.map_err(|error| error.to_string())?;
    if ended.is_good() {
        return Ok(ended);
    }
    let first = ended.err.lines().next().unwrap_or("it gave no reason");
    Err(first.trim().trim_end_matches('.').to_owned())
}

fn service(shown: &str) -> Service {
    let lines = shown.lines().filter_map(|line| line.split_once('='));
    let of: BTreeMap<&str, &str> = lines.collect();
    let is = |name: &str, value: &str| of.get(name) == Some(&value);
    let number = |name: &str| of.get(name).and_then(|value| value.parse::<u32>().ok());
    // `CLD_EXITED`. With any other, the status is the number of a signal.
    let ended_by_itself = is("ExecMainCode", "1");
    Service {
        is_loaded: is("LoadState", "loaded"),
        is_running: is("ActiveState", "active"),
        is_enabled: is("UnitFileState", "enabled"),
        process: number("MainPID").filter(|process| *process != 0),
        trouble: of
            .get("Result")
            .filter(|result| !result.is_empty() && **result != "success")
            .map(|&result| result.to_owned()),
        ended_with: number("ExecMainStatus")
            .filter(|_| ended_by_itself)
            .and_then(|code| code.try_into().ok()),
        is_given_up: is("ActiveState", "failed"),
        restarts: number("NRestarts").unwrap_or_default(),
        needs_reload: is("NeedDaemonReload", "yes"),
    }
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
                ended_with: None,
                is_given_up: false,
                restarts: 2,
                needs_reload: false,
            }
        );
        let failed = "MainPID=0\nResult=exit-code\nLoadState=loaded\nActiveState=activating\n";
        let failed = service(failed);
        assert_eq!(failed.trouble.as_deref(), Some("exit-code"));
        assert_eq!((failed.is_running, failed.process), (false, None));
        // As seen in Debian 13 once it was started too often: the result stays what it was.
        let given_up = "Result=exit-code\nExecMainCode=1\nExecMainStatus=101\nActiveState=failed\n";
        let given_up = service(given_up);
        assert_eq!(
            (given_up.is_given_up, given_up.ended_with),
            (true, Some(101))
        );
        let killed = "Result=signal\nExecMainCode=2\nExecMainStatus=9\nActiveState=failed\n";
        assert_eq!(service(killed).ended_with, None);
        assert_eq!(service(""), Service::default());
    }
}
