//! Limits as data. No limit of any provider is named in this crate: an id, a
//! kind of window, an amount and a scope describe all of them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, amount, in_order, keep, moment, named, spelled};
use crate::open::open_enum;
use crate::{
    AccountId, AccountLinks, Extras, LoginId, ProviderId, SessionId, SourceId, Unit, UtcMs,
    WindowId, WriterId,
};

/// Readings have no id of their own. Two of the same limit from the same source
/// within one minute are the same reading, and the later one is kept.
pub const LIMIT_BUCKET_MS: i64 = 60_000;

/// The sources that ask a provider how full its limits are, by the names their readings are
/// stored with: Claude's usage endpoint, as Pacer asks it with any login's token (Claude
/// Code's, the Desktop app's, one added by hand), and what claude-swap wrote down of its own
/// questions. Every other source hands on what came with a session's answer.
///
/// Only the name tells it of a reading stored before this was known, and a reading keeps its
/// source in its key: a provider's new way of asking is added here, under a name of its own.
pub const ASKING_SOURCES: [&str; 2] = ["usage-endpoint", "claude-swap"];

open_enum! {
    /// When a limit gives its room back.
    WindowKind {
        /// A set length that begins with the first use.
        Rolling = "rolling",
        /// A set length that repeats whether or not it is used.
        Fixed = "fixed",
        /// With the calendar: at midnight, or on the first of the month.
        Calendar = "calendar",
        /// A little at a time, with no moment of reset.
        Continuous = "continuous",
        /// Never: a balance that runs down.
        None = "none",
        Unknown = "unknown",
    }
}

open_enum! {
    /// What a limit counts. [`LimitReading::scope_of`] says which one.
    LimitScope {
        Account = "account",
        Model = "model",
        /// Several products or models that draw on one limit.
        Group = "group",
        /// An amount that several accounts draw on.
        Pool = "pool",
    }
}

open_enum! {
    /// What happens when a limit is used up.
    AtEnd {
        /// Requests are refused until it resets.
        Blocked = "blocked",
        /// Further use is paid for, up to a budget.
        Budget = "budget",
        /// Requests still work, slower or on a smaller model.
        Degraded = "degraded",
    }
}

/// How much of a limit is used, in the terms the provider used: a share, or
/// counts in some unit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Amount {
    /// 1.0 is the whole limit. Some providers report more than that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fraction: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<Unit>,
}

impl Amount {
    pub fn share(fraction: f64) -> Self {
        Self {
            fraction: Some(fraction),
            ..Self::default()
        }
    }

    /// The share used, from whichever numbers were given. `None` is "no signal",
    /// never zero: a balance without a total has no share.
    pub fn used_fraction(&self) -> Option<f64> {
        if self.fraction.is_some() {
            return self.fraction;
        }
        let total = self.total.filter(|total| *total > 0.0)?;
        let used = self.used.or_else(|| self.left.map(|left| total - left))?;
        Some(used / total)
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)] // as serde wants it
fn is_not(flag: &bool) -> bool {
    !flag
}

/// What one source said about one limit at one moment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitReading {
    pub provider: ProviderId,
    pub writer: WriterId,
    /// See [`crate::Request::other_writers`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_writers: Vec<WriterId>,
    pub at: UtcMs,
    /// `at` is when it was heard, and the provider may have said it long before. It can
    /// show that more is used than was known, and never that less is.
    #[serde(default, skip_serializing_if = "is_not")]
    pub undated: bool,
    pub source: SourceId,
    /// `None` when nothing said whose limit this is. Kept, never guessed: it is
    /// worked out when asked for, from the session or the login ([`settle_limits`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// Nothing here says it: `account` was worked out, when the reading was asked for.
    #[serde(skip)]
    pub linked: bool,
    /// The session whose answer carried it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// The session's answers do not name the account any more. So whose it was before
    /// says nothing about this one and those after it ([`AccountLinks::and_unheard`]).
    #[serde(default, skip_serializing_if = "is_not")]
    pub unheard: bool,
    /// Which of the machine's logins it is for, when the source can tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginId>,
    pub window: WindowId,
    /// The provider's name for it, for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(rename = "window_kind")]
    pub kind: WindowKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_ms: Option<i64>,
    pub scope: LimitScope,
    /// The model, group or pool; nothing for an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_of: Option<String>,
    /// `scope_of` is the provider's number for it and no name. Only the source can tell:
    /// a number may have letters.
    #[serde(default, skip_serializing_if = "is_not")]
    pub scope_is_number: bool,
    #[serde(flatten)]
    pub amount: Amount,
    /// The smallest difference this source can show, in the terms of `amount`:
    /// 0.01 for a whole percent. `None` when it is as exact as it was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    /// By how much the truth may be higher, when a source is known to round
    /// down or to lag. Whoever compares with a safe limit adds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_by: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts: Option<UtcMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets: Option<UtcMs>,
    /// In order: a budget and then blocked, say. Empty when not known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at_end: Vec<AtEnd>,
    /// The provider said it is refusing requests over this limit right now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusing: Option<bool>,
    /// Whether the provider says that of all the account's limits this is the one that holds
    /// it back now. Only who lists them all says so, of each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<bool>,
    /// The provider's own word for how full it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

/// Names one limit, whoever reported it. One window can hold several: the same
/// `day` for each model, say.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LimitId {
    pub provider: ProviderId,
    pub account: Option<AccountId>,
    pub window: WindowId,
    pub scope: LimitScope,
    pub scope_of: Option<String>,
}

impl LimitId {
    /// [`LimitReading::identity`] of its readings.
    pub fn identity(&self) -> String {
        identity(&self.window, &self.scope, self.scope_of.as_deref())
    }
}

fn identity(window: &WindowId, scope: &LimitScope, of: Option<&str>) -> String {
    let (window, of) = (window.as_str(), of.unwrap_or_default());
    match scope {
        LimitScope::Account => window.to_owned(),
        LimitScope::Model => format!("{window}|{of}|"),
        _ => format!("{window}||{of}"),
    }
}

/// A model that was seen to count towards a limit that its provider only numbers. The two
/// belong together for good, and for every account.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LimitModel {
    pub provider: ProviderId,
    pub number: String,
    pub model: String,
}

impl LimitReading {
    /// [`crate::Fact::key`] of it, for whoever has it and no fact made of it.
    pub fn key(&self) -> FactKey {
        Kind::key(self)
    }

    /// What the reading tells of a number: the request it came with was one of that model.
    pub fn model_of_number(&self) -> Option<LimitModel> {
        let is_one = self.scope == LimitScope::Model && self.scope_is_number;
        let number = self.scope_of.as_ref().filter(|_| is_one)?;
        Some(LimitModel {
            provider: self.provider.clone(),
            number: number.clone(),
            model: self.label.clone()?,
        })
    }

    /// The session whose account nobody knows from `at` on, if the reading says so.
    pub fn unheard_session(&self) -> Option<(ProviderId, SessionId, UtcMs)> {
        let says_so = self.unheard && self.account.is_none();
        let session = self.session.clone().filter(|_| says_so)?;
        Some((self.provider.clone(), session, self.at))
    }

    /// Somebody asked the provider for it: Pacer, an account switcher or another app, with a
    /// login's token ([`ASKING_SOURCES`]). So it is the level as it was at `at`. What a
    /// session's answer carried is the level from when its request was made, which can be
    /// minutes earlier ([`crate::gate::believe`]), also where the session is not named: a
    /// plugin that cannot tell its session, a statusline without one, the Mac app's old rows.
    pub fn is_asked(&self) -> bool {
        !self.undated && ASKING_SOURCES.contains(&self.source.as_str())
    }

    /// By how many points it can be under the level and say the same: the smallest difference
    /// its source shows, and what it may read low by. The gate ([`crate::gate::believe`]) and
    /// the forecasts' windows both go by this, of each reading.
    pub fn by_at_most(&self) -> f64 {
        (self.step.unwrap_or(0.0) + self.low_by.unwrap_or(0.0)) * 100.0
    }

    /// See [`crate::Request::writers`].
    pub fn writers(&self) -> impl Iterator<Item = &WriterId> {
        std::iter::once(&self.writer).chain(&self.other_writers)
    }

    pub fn limit(&self) -> LimitId {
        LimitId {
            provider: self.provider.clone(),
            account: self.account.clone(),
            window: self.window.clone(),
            scope: self.scope.clone(),
            scope_of: self.scope_of.clone(),
        }
    }

    /// Names the limit among those of its account, the same from reading to reading:
    /// `window`, `window|model|` or `window||group`.
    pub fn identity(&self) -> String {
        identity(&self.window, &self.scope, self.scope_of.as_deref())
    }

    /// What people are told it is. Of one that does not count everything that is what it
    /// counts: the window beside it that does can have the same label. A provider that
    /// only numbers what it counts has a label for it, or nobody has a name.
    pub fn name(&self) -> String {
        match (self.scope_of.as_deref(), &self.label) {
            (Some(of), _) if !self.scope_is_number => of.to_owned(),
            (_, Some(label)) => label.clone(),
            (Some(of), None) => format!("scope {of}"),
            (None, None) => self.window.to_string(),
        }
    }

    /// Names one limit as one source sees it: the key without its minute, the
    /// same for every reading that only differs in when it was taken.
    pub fn series(&self) -> FactKey {
        // Two machines reading one account's limit in the same minute saw the
        // same thing. Without an account nobody knows that, so readings stay
        // apart as far as they may be about different accounts.
        let mut parts = Parts::default();
        parts.add(&["limit", self.provider.as_str()]);
        match (&self.account, &self.login, &self.session) {
            (Some(account), _, _) => parts.add(&["account", account.as_str()]),
            // A login's name means something on its own machine only.
            (None, Some(login), _) => {
                parts.add(&["login", self.writer.as_str(), login.as_str()]);
            }
            (None, None, Some(session)) => parts.add(&["session", session.as_str()]),
            (None, None, None) => parts.add(&["writer", self.writer.as_str()]),
        }
        parts.add(&[
            self.window.as_str(),
            self.scope.as_str(),
            self.scope_of.as_deref().unwrap_or_default(),
            self.source.as_str(),
        ]);
        // Beside those that have a date, or it would take the place of one. And each
        // session's alone, as the later of two says nothing about the other.
        if self.undated {
            let session = self.session.as_ref().map(SessionId::as_str);
            parts.add(&["undated", session.unwrap_or_default()]);
        }
        FactKey::join(parts.all())
    }
}

/// The parts of a series' name, eleven at the most, with no list made for them: a key is made
/// of every reading that is stored, and of each that shares its minute with another when they
/// are read.
#[derive(Default)]
struct Parts<'a> {
    parts: [&'a str; 11],
    count: usize,
}

impl<'a> Parts<'a> {
    fn add(&mut self, more: &[&'a str]) {
        for (part, more) in self.parts.iter_mut().skip(self.count).zip(more) {
            *part = more;
        }
        self.count = (self.count + more.len()).min(self.parts.len());
    }

    fn all(&self) -> &[&'a str] {
        self.parts.get(..self.count).unwrap_or(&self.parts)
    }
}

/// The readings to answer with, given stored ones: each with the account its
/// session or login is known to belong to, oldest first and then by key.
///
/// While nobody knows the account, two sessions store what they read of one limit
/// under two keys. Once it is known they are two copies of one reading, and one
/// is kept, as if the account had been known from the start.
pub fn settle_limits(
    readings: impl IntoIterator<Item = LimitReading>,
    links: &AccountLinks,
) -> Vec<LimitReading> {
    let mut readings: Vec<_> = readings.into_iter().collect();
    for reading in readings.iter_mut().filter(|it| it.account.is_none()) {
        reading.account = links.account_of_reading(reading).cloned();
        reading.linked = reading.account.is_some();
    }
    // Only those of one minute can be copies of each other, and most have one to
    // themselves. To make a key takes longer than all the rest.
    readings.sort_by_key(minute);
    let mut settled = Vec::with_capacity(readings.len());
    let mut readings = readings.into_iter().peekable();
    while let Some(first) = readings.next() {
        let its = minute(&first);
        if readings.peek().is_none_or(|next| minute(next) != its) {
            settled.push(first);
            continue;
        }
        let mut kept = BTreeMap::from([(Kind::key(&first), first)]);
        while let Some(mut reading) = readings.next_if(|next| minute(next) == its) {
            let key = Kind::key(&reading);
            if let Some(copy) = kept.remove(&key) {
                reading = keep(copy, reading);
            }
            kept.insert(key, reading);
        }
        let mut kept: Vec<_> = kept.into_values().collect();
        kept.sort_by_key(|reading| reading.at);
        settled.extend(kept);
    }
    settled
}

/// The part of a reading's key that says when it was.
fn minute(reading: &LimitReading) -> i64 {
    reading.at.0.div_euclid(LIMIT_BUCKET_MS)
}

impl Kind for LimitReading {
    fn key(&self) -> FactKey {
        self.series().with(minute(self))
    }

    fn writers(&mut self) -> Option<(&mut WriterId, &mut Vec<WriterId>)> {
        Some((&mut self.writer, &mut self.other_writers))
    }

    fn check(&self) -> Result<(), Invalid> {
        in_order(&self.writer, &self.other_writers)?;
        named("window", self.window.as_str())?;
        named("source", self.source.as_str())?;
        // Empty would share a key with absent.
        for (field, id) in [
            ("account", self.account.as_ref().map(AccountId::as_str)),
            ("session", self.session.as_ref().map(SessionId::as_str)),
            ("login", self.login.as_ref().map(LoginId::as_str)),
            ("scope_of", self.scope_of.as_deref()),
            ("severity", self.severity.as_deref()),
        ] {
            id.map_or(Ok(()), |id| named(field, id))?;
        }
        let Amount {
            fraction,
            used,
            left,
            total,
            unit: _,
        } = &self.amount;
        for number in [fraction, used, left, total, &self.step, &self.low_by] {
            amount("limit", *number)?;
        }
        for at in [self.starts, self.resets].into_iter().flatten() {
            moment("starts or resets", at)?;
        }
        match self.length_ms {
            Some(length) if length <= 0 => Err(Invalid {
                field: "length_ms",
                problem: "is not positive",
            }),
            _ => Ok(()),
        }
    }

    fn beats(&self, other: &Self) -> bool {
        let rank = |copy: &Self| (copy.at, copy.amount.used_fraction());
        rank(self)
            .partial_cmp(&rank(other))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| spelled(other).cmp(&spelled(self)))
            // Of two that say the same, the one that names the account.
            .then_with(|| other.linked.cmp(&self.linked))
            .is_gt()
    }
}

/// Whether a reading that resets at `reading` belongs to the cycle that resets
/// at `cycle`, for a window `length_ms` long.
///
/// Never compare reset times with `==`: a server works them out again for each
/// answer, and one cycle carries thousands that differ by milliseconds. Resets
/// of neighbouring cycles are a whole window apart, so "within half a window" is
/// never ambiguous. A reading with no reset time belongs: that is what a window
/// looks like after a reset, before the next use starts it again.
pub fn same_cycle(reading: Option<UtcMs>, cycle: UtcMs, length_ms: i64) -> bool {
    reading.is_none_or(|reading| reading.0.abs_diff(cycle.0) < length_ms.unsigned_abs() / 2)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{Evidence, Fact};

    pub(crate) fn reading(at: i64, percent: f64) -> LimitReading {
        LimitReading {
            provider: ProviderId::new("claude-code"),
            writer: WriterId::new("w1"),
            other_writers: vec![],
            at: UtcMs(at),
            undated: false,
            source: SourceId::new("statusline"),
            account: Some(AccountId::in_realm("anthropic", "acme")),
            linked: false,
            session: None,
            unheard: false,
            login: None,
            window: WindowId::new("week"),
            label: None,
            kind: WindowKind::Fixed,
            length_ms: Some(7 * 24 * 3_600_000),
            scope: LimitScope::Account,
            scope_of: None,
            scope_is_number: false,
            amount: Amount::share(percent / 100.0),
            step: Some(0.01),
            low_by: Some(0.01),
            starts: None,
            resets: None,
            at_end: vec![AtEnd::Budget, AtEnd::Blocked],
            refusing: None,
            binding: None,
            severity: None,
            extras: Extras::default(),
        }
    }

    #[test]
    fn a_cycle_absorbs_jitter_but_not_its_neighbour() {
        let length = 5 * 3_600_000;
        let cycle = UtcMs(1_766_000_000_000);
        assert!(same_cycle(Some(UtcMs(cycle.0 + 412)), cycle, length));
        assert!(same_cycle(Some(UtcMs(cycle.0 - 412)), cycle, length));
        assert!(same_cycle(None, cycle, length));
        assert!(!same_cycle(Some(UtcMs(cycle.0 + length)), cycle, length));
        assert!(!same_cycle(Some(UtcMs(cycle.0 - length)), cycle, length));
        assert!(!same_cycle(
            Some(UtcMs(cycle.0 + length / 2)),
            cycle,
            length
        ));
    }

    #[test]
    fn the_later_reading_of_a_minute_is_kept() {
        let minute = 29_433_333 * LIMIT_BUCKET_MS;
        let (early, late) = (reading(minute + 5, 46.0), reading(minute + 50, 47.0));
        assert_eq!(Kind::key(&early), Kind::key(&late));
        assert_eq!(
            Fact::from(late.clone()).merge(early.clone().into()),
            Fact::from(late.clone())
        );
        assert_eq!(
            Fact::from(early).merge(late.clone().into()),
            Fact::from(late)
        );
        assert_ne!(
            Kind::key(&reading(minute, 46.0)),
            Kind::key(&reading(minute + LIMIT_BUCKET_MS, 46.0))
        );
    }

    #[test]
    fn readings_come_settled_in_whatever_order_they_were_found() {
        let minute = 29_433_333 * LIMIT_BUCKET_MS;
        let of = |window: &str, at, percent| LimitReading {
            window: WindowId::new(window),
            ..reading(minute + at, percent)
        };
        let next = LIMIT_BUCKET_MS;
        let found = [
            of("week", next + 7, 48.0),
            of("week", 50, 47.0),
            of("day", 50, 9.0),
            of("week", 5, 46.0),
            of("week", -1, 45.0),
            of("day", next, 10.0),
        ];
        // Of two copies the later one stays, and of two at once the one whose key is first
        // comes first.
        let settled = [&found[4], &found[2], &found[1], &found[5], &found[0]];
        let all = settle_limits(found.clone(), &AccountLinks::default());
        assert_eq!(all.iter().collect::<Vec<_>>(), settled);
        let all = settle_limits(found.iter().rev().cloned(), &AccountLinks::default());
        assert_eq!(all.iter().collect::<Vec<_>>(), settled);
    }

    #[test]
    fn readings_without_an_account_stay_apart_by_machine() {
        let unknown = |writer| LimitReading {
            account: None,
            writer: WriterId::new(writer),
            ..reading(5, 1.0)
        };
        assert_ne!(Kind::key(&unknown("w1")), Kind::key(&unknown("w2")));
        let known = |writer| LimitReading {
            writer: WriterId::new(writer),
            ..reading(5, 1.0)
        };
        assert_eq!(Kind::key(&known("w1")), Kind::key(&known("w2")));
    }

    /// Beside a dated one of the same minute, and beside another session's.
    #[test]
    fn a_reading_without_a_date_takes_no_place_of_another() {
        let undated = |session| LimitReading {
            undated: true,
            session: Some(SessionId::new(session)),
            ..reading(5, 1.0)
        };
        let keys = [reading(5, 1.0), undated("a"), undated("b")].map(|it| Kind::key(&it));
        let different: std::collections::BTreeSet<_> = keys.iter().collect();
        assert_eq!(different.len(), 3);
    }

    /// Only the source knows a number from a name, and the ones Claude gives have letters.
    #[test]
    fn a_number_is_never_a_name() {
        let of = |scope_of: &str, scope_is_number, label: Option<&str>| {
            let reading = LimitReading {
                scope: LimitScope::Model,
                scope_of: Some(scope_of.into()),
                scope_is_number,
                label: label.map(str::to_owned),
                ..reading(5, 1.0)
            };
            reading.name()
        };
        assert_eq!(of("0123456789ab", true, Some("large-5")), "large-5");
        assert_eq!(of("0123456789ab", true, None), "scope 0123456789ab");
        assert_eq!(of("large", false, Some("7d")), "large");
        assert_eq!(of("4711", false, Some("7d")), "4711");
    }

    #[test]
    fn an_account_that_was_worked_out_is_marked() {
        let link = crate::account::tests::link(1, "acme", Some("s"), Evidence::Response);
        let links = AccountLinks::new([link]);
        let unnamed = LimitReading {
            account: None,
            session: Some(SessionId::new("s")),
            ..reading(5, 1.0)
        };
        let said = LimitReading {
            account: reading(5, 1.0).account,
            ..unnamed.clone()
        };
        let linked = |readings: Vec<LimitReading>| {
            let settled = settle_limits(readings, &links);
            assert_eq!(settled.len(), 1);
            assert_eq!(settled[0].account, said.account);
            settled[0].linked
        };
        assert!(linked(vec![unnamed.clone()]));
        // Said by one of two copies, in any order.
        assert!(!linked(vec![unnamed.clone(), said.clone()]));
        assert!(!linked(vec![said.clone(), unnamed]));
    }

    #[test]
    fn a_share_comes_from_whatever_was_reported() {
        let counts = |used, left, total| Amount {
            used,
            left,
            total,
            ..Amount::default()
        };
        assert_eq!(
            counts(Some(34.0), None, Some(100.0)).used_fraction(),
            Some(0.34)
        );
        assert_eq!(
            counts(None, Some(25.0), Some(100.0)).used_fraction(),
            Some(0.75)
        );
        assert_eq!(counts(Some(12.5), None, None).used_fraction(), None);
        assert_eq!(counts(Some(0.0), None, Some(0.0)).used_fraction(), None);
        assert_eq!(Amount::share(1.04).used_fraction(), Some(1.04));
    }

    /// A poll is known by its source, and only by that: what a session's answer carried can come
    /// without the session, and an asking source never names one.
    #[test]
    fn who_asked_is_told_by_the_source() {
        let from = |source: &str, session: Option<&str>| LimitReading {
            source: SourceId::new(source),
            session: session.map(SessionId::new),
            ..reading(0, 50.0)
        };
        assert!(from("usage-endpoint", None).is_asked());
        assert!(from("claude-swap", None).is_asked());
        // A plugin that could not tell its session, a statusline without one, the Mac app's
        // old rows of a statusline, the plugin where answers are kept from it.
        for source in ["plugin", "statusline", "plugin-usage", "telemetry"] {
            assert!(!from(source, None).is_asked(), "{source}");
            assert!(!from(source, Some("s1")).is_asked(), "{source}");
        }
        // Heard, and said at any time before.
        let undated = LimitReading {
            undated: true,
            ..from("usage-endpoint", None)
        };
        assert!(!undated.is_asked());
    }

    #[test]
    fn a_reading_is_the_same_level_within_its_step_and_what_it_reads_low_by() {
        let session = reading(0, 50.0);
        assert!((session.by_at_most() - 2.0).abs() < 1e-9);
        let poll = LimitReading {
            low_by: None,
            ..session.clone()
        };
        assert!((poll.by_at_most() - 1.0).abs() < 1e-9);
        let exact = LimitReading { step: None, ..poll };
        assert!(exact.by_at_most().abs() < 1e-9);
    }
}
