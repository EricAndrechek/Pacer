//! `pacer setup`: connects Pacer to Claude Code, and has it kept up to date in the
//! background where the system can do that.
//!
//! Nothing under a folder of Claude Code's is written by any other command, nor by this
//! one without somebody having seen it and said yes, or having said `--yes`. What it
//! does is kept in a record (`record`) and can be taken back (`remove`).
//!
//! `plan` looks and decides, `say` shows it, `apply` does it.

mod apply;
pub mod carried;
mod claude;
mod fence;
mod options;
mod plan;
mod record;
mod remove;
mod say;
mod service;

use std::ffi::OsString;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use std::os::unix::fs::MetadataExt;

use pacer_domain::UtcMs;
use pacer_engine::Work;
use pacer_platform_native::files::user;
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, Store, Views, WriterRole};
use pacer_source_claude::Inbox;
use pacer_store_sqlite::SqliteStore;

use crate::open::Pacer;
use crate::{Failure, print};

pub use claude::{Claude, Settings};
pub use plan::{elsewhere, is_silent, places};
pub use record::{Record, refresh};
pub use service::NAME as SERVICE;

/// Where setup works.
pub struct Here {
    pub places: Locations,
    /// Pacer's folder.
    pub data: PathBuf,
}

impl Here {
    pub fn find() -> Result<Self, Failure> {
        let places = crate::open::locations()?;
        Ok(Self {
            data: places.data.clone(),
            places,
        })
    }

    pub fn inbox(&self) -> PathBuf {
        self.data.join("inbox")
    }

    /// As people write it.
    pub fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.places.home) {
            Ok(inside) => format!("~/{}", inside.display()),
            Err(_) => path.display().to_string(),
        }
    }

    /// Not where the plugin looks without being told.
    pub fn is_moved(&self) -> bool {
        self.data != Locations::default_data(&self.places.home)
    }

    /// When the last reading came. `None` also when there is no store: asking must not
    /// make one.
    fn heard(&self) -> Option<UtcMs> {
        let store = self.take_in_inbox()?;
        let now = SystemClock.now();
        let readings = store.latest_limits(None, now).ok()?.value;
        let links = store.account_links().ok()?.value;
        let from_sessions = links.iter().filter(|link| link.session.is_some());
        let times = from_sessions.map(|link| link.at);
        times.chain(readings.iter().map(|reading| reading.at)).max()
    }

    /// Stores the readings that wait, and only those.
    fn take_in_inbox(&self) -> Option<Arc<SqliteStore>> {
        if !Pacer::has_store(&self.data) {
            return None;
        }
        let mut pacer = Pacer::for_usage().ok()?;
        let clock = Arc::new(SystemClock);
        let inbox = Inbox::new(self.inbox(), pacer.store.id().clone(), clock);
        for agent in &mut pacer.agents {
            agent.sources.clear();
        }
        if let Some(claude) = pacer.agents.first_mut() {
            claude.sources.push(Arc::new(inbox));
        }
        pacer.catch_up(&Work {
            agents: &pacer.agents,
            writer: WriterRole::Command,
            changed: None,
            patience: Duration::from_secs(2),
            looking: Duration::ZERO,
            stopping: &AtomicBool::new(false),
        });
        Some(pacer.store)
    }
}

pub fn run(words: Vec<OsString>) -> Result<u8, Failure> {
    let Some(options) = options::read(words)? else {
        return print(options::HELP);
    };
    let here = Here::find()?;
    is_own_home(&here)?;
    fence::check(&here.places.home)?;
    let record = Record::read(&here.data).map_err(|error| {
        Failure::no_answer(format!("{} cannot be read: {error}.", here.data.display()))
    })?;
    if options.remove {
        return take_back(&here, options.yes, record.as_ref());
    }

    let claude = claude::Claude::find(&plan::places(&here));
    let now = SystemClock.now();
    let plan = plan::make(&here, options, &claude, record.as_ref(), now, || {
        here.heard()
    });
    let left = u8::from(plan.leaves_work()) * 2;
    if plan.is_empty() {
        print(&say::fine(&here, &plan))?;
        return Ok(left);
    }
    print(&say::plan(&here, &plan).done())?;
    match agreed(options.yes)? {
        Answer::Yes => {}
        Answer::No => {
            if plan.step.is_some() {
                decline(&here.data, record);
            }
            return print("Nothing was changed.\n");
        }
        Answer::Nobody => {
            print(say::NOBODY_TO_ASK)?;
            return Ok(2);
        }
    }
    let done = apply::apply(&here, &plan, now)?;
    print(&format!("\n{}", say::done(&here, &plan, &done)))?;
    Ok(if done.is_all() { left } else { 2 })
}

fn take_back(here: &Here, yes: bool, record: Option<&Record>) -> Result<u8, Failure> {
    let plan = remove::plan(here, &plan::places(here), record);
    if plan.is_empty() {
        return print(say::NOT_SET_UP);
    }
    print(&say::remove(here, &plan).done())?;
    match agreed(yes)? {
        Answer::Yes => {}
        Answer::No => return print("Nothing was changed.\n"),
        Answer::Nobody => {
            print(&say::NOBODY_TO_ASK.replace("setup --yes", "setup --remove --yes"))?;
            return Ok(2);
        }
    }
    let done = remove::remove(here, &plan)?;
    print(&format!("\n{}", say::removed(here, &plan, &done)))?;
    let by_hand = |it: &remove::Settings| matches!(it.back, remove::Back::ByHand(_));
    let is_all = done.is_all() && !plan.settings.iter().any(by_hand);
    Ok(u8::from(!is_all) * 2)
}

enum Answer {
    Yes,
    No,
    /// Only a person at a terminal can say yes, and not whatever a pipe holds.
    Nobody,
}

fn agreed(yes: bool) -> Result<Answer, Failure> {
    if yes {
        return Ok(Answer::Yes);
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Ok(Answer::Nobody);
    }
    print(say::ASK)?;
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

/// So that the statusline is offered once. The rest is shown each time setup is asked
/// for, as it would be strange if it were not.
fn decline(data: &Path, record: Option<Record>) {
    if let Ok(Some(_only)) = record::only_one(data) {
        let mut record = record.unwrap_or_default();
        record.step_declined = true;
        // It is offered again if this fails.
        let _ = record.write(data);
    }
}

/// With `sudo` the home folder can stay the person's, and what root writes there they
/// could not change or delete.
fn is_own_home(here: &Here) -> Result<(), Failure> {
    let home = &here.places.home;
    let owner = fs::metadata(home).map(|found| found.uid());
    match owner {
        Ok(owner) if owner != user() && user() == 0 => Err(Failure::no_answer(format!(
            "Run this without sudo: what root writes in {} its owner could not change.",
            home.display()
        ))),
        Ok(_) => Ok(()),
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
        std::process::abort();
    }
}
