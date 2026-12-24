//! Does what the plan says. Ended anywhere, it leaves every file whole, and doing it
//! again finishes it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_daemon::Intake;
use pacer_domain::UtcMs;
use pacer_platform_native::SystemClock;
use pacer_platform_native::files::{Kept, OwnPlace, keep_to_owner, make_folder};
use pacer_platform_native::process::Stopwatch;
use pacer_platform_native::services::{self, Manager, User};
use pacer_ports::Clock;
use pacer_source_claude::settings::{self, Change, Plugin};

use super::claude::{Need, change};
use super::plan::{Plan, Service};
use super::record::{Record, only_one};
use super::remove::take_away;
use super::requests::Requests;
use super::service::{self, NAME, Unit, manager};
use super::trouble::why;
use super::{Here, moment};
use crate::{Failure, reports};

/// What did not work, for the person to read. Everything else was done.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Done {
    pub settings: Vec<(PathBuf, Kept)>,
    /// What was said when it was to be started.
    pub service: Option<String>,
    /// It was started and does not answer.
    pub silent: Option<Silent>,
    pub linger: Option<String>,
    /// It starts when the person logs in, and not before.
    pub at_login: bool,
    /// Why what Pacer tells its makers was turned off for this computer alone, and not in the
    /// settings. Nothing is told from here all the same.
    pub telemetry: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Silent {
    /// And why, where somebody knows.
    Ended(Option<String>),
    /// It still runs. A slow computer takes its time.
    NotYet,
}

impl Done {
    pub fn is_all(&self) -> bool {
        self.settings.is_empty()
            && self.service.is_none()
            && self.silent.is_none()
            && self.linger.is_none()
    }
}

/// So long setup looks whether the service that it started answers.
const ANSWERS_WITHIN: Duration = Duration::from_secs(3);

pub fn apply(here: &Here, plan: &Plan, now: UtcMs) -> Result<Done, Failure> {
    let data = &here.data;
    let cannot = |error: std::io::Error| {
        Failure::no_answer(format!(
            "Pacer's own files cannot be written to {}: {error}. Nothing else was changed.",
            data.display()
        ))
    };
    // A folder that an install script made for everybody to look into. Not found is no
    // trouble: the next step makes it.
    let _ = keep_to_owner(data);
    let _only = only_one(data).map_err(cannot)?.ok_or_else(|| {
        Failure::no_answer("Another `pacer setup` is at work. Nothing was changed.")
    })?;
    moment("locked");
    let mut record = Record::read(data).map_err(cannot)?.unwrap_or_default();
    record.bring_copies(data).map_err(cannot)?;
    make_folder(&here.inbox().join("taken")).map_err(cannot)?;
    record.requests_declined = plan.requests_declined;
    record.limits_declined = plan.limits_declined;
    for (_, _, need) in &plan.settings {
        if let Need::Change { place, change, .. } = need {
            note(&mut record, place, change, now);
        }
    }
    record.service |= plan.service.is_to_run();
    let is_new = matches!(plan.service, Service::Add(_));
    record.made_config |= is_new && !service::folder(&here.places).exists();
    record.write(data).map_err(cannot)?;
    moment("record");
    // Before there is a service that would tell.
    let mut telemetry = None;
    if plan.telemetry_off.is_some() {
        telemetry = reports::turn_off(&here.places)?;
        moment("telemetry");
    }
    // Before Claude Code is told to send there.
    if let (Requests::On(intake, _), true) = (&plan.requests, plan.intake) {
        intake.write(data).map_err(cannot)?;
        moment("intake");
    }

    let mut done = Done {
        telemetry,
        ..Done::default()
    };
    for (path, _, need) in &plan.settings {
        let Need::Change {
            place, change: new, ..
        } = need
        else {
            continue;
        };
        if let Err(kept) = change(place, Some(&new.text)) {
            done.settings.push((path.clone(), kept));
        }
        moment("settings");
    }
    if plan.intake && matches!(plan.requests, Requests::Off(_)) && done.settings.is_empty() {
        Intake::remove(data).map_err(cannot)?;
    }
    // Before the service: where nobody is logged in, this is what starts systemd's part
    // for this person.
    if plan.linger {
        done.linger = services::set_linger(true).err();
        if done.linger.is_none() {
            record.lingering = true;
            record.write(data).map_err(cannot)?;
        }
        moment("linger");
    }
    match &plan.service {
        Service::Add(unit) | Service::Renew(unit) => {
            match let_go(unit).and_then(|()| unit.write()) {
                Ok(()) => start(here, unit, &mut done),
                Err(why) => done.service = Some(why),
            }
            moment("service");
        }
        Service::Start(unit) => start(here, unit, &mut done),
        Service::InVain(unit) => {
            done.service = take_away(here, unit, record.made_config).err();
            if done.service.is_none() {
                (record.service, record.made_config) = (false, false);
                record.write(data).map_err(cannot)?;
            }
            moment("service");
        }
        _ => {}
    }
    Ok(done)
}

/// What will be done to a settings file, before it is.
fn note(record: &mut Record, place: &OwnPlace, change: &Change, now: UtcMs) {
    let text = String::from_utf8_lossy(place.text.as_deref().unwrap_or_default());
    let there = settings::in_place(&text).unwrap_or_default();
    let file = record.file(&place.path);
    if !there.is_any() {
        // What an earlier setup did is gone, or never came to be.
        file.changes.clear();
        file.made_file = place.text.is_none();
        file.made_folder = !place.path.parent().is_some_and(Path::is_dir);
    }
    file.changes.extend(change.splices.iter().cloned());
    let new = settings::in_place(&change.text).unwrap_or_default();
    let is_on = |plugins: &[Plugin]| plugins.contains(&Plugin::Readings);
    if is_on(&new.plugins) && !is_on(&there.plugins) {
        record.readings_since = Some(now.0);
    }
}

/// Of the file that is there now, or ended here the next setup would not know that the old one
/// still runs.
fn let_go(unit: &Unit) -> Result<(), String> {
    match manager() {
        Manager::Here(user) => {
            user.let_go(NAME, &unit.path)?;
            moment("let go");
            Ok(())
        }
        _ => Ok(()),
    }
}

fn start(here: &Here, unit: &Unit, done: &mut Done) {
    match find() {
        Manager::Here(user) => {
            let is_running = user.service(NAME).is_ok_and(|service| service.is_running);
            let has_other = !is_running && pacer_client::any_daemon(&here.data).is_some();
            match user.enable(NAME, &unit.path) {
                Ok(()) => done.silent = is_silent(here, &user, has_other),
                Err(why) => done.service = Some(why),
            }
        }
        _ => match unit.link() {
            Ok(()) => done.at_login = true,
            Err(error) => done.service = Some(error.to_string()),
        },
    }
}

/// That it was started says little: one that ends at once was started too. Nor does an answer
/// say anything where another daemon gave one before, for which this one will end.
fn is_silent(here: &Here, user: &User, has_other: bool) -> Option<Silent> {
    let since = Stopwatch::start();
    let mut ended = None;
    loop {
        SystemClock.sleep(Duration::from_millis(100));
        let answers = !has_other && pacer_client::any_daemon(&here.data).is_some();
        let is_over = since.time() >= ANSWERS_WITHIN;
        let service = user.service(NAME).unwrap_or_default();
        match service.is_running {
            true if answers => return None,
            true if is_over => return Some(Silent::NotYet),
            true => {}
            // What it said last takes a moment to be in the log.
            false => {
                ended = why(here, user, &service).or(ended);
                if ended.is_some() || is_over {
                    return Some(Silent::Ended(ended));
                }
            }
        }
    }
}

/// systemd's part for a person takes a moment to start.
fn find() -> Manager {
    for _ in 0..30 {
        let found = manager();
        if found != Manager::NotForThisUser || !services::lingers() {
            return found;
        }
        SystemClock.sleep(Duration::from_millis(100));
    }
    Manager::NotForThisUser
}
