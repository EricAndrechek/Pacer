//! `pacer import`: what the Mac app kept, once (`core/docs/import-mac.md`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lexopt::prelude::{Long, Short, Value};
use pacer_daemon::TokenFile;
use pacer_domain::TRANSCRIPT;
use pacer_engine::{Freshness, NEVER, State, Work};
use pacer_import_mac::{
    AT_ONCE, Error, Kind, LeftOut, OldStore, Step, Target, Transcripts, check, set_up,
    set_up_desktops, take_in,
};
use pacer_platform_native::SystemClock;
use pacer_ports::{Clock, Ledger, SourceError, WriterRole};
use pacer_source_claude::NO_FOLDER;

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
after it, or has to wait for a transcript that could not be opened. What is
missing is taken in when you run it again.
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

/// How much of the time has gone once all is taken in. Measured with 1.7 million requests and 1.1
/// million rows of limits: 34 seconds, and 35 for the comparison after it.
const TAKEN_IN: f64 = 0.5;
const CHECKING: &str = "Checking that nothing is missing…";

pub struct Ended {
    pub code: u8,
    /// What somebody had set up that is not here.
    pub left: LeftOut,
    /// Why not everything is here, if one sentence can say it.
    pub trouble: Option<String>,
}

pub fn run(words: Vec<OsString>) -> Result<Ended, Failure> {
    let Some(file) = read(words)? else {
        return Ok(Ended {
            code: print(HELP)?,
            left: LeftOut::new(),
            trouble: None,
        });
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

    let mut unread = read_transcripts(&pacer)?;
    // Claude Desktops that only the app knew of have transcripts as well.
    let desktops = {
        let mut ledger = pacer.ledger().map_err(|error| failed(error.into()))?;
        let mut target = target(&pacer, &mut *ledger, &token, Transcripts::Some);
        set_up_desktops(&old, &mut target).map_err(failed)?
    };
    if desktops > 0 {
        unread = read_transcripts(&pacer)?;
    }
    let read = match unread {
        0 => Transcripts::All,
        _ => Transcripts::Some,
    };
    let taken = {
        let mut ledger = pacer.ledger().map_err(|error| failed(error.into()))?;
        let mut target = target(&pacer, &mut *ledger, &token, read);
        let mut shown = Shown::new(&SystemClock);
        let taken = take_in(&old, &mut target, &mut |step, share| {
            let (what, from, to) = part(step);
            shown.at(from + (to - from) * share, what);
        })
        .map_err(failed)?;
        let looking = pacer.engine().look_soon(&mut *ledger);
        looking.map_err(|error| failed(error.into()))?;
        taken
    };
    look_at_folders(&pacer)?;
    let mut set_up = {
        let mut ledger = pacer.ledger().map_err(|error| failed(error.into()))?;
        let mut target = target(&pacer, &mut *ledger, &token, read);
        set_up(&old, &mut target).map_err(failed)?
    };
    if desktops > 0 {
        set_up.stored.insert(Kind::Desktops, desktops);
    }
    let zone = zone(SystemClock.now());
    let check = {
        let mut shown = Shown::new(&SystemClock);
        shown.begin(CHECKING);
        let store = pacer.store.as_ref();
        let mut how_far = |share| shown.at(TAKEN_IN + (1.0 - TAKEN_IN) * share, CHECKING);
        let rules = pacer.rules();
        check(&old, store, rules, &zone, &token, read, &mut how_far).map_err(failed)?
    };
    let waits = !check.holds() && check.is_sound();
    let for_later = waits.then(|| for_later(unread));
    print(&answer(&old, &taken, &set_up, &check, for_later.as_deref()))?;
    Ok(Ended {
        code: if check.holds() { 0 } else { DOES_NOT_HOLD },
        left: set_up.left,
        trouble: for_later,
    })
}

fn target<'a>(
    pacer: &'a Pacer,
    ledger: &'a mut dyn Ledger,
    token: &'a InFile,
    read: Transcripts,
) -> Target<'a> {
    Target {
        store: pacer.store.as_ref(),
        ledger,
        rules: pacer.rules(),
        token,
        read,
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

/// Everything that there is.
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

/// All that they say has to be here before anything else, or it would be taken in twice over.
/// Returns how many files and folders of them there may be that were not read.
fn read_transcripts(pacer: &Pacer) -> Result<u64, Failure> {
    // The folders are looked at later, as there will be more of them then.
    let fresh = catch_up(pacer, Duration::ZERO);
    if let Some(why) = why_not(&fresh) {
        return Err(Failure::no_answer(format!(
            "The transcripts have to be read first, and were not: {why}"
        )));
    }
    let transcripts = fresh.sources.iter();
    let transcripts = transcripts.filter(|it| it.source.as_str() == TRANSCRIPT);
    let passes = transcripts.filter_map(|it| it.outcome.as_ref().ok());
    Ok(passes.map(|pass| pass.unread + pass.gone).sum())
}

/// Also beside a daemon that says it has everything: what this comes upon and cannot open is
/// for this to know.
fn catch_up(pacer: &Pacer, looking: Duration) -> Freshness {
    let mut shown = Shown::new(&SystemClock);
    let work = work(pacer, looking);
    let mut show = |progress| shown.update(progress);
    pacer.engine().catch_up(&work, &mut show)
}

/// Goes by their projects from now on. A daemon would come to it later.
fn look_at_folders(pacer: &Pacer) -> Result<(), Failure> {
    let fresh = catch_up(pacer, LOOKING);
    let why = why_not(&fresh).or_else(|| {
        let left = counted(fresh.folders_left as u64, "folder");
        let is_left = fresh.folders_left > 0;
        is_left.then(|| format!("{left} took too long to look at. Run it again later."))
    });
    why.map_or(Ok(()), |why| {
        Err(Failure::no_answer(format!(
            "All that was used is here now, but not what you set up, and nothing is compared with \
             the old store yet: {why}"
        )))
    })
}

/// Why not everything that is new was read, and what helps.
fn why_not(fresh: &Freshness) -> Option<String> {
    let why = match &fresh.state {
        State::CaughtUp => {
            let mut failed = fresh
                .sources
                .iter()
                .filter_map(|it| it.outcome.as_ref().err());
            // The old store may be all that is left of it.
            let is_nothing = |error: &&SourceError| **error == SourceError::Unavailable(NO_FOLDER);
            match failed.find(|error| !is_nothing(error))? {
                SourceError::Unavailable(why) => {
                    return Some(format!("{why}. Run it again once it can be read."));
                }
                error => error.to_string(),
            }
        }
        State::Daemon | State::OtherCommand => "another Pacer is reading them".to_owned(),
        State::NotStored(error) => error.to_string(),
        State::Stopped => "it was stopped".to_owned(),
    };
    Some(format!("{why}. Run it again later."))
}

/// For the rows that are left until then.
fn for_later(unread: u64) -> String {
    let what = match unread {
        1 => "One file or folder of transcripts".to_owned(),
        more => format!("{} files or folders of transcripts", grouped(more)),
    };
    format!(
        "{what} could not be opened, and what the old store has without an id may be in there. \
         Run it again once that can be opened, and do not delete the old store before."
    )
}

/// What a step is for whoever waits, and from where to where it is of all that there is to do.
fn part(step: Step) -> (&'static str, f64, f64) {
    match step {
        Step::Folders => ("Copying your folders and accounts…", 0.0, 0.01),
        Step::Logins => ("Copying your folders and accounts…", 0.01, 0.11),
        Step::Readings => ("Copying how full your limits were…", 0.11, 0.26),
        Step::Known => ("Copying your requests…", 0.26, 0.4),
        Step::Requests => ("Copying your requests…", 0.4, 0.45),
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
