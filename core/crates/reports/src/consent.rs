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

/// Both are on until somebody turns them off.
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
    /// read: then both are.
    pub fn read(folder: &Path) -> Self {
        match fs::read(folder.join(FILE)) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or(Self::NONE),
            Err(error) if error.kind() == ErrorKind::NotFound => Self::ALL,
            Err(_) => Self::NONE,
        }
    }

    pub fn write(self, folder: &Path) -> io::Result<()> {
        write_whole(&folder.join(FILE), &serde_json::to_vec(&self)?)
    }

    pub fn is_none(self) -> bool {
        self == Self::NONE
    }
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
    fn both_are_on_until_one_is_turned_off() {
        let folder = Folder::new();
        assert_eq!(Consent::read(&folder), Consent::ALL);
        let one = Consent {
            crashes: true,
            usage: false,
        };
        one.write(&folder).unwrap();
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
