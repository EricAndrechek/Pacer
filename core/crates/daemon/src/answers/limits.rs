//! How much of each limit is used, and how that went.

use std::collections::BTreeMap;

use pacer_api::{
    AllLimits, DataSource, LimitHistory, Limits, LimitsOfOne, Moment, Point, SCHEMA_VERSION,
    Series, Window, percent, public_id, seconds_between,
};
use pacer_domain::{AccountId, LimitId, LimitReading, UtcMs, same_cycle};
use pacer_engine::limits::{LimitNow, limits_now};
use pacer_ports::StoreResult;

use super::{Answers, Whose};

const HOUR: i64 = 60 * 60;
const USUAL_HOURS: i64 = 24;
const MOST_HOURS: i64 = 720;
const USUAL_BUCKET: i64 = 15 * 60;
/// For a window whose length nobody said.
const USUAL_LENGTH_MS: i64 = 7 * 24 * HOUR * 1000;

impl Answers<'_> {
    /// Whose limits to show: the one asked for, else the one that is logged in. Several
    /// accounts have no limit together.
    pub(crate) fn limited(&self, whose: Option<&Whose>) -> StoreResult<Option<AccountId>> {
        Ok(match whose {
            Some(Whose::Account(account)) => Some(account.clone()),
            Some(Whose::Nobody) => None,
            None => {
                let accounts = self.keep.accounts(self.store, self.now)?;
                accounts.current().map(|current| current.account.clone())
            }
        })
    }

    pub(super) fn limits(&self, whose: Option<&Whose>) -> StoreResult<(Limits, DataSource)> {
        let account = self.limited(whose)?;
        let now = limits_now(self.store, self.now)?;
        Ok(self.limits_of(&now, account.as_ref()))
    }

    /// Those of one account among `all`.
    pub(super) fn limits_of(
        &self,
        all: &[LimitNow],
        account: Option<&AccountId>,
    ) -> (Limits, DataSource) {
        let mut limits = Limits::default();
        let mut source = DataSource::default();
        let now = || {
            all.iter()
                .filter(|it| it.reading.account.as_ref() == account)
        };
        let readings = now().map(|limit| &limit.reading);
        if let Some(newest) = readings.max_by_key(|reading| reading.at) {
            source.source = Some(newest.source.to_string());
            source.last_sample_at = Some(Moment(newest.at));
            source.age_seconds = Some(seconds_between(newest.at, self.now));
        }
        source.trouble = self.online.trouble(account);
        for limit in now() {
            let window = self.window(limit);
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
            sampled_at: Moment(reading.at),
            sample_age_seconds: 0,
        };
        window.at(self.now)
    }

    /// `/v1/limits`. To work them out takes as long for one account as for all of them, so
    /// whoever shows several asks once.
    pub fn all_limits(&self) -> StoreResult<AllLimits> {
        let revision = self.store.revision()?.0;
        let now = limits_now(self.store, self.now)?;
        let known = self.keep.accounts(self.store, self.now)?;
        let current = known.current().map(|current| &current.account);
        let mut accounts: Vec<_> = known.heard.keys().collect();
        accounts.sort_by_key(|id| (current != Some(*id), public_id(id)));
        let of = |account: Option<&AccountId>| {
            let (limits, source) = self.limits_of(&now, account);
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
                .map(Some)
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
    use super::*;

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
