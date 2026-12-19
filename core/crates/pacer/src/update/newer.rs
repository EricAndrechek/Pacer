//! Looking for a newer version, and putting it in the place of this one.

use pacer_daemon::Looked;
use pacer_platform_native::{SystemClock, ask, version_of};
use pacer_ports::Clock;
use pacer_ports::Store;
use pacer_update::{
    Asked, Choice, Network, NetworkError, Origin, Outcome, TrustedKeys, UpdateError, Updater,
    Version, feed_addresses,
};

use super::{Here, automatic, not_itself, trouble};
use crate::open::VERSION;
use crate::{Failure, reports};

const CHANNEL: &str = "stable";

pub fn check(here: &Here) -> Result<String, Failure> {
    let choice = with(here, "", None, |updater| updater.look(Asked::ByPerson));
    trouble_is_over(here, &choice);
    let choice = choice.map_err(|error| {
        Failure::no_answer(format!(
            "Pacer could not look for a newer version: {error}."
        ))
    })?;
    Ok(in_words(&choice))
}

pub fn install(here: &Here) -> Result<String, Failure> {
    let outcome = with(here, "", None, |updater| updater.run(Asked::ByPerson));
    trouble_is_over(here, &outcome);
    match outcome {
        Ok(Outcome::Updated { to }) => {
            // Without it the new version does this when its daemon starts.
            let _ = ask(here.program.path(), &["update", "--finish"]);
            Ok(format!("Pacer was updated from {VERSION} to {to}."))
        }
        Ok(Outcome::Nothing(choice @ Choice::TooOld { .. })) => {
            Err(Failure::no_answer(in_words(&choice)))
        }
        Ok(Outcome::Nothing(choice)) => Ok(in_words(&choice)),
        Ok(Outcome::NotAllowed(Origin::Managed { instead })) => Err(not_itself(instead)),
        // Who asks is always allowed to.
        Ok(Outcome::NotAllowed(_)) => Err(not_itself("")),
        Err(error) => {
            reports::update_failed(&error);
            Err(Failure::no_answer(format!(
                "Pacer was not updated: {error}."
            )))
        }
    }
}

/// What went well when a person asked goes well for the daemon too, or it notes anew that it
/// does not.
fn trouble_is_over<T>(here: &Here, asked: &Result<T, UpdateError>) {
    if asked.is_ok() {
        trouble::note(&here.data, SystemClock.now(), None);
    }
}

/// What the daemon does.
pub fn by_itself(here: &Here, store: &dyn Store) -> Looked {
    // Somebody may have turned it off, and that cannot be read.
    let Ok(automatic) = automatic::setting(store) else {
        return Looked::Off;
    };
    if !here.origin().may_update(Asked::ByItself, automatic) {
        // Or it would count from then on, once somebody turns it on again.
        trouble::note(&here.data, SystemClock.now(), None);
        return Looked::Off;
    }
    // Its place among those who get a release first or last. It is sent to nobody.
    let machine = store.id().as_str();
    let outcome = with(here, machine, automatic, |updater| {
        updater.run(Asked::ByItself)
    });
    let not_updated = |error: &UpdateError| format!("Pacer was not updated: {error}.");
    // For `pacer doctor`: no network question of its own is needed for what happened here.
    let now = SystemClock.now();
    match &outcome {
        Err(UpdateError::Busy | UpdateError::AlreadyReplaced) | Ok(Outcome::NotAllowed(_)) => {}
        Err(error) => trouble::note(&here.data, now, Some(error)),
        Ok(_) => trouble::note(&here.data, now, None),
    }
    if let Err(error) = &outcome {
        reports::update_failed(error);
    }
    match outcome {
        Ok(Outcome::Updated { to }) => {
            Looked::Answered(Some(format!("Pacer was updated from {VERSION} to {to}.")))
        }
        Ok(Outcome::Nothing(choice @ Choice::TooOld { .. })) => {
            Looked::Answered(Some(in_words(&choice)))
        }
        Ok(Outcome::Nothing(_)) => Looked::Answered(None),
        Ok(Outcome::NotAllowed(_)) => Looked::Off,
        // It sees that itself within seconds.
        Err(UpdateError::AlreadyReplaced) => Looked::Answered(None),
        Err(
            error @ UpdateError::Network {
                why: NetworkError::Unreachable | NetworkError::TooSlow | NetworkError::NotSecure,
                ..
            },
        ) => Looked::NoAnswer(not_updated(&error)),
        Err(error) => Looked::Answered(Some(not_updated(&error))),
    }
}

fn with<T>(
    here: &Here,
    machine: &str,
    automatic: Option<bool>,
    work: impl FnOnce(&Updater) -> Result<T, UpdateError>,
) -> Result<T, UpdateError> {
    // Cargo takes no other versions than these.
    let running: Version = VERSION.parse().map_err(|_| UpdateError::FeedUnreadable)?;
    work(&Updater {
        program: &here.program,
        running,
        receipt: &here.receipt,
        data: &here.data,
        keys: &TrustedKeys::pacer(),
        channel: CHANNEL,
        feeds: &feed_addresses(CHANNEL),
        machine,
        automatic,
        network: &Network::new(running),
        clock: &SystemClock,
        try_out: &version_of,
    })
}

fn in_words(choice: &Choice) -> String {
    match choice {
        Choice::Newest { pulled: false } => format!("Pacer {VERSION} is the newest version."),
        Choice::Newest { pulled: true } => {
            format!("Pacer {VERSION} was withdrawn, and there is no newer version yet.")
        }
        Choice::Take { version, .. } => {
            format!("Pacer {version} is out, and this is {VERSION}. `pacer update` installs it.")
        }
        Choice::NotYet { version, .. } => {
            format!("Pacer {version} is out. This computer gets it in the next days.")
        }
        Choice::TooOld { newest } => format!(
            "Pacer {newest} is out, and {VERSION} is too old to update to it. Run the install \
             script again: https://pacer.andrechek.com/install.sh"
        ),
    }
}
