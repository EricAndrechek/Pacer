//! A gate or a status that the daemon runs for the small program a session starts instead of
//! this one (`pacer-gate`, `crates/gate`; `POST /v1/run` in `core/docs/api.md`). Agents run
//! `pacer gate` before every step and `pacer status` more often, and most of what this
//! program costs them is starting it: it is large. The small one hands on what it was asked
//! and started with, and the daemon runs the same code with that, as this program would in a
//! process of its own: [`judge`], with the command's variables, clock, process and parent,
//! its output kept for it, and a look at the limits asked of the daemon where it runs.
//!
//! Only where it can run here as it would run there. It is refused, and the small program
//! runs this one, which says the same, when it was handed on by another build, names other
//! places than this daemon's, another zone or other tests, or a path from the folder it was
//! started in; and where it would read the login it began with from the files of a folder of
//! Claude's that this daemon would not read.
//!
//! What it does not do is what this program does before a command: look whether it was just
//! updated, and renew what it put into Claude Code then (`update::after_an_update`). The daemon
//! did that as it started, and a new version starts a new daemon.

use std::ffi::{OsStr, OsString};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use pacer_daemon::{Asked, Commands, NotHere, Ran, Stream};
use pacer_domain::UtcMs;
use pacer_platform_native::Locations;
use pacer_platform_native::files::{user, user_at_the_other_end};
use pacer_platform_native::process::Stopwatch;
use pacer_ports::Clock;

use super::PROCESS;
use super::known::{Io, Known};
use super::look::{Asks, this_program};
use super::options::{Task, VALUED};
use super::terminal::{Started, judge, rest, variables_of};
use crate::open::trial;
use crate::reports;

/// The variables that the small program hands on wherever they are set: every one that a gate
/// and a status read, those that say where everything is, the zone, and those that say
/// whether to tell anybody how it went. Each that it looks for it names, and one that hands on
/// others is refused: the two must be of one build. `handed_on_is_all_that_a_gate_reads` holds
/// this to the code, and to the small program's own list.
pub const NAMES: [&str; 24] = [
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CONFIG_DIR",
    "DO_NOT_TRACK",
    "HOME",
    "PACER_ASKED_BY",
    "PACER_CONFIG_DIR",
    "PACER_DATA_DIR",
    "PACER_PACING",
    "PACER_TELEMETRY",
    "PACE_ACCOUNT",
    "PACE_BEGAN",
    "PACE_END_WITH_PARENT",
    "PACE_MARGIN",
    "PACE_MODEL",
    "PACE_OWN_LOGIN",
    "PACE_RESUME_HEADROOM",
    "PACE_RETRIES",
    "PACE_ROTATION",
    "PACE_RUN",
    "PACE_STATE",
    "PACE_WAIT_ANSWERED",
    "TZ",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// What tests say to a program (`PACER_TEST_…`): the small one hands on all of them, and a
/// command is run here only where this daemon was told the same, but for what is each
/// process's own: its clock, and where it counts what it asked of a store, which the daemon
/// counts of its own threads (`crates/store-sqlite/src/testing/cost.rs`).
const OF_TESTS: &str = "PACER_TEST_";
const OWN: [&str; 3] = [
    "PACER_TEST_CLOCK",
    "PACER_TEST_DAEMON_CLOCK",
    "PACER_TEST_STORE_COUNTS",
];

/// What the daemon was started with that a command reads too, so that one that was started
/// with the same can be run here.
pub struct HandedOn {
    places: Locations,
    program: Option<(u64, u64)>,
    zone: Option<OsString>,
    tests: Vec<(String, OsString)>,
    claude_folder: Option<OsString>,
    user: u32,
}

impl HandedOn {
    /// For a daemon that keeps the store in `places`, as it found them.
    pub fn new(places: Locations) -> Self {
        let tests = std::env::vars_os().filter_map(|(name, value)| {
            let name = name.into_string().ok()?;
            is_of_tests(&name).then_some((name, value))
        });
        let mut tests: Vec<_> = tests.collect();
        tests.sort();
        Self {
            places,
            program: this_program(),
            zone: std::env::var_os("TZ"),
            tests,
            claude_folder: std::env::var_os("CLAUDE_CONFIG_DIR"),
            user: user(),
        }
    }

    /// The task and its words, where what was asked can be run here as it would run where it
    /// was asked: why not, where not.
    fn may_run(&self, asked: &Asked) -> Result<(Task, Vec<OsString>), NotHere> {
        // Another build can read the store otherwise, and say other words.
        if asked.program == (0, 0) || Some(asked.program) != self.program {
            return Err(NotHere::elsewhere(
                "Handed on for another program than this one\n",
            ));
        }
        let mut names = asked.names.clone();
        names.sort();
        if names != NAMES {
            return Err(NotHere::elsewhere("Handed on with other variables\n"));
        }
        let Some((first, words)) = asked.words.split_first() else {
            return Err(NotHere::elsewhere(
                "Only a gate and a status are run here\n",
            ));
        };
        let task = match first.to_str() {
            Some("gate") => Task::Gate,
            Some("status") => Task::Status,
            _ => {
                return Err(NotHere::elsewhere(
                    "Only a gate and a status are run here\n",
                ));
            }
        };
        let variable = |name: &str| asked.variable(name).cloned();
        let home = variable("HOME").map(PathBuf::from);
        let places = home.filter(|home| home.is_absolute());
        let places = places.and_then(|home| Locations::of(home, variable).ok());
        if places.as_ref() != Some(&self.places) {
            return Err(NotHere::elsewhere(
                "Started with other places than this daemon's\n",
            ));
        }
        if variable("TZ") != self.zone {
            return Err(NotHere::elsewhere(
                "Started in another zone than this daemon\n",
            ));
        }
        let tests = asked.variables.iter().filter(|(name, _)| is_of_tests(name));
        let mut tests: Vec<_> = tests.cloned().collect();
        tests.sort();
        if tests != self.tests {
            return Err(NotHere::elsewhere(
                "Started for other tests than this daemon\n",
            ));
        }
        // This daemon's folder is not that of the command, and a path from there leads
        // elsewhere here.
        let is_relative = |path: &OsStr| !path.is_empty() && !Path::new(path).is_absolute();
        let paths = ["PACE_STATE", "PACE_ROTATION", "CLAUDE_CONFIG_DIR"];
        let named = paths.iter().filter_map(|name| variable(name));
        if named.chain(states(words)).any(|path| is_relative(&path)) {
            return Err(NotHere::elsewhere("A path from where it was started\n"));
        }
        // It reads the login that it began with itself, by the files of Claude's folder,
        // which this daemon finds by its own variable (`places`).
        let is_set = |name: &str| variable(name).is_some_and(|value| !value.is_empty());
        let asks_whose = is_set("PACE_BEGAN") && !is_set("PACE_OWN_LOGIN");
        if asks_whose && variable("CLAUDE_CONFIG_DIR") != self.claude_folder {
            return Err(NotHere::elsewhere(
                "Its login is in another folder of Claude's\n",
            ));
        }
        Ok((task, words.to_vec()))
    }
}

/// Whether a variable is one of those that tests set, as far as they must be the same.
fn is_of_tests(name: &str) -> bool {
    name.starts_with(OF_TESTS) && !OWN.contains(&name)
}

/// The files that `--state` names in `words`, as `Options::read` takes them: the next word,
/// whatever it is, or what follows `=`. A word that is the value of another flag is none.
fn states(words: &[OsString]) -> Vec<OsString> {
    let mut found = vec![];
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let bytes = word.as_encoded_bytes();
        if let Some(value) = bytes.strip_prefix(b"--state=") {
            found.push(OsString::from(String::from_utf8_lossy(value).into_owned()));
        } else if word == "--state" {
            found.extend(words.next().cloned());
        } else if VALUED.iter().any(|flag| word == *flag) {
            words.next();
        } else if word == "--" {
            break;
        }
    }
    found
}

impl Commands for HandedOn {
    fn is_owners(&self, socket: &UnixStream) -> bool {
        // A test cannot be another user: it says that the system said one.
        let said = trial("PEER_UID").and_then(|user| user.parse().ok());
        let there = said.or_else(|| user_at_the_other_end(socket).ok());
        // Root is run for by nobody: what it would write in a home is its owner's.
        self.user != 0 && there == Some(self.user)
    }

    fn run(
        &self,
        asked: &Asked,
        look: &dyn Fn(&str) -> Option<String>,
        began: &mut dyn FnMut() -> bool,
    ) -> Result<Ran, NotHere> {
        let took = Stopwatch::start();
        let (task, words) = self.may_run(asked)?;
        if !began() {
            return Err(NotHere {
                status: 400,
                why: "Nobody is there to be told\n".to_owned(),
            });
        }
        let _process = Process::is(asked.pid);
        let variable = |name: &str| asked.variable(name).cloned();
        let (clock, is_given) = crate::clock::of_command(variable("PACER_TEST_CLOCK").as_deref());
        let all = asked.variables.iter();
        let env = variables_of(all.map(|(name, value)| (OsString::from(name), value.clone())));
        let mut io = Kept {
            clock: Arc::clone(&clock),
            is_given,
            parent: asked.parent,
            said: vec![],
        };
        let started = Started {
            places: Some(self.places.clone()),
            env,
            clock,
        };
        let code = judge(task, words, started, &mut io, Asks::Here(look));
        // As a daemon that ended or was cut off once it had run it, for a test.
        if trial("RUN_UNSAID").is_some() {
            return Err(NotHere::elsewhere("Cut off\n"));
        }
        Ok(Ran {
            said: io.said,
            code,
            took: took.ms(),
        })
    }

    fn told(&self, asked: &Asked, ran: &Ran) {
        let variable = |name: &str| asked.variable(name).cloned();
        let word = asked.words.first().and_then(|word| word.to_str());
        reports::handed_on(word.unwrap_or_default(), ran.code, ran.took, &variable);
    }
}

/// Which process the command on this thread is, until this is dropped.
struct Process;

impl Process {
    fn is(pid: u32) -> Self {
        PROCESS.set(Some(pid));
        Self
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        PROCESS.set(None);
    }
}

/// The terminal of a command that runs here: what it writes is kept, in its order, for the
/// small program to write where it was started.
struct Kept {
    clock: Arc<dyn Clock>,
    is_given: bool,
    parent: Option<u32>,
    said: Vec<(Stream, Vec<u8>)>,
}

impl Kept {
    fn keep(&mut self, stream: Stream, text: &str) {
        match self.said.last_mut() {
            Some((last, said)) if *last == stream => said.extend_from_slice(text.as_bytes()),
            _ => self.said.push((stream, text.as_bytes().to_vec())),
        }
    }
}

impl Io for Kept {
    fn out(&mut self, text: &str) {
        self.keep(Stream::Out, text);
    }

    fn err(&mut self, text: &str) {
        self.keep(Stream::Err, text);
    }

    fn now(&self) -> UtcMs {
        self.clock.now()
    }

    fn sleep(&mut self, seconds: f64) {
        self.clock.sleep(Duration::from_secs_f64(seconds.max(0.0)));
    }

    fn rest(&mut self, seconds: i64, or_at: Option<UtcMs>, known: &mut dyn Known) {
        rest(self.clock.as_ref(), self.is_given, seconds, or_at, known);
    }

    fn parent(&self) -> Option<u32> {
        self.parent
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn os(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_files_that_state_names_are_found_as_the_options_take_them() {
        let found = |words: &[&str]| states(&os(words));
        assert_eq!(
            found(&["--model", "opus", "--state", "a.json"]),
            os(&["a.json"])
        );
        assert_eq!(found(&["--state=/b.json", "--hold"]), os(&["/b.json"]));
        // The value of another flag, which takes whatever comes next.
        assert_eq!(found(&["--model", "--state", "x"]), os(&[]));
        assert_eq!(found(&["--state", "--model"]), os(&["--model"]));
        assert_eq!(found(&["--state"]), os(&[]));
    }

    /// Every variable that the code of a gate or a status reads by its name is handed on, and
    /// the small program hands on these and no others: what it does not hand on would be
    /// missing from a command that runs in the daemon, and say something else there.
    #[test]
    fn handed_on_is_all_that_a_gate_reads() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/gate");
        let mut read = BTreeSet::new();
        for file in std::fs::read_dir(&folder).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            // Not a gate or a status: their own commands, run by this program; and the
            // folders of the wait and of tests.
            let others = ["feedback.rs", "tests.rs", "handed.rs"];
            if path.is_dir() || others.contains(&name.as_str()) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let asked = text
                .match_indices("get(\"")
                .chain(text.match_indices("env(\""));
            for (at, _) in asked {
                let name: String = text[at + 5..]
                    .chars()
                    .take_while(|c| c.is_ascii_uppercase() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    read.insert(name);
                }
            }
        }
        let names: BTreeSet<_> = NAMES.iter().map(|name| (*name).to_owned()).collect();
        let missing: Vec<_> = read.difference(&names).collect();
        assert!(missing.is_empty(), "not handed on: {missing:?}");
        assert!(read.contains("PACE_BEGAN") && read.contains("CLAUDE_CODE_SESSION_ID"));
        // What says where everything is, the zone, and the switches of reports.
        for name in [
            "PACER_DATA_DIR",
            "PACER_CONFIG_DIR",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "TZ",
            "PACER_TELEMETRY",
            "DO_NOT_TRACK",
            "PACER_ASKED_BY",
        ] {
            assert!(names.contains(name), "{name}");
        }
        let mut sorted = NAMES;
        sorted.sort_unstable();
        assert_eq!(sorted, NAMES, "in their order, as they are compared");

        // The small program's own list, word for word.
        let small = Path::new(env!("CARGO_MANIFEST_DIR")).join("../gate/src/main.rs");
        let small = std::fs::read_to_string(small).unwrap();
        let list = small.split("const NAMES").nth(1).unwrap();
        let list = &list[..list.find("];").unwrap()];
        let theirs: Vec<_> = list
            .split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect();
        assert_eq!(theirs, NAMES);
    }
}
