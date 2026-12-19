//! Where this person's files are.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locations {
    pub home: PathBuf,
    /// Where Pacer keeps its own data. It may not be there yet.
    pub data: PathBuf,
    /// The same without PACER_DATA_DIR, which the install script does not look at: its note
    /// about the program is here.
    pub usual_data: PathBuf,
    /// Where programs keep their settings, each in a folder of its own.
    pub config: PathBuf,
}

/// Why the places cannot be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unclear {
    /// Nothing says where the home folder is.
    NoHome,
    /// PACER_DATA_DIR names a place from wherever the program happens to be run. Setup
    /// would write that into Claude Code's settings, and any folder with such a path in it
    /// would then be where Pacer's programs are looked for.
    RelativeDataDir,
}

impl Locations {
    pub fn find() -> Result<Self, Unclear> {
        Self::by(|name| env::var_os(name))
    }

    /// By these variables, and not only by this process's own.
    pub fn by(variable: impl Fn(&str) -> Option<OsString>) -> Result<Self, Unclear> {
        let home = env::home_dir().filter(|home| !home.as_os_str().is_empty());
        Self::with(home.ok_or(Unclear::NoHome)?, variable)
    }

    /// Where the data is when no variable says otherwise. The plugin for Claude Code
    /// looks there too.
    pub fn default_data(home: &Path) -> PathBuf {
        default_data(home)
    }

    fn with(home: PathBuf, variable: impl Fn(&str) -> Option<OsString>) -> Result<Self, Unclear> {
        // As the XDG standard has it, a relative path in its variables is ignored.
        let xdg = |name| {
            let path = variable(name).map(PathBuf::from);
            path.filter(|path| path.is_absolute())
        };
        let own = variable("PACER_DATA_DIR").filter(|path| !path.is_empty());
        if own
            .as_ref()
            .is_some_and(|own| !Path::new(own).is_absolute())
        {
            return Err(Unclear::RelativeDataDir);
        }
        let usual_data = match xdg("XDG_DATA_HOME") {
            Some(data) => data.join("pacer"),
            None => default_data(&home),
        };
        Ok(Self {
            data: own.map_or_else(|| usual_data.clone(), PathBuf::from),
            usual_data,
            config: xdg("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            home,
        })
    }
}

/// Not `pacer` on a Mac, until the app there uses this store: today's app keeps its
/// own data, and a folder by that name would look like it.
#[cfg(target_os = "macos")]
fn default_data(home: &Path) -> PathBuf {
    home.join("Library/Application Support/pacer-core")
}

#[cfg(not(target_os = "macos"))]
fn default_data(home: &Path) -> PathBuf {
    home.join(".local/share/pacer")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(variables: &[(&str, &str)]) -> PathBuf {
        let of = |name: &str| {
            let found = variables.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| OsString::from(value))
        };
        Locations::with("/home/sam".into(), of).unwrap().data
    }

    #[test]
    fn the_variables_decide_and_a_relative_one_of_the_standard_does_not() {
        let usual = default_data(Path::new("/home/sam"));
        assert_eq!(data(&[]), usual);
        assert_eq!(
            data(&[("XDG_DATA_HOME", "/data")]),
            Path::new("/data/pacer")
        );
        assert_eq!(data(&[("XDG_DATA_HOME", "data")]), usual);
        assert_eq!(data(&[("PACER_DATA_DIR", "")]), usual);
        let both = [("XDG_DATA_HOME", "/data"), ("PACER_DATA_DIR", "/own")];
        assert_eq!(data(&both), Path::new("/own"));
        let of = |name: &str| (name == "PACER_DATA_DIR").then(|| "/own".into());
        assert_eq!(
            Locations::with("/home/sam".into(), of).unwrap().usual_data,
            usual
        );

        let config = |value: Option<&str>| {
            let of = |_: &str| value.map(OsString::from);
            Locations::with("/home/sam".into(), of).unwrap().config
        };
        assert_eq!(config(None), Path::new("/home/sam/.config"));
        assert_eq!(config(Some("/etc/sam")), Path::new("/etc/sam"));
    }

    #[test]
    fn a_relative_data_folder_is_not_a_place() {
        for relative in [".pacer", "pacer", "../x", "~/pacer"] {
            let of = |name: &str| (name == "PACER_DATA_DIR").then(|| relative.into());
            let found = Locations::with("/home/sam".into(), of);
            assert_eq!(found, Err(Unclear::RelativeDataDir), "{relative}");
        }
    }
}
