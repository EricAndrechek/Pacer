//! What somebody set up in the app, as the settings of `core/docs/settings.md`.
//!
//! What is said here counts before what the app says, whenever it was said: a wish of the
//! app's is stored only where nobody said anything, or where an earlier import did and the
//! app was changed since.

mod accounts;
mod alerts;
mod api;
mod collections;
mod desktop;
mod projects;

use std::collections::BTreeMap;
use std::path::Path;

use pacer_domain::settings::{COLOR_SEED, SettingName};
use pacer_domain::{SettingChange, UtcMs};
use pacer_ports::{Batch, Deriver, Secret, Store};
use serde_json::{Value, json};

use crate::check::Held;
use crate::error::{Error, Result};
use crate::old::OldStore;
use crate::projects::Here;
use crate::take_in::Target;
use crate::{is_marked, mark};

use api::Token;
use projects::Projects;

pub use api::TokenPlace;

/// When something was said of which the app did not keep when: before any other word, also
/// one that comes from another machine later.
const NO_TIME: UtcMs = UtcMs(0);

/// Settings of one kind, for people. In the order they are told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Projects that are one, or two.
    Pair,
    Color,
    /// What the app made a project's colour of, as nobody chose one.
    Seed,
    Budget,
    Collection,
    Folders,
    /// What somebody calls an account.
    Name,
    Limit,
    Rule,
    /// The day's cost, the day's summary, a reset.
    Alert,
    /// Of the local API.
    Port,
    /// Of the local API. No setting, but as much somebody's choice.
    Token,
    /// Where other Claude Desktops are.
    Desktops,
    /// That Claude Desktop's logins are read.
    Logins,
}

impl Kind {
    fn of(name: &SettingName) -> Self {
        match name {
            SettingName::ProjectPair(..) => Self::Pair,
            SettingName::ProjectColor(_) => Self::Color,
            SettingName::ProjectBudget(_) => Self::Budget,
            SettingName::Collection(_) => Self::Collection,
            SettingName::CollectionFolders(_) => Self::Folders,
            SettingName::AccountName(_) => Self::Name,
            SettingName::AlertLimit { .. } => Self::Limit,
            SettingName::AlertRule(_) => Self::Rule,
            SettingName::ApiPort => Self::Port,
            SettingName::DesktopFolders => Self::Desktops,
            SettingName::OnlineDesktop => Self::Logins,
            _ => Self::Alert,
        }
    }
}

/// Why something is not set up here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Left {
    /// An alert for a limit of one account. Here a limit has one for every account.
    OfOneAccount,
    /// Two folders that somebody took apart, of one repository: it has one name here.
    OneRepository,
    /// A project whose work is also in what the app had as another one. To make it one would
    /// make those two one.
    InAnothers,
    /// A name that an account switcher gave an account, and nobody in the app.
    OfTheSwitcher,
    /// The local API, as here it cannot be at such an address or have such a token.
    Api,
    /// The token of the local API, which is open here without one.
    Token,
    /// It does not say enough, or something that cannot be.
    Unreadable,
    /// The transcripts of a Claude Desktop whose Claude Code keeps them in a folder of its own.
    OfDesktops,
    /// That a limit will be full before it resets: nothing here says it yet.
    Pace,
    /// Alerts by what the app guessed between two readings.
    Estimates,
    /// Alerts that somebody wanted to hear of after the next reset.
    Muted,
}

/// What became of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetUp {
    /// Stored just now.
    pub stored: BTreeMap<Kind, u64>,
    /// Somebody has said otherwise here, and that stays.
    pub otherwise: u64,
    pub left: LeftOut,
}

/// What each is called in the app, or the folder that it is about. `None` where it has no
/// name, or there can be only one.
pub type LeftOut = BTreeMap<Left, Vec<Option<String>>>;

/// One setting as the app has it.
struct Wish {
    name: SettingName,
    /// The other names that somebody can have said the same of: a project can have several.
    also: Vec<SettingName>,
    value: Value,
    at: UtcMs,
}

impl Wish {
    fn new(name: SettingName, value: Value, at: UtcMs) -> Self {
        Self {
            name,
            also: vec![],
            value,
            at,
        }
    }

    /// What somebody knows it by: its own name, or where the project is that it is about.
    fn called(&self) -> Option<String> {
        if let SettingName::ProjectColor(it) | SettingName::ProjectBudget(it) = &self.name {
            return Some(it.place().to_owned());
        }
        let own = self.value.get("name").and_then(Value::as_str);
        own.map(str::to_owned).or_else(|| self.name.about().pop())
    }
}

/// Everything that the app has, each setting once.
#[derive(Default)]
struct Wishes<'a> {
    all: BTreeMap<SettingName, Wish>,
    /// Of the local API, where that is on and has one.
    token: Option<&'a Secret>,
    left: LeftOut,
}

impl<'a> Wishes<'a> {
    /// Of two for one setting the later one counts.
    fn add(&mut self, mut wish: Wish) {
        match wish.name.settle(&wish.value) {
            Ok(value) => wish.value = value,
            Err(_) => return self.leave(Left::Unreadable, wish.called()),
        }
        let there = self.all.get(&wish.name);
        if there.is_none_or(|there| there.at <= wish.at) {
            self.all.insert(wish.name.clone(), wish);
        }
    }

    fn leave(&mut self, why: Left, name: Option<String>) {
        self.left.entry(why).or_default().push(name);
    }

    fn read(
        old: &'a OldStore,
        store: &dyn Store,
        rules: &dyn Deriver,
        token: &dyn TokenPlace,
    ) -> Result<Self> {
        let mut wishes = Self::default();
        let mut here = Here::read(store, rules)?;
        let mut projects = Projects::new(old, &mut here)?;
        // First, as the others are about the projects that there are then.
        projects.join(old, &mut wishes)?;
        projects.colors(old, &mut wishes)?;
        projects.budgets(old, &mut wishes)?;
        collections::collections(old, &projects, &mut wishes)?;
        accounts::names(old, &mut wishes)?;
        alerts::alerts(old, &mut wishes)?;
        if let Some(preferences) = &old.preferences {
            api::api(preferences, token, &mut wishes);
            desktop::folders(preferences, &old.home, &mut wishes);
            desktop::logins(preferences, &mut wishes);
        }
        Ok(wishes)
    }
}

/// What to do about a wish.
enum Fate {
    /// With this time.
    Store(UtcMs),
    /// What somebody said here stays, and gets with it what nobody can say: the seed of a
    /// colour.
    Add(SettingChange),
    /// It is so already.
    Holds,
    Otherwise,
}

const HEX: &str = "hex";

/// Every setting that was ever said and holds here, if only that it is taken back.
struct Said(BTreeMap<SettingName, SettingChange>);

impl Said {
    fn read(store: &dyn Store) -> Result<Self> {
        let all = store.settings()?.value.into_iter();
        let named = all.filter_map(|change| Some((SettingName::read(&change.key)?, change)));
        let here = named.filter(|(name, change)| change.scope == name.scope(store.id()));
        Ok(Self(here.collect()))
    }

    fn fate(&self, wish: &Wish) -> Fate {
        let is_ours = |change: &SettingChange| is_marked(&change.extras);
        let also = wish.also.iter().filter_map(|name| self.0.get(name));
        let also = also.filter(|said| !is_ours(said));
        match self.0.get(&wish.name) {
            Some(said) if said.value.as_ref() == Some(&wish.value) => Fate::Holds,
            // The app was changed since the last import, and nobody said anything here.
            Some(said) if is_ours(said) => Fate::Store(wish.at.max(UtcMs(said.at.0 + 1))),
            Some(said) => beside(wish, said),
            None => match also.max_by_key(|said| said.at) {
                Some(said) => beside(wish, said),
                None if wish.name.unless_said().as_ref() == Some(&wish.value) => Fate::Holds,
                None => Fate::Store(wish.at),
            },
        }
    }

    /// What is stored of one that is: whether somebody chose that colour, or the app did.
    fn kind(&self, wish: &Wish) -> Kind {
        let kind = Kind::of(&wish.name);
        let hex = wish.value.get(HEX);
        let said = self.0.get(&wish.name).and_then(|said| said.value.as_ref());
        match kind {
            Kind::Color if hex.is_none() || said.and_then(|it| it.get(HEX)) == hex => Kind::Seed,
            kind => kind,
        }
    }
}

/// What becomes of `wish` where somebody `said` something here.
fn beside(wish: &Wish, said: &SettingChange) -> Fate {
    let Some(seed) = wish.value.get(COLOR_SEED) else {
        return Fate::Otherwise;
    };
    let is_there = |value: &Value| value.get(COLOR_SEED).is_some();
    if said.value.as_ref().is_some_and(is_there) {
        // Nobody chose that colour in the app, so nothing is otherwise.
        return match wish.value.get(HEX) {
            Some(_) => Fate::Otherwise,
            None => Fate::Holds,
        };
    }
    let mut value = said.value.clone().unwrap_or_else(|| json!({}));
    value[COLOR_SEED] = seed.clone();
    // Without the mark: it is still what somebody said, and no import changes that.
    Fate::Add(SettingChange {
        value: Some(value),
        at: UtcMs(said.at.0 + 1),
        ..said.clone()
    })
}

/// Stores what the app has that nobody has said here. The requests have to be in the store,
/// and their folders looked at: before that nobody knows which projects there are.
pub fn set_up(old: &OldStore, into: &mut Target) -> Result<SetUp> {
    let wishes = Wishes::read(old, into.store, into.rules, into.token)?;
    let said = Said::read(into.store)?;
    let token = Token::of(&wishes, &said, into.token);
    let mut done = SetUp {
        left: wishes.left,
        ..SetUp::default()
    };
    if let Some(preferences) = &old.preferences {
        done.left.extend(alerts::no_more(preferences, into.now));
    }
    match token {
        // Before the port is set: a daemon opens that at once, and for everybody where there
        // is no token.
        Token::Put(token) => {
            into.token
                .put(token)
                .map_err(|it| Error::Token(it.kind()))?;
            done.stored.insert(Kind::Token, 1);
        }
        Token::Holds => {}
        Token::Otherwise => done.otherwise += 1,
        Token::Without => done.left.entry(Left::Token).or_default().push(None),
    }
    store(wishes.all, &said, into, &mut done)?;
    Ok(done)
}

/// Where other Claude Desktops are, which has to be known before the transcripts are read: what
/// the old store has without an id is taken in only where no transcript tells it. Says how many
/// settings were stored. [`set_up`] does the same again and says what is left out of it.
pub fn set_up_desktops(old: &OldStore, into: &mut Target) -> Result<u64> {
    let mut wishes = Wishes::default();
    if let Some(preferences) = &old.preferences {
        desktop::folders(preferences, &old.home, &mut wishes);
    }
    let mut done = SetUp::default();
    store(wishes.all, &Said::read(into.store)?, into, &mut done)?;
    Ok(done.stored.values().sum())
}

fn store(
    wishes: BTreeMap<SettingName, Wish>,
    said: &Said,
    into: &mut Target,
    done: &mut SetUp,
) -> Result<()> {
    let mut settings = vec![];
    for (name, wish) in wishes {
        match said.fate(&wish) {
            Fate::Store(at) => {
                *done.stored.entry(said.kind(&wish)).or_default() += 1;
                let mut change = name.change(Some(wish.value), at, into.store.id().clone());
                mark(&mut change.extras);
                // A time that cannot be is no reason to lose what somebody set up.
                if change.check().is_err() {
                    change.at = NO_TIME;
                }
                settings.push(change);
            }
            Fate::Add(mut change) => {
                *done.stored.entry(Kind::Seed).or_default() += 1;
                change.writer = into.store.id().clone();
                done.otherwise += u64::from(wish.value.get(HEX).is_some());
                settings.push(change);
            }
            Fate::Holds => {}
            Fate::Otherwise => done.otherwise += 1,
        }
    }
    if !settings.is_empty() {
        let batch = Batch {
            settings,
            only_copy: true,
            ..Batch::default()
        };
        into.ledger.apply(batch, into.rules)?;
    }
    Ok(())
}

/// The settings that the app has, and the token of its API. Missing is one that neither holds
/// here nor was said otherwise, and a pair of projects that are still two.
pub fn check(
    old: &OldStore,
    store: &dyn Store,
    rules: &dyn Deriver,
    token: &dyn TokenPlace,
) -> Result<Held> {
    let wishes = Wishes::read(old, store, rules, token)?;
    let said = Said::read(store)?;
    let is_token_missing = matches!(Token::of(&wishes, &said, token), Token::Put(_));
    let missing = wishes.all.values();
    let missing = missing.filter(|wish| matches!(said.fate(wish), Fate::Store(_) | Fate::Add(_)));
    Ok(Held {
        there: wishes.all.len() as u64 + u64::from(wishes.token.is_some()),
        missing: missing.count() as u64 + u64::from(is_token_missing),
        wrong: 0,
    })
}

/// A folder that the app wrote with `~` for the home folder, as a whole path.
fn written_out(folder: &str, home: &Path) -> Option<String> {
    if folder.starts_with('/') {
        return Some(folder.to_owned());
    }
    // `~alex` is another's.
    let rest = folder.strip_prefix('~')?;
    if !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    Some(format!("{}{rest}", home.to_str()?))
}
