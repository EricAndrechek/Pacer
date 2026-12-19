//! The service manager of a Mac, asked through `launchctl`. Nothing here needs more rights
//! than the person has, and nothing is said of a service that is not asked for by name.
//!
//! What `launchctl print` shows is for people, and Apple says that it can change. So what is
//! not found in it is taken for not known, and never for trouble.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::commands::{Ended, run};
use crate::files::user;
use crate::services::{Manager, Service, is_same, said};

pub const NAME: &str = "launchd";

/// Enough on a machine that is busy.
const LIMIT: Duration = Duration::from_secs(30);

/// More than launchd gives any service of Pacer's to end before it ends it.
const GONE_WITHIN: Duration = Duration::from_secs(15);

/// As much of a log as says how the last run ended.
const LAST: u64 = 16 * 1024;

/// What launchd has for one person who is logged in at the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// `gui/501`.
    domain: String,
}

pub fn find() -> Manager<User> {
    let domain = format!("gui/{}", user());
    match ask(&["print".as_ref(), domain.as_ref()]) {
        Ok(shown) if shown.is_good() => Manager::Here(User { domain }),
        Ok(_) => Manager::NotForThisUser,
        Err(_) => Manager::None,
    }
}

impl User {
    fn ask(&self, word: &str, name: &str) -> io::Result<Ended> {
        let service = format!("{}/{name}", self.domain);
        ask(&[word.as_ref(), service.as_ref()])
    }

    /// What it shows of this service, `None` when it has none of that name.
    fn shown(&self, name: &str) -> io::Result<Option<String>> {
        let shown = self.ask("print", name)?;
        Ok(shown.is_good().then_some(shown.out))
    }

    /// The file that it read the service of this name from.
    fn file(&self, name: &str) -> Result<Option<PathBuf>, String> {
        let shown = self.shown(name).map_err(|error| error.to_string())?;
        Ok(shown.map(|shown| PathBuf::from(*values(&shown).get("path").unwrap_or(&""))))
    }

    /// Whether what it knows by this name is this file. A service of that name can be of
    /// another home folder, which is not ours to end.
    pub fn knows(&self, name: &str, file: &Path) -> Result<bool, String> {
        Ok(self.file(name)?.is_some_and(|known| is_same(&known, file)))
    }

    /// Before its file is written anew: launchd never says that the file is another one than
    /// it read, so after a power cut in between nobody would know. Ends the service, too.
    pub fn let_go(&self, name: &str, file: &Path) -> Result<(), String> {
        match self.file(name)? {
            Some(known) if !is_same(&known, file) => Err(format!(
                "there is one of that name already, from {}",
                known.display()
            )),
            Some(_) => self.disable(name),
            None => Ok(()),
        }
    }

    /// Reads the file, starts the service now and at every login.
    pub fn enable(&self, name: &str, file: &Path) -> Result<(), String> {
        self.let_go(name, file)?;
        if self.is_off(name) {
            said(self.ask("enable", name))?;
        }
        let words = ["bootstrap".as_ref(), self.domain.as_ref(), file.as_os_str()];
        said(ask(&words)).map(drop)
    }

    /// Ends it, until somebody starts it or it finds the file at the next login.
    pub fn disable(&self, name: &str) -> Result<(), String> {
        let is_gone = || self.shown(name).is_ok_and(|shown| shown.is_none());
        if is_gone() {
            return Ok(());
        }
        // It may say no while the service is still ending. What counts is whether it goes.
        let told = said(self.ask("bootout", name));
        if waited_for(is_gone) {
            return Ok(());
        }
        Err(told.err().unwrap_or_else(|| "it does not end".to_owned()))
    }

    /// Nothing to do: it has forgotten what was ended.
    #[allow(clippy::unused_self, clippy::unnecessary_wraps)] // systemd has something to do
    pub fn reload(&self) -> Result<(), String> {
        Ok(())
    }

    /// Somebody turned it off for good, with `launchctl disable`.
    fn is_off(&self, name: &str) -> bool {
        let all = ask(&["print".as_ref(), self.domain.as_ref()]);
        all.is_ok_and(|all| is_off(&all.out, name))
    }

    pub fn service(&self, name: &str) -> io::Result<Service> {
        Ok(match self.shown(name)? {
            Some(shown) => service(&shown, self.is_off(name)),
            None => Service::default(),
        })
    }

    /// The last lines of what it wrote, where its file says that they go.
    pub fn log(&self, name: &str) -> io::Result<String> {
        let shown = self.shown(name)?.unwrap_or_default();
        match values(&shown).get("stderr path") {
            Some(path) => end_of(Path::new(path)),
            None => Ok(String::new()),
        }
    }
}

/// A person's services on a Mac end when they log out, whatever anybody sets.
pub fn lingers() -> bool {
    false
}

/// There is nothing to set ([`lingers`]).
#[allow(clippy::unnecessary_wraps)] // systemd can say no
pub fn set_linger(_on: bool) -> Result<(), String> {
    Ok(())
}

/// Somebody logs in at a screen of this machine, so services start and end with that.
pub fn has_screen() -> bool {
    true
}

fn ask(words: &[&OsStr]) -> io::Result<Ended> {
    run("launchctl".as_ref(), words, &[], LIMIT)
}

#[allow(clippy::disallowed_methods)] // how long it took, not what time it is
fn waited_for(is_so: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while !is_so() {
        if started.elapsed() > GONE_WITHIN {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    true
}

fn end_of(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(LAST)))?;
    let mut text = vec![];
    file.take(LAST).read_to_end(&mut text)?;
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// What is said of the service itself: the lines with one tab in front. Those of its parts,
/// as its environment, have more, and the same names can be in them.
fn values(shown: &str) -> BTreeMap<&str, &str> {
    let lines = shown.lines().filter_map(|line| line.strip_prefix('\t'));
    let own = lines.filter(|line| !line.starts_with(char::is_whitespace));
    own.filter_map(|line| line.split_once(" = ")).collect()
}

fn service(shown: &str, is_off: bool) -> Service {
    let of = values(shown);
    let number = |name: &str| of.get(name).and_then(|value| value.parse::<u32>().ok());
    // `78: EX_CONFIG`, or `(never exited)`.
    let code = of.get("last exit code").and_then(|code| {
        let code = code.split(':').next()?;
        code.parse::<i32>().ok()
    });
    let signal = of.get("last terminating signal");
    let trouble = match (signal, code) {
        (Some(_), _) => Some("signal"),
        (None, Some(code)) if code != 0 => Some("exit-code"),
        _ => None,
    };
    Service {
        is_loaded: true,
        is_running: of.get("state") == Some(&"running"),
        is_enabled: !is_off,
        process: number("pid"),
        trouble: trouble.map(str::to_owned),
        ended_with: code.filter(|_| signal.is_none()),
        is_given_up: false,
        restarts: number("runs").unwrap_or_default().saturating_sub(1),
        needs_reload: false,
    }
}

/// As the list of a person's services has it: `"com.example.one" => disabled`.
fn is_off(all: &str, name: &str) -> bool {
    let is_it = |line: &str| {
        let (known, how) = line.trim().split_once(" => ")?;
        (known.trim_matches('"') == name).then_some(how == "disabled")
    };
    all.lines().find_map(is_it).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNS: &str = "\
gui/501/com.example.one = {
\tactive count = 2
\tpath = /Users/sam/Library/LaunchAgents/com.example.one.plist
\ttype = LaunchAgent
\tstate = running

\tprogram = /usr/sbin/taskpolicy
\targuments = {
\t\t/usr/sbin/taskpolicy
\t\tdaemon
\t}

\tstderr path = /Users/sam/a = b/daemon.log
\tenvironment = {
\t\tstate => not running
\t\tpid = 4
\t}

\tdomain = gui/501 [100005]
\truns = 3
\tpid = 812
\tlast exit code = 0

\tspawn type = daemon (3)
}
";

    #[test]
    fn a_service_as_launchctl_prints_it() {
        assert_eq!(
            service(RUNS, false),
            Service {
                is_loaded: true,
                is_running: true,
                is_enabled: true,
                process: Some(812),
                trouble: None,
                ended_with: Some(0),
                is_given_up: false,
                restarts: 2,
                needs_reload: false,
            }
        );
        let of = values(RUNS);
        assert_eq!(of["stderr path"], "/Users/sam/a = b/daemon.log");
        assert_eq!(
            of["path"],
            "/Users/sam/Library/LaunchAgents/com.example.one.plist"
        );
    }

    #[test]
    fn how_the_last_run_ended() {
        let ended = |line: &str| {
            let shown = format!("x = {{\n\tstate = spawn scheduled\n\truns = 1\n\t{line}\n}}\n");
            let service = service(&shown, false);
            assert!(service.is_loaded && !service.is_running, "{line}");
            assert_eq!((service.process, service.restarts), (None, 0), "{line}");
            (service.trouble, service.ended_with)
        };
        let code = Some("exit-code".to_owned());
        assert_eq!(ended("last exit code = 1"), (code.clone(), Some(1)));
        assert_eq!(ended("last exit code = 78: EX_CONFIG"), (code, Some(78)));
        assert_eq!(ended("last exit code = 0"), (None, Some(0)));
        assert_eq!(ended("last exit code = (never exited)"), (None, None));
        let signal = Some("signal".to_owned());
        assert_eq!(ended("last terminating signal = Killed: 9"), (signal, None));
        // Nothing that it knows: it is there, and no trouble is made up.
        let nothing = service("", false);
        assert_eq!((nothing.is_loaded, nothing.trouble), (true, None));
    }

    #[test]
    fn one_that_was_turned_off_is_in_the_list_of_those() {
        let all = "gui/501 = {\n\tdisabled services = {\n\t\t\"com.example.one\" => disabled\n\
                   \t\t\"com.example.two\" => enabled\n\t}\n}\n";
        assert!(is_off(all, "com.example.one"));
        assert!(!is_off(all, "com.example.two") && !is_off(all, "com.example"));
        assert!(!service(RUNS, true).is_enabled);
    }
}
