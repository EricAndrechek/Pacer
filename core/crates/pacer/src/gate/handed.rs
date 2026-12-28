//! A gate or a status that the daemon runs for the small program a session starts instead of
//! this one (`pacer-gate`, `crates/gate`; `POST /v1/run` in `core/docs/api.md`). Agents run
//! `pacer gate` before every step and `pacer status` more often, and most of what this
//! program costs them is starting it: it is large. The small one hands on what it was asked
//! and started with, and the daemon runs the same code with that, as this program would in a
//! process of its own: [`judge`], with the command's variables, clock, process and parent,
//! its output kept for it, and a look at the limits asked of the daemon where it runs.
//!
//! Only where it can run here as it would run there, and only where it does nothing that
//! whoever asked could not do: the daemon runs as its user, but out of any sandbox that the
//! asker is in, so every file that the command reads or writes must be one that this daemon
//! would pick itself, from its own variables. It is refused, and the small program runs this
//! one, which says the same with the asker's own rights, when it was handed on by another
//! build; names other places than this daemon's, another folder of Claude's, another zone or
//! other tests; names a verdict file that is not one of the pace folder's by a plain name, a
//! run that is not a plain name or another heartbeat of a switcher; or would wait for longer
//! than the small program waits for it.
//!
//! What it does not do is what this program does before a command: look whether it was just
//! updated, and renew what it put into Claude Code then (`update::after_an_update`). The daemon
//! did that as it started, and a new version starts a new daemon.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use pacer_daemon::{Asked, Caller, Commands, Look, NotHere, Ran, Stream};
use pacer_domain::UtcMs;
use pacer_platform_native::files::{user, user_at_the_other_end};
use pacer_platform_native::process::Stopwatch;
use pacer_platform_native::{Locations, zone_is_current};
use pacer_ports::Clock;

use super::file::is_in;
use super::known::{Io, Known};
use super::look::{Asks, this_program};
use super::options::{Options, Task};
use super::terminal::{Started, judge, rest, variables_of};
use super::{Env, PROCESS, pace_folder, rotation, state_file};
use crate::open::trial;
use crate::reports;

/// The variables that the small program hands on wherever they are set: every one that a gate
/// and a status read, those that say where everything is, the zone, and those that say
/// whether to tell anybody how it went. Each that it looks for it names, and one that hands on
/// others is refused: the two must be of one build. `handed_on_is_all_that_a_gate_reads` holds
/// this to the code, and to the small program's own list.
pub const NAMES: [&str; 26] = [
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_PROJECT_DIR",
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
    "PACE_FOLDER",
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

/// The most that the tries of a command to read the limits may sleep, in seconds: the small
/// program waits for 30 s in all (`crates/gate`, `RUN_MS`), and a command must end well within
/// that, lock and look included. Three tries, as they are unless they are asked for, sleep 3 s;
/// seven would sleep 21 s.
const LONGEST_TRIES: i64 = 20;

/// What the daemon was started with that a command reads too, so that one that was started
/// with the same can be run here.
pub struct HandedOn {
    places: Locations,
    program: Option<(u64, u64)>,
    zone: Option<OsString>,
    tests: Vec<(String, OsString)>,
    /// Claude's folder, where it is set.
    claude_folder: Option<PathBuf>,
    /// Where this daemon would read a switcher's heartbeat.
    rotation: PathBuf,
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
        let own = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let named = own("PACE_ROTATION").map(PathBuf::from);
        let rotation = named.unwrap_or_else(|| own_pace(&places).join("rotation.json"));
        Self {
            program: this_program(),
            zone: std::env::var_os("TZ"),
            tests,
            claude_folder: own("CLAUDE_CONFIG_DIR").map(PathBuf::from),
            rotation,
            user: user(),
            places,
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
        // Where the C library keeps the zone that it read first (musl), and the computer has
        // moved to another since: the daemon's would be another than the whole program's.
        if !zone_is_current() {
            return Err(NotHere::elsewhere(
                "The computer is in another zone than this daemon read\n",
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
        // A session that began reads the login that it began with by the files of Claude's
        // folder, which this daemon reads by its own variable; and the folder says whose
        // limits are judged.
        let set = |name: &str| variable(name).filter(|value| !value.is_empty());
        if set("CLAUDE_CONFIG_DIR").map(PathBuf::from) != self.claude_folder {
            return Err(NotHere::elsewhere(
                "Started with another folder of Claude's\n",
            ));
        }
        let all = asked.variables.iter();
        let env = variables_of(all.map(|(name, value)| (OsString::from(name), value.clone())));
        self.writes_its_own(words, &env)?;
        Ok((task, words.to_vec()))
    }

    /// Whether every file that the command `words` reads and writes, with `env`, is one that
    /// this daemon would pick: in its pace folder, by a plain name, and the switcher's heartbeat
    /// where it reads it. The rest of what it reads or writes is the daemon's own (its store,
    /// its reports, Claude's folder), as the places and that folder are this daemon's. Words
    /// that the command only says are wrong, or answers with its help, read and write nothing.
    fn writes_its_own(&self, words: &[OsString], env: &Env) -> Result<(), NotHere> {
        let refused = |why: &str| Err(NotHere::elsewhere(format!("{why}\n")));
        let pace = own_pace(&self.places);
        // As the command finds it, by the variable that it reads. A path is compared as the
        // words say it: `a/` is `a`, but a link to it, or `b/../a`, is another, which the
        // daemon would not have picked.
        if pace_folder(env) != pace {
            return refused("Started in another home than this daemon's");
        }
        let mut read = lexopt::Parser::from_args(words.iter().cloned());
        let Ok(options) = Options::read(&mut read, env) else {
            return Ok(());
        };
        let state = state_file(options.state.clone(), env);
        let named = env.get("PACE_STATE").map(PathBuf::from);
        let run = env
            .get("PACE_RUN")
            .map(|run| pace.join(format!("state-{run}.json")));
        let files = [Some(state.path), named, run].into_iter().flatten();
        if files.into_iter().any(|file| !is_in(&file, &pace)) {
            return refused("A verdict file that is not one of the pace folder's");
        }
        if rotation::path(env) != self.rotation {
            return refused("Another heartbeat of a switcher than this daemon's");
        }
        // A link in its place is where whoever put it there wants the verdicts written.
        match std::fs::symlink_metadata(&pace) {
            Ok(found) if found.is_dir() => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            _ => return refused("A pace folder that is not a folder"),
        }
        let tries = options.retries.clamp(0, 100);
        if tries * (tries - 1).max(0) / 2 > LONGEST_TRIES {
            return refused("More tries than the small program waits for");
        }
        Ok(())
    }
}

/// The pace folder of this daemon's home.
fn own_pace(places: &Locations) -> PathBuf {
    places.home.join(".claude/pace")
}

/// Whether a variable is one of those that tests set, as far as they must be the same.
fn is_of_tests(name: &str) -> bool {
    name.starts_with(OF_TESTS) && !OWN.contains(&name)
}

impl Commands for HandedOn {
    fn is_owners(&self, socket: &UnixStream) -> bool {
        // A test cannot be another user: it says that the system said one.
        let said = trial("PEER_UID").and_then(|user| user.parse().ok());
        let there = said.or_else(|| user_at_the_other_end(socket).ok());
        // Root is run for by nobody: what it would write in a home is its owner's.
        self.user != 0 && there == Some(self.user)
    }

    fn run(&self, asked: &Asked, look: &Look<'_>, caller: &mut dyn Caller) -> Result<Ran, NotHere> {
        let took = Stopwatch::start();
        // From here on what goes wrong on this thread is the command's (`runs_for_another`).
        let _process = Process::is(asked.pid);
        let (task, words) = self.may_run(asked)?;
        // As a command that goes wrong here would, for a test.
        reports::trial_panic("handed");
        if !caller.begins() {
            return Err(NotHere {
                status: 400,
                why: "Nobody is there to be told\n".to_owned(),
            });
        }
        let variable = |name: &str| asked.variable(name).cloned();
        let (clock, is_given) = crate::clock::of_command(variable("PACER_TEST_CLOCK").as_deref());
        let all = asked.variables.iter();
        let env = variables_of(all.map(|(name, value)| (OsString::from(name), value.clone())));
        let mut io = Kept {
            clock: Arc::clone(&clock),
            is_given,
            parent: asked.parent,
            folder: asked.folder.to_str().map(str::to_owned),
            real: real_paths(asked),
            said: vec![],
            caller,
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

/// Each folder that a variable names, and where it leads as the small program found it. Whoever
/// asked can be in a sandbox: this daemon looks at no path of theirs, and compares what they
/// say of it.
fn real_paths(asked: &Asked) -> Vec<(String, String)> {
    let found = asked.real.iter().filter_map(|(name, real)| {
        let named = asked.variable(name)?.to_str()?;
        Some((named.to_owned(), real.to_str()?.to_owned()))
    });
    found.collect()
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
struct Kept<'a> {
    clock: Arc<dyn Clock>,
    is_given: bool,
    parent: Option<u32>,
    /// Where the small program was started.
    folder: Option<String>,
    /// See [`real_paths`].
    real: Vec<(String, String)>,
    said: Vec<(Stream, Vec<u8>)>,
    caller: &'a mut dyn Caller,
}

impl Kept<'_> {
    fn keep(&mut self, stream: Stream, text: &str) {
        match self.said.last_mut() {
            Some((last, said)) if *last == stream => said.extend_from_slice(text.as_bytes()),
            _ => self.said.push((stream, text.as_bytes().to_vec())),
        }
    }
}

impl Io for Kept<'_> {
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

    fn folder(&self) -> Option<String> {
        self.folder.clone()
    }

    fn without_links(&self, path: &str) -> Option<String> {
        let found = self.real.iter().find(|(named, _)| named == path);
        found.map(|(_, real)| real.clone())
    }

    fn parent(&self) -> Option<u32> {
        self.parent
    }

    /// The small program closes its end once it has waited for long enough, and runs the
    /// command again by itself.
    fn is_heard(&mut self) -> bool {
        !self.caller.is_gone()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;

    fn handed(home: &str) -> HandedOn {
        let places = Locations::of(home.into(), |_| None).unwrap();
        HandedOn {
            program: None,
            zone: None,
            tests: vec![],
            claude_folder: None,
            rotation: own_pace(&places).join("rotation.json"),
            user: 501,
            places,
        }
    }

    fn whose(handed: &HandedOn, words: &[&str], set: &[(&str, &str)]) -> Result<(), String> {
        let words: Vec<_> = words.iter().map(OsString::from).collect();
        let mut env = Env::default();
        env.0.insert("HOME".to_owned(), "/nowhere/sam".to_owned());
        for (name, value) in set {
            env.0.insert((*name).to_owned(), (*value).to_owned());
        }
        handed.writes_its_own(&words, &env).map_err(|refused| {
            assert_eq!(refused.status, 409);
            refused.why
        })
    }

    /// Only what this daemon would write itself, and wait for no longer than the small program
    /// does. A home that is not there has no pace folder yet, which the command makes.
    #[test]
    fn a_command_is_run_here_only_where_it_writes_what_this_daemon_would() {
        let handed = handed("/nowhere/sam");
        let ours = "/nowhere/sam/.claude/pace";
        let runs = |words: &[&str], set: &[(&str, &str)]| whose(&handed, words, set).is_ok();
        assert!(runs(&["--model", "opus"], &[]));
        // The plugin for agents names one for each session and model.
        let session = format!("{ours}/state-session-0a1b2c3d-claude-opus-4-5.json");
        assert!(runs(
            &["--state", &session, "--hold"],
            &[("PACE_END_WITH_PARENT", "1")]
        ));
        assert!(runs(&[&format!("--state={ours}/state-flag.json")], &[]));
        assert!(runs(
            &[],
            &[("PACE_STATE", &format!("{ours}//state-env.json"))]
        ));
        assert!(runs(
            &[],
            &[("PACE_RUN", "night"), ("HOME", "/nowhere/sam/")]
        ));
        let rotation = format!("{ours}/rotation.json");
        assert!(runs(&[], &[("PACE_ROTATION", &rotation)]));
        assert!(runs(&["--retries", "6"], &[]));
        // An empty one is as if it were not set.
        assert!(runs(&[], &[("PACE_STATE", ""), ("PACE_RUN", "")]));
        // Words that are only said to be wrong, and help: nothing is read or written.
        assert!(runs(
            &["--margin", "lots", "--state", "/elsewhere/rc.sh"],
            &[]
        ));
        assert!(runs(&["--help"], &[]));

        let in_ours = |name: &str| format!("{ours}/{name}");
        for (words, set) in [
            (vec!["--state", "/nowhere/sam/.bashrc"], vec![]),
            (vec!["--state", "/elsewhere/rc.sh"], vec![]),
            (vec!["--state", "state.json"], vec![]),
            (vec!["--state="], vec![]),
            (vec!["--state", &*in_ours("../pace/state-a.json")], vec![]),
            (vec!["--state", &*in_ours("sub/state-a.json")], vec![]),
            (vec!["--state", &*in_ours(".state-a.json")], vec![]),
            (vec!["--state", &*in_ours("state-a.sh")], vec![]),
            (vec!["--state", &*in_ours("state-a b.json")], vec![]),
            // Files of that folder that are no verdict's.
            (vec!["--state", &*in_ours("rotation.json")], vec![]),
            (
                vec!["--state", &*in_ours("mode-session-0a1b2c3d.json")],
                vec![],
            ),
            (vec!["--state", &*in_ours("a.json")], vec![]),
            (vec![], vec![("PACE_STATE", &*in_ours("rotation.json"))]),
            (vec![], vec![("PACE_STATE", "/elsewhere/rc.sh")]),
            (vec![], vec![("PACE_RUN", "a/../..")]),
            (vec![], vec![("PACE_RUN", "../x")]),
            (vec![], vec![("PACE_ROTATION", "/elsewhere/rotation.json")]),
            (vec![], vec![("HOME", "/elsewhere")]),
            (vec![], vec![("HOME", "/nowhere/../nowhere/sam")]),
            (vec!["--retries", "7"], vec![]),
        ] {
            assert!(!runs(&words, &set), "{words:?} {set:?}");
        }
        // One that is named as well as given is held to it all the same.
        let state = format!("{ours}/state-a.json");
        assert!(!runs(
            &["--state", &state],
            &[("PACE_STATE", "/elsewhere/rc.sh")]
        ));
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
