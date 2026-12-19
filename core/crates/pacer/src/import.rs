//! `pacer import`: what the Mac app kept, once (`core/docs/import-mac.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lexopt::prelude::{Long, Short, Value};
use pacer_engine::{Freshness, NEVER, State, Work};
use pacer_import_mac::{
    AT_ONCE, Check, Error, Held, Landed, OldStore, Step, TakenIn, Target, Why, check, take_in,
};
use pacer_platform_native::SystemClock;
use pacer_ports::{Clock, WriterRole};

use crate::args::misused;
use crate::open::{Pacer, help, locations};
use crate::progress::Shown;
use crate::usage::{grouped, zone};
use crate::{Failure, print};

const HELP: &str = "\
pacer import mac-store [FILE]: takes in what only the Mac app's old store knows
any more, and checks that all of it arrived.

That is requests whose transcripts are gone, how full the limits were, who was
logged in, and where folders had their repositories. Transcripts are read
first, and what they say counts. Settings are not taken in.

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
/// Thousands of folders, of which most are gone.
const LOOKING: Duration = Duration::from_secs(60);

pub fn run(words: Vec<OsString>) -> Result<u8, Failure> {
    let Some(file) = read(words)? else {
        return print(HELP);
    };
    let file = match file {
        Some(file) => file,
        None => locations()?.home.join(PLACE),
    };
    // Before a store is made for it.
    let old = OldStore::open(&file).map_err(|error| cannot_read(&error, &file))?;
    let pacer = Pacer::for_usage()?;
    let failed = |error| not_stored(&error, &pacer, &file);

    // The folders are looked at later, as there will be more of them then.
    let fresh = pacer.catch_up(&work(&pacer, Duration::ZERO));
    if let Some(why) = why_not(&fresh) {
        return Err(Failure::no_answer(format!(
            "The transcripts have to be read first, and were not: {why}. Run it again later."
        )));
    }
    let taken = {
        let mut ledger = pacer.ledger().map_err(|error| failed(error.into()))?;
        let mut target = Target {
            store: pacer.store.as_ref(),
            ledger: &mut *ledger,
            rules: pacer.rules(),
            at_once: AT_ONCE,
        };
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
    let zone = zone(SystemClock.now());
    let check = {
        let mut shown = Shown::new(&SystemClock);
        shown.begin("Comparing with the old store…");
        check(&old, pacer.store.as_ref(), pacer.rules(), &zone).map_err(failed)?
    };
    print(&answer(&old, &taken, &check))?;
    Ok(if check.holds() { 0 } else { DOES_NOT_HOLD })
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
    why_not(&fresh).map_or(Ok(()), |why| {
        Err(Failure::no_answer(format!(
            "All was taken in, and not yet compared with the old store: {why}. Run it again later."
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
        error => cannot_read(error, file),
    }
}

fn answer(old: &OldStore, taken: &TakenIn, check: &Check) -> String {
    let mut lines = vec![];
    let lacks = old.lacks();
    if !lacks.is_empty() {
        let lacks = lacks.join(", ");
        lines.push(format!(
            "The file is of an older app and does not have: {lacks}."
        ));
    }
    if taken.went_on {
        lines.push("Went on where the last run was stopped.".to_owned());
    }
    lines.push(format!(
        "Taken in: {}, {}, {} and {}.",
        counted(taken.requests.added, "request"),
        counted(taken.readings.added, "reading of limits"),
        counted(taken.links.added, "login"),
        counted(taken.folders.added, "folder"),
    ));
    lines.push(String::new());
    lines.extend(requests(check));
    lines.push(held("Minutes of limits", check.readings));
    if check.unnamed > 0 {
        let rows = counted(check.unnamed, "row");
        lines.push(format!("  {rows} of limits say no share or no name"));
    }
    lines.push(held("Logins", check.links));
    lines.push(held("Folders", check.folders));
    lines.push(String::new());
    lines.extend(worked_out(check));
    lines.push(String::new());
    lines.push(match check.holds() {
        true => "Everything is here that should be.".to_owned(),
        false => {
            "Something is missing or wrong, so do not delete the old store. Run it again: what \
                  is missing is then taken in."
                .to_owned()
        }
    });
    lines.join("\n") + "\n"
}

fn requests(check: &Check) -> Vec<String> {
    let requests = &check.requests;
    let mut lines = vec![format!(
        "{:<18} {} there, {} the same here",
        "Requests",
        grouped(requests.there),
        grouped(requests.same())
    )];
    let left = requests.left.iter().map(|(why, rows)| {
        let why = match why {
            Why::MadeUp => "left out: no model was asked",
            Why::MayBeKnown => "left out: without an id, and their transcript is here",
            Why::Twice => "left out: without an id, and like another one",
            Why::Unreadable => "left out: they say what cannot be",
        };
        (*rows, why)
    });
    let others = [
        (
            requests.moved,
            "that a transcript or telemetry tells the same, only at another time",
        ),
        (
            requests.otherwise,
            "that a transcript or telemetry tells otherwise, which counts",
        ),
        (requests.missing, "MISSING"),
        (requests.wrong, "WRONG"),
        (requests.less, "COUNTED FOR LESS THAN THE APP HAD"),
        (requests.more, "COUNTED FOR MORE THAN ANYBODY SAYS"),
        (
            requests.uneven,
            "DAYS OF A MODEL AND ACCOUNT THAT DO NOT COME OUT EVEN",
        ),
        (requests.newer, "only here: newer"),
        (requests.never_read, "only here: the app never read them"),
        (
            requests.of_another_file,
            "only here: from another file of the app's",
        ),
    ];
    let all = left.chain(others).filter(|(rows, _)| *rows > 0);
    lines.extend(all.map(|(rows, what)| format!("  {} {what}", grouped(rows))));
    lines
}

fn held(what: &str, held: Held) -> String {
    let Held {
        there,
        missing,
        wrong,
    } = held;
    let there = grouped(there);
    match (missing, wrong) {
        (0, 0) => format!("{what:<18} {there} there, all here"),
        _ => format!(
            "{what:<18} {there} there, {} MISSING, {} WRONG",
            grouped(missing),
            grouped(wrong)
        ),
    }
}

/// What can be told better at any time, and fails nothing.
fn worked_out(check: &Check) -> Vec<String> {
    let cost = &check.cost;
    let mut lines = vec![format!(
        "{:<18} {} of {} days of a model cost the same, ${:.2} here and ${:.2} there; {} count \
         other tokens",
        "Cost",
        grouped(cost.compared - cost.differ),
        grouped(cost.compared),
        cost.here,
        cost.there,
        grouped(cost.not_compared),
    )];
    if cost.unpriced > 0 {
        let requests = counted(cost.unpriced, "request");
        lines.push(format!("  {requests} without a price here"));
    }
    let whose = &check.whose;
    lines.push(format!(
        "{:<18} {} requests of the same one, {} of another, {} of nobody known here, {} of \
         nobody known there",
        "Accounts",
        grouped(whose.same),
        grouped(whose.another),
        grouped(whose.nobody_here),
        grouped(whose.nobody_there),
    ));
    let projects = Projects::of(&check.projects);
    lines.push(format!(
        "{:<18} {} there: {} are one here too, {} are together with others, {} are in several, \
         {} in none",
        "Projects",
        grouped(check.projects.len() as u64),
        grouped(projects.same),
        grouped(projects.joined),
        grouped(projects.split),
        grouped(projects.none),
    ));
    lines
}

/// How the app's projects are found again.
#[derive(Debug, Default, PartialEq, Eq)]
struct Projects {
    /// All of it is in one project here, which has nothing of another one of the app's.
    same: u64,
    /// In one, with others.
    joined: u64,
    split: u64,
    none: u64,
}

impl Projects {
    fn of(map: &BTreeMap<String, BTreeMap<Landed, u64>>) -> Self {
        let mut sources: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for (project, landed) in map {
            for here in landed.keys().flatten() {
                sources.entry(here).or_default().insert(project);
            }
        }
        let mut found = Self::default();
        for landed in map.values() {
            let mut here = landed.keys().flatten();
            match (here.next(), here.next()) {
                (None, _) => found.none += 1,
                (Some(_), Some(_)) => found.split += 1,
                (Some(only), None) if sources[only].len() > 1 => found.joined += 1,
                (Some(_), None) => found.same += 1,
            }
        }
        found
    }
}

/// `1 request`, `1,234 requests`
fn counted(number: u64, what: &str) -> String {
    let many = match what.split_once(' ') {
        Some((what, of)) => format!("{what}s {of}"),
        None => format!("{what}s"),
    };
    format!(
        "{} {}",
        grouped(number),
        if number == 1 { what } else { &many }
    )
}

#[cfg(test)]
mod tests {
    use pacer_domain::ProjectId;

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

    #[test]
    fn projects_are_counted_once_each() {
        let map = [
            ("same", vec![Some("a")]),
            ("one-clone", vec![Some("b")]),
            ("another-clone", vec![Some("b")]),
            ("split", vec![Some("c"), Some("d"), None]),
            ("none", vec![None]),
        ];
        let map = map.into_iter().map(|(project, landed)| {
            let landed = landed.into_iter().map(|it| (it.map(ProjectId::new), 1));
            (project.to_owned(), landed.collect())
        });
        let expected = Projects {
            same: 1,
            joined: 2,
            split: 1,
            none: 1,
        };
        assert_eq!(Projects::of(&map.collect()), expected);
    }

    #[test]
    fn one_is_one() {
        assert_eq!(counted(1, "reading of limits"), "1 reading of limits");
        assert_eq!(
            counted(1234, "reading of limits"),
            "1,234 readings of limits"
        );
    }
}
