//! What this program tells the people who make it: that it crashed, that something is wrong,
//! and once a day how it is used (`core/docs/reports.md`). What may be in a message is in
//! the crate `pacer-reports`; here is what knows this program.
//!
//! Only the daemon sends ([`running`]). Everything else leaves a line for it, and where
//! nothing can be sent, as in every build but our releases, not even that. Nor in Pacer.app
//! before the app has carried its own switches into the settings ([`is_carried`]).

mod command;
mod day;
mod hook;
mod running;
mod switches;
#[cfg(feature = "self-update")]
mod update;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use pacer_domain::UtcMs;
use pacer_domain::gate::{End, Resumed};
use pacer_platform_native::process::{Stopwatch, is_virtual, libc_of_system};
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, StoreError};
use pacer_reports::consent::{Consent, turned_off_by};
use pacer_reports::feedback::Feedback;
use pacer_reports::machine::Machine;
use pacer_reports::notes::{Note, Ran, look, note as write};
use pacer_reports::posthog::PostHog;
use pacer_reports::problem::{Noticed, Problem};
use pacer_reports::reporter::{Teller, Where};
use pacer_reports::sentry::Sentry;
use pacer_reports::state::Kept;
use pacer_reports::words::{ClaudeModel, Command, PauseEnd, Timed, Verdict, Version};

use crate::gate::Passed;
use crate::open::{VERSION, trial};

pub use command::{forget, has_switch_on, is_told, run, turn_off};
pub use running::Telling;
pub use switches::{Told, follow_store, follow_switch, lower};
#[cfg(feature = "self-update")]
pub use update::update_failed;

/// In Pacer's data folder.
const FOLDER: &str = "reports";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// This run of the program.
struct Run {
    command: Command,
    clock: Stopwatch,
}

static RUN: OnceLock<Run> = OnceLock::new();

/// Called first of all: what goes wrong before is not told.
pub fn begin() {
    if addresses().is_nowhere() {
        return;
    }
    let word = std::env::args_os().nth(1).unwrap_or_default();
    let run = RUN.get_or_init(|| Run {
        command: Command::of(&word.to_string_lossy()),
        clock: Stopwatch::start(),
    });
    hook::watch(run);
}

/// Called last of all, with what the program ends with.
pub fn end(code: u8) {
    // What the app does at each of its starts is nothing that somebody used.
    let run = RUN
        .get()
        .filter(|run| !run.command.is_other() && !is_asked_by_app());
    let Some(run) = run else {
        return;
    };
    let is_timed = !Timed::of(run.command.word()).is_other();
    note(&Note::Ran(Ran {
        command: run.command,
        exit: code,
        ms: is_timed.then(|| run.clock.ms()),
    }));
}

/// A command that the daemon ran for the small program a session starts instead of the whole
/// one (`pacer-gate`): told as [`end`] tells the run of a program, by what that one was started
/// with (`variable`), and with the time the daemon took from being asked to the end.
pub fn handed_on(word: &str, code: u8, ms: u64, variable: &dyn Fn(&str) -> Option<OsString>) {
    // As [`begin`]: where nothing can be sent, nothing is noted either.
    if addresses().is_nowhere() {
        return;
    }
    let command = Command::of(word);
    let is_asked_by_app = variable("PACER_ASKED_BY").is_some_and(|who| who == "app");
    if command.is_other() || is_asked_by_app {
        return;
    }
    let is_timed = !Timed::of(command.word()).is_other();
    let note = Note::Ran(Ran {
        command,
        exit: code,
        ms: is_timed.then_some(ms),
    });
    let Some(folder) = crate::open::locations().ok().map(|here| folder(&here)) else {
        return;
    };
    let consent = match off_by(variable) {
        Some(_) => Consent::NONE,
        None => addresses().of(Consent::holding(&folder, is_in_app())),
    };
    if consent.usage {
        let _ = write(&folder, &note);
    }
}

/// Somebody who waited out a pause goes on, or not.
pub fn pause_ended(end: &End) {
    let word = match end {
        // There was none.
        End::Room => return,
        End::Resumed(Resumed::Reset { .. }) => "reset",
        End::Resumed(Resumed::Fell { .. }) => "fell",
        End::Resumed(Resumed::Accepted { .. }) => "accepted",
        // To another login, or to another model.
        End::Resumed(
            Resumed::Switched { .. } | Resumed::RoomOnNew { .. } | Resumed::OtherModel { .. },
        ) => "switched",
        End::TooFar(_) => "too-far",
        End::Unconfirmed(_) => "unconfirmed",
        End::Unread(_) => "unread",
    };
    note(&Note::Pause(PauseEnd::of(word)));
}

/// Passes on what somebody says of Pacer. `verdict` is what their last gate said, if
/// anything.
pub fn feedback(text: &str, verdict: Option<&str>) -> Passed {
    let here = crate::open::locations().ok();
    let Some((here, version)) = here.zip(version()) else {
        return Passed::ToNobody;
    };
    let folder = folder(&here);
    if !consent(&folder).crashes {
        return Passed::ToNobody;
    }
    let now = SystemClock.now();
    let home = here.home.to_string_lossy();
    let verdict = verdict.map(Verdict::of);
    let Some(said) = Feedback::new((now, version), text, verdict, &home) else {
        return Passed::ToNobody;
    };
    let state = Kept::new(folder.clone()).look();
    let noted = look(&folder, state.taken).into_iter();
    let noted = noted
        .filter(|note| matches!(note, Note::Feedback(_)))
        .count();
    if !state.takes_feedback(noted, now) {
        return Passed::NotToday;
    }
    match write(&folder, &Note::Feedback(said)) {
        Ok(()) => Passed::ToTheDaemon,
        // It has not run yet, or there is no room.
        Err(_) => Passed::ToNobody,
    }
}

/// What somebody says as it can be told to others: what is sent to us goes through the same.
#[allow(
    clippy::unnecessary_wraps,
    reason = "a build without this code has nothing to clean with"
)]
pub fn clean(text: &str, home: &str) -> Option<String> {
    Some(pacer_reports::scrub::scrub(text, home))
}

pub fn store_failed(error: &StoreError) {
    // A command is taking something in. Nothing is wrong.
    if !matches!(error, StoreError::Busy(_)) {
        problem(error.into());
    }
}

/// Said by this process once a day, as many of them are noticed every few seconds. The same
/// is made sure of again where they are sent, for all processes together.
fn problem(problem: Problem) {
    static SAID: Mutex<BTreeMap<&str, UtcMs>> = Mutex::new(BTreeMap::new());
    let Some(version) = version() else {
        return;
    };
    let at = SystemClock.now();
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    let last = said.get(problem.key());
    if last.is_some_and(|last| (last.0..last.0 + DAY_MS).contains(&at.0)) {
        return;
    }
    said.insert(problem.key(), at);
    note(&Note::Problem(Noticed {
        at,
        version,
        problem,
    }));
}

/// A model that a fresh price list still does not have. Not once a day like the rest: each
/// model is told once, and the one who sends keeps which (`State`), so this may be called
/// again for the same one after a restart.
pub fn unpriced_model(model: ClaudeModel) {
    let Some(version) = version() else {
        return;
    };
    note(&Note::Problem(Noticed {
        at: SystemClock.now(),
        version,
        problem: Problem::UnpricedModel { model },
    }));
}

/// A line for the daemon, where somebody will take it. Nothing is wrong when that fails: it
/// is not what anybody started this program for.
fn note(note: &Note) {
    let Some(folder) = crate::open::locations().ok().map(|here| folder(&here)) else {
        return;
    };
    let consent = consent(&folder);
    let is_wanted = match note.is_of_crashes() {
        true => consent.crashes,
        false => consent.usage,
    };
    if is_wanted {
        let _ = write(&folder, note);
    }
}

fn folder(here: &Locations) -> PathBuf {
    here.data.join(FOLDER)
}

/// The variable of this process for which it tells nothing.
pub fn off_by_variable() -> Option<&'static str> {
    off_by(|name| std::env::var_os(name))
}

/// The same of other variables than this process's own.
pub fn off_by(variable: impl Fn(&str) -> Option<OsString>) -> Option<&'static str> {
    turned_off_by(variable)
}

/// What this program may send and has an address for.
fn consent(folder: &std::path::Path) -> Consent {
    match off_by_variable() {
        Some(_) => Consent::NONE,
        None => addresses().of(Consent::holding(folder, is_in_app())),
    }
}

/// What the two switches say. Where nobody turned either, both are on, in the app too.
fn switches(folder: &std::path::Path) -> Consent {
    Consent::read(folder)
}

/// Whether the switches hold here yet. The program in the Mac app sends nothing until the app
/// has carried its own into the settings, or found that it had none to carry: somebody may
/// have said no to an older app, which only the app knows, and this program would send before
/// it is told. Everywhere else they hold from the start.
pub fn is_carried(here: &Locations) -> bool {
    !is_in_app() || pacer_reports::consent::is_carried(&folder(here))
}

/// The app has carried them, `PUT /v1/reports/carried`. Nothing to do outside an app.
pub fn carry(here: &Locations) -> std::io::Result<()> {
    if !is_in_app() {
        return Ok(());
    }
    let folder = folder(here);
    pacer_platform_native::files::make_folder(&folder)?;
    pacer_reports::consent::carry(&folder)
}

/// Whether the Mac app started this, and nobody at a terminal (`PacerProgram` in its code).
fn is_asked_by_app() -> bool {
    std::env::var_os("PACER_ASKED_BY").is_some_and(|who| who == "app")
}

/// Asked once, as the app may be replaced while this runs.
fn is_in_app() -> bool {
    static IS_IN_APP: OnceLock<bool> = OnceLock::new();
    *IS_IN_APP.get_or_init(crate::update::is_in_app)
}

/// Cargo takes no other versions than those that can be read.
fn version() -> Option<Version> {
    Version::read(VERSION)
}

/// Where this build sends to. What it was not given when it was built it does not have, and
/// there is no place to set it later.
fn addresses() -> Where {
    let given = |name: &str, built: Option<&str>| {
        let tried = trial(name);
        tried
            .or_else(|| built.map(str::to_owned))
            .unwrap_or_default()
    };
    let token = given("POSTHOG_TOKEN", option_env!("PACER_POSTHOG_TOKEN"));
    let host = given("POSTHOG_HOST", option_env!("PACER_POSTHOG_HOST"));
    Where {
        sentry: Sentry::read(&given("SENTRY_DSN", option_env!("PACER_SENTRY_DSN"))),
        posthog: PostHog::read(&token, &host),
    }
}

/// Where a test wants to see what happens when this goes wrong: `PACER_TEST_PANIC=errands`,
/// or `zone in guest` for what more than one thread does.
pub fn trial_panic(here: &str) {
    let is_here = |there: String| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or_default();
        there == here || there == format!("{here} in {name}")
    };
    if trial("PANIC").is_some_and(is_here) {
        // As a mistake with somebody's data would look.
        let list = [here.len()];
        let _ = list[std::hint::black_box(here.len() + 1)];
    }
}

fn teller(here: &Locations) -> Option<Teller> {
    let app = trial("APP_VERSION");
    let app = app.as_deref().or(option_env!("PACER_APP_VERSION"));
    Some(Teller {
        to: addresses(),
        version: version()?,
        machine: Machine {
            app_version: app.and_then(Version::read),
            ..Machine::of(&crate::setup::machine(), libc_of_system(), is_virtual())
        },
        waits_for_app: is_in_app(),
        home: here.home.to_string_lossy().into_owned(),
    })
}
