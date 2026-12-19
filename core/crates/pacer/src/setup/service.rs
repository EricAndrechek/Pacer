//! The background service: what systemd is told about it.

use std::env;
use std::ffi::OsString;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::{fs, io};

use pacer_platform_native::Locations;
use pacer_platform_native::files::{Kept, OwnPlace, make_folder};

use super::fence;
use crate::MAKES_NO_SENSE;

pub const NAME: &str = "pacer.service";

/// By this a file is known to be setup's, and may be written again and taken away.
const OURS: &str = "# Written by `pacer setup`";

/// What the shell has and systemd does not. Everything that decides which files the
/// daemon reads, or it would keep another history than the commands do. And what says that
/// nothing is to be told to us, as only the daemon does that.
const PASSED_ON: [&str; 7] = [
    "PACER_DATA_DIR",
    "XDG_DATA_HOME",
    "XDG_CONFIG_HOME",
    "CLAUDE_CONFIG_DIR",
    "TZ",
    "PACER_TELEMETRY",
    "DO_NOT_TRACK",
];

/// Where programs are found without anybody saying so. The daemon runs git.
const USUAL_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// The unit's file, and what it is to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub path: PathBuf,
    pub text: String,
}

/// What became of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Missing,
    /// As it is to be.
    Same,
    /// Ours, from an earlier setup.
    Old,
    /// Somebody else's, which stays.
    NotOurs,
    Unusable(Kept),
}

impl Unit {
    /// For this shell's environment. `Err` says in words why there can be none.
    pub fn new(here: &Locations, program: &Path) -> Result<Self, String> {
        let program = text(program)?;
        let mut environment = vec![];
        for name in PASSED_ON {
            if let Some(value) = env::var_os(name).filter(|value| !value.is_empty()) {
                environment.push((name, text(Path::new(&value))?));
            }
        }
        // Where systemd looks is up to it, and git may be elsewhere.
        let git = on_path("git").and_then(|git| Some(git.parent()?.to_owned()));
        let path = match git.as_deref().map(text).transpose()? {
            Some(folder) if !USUAL_PATH.split(':').any(|usual| usual == folder) => {
                format!("{folder}:{USUAL_PATH}")
            }
            _ => USUAL_PATH.to_owned(),
        };
        environment.push(("PATH", path));
        Ok(Self {
            path: here.config.join("systemd/user").join(NAME),
            text: unit(&program, &environment),
        })
    }

    pub fn find(&self) -> Found {
        match OwnPlace::of(&self.path) {
            Err(kept) => Found::Unusable(kept),
            Ok(OwnPlace { text: None, .. }) => Found::Missing,
            Ok(OwnPlace {
                text: Some(there), ..
            }) if there == self.text.as_bytes() => Found::Same,
            Ok(OwnPlace {
                text: Some(there), ..
            }) if there.starts_with(OURS.as_bytes()) => Found::Old,
            Ok(_) => Found::NotOurs,
        }
    }

    /// Whether [`write`](Self::write) has a chance.
    pub fn can_change(&self) -> Result<(), Kept> {
        OwnPlace::of(&self.path)?.can_change()
    }

    pub fn write(&self) -> Result<(), String> {
        fence::check(&self.path).map_err(|error| error.message)?;
        let folder = self.path.parent().unwrap_or(Path::new("/"));
        make_folder(folder).map_err(|error| error.to_string())?;
        let place = OwnPlace::of(&self.path).map_err(|kept| kept.to_string())?;
        let written = place.replace(Some(self.text.as_bytes()));
        written.map_err(|kept| kept.to_string())
    }

    /// What `systemctl --user enable` does, for when there is nobody to tell.
    pub fn link(&self) -> io::Result<()> {
        let at = self.wanted();
        make_folder(at.parent().unwrap_or(Path::new("/")))?;
        match symlink(&self.path, &at) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            linked => linked,
        }
    }

    pub fn is_linked(&self) -> bool {
        fs::symlink_metadata(self.wanted()).is_ok()
    }

    fn wanted(&self) -> PathBuf {
        let wants = self.path.with_file_name("default.target.wants");
        wants.join(NAME)
    }

    /// Takes the file away, and the folders that are empty then.
    pub fn remove(&self) -> Result<(), String> {
        fence::check(&self.path).map_err(|error| error.message)?;
        if let Err(error) = fs::remove_file(self.wanted())
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error.to_string());
        }
        if let Err(error) = fs::remove_file(&self.path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error.to_string());
        }
        if let Some(wants) = self.wanted().parent() {
            let _ = fs::remove_dir(wants);
        }
        // `systemd/user` and `systemd`, if nothing else is in them.
        for folder in self.path.ancestors().skip(1).take(2) {
            let _ = fs::remove_dir(folder);
        }
        Ok(())
    }
}

/// It ends well when its program was replaced, to be started again as the new one. Not
/// restricted by `PrivateTmp`, `ProtectHome` and the like: it looks at the folders that
/// work is done in, wherever they are.
fn unit(program: &str, environment: &[(&str, String)]) -> String {
    let environment: String = environment
        .iter()
        .map(|(name, value)| format!("Environment={}\n", quoted(&format!("{name}={value}"))))
        .collect();
    // A dollar sign is a variable in a command and only there.
    let program = quoted(program).replace('$', "$$");
    format!(
        "\
{OURS}, which writes it again; `pacer setup --remove` takes it away.
# For changes of your own: systemctl --user edit pacer
[Unit]
Description=Pacer, which keeps track of what coding agents use
Documentation=https://pacer.andrechek.com

[Service]
ExecStart={program} daemon
Restart=always
RestartSec=5
# A command that makes no sense makes none the next time, and a second daemon for the same
# folder is one.
RestartPreventExitStatus={MAKES_NO_SENSE}
TimeoutStopSec=5
{environment}
[Install]
WantedBy=default.target
"
    )
}

/// As systemd reads a word, whatever is in it.
fn quoted(word: &str) -> String {
    let word = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{word}\"")
}

fn text(path: &Path) -> Result<String, String> {
    match path.to_str() {
        Some(text) if !text.contains(['\n', '\r']) => Ok(text.to_owned()),
        _ => Err(format!(
            "the name {} cannot be written into a unit",
            path.display()
        )),
    }
}

/// The path of this program that will still be right after an update: not a version's
/// own folder, as Homebrew and Nix have them.
pub fn own_path() -> io::Result<PathBuf> {
    let running = env::current_exe()?.canonicalize()?;
    let is_running = |path: &PathBuf| path.canonicalize().is_ok_and(|real| real == running);
    let mut above = running.ancestors();
    let homebrew = above
        .find(|folder| folder.file_name().is_some_and(|name| name == "Cellar"))
        .and_then(|cellar| Some(cellar.parent()?.join("opt/pacer/bin/pacer")));
    let known = homebrew.filter(is_running);
    let found = known.or_else(|| all_on_path("pacer".as_ref()).find(is_running));
    Ok(found.unwrap_or(running))
}

pub fn on_path(name: &str) -> Option<PathBuf> {
    all_on_path(name.as_ref()).next()
}

fn all_on_path(name: &Path) -> impl Iterator<Item = PathBuf> {
    let path = env::var_os("PATH").unwrap_or_else(|| OsString::from(USUAL_PATH));
    let folders: Vec<_> = env::split_paths(&path).collect();
    let name = name.to_owned();
    let files = folders.into_iter().filter(|folder| folder.is_absolute());
    files
        .map(move |folder| folder.join(&name))
        .filter(|file| file.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_says_what_the_daemon_needs() {
        let environment = [
            ("PACER_DATA_DIR", "/home/sam/50% \"own\"\\x".to_owned()),
            ("PATH", USUAL_PATH.to_owned()),
        ];
        let text = unit("/home/sam/a $b/pacer", &environment);
        let lines: Vec<_> = text.lines().collect();
        assert!(lines[0].starts_with(OURS));
        for line in [
            "ExecStart=\"/home/sam/a $$b/pacer\" daemon",
            "Restart=always",
            "RestartSec=5",
            "RestartPreventExitStatus=1",
            "TimeoutStopSec=5",
            "WantedBy=default.target",
            "Environment=\"PACER_DATA_DIR=/home/sam/50%% \\\"own\\\"\\\\x\"",
            "Environment=\"PATH=/usr/local/bin:/usr/bin:/bin\"",
        ] {
            assert!(lines.contains(&line), "{line}\n{text}");
        }
        assert!(!text.contains("Protect") && !text.contains("Private"));
    }

    #[test]
    fn a_name_that_would_end_the_line_is_refused() {
        assert!(super::text(Path::new("/home/sam\nExecStartPre=x")).is_err());
    }
}
