//! How much of each limit is used, and how that went.

use std::collections::BTreeMap;

use pacer_api::{
    AllLimits, DataSource, LimitHistory, Limits, LimitsOfOne, Moment, Point, SCHEMA_VERSION,
    Series, Window, percent, public_id, seconds_between,
};
use pacer_domain::{AccountId, LimitId, LimitReading, UtcMs, same_cycle};
use pacer_engine::KnownAccounts;
use pacer_engine::limits::LimitNow;
use pacer_ports::StoreResult;

use super::accounts::{MOST_SESSIONS, in_order};
use super::live::Asking;
use super::{Answers, Whose};

const HOUR: i64 = 60 * 60;
const USUAL_HOURS: i64 = 24;
const MOST_HOURS: i64 = 720;
const USUAL_BUCKET: i64 = 15 * 60;
/// For a window whose length nobody said.
const USUAL_LENGTH_MS: i64 = 7 * 24 * HOUR * 1000;

impl Answers<'_> {
    /// Whose limits to show: the one asked for, else the one that is logged in, else the one that
    /// is used. Several accounts have no limit together.
    pub(crate) fn limited(&self, whose: Option<&Whose>) -> StoreResult<Option<AccountId>> {
        Ok(match whose {
            Some(Whose::Account(account)) => Some(account.clone()),
            Some(Whose::Nobody) => None,
            None => {
                let accounts = self.keep.accounts(self.store, self.now)?;
                match accounts.current() {
                    Some(current) => Some(current.account.clone()),
                    None => self.most_used(&accounts)?,
                }
            }
        })
    }

    /// The account that most sessions of the last hour are of: what somebody wants to see while
    /// nobody knows who is logged in, as a session can say whose it is where the login does not.
    /// Only what they said since that login is there, as the one before it was left because it was
    /// used up. `None` where nothing was said, and then that is whose the limits are too.
    fn most_used(&self, accounts: &KnownAccounts) -> StoreResult<Option<AccountId>> {
        let hour = UtcMs(self.now.0 - HOUR * 1000);
        let since = accounts
            .unknown_since()
            .map_or(hour, |since| since.max(hour));
        let mut used: BTreeMap<AccountId, usize> = BTreeMap::new();
        for session in self.keep.sessions_now(self.store, hour, MOST_SESSIONS)? {
            // One with a login of its own says nothing of the computer's.
            if session.last < since || accounts.is_apart(&session.session) {
                continue;
            }
            if let Some(its) = accounts.current_of(&session.session) {
                *used.entry(its.account).or_default() += 1;
            }
        }
        // Of as many each always the same one, or the screens would go back and forth.
        let most = used.into_iter().max_by_key(|(_, count)| *count);
        Ok(most.map(|(account, _)| account))
    }

    pub(super) fn limits(&self, whose: Option<&Whose>) -> StoreResult<(Limits, DataSource)> {
        let account = self.limited(whose)?;
        let now = self.keep.limits(self.store, self.now)?;
        let early = self.resets_early(&now)?;
        let asking = self.asking(&now);
        Ok(self.limits_of(&now, account.as_ref(), &early, asking.as_ref()))
    }

    /// Those of one account among `all`. `early` has when those that were reset early were
    /// read low; `asking`, what their estimates are asked by.
    pub(super) fn limits_of(
        &self,
        all: &[LimitNow],
        account: Option<&AccountId>,
        early: &BTreeMap<LimitId, UtcMs>,
        asking: Option<&Asking<'_>>,
    ) -> (Limits, DataSource) {
        let mut limits = Limits::default();
        let mut source = DataSource::default();
        let now = || {
            all.iter()
                .filter(|it| it.reading.account.as_ref() == account)
        };
        let readings = now().map(|limit| self.last_said(limit));
        if let Some(newest) = readings.max_by_key(|reading| reading.at) {
            source.source = Some(newest.source.to_string());
            source.last_sample_at = Some(Moment(newest.at));
            source.age_seconds = Some(seconds_between(newest.at, self.now));
        }
        source.trouble = self.online.trouble(account);
        let shown: Vec<&LimitNow> = now().collect();
        let lives = self.lives(asking, &shown);
        for (limit, live) in shown.into_iter().zip(lives) {
            let mut window = self.window(limit);
            window.live = live.map(|live| super::live::told(live, self.now, self.lag));
            let fell = early.get(&limit.reading.limit()).copied();
            window.reset_early_at = fell.map(Moment);
            match self.names.own(&limit.reading) {
                Some(own) => {
                    limits.own.insert(own.field, window);
                }
                None => limits.scoped.push(window),
            }
        }
        limits.scoped.sort_by(|a, b| a.identity.cmp(&b.identity));
        (limits, source)
    }

    fn window(&self, limit: &LimitNow) -> Window {
        let LimitNow {
            reading, window, ..
        } = limit;
        let window = Window {
            identity: reading.identity(),
            label: self.names.label(reading),
            group: self.names.group(reading),
            length_seconds: reading.length_ms.map(|length| length / 1000),
            is_active: reading.binding,
            severity: reading.severity.clone(),
            used_percent: window.percent,
            resets_at: reading.resets.map(Moment),
            resets_in_seconds: None,
            recent_burn_percent_per_hour: window.half_hour,
            short_burn_percent_per_hour: window.ten_minutes,
            reading_coverage_seconds: window.read_for,
            will_hit_limit: false,
            sampled_at: Moment(self.last_said(limit).at),
            sample_age_seconds: 0,
            reset_early_at: None,
            live: None,
        };
        window.at(self.now)
    }

    /// What was said last of `limit`, also where that was the same again: then nobody stores
    /// it, and how full the limit is and how fast it fills are the same with it. Only when it
    /// was read is not.
    pub(super) fn last_said<'l>(&'l self, limit: &'l LimitNow) -> &'l LimitReading {
        let LimitNow {
            reading, window, ..
        } = limit;
        let is_its = |said: &&LimitReading| {
            let is_this = said.provider == reading.provider && said.window == reading.window;
            let identity = said.identity();
            let is_this = is_this && (identity == reading.identity() || limit.is_also(&identity));
            // Of one without a name it is only known that a session stays with it.
            let is_the_logins = match &said.account {
                Some(_) => said.account == reading.account,
                None => said.session.is_some() && said.session == reading.session,
            };
            let is_open = match (said.resets, reading.resets) {
                (said, Some(resets)) => same_cycle(said, resets, window.length_ms),
                (None, None) => true,
                (Some(_), None) => false,
            };
            // A little lower is the same level from before the last answer was counted.
            let lower_by = window.percent - percent(said.amount.used_fraction().unwrap_or(-1.0));
            let is_level = (0.0..=said.by_at_most()).contains(&lower_by);
            (said.at <= self.now && said.at > reading.at)
                && (is_this && is_the_logins && is_open && is_level)
        };
        let said = self.said_again.iter().filter(is_its);
        said.max_by_key(|said| said.at).unwrap_or(reading)
    }

    /// `/v1/limits`. To work them out takes as long for one account as for all of them, so
    /// whoever shows several asks once.
    pub fn all_limits(&self) -> StoreResult<AllLimits> {
        let revision = self.keep.told(self.store)?.0;
        let now = self.keep.limits(self.store, self.now)?;
        let early = self.resets_early(&now)?;
        let known = self.keep.accounts(self.store, self.now)?;
        let accounts = in_order(&known, &(self.switcher)());
        // Once for every account: the kinds are read from the store.
        let asking = self.asking(&now);
        let of = |account: Option<&AccountId>| {
            let (limits, source) = self.limits_of(&now, account, &early, asking.as_ref());
            LimitsOfOne {
                account: account.map(|id| public_id(id).to_owned()),
                limits,
                trouble: source.trouble,
            }
        };
        let nobodys = now.iter().any(|it| it.reading.account.is_none());
        let nobodys = (nobodys || accounts.is_empty()).then_some(None);
        Ok(AllLimits {
            generated_at: Moment(self.now),
            revision,
            accounts: accounts
                .into_iter()
                .map(|(id, _)| Some(id))
                .chain(nobodys)
                .map(of)
                .collect(),
        })
    }

    /// `/v1/limits/history`.
    pub fn limit_history(
        &self,
        hours: Option<i64>,
        bucket: Option<&str>,
        whose: Option<&Whose>,
    ) -> StoreResult<LimitHistory> {
        let hours = hours.unwrap_or(USUAL_HOURS).clamp(1, MOST_HOURS);
        let since = UtcMs(self.now.0 - hours * HOUR * 1000);
        let bucket = bucket_seconds(bucket);
        let account = self.limited(whose)?;

        // Also of a limit that is no more, if it was one then.
        let readings = self.store.latest_limits(account.as_ref(), self.now)?;
        let mut limits: BTreeMap<LimitId, LimitReading> = BTreeMap::new();
        for reading in readings.value {
            if reading.account == account && reading.at >= since {
                limits.insert(reading.limit(), reading);
            }
        }
        let mut windows = Vec::new();
        for (limit, newest) in limits {
            let readings = self.store.limit_history(&limit, since)?.value;
            let until_now = readings.into_iter().filter(|it| it.at <= self.now);
            let length = newest.length_ms.unwrap_or(USUAL_LENGTH_MS);
            windows.push(Series {
                identity: newest.identity(),
                label: self.names.label(&newest),
                group: self.names.group(&newest),
                points: points(until_now, bucket, length),
            });
        }
        windows.sort_by(|a, b| a.identity.cmp(&b.identity));
        Ok(LimitHistory {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            account: whose.map(Whose::public),
            bucket_seconds: bucket,
            windows,
        })
    }
}

/// The last reading of each stretch of `bucket` seconds.
fn points(readings: impl Iterator<Item = LimitReading>, bucket: i64, length_ms: i64) -> Vec<Point> {
    let mut points = BTreeMap::new();
    let (mut cycle, mut resets_then) = (0, None);
    for reading in readings {
        let Some(used) = reading.amount.used_fraction() else {
            continue;
        };
        // After a reset there is none until something is used. That begins no cycle: the
        // first reading with another one does.
        if let Some(resets) = reading.resets {
            if resets_then.is_some_and(|then| !same_cycle(Some(resets), then, length_ms)) {
                cycle += 1;
            }
            resets_then = Some(resets);
        }
        let at = reading.at.0.div_euclid(bucket * 1000) * bucket * 1000;
        let point = Point {
            at: Moment(UtcMs(at)),
            used_percent: percent(used),
            cycle,
            resets_at: reading.resets.map(Moment),
        };
        points.insert(at, point);
    }
    points.into_values().collect()
}

/// `900`, `30s`, `15m` or `1h`, and the usual for anything else.
fn bucket_seconds(asked: Option<&str>) -> i64 {
    let asked = asked.unwrap_or_default().trim().to_lowercase();
    let digits = asked.trim_end_matches(['s', 'm', 'h']);
    let unit = match &asked[digits.len()..] {
        "" | "s" => Some(1),
        "m" => Some(60),
        "h" => Some(HOUR),
        _ => None,
    };
    let number = digits.parse::<i64>().ok().filter(|number| *number > 0);
    let seconds = number.zip(unit).map(|(n, unit)| n.saturating_mul(unit));
    seconds.unwrap_or(USUAL_BUCKET).clamp(60, 24 * HOUR)
}

#[cfg(test)]
mod tests {
    use pacer_api::WindowNames;
    use pacer_domain::{Fact, Switcher, WriterId, Zone};
    use pacer_ports::testing::{FlatRules, MemoryStore};
    use pacer_ports::{Batch, Store, WriterRole};
    use serde_json::{Value, json};

    use super::*;
    use crate::{Keep, LimitsOnline};

    const NOW: i64 = 1_772_884_800_000;
    const MINUTE: i64 = 60_000;
    const WEEK: i64 = 7 * 24 * HOUR * 1000;

    /// A reading of Acme's week, at 40 percent and some minutes ago, but for what is `other`.
    fn week(minutes_ago: i64, other: &Value) -> LimitReading {
        let mut reading = json!({
            "provider": "agent-a", "writer": "w1", "source": "plugin", "window_kind": "fixed",
            "at": NOW - minutes_ago * MINUTE, "account": "maker/acme", "window": "week",
            "scope": "account", "fraction": 0.4, "step": 0.01, "length_ms": WEEK,
            "resets": NOW + 50 * HOUR * 1000,
        });
        let other = other.as_object().unwrap().clone();
        reading.as_object_mut().unwrap().extend(other);
        serde_json::from_value(reading).unwrap()
    }

    /// How many minutes ago `stored` was read, as every answer says it.
    fn minutes_ago(stored: LimitReading, said_again: &[LimitReading]) -> i64 {
        let store = MemoryStore::with_id(WriterId::new("w1"));
        let facts = vec![Fact::Limit(stored)];
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        let mut ledger = store.writer(WriterRole::Daemon).unwrap();
        ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        let answers = Answers {
            store: &store,
            names: &WindowNames::new([]),
            keep: &Keep::default(),
            zone: &Zone::utc(),
            now: UtcMs(NOW),
            lag: None,
            online: &LimitsOnline::default(),
            said_again,
            version: "0",
            switcher: &Switcher::default,
            logins: None,
        };
        let all = answers.all_limits().unwrap();
        let [one] = &all.accounts[..] else {
            panic!("{all:?}")
        };
        let window = &one.limits.scoped[0];
        assert_eq!(window.used_percent, 40.0);
        window.sample_age_seconds / 60
    }

    #[test]
    fn a_limit_was_read_when_it_was_said_last() {
        let same = json!({});
        let stored = || week(9, &same);
        assert_eq!(minutes_ago(stored(), &[]), 9);
        assert_eq!(minutes_ago(stored(), &[week(5, &same), week(2, &same)]), 2);
        // Another source says so, and a little less, as before the last answer was counted.
        let source = json!({ "source": "oauth", "fraction": 0.39 });
        assert_eq!(minutes_ago(stored(), &[week(2, &source)]), 2);
        // The servers give one moment a little differently each time.
        let resets = json!({ "resets": NOW + 50 * HOUR * 1000 + 400 });
        assert_eq!(minutes_ago(stored(), &[week(2, &resets)]), 2);

        for other in [
            json!({ "account": "maker/globex" }),
            json!({ "account": null, "session": "s1" }),
            json!({ "window": "month" }),
            json!({ "scope": "model", "scope_of": "a" }),
            json!({ "fraction": 0.3 }),
            json!({ "fraction": 0.5 }),
            json!({ "resets": NOW - 100 * HOUR * 1000 }),
            json!({ "at": NOW + MINUTE }),
            json!({ "at": NOW - 20 * MINUTE }),
        ] {
            assert_eq!(minutes_ago(stored(), &[week(2, &other)]), 9, "{other}");
        }

        // Nobody has a name for this one, and its session stays with it.
        let nameless = |session: &str| json!({ "account": null, "session": session });
        let stored = || week(9, &nameless("s1"));
        assert_eq!(minutes_ago(stored(), &[week(2, &nameless("s1"))]), 2);
        assert_eq!(minutes_ago(stored(), &[week(2, &nameless("s2"))]), 9);
    }

    #[test]
    fn a_bucket_is_seconds_minutes_or_hours() {
        for (asked, seconds) in [
            (None, 900),
            (Some("900"), 900),
            (Some("90s"), 90),
            (Some(" 15M"), 900),
            (Some("1h"), 3600),
            (Some("1s"), 60),
            (Some("99h"), 86_400),
            (Some("99999999999999999h"), 86_400),
            (Some("0"), 900),
            (Some("-5m"), 900),
            (Some("5d"), 900),
            (Some("1ms"), 900),
            (Some("h"), 900),
            (Some(""), 900),
        ] {
            assert_eq!(bucket_seconds(asked), seconds, "{asked:?}");
        }
    }
}
