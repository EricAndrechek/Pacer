//! Where each limit will likely stand when it resets. Nothing shows it yet.

use std::collections::{BTreeMap, BTreeSet};

use pacer_api::{
    ForecastOfOne, LimitForecastCompared, LimitForecasts, Moment, RuleCompared, public_id, tenth,
};
use pacer_domain::{AccountId, LimitId, LimitScope, ProviderId, UtcMs};
use pacer_engine::limits::LimitNow;
use pacer_ports::{Ask, Holder, Kind, Outlook, RuleSaid, StoreResult, Unsaid};

use super::accounts::in_order;
use super::cycles::shown_as;
use super::{Answers, Whose};

impl Answers<'_> {
    /// `/v1/limits/forecast`: of everybody, unless somebody is asked for. Of each limit of
    /// `/v1/limits`, from the windows of the same limit of every account there ever was.
    pub fn limit_forecasts(&self, whose: Option<&Whose>) -> StoreResult<LimitForecasts> {
        let revision = self.keep.told(self.store)?.0;
        let (mut forecasts, outlooks) = self.outlooks(whose, None)?;
        for (row, outlook) in forecasts.iter_mut().zip(outlooks) {
            if let Some(outlook) = outlook {
                say(row, outlook, self.now);
            }
        }
        Ok(LimitForecasts::new(Moment(self.now), revision, forecasts))
    }

    /// `/v1/limits/forecast/compare`: of the limit `window` of `/v1/limits` of whoever is
    /// asked for, what every rule says, and which of them `/v1/limits/forecast` gives.
    pub fn limit_forecast_compared(
        &self,
        whose: Option<&Whose>,
        window: &str,
    ) -> StoreResult<Compare> {
        let revision = self.keep.told(self.store)?.0;
        let (rows, outlooks) = self.outlooks(whose, Some(window))?;
        let mut asked = rows.into_iter().zip(outlooks);
        let Some((mut row, outlook)) = asked.next() else {
            return Ok(Compare::NoSuchLimit);
        };
        if asked.next().is_some() {
            return Ok(Compare::OfSeveral);
        }
        let compared = match &outlook {
            Some(Outlook::Said(said)) => Some((said.rule.clone(), said.compared.clone())),
            _ => None,
        };
        if let Some(outlook) = outlook {
            say(&mut row, outlook, self.now);
        }
        let mut answer = LimitForecastCompared::new(Moment(self.now), revision, &row);
        if let Some((chosen, compared)) = compared {
            answer.chosen = Some(chosen);
            answer.own_windows = Some(compared.own_windows);
            answer.other_windows = Some(compared.other_windows);
            answer.rules = rules(&row, &compared.rules);
        }
        Ok(Compare::One(Box::new(answer)))
    }

    /// The rows of `/v1/limits/forecast`, of `window` alone where it is given, and what the
    /// forecaster says of each: nothing where there is none, or nothing to ask.
    fn outlooks(
        &self,
        whose: Option<&Whose>,
        window: Option<&str>,
    ) -> StoreResult<(Vec<ForecastOfOne>, Vec<Option<Outlook>>)> {
        let limits = self.keep.limits(self.store, self.now)?;
        let known = self.keep.accounts(self.store, self.now)?;
        let listed = in_order(&known, &(self.switcher)());
        let place = |account: Option<&AccountId>| {
            let place = listed.iter().position(|(id, _)| Some(*id) == account);
            place.unwrap_or(listed.len())
        };
        let is_asked_for = |limit: &&LimitNow| match whose {
            None => true,
            Some(Whose::Account(whose)) => limit.reading.account.as_ref() == Some(whose),
            Some(Whose::Nobody) => limit.reading.account.is_none(),
        };
        let is_of_window =
            |limit: &&LimitNow| window.is_none_or(|it| limit.reading.identity() == it);
        let mut shown: Vec<&LimitNow> = limits
            .iter()
            .filter(is_asked_for)
            .filter(is_of_window)
            .collect();
        shown.sort_by_cached_key(|it| (place(it.reading.account.as_ref()), it.reading.identity()));
        let forecasts: Vec<ForecastOfOne> = shown.iter().map(|it| row(it)).collect();
        let mut outlooks: Vec<Option<Outlook>> = vec![None; forecasts.len()];
        if let Some(forecaster) = self.keep.forecasts()
            && !shown.is_empty()
        {
            let kinds = self.kinds(&limits)?;
            let names: Vec<&str> = kinds.values().map(|kind| kind.name.as_str()).collect();
            forecaster.kinds_now(&names);
            let from = self.keep.limits_from(self.store)?;
            // Of each kind once, for all of its accounts that are asked for.
            let mut asked: BTreeMap<&(ProviderId, String), Vec<(usize, Ask)>> = BTreeMap::new();
            for (row, limit) in shown.iter().enumerate() {
                let reading = &limit.reading;
                let key = (reading.provider.clone(), reading.identity());
                let Some((key, kind)) = kinds.get_key_value(&key) else {
                    continue;
                };
                let account = reading.account.as_ref();
                let holder = kind
                    .accounts
                    .iter()
                    .position(|it| it.account.as_ref() == account);
                if let Some(holder) = holder {
                    let ask = Ask {
                        holder,
                        percent: limit.window.percent,
                        resets: reading.resets,
                        length_ms: limit.window.length_ms,
                    };
                    asked.entry(key).or_default().push((row, ask));
                }
            }
            for (key, rows) in asked {
                let (rows, asks): (Vec<usize>, Vec<Ask>) = rows.into_iter().unzip();
                let said = forecaster.at_reset(&kinds[key], &asks, from, self.zone, self.now);
                for (row, outlook) in rows.into_iter().zip(said) {
                    outlooks[row] = Some(outlook);
                }
            }
        }
        Ok((forecasts, outlooks))
    }

    /// Every limit there ever was, by its provider and the identity that `/v1/limits` has for
    /// it: of each account, those that are one.
    pub(super) fn kinds(
        &self,
        now: &[LimitNow],
    ) -> StoreResult<BTreeMap<(ProviderId, String), Kind>> {
        let mut all: BTreeMap<
            (ProviderId, String),
            BTreeMap<Option<AccountId>, BTreeSet<LimitId>>,
        > = BTreeMap::new();
        // As the limits were read: no store is asked again.
        let ever = self.keep.newest(self.store, self.now)?;
        let shown = now.iter().map(|it| &it.reading);
        for reading in ever.iter().chain(shown) {
            // Nothing gives a pool back, so it has no reset to stand at.
            if reading.scope == LimitScope::Pool {
                continue;
            }
            let limit = reading.limit();
            let key = (limit.provider.clone(), shown_as(&limit, now));
            let of = all.entry(key).or_default();
            of.entry(limit.account.clone()).or_default().insert(limit);
        }
        let kinds = all.into_iter().map(|((provider, identity), accounts)| {
            let kind = Kind {
                name: format!("{provider}|{identity}"),
                accounts: accounts
                    .into_iter()
                    .map(|(account, limits)| Holder {
                        account,
                        limits: limits.into_iter().collect(),
                    })
                    .collect(),
            };
            ((provider, identity), kind)
        });
        Ok(kinds.collect())
    }
}

/// What `/v1/limits/forecast/compare` finds of what it is asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Compare {
    One(Box<LimitForecastCompared>),
    /// No limit of `/v1/limits` is that one.
    NoSuchLimit,
    /// More than one account has it: which is to be asked.
    OfSeveral,
}

/// Each rule as [`say`] has the forecast: rounded, never under what is used, its range taking
/// in its point. Those with a record first, the least missed first, and the others in the
/// forecaster's order. Shown is the one `row` gives, if it gives one.
fn rules(row: &ForecastOfOne, rules: &[RuleSaid]) -> Vec<RuleCompared> {
    let shown = rounded_for(row.used_percent);
    let mut ranked: Vec<&RuleSaid> = rules.iter().collect();
    ranked.sort_by(|a, b| match (a.typical_miss, b.typical_miss) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        (a, b) => b.is_some().cmp(&a.is_some()),
    });
    let given = row.at_reset_percent.is_some();
    ranked
        .into_iter()
        .map(|said| {
            let range = said
                .range
                .map(|(low, high)| (low.min(said.percent), high.max(said.percent)));
            RuleCompared {
                rule: said.rule.clone(),
                at_reset_percent: shown(said.percent),
                low_percent: range.map(|(low, _)| shown(low)),
                high_percent: range.map(|(_, high)| shown(high)),
                typical_miss_percent: said.typical_miss.map(tenth),
                beats_pace: said.beats_pace,
                shown: said.kept && given,
            }
        })
        .collect()
}

/// A percent as it is shown of a limit `used` so full: to a tenth, and never under it, also
/// once it is rounded. What is used can be said to a hundredth, and the nearest tenth of what
/// is a little over it is under it.
fn rounded_for(used: f64) -> impl Fn(f64) -> f64 {
    let near = tenth(used);
    let least = if near < used { tenth(near + 0.1) } else { near };
    // Rounded and then raised, both in order: a point stays within its range.
    move |percent: f64| tenth(percent).max(least)
}

/// What `/v1/limits` says of it now, and nothing of where it ends.
fn row(limit: &LimitNow) -> ForecastOfOne {
    ForecastOfOne {
        account: limit
            .reading
            .account
            .as_ref()
            .map(|id| public_id(id).to_owned()),
        window: limit.reading.identity(),
        used_percent: limit.window.percent,
        resets_at: limit.reading.resets.map(Moment),
        ..ForecastOfOne::default()
    }
}

/// As the forecaster says it: of the window open now, and never under what is used, also once
/// it is rounded, nor are the ends of its range ([`rounded_for`]).
///
/// A point shown as 100 of a limit not reached yet is itself a warning that it may be: where
/// the forecaster did not back that claim, the point is not given, whatever it was raised to
/// here. Nor is "may hit" said of a limit that is reached already.
fn say(row: &mut ForecastOfOne, outlook: Outlook, now: UtcMs) {
    let shown = rounded_for(row.used_percent);
    match outlook {
        Outlook::Said(said) => {
            let reached = row.used_percent >= 100.0;
            row.may_hit = said.may_hit && !reached;
            row.may_hit_in_seconds = said
                .hits_at
                .filter(|_| row.may_hit)
                .map(|at| (at.0 - now.0).div_euclid(1000))
                .filter(|seconds| *seconds > 0);
            let warns = shown(said.percent) >= 100.0 && !reached;
            let unsure = (warns && !row.may_hit).then_some(Unsaid::Unsure);
            if let Some(why) = said.withheld.or(unsure) {
                row.why = Some(why.word());
                return;
            }
            // The engine's range is the narrowest span of past misses, which skewed misses
            // leave without a miss of nothing: the point is then outside it. The API says
            // the point is between the two, so the range grows to take it in.
            let range = said
                .range
                .map(|(low, high)| (low.min(said.percent), high.max(said.percent)));
            row.at_reset_percent = Some(shown(said.percent));
            row.low_percent = range.map(|(low, _)| shown(low));
            row.high_percent = range.map(|(_, high)| shown(high));
            row.rule = Some(said.rule);
        }
        Outlook::Unsaid(why) => row.why = Some(why.word()),
    }
}

#[cfg(test)]
mod tests {
    use pacer_domain::UtcMs;
    use pacer_ports::{AtReset, Compared};

    use super::*;

    /// Of what is used to a hundredth, and a forecast a little over it: what is shown is not
    /// under it, nor is its range, and the point is within the range still.
    #[test]
    fn nothing_is_shown_under_what_is_used_however_it_is_rounded() {
        let cases = [
            // Used, said, its range; shown, its range.
            (40.04, 40.04, (39.2, 40.06), 40.1, (40.1, 40.1)),
            (40.06, 40.07, (40.06, 52.0), 40.1, (40.1, 52.0)),
            (39.7, 67.24, (58.0, 81.46), 67.2, (58.0, 81.5)),
            (0.3, 0.3, (0.3, 0.34), 0.3, (0.3, 0.3)),
            (100.0, 100.0, (100.0, 100.0), 100.0, (100.0, 100.0)),
        ];
        for (used, said, range, at_reset, (low, high)) in cases {
            let mut row = ForecastOfOne {
                used_percent: used,
                ..ForecastOfOne::default()
            };
            let outlook = Outlook::Said(AtReset {
                percent: said,
                resets: UtcMs(0),
                range: Some(range),
                rule: "average-pace".into(),
                withheld: None,
                may_hit: false,
                hits_at: None,
                compared: Compared::default(),
            });
            say(&mut row, outlook, UtcMs(0));
            let shown = (row.at_reset_percent, row.low_percent, row.high_percent);
            assert_eq!(shown, (Some(at_reset), Some(low), Some(high)), "of {used}");
            let at = row.at_reset_percent.unwrap();
            assert!(at >= used && row.low_percent.unwrap() <= at);
            assert!(at <= row.high_percent.unwrap() && row.low_percent.unwrap() >= used);
        }
    }

    /// A range of skewed misses can leave the point out (60.0 with (62.0, 62.0)): it is said
    /// within the range all the same.
    #[test]
    fn the_point_is_within_a_range_that_left_it_out() {
        for (said, range) in [
            (60.0, (62.0, 62.0)),
            (60.0, (50.0, 58.0)),
            (60.0, (61.0, 70.0)),
        ] {
            let mut row = ForecastOfOne {
                used_percent: 10.0,
                ..ForecastOfOne::default()
            };
            let outlook = Outlook::Said(AtReset {
                percent: said,
                resets: UtcMs(0),
                range: Some(range),
                rule: "average-pace".into(),
                withheld: None,
                may_hit: false,
                hits_at: None,
                compared: Compared::default(),
            });
            say(&mut row, outlook, UtcMs(0));
            let (low, at, high) = (row.low_percent, row.at_reset_percent, row.high_percent);
            assert!(
                low <= at && at <= high,
                "{said} in {range:?}: {low:?} {at:?} {high:?}"
            );
        }
    }

    /// What its record says not to show is not shown, and a point shown as 100 of a limit not
    /// reached yet is a warning: given only where "may hit" is backed.
    #[test]
    fn what_is_withheld_is_not_shown_and_a_full_point_only_with_may_hit() {
        const NOW: i64 = 1_000_000_000;
        let ask = |used: f64, percent: f64, withheld, may_hit: bool, hits_at: Option<i64>| {
            let mut row = ForecastOfOne {
                used_percent: used,
                ..ForecastOfOne::default()
            };
            let outlook = Outlook::Said(AtReset {
                percent,
                resets: UtcMs(NOW + 3_600_000),
                range: Some((percent - 5.0, percent)),
                rule: "past-recent-pace".into(),
                withheld,
                may_hit,
                hits_at: hits_at.map(UtcMs),
                compared: Compared::default(),
            });
            say(&mut row, outlook, UtcMs(NOW));
            row
        };
        let nothing_shown = |row: &ForecastOfOne| {
            row.at_reset_percent.is_none()
                && row.low_percent.is_none()
                && row.high_percent.is_none()
                && row.rule.is_none()
        };
        // No better than the pace: nothing but why. "May hit" is its own, and can be said.
        let paced = ask(50.0, 70.0, Some(Unsaid::NoBetterThanPace), false, None);
        assert!(nothing_shown(&paced) && !paced.may_hit);
        assert_eq!(paced.why, Some("noBetterThanPace"));
        let paced = ask(50.0, 100.0, Some(Unsaid::NoBetterThanPace), true, None);
        assert!(nothing_shown(&paced) && paced.may_hit);
        // Backed: shown, with the time to it, in whole seconds.
        let backed = ask(50.0, 100.0, None, true, Some(NOW + 5_400_500));
        assert_eq!(backed.at_reset_percent, Some(100.0));
        assert!(backed.may_hit && backed.why.is_none());
        assert_eq!(backed.may_hit_in_seconds, Some(5_400));
        // 99.96 is 100.0 at a tenth, and 99.0 of what is used now at 99.97 is raised to it:
        // neither is backed.
        for (used, percent) in [(50.0, 99.96), (99.97, 99.0)] {
            let unsure = ask(used, percent, None, false, None);
            assert!(nothing_shown(&unsure), "{used} {percent}");
            assert_eq!(unsure.why, Some("unsure"));
        }
        // 99.94 is 99.9.
        assert_eq!(
            ask(50.0, 99.94, None, false, None).at_reset_percent,
            Some(99.9)
        );
        // Reached already: no warning, and its level is what it is.
        let reached = ask(100.0, 100.0, None, true, Some(NOW + 60_000));
        assert_eq!(reached.at_reset_percent, Some(100.0));
        assert!(!reached.may_hit && reached.may_hit_in_seconds.is_none());
        // A time that has gone by is said no more.
        let gone = ask(50.0, 100.0, None, true, Some(NOW - 1));
        assert!(gone.may_hit && gone.may_hit_in_seconds.is_none());
    }
}
