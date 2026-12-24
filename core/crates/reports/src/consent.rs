//! What may be sent: the two switches, and the variables that go before them.
//!
//! The switches are settings, and a copy of them is a file of its own beside the store. A
//! store that cannot be opened is one of the things to be told about, and a program that is
//! falling over must not open a database to find out whether it may say so.

use std::ffi::OsString;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::file::write_whole;

const FILE: &str = "switches.json";

/// Beside the switches, in the Mac app: its first start of a build that keeps them in the
/// settings has carried what its own were into them, or found that there was nothing to carry
/// (`core/docs/reports.md`, "In the Mac app"). Until it is there the program in the app sends
/// nothing, whatever the switches say: somebody may have said no to an older app, which only
/// the app knows.
const CARRIED: &str = "carried";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consent {
    pub crashes: bool,
    pub usage: bool,
}

impl Consent {
    pub const ALL: Self = Self {
        crashes: true,
        usage: true,
    };
    pub const NONE: Self = Self {
        crashes: false,
        usage: false,
    };
    /// What holds where nobody has turned either, everywhere (decided): both are on.
    pub const UNSAID: Self = Self::ALL;

    /// The switches, as they are now. Somebody may have turned one off, and that cannot be
    /// read: then both are. Where nobody has said anything, [`UNSAID`](Self::UNSAID).
    pub fn read(folder: &Path) -> Self {
        match fs::read(folder.join(FILE)) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or(Self::NONE),
            Err(error) if error.kind() == ErrorKind::NotFound => Self::UNSAID,
            Err(_) => Self::NONE,
        }
    }

    /// What may be sent now. `waits_for_app`: this is the program in the Mac app, which sends
    /// nothing at all until the app has carried its own switches ([`is_carried`]).
    pub fn holding(folder: &Path, waits_for_app: bool) -> Self {
        match waits_for_app && !is_carried(folder) {
            true => Self::NONE,
            false => Self::read(folder),
        }
    }

    /// Whether nobody has said anything yet.
    pub fn is_unsaid(folder: &Path) -> bool {
        let found = fs::symlink_metadata(folder.join(FILE));
        found.is_err_and(|error| error.kind() == ErrorKind::NotFound)
    }

    /// When the switches were last written there, in milliseconds since 1970. `None` where
    /// they never were, or nobody can say.
    pub fn written_at(folder: &Path) -> Option<i64> {
        let written = fs::metadata(folder.join(FILE)).and_then(|found| found.modified());
        let since = written.ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        i64::try_from(since.as_millis()).ok()
    }

    pub fn write(self, folder: &Path) -> io::Result<()> {
        write_whole(&folder.join(FILE), &serde_json::to_vec(&self)?)
    }

    pub fn is_none(self) -> bool {
        self == Self::NONE
    }
}

/// Whether the Mac app has carried its own switches into the settings here, or found none to
/// carry. One that cannot be looked at has not, as then nothing is sent.
pub fn is_carried(folder: &Path) -> bool {
    fs::symlink_metadata(folder.join(CARRIED)).is_ok()
}

/// The Mac app has. Said again, it changes nothing.
pub fn carry(folder: &Path) -> io::Result<()> {
    match is_carried(folder) {
        true => Ok(()),
        false => write_whole(&folder.join(CARRIED), b""),
    }
}

/// Takes away all that is in `folder`. Only where somebody has turned a switch off the file
/// with the switches stays, or Pacer would tell again once it is set up again. Says whether
/// it did.
pub fn forget(folder: &Path) -> io::Result<bool> {
    let is_no = Consent::read(folder) != Consent::ALL;
    let files = match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        files => files?,
    };
    for file in files {
        let file = file?;
        if is_no && file.file_name() == FILE {
            continue;
        }
        match file.file_type()?.is_dir() {
            true => fs::remove_dir_all(file.path())?,
            false => fs::remove_file(file.path())?,
        }
    }
    if !is_no {
        fs::remove_dir(folder)?;
    }
    Ok(is_no)
}

/// The variable that turns all of it off, whatever the switches say.
pub fn turned_off_by(variable: impl Fn(&str) -> Option<OsString>) -> Option<&'static str> {
    let is = |name: &str, words: &[&str]| {
        let value = variable(name)?;
        let value = value.to_string_lossy().trim().to_ascii_lowercase();
        Some(words.contains(&value.as_str()))
    };
    if is("PACER_TELEMETRY", &["off", "0", "false", "no"]) == Some(true) {
        return Some("PACER_TELEMETRY");
    }
    // Any value turns it on but those that plainly do not (consoledonottrack.com).
    (is("DO_NOT_TRACK", &["", "0", "false"]) == Some(false)).then_some("DO_NOT_TRACK")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    #[test]
    fn what_nobody_said_holds_until_somebody_does() {
        let folder = Folder::new();
        assert_eq!(Consent::read(&folder), Consent::ALL);
        assert!(Consent::is_unsaid(&folder));
        let one = Consent {
            crashes: true,
            usage: false,
        };
        one.write(&folder).unwrap();
        assert!(!Consent::is_unsaid(&folder));
        assert_eq!(Consent::read(&folder), one);
        // A file that says nothing may have said no.
        for broken in ["", "{", "{\"crashes\":true}", "{\"crashes\":1,\"usage\":1}"] {
            fs::write(folder.join(FILE), broken).unwrap();
            assert_eq!(Consent::read(&folder), Consent::NONE, "{broken}");
        }
        fs::remove_file(folder.join(FILE)).unwrap();
        fs::create_dir(folder.join(FILE)).unwrap();
        assert_eq!(Consent::read(&folder), Consent::NONE);
    }

    #[test]
    fn in_the_app_nothing_holds_until_the_app_has_carried_its_own() {
        let folder = Folder::new();
        // Nobody said anything, which is on, but not before the app has carried its own.
        assert_eq!(Consent::holding(&folder, true), Consent::NONE);
        assert_eq!(Consent::holding(&folder, false), Consent::ALL);
        let one = Consent {
            crashes: true,
            usage: false,
        };
        one.write(&folder).unwrap();
        assert_eq!(Consent::holding(&folder, true), Consent::NONE);
        assert!(!is_carried(&folder));
        carry(&folder).unwrap();
        carry(&folder).unwrap();
        assert!(is_carried(&folder));
        assert_eq!(Consent::holding(&folder, true), one);
        assert_eq!(Consent::holding(&folder, false), one);
    }

    #[test]
    fn all_is_forgotten_but_a_no() {
        let outer = Folder::new();
        let folder = outer.join("reports");
        assert!(!forget(&folder).unwrap());
        let fill = |consent: Consent| {
            fs::create_dir_all(folder.join("waiting")).unwrap();
            fs::write(folder.join("state.json"), "{}").unwrap();
            consent.write(&folder).unwrap();
        };
        fill(Consent::ALL);
        assert!(!forget(&folder).unwrap());
        assert!(!folder.exists());
        let one = Consent {
            crashes: true,
            usage: false,
        };
        fill(one);
        assert!(forget(&folder).unwrap());
        assert_eq!(Consent::read(&folder), one);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn two_variables_go_before_the_switches() {
        for (name, value, expected) in [
            ("PACER_TELEMETRY", "off", Some("PACER_TELEMETRY")),
            ("PACER_TELEMETRY", " OFF ", Some("PACER_TELEMETRY")),
            ("PACER_TELEMETRY", "0", Some("PACER_TELEMETRY")),
            ("PACER_TELEMETRY", "on", None),
            ("PACER_TELEMETRY", "", None),
            ("DO_NOT_TRACK", "1", Some("DO_NOT_TRACK")),
            ("DO_NOT_TRACK", "true", Some("DO_NOT_TRACK")),
            ("DO_NOT_TRACK", "0", None),
            ("DO_NOT_TRACK", "", None),
            ("OTHER", "1", None),
        ] {
            let off = turned_off_by(|asked| (asked == name).then(|| value.into()));
            assert_eq!(off, expected, "{name}={value}");
        }
    }
}
