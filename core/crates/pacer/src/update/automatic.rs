//! The switch: whether the daemon updates Pacer by itself.

use pacer_domain::SettingScope;
use pacer_platform_native::services::Manager;
use pacer_ports::{Store, StoreResult};
use pacer_store_sqlite::SqliteStore;
use pacer_update::{Asked, CHECK_EVERY, Origin};
use serde_json::Value;

use super::{Here, not_itself};
use crate::Failure;
use crate::open::{Pacer, VERSION, cannot_open};

/// For this computer alone: who looks after the program is different on each.
const KEY: &str = "update.automatic";

/// What somebody set it to, or `None`.
pub fn setting(store: &dyn Store) -> StoreResult<Option<bool>> {
    let set = store.setting(KEY, &SettingScope::Machine(store.id().clone()))?;
    let value = set.and_then(|set| set.value);
    // A word of a later version. What it turns on is not known, so nothing is done.
    Ok(value.map(|value| value.as_bool().unwrap_or(false)))
}

/// For the install script, after another version was put here: what becomes of the daemon
/// that runs, and whether there is a next time.
pub fn from_now_on(here: &Here) -> Result<String, Failure> {
    let daemon = pacer_client::any_daemon(&here.data);
    let old = daemon.filter(|daemon| daemon.version != VERSION);
    let old = old.map(|daemon| {
        format!(
            "The daemon of Pacer {} ends in a few seconds, and its service starts this version. \
             Without a service, start it yourself.\n",
            daemon.version
        )
    });
    Ok(old.unwrap_or_default() + &is_on(here)?)
}

/// For setup, before somebody says yes to a daemon: the sentence, if that one will update
/// Pacer.
pub fn once_a_daemon_runs() -> Option<String> {
    let here = Here::find().ok()?;
    let (origin, set) = (here.origin(), what_is_set(&here).ok()?);
    let will = origin.may_update(Asked::ByItself, set);
    will.then(|| says(origin, set, Daemon::Runs))
}

/// Asking makes no store: the install script asks before there is one.
fn what_is_set(here: &Here) -> Result<Option<bool>, Failure> {
    let set = match SqliteStore::is_in(&here.data) {
        true => SqliteStore::open(&here.data).and_then(|store| setting(&store)),
        false => Ok(None),
    };
    set.map_err(|error| cannot_open(&error, &here.data))
}

pub fn is_on(here: &Here) -> Result<String, Failure> {
    let set = what_is_set(here)?;
    let daemon = match pacer_client::any_daemon(&here.data) {
        Some(_) => Daemon::Runs,
        None if Manager::find() == Manager::None => Daemon::ByHand,
        None => Daemon::BySetup,
    };
    Ok(says(here.origin(), set, daemon))
}

pub fn turn(here: &Here, on: bool) -> Result<String, Failure> {
    if let Origin::Managed { instead } = here.origin() {
        return Err(not_itself(instead));
    }
    Pacer::for_usage()?
        .set(KEY, Value::Bool(on))
        .map_err(|error| Failure::no_answer(format!("Nothing was changed: {error}.")))?;
    is_on(here)
}

/// What looks for a newer version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Daemon {
    Runs,
    /// Setup can add it.
    BySetup,
    /// Without systemd, as in most containers, setup adds none.
    ByHand,
}

fn says(origin: Origin, set: Option<bool>, daemon: Daemon) -> String {
    let hours = CHECK_EVERY.as_secs() / 3600;
    match origin {
        Origin::Managed { instead } => format!("This Pacer does not update itself. {instead}"),
        _ if !origin.may_update(Asked::ByItself, set) && set.is_none() => {
            "Automatic updates are off, as the install script did not put this Pacer here. `pacer \
             update --automatic on` turns them on."
                .to_owned()
        }
        _ if !origin.may_update(Asked::ByItself, set) => {
            "Automatic updates are off. `pacer update` updates it.".to_owned()
        }
        _ => match daemon {
            Daemon::Runs => {
                format!("Automatic updates are on. The daemon looks every {hours} hours.")
            }
            Daemon::BySetup => "Automatic updates are on. It updates itself once `pacer setup` has \
                                added its background service; until then, `pacer update` updates it."
                .to_owned(),
            Daemon::ByHand => "Automatic updates are on, but only the daemon looks for them, and \
                               without systemd `pacer setup` adds none. `pacer update` updates it."
                .to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_will_happen() {
        let brew = Origin::Managed {
            instead: "Run `brew upgrade pacer`.",
        };
        let on = "Automatic updates are on. The daemon looks every 6 hours.";
        let nobody = "Automatic updates are on. It updates itself once `pacer setup` has added its";
        let off = "Automatic updates are off.";
        let by_hand = "Automatic updates are off, as the install script did not";
        let (runs, by_setup) = (Daemon::Runs, Daemon::BySetup);
        let never = "Automatic updates are on, but only the daemon looks for them, and without";
        for (origin, set, daemon, start) in [
            (Origin::Script, None, runs, on),
            (Origin::Script, None, by_setup, nobody),
            (Origin::Script, None, Daemon::ByHand, never),
            (Origin::Script, Some(true), runs, on),
            (Origin::Script, Some(false), runs, off),
            (Origin::ByHand, None, runs, by_hand),
            (Origin::ByHand, Some(true), runs, on),
            (Origin::ByHand, Some(false), by_setup, off),
            (
                brew,
                Some(true),
                runs,
                "This Pacer does not update itself. Run `brew upgrade pacer`.",
            ),
        ] {
            let says = says(origin, set, daemon);
            assert!(says.starts_with(start), "{origin:?} {set:?}: {says}");
        }
    }
}
