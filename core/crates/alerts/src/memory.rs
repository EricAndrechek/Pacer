//! What was told, so that nothing is told twice: not after a restart, and not when a limit
//! gets its name.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::early::Fell;
use pacer_domain::settings::SettingName;
use pacer_domain::{AccountId, Day, ProviderId, UtcMs};
use serde::{Deserialize, Serialize};

use crate::{DAY_MS, Level, Limit, MINUTE_MS};

/// A notice stays for this long after its limit was reset, and as long a mute lasts: servers
/// give the moment a little differently each time.
pub(crate) const GRACE_MS: i64 = MINUTE_MS;

/// A limit that nobody heard of for this long is gone.
const KEPT_MS: i64 = 90 * DAY_MS;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    #[serde(default)]
    pub(crate) limits: Vec<OfLimit>,
    /// `None` until a day was looked at.
    #[serde(default)]
    pub(crate) day: Option<OfDay>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) logins: Vec<OfLogin>,
}

/// The login of one account, by its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct OfLogin {
    pub account: AccountId,
    pub ends: UtcMs,
    /// How far it came, of what is told.
    pub told: Stage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub showing: Option<String>,
}

impl OfLogin {
    /// Of which nothing was said yet.
    pub fn new(account: &AccountId, ends: UtcMs) -> Self {
        Self {
            account: account.clone(),
            ends,
            told: Stage::Far,
            showing: None,
        }
    }
}

/// Where a login stands, in the order it comes to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Far,
    /// It ends within three days.
    Soon,
    /// It ends within a day, or ended and its last token did not yet.
    Ending,
    SignedOut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct OfLimit {
    pub agent: ProviderId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// The identity it was shown by the last time.
    pub limit: String,
    pub length_ms: i64,
    /// Since when somebody looks at it. What was read before that, as an import brings it,
    /// is no news.
    pub since: UtcMs,
    pub level: Level,
    /// When the window ends that the level is of, as was said last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<UtcMs>,
    /// The percentages that were reached in this window, and when.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub said: BTreeMap<u8, UtcMs>,
    /// Those that live estimates reached in it first, and when: apart from `said`, as an
    /// estimate that the next reading puts lower is no fall. Either is told once.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub estimated: BTreeMap<u8, UtcMs>,
    /// Those of `estimated` that no reading came to before the estimate stood down, or before
    /// a reading came in 2 points or more under them: the estimate was wrong there, so the
    /// reading that comes to one is told of, and no estimate is again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub doubted: BTreeMap<u8, UtcMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub showing: Option<Showing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fell: Option<Fell>,
}

impl OfLimit {
    /// The setting that mutes it until it is reset, and its value.
    pub fn mute(&self, now: UtcMs) -> (SettingName, UtcMs) {
        let until = match self.ends {
            Some(ends) => ends.0.saturating_add(GRACE_MS),
            None => now.0.saturating_add(self.length_ms),
        };
        let name = SettingName::AlertsMutedUntil {
            agent: self.agent.clone(),
            account: self.account.clone(),
            limit: self.limit.clone(),
        };
        (name, UtcMs(until))
    }
}

/// The one notice of a limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Showing {
    pub id: String,
    /// When the limit is reset. One without a moment for that stays until somebody takes it
    /// away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<UtcMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct OfDay {
    pub day: Day,
    /// What it had cost, in dollars.
    pub cost: f64,
    /// Each thing that was told of it.
    #[serde(default)]
    pub said: BTreeSet<String>,
    /// For what counts a week: what the six days before had cost when this one was first
    /// looked at.
    #[serde(default)]
    pub before: BTreeMap<String, f64>,
}

impl Memory {
    /// From what [`Memory::bytes`] gave. One that nobody can read is as good as none: then
    /// nothing is told of what was before.
    pub fn read(bytes: &[u8]) -> Self {
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    pub fn bytes(&self) -> Vec<u8> {
        // Cannot fail: every key is a text or a number.
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// Whether both have told the same. Where limits stand changes all the time, and one that
    /// is a little behind repeats nothing.
    pub fn has_told_as(&self, other: &Self) -> bool {
        let told = |memory: &Self| {
            let mut memory = memory.clone();
            for limit in &mut memory.limits {
                limit.level = Level {
                    at: UtcMs(0),
                    percent: 0.0,
                    resets: None,
                };
                limit.ends = limit.ends.map(UtcMs::nearest_minute);
            }
            if let Some(day) = &mut memory.day {
                day.cost = 0.0;
            }
            memory
        };
        told(self) == told(other)
    }

    /// The identities that limits of `agent` had the last time.
    pub fn names<'a>(&'a self, agent: &'a ProviderId) -> impl Iterator<Item = &'a str> {
        let its = self.limits.iter().filter(move |it| it.agent == *agent);
        its.map(|it| it.limit.as_str())
    }

    /// Every notice of a limit or a login that may still be there to see.
    pub fn showing(&self) -> Vec<String> {
        let showing = self.limits.iter().filter_map(|it| it.showing.as_ref());
        let logins = self.logins.iter().filter_map(|it| it.showing.clone());
        showing.map(|it| it.id.clone()).chain(logins).collect()
    }

    /// When the next of them is not true any more, as its limit is reset.
    pub fn next_over(&self) -> Option<UtcMs> {
        let showing = self.limits.iter().filter_map(|it| it.showing.as_ref());
        let until = showing.filter_map(|it| it.until).min()?;
        Some(UtcMs(until.0.saturating_add(GRACE_MS)))
    }

    /// What mutes the limit that the notice with this id is of, until it is reset: the
    /// setting and its value. Without a moment for that it is as long as the limit is.
    pub fn mute(&self, notice: &str, now: UtcMs) -> Option<(SettingName, UtcMs)> {
        let is_it = |it: &&OfLimit| it.showing.as_ref().is_some_and(|it| it.id == notice);
        self.limits.iter().find(is_it).map(|it| it.mute(now))
    }

    /// Whether the day that was looked at last was summed up.
    pub(crate) fn has_summed_up(&self) -> bool {
        let day = self.day.as_ref();
        day.is_some_and(|day| day.said.contains(crate::day::SUMMARY))
    }

    /// Takes out what is known of `limit`, under whichever of its names. A limit that had two
    /// until somebody said that they are one is one from then on, with all that was told of
    /// both.
    pub(crate) fn take(&mut self, limit: &Limit) -> Option<OfLimit> {
        let is_it = |it: &mut OfLimit| {
            let is_its = it.agent == limit.agent && it.account == limit.account;
            is_its && limit.names.contains(&it.limit)
        };
        let found = self.limits.extract_if(.., is_it);
        let mut one = found.reduce(|one, other| {
            let (mut newer, older) = match one.level.at >= other.level.at {
                true => (one, other),
                false => (other, one),
            };
            newer.said.extend(older.said);
            newer.estimated.extend(older.estimated);
            newer.doubted.extend(older.doubted);
            newer.showing = newer.showing.or(older.showing);
            newer.fell = newer.fell.or(older.fell);
            newer
        })?;
        one.limit = limit.names.first()?.clone();
        one.length_ms = limit.length_ms;
        Some(one)
    }

    pub(crate) fn forget_old(&mut self, now: UtcMs) {
        self.limits.retain(|it| now.0 - it.level.at.0 < KEPT_MS);
    }
}
