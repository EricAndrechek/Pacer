//! What may be sent: the two switches, and the variables that go before them.
//!
//! The switches are a file of their own beside the store and not settings in it. A store
//! that cannot be opened is one of the things to be told about, and a program that is
//! falling over must not open a database to find out whether it may say so.

use std::ffi::OsString;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::file::write_whole;

const FILE: &str = "switches.json";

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

    /// The switches, as they are now. Somebody may have turned one off, and that cannot be
    /// read: then both are. `unsaid` is what holds until somebody has said anything.
    pub fn read(folder: &Path, unsaid: Self) -> Self {
        match fs::read(folder.join(FILE)) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or(Self::NONE),
            Err(error) if error.kind() == ErrorKind::NotFound => unsaid,
            Err(_) => Self::NONE,
        }
    }

    /// Whether nobody has said anything yet.
    pub fn is_unsaid(folder: &Path) -> bool {
        let found = fs::symlink_metadata(folder.join(FILE));
        found.is_err_and(|error| error.kind() == ErrorKind::NotFound)
    }

    pub fn write(self, folder: &Path) -> io::Result<()> {
        write_whole(&folder.join(FILE), &serde_json::to_vec(&self)?)
    }

    pub fn is_none(self) -> bool {
        self == Self::NONE
    }
}

/// Takes away all that is in `folder`. Only where somebody has turned a switch off the file
/// with the switches stays, or Pacer would tell again once it is set up again. Says whether
/// it did.
pub fn forget(folder: &Path) -> io::Result<bool> {
    let is_no = Consent::read(folder, Consent::ALL) != Consent::ALL;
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
        for unsaid in [Consent::ALL, Consent::NONE] {
            assert_eq!(Consent::read(&folder, unsaid), unsaid);
        }
        assert!(Consent::is_unsaid(&folder));
        let one = Consent {
            crashes: true,
            usage: false,
        };
        one.write(&folder).unwrap();
        assert!(!Consent::is_unsaid(&folder));
        for unsaid in [Consent::ALL, Consent::NONE] {
            assert_eq!(Consent::read(&folder, unsaid), one);
        }
        // A file that says nothing may have said no.
        for broken in ["", "{", "{\"crashes\":true}", "{\"crashes\":1,\"usage\":1}"] {
            fs::write(folder.join(FILE), broken).unwrap();
            let read = Consent::read(&folder, Consent::ALL);
            assert_eq!(read, Consent::NONE, "{broken}");
        }
        fs::remove_file(folder.join(FILE)).unwrap();
        fs::create_dir(folder.join(FILE)).unwrap();
        assert_eq!(Consent::read(&folder, Consent::ALL), Consent::NONE);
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
        assert_eq!(Consent::read(&folder, Consent::ALL), one);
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
