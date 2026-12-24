//! The two switches are settings, `telemetry.crashes` and `telemetry.usage`, which every door
//! changes and which can be kept in the settings file. A copy is kept beside the store as
//! `switches.json` (`core/docs/reports.md`), as a program that is falling over must not open a
//! database to find out whether it may say so: what sends reads only that.

use std::path::Path;

use pacer_daemon::Set;
use pacer_domain::SettingChange;
use pacer_domain::settings::SettingName;
use pacer_platform_native::files::make_folder;
use pacer_platform_native::process::random;
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, Store, StoreResult};
use pacer_reports::consent::Consent;
use pacer_reports::state::Kept;
use serde_json::Value;

use super::{folder, switches};

/// What the store said of the switches when the copy was last brought to it.
#[derive(Debug, Default)]
pub struct Told(Option<Consent>);

/// Brings the copy to what the store says. A switch that the store has no word of at all,
/// where the copy says no, is a no that an earlier Pacer was told, or the Mac app before it
/// kept them in the settings: it stays a no, and the store is told so with `set`. What nobody
/// turned is not written into the store, so that it does not travel to other computers as if
/// somebody had: it holds as nothing said, which is on.
///
/// Only a switch whose word in the store changed since the last time is brought: `pacer
/// telemetry off` turns the copy first and then the two settings one after the other, and
/// the second must not come back on meanwhile.
pub fn follow_store(here: &Locations, store: &dyn Store, told: &mut Told, set: Set<'_>) {
    let folder = folder(here);
    let Ok(said) = Said::of(store, &folder) else {
        return; // the copy holds meanwhile
    };
    let mut changes = vec![];
    if said.crashes_kept_no {
        changes.push((SettingName::TelemetryCrashes, Some(false.into())));
    }
    if said.usage_kept_no {
        changes.push((SettingName::TelemetryUsage, Some(false.into())));
    }
    // Whether or not it is stored now, the copy holds the no; the next look tries again.
    if !changes.is_empty() {
        let _ = set(changes);
    }
    let now = said.consent();
    if told.0 == Some(now) {
        return;
    }
    let copy = switches(&folder);
    let bring = |now: bool, was: Option<bool>, copy: bool| match was {
        Some(was) if was == now => copy,
        _ => now,
    };
    let next = Consent {
        crashes: bring(now.crashes, told.0.map(|it| it.crashes), copy.crashes),
        usage: bring(now.usage, told.0.map(|it| it.usage), copy.usage),
    };
    // Where both were taken back and the copy was never written, nothing was ever said.
    let is_new = match Consent::is_unsaid(&folder) {
        true => said.is_said || next != Consent::UNSAID,
        false => copy != next,
    };
    if !is_new || turn(&folder, next) {
        told.0 = Some(now);
    }
}

/// Only turns off what the store says is off now, at once: for the daemon, after a switch was
/// changed and before whoever changed it hears that it is done. What is on in the store and
/// off in the copy is for [`follow_store`] to bring, which knows what changed.
pub fn lower_to_store(here: &Locations, store: &dyn Store) {
    let folder = folder(here);
    let Ok(said) = Said::of(store, &folder) else {
        return;
    };
    let (now, copy) = (said.consent(), switches(&folder));
    let next = Consent {
        crashes: copy.crashes && now.crashes,
        usage: copy.usage && now.usage,
    };
    if next != copy {
        turn(&folder, next);
    }
}

/// What the store says of the two, and what of the copy it has no word of.
struct Said {
    crashes: Option<SettingChange>,
    usage: Option<SettingChange>,
    crashes_kept_no: bool,
    usage_kept_no: bool,
    /// Whether either has a value in the store.
    is_said: bool,
}

impl Said {
    fn of(store: &dyn Store, folder: &Path) -> StoreResult<Self> {
        let said = |name: &SettingName| store.setting(&name.key(), &name.scope(store.id()));
        let crashes = said(&SettingName::TelemetryCrashes)?;
        let usage = said(&SettingName::TelemetryUsage)?;
        let copy = (!Consent::is_unsaid(folder)).then(|| switches(folder));
        // Taken back is a word too: then what holds without one holds.
        let kept_no = |change: &Option<SettingChange>, on: Option<bool>| {
            change.is_none() && on == Some(false)
        };
        let is_said = [&crashes, &usage]
            .iter()
            .any(|it| it.as_ref().is_some_and(|it| it.value.is_some()));
        Ok(Self {
            crashes_kept_no: kept_no(&crashes, copy.map(|it| it.crashes)),
            usage_kept_no: kept_no(&usage, copy.map(|it| it.usage)),
            crashes,
            usage,
            is_said,
        })
    }

    fn consent(&self) -> Consent {
        let value =
            |change: &Option<SettingChange>| change.as_ref().and_then(|it| it.value.clone());
        Consent {
            crashes: !self.crashes_kept_no && holds(value(&self.crashes).as_ref()),
            usage: !self.usage_kept_no && holds(value(&self.usage).as_ref()),
        }
    }
}

/// As the setting says: on where nothing is said ([`Consent::UNSAID`]), and else only where it
/// says so in so many words.
fn holds(said: Option<&Value>) -> bool {
    said.is_none_or(|said| *said == Value::Bool(true))
}

/// Whether it was turned. What waits under a switch that is off now is gone when it was.
fn turn(folder: &Path, consent: Consent) -> bool {
    let kept = Kept::new(folder.to_owned());
    make_folder(folder).is_ok() && kept.turn(consent, SystemClock.now(), random).is_ok()
}
