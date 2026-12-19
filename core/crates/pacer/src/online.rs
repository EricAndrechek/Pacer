//! What takes a server to know: the limits of logins that nobody works with here, and new
//! prices. Only the daemon asks for either, each has a switch (`pacer online`), and a
//! program that was built without the feature `online` has no code that could.

mod asked;
mod limits;
mod unanswered;

use std::ffi::OsString;

use lexopt::prelude::{Long, Short, Value, ValueExt};
use pacer_daemon::{Errand, Looked, NowAndThen};
use pacer_domain::{AccountId, Day, SettingScope, UtcMs};
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, Store, StoreResult, Web};
use pacer_source_claude::{Asking, LoginSeen, LoginState, logins, signed_in_at};
use pacer_store_sqlite::SqliteStore;

use crate::Failure;
use crate::args::misused;
use crate::open::{Pacer, cannot_open, locations, places};
use crate::prices::{self, Fetched};
use crate::reports;

pub use asked::{NO_SERVER, ago, sentence as came_of};
use unanswered::Unanswered;

const HELP: &str = "\
pacer online [limits|prices on|off]: what the daemon asks servers for, and
whether it does.

  limits   how full the limits of each login on this computer are, every few
           minutes, from Anthropic. Without it Pacer knows only what Claude Code
           tells while somebody uses it here.
  prices   new prices, every 6 hours, from pacer.andrechek.com.

Without options it says how things stand. No other command goes to the network
but `pacer update`, and without a daemon nothing here happens. A login is only
read: Pacer never renews, changes, stores or shows one.
";

/// When the list of prices was last looked for.
const LOOKED: &str = "prices-looked";
/// When each login was last asked with.
const ASKED: &str = "limits-asked.json";

/// Whether this program has the code for it.
pub const CAN: bool = cfg!(feature = "online");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thing {
    Limits,
    Prices,
}

const THINGS: [(&str, Thing); 2] = [("limits", Thing::Limits), ("prices", Thing::Prices)];

impl Thing {
    /// For this computer alone, as the logins and the daemon are.
    const fn key(self) -> &'static str {
        match self {
            Self::Limits => "online.limits",
            Self::Prices => "online.prices",
        }
    }

    /// On unless somebody turned it off.
    fn setting(self, store: &dyn Store) -> StoreResult<bool> {
        let scope = SettingScope::Machine(store.id().clone());
        let set = store.setting(self.key(), &scope)?;
        let value = set.and_then(|set| set.value);
        // A word of a later version. What it turns on is not known, so nothing is done.
        Ok(value.is_none_or(|value| value.as_bool().unwrap_or(false)))
    }

    /// Somebody may have turned it off, and that cannot be read: then it is.
    pub fn is_on(self, store: &dyn Store) -> bool {
        self.setting(store).unwrap_or(false)
    }
}

/// Says who asks. The site counts programs by it.
#[cfg(feature = "online")]
fn web() -> Option<Box<dyn Web>> {
    let name = concat!("Pacer/", env!("CARGO_PKG_VERSION"));
    Some(Box::new(pacer_online::Https::new(name)))
}

#[cfg(not(feature = "online"))]
fn web() -> Option<Box<dyn Web>> {
    None
}

/// What the daemon does of it.
pub fn errands(pacer: &Pacer, here: &Locations) -> Vec<Errand> {
    let asking = Asking::new(
        places(here),
        std::env::var_os("XDG_DATA_HOME").as_ref(),
        pacer.store.id().clone(),
        pacer.data.join(ASKED),
    );
    // Without a web too: whose the logins are is in files, as far as a switcher says it.
    let limits = limits::errand(pacer.store.clone(), asking, web());
    let prices = web().map(|web| look_for_prices(pacer, web));
    [limits].into_iter().chain(prices).collect()
}

fn look_for_prices(pacer: &Pacer, web: Box<dyn Web>) -> Errand {
    let (store, data) = (pacer.store.clone(), pacer.data.clone());
    let (found, finds) = std::sync::mpsc::channel();
    let look = move || {
        if !Thing::Prices.is_on(store.as_ref()) {
            return Looked::Off;
        }
        let (looked, trouble) = match prices::fetch(web.as_ref(), &data, SystemClock.now()) {
            Fetched::Same => (Looked::Answered(None), None),
            Fetched::New(says) => {
                let _ = found.send(());
                (Looked::Answered(says), None)
            }
            Fetched::NoServer(why) => (
                Looked::NoAnswer(format!("No new prices: {why}.")),
                Some(NO_SERVER.to_owned()),
            ),
            Fetched::NoAnswer(why) => (
                Looked::NoAnswer(format!("No new prices: {why}.")),
                Some(format!("no list that can be used ({why}).")),
            ),
            Fetched::NotSaved(why) => (
                Looked::NoAnswer(format!("New prices cannot be saved: {why}.")),
                Some(format!("new prices cannot be saved ({why}).")),
            ),
        };
        unanswered::note(&data, SystemClock.now(), trouble.as_deref());
        looked
    };
    let mut look = NowAndThen::new(prices::EVERY, pacer.data.join(LOOKED), look);
    Box::new(move |hub| {
        reports::trial_panic("errands");
        look.turn(hub);
        if finds.try_iter().next().is_some() {
            hub.look_again(); // and count anew what was used of models with another price
        }
    })
}

/// Claude Code's logins here, with what came of the last question with each.
pub fn logins_here(here: &Locations, now: UtcMs) -> Vec<LoginSeen> {
    logins(&places(here), &here.data.join(ASKED), now)
}

/// Whose login a Claude Code that began here at `at` found, where that is sure. With limits
/// off no login is read, for this neither.
pub fn login_at(pacer: &Pacer, here: &Locations, at: UtcMs) -> Option<AccountId> {
    let may_be_read = CAN && Thing::Limits.is_on(pacer.store.as_ref());
    let asked = pacer.data.join(ASKED);
    may_be_read.then(|| signed_in_at(&places(here), &asked, at))?
}

/// For setup, before somebody says yes to a daemon: whether that one will ask for limits,
/// and whether for prices. Asking makes no store.
pub fn will_ask(here: &Locations) -> [bool; 2] {
    let on = match SqliteStore::is_in(&here.data) {
        true => SqliteStore::open(&here.data).map_or([false; 2], |store| {
            [Thing::Limits, Thing::Prices].map(|thing| thing.is_on(&store))
        }),
        false => [true; 2],
    };
    let has_login = || {
        let logins = logins_here(here, SystemClock.now());
        let missing = LoginState::Not(pacer_source_claude::NoLogin::Missing);
        logins.iter().any(|login| login.state != missing)
    };
    [CAN && on[0] && has_login(), CAN && on[1]]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Task {
    Help,
    Show,
    Turn(Thing, bool),
}

/// What to print.
pub fn run(words: Vec<OsString>) -> Result<String, Failure> {
    match read(words)? {
        Task::Help => return Ok(HELP.to_owned()),
        Task::Show => {}
        Task::Turn(thing, on) => Pacer::for_limits(std::sync::Arc::new(SystemClock))?
            .set(thing.key(), on.into())
            .map_err(|error| Failure::no_answer(format!("Nothing was changed: {error}.")))?,
    }
    show()
}

fn show() -> Result<String, Failure> {
    let here = locations()?;
    let now = SystemClock.now();
    // Asking makes no store.
    let on = match SqliteStore::is_in(&here.data) {
        true => SqliteStore::open(&here.data).and_then(|store| {
            Ok([
                Thing::Limits.setting(&store)?,
                Thing::Prices.setting(&store)?,
            ])
        }),
        false => Ok([true; 2]),
    };
    let on = on.map_err(|error| cannot_open(&error, &here.data))?;
    let (prices, _) = prices::Saved::read(&here.data);
    Ok(says(&Standing {
        can: CAN,
        on,
        daemon_runs: pacer_client::any_daemon(&here.data).is_some(),
        // Where nobody is to ask with them they are not read.
        logins: match CAN && on[0] {
            true => logins_here(&here, now),
            false => vec![],
        },
        now,
        prices: prices.checked(),
        unanswered: Unanswered::read(&here.data),
    }))
}

struct Standing {
    can: bool,
    on: [bool; 2],
    daemon_runs: bool,
    logins: Vec<LoginSeen>,
    now: UtcMs,
    prices: Option<Day>,
    unanswered: Option<Unanswered>,
}

fn says(now: &Standing) -> String {
    let prices = now.prices.map_or_else(String::new, |day| {
        format!(" The list here was checked on {day}.")
    });
    if !now.can {
        return format!(
            "This Pacer was built without the code that asks servers, so it asks for neither \
             limits nor prices.{prices}\n"
        );
    }
    let word = |on| if on { "on" } else { "off" };
    let [limits, all_prices] = now.on;
    let mut out = format!("Limits: {}.\n", word(limits));
    for login in &now.logins {
        // One of two folders is usually not there.
        if login.state == LoginState::Not(pacer_source_claude::NoLogin::Missing) {
            continue;
        }
        let plan = login.plan.as_ref();
        let plan = plan.map_or_else(String::new, |plan| format!(" ({plan})"));
        let sentence = login.state.sentence();
        out += &format!("  {} {sentence}{plan}.\n", login.file.display());
        if let Some(last) = login.last {
            out += &format!("    {}\n", came_of(last, now.now));
        }
    }
    out += &format!("Prices: {}.{prices}\n", word(all_prices));
    // Of before they were turned off, it would say nothing that matters.
    if let Some(unanswered) = now.unanswered.as_ref().filter(|_| all_prices) {
        out += &format!("  {}\n", unanswered.sentence(now.now));
    }
    if !now.daemon_runs && now.on.contains(&true) {
        out += "The daemon asks for them, and none runs.\n";
    }
    out
}

fn read(words: Vec<OsString>) -> Result<Task, Failure> {
    let mut words = lexopt::Parser::from_args(words);
    let mut said = vec![];
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(Task::Help),
            Value(word) => said.push(word.string().map_err(misused)?),
            other => return Err(misused(other.unexpected())),
        }
    }
    let said: Vec<_> = said.iter().map(String::as_str).collect();
    let (thing, turn) = match said[..] {
        [] => return Ok(Task::Show),
        [thing, turn] => (thing, turn),
        _ => ("", ""),
    };
    let thing = THINGS.iter().find(|(word, _)| *word == thing);
    let on = ["off", "on"].iter().position(|word| *word == turn);
    match (thing, on) {
        (Some((_, thing)), Some(on)) => Ok(Task::Turn(*thing, on == 1)),
        _ => Err(Failure::misused(
            "`pacer online` takes `limits` or `prices` and then `on` or `off`, or nothing.",
        )),
    }
}

#[cfg(test)]
mod tests;
