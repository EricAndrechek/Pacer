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
    /// Pacer's settings file (`core/docs/settings.md`, "The file"), which a person can keep
    /// with their other settings, as in a dotfiles repository. It may not be there yet.
    pub settings: PathBuf,
}

/// Its name, in whichever folder.
pub const SETTINGS_FILE: &str = "settings.toml";

/// Why the places cannot be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unclear {
    /// Nothing says where the home folder is.
    NoHome,
    /// PACER_DATA_DIR names a place from wherever the program happens to be run. Setup
    /// would write that into Claude Code's settings, and any folder with such a path in it
    /// would then be where Pacer's programs are looked for.
    RelativeDataDir,
    /// The same of PACER_CONFIG_DIR: the service would keep another file than the commands.
    RelativeConfigDir,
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

    /// By these variables, in this home: those of another process of this user, which says
    /// them.
    pub fn of(home: PathBuf, variable: impl Fn(&str) -> Option<OsString>) -> Result<Self, Unclear> {
        if home.as_os_str().is_empty() {
            return Err(Unclear::NoHome);
        }
        Self::with(home, variable)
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
        let named = variable("PACER_CONFIG_DIR").filter(|path| !path.is_empty());
        let named = named.map(PathBuf::from);
        if named.as_ref().is_some_and(|named| !named.is_absolute()) {
            return Err(Unclear::RelativeConfigDir);
        }
        let usual_data = match xdg("XDG_DATA_HOME") {
            Some(data) => data.join("pacer"),
            None => default_data(&home),
        };
        let config = xdg("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        // A store of its own, as to try something, keeps its own settings too: it writes only
        // there, and never what somebody keeps in their dotfiles.
        let own = own.map(PathBuf::from);
        let settings = match (named, &own) {
            (Some(named), _) => named,
            (None, Some(own)) => own.clone(),
            (None, None) => settings_folder(&config, &variable),
        };
        Ok(Self {
            data: own.unwrap_or_else(|| usual_data.clone()),
            usual_data,
            settings: settings.join(SETTINGS_FILE),
            config,
            home,
        })
    }
}

/// As the standard has it everywhere, a Mac too: that is where people keep these, and where
/// their dotfiles put them.
#[cfg(not(windows))]
fn settings_folder(config: &Path, _: &impl Fn(&str) -> Option<OsString>) -> PathBuf {
    config.join("pacer")
}

#[cfg(windows)]
fn settings_folder(config: &Path, variable: &impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let roaming = variable("APPDATA").map(PathBuf::from);
    let roaming = roaming.filter(|path| path.is_absolute());
    roaming.map_or_else(|| config.join("pacer"), |it| it.join("pacer"))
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
    fn the_settings_file_is_with_those_of_other_programs_unless_a_variable_says_otherwise() {
        let settings = |variables: &[(&str, &str)]| {
            let of = |name: &str| {
                let found = variables.iter().find(|(known, _)| *known == name);
                found.map(|(_, value)| OsString::from(value))
            };
            Locations::with("/home/sam".into(), of).map(|it| it.settings)
        };
        let file = |path: &str| Ok(PathBuf::from(path));
        assert_eq!(settings(&[]), file("/home/sam/.config/pacer/settings.toml"));
        let xdg = ("XDG_CONFIG_HOME", "/etc/sam");
        assert_eq!(settings(&[xdg]), file("/etc/sam/pacer/settings.toml"));
        // A store to try something with never reads or writes what is kept for the real one.
        let own = ("PACER_DATA_DIR", "/tmp/try");
        assert_eq!(settings(&[xdg, own]), file("/tmp/try/settings.toml"));
        let named = ("PACER_CONFIG_DIR", "/tmp/config");
        assert_eq!(settings(&[own, named]), file("/tmp/config/settings.toml"));
        assert_eq!(settings(&[("PACER_CONFIG_DIR", "")]), settings(&[]));
        let relative = settings(&[("PACER_CONFIG_DIR", "config")]);
        assert_eq!(relative, Err(Unclear::RelativeConfigDir));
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
