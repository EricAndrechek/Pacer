//! Does what the plan says. Ended anywhere, it leaves every file whole, and doing it
//! again finishes it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_domain::UtcMs;
use pacer_platform_native::SystemClock;
use pacer_platform_native::files::{Kept, OwnPlace, make_folder};
use pacer_platform_native::systemd::{self, Systemd};
use pacer_ports::Clock;
use pacer_source_claude::settings::{self, Change, Plugin};

use super::claude::{Need, change};
use super::plan::{Plan, Service};
use super::record::{Copies, Record, only_one};
use super::service::{NAME, Unit};
use super::{Here, carried, moment};
use crate::Failure;

/// What did not work, for the person to read. Everything else was done.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Done {
    pub settings: Vec<(PathBuf, Kept)>,
    /// What systemd said.
    pub service: Option<String>,
    pub linger: Option<String>,
    /// It starts when the person logs in, and not before.
    pub at_login: bool,
}

impl Done {
    pub fn is_all(&self) -> bool {
        self.settings.is_empty() && self.service.is_none() && self.linger.is_none()
    }
}

pub fn apply(here: &Here, plan: &Plan, now: UtcMs) -> Result<Done, Failure> {
    let data = &here.data;
    let cannot = |error: std::io::Error| {
        Failure::no_answer(format!(
            "Pacer's own files cannot be written to {}: {error}. Nothing else was changed.",
            data.display()
        ))
    };
    let _only = only_one(data).map_err(cannot)?.ok_or_else(|| {
        Failure::no_answer("Another `pacer setup` is at work. Nothing was changed.")
    })?;
    moment("locked");
    let mut record = Record::read(data).map_err(cannot)?.unwrap_or_default();
    carried::write(data).map_err(cannot)?;
    moment("copies");
    make_folder(&here.inbox().join("taken")).map_err(cannot)?;
    record.copies = Copies::of_this_program();
    for (_, _, need) in &plan.settings {
        if let Need::Change { place, change, .. } = need {
            note(&mut record, place, change, now);
        }
    }
    record.service |= matches!(
        plan.service,
        Service::Add(_) | Service::Renew(_) | Service::Start(_)
    );
    record.write(data).map_err(cannot)?;
    moment("record");

    let mut done = Done::default();
    for (path, _, need) in &plan.settings {
        if let Need::Change {
            place, change: new, ..
        } = need
        {
            if let Err(kept) = change(place, Some(&new.text)) {
                done.settings.push((path.clone(), kept));
            }
            moment("settings");
        }
    }
    // Before the service: where nobody is logged in, this is what starts systemd's part
    // for this person.
    if plan.linger {
        done.linger = systemd::set_linger(true).err();
        if done.linger.is_none() {
            record.lingering = true;
            record.write(data).map_err(cannot)?;
        }
        moment("linger");
    }
    match &plan.service {
        Service::Add(unit) | Service::Renew(unit) => {
            match unit.write() {
                Ok(()) => start(unit, &mut done),
                Err(why) => done.service = Some(why),
            }
            moment("service");
        }
        Service::Start(unit) => start(unit, &mut done),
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

fn start(unit: &Unit, done: &mut Done) {
    match find() {
        Systemd::Here(user) => done.service = user.enable(NAME).err(),
        _ => match unit.link() {
            Ok(()) => done.at_login = true,
            Err(error) => done.service = Some(error.to_string()),
        },
    }
}

/// systemd's part for a person takes a moment to start.
fn find() -> Systemd {
    for _ in 0..30 {
        let found = Systemd::find();
        if found != Systemd::NotForThisUser || !systemd::lingers() {
            return found;
        }
        SystemClock.sleep(Duration::from_millis(100));
    }
    Systemd::NotForThisUser
}
