//! What takes a server to know: the limits of logins that nobody works with here, and new
//! prices. Only the daemon asks for either, each has a switch (`pacer online`), and a
//! program that was built without the feature `online` has no code that could.

mod asked;
mod desk;
mod keychain;
mod limits;
mod unanswered;
// Tells of a model that a fresh list still lacks: only a program with network code fetches
// one (`web`), and only it tells anybody anything (`reports`).
#[cfg(feature = "online")]
mod unpriced;

#[cfg(feature = "online")]
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::sync::Arc;
#[cfg(feature = "online")]
use std::sync::Mutex;
use std::time::Duration;

use lexopt::prelude::{Long, Short, Value, ValueExt};
use pacer_daemon::{AskSwitcher, Errand, Hub, Looked, NowAndThen};
use pacer_domain::settings::SettingName;
use pacer_domain::{AccountId, Day, Slot, SlotSpan, UtcMs};
use pacer_engine::holds;
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, Keychain, Store, StoreResult, UsageQuery, Vault, Web};
use pacer_source_claude::{
    Asking, LoginSeen, LoginState, NoLogin, logins, signed_in_at, switcher_now,
};
use pacer_store_sqlite::SqliteStore;

use crate::Failure;
use crate::args::misused;
use crate::open::{Pacer, cannot_open, locations, places};
use crate::prices::{self, Fetched};
use crate::reports;

pub use asked::{NO_SERVER, ago, sentence as came_of};
pub use keychain::KeychainUse;
use unanswered::Unanswered;

const HELP: &str = "\
pacer online [limits|prices on|off]: what the daemon asks servers for, and
whether it does.

  limits   how full the limits of each login on this computer are, every few
           minutes, from Anthropic. Without it Pacer knows only what Claude Code
           tells while somebody uses it here.
  prices   new prices, every 6 hours, from pacer.andrechek.com. Every hour while
           a model that you use has none.

Without options it says how things stand. No other command goes to the network
but `pacer update` and `pacer tokens add`, and without a daemon nothing here
happens. Pacer keeps a copy of each login's token that it asks with, where only
you can read it (`pacer tokens`), and never renews, changes or shows one.
";

/// More of that on a Mac.
const HELP_KEYCHAIN: &str = "\
pacer online keychain|desktop on|off: what `limits` may read on this Mac.

  keychain  the login that Claude Code keeps in the keychain. On unless you
            turn it off; reading it brings up no dialog.
  desktop   Claude Desktop's logins, with its key in the keychain. Off until
            you turn it on: the keychain asks you for that key, each time, so
            Pacer asks for it only when Desktop has another login and none that
            Pacer kept from it works. A no stands until you turn it on again.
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
    /// Whether the login in a Mac's keychain may be read for the limits.
    Keychain,
    /// Whether Claude Desktop's logins may be read, with its key in the keychain.
    Desktop,
}

const THINGS: [(&str, Thing); 4] = [
    ("limits", Thing::Limits),
    ("prices", Thing::Prices),
    ("keychain", Thing::Keychain),
    ("desktop", Thing::Desktop),
];

impl Thing {
    /// For this computer alone, as the logins and the daemon are.
    const fn name(self) -> SettingName {
        match self {
            Self::Limits => SettingName::OnlineLimits,
            Self::Prices => SettingName::OnlinePrices,
            Self::Keychain => SettingName::OnlineKeychain,
            Self::Desktop => SettingName::OnlineDesktop,
        }
    }

    /// Only on a computer with a keychain.
    fn is_of_the_keychain(self) -> bool {
        matches!(self, Self::Keychain | Self::Desktop)
    }

    /// When it was last turned on, where it is on.
    fn since(self, store: &dyn Store) -> Option<UtcMs> {
        let name = self.name();
        let said = store.setting(&name.key(), &name.scope(store.id())).ok()??;
        (said.value == Some(true.into())).then_some(said.at)
    }

    fn setting(self, store: &dyn Store) -> StoreResult<bool> {
        Ok(holds(store, &self.name())? == Some(true.into()))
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

/// Asks claude-swap how it numbers the accounts.
pub fn switcher(here: &Locations) -> AskSwitcher {
    let home = here.home.clone();
    Box::new(move || switcher_now(&home, std::env::var_os("XDG_DATA_HOME").as_ref()))
}

/// Long enough for somebody to answer the dialog that Claude Desktop's key brings up.
const ANSWERED: Duration = Duration::from_secs(90);

/// What the daemon does of it. `/v1/tokens` is answered from what the errand that asks for
/// limits says.
pub fn errands(pacer: &Pacer, here: &Locations, hub: &Hub) -> Vec<Errand> {
    let asking = Asking::new(
        places(here),
        std::env::var_os("XDG_DATA_HOME").as_ref(),
        pacer.store.id().clone(),
        pacer.data.join(ASKED),
    );
    let shared = Arc::new(desk::Shared::default());
    hub.tokens_with(Box::new(desk::Desk {
        shared: Arc::clone(&shared),
        store: pacer.store.clone(),
        web: web(),
        writer: pacer.store.id().clone(),
    }));
    // Without a web too: whose the logins are is in files, as far as a switcher says it.
    let asks = limits::Asks {
        web: web(),
        keychain: keychain::of(&here.home).ok(),
        desktop: keychain::of(&here.home).ok().map(|it| it.within(ANSWERED)),
        vault: vault(here),
        programs: Some(Box::new(pacer_platform_native::SystemPrograms)),
    };
    let limits = limits::errand(pacer.store.clone(), asking, asks, shared);
    let prices = web().map(|web| look_for_prices(pacer, web));
    [limits].into_iter().chain(prices).collect()
}

#[cfg(unix)]
fn vault(here: &Locations) -> Option<Box<dyn Vault>> {
    Some(pacer_platform_native::vault::of(here))
}

/// Not yet: a file that only its owner may read is made otherwise there.
#[cfg(not(unix))]
fn vault(_: &Locations) -> Option<Box<dyn Vault>> {
    None
}

fn look_for_prices(pacer: &Pacer, web: Box<dyn Web>) -> Errand {
    let (store, data) = (pacer.store.clone(), pacer.data.clone());
    #[cfg(feature = "online")]
    let told = Mutex::new(BTreeSet::new());
    let (found, finds) = std::sync::mpsc::channel();
    let look = move || {
        if !Thing::Prices.is_on(store.as_ref()) {
            return Looked::Off;
        }
        #[cfg(feature = "online")]
        let fetched = unpriced::fetch_and_tell(
            web.as_ref(),
            store.as_ref(),
            &data,
            &SystemClock,
            &told,
            reports::unpriced_model,
        );
        #[cfg(not(feature = "online"))]
        let fetched = prices::fetch(web.as_ref(), &data, SystemClock.now());
        let (looked, trouble) = match fetched {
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
    let store = pacer.store.clone();
    let mut look = NowAndThen::new(prices::EVERY, pacer.data.join(LOOKED), look)
        .sooner_if(move || misses_a_price(store.as_ref(), SystemClock.now()));
    Box::new(move |hub| {
        reports::trial_panic("errands");
        look.turn(hub);
        if finds.try_iter().next().is_some() {
            hub.look_again(); // and count anew what was used of models with another price
        }
    })
}

/// How far back a request counts. Whoever looks at the costs of an older day does not wait
/// for a price, and the list is fetched hourly while there is one that lacks it.
const LATE_MS: i64 = 2 * 24 * 60 * 60 * 1000;

/// Whether something was used of late that has no price, as on the day that a model comes
/// out. Who looks at the costs of that day waits for it.
fn misses_a_price(store: &dyn Store, now: UtcMs) -> bool {
    let used = store.usage(&UsageQuery {
        span: Some(SlotSpan {
            from: UtcMs(now.0 - LATE_MS).slot(),
            to: Slot(now.slot().0 + 1),
        }),
        ..UsageQuery::default()
    });
    used.is_ok_and(|used| used.value.iter().any(|row| row.usage.unpriced > 0))
}

/// Claude Code's logins here, with what came of the last question with each.
/// Without a store nothing was turned on.
pub fn logins_here(here: &Locations, store: Option<&dyn Store>, now: UtcMs) -> Vec<LoginSeen> {
    let may_look = KeychainUse::find(here, store) == Some(KeychainUse::On);
    logins(&places(here), may_look, &here.data.join(ASKED), now)
}

/// Whose login a Claude Code that began here at `at` found, where that is sure. With limits
/// off no login is read, for this neither.
pub fn login_at(pacer: &Pacer, here: &Locations, at: UtcMs) -> Option<AccountId> {
    let may_be_read = CAN && Thing::Limits.is_on(pacer.store.as_ref());
    let asked = pacer.data.join(ASKED);
    let keychain = Thing::Keychain.is_on(pacer.store.as_ref());
    let keychain = keychain.then(|| keychain::of(&here.home).ok()).flatten();
    // An agent waits for this, and it takes some hundredths of a second.
    let keychain = keychain.map(|keychain| keychain.within(Duration::from_secs(1)));
    let keychain = keychain.as_ref().map(|keychain| keychain as &dyn Keychain);
    may_be_read.then(|| signed_in_at(&places(here), keychain, &asked, at))?
}

/// For setup, before somebody says yes to a daemon: whether that one will ask for limits,
/// and whether for prices. Asking makes no store.
pub fn will_ask(here: &Locations) -> [bool; 2] {
    let store = SqliteStore::is_in(&here.data).then(|| SqliteStore::open(&here.data));
    let Ok(store) = store.transpose() else {
        return [false; 2];
    };
    let store = store.as_ref().map(|store| store as &dyn Store);
    let is_on = |thing: Thing| CAN && store.is_none_or(|store| thing.is_on(store));
    let has_login = || {
        let logins = logins_here(here, store, SystemClock.now());
        let missing = LoginState::Not(NoLogin::Missing);
        logins.iter().any(|login| login.state != missing)
    };
    [is_on(Thing::Limits) && has_login(), is_on(Thing::Prices)]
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
        Task::Help if keychain::is_here() => return Ok(format!("{HELP}\n{HELP_KEYCHAIN}")),
        Task::Help => return Ok(HELP.to_owned()),
        Task::Show => {}
        Task::Turn(thing, on) => Pacer::for_limits(std::sync::Arc::new(SystemClock))?
            .set(&thing.name(), Some(&on.into()))?,
    }
    show()
}

fn show() -> Result<String, Failure> {
    let here = locations()?;
    let now = SystemClock.now();
    // Asking makes no store.
    let store = SqliteStore::is_in(&here.data).then(|| SqliteStore::open(&here.data));
    let cannot = |error| cannot_open(&error, &here.data);
    let store = store.transpose().map_err(cannot)?;
    let store = store.as_ref().map(|store| store as &dyn Store);
    let is_on = |thing: Thing| store.map_or(Ok(true), |store| thing.setting(store));
    let on = [Thing::Limits, Thing::Prices].map(is_on);
    let [limits, all_prices] = on;
    let on = [limits.map_err(cannot)?, all_prices.map_err(cannot)?];
    let (prices, _) = prices::Saved::read(&here.data);
    Ok(says(&Standing {
        can: CAN,
        on,
        daemon_runs: pacer_client::any_daemon(&here.data).is_some(),
        // Where nobody is to ask with them they are not read.
        logins: match CAN && on[0] {
            true => logins_here(&here, store, now),
            false => vec![],
        },
        keychain: KeychainUse::find(&here, store),
        desktop: keychain::is_here()
            .then(|| store.is_some_and(|store| Thing::Desktop.is_on(store))),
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
    keychain: Option<KeychainUse>,
    /// Whether Claude Desktop's logins may be read, where there is a keychain.
    desktop: Option<bool>,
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
        if login.state == LoginState::Not(NoLogin::Missing) {
            continue;
        }
        let plan = login.plan.as_ref();
        let plan = plan.map_or_else(String::new, |plan| format!(" ({plan})"));
        let sentence = login.state.sentence();
        out += &format!("  {} {sentence}{plan}.\n", login.place);
        if let Some(last) = login.last {
            out += &format!("    {}\n", came_of(last, now.now));
        }
    }
    out += &format!("Prices: {}.{prices}\n", word(all_prices));
    // Of before they were turned off, it would say nothing that matters.
    if let Some(unanswered) = now.unanswered.as_ref().filter(|_| all_prices) {
        out += &format!("  {}\n", unanswered.sentence(now.now));
    }
    if let Some(keychain) = now.keychain {
        out += &format!("Keychain: {}\n", keychain.sentence());
    }
    if let Some(desktop) = now.desktop {
        out += &format!("Desktop: {}.\n", word(desktop));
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
    let is_here = keychain::is_here();
    let mut things = THINGS
        .iter()
        .filter(|(_, it)| is_here || !it.is_of_the_keychain());
    let thing = things.find(|(word, _)| *word == thing);
    let on = ["off", "on"].iter().position(|word| *word == turn);
    match (thing, on) {
        (Some((_, thing)), Some(on)) => Ok(Task::Turn(*thing, on == 1)),
        _ if is_here => Err(Failure::misused(
            "`pacer online` takes `limits`, `prices`, `keychain` or `desktop` and then `on` or \
             `off`, or nothing.",
        )),
        _ => Err(Failure::misused(
            "`pacer online` takes `limits` or `prices` and then `on` or `off`, or nothing.",
        )),
    }
}

#[cfg(test)]
mod tests;
