//! The two switches are settings, `telemetry.crashes` and `telemetry.usage`, which every door
//! changes and which can be kept in the settings file. A copy is kept beside the store as
//! `switches.json` (`core/docs/reports.md`), as a program that is falling over must not open a
//! database to find out whether it may say so: what sends reads only that.

use std::path::Path;

use pacer_daemon::Set;
use pacer_domain::settings::SettingName;
use pacer_platform_native::files::make_folder;
use pacer_platform_native::process::random;
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, Store};
use pacer_reports::consent::Consent;
use pacer_reports::state::Kept;
use serde_json::Value;

use super::{folder, switches, unsaid};

/// What the store said of the switches when the copy was last brought to it.
#[derive(Debug, Default)]
pub struct Told(Option<Consent>);

/// Brings the copy to what the store says. Where the store never had either switch, the copy
/// is what an earlier Pacer, or the Mac app before it kept them there, was told, and the store
/// is told with `set` what of that is not what holds where nothing is said: a no stays a no,
/// and what nobody turned stays unsaid, so that it does not travel to other computers as if
/// somebody had.
///
/// What the store says is brought once each time it changes, and not when only the copy is
/// different: `pacer telemetry` turns the copy first, so that nothing is sent meanwhile.
pub fn follow_store(here: &Locations, store: &dyn Store, told: &mut Told, set: Set<'_>) {
    let folder = folder(here);
    let said = |name: &SettingName| store.setting(&name.key(), &name.scope(store.id()));
    let crashes = said(&SettingName::TelemetryCrashes);
    let usage = said(&SettingName::TelemetryUsage);
    let (Ok(crashes), Ok(usage)) = (crashes, usage) else {
        return; // the copy holds meanwhile
    };
    if crashes.is_none() && usage.is_none() {
        if !Consent::is_unsaid(&folder) {
            let (was, unsaid) = (switches(&folder), unsaid());
            let mut changes = vec![];
            if was.crashes != unsaid.crashes {
                changes.push((SettingName::TelemetryCrashes, Some(was.crashes.into())));
            }
            if was.usage != unsaid.usage {
                changes.push((SettingName::TelemetryUsage, Some(was.usage.into())));
            }
            if !changes.is_empty() && set(changes).is_ok() {
                told.0 = Some(was);
            }
        }
        return;
    }
    let (crashes, usage) = (
        crashes.and_then(|it| it.value),
        usage.and_then(|it| it.value),
    );
    let is_said = crashes.is_some() || usage.is_some();
    let unsaid = unsaid();
    let now = Consent {
        crashes: holds(crashes.as_ref(), unsaid.crashes),
        usage: holds(usage.as_ref(), unsaid.usage),
    };
    if told.0 == Some(now) {
        return;
    }
    // Where both were taken back and the copy was never written, nothing was ever said.
    let is_new = match Consent::is_unsaid(&folder) {
        true => is_said,
        false => switches(&folder) != now,
    };
    if !is_new || turn(&folder, now) {
        told.0 = Some(now);
    }
}

/// As the setting says: on only where it says so in so many words.
fn holds(said: Option<&Value>, unsaid: bool) -> bool {
    said.map_or(unsaid, |said| *said == Value::Bool(true))
}

/// Whether it was turned. What waits under a switch that is off now is gone when it was.
fn turn(folder: &Path, consent: Consent) -> bool {
    let kept = Kept::new(folder.to_owned());
    make_folder(folder).is_ok() && kept.turn(consent, SystemClock.now(), random).is_ok()
}
