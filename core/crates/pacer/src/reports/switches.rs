//! The two switches are settings, `telemetry.crashes` and `telemetry.usage`, which every door
//! changes and which can be kept in the settings file. A copy is kept beside the store as
//! `switches.json` (`core/docs/reports.md`), as a program that is falling over must not open a
//! database to find out whether it may say so: what sends reads only that.
//!
//! **Where nobody can say which came first, a no wins** (`core/docs/settings.md`, "What Pacer
//! tells its makers"): a no that the copy has and the store does not, as an earlier Pacer's or
//! one that the store could not take, is not turned back on by a yes from before it.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use pacer_daemon::Set;
use pacer_domain::settings::SettingName;
use pacer_domain::{SettingChange, UtcMs};
use pacer_platform_native::files::make_folder;
use pacer_platform_native::process::random;
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, Store, StoreResult};
use pacer_reports::consent::Consent;
use pacer_reports::state::Kept;
use serde_json::Value;

use super::{folder, switches};

/// What the store said of each switch when the copy was last brought to it. One for each
/// process, shared by whoever turns the copy in it: the thread that keeps the settings file,
/// and the daemon's API, which turns it at once when a switch is changed there.
#[derive(Debug, Default, Clone)]
pub struct Told(Arc<Mutex<Option<Heard>>>);

impl Told {
    fn heard(&self) -> MutexGuard<'_, Option<Heard>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Of each switch, as the store said it.
#[derive(Debug, Clone, PartialEq)]
struct Heard {
    crashes: Word,
    usage: Word,
}

impl Heard {
    fn of(&self, switch: Switch) -> &Word {
        match switch {
            Switch::Crashes => &self.crashes,
            Switch::Usage => &self.usage,
        }
    }

    fn set(&mut self, switch: Switch, word: Word) {
        match switch {
            Switch::Crashes => self.crashes = word,
            Switch::Usage => self.usage = word,
        }
    }
}

/// What the store says of a switch: its value, and when that was said. Another word, also the
/// same value said again, is another change, and is followed.
#[derive(Debug, Clone, PartialEq)]
struct Word {
    value: Option<Value>,
    at: Option<UtcMs>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    Crashes,
    Usage,
}

impl Switch {
    const BOTH: [Self; 2] = [Self::Crashes, Self::Usage];

    fn of(name: &SettingName) -> Option<Self> {
        match name {
            SettingName::TelemetryCrashes => Some(Self::Crashes),
            SettingName::TelemetryUsage => Some(Self::Usage),
            _ => None,
        }
    }

    fn name(self) -> SettingName {
        match self {
            Self::Crashes => SettingName::TelemetryCrashes,
            Self::Usage => SettingName::TelemetryUsage,
        }
    }

    fn is_on(self, consent: Consent) -> bool {
        match self {
            Self::Crashes => consent.crashes,
            Self::Usage => consent.usage,
        }
    }

    fn turned(self, consent: Consent, on: bool) -> Consent {
        match self {
            Self::Crashes => Consent {
                crashes: on,
                ..consent
            },
            Self::Usage => Consent {
                usage: on,
                ..consent
            },
        }
    }
}

/// Brings the copy to what the store says, with `set` for a no that the store is to be told:
///
/// - **A switch that the store has no word of at all,** where the copy says no, is a no that
///   an earlier Pacer was told: it stays a no, and the store is told so. What nobody turned is
///   not written into the store, so that it does not travel to other computers as if somebody
///   had: it holds as nothing said, which is on.
/// - **At the first look of a process,** a no in the copy that is later than the yes in the
///   store is one that the store never heard: an older Pacer's, which knew only the copy, or one
///   that the store could not take. It is told to the store too. Later in the same process every
///   change of the store is heard here, so a no in the copy against an unchanged yes is one that
///   is waiting to be stored.
/// - **Only a switch whose word in the store changed since the last time is brought:** `pacer
///   telemetry off` turns the copy first and then the two settings one after the other, and the
///   second must not come back on meanwhile.
pub fn follow_store(here: &Locations, store: &dyn Store, told: &Told, set: Set<'_>) {
    let folder = folder(here);
    let heard = told.heard().clone();
    let Ok(said) = Said::of(store, &folder, heard.is_none()) else {
        return; // the copy holds meanwhile
    };
    let changes: Vec<_> = Switch::BOTH
        .into_iter()
        .filter(|switch| said.is_no_kept(*switch))
        .map(|switch| (switch.name(), Some(false.into())))
        .collect();
    // Whether or not it is stored now, the copy holds the no; the next look tries again.
    if !changes.is_empty() {
        let _ = set(changes);
    }
    let copy = switches(&folder);
    let mut next = copy;
    for switch in Switch::BOTH {
        let word = said.word(switch);
        if heard.as_ref().is_none_or(|heard| *heard.of(switch) != word) {
            next = switch.turned(next, said.holds(switch));
        }
    }
    // Where both were taken back and the copy was never written, nothing was ever said.
    let is_new = match Consent::is_unsaid(&folder) {
        true => said.is_said || next != Consent::UNSAID,
        false => copy != next,
    };
    if !is_new || turn(&folder, next) {
        *told.heard() = Some(said.heard());
    }
}

/// For the daemon, when a switch is to be turned off at its API, before that is stored: off in
/// the copy when this returns, and what waits under it gone, also when the store does not take
/// it then. What was heard of the store stays, as the store has not changed: so the next look
/// leaves the copy off until the store says something new of it.
pub fn lower(here: &Locations, name: &SettingName) {
    let Some(switch) = Switch::of(name) else {
        return;
    };
    let folder = folder(here);
    let copy = switches(&folder);
    if switch.is_on(copy) {
        turn(&folder, switch.turned(copy, false));
    }
}

/// For the daemon, when a switch was changed at its API, before whoever changed it hears that it
/// is done: the copy of that one is what the store says now, off or on, and that is what was
/// heard of it. The other one is left to [`follow_store`].
pub fn follow_switch(here: &Locations, store: &dyn Store, told: &Told, name: &SettingName) {
    let Some(switch) = Switch::of(name) else {
        return;
    };
    let folder = folder(here);
    let Ok(said) = Said::of(store, &folder, false) else {
        return;
    };
    let copy = switches(&folder);
    let next = switch.turned(copy, said.holds(switch));
    if next == copy || turn(&folder, next) {
        let mut heard = told.heard();
        if let Some(heard) = heard.as_mut() {
            heard.set(switch, said.word(switch));
        }
    }
}

/// What the store says of the two, and which no of the copy it has not heard.
struct Said {
    crashes: Option<SettingChange>,
    usage: Option<SettingChange>,
    crashes_no_kept: bool,
    usage_no_kept: bool,
    /// Whether either has a value in the store.
    is_said: bool,
}

impl Said {
    /// `first`: the first look of this process, which has heard nothing of the store yet.
    fn of(store: &dyn Store, folder: &Path, first: bool) -> StoreResult<Self> {
        let said = |name: &SettingName| store.setting(&name.key(), &name.scope(store.id()));
        let crashes = said(&SettingName::TelemetryCrashes)?;
        let usage = said(&SettingName::TelemetryUsage)?;
        let copy = (!Consent::is_unsaid(folder)).then(|| switches(folder));
        let written = Consent::written_at(folder);
        let no_kept = |change: &Option<SettingChange>, on: Option<bool>| {
            let Some(change) = change else {
                // Taken back is a word too: then what holds without one holds.
                return on == Some(false);
            };
            let is_yes = holds(change.value.as_ref());
            first && on == Some(false) && is_yes && written.is_some_and(|at| change.at.0 < at)
        };
        let is_said = [&crashes, &usage]
            .iter()
            .any(|it| it.as_ref().is_some_and(|it| it.value.is_some()));
        Ok(Self {
            crashes_no_kept: no_kept(&crashes, copy.map(|it| it.crashes)),
            usage_no_kept: no_kept(&usage, copy.map(|it| it.usage)),
            crashes,
            usage,
            is_said,
        })
    }

    fn change(&self, switch: Switch) -> Option<&SettingChange> {
        match switch {
            Switch::Crashes => self.crashes.as_ref(),
            Switch::Usage => self.usage.as_ref(),
        }
    }

    fn is_no_kept(&self, switch: Switch) -> bool {
        match switch {
            Switch::Crashes => self.crashes_no_kept,
            Switch::Usage => self.usage_no_kept,
        }
    }

    fn word(&self, switch: Switch) -> Word {
        let change = self.change(switch);
        Word {
            value: change.and_then(|it| it.value.clone()),
            at: change.map(|it| it.at),
        }
    }

    /// What the copy of it is to say.
    fn holds(&self, switch: Switch) -> bool {
        let value = self.change(switch).and_then(|it| it.value.as_ref());
        !self.is_no_kept(switch) && holds(value)
    }

    fn heard(&self) -> Heard {
        Heard {
            crashes: self.word(Switch::Crashes),
            usage: self.word(Switch::Usage),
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
