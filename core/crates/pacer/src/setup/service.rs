//! The background service: the file that says what it is, for systemd or for launchd on a
//! Mac, which have a module each with what differs.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{fs, io};

use pacer_daemon::kept_by;
use pacer_platform_native::Locations;
use pacer_platform_native::files::{Kept, OwnPlace, make_folder};
use pacer_platform_native::services::{self, Manager};

use super::claude::read_if_file;
use super::differs::typed;
use super::environment::{Environment, line, lines};
use super::fence;

// Each is built on both systems, so that a change made on one does not break the other.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod launchd;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod systemd;

#[cfg(target_os = "macos")]
use launchd as system;
#[cfg(not(target_os = "macos"))]
use systemd as system;

pub use system::{END, NAME, NO_PROGRAM, RESTART, escaped, folder, log_command, plain, start};
use system::{OURS, USUAL_PATH, place};

/// So many starts within so many minutes, and systemd gives up: one that falls over each time
/// would otherwise be started for ever, and nobody would be told. `doctor` says so.
pub const STARTS: u32 = 10;
pub const WITHIN: u32 = 10;

/// In Pacer's folder, what the service says on a Mac, and the one that the app starts. systemd
/// keeps that itself.
pub const LOG_FILE: &str = "daemon.log";

/// launchd adds to it for ever, also where a daemon ends at once each time.
const LONGEST_LOG: u64 = 1024 * 1024;

/// For the daemon, as it starts.
pub fn keep_log_short(data: &Path) {
    let log = data.join(LOG_FILE);
    if fs::metadata(&log).is_ok_and(|found| found.is_file() && found.len() > LONGEST_LOG) {
        // It goes on as it is if this fails.
        let _ = fs::File::options().write(true).truncate(true).open(&log);
    }
}

/// What looks after services here, as far as this program may tell it anything (`fence`).
pub fn manager() -> Manager {
    if fence::may_start_services() {
        Manager::find()
    } else {
        Manager::None
    }
}

/// Whether this program is a part of the Mac app, which then starts the service itself.
pub fn is_in_app() -> bool {
    cfg!(target_os = "macos") && crate::update::is_in_app()
}

/// Whether the Mac app that is installed here has its part in the background, which counts
/// whether or not the app is open.
pub fn is_app_in_background() -> bool {
    of_the_app(&manager()).is_loaded
}

/// Whether that part keeps Pacer's folder now. Another daemon for it ends at once, and launchd
/// would start it again every ten seconds for ever.
pub fn is_kept_by_app(data: &Path, manager: &Manager) -> bool {
    let process = of_the_app(manager).process;
    process.is_some() && process == kept_by(data)
}

fn of_the_app(manager: &Manager) -> services::Service {
    match manager {
        Manager::Here(user) if cfg!(target_os = "macos") => {
            user.service(launchd::OF_THE_APP).unwrap_or_default()
        }
        _ => services::Service::default(),
    }
}

/// The unit's file, and what it is to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub path: PathBuf,
    pub text: String,
    /// The variables that this shell does not have, and an earlier setup's did.
    pub kept: Vec<&'static str>,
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
    /// For this shell's environment, and what is kept of an earlier one's. `Err` says in
    /// words why there can be none.
    pub fn new(here: &Locations, program: &Path) -> Result<Self, String> {
        let program = text(program)?;
        let passed_on = passed_on(here)?;
        let mut environment = passed_on.all;
        // Where it looks by itself is up to the system, and git may be elsewhere.
        let git = on_path("git").and_then(|git| Some(git.parent()?.to_owned()));
        let path = match git.as_deref().map(text).transpose()? {
            Some(folder) if !USUAL_PATH.split(':').any(|usual| usual == folder) => {
                format!("{folder}:{USUAL_PATH}")
            }
            _ => USUAL_PATH.to_owned(),
        };
        environment.push(("PATH", path));
        Ok(Self {
            path: place(here),
            text: system::text(
                &program,
                &lines(&environment),
                &text(&here.data.join(LOG_FILE))?,
            ),
            kept: passed_on.kept,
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
        self.put().map_err(|kept| kept.to_string())
    }

    /// For the person alone, also where an older one was open to others: the address of a
    /// proxy can have a password in it.
    fn put(&self) -> Result<(), Kept> {
        let place = OwnPlace {
            mode: 0o600,
            ..OwnPlace::of(&self.path)?
        };
        place.replace(Some(self.text.as_bytes()))
    }

    /// What its manager would do for it to start at the next login, for when there is nobody to
    /// tell.
    pub fn link(&self) -> io::Result<()> {
        system::link(&self.path)
    }

    pub fn is_linked(&self) -> bool {
        system::is_linked(&self.path)
    }

    /// Takes the file away, and what was made for it.
    pub fn remove(&self) -> Result<(), String> {
        fence::check(&self.path).map_err(|error| error.message)?;
        system::remove(&self.path).map_err(|error| error.to_string())
    }
}

pub fn remove_if_there(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// The unit that an earlier setup wrote, if there is one.
pub fn written(here: &Locations) -> Option<String> {
    let text = read_if_file(&place(here));
    text.starts_with(OURS).then_some(text)
}

/// What the service is told of this shell, with what it was told before.
pub fn passed_on(here: &Locations) -> Result<Environment, String> {
    Environment::of(|name| env::var_os(name), written(here).as_deref())
}

fn text(path: &Path) -> Result<String, String> {
    line(path.as_os_str()).ok_or_else(|| {
        format!(
            "the name {} cannot be written into the service's file",
            path.display()
        )
    })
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

/// What a shell starts as `pacer`, if that is another program than this one: on a Mac with the
/// app it is the app's.
pub fn other_on_path() -> Option<PathBuf> {
    let (first, running) = (on_path("pacer")?, env::current_exe().ok()?);
    (first.canonicalize().ok()? != running.canonicalize().ok()?).then_some(first)
}

/// What to type for this program, whatever `pacer` is in a shell.
pub fn typed_out(here: &Locations) -> String {
    match (other_on_path(), own_path()) {
        // A shell knows this sign too where a command begins, and people read it better.
        (Some(_), Ok(own)) => typed(&own, &here.home).replacen("\"$HOME\"/", "~/", 1),
        _ => "pacer".to_owned(),
    }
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
    fn nobody_else_reads_a_unit_also_where_they_could_before() {
        use std::os::unix::fs::PermissionsExt;
        let folder = env::temp_dir().join(format!("pacer-unit-{}", std::process::id()));
        let path = folder.join(NAME);
        fs::create_dir_all(&folder).unwrap();
        let unit = Unit {
            path: path.clone(),
            text: system::text("/pacer", "", ""),
            kept: vec![],
        };
        let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        unit.put().unwrap();
        assert_eq!(mode(), 0o600);
        fs::write(&path, OURS).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        unit.put().unwrap();
        assert_eq!((mode(), unit.find()), (0o600, Found::Same));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_log_that_has_grown_too_long_starts_anew() {
        let folder = env::temp_dir().join(format!("pacer-log-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        // Nothing to do where there is none.
        keep_log_short(&folder);
        let log = folder.join(LOG_FILE);
        assert!(!log.exists());
        for (length, then) in [(LONGEST_LOG, LONGEST_LOG), (LONGEST_LOG + 1, 0)] {
            fs::File::create(&log).unwrap().set_len(length).unwrap();
            keep_log_short(&folder);
            assert_eq!(fs::metadata(&log).unwrap().len(), then);
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_name_that_would_end_the_line_is_refused() {
        assert!(super::text(Path::new("/home/sam\nExecStartPre=x")).is_err());
    }
}
