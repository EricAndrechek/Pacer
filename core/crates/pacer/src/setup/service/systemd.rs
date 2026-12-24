//! The service as systemd is told of it.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::{fs, io};

use pacer_platform_native::Locations;
use pacer_platform_native::files::make_folder;

use super::{STARTS, WITHIN};
use crate::MAKES_NO_SENSE;

pub const NAME: &str = "pacer.service";

/// By this a file is known to be setup's, and may be written again and taken away.
pub const OURS: &str = "# Written by `pacer setup`";

/// Where programs are found without anybody saying so.
pub const USUAL_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// What systemd ends with when it could not start the program at all.
pub const NO_PROGRAM: i32 = 203;

/// For a person to type.
pub const RESTART: &str = "systemctl --user restart pacer";

/// What shows what it said last, for a person to type.
pub fn log_command(_here: &Locations) -> String {
    "journalctl --user -u pacer -n 20".to_owned()
}

pub fn place(here: &Locations) -> PathBuf {
    folder(here).join("systemd/user").join(NAME)
}

/// Where others have things too, so it goes only where setup made it.
pub fn folder(here: &Locations) -> PathBuf {
    here.config.clone()
}

/// It ends well when its program was replaced, to be started again as the new one. Not
/// restricted by `PrivateTmp`, `ProtectHome` and the like: it looks at the folders that
/// work is done in, wherever they are.
///
/// It makes way for what the person works with, as on a Mac (`taskpolicy -c utility` there):
/// `Nice` where all of a person's programs share the processors as one group, the weights
/// where systemd gives each service a share of its own (it does for the processors since 252;
/// for the disk only where somebody set that up, and else the line changes nothing). Half the
/// usual share when others want it, and all of it when nobody else does.
pub fn text(program: &str, environment: &str, _log: &str) -> String {
    let seconds = WITHIN * 60;
    // A dollar sign is a variable in a command and only there.
    let program = quoted(program).replace('$', "$$");
    format!(
        "\
{OURS}, which writes it again; `pacer setup --remove` takes it away.
# For changes of your own: systemctl --user edit pacer
[Unit]
Description=Pacer, which keeps track of what coding agents use
Documentation=https://pacer.andrechek.com
StartLimitIntervalSec={seconds}
StartLimitBurst={STARTS}

[Service]
ExecStart={program} daemon
Restart=always
RestartSec=5
# A command that makes no sense makes none the next time, and a second daemon for the same
# folder is one.
RestartPreventExitStatus={MAKES_NO_SENSE}
TimeoutStopSec=5
# It has the token of a login in memory.
LimitCORE=0
# It makes way for what you work with.
Nice=5
CPUWeight=50
IOWeight=50
{environment}
[Install]
WantedBy=default.target
"
    )
}

/// The line for a variable: this, its value as [`escaped`], and [`END`].
pub fn start(name: &str) -> String {
    format!("Environment=\"{name}=")
}

pub const END: &str = "\"";

pub fn escaped(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
}

/// The other way. `None` for what is cut off.
pub fn plain(escaped: &str) -> Option<String> {
    let mut value = String::new();
    let mut letters = escaped.chars();
    while let Some(letter) = letters.next() {
        value.push(match letter {
            '\\' | '%' => letters.next()?,
            letter => letter,
        });
    }
    Some(value)
}

/// As systemd reads a word, whatever is in it.
fn quoted(word: &str) -> String {
    format!("\"{}\"", escaped(word))
}

/// What `systemctl --user enable` does, for when there is nobody to tell.
pub fn link(unit: &Path) -> io::Result<()> {
    let at = wanted(unit);
    make_folder(at.parent().unwrap_or(Path::new("/")))?;
    match symlink(unit, &at) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        linked => linked,
    }
}

pub fn is_linked(unit: &Path) -> bool {
    fs::symlink_metadata(wanted(unit)).is_ok()
}

/// Takes the file away, and the folders that are empty then.
pub fn remove(unit: &Path) -> io::Result<()> {
    let wanted = wanted(unit);
    super::remove_if_there(&wanted)?;
    super::remove_if_there(unit)?;
    // `systemd/user` and `systemd` too, if nothing else is in them.
    let folders = wanted.parent().into_iter();
    for folder in folders.chain(unit.ancestors().skip(1).take(2)) {
        let _ = fs::remove_dir(folder);
    }
    Ok(())
}

fn wanted(unit: &Path) -> PathBuf {
    unit.with_file_name("default.target.wants").join(NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_says_what_the_daemon_needs() {
        let environment = "Environment=\"PATH=/usr/local/bin:/usr/bin:/bin\"\n";
        let text = text("/home/sam/a $b/pacer", environment, "");
        let lines: Vec<_> = text.lines().collect();
        assert!(lines[0].starts_with(OURS));
        for line in [
            "ExecStart=\"/home/sam/a $$b/pacer\" daemon",
            "StartLimitIntervalSec=600",
            "StartLimitBurst=10",
            "Restart=always",
            "RestartSec=5",
            "RestartPreventExitStatus=1",
            "TimeoutStopSec=5",
            "LimitCORE=0",
            "Nice=5",
            "CPUWeight=50",
            "IOWeight=50",
            "WantedBy=default.target",
            "Environment=\"PATH=/usr/local/bin:/usr/bin:/bin\"",
        ] {
            assert!(lines.contains(&line), "{line}\n{text}");
        }
        assert!(!text.contains("Protect") && !text.contains("Private"));
    }

    #[test]
    fn a_value_is_quoted_and_comes_back() {
        assert_eq!(
            escaped("/home/sam/50% \"own\"\\x"),
            "/home/sam/50%% \\\"own\\\"\\\\x"
        );
        for value in ["/home/sam/50% \"own\"\\x", "a=b", "%%", "\\", "ü $x"] {
            assert_eq!(plain(&escaped(value)).as_deref(), Some(value));
        }
        assert_eq!(plain("UTC\\"), None);
    }
}
