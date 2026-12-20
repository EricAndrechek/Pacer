//! `pacer setup`: connects Pacer to Claude Code, and has it kept up to date in the
//! background where the system can do that.
//!
//! Nothing under a folder of Claude Code's is written by any other command, nor by this
//! one without somebody having seen it and said yes, or having said `--yes`. What it
//! does is kept in a record (`record`) and can be taken back (`remove`).
//!
//! `plan` looks and decides, `say` shows it (`answer` to a program), `apply` does it.

mod alerts;
mod answer;
mod apply;
pub mod carried;
mod claude;
mod differs;
mod environment;
mod fence;
mod folder;
mod listed;
mod mark;
mod options;
mod plan;
mod record;
mod remove;
mod requests;
mod say;
mod service;
mod startup;
mod trouble;

use std::ffi::OsString;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use std::os::unix::fs::MetadataExt;

use pacer_domain::{Evidence, MachineObservation, UtcMs, WriterId};
use pacer_engine::Work;
use pacer_platform_native::files::user;
use pacer_platform_native::{Locations, SystemClock, ThisHost, background};
use pacer_ports::{Clock, Host, Views, WriterRole};
use pacer_source_claude::PLUGIN_USAGE;
use pacer_store_sqlite::SqliteStore;
use pacer_update::Version;

use crate::open::{INBOX, Pacer, VERSION};
use crate::{Failure, print};

pub use claude::{Claude, Settings};
pub use differs::{Differs, quoted};
pub use folder::doubt as folder_doubt;
pub use plan::{elsewhere, is_silent};
pub use record::{Record, refresh};
pub use requests::{Other, address, headers};
pub use say::ANSWERS_ARE_KEPT;
#[cfg(test)]
pub use service::NO_PROGRAM;
pub use service::{
    LOG_FILE, NAME as SERVICE, RESTART, STARTS, WITHIN, is_in_app, is_kept_by_app, keep_log_short,
    log_command, manager, on_path, other_on_path, own_path, typed_out,
};
pub use trouble::{has_no_program, why as why_it_ended};

/// What this computer is, as the store has it.
pub fn machine() -> MachineObservation {
    ThisHost::new(VERSION).look(&WriterId::new("pacer"), SystemClock.now())
}

/// A Linux within Windows ends with its last window, whatever systemd is told.
pub fn is_in_windows() -> bool {
    machine().kind.as_deref() == Some("wsl")
}

/// Where setup works.
pub struct Here {
    pub places: Locations,
    /// Pacer's folder.
    pub data: PathBuf,
    outside: AtomicBool,
}

impl Here {
    pub fn find() -> Result<Self, Failure> {
        let places = crate::open::locations()?;
        Ok(Self {
            data: places.data.clone(),
            outside: AtomicBool::new(false),
            places,
        })
    }

    pub fn inbox(&self) -> PathBuf {
        self.data.join(INBOX)
    }

    /// As people write it: below the home folder as `~/…`. Elsewhere the whole path, which
    /// is what somebody who is to act on it needs ([`printed_outside_home`]).
    pub fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.places.home) {
            Ok(inside) if inside.as_os_str().is_empty() => "~".to_owned(),
            Ok(inside) => format!("~/{}", inside.display()),
            Err(_) => {
                self.outside.store(true, Ordering::Relaxed);
                path.display().to_string()
            }
        }
    }

    /// Whether a path outside the home folder was written out in full.
    pub fn printed_outside_home(&self) -> bool {
        self.outside.load(Ordering::Relaxed)
    }

    /// Not where the plugin looks without being told.
    pub fn is_moved(&self) -> bool {
        self.data != Locations::default_data(&self.places.home)
    }

    /// [`heard`], with what waits in the inbox. `None` also when there is no store:
    /// asking must not make one.
    fn heard(&self) -> Option<Heard> {
        heard(self.take_in_inbox()?.as_ref(), SystemClock.now())
    }

    /// Stores the readings that wait, and only those.
    fn take_in_inbox(&self) -> Option<Arc<SqliteStore>> {
        if !Pacer::has_store(&self.data) {
            return None;
        }
        let pacer = Pacer::for_limits(Arc::new(SystemClock)).ok()?;
        pacer.catch_up(&Work {
            agents: &pacer.agents,
            writer: WriterRole::Command,
            changed: None,
            pushed: &[],
            patience: Duration::from_secs(2),
            looking: Duration::ZERO,
            stopping: &AtomicBool::new(false),
        });
        Some(pacer.store)
    }
}

/// The last that the plugin or the step told of an answer, with limits or without.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Heard {
    pub at: UtcMs,
    /// Claude Code keeps the answers from the plugin ([`say::ANSWERS_ARE_KEPT`]).
    pub answers_are_kept: bool,
}

pub fn heard(views: &dyn Views, now: UtcMs) -> Option<Heard> {
    let readings = views.latest_limits(None, now).ok()?.value;
    let links = views.account_links().ok()?.value;
    // Not what transcripts and the notes beside them say of a session.
    let from_sessions = links
        .iter()
        .filter(|link| link.evidence == Evidence::Response);
    let links = from_sessions.map(|link| Heard {
        at: link.at,
        answers_are_kept: false,
    });
    let readings = readings.iter().filter(|it| it.session.is_some());
    let readings = readings.map(|reading| Heard {
        at: reading.at,
        answers_are_kept: reading.source.as_str() == PLUGIN_USAGE,
    });
    links.chain(readings).max()
}

pub fn run(words: Vec<OsString>) -> Result<u8, Failure> {
    let Some(options) = options::read(words)? else {
        return print(&options::help());
    };
    if options.alerts == Some(true) && is_in_app() {
        // macOS asks in the name of the app, which it knows by the path of the program, and a
        // shell has a link to it. If that cannot be done it is said with the alerts.
        let _ = background::by_its_real_path();
    }
    // First, as what other commands say of root has a way out that setup does not have.
    is_own(&crate::open::find_places()?.home)?;
    let here = find_with_its_service()?;
    fence::check(&here.places.home)?;
    // Taking back is never refused: what was put there has to come out.
    if !options.remove {
        folder::check(&here)?;
    }
    let record = Record::read(&here.data).map_err(|error| {
        Failure::no_answer(format!("{} cannot be read: {error}.", here.data.display()))
    })?;
    if options.remove {
        return take_back(&here, options.yes, record.as_ref());
    }

    if let Some(newer) = newer_than_this(record.as_ref()).filter(|_| !options.downgrade) {
        return Err(Failure::no_answer(format!(
            "This is Pacer {VERSION}, and what setup put in place before is of {newer}. Setup \
             would put the older ones back. `pacer update` brings this program up to date; \
             `pacer setup --downgrade` puts the older ones back on purpose."
        )));
    }
    if options.json {
        return answer::run(&here, options, record.as_ref());
    }
    let plan = find(&here, options, record.as_ref());
    let will_ask = plan.can_offer_agents && !options.yes && is_at_terminal();
    let left = if plan.is_empty() {
        note_declined(&here, &plan, record.as_ref());
        print(&say::fine(&here, &plan))?;
        let left = u8::from(plan.leaves_work()) * 2;
        left.max(say_of_alerts(options.alerts.map(alerts::turn))?)
    } else {
        print(&say::plan(&here, &plan, will_ask).done())?;
        match agreed(options.yes, say::ASK)? {
            Answer::Yes => {}
            Answer::No => {
                if plan.step.is_some() {
                    remember(&here.data, |record| record.step_declined = true);
                }
                return print("Nothing was changed.\n");
            }
            Answer::Nobody => {
                print(say::NOBODY_TO_ASK)?;
                return Ok(2);
            }
        }
        // Before the rest: that ends with a daemon, which then goes by it from the start.
        let alerts = options.alerts.map(alerts::turn);
        let done = apply::apply(&here, &plan, SystemClock.now())?;
        print(&format!("\n{}", say::done(&here, &plan, &done)))?;
        let left = say_of_alerts(alerts)?;
        match done.silent {
            // For a script, which would go on as if all were well.
            Some(_) => 1,
            None if done.is_all() && !plan.leaves_work() => left,
            None => 2,
        }
    };
    if will_ask {
        offer_agents(&here, options)?;
    }
    Ok(left)
}

/// The exit code for it alone.
fn say_of_alerts(told: Option<alerts::Told>) -> Result<u8, Failure> {
    let Some(told) = told else {
        return Ok(0);
    };
    print(&told.text)?;
    Ok(u8::from(!told.is_all) * 2)
}

/// Where setup works: where this shell says, and in what it does not say, where the service
/// works that an earlier setup put there. Where doctor looks too: what it sends somebody to
/// setup for, setup has to find.
pub fn find_with_its_service() -> Result<Here, Failure> {
    let of_this_shell = crate::open::locations()?;
    match service::passed_on(&of_this_shell) {
        Ok(passed_on) => crate::open::also(passed_on.kept()),
        // Or it would be set up for another place than the service is in.
        Err(why) if service::written(&of_this_shell).is_some() => {
            return Err(Failure::no_answer(format!(
                "Nothing was changed: {why}. Set it to something else, or to nothing."
            )));
        }
        // It is said where the service would be.
        Err(_) => {}
    }
    Here::find()
}

/// The version of the copies in the data folder, if it is a newer one than this program.
fn newer_than_this(record: Option<&Record>) -> Option<String> {
    let theirs = record?.copies.version.as_str();
    let (theirs_parsed, ours) = (
        theirs.parse::<Version>().ok()?,
        VERSION.parse::<Version>().ok()?,
    );
    (theirs_parsed > ours).then(|| theirs.to_owned())
}

/// What there is to do now.
fn find(here: &Here, options: options::Options, record: Option<&Record>) -> plan::Plan {
    let claude = Claude::find(here);
    plan::make(here, options, &claude, record, SystemClock.now(), || {
        here.heard()
    })
}

/// A question of its own, after the rest is done and only once: pausing work is another
/// thing than counting it.
fn offer_agents(here: &Here, options: options::Options) -> Result<(), Failure> {
    let with_agents = options::Options {
        agents: Some(true),
        ..options
    };
    let record = Record::read(&here.data).unwrap_or_default();
    let plan = find(here, with_agents, record.as_ref());
    let is_change = |need: &claude::Need| matches!(need, claude::Need::Change { .. });
    if !plan.settings.iter().any(|(_, _, need)| is_change(need)) {
        return Ok(());
    }
    if !matches!(agreed(false, &say::offer_agents(here, &plan))?, Answer::Yes) {
        remember(&here.data, |record| record.agents_declined = true);
        return print(say::AGENTS_OFF).map(drop);
    }
    let done = apply::apply(here, &plan, SystemClock.now())?;
    if done.is_all() {
        print(say::AGENTS_ON)?;
    } else {
        print(&format!("\n{}", say::done(here, &plan, &done)))?;
    }
    Ok(())
}

fn take_back(here: &Here, yes: bool, record: Option<&Record>) -> Result<u8, Failure> {
    let plan = remove::plan(here, &plan::places(here), record);
    if plan.is_empty() {
        return print(&say::not_set_up());
    }
    print(&say::remove(here, &plan).done())?;
    if plan.is_only_by_hand() {
        return Ok(2);
    }
    match agreed(yes, say::ASK)? {
        Answer::Yes => {}
        Answer::No => return print("Nothing was changed.\n"),
        Answer::Nobody => {
            print(&say::NOBODY_TO_ASK.replace("setup --yes", "setup --remove --yes"))?;
            return Ok(2);
        }
    }
    let done = remove::remove(here, &plan)?;
    print(&format!("\n{}", say::removed(here, &plan, &done)))?;
    let by_hand = |it: &remove::Settings| matches!(it.back, remove::Back::ByHand { .. });
    let is_all = done.is_all() && !plan.settings.iter().any(by_hand);
    Ok(u8::from(!is_all) * 2)
}

enum Answer {
    Yes,
    No,
    /// Only a person at a terminal can say yes, and not whatever a pipe holds.
    Nobody,
}

fn is_at_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

fn agreed(yes: bool, question: &str) -> Result<Answer, Failure> {
    if yes {
        return Ok(Answer::Yes);
    }
    if !is_at_terminal() {
        return Ok(Answer::Nobody);
    }
    print(question)?;
    let mut answer = String::new();
    let read = io::stdin().read_line(&mut answer);
    if !matches!(read, Ok(length) if length > 0) {
        // The end of the input leaves the cursor behind the question.
        let _ = writeln!(io::stdout());
    }
    let answer = answer.trim().to_lowercase();
    Ok(if answer == "y" || answer == "yes" {
        Answer::Yes
    } else {
        Answer::No
    })
}

/// Of a setup that has nothing else to do.
fn note_declined(here: &Here, plan: &plan::Plan, record: Option<&Record>) {
    let before = record.map(|it| (it.requests_declined, it.limits_declined));
    let wanted = (plan.requests_declined, plan.limits_declined);
    if before.unwrap_or_default() != wanted {
        remember(&here.data, |record| {
            (record.requests_declined, record.limits_declined) = wanted;
        });
    }
}

/// So that nothing is offered twice. What was shown as the plan is shown each time setup is
/// asked for, as it would be strange if it were not.
fn remember(data: &Path, what: impl FnOnce(&mut Record)) {
    if let Ok(Some(_only)) = record::only_one(data) {
        let mut record = Record::read(data).ok().flatten().unwrap_or_default();
        what(&mut record);
        // It is offered again if this fails.
        let _ = record.write(data);
    }
}

/// With `sudo` the home folder can stay the person's, and what root writes there they
/// could not change or delete.
fn is_own(home: &Path) -> Result<(), Failure> {
    let owner = fs::metadata(home).map(|found| found.uid());
    match owner {
        Ok(owner) => crate::open::not_root_in_a_home_of_another(home, owner, user()),
        Err(error) => Err(Failure::no_answer(format!(
            "Your home folder {} cannot be used: {error}.",
            home.display()
        ))),
    }
}

/// Where a test ends the program, to see what a power cut leaves behind.
fn moment(_name: &str) {
    #[cfg(debug_assertions)]
    if std::env::var("PACER_TEST_END_AT").is_ok_and(|moment| moment == _name) {
        pacer_platform_native::signals::kill_self();
    }
}

/// Whether a test has set this, as for a background service where nothing could run one.
/// Never in a build that anybody gets.
fn is_test(name: &str) -> bool {
    cfg!(debug_assertions) && std::env::var_os(name).is_some()
}
