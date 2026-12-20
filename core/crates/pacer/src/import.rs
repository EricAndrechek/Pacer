//! `pacer import`: what the Mac app kept, once (`core/docs/import-mac.md`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lexopt::prelude::{Long, Short, Value};
use pacer_daemon::TokenFile;
use pacer_engine::{Freshness, NEVER, State, Work};
use pacer_import_mac::{AT_ONCE, Error, LeftOut, OldStore, Step, Target, check, set_up, take_in};
use pacer_platform_native::SystemClock;
use pacer_ports::{Clock, Ledger, WriterRole};

use crate::args::misused;
use crate::open::{Pacer, help, locations};
use crate::progress::Shown;
use crate::usage::{grouped, zone};
use crate::{Failure, print};

mod answer;
mod token;

pub use answer::word;
use answer::{answer, counted};
use token::InFile;

const HELP: &str = "\
pacer import mac-store [FILE]: takes in what only the Mac app's old store knows
any more, and checks that all of it arrived.

That is requests whose transcripts are gone, how full the limits were, who was
logged in, and where folders had their repositories. Transcripts are read
first, and what they say counts. And what you set up in the app: projects that
are one, colors, budgets, collections, alerts, what you call your accounts,
folders of other Claude Desktops, and the local API with its token. What was
set here stays. Alerts are not switched
on by it, as the app still has them, and the API answers here once the app has
left its port.

FILE is the store, if it is not where the app has it. It has to be from this
computer. It is only read, and stays where it is.

It can be stopped at any time and run again: it goes on where it was, and
nothing is counted twice. It ends with 3 when something is missing or wrong
after it. What is missing is taken in when you run it again.
";

/// Below the home folder. The letters are the team's that signs the app.
const PLACE: &str = "Library/Group Containers/YZXWMJ5VBY.com.ericandrechek.pacer/pacer.sqlite";

/// Something of the old store is not here, or not as it was.
const DOES_NOT_HOLD: u8 = 3;

/// For another Pacer that reads a long history for the first time.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// Thousands of folders, of which most are gone. All of them, as projects are joined by
/// where they were.
const LOOKING: Duration = Duration::from_secs(10 * 60);

/// What it ended with, and what somebody had set up that is not here.
pub type Ended = (u8, LeftOut);

pub fn run(words: Vec<OsString>) -> Result<Ended, Failure> {
    let Some(file) = read(words)? else {
        return Ok((print(HELP)?, LeftOut::new()));
    };
    let file = match file {
        Some(file) => file,
        None => locations()?.home.join(PLACE),
    };
    // Before a store is made for it.
    let old =
        OldStore::open(&file, &locations()?.home).map_err(|error| cannot_read(&error, &file))?;
    let pacer = Pacer::for_usage()?;
    let failed = |error| not_stored(&error, &pacer, &file);
    let token = InFile(TokenFile::of(&pacer.data));

    // The folders are looked at later, as there will be more of them then.
    let fresh = pacer.catch_up(&work(&pacer, Duration::ZERO));
    if let Some(why) = why_not(&fresh) {
        return Err(Failure::no_answer(format!(
            "The transcripts have to be read first, and were not: {why}. Run it again later."
        )));
    }
    let taken = {
        let mut ledger = pacer.ledger().map_err(|error| failed(error.into()))?;
        let mut target = target(&pacer, &mut *ledger, &token);
        let mut shown = Shown::new(&SystemClock);
        let taken = take_in(&old, &mut target, &mut |step, rows| {
            shown.say(|| format!("{}: {} rows so far…", name(step), grouped(rows)));
        })
        .map_err(failed)?;
        let looking = pacer.engine().look_soon(&mut *ledger);
        looking.map_err(|error| failed(error.into()))?;
        taken
    };
    look_at_folders(&pacer)?;
    let set_up = {
        let mut ledger = pacer.ledger().map_err(|error| failed(error.into()))?;
        set_up(&old, &mut target(&pacer, &mut *ledger, &token)).map_err(failed)?
    };
    let zone = zone(SystemClock.now());
    let check = {
        let mut shown = Shown::new(&SystemClock);
        shown.begin("Comparing with the old store…");
        check(&old, pacer.store.as_ref(), pacer.rules(), &zone, &token).map_err(failed)?
    };
    print(&answer(&old, &taken, &set_up, &check))?;
    let code = if check.holds() { 0 } else { DOES_NOT_HOLD };
    Ok((code, set_up.left))
}

fn target<'a>(pacer: &'a Pacer, ledger: &'a mut dyn Ledger, token: &'a InFile) -> Target<'a> {
    Target {
        store: pacer.store.as_ref(),
        ledger,
        rules: pacer.rules(),
        token,
        now: SystemClock.now(),
        at_once: AT_ONCE,
    }
}

/// The file that was named, if one was. `None` for help.
fn read(words: Vec<OsString>) -> Result<Option<Option<PathBuf>>, Failure> {
    let mut words = lexopt::Parser::from_args(words);
    let (mut what, mut file) = (None, None);
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(None),
            Value(word) if what.is_none() => what = Some(word),
            Value(word) if file.is_none() => file = Some(PathBuf::from(word)),
            other => return Err(misused(other.unexpected())),
        }
    }
    match what {
        Some(what) if what == "mac-store" => Ok(Some(file)),
        _ => Err(Failure::misused(
            "There is one thing to import: `pacer import mac-store`.",
        )),
    }
}

/// Everything, as what the transcripts say has to be here before anything else, or it would
/// be taken in twice over.
fn work(pacer: &Pacer, looking: Duration) -> Work<'_> {
    Work {
        agents: &pacer.agents,
        writer: WriterRole::Command,
        changed: None,
        pushed: &[],
        stopping: &NEVER,
        patience: PATIENCE,
        looking,
    }
}

/// Goes by their projects from now on. Also beside a daemon, which would come to it later.
fn look_at_folders(pacer: &Pacer) -> Result<(), Failure> {
    let mut shown = Shown::new(&SystemClock);
    let fresh = pacer
        .engine()
        .catch_up(&work(pacer, LOOKING), &mut |progress| {
            shown.update(progress)
        });
    let why = why_not(&fresh).or_else(|| {
        let left = counted(fresh.folders_left as u64, "folder");
        (fresh.folders_left > 0).then(|| format!("{left} took too long to look at"))
    });
    why.map_or(Ok(()), |why| {
        Err(Failure::no_answer(format!(
            "All that was used is here now, but not what you set up, and nothing is compared with \
             the old store yet: {why}. Run it again later."
        )))
    })
}

/// Why not everything that is new was read.
fn why_not(fresh: &Freshness) -> Option<String> {
    match &fresh.state {
        State::CaughtUp => {
            let failed = fresh
                .sources
                .iter()
                .find_map(|source| source.outcome.as_ref().err());
            failed.map(ToString::to_string)
        }
        State::Daemon | State::OtherCommand => Some("another Pacer is reading them".to_owned()),
        State::NotStored(error) => Some(error.to_string()),
        State::Stopped => Some("it was stopped".to_owned()),
    }
}

fn name(step: Step) -> &'static str {
    match step {
        Step::Folders => "Folders",
        Step::Logins => "Logins",
        Step::Readings => "Limits",
        Step::Requests => "Requests",
    }
}

fn cannot_read(error: &Error, file: &Path) -> Failure {
    let file = file.display();
    Failure::no_answer(match error {
        Error::Old { .. } => format!(
            "The Mac app's store cannot be read at {file}: {error}. If it is somewhere else, name \
             it: `pacer import mac-store FILE`."
        ),
        _ => format!("Nothing was taken in from {file}: {error}."),
    })
}

fn not_stored(error: &Error, pacer: &Pacer, file: &Path) -> Failure {
    match error {
        Error::Store(error) => Failure::no_answer(format!(
            "Not everything was stored: {error}. {} Run it again, and it goes on from there.",
            help(error, &pacer.data.display().to_string())
        )),
        error @ Error::Token(_) => Failure::no_answer(format!(
            "All that was used is here now, but not what you set up: {error}. Run it again."
        )),
        error => cannot_read(error, file),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(line: &str) -> Result<Option<Option<PathBuf>>, Failure> {
        read(line.split_whitespace().map(OsString::from).collect())
    }

    #[test]
    fn the_words_are_read() {
        assert_eq!(asked("mac-store"), Ok(Some(None)));
        assert_eq!(
            asked("mac-store a.sqlite"),
            Ok(Some(Some("a.sqlite".into())))
        );
        assert_eq!(asked("--help"), Ok(None));
        for line in ["", "ccusage", "mac-store a b", "mac-store --all"] {
            let failure = asked(line).expect_err(line);
            assert!(failure.message().ends_with('.'), "{line}");
        }
        assert!(HELP.lines().all(|line| line.chars().count() <= 80));
    }
}
