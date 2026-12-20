//! What somebody set up in the app, as the settings of `core/docs/settings.md`.
//!
//! What is said here counts before what the app says, whenever it was said: a wish of the
//! app's is stored only where nobody said anything, or where an earlier import did and the
//! app was changed since.

mod alerts;
mod collections;
mod projects;

use std::collections::BTreeMap;

use pacer_domain::settings::SettingName;
use pacer_domain::{SettingChange, UtcMs};
use pacer_ports::{Batch, Deriver, Store};
use serde_json::Value;

use crate::check::Held;
use crate::error::Result;
use crate::old::OldStore;
use crate::projects::Here;
use crate::take_in::Target;
use crate::{is_marked, mark};

use projects::Projects;

/// When something was said of which the app did not keep when: before any other word, also
/// one that comes from another machine later.
const NO_TIME: UtcMs = UtcMs(0);

/// Settings of one kind, for people. In the order they are told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Projects that are one, or two.
    Pair,
    Color,
    Budget,
    Collection,
    Folders,
    Limit,
    Rule,
    /// The day's cost, the day's summary, a reset.
    Alert,
}

impl Kind {
    fn of(name: &SettingName) -> Self {
        match name {
            SettingName::ProjectPair(..) => Self::Pair,
            SettingName::ProjectColor(_) => Self::Color,
            SettingName::ProjectBudget(_) => Self::Budget,
            SettingName::Collection(_) => Self::Collection,
            SettingName::CollectionFolders(_) => Self::Folders,
            SettingName::AlertLimit { .. } => Self::Limit,
            SettingName::AlertRule(_) => Self::Rule,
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
    /// It does not say enough, or something that cannot be.
    Unreadable,
}

/// What became of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetUp {
    /// Stored just now.
    pub stored: BTreeMap<Kind, u64>,
    /// Somebody has said otherwise here, and that stays.
    pub otherwise: u64,
    pub left: BTreeMap<Left, u64>,
}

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
}

/// Everything that the app has, each setting once.
#[derive(Default)]
struct Wishes {
    all: BTreeMap<SettingName, Wish>,
    left: BTreeMap<Left, u64>,
}

impl Wishes {
    /// Of two for one setting the later one counts.
    fn add(&mut self, mut wish: Wish) {
        match wish.name.settle(&wish.value) {
            Ok(value) => wish.value = value,
            Err(_) => return self.leave(Left::Unreadable),
        }
        let there = self.all.get(&wish.name);
        if there.is_none_or(|there| there.at <= wish.at) {
            self.all.insert(wish.name.clone(), wish);
        }
    }

    fn leave(&mut self, why: Left) {
        *self.left.entry(why).or_default() += 1;
    }

    fn read(old: &OldStore, store: &dyn Store, rules: &dyn Deriver) -> Result<Self> {
        let mut wishes = Self::default();
        let mut here = Here::read(store, rules)?;
        let mut projects = Projects::new(old, &mut here)?;
        // First, as the others are about the projects that there are then.
        projects.join(old, &mut wishes)?;
        projects.colors(old, &mut wishes)?;
        projects.budgets(old, &mut wishes)?;
        collections::collections(old, &projects, &mut wishes)?;
        alerts::alerts(old, &mut wishes)?;
        Ok(wishes)
    }
}

/// What to do about a wish.
enum Fate {
    /// With this time.
    Store(UtcMs),
    /// It is so already.
    Holds,
    Otherwise,
}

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
        let mut also = wish.also.iter().filter_map(|name| self.0.get(name));
        match self.0.get(&wish.name) {
            Some(said) if said.value.as_ref() == Some(&wish.value) => Fate::Holds,
            // The app was changed since the last import, and nobody said anything here.
            Some(said) if is_ours(said) => Fate::Store(wish.at.max(UtcMs(said.at.0 + 1))),
            Some(_) => Fate::Otherwise,
            None if also.any(|said| !is_ours(said)) => Fate::Otherwise,
            None if wish.name.unless_said().as_ref() == Some(&wish.value) => Fate::Holds,
            None => Fate::Store(wish.at),
        }
    }
}

/// Stores what the app has that nobody has said here. The requests have to be in the store,
/// and their folders looked at: before that nobody knows which projects there are.
pub fn set_up(old: &OldStore, into: &mut Target) -> Result<SetUp> {
    let wishes = Wishes::read(old, into.store, into.rules)?;
    let said = Said::read(into.store)?;
    let mut done = SetUp {
        left: wishes.left,
        ..SetUp::default()
    };
    let mut settings = vec![];
    for (name, wish) in wishes.all {
        match said.fate(&wish) {
            Fate::Store(at) => {
                *done.stored.entry(Kind::of(&name)).or_default() += 1;
                let mut change = name.change(Some(wish.value), at, into.store.id().clone());
                mark(&mut change.extras);
                // A time that cannot be is no reason to lose what somebody set up.
                if change.check().is_err() {
                    change.at = NO_TIME;
                }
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
    Ok(done)
}

/// The settings that the app has. Missing is one that neither holds here nor was said
/// otherwise, and a pair of projects that are still two.
pub fn check(old: &OldStore, store: &dyn Store, rules: &dyn Deriver) -> Result<Held> {
    let wishes = Wishes::read(old, store, rules)?;
    let said = Said::read(store)?;
    let missing = wishes.all.values();
    let missing = missing.filter(|wish| matches!(said.fate(wish), Fate::Store(_)));
    Ok(Held {
        there: wishes.all.len() as u64,
        missing: missing.count() as u64,
        wrong: 0,
    })
}
