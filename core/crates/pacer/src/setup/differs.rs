//! Where the service looks and this shell does not. Setup keeps for the service what a shell
//! says nothing of (`environment`), so the two can differ for as long as nobody is told: the
//! commands of that shell read other files, and a doctor that went by them would send the
//! person to a setup that finds nothing to do.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use pacer_platform_native::Locations;
use pacer_source_claude::Places;

use super::Here;
use super::environment::value_in;
use super::service::written;

/// What they disagree about, with the variables that decide it, the first before the second.
const DATA: [&str; 2] = ["PACER_DATA_DIR", "XDG_DATA_HOME"];
const CLAUDE: [&str; 2] = ["CLAUDE_CONFIG_DIR", "XDG_CONFIG_HOME"];

/// One thing that is in another place for the service than for this shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Differs {
    is_data: bool,
    /// The variable that makes the difference.
    pub name: &'static str,
    /// What it is for the service, if this shell says nothing of it.
    kept: Option<String>,
    service: Vec<PathBuf>,
    shell: Vec<PathBuf>,
    home: PathBuf,
}

impl Differs {
    /// Pacer's own folder.
    pub fn data() -> Option<Self> {
        let find = |here: &Locations, _: Option<OsString>| vec![here.data.clone()];
        Self::find(&DATA, find).map(|found| Self {
            is_data: true,
            ..found
        })
    }

    /// Claude Code's.
    pub fn claude() -> Option<Self> {
        Self::find(&CLAUDE, |here, config_dir| {
            let places = Places {
                config_dir,
                xdg_config_home: Some(here.config.clone().into()),
                home: here.home.clone(),
                ..Places::default()
            };
            places.settings()
        })
    }

    fn find(
        names: &[&'static str],
        folders: impl Fn(&Locations, Option<OsString>) -> Vec<PathBuf>,
    ) -> Option<Self> {
        let in_shell = |name: &str| env::var_os(name);
        // Not `open::locations`, which has what setup kept in it.
        let here = Locations::by(in_shell).ok()?;
        let unit = written(&here)?;
        let in_unit = |name: &str| value_in(&unit, name);
        let there = Locations::by(|name| in_unit(name).map(OsString::from)).ok()?;
        let service = folders(&there, in_unit(CLAUDE[0]).map(OsString::from));
        let shell = folders(&here, in_shell(CLAUDE[0]));
        if real(&service) == real(&shell) {
            return None;
        }
        let is_set = |name: &&&str| in_unit(name).is_some() || in_shell(name).is_some();
        let name = *names.iter().find(is_set)?;
        Some(Self {
            is_data: false,
            name,
            kept: in_unit(name).filter(|_| in_shell(name).is_none()),
            service,
            shell,
            home: here.home,
        })
    }

    /// Who reads what, and why that is so.
    pub fn text(&self, here: &Here) -> String {
        let of = |folders: &[PathBuf]| {
            let names: Vec<_> = folders.iter().map(|folder| here.short(folder)).collect();
            names.join(" and ")
        };
        let (service, shell, name) = (of(&self.service), of(&self.shell), self.name);
        match (self.is_data, &self.kept) {
            (true, Some(_)) => format!(
                "The service keeps its history in {service}, as {name} is set to for it. This \
                 shell does not set that, so commands here keep another one, in {shell}."
            ),
            (true, None) => format!(
                "The service keeps its history in {service}, and commands in this shell keep \
                 another one, in {shell}, as {name} is another."
            ),
            (false, Some(_)) => format!(
                "The service reads Claude Code's files in {service}, as {name} is set to for it. \
                 This shell does not set that, so commands here look in {shell}."
            ),
            (false, None) => format!(
                "The service reads Claude Code's files in {service}, and commands in this shell \
                 look in {shell}, as {name} is another."
            ),
        }
    }

    /// Whether this shell names the other place itself. Then everything but the service goes
    /// by that; setup and doctor go by the service where the shell names none.
    pub fn is_named_here(&self) -> bool {
        self.kept.is_none()
    }

    /// What to type for the shell to have it as the service does, if it has nothing.
    pub fn for_this_shell(&self) -> Option<String> {
        let value = self.kept.as_ref()?;
        let folders: Vec<_> = value.split(',').map(Path::new).collect();
        let folders = folders.into_iter().map(|it| typed(it, &self.home));
        let folders: Vec<_> = folders.collect();
        Some(format!("export {}={}", self.name, folders.join(",")))
    }

    /// What to type for the service to have it as this shell does.
    pub fn for_the_service(&self) -> String {
        match self.kept {
            Some(_) => format!("{}= pacer setup", self.name),
            None => "pacer setup".to_owned(),
        }
    }

    /// What can be done about it, in words.
    pub fn advice(&self) -> String {
        let service = self.for_the_service();
        match self.for_this_shell() {
            Some(shell) => format!(
                "`{shell}` has this shell go by the service, and `{service}` the service by this \
                 shell."
            ),
            None => format!("`{service}` has the service go by this shell."),
        }
    }
}

/// One folder can have several names.
fn real(folders: &[PathBuf]) -> Vec<PathBuf> {
    let real = |folder: &PathBuf| folder.canonicalize().unwrap_or_else(|_| folder.clone());
    folders.iter().map(real).collect()
}

/// For any shell to read as one word, without the name of the home folder: what doctor says is
/// pasted into issues.
pub fn typed(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(inside) if !inside.as_os_str().is_empty() => {
            let inside = inside.display().to_string();
            format!("\"$HOME\"/{}", quoted(&inside))
        }
        _ => quoted(&path.display().to_string()),
    }
}

/// As a shell reads it.
pub fn quoted(text: &str) -> String {
    let is_plain = |letter: char| letter.is_ascii_alphanumeric() || "/._-+@%:".contains(letter);
    if text.chars().all(is_plain) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_written_as_a_shell_reads_it() {
        let home = Path::new("/home/acme");
        for (value, expected) in [
            ("/home/acme/work", r#""$HOME"/work"#),
            ("/srv/claude", "/srv/claude"),
            ("/home/acme/a b", r#""$HOME"/'a b'"#),
            ("/srv/it's", r"'/srv/it'\''s'"),
            ("/home/acme", "/home/acme"),
        ] {
            assert_eq!(typed(Path::new(value), home), expected);
        }
    }
}
