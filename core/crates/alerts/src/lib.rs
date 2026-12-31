//! What there is to tell somebody: that a limit fills or was reset, what a day or a project
//! cost, and that a login ends. Facts and settings go in, notices come out, and what was told already is in
//! a [`Memory`] that whoever calls this keeps.
//!
//! Nothing is told of what was before: the first time that something is seen only says where
//! it stands, and from then on it is told of what changes.

mod day;
mod early;
mod limits;
mod logins;
mod memory;
mod wants;
mod words;

use std::collections::BTreeMap;
use std::ops::Range;

use pacer_domain::settings::SettingName;
use pacer_domain::{AccountId, Day, LoginEnd, ProviderId, UtcMs};
use pacer_ports::Notice;
use serde::{Deserialize, Serialize};

pub use memory::Memory;
pub use wants::Wants;

pub(crate) const MINUTE_MS: i64 = 60_000;
pub(crate) const HOUR_MS: i64 = 60 * MINUTE_MS;
pub(crate) const DAY_MS: i64 = 24 * HOUR_MS;

/// How full a limit was, and when that was said.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub at: UtcMs,
    pub percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets: Option<UtcMs>,
}

/// One limit of one account, as it stands.
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    pub agent: ProviderId,
    /// `None` where nobody knows whose it is.
    pub account: Option<AccountId>,
    /// The [identity](pacer_domain::LimitReading::identity) that it is shown by, and then
    /// those that a setting or the memory has for it besides: a limit that its provider only
    /// numbered has another one once its name is known.
    pub names: Vec<String>,
    /// What people call it.
    pub label: String,
    /// What they call the account, where there are several.
    pub account_label: Option<String>,
    pub length_ms: i64,
    /// It is the account's that is used now, and counts everything.
    pub is_in_front: bool,
    pub level: Level,
    /// The whole points that a live estimate of it reached since `level`, where there is one
    /// that alerts may go by: not one on rates borrowed from another account
    /// (`core/docs/live-estimate.md`).
    pub estimate: Option<f64>,
    /// The live estimate of it stands down for a reason of its own: there is none now, and not
    /// only none yet. What it told of that no reading came to is then doubted.
    pub estimate_down: bool,
}

/// The levels of one limit of another account.
#[derive(Debug, Clone, PartialEq)]
pub struct Elsewhere {
    /// It is the same limit, only of somebody else.
    pub is_same: bool,
    pub length_ms: i64,
    /// The oldest first.
    pub levels: Vec<Level>,
}

/// What was spent, of everybody or of one account.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sums {
    /// In dollars.
    pub today: f64,
    /// On the six days before.
    pub before: f64,
    /// Tokens of today that no cache had, in and out.
    pub tokens: f64,
}

/// A project with a budget, and what was spent of that.
#[derive(Debug, Clone, PartialEq)]
pub struct Budget {
    pub project: String,
    pub name: String,
    pub day_usd: Option<f64>,
    pub week_usd: Option<f64>,
    pub spent: Sums,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spent {
    pub all: Sums,
    pub accounts: BTreeMap<AccountId, Sums>,
    /// Those of today, the dearest first.
    pub models: Vec<String>,
    pub budgets: Vec<Budget>,
}

/// An account's login, as it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub end: LoginEnd,
    /// What people call the account.
    pub label: String,
    /// How it is renewed, as a person is told: `Renew with …`.
    pub renew: String,
}

/// What is known at one moment.
pub struct Facts<'a> {
    pub now: UtcMs,
    pub today: Day,
    /// What a clock on the wall shows, 0 to 23.
    pub hour: u8,
    pub limits: &'a [Limit],
    /// `None` where nobody has counted it.
    pub spent: Option<&'a Spent>,
    /// What the limits of the other accounts did in a stretch of time, of those that count
    /// everything. Only asked once a limit has fallen before its time.
    pub elsewhere: &'a dyn Fn(&Limit, Range<UtcMs>) -> Vec<Elsewhere>,
    /// Of each account whose login ends. `None` where nobody looked at the logins yet: then
    /// nothing is judged of them.
    pub logins: Option<&'a [Login]>,
}

/// What to do about it, in this order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Say {
    /// The ids of notices that are not true any more.
    pub withdraw: Vec<String>,
    pub post: Vec<Notice>,
    /// Their limit was reset before the moment they were said to last until.
    pub unmute: Vec<SettingName>,
}

/// Compares `facts` with `memory`, which is of the facts from then on. What is to be said has
/// to be said once: the memory has it as said already.
pub fn judge(facts: &Facts, wants: &Wants, memory: &mut Memory) -> Say {
    let mut say = Say::default();
    limits::judge(facts, wants, memory, &mut say);
    if let Some(spent) = facts.spent {
        day::judge(facts, spent, wants, memory, &mut say);
    }
    if let Some(logins) = facts.logins {
        logins::judge(facts.now, logins, wants, memory, &mut say);
    }
    say
}

/// When the next login comes to three days or a day before its end: nothing in the store says that.
pub fn next_login(logins: &[Login], now: UtcMs) -> Option<UtcMs> {
    logins::next(logins, now)
}

#[cfg(test)]
mod testing;
