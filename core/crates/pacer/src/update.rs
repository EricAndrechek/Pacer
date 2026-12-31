//! `pacer update`: a newer version, when a person asks for it and when the daemon looks.
//!
//! What a person asks does not touch the store. One that is broken, or that a newer Pacer
//! has written, is a reason to update and must not be in the way.
//!
//! Nothing else looks. A command would have to wait for the network, and a process that
//! one leaves behind is not what anybody asked for. So without a daemon Pacer stays as it
//! is until somebody types `pacer update`, and does not say that there is a newer one,
//! because it cannot know.

mod automatic;
#[cfg(feature = "self-update")]
mod newer;

pub mod trouble;
pub use automatic::once_a_daemon_runs;

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;

use lexopt::prelude::{Long, Short, Value, ValueExt};
use pacer_daemon::{Renew, StoreIsGone};
use pacer_platform_native::Locations;
use pacer_ports::Store;
use pacer_store_sqlite::SqliteStore;
use pacer_update::{Asked, Origin, Program, RECEIPT};

use crate::args::misused;
use crate::{Failure, open, reports, setup};

/// When the daemon last looked.
#[cfg(feature = "self-update")]
const LOOKED: &str = "update-looked";

const HELP: &str = "\
pacer update [option]: looks for a newer version and installs it.

  --check              only looks
  --automatic          says whether the daemon does it by itself
  --automatic on|off   turns that on or off

If it is on, the daemon looks every 6 hours. No other command goes to the
network, so without a daemon Pacer stays as it is until you type this.

A Pacer that Homebrew or another tool installed, or that you built, does not
update itself. This command then says what to do instead.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Task {
    Help,
    Install,
    Check,
    Automatic(Option<bool>),
    /// For whoever has put this program here: the one that was here before, or the install
    /// script, which shows what it says.
    Finish,
}

/// What to print.
pub fn run(words: Vec<OsString>) -> Result<String, Failure> {
    let says = match read(words)? {
        Task::Help => return Ok(HELP.to_owned()),
        Task::Finish => {
            after_an_update();
            automatic::from_now_on(&Here::find()?)?
        }
        Task::Install => newest(&Here::find()?, false)?,
        Task::Check => newest(&Here::find()?, true)?,
        Task::Automatic(None) => automatic::is_on(&Here::find()?)?,
        Task::Automatic(Some(on)) => automatic::turn(&Here::find()?, on)?,
    };
    Ok(says + "\n")
}

/// The first thing a new version does: called at each start of the daemon, and where there
/// may be none by whoever has installed it (`pacer update --finish`). So it runs more often
/// than there are updates, and must cost nothing when there is nothing to do.
///
/// The files that `pacer setup` wrote from inside the old program are written again from
/// inside this one. Some put a new version there and tell nobody (Homebrew, a person), and
/// in a container no daemon starts: so the commands that people and agents type call it too.
/// Only where this is the program that wrote them, by its path: any other one that runs with
/// the same data folder, as a build for development does, leaves them alone (`setup::refresh`).
pub fn after_an_update() {
    if let Ok(here) = open::locations() {
        setup::refresh(&here.data);
    }
}

/// Whether this program is a part of the Mac app, however it was called.
pub fn is_in_app() -> bool {
    Program::running().is_ok_and(|program| pacer_update::is_in_app(program.path()))
}

/// This program, and the folders it goes by.
pub struct Here {
    program: Program,
    /// Where the install script's note would be.
    receipt: PathBuf,
    data: PathBuf,
}

impl Here {
    pub fn find() -> Result<Self, Failure> {
        let Locations {
            data, usual_data, ..
        } = open::locations()?;
        let program = Program::running().map_err(|error| {
            Failure::no_answer(match error.kind() {
                ErrorKind::NotFound => {
                    "The program was replaced since it was started, or /proc is not there."
                        .to_owned()
                }
                _ => format!("Pacer cannot find its own file: {error}."),
            })
        })?;
        Ok(Self {
            program,
            receipt: usual_data.join(RECEIPT),
            data,
        })
    }

    fn origin(&self) -> Origin {
        Origin::of(self.program.path(), &self.receipt)
    }

    /// Whether a daemon makes newer versions come by themselves.
    pub fn updates_itself(&self, store: &dyn Store) -> bool {
        let set = automatic::setting(store);
        set.is_ok_and(|set| self.origin().may_update(Asked::ByItself, set))
    }

    /// In a word: `app`, `script`, `by-hand`, `homebrew` or `package`.
    #[cfg(feature = "online")]
    pub fn installed_by(&self) -> &'static str {
        match self.origin() {
            _ if pacer_update::is_in_app(self.program.path()) => "app",
            Origin::Script => "script",
            Origin::ByHand => "by-hand",
            Origin::Managed { instead } if instead.contains("brew") => "homebrew",
            Origin::Managed { .. } => "package",
        }
    }

    /// Whether another version lies where this one was started from.
    pub fn is_replaced(&self) -> bool {
        self.program.is_replaced()
    }

    /// What the daemon needs to become the next version.
    pub fn renew(self, store: Arc<SqliteStore>) -> Renew {
        let here = Arc::new(self);
        let in_use = Arc::clone(&store);
        Renew {
            is_replaced: {
                let here = Arc::clone(&here);
                Box::new(move || {
                    reports::trial_panic("renew");
                    here.is_replaced()
                })
            },
            store: StoreIsGone::new(move || in_use.is_gone()),
            #[cfg(feature = "self-update")]
            look: Some(pacer_daemon::NowAndThen::new(
                pacer_update::CHECK_EVERY,
                here.data.join(LOOKED),
                move || newer::by_itself(&here, store.as_ref()),
            )),
            #[cfg(not(feature = "self-update"))]
            look: {
                drop(store);
                None
            },
        }
    }
}

fn newest(here: &Here, only_look: bool) -> Result<String, Failure> {
    match here.origin() {
        Origin::Managed { instead } => Err(not_itself(instead)),
        #[cfg(feature = "self-update")]
        Origin::Script | Origin::ByHand if only_look => newer::check(here),
        #[cfg(feature = "self-update")]
        Origin::Script | Origin::ByHand => newer::install(here),
        // Without the feature every program is `Managed`.
        #[cfg(not(feature = "self-update"))]
        Origin::Script | Origin::ByHand => {
            let _ = only_look;
            Err(not_itself(""))
        }
    }
}

/// `instead`: what to do.
fn not_itself(instead: &str) -> Failure {
    Failure::misused(format!("This Pacer does not update itself. {instead}"))
}

fn read(words: Vec<OsString>) -> Result<Task, Failure> {
    let mut words = lexopt::Parser::from_args(words);
    let (mut task, mut turn) = (None, None);
    while let Some(word) = words.next().map_err(misused)? {
        let next = match word {
            Short('h') | Long("help") => return Ok(Task::Help),
            Long("check") => Task::Check,
            Long("finish") => Task::Finish,
            Long("automatic") => {
                turn = words.optional_value();
                Task::Automatic(None)
            }
            Value(value) if task == Some(Task::Automatic(None)) && turn.is_none() => {
                turn = Some(value);
                continue;
            }
            other => return Err(misused(other.unexpected())),
        };
        if task.replace(next).is_some() {
            return Err(Failure::misused(
                "`pacer update` takes one option. `pacer update --help` lists them.",
            ));
        }
    }
    let Some(turn) = turn else {
        return Ok(task.unwrap_or(Task::Install));
    };
    match turn.string().map_err(misused)?.as_str() {
        "on" => Ok(Task::Automatic(Some(true))),
        "off" => Ok(Task::Automatic(Some(false))),
        other => Err(Failure::misused(format!(
            "--automatic takes on or off, not “{other}”."
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Task, Failure> {
        read(line.split_whitespace().map(OsString::from).collect())
    }

    #[test]
    fn what_was_asked_is_read() {
        for (line, task) in [
            ("", Task::Install),
            ("--check", Task::Check),
            ("--automatic", Task::Automatic(None)),
            ("--automatic on", Task::Automatic(Some(true))),
            ("--automatic=off", Task::Automatic(Some(false))),
            ("--finish", Task::Finish),
            ("--check --help", Task::Help),
        ] {
            assert_eq!(parse(line), Ok(task), "{line}");
        }
        for line in [
            "now",
            "--chek",
            "--check --automatic",
            "--check on",
            "--automatic maybe",
            "--automatic on off",
            "--automatic=on off",
            "--automatic on --check",
            "on --automatic",
        ] {
            let failure = parse(line).expect_err(line);
            assert_eq!(failure.code, 1, "{line}");
            assert!(failure.message.ends_with('.'), "{}", failure.message);
        }
        assert!(HELP.lines().all(|line| line.chars().count() <= 80));
    }
}
