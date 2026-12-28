//! Today and yesterday beside one's own days.

use std::collections::BTreeMap;

use pacer_api::{Compared, Moment, SCHEMA_VERSION, TodayCompared, YesterdayCompared, usd};
use pacer_domain::{Day, NanoUsd, Slot, SlotSpan};
use pacer_ports::{Bucket, Dim, Grain, StoreResult, UsageQuery};

use super::{Answers, Whose};
use crate::keep::{DaysByHour, Hours};

/// What was usual longer ago says little of now.
const LATELY: usize = 60;
/// From so many on, days of one kind are enough to go by them alone.
const ENOUGH_OF_A_KIND: usize = 5;
/// With fewer days than this nothing is usual yet, and no day is the highest of many.
const FEWEST: usize = 7;
/// Below this, or this part of a day, what is usual by now is as good as nothing: early in the
/// morning any work at all would be many times that.
const LEAST_USD: f64 = 1.0;
const LEAST_PART: f64 = 0.02;

impl Answers<'_> {
    /// `/v1/usage/compared`.
    pub fn compared(&self, whose: Option<&Whose>) -> StoreResult<Compared> {
        let revision = self.keep.told(self.store)?.0;
        let today = self.today();
        let hours = self.hours(today)?;
        let mut days = DaysByHour::new();
        for (account, its) in &hours.by {
            let is_asked_for = match whose {
                None => true,
                Some(Whose::Account(id)) => account.as_deref() == Some(id.as_str()),
                Some(Whose::Nobody) => account.is_none(),
            };
            for (day, its) in its.iter().filter(|_| is_asked_for) {
                let all = days.entry(*day).or_default();
                for (sum, more) in all.iter_mut().zip(its) {
                    sum.0 += more.0;
                }
            }
        }
        let rows = self.days(whose, Dim::Provider, Some(today), None)?;
        let rows = rows.iter().filter(|(day, ..)| *day == today);
        let so_far = NanoUsd(rows.map(|(_, _, usage)| usage.cost.all().0).sum());
        let hour = self.zone.minute_of_day(self.now) / 60;
        Ok(Compared {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            revision,
            today: beside_usual(&days, today, hour, usd(so_far)),
            yesterday: among_all(&days, Day(today.0 - 1)),
        })
    }

    fn hours(&self, today: Day) -> StoreResult<std::sync::Arc<Hours>> {
        let midnight = self.zone.slots_of(today).from;
        self.keep.hours(self.store, midnight, || {
            let rows = self.store.usage(&UsageQuery {
                span: Some(SlotSpan {
                    from: Slot(i64::MIN),
                    to: midnight,
                }),
                grain: Grain::Hour,
                zone: self.zone.clone(),
                by: vec![Dim::Account],
                ..UsageQuery::default()
            })?;
            let mut by: BTreeMap<_, DaysByHour> = BTreeMap::new();
            for mut row in rows.value {
                let Bucket::Hour(begins) = row.bucket else {
                    continue;
                };
                let (day, hour) = self.day_and_hour(begins);
                let days = by.entry(row.by.pop().flatten()).or_default();
                // An hour that the clocks go through twice is there twice.
                if let Some(sum) = days.entry(day).or_default().get_mut(hour) {
                    sum.0 += row.usage.cost.all().0;
                }
            }
            Ok(Hours { midnight, by })
        })
    }

    fn day_and_hour(&self, slot: Slot) -> (Day, usize) {
        let at = slot.start();
        let hour = self.zone.minute_of_day(at) / 60;
        (self.zone.day_of(at), usize::try_from(hour).unwrap_or(0))
    }
}

/// What was used by this time of the day on other days like it: on weekends or on the days of
/// work, and while there are few of these on all of them.
fn beside_usual(days: &DaysByHour, today: Day, hour: i64, cost_usd: f64) -> Option<TodayCompared> {
    let lately: Vec<_> = days.iter().rev().take(LATELY).collect();
    // With all of this hour, as the app did: at its beginning it says a little less of today.
    let passed = usize::try_from(hour).unwrap_or(0) + 1;
    let by_now = |is_meant: &dyn Fn(Day) -> bool| -> Vec<f64> {
        let meant = lately.iter().filter(|(day, _)| is_meant(**day));
        meant
            .map(|(_, hours)| sum(&hours[..passed.min(24)]))
            .collect()
    };
    let alike = by_now(&|day| is_weekend(day) == is_weekend(today));
    let by_now = match alike.len() {
        ENOUGH_OF_A_KIND.. => alike,
        _ => by_now(&|_| true),
    };
    if by_now.len() < FEWEST {
        return None;
    }
    let days = by_now.len();
    // Of those that had cost less, as the app's `UsageNorms.paceRank` counted: a day that had cost
    // as much is not below, so nothing spent is below every day.
    let below = by_now.iter().filter(|it| **it < cost_usd).count();
    let usual = median(by_now);
    let whole = median(lately.iter().map(|(_, hours)| sum(&hours[..])).collect());
    (usual >= LEAST_USD.max(whole * LEAST_PART)).then(|| TodayCompared {
        date: today,
        cost_usd,
        usual_by_now_usd: usual,
        ratio: cost_usd / usual,
        percentile: share(below, days),
        days,
    })
}

/// `part` of `of`, to four places: a share of days says no more.
fn share(part: usize, of: usize) -> f64 {
    (part as f64 / of as f64 * 1e4).round() / 1e4
}

/// Its place among all days since the first one. On a day without any use nothing was spent, and
/// that counts: otherwise it would be a place among the days on which somebody worked.
fn among_all(days: &DaysByHour, yesterday: Day) -> Option<YesterdayCompared> {
    let first = days.keys().next()?;
    let of = usize::try_from(yesterday.0 - first.0 + 1).ok()?;
    let cost = |hours: &[NanoUsd; 24]| hours.iter().map(|it| it.0).sum::<i64>();
    let its = days.get(&yesterday).map_or(0, cost);
    (of >= FEWEST).then(|| YesterdayCompared {
        date: yesterday,
        cost_usd: usd(NanoUsd(its)),
        rank: days.values().filter(|it| cost(it) > its).count() + 1,
        of,
    })
}

/// The first day of 1970 was a Thursday.
fn is_weekend(day: Day) -> bool {
    (day.0 + 3).rem_euclid(7) >= 5
}

fn sum(hours: &[NanoUsd]) -> f64 {
    usd(NanoUsd(hours.iter().map(|it| it.0).sum()))
}

/// The middle one, or what lies in the middle of two. There is at least one.
fn median(mut all: Vec<f64>) -> f64 {
    all.sort_by(f64::total_cmp);
    let middle = all.len() / 2;
    match all.len() % 2 {
        1 => all[middle],
        _ => f64::midpoint(all[middle - 1], all[middle]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Monday.
    const MONDAY: i64 = 20_514;

    fn dollars(dollars: f64) -> NanoUsd {
        NanoUsd((dollars * 1e9).round() as i64)
    }

    /// Days so long ago, each with what was spent in some of its hours.
    fn days(all: &[(i64, &[(usize, f64)])]) -> DaysByHour {
        let hours = |spent: &[(usize, f64)]| {
            let mut hours = [NanoUsd(0); 24];
            for (hour, cost) in spent {
                hours[*hour] = dollars(*cost);
            }
            hours
        };
        all.iter()
            .map(|(ago, spent)| (Day(MONDAY - ago), hours(spent)))
            .collect()
    }

    fn usual(days: &DaysByHour, hour: i64, cost: f64) -> Option<(f64, f64, usize)> {
        let found = beside_usual(days, Day(MONDAY), hour, cost)?;
        Some((found.usual_by_now_usd, found.ratio, found.days))
    }

    fn percentile(days: &DaysByHour, hour: i64, cost: f64) -> Option<f64> {
        Some(beside_usual(days, Day(MONDAY), hour, cost)?.percentile)
    }

    #[test]
    fn the_calendar_is_right() {
        assert_eq!(Day(MONDAY).to_string(), "2026-03-02");
        let weekends: Vec<_> = (0..8).map(|day| is_weekend(Day(MONDAY - day))).collect();
        assert_eq!(
            weekends,
            [false, true, true, false, false, false, false, false]
        );
    }

    /// `UsageIntelligenceEngine.paceVsNow`, worked out by hand. The last ten days before a
    /// Monday: eight of them are days of work, and two a weekend.
    #[test]
    fn today_is_beside_the_days_of_its_kind() {
        let mut all: Vec<(i64, Vec<(usize, f64)>)> = (3..=7)
            .chain(10..=12)
            // By noon, with the hour of noon, 2, 3, 4, 5, 6, 9, 10 and 11 dollars.
            .map(|ago| (ago, vec![(9, ago as f64 - 2.0), (12, 1.0), (20, 50.0)]))
            .collect();
        all.extend([(1, vec![(10, 400.0)]), (2, vec![(10, 500.0)])]);
        let at = |all: &[(i64, Vec<(usize, f64)>)]| {
            let all: Vec<_> = all.iter().map(|(ago, it)| (*ago, &it[..])).collect();
            days(&all)
        };
        let ten = at(&all);
        // In the middle of eight is the middle of the fourth and the fifth: 5 and 6.
        assert_eq!(usual(&ten, 12, 11.0), Some((5.5, 2.0, 8)));
        // An hour earlier each has a dollar less.
        assert_eq!(usual(&ten, 11, 9.0), Some((4.5, 2.0, 8)));
        // At eight nobody ever worked, and later nothing is divided by that.
        assert_eq!(usual(&ten, 8, 9.0), None);

        // Of four days of work alone nothing can be said, so the weekend counts too.
        let of_work = all
            .iter()
            .filter(|(ago, _)| [3, 4, 5, 6, 1, 2].contains(ago));
        let mut few: Vec<_> = of_work.cloned().collect();
        assert_eq!(usual(&at(&few), 12, 9.0), None);
        few.push((8, vec![(0, 6.0)]));
        // 2, 3, 4, 5, 6, 400 and 500.
        assert_eq!(usual(&at(&few), 12, 10.0), Some((5.0, 2.0, 7)));
        // The app asked for five of a kind, and then for 7 days of any kind: six are too few.
        let six = all.iter().filter(|(ago, _)| *ago <= 10 && *ago > 2);
        let six: Vec<_> = six.cloned().collect();
        assert_eq!(usual(&at(&six), 12, 9.0), None);
    }

    /// `UsageNorms.paceRank` of the app, worked out by hand: of the eight days of work before a
    /// Monday, those that had cost less by noon. The weekend is not among them.
    #[test]
    fn today_has_a_place_among_the_days_of_its_kind() {
        // By noon, with the hour of noon: 2, 3, 4, 5, 6, 9, 10 and 11 dollars.
        let spent: Vec<(i64, [(usize, f64); 2])> = (3..=7)
            .chain(10..=12)
            .map(|ago| (ago, [(9, ago as f64 - 2.0), (12, 1.0)]))
            .collect();
        let mut all: Vec<(i64, &[(usize, f64)])> =
            spent.iter().map(|(ago, it)| (*ago, &it[..])).collect();
        let weekend = [(10, 400.0)];
        all.extend([(1, &weekend[..]), (2, &weekend[..])]);
        let days = days(&all);
        // Below 5.5 are 2, 3, 4 and 5: half of them.
        assert_eq!(percentile(&days, 12, 5.5), Some(0.5));
        // A day that cost as much is not below: 2, 3, 4 and 5 again, of eight.
        assert_eq!(percentile(&days, 12, 6.0), Some(0.5));
        assert_eq!(percentile(&days, 12, 6.01), Some(0.625));
        // Above all of them, and nothing spent, which is below none.
        assert_eq!(percentile(&days, 12, 500.0), Some(1.0));
        assert_eq!(percentile(&days, 12, 0.0), Some(0.0));
        // Where the median says nothing, neither does this.
        assert_eq!(percentile(&days, 8, 0.0), None);
        // Of three days, to four places.
        assert_eq!(share(1, 3), 0.3333);
    }

    /// A fiftieth of an ordinary day, or a dollar.
    #[test]
    fn little_is_no_measure() {
        let of = |by_nine: f64, later: f64| {
            let spent = [(9, by_nine), (15, later)];
            let all: Vec<_> = (1..=20).map(|ago| (ago, &spent[..])).collect();
            usual(&days(&all), 9, 3.0).map(|it| it.1)
        };
        assert_eq!(of(0.99, 0.0), None);
        assert_eq!(of(1.0, 49.0), Some(3.0));
        assert_eq!(of(1.0, 49.1), None);
        assert_eq!(of(3.0, 147.0), Some(1.0));
        assert_eq!(of(3.0, 147.1), None);
    }

    /// What was before the last sixty days with any use is not looked at.
    #[test]
    fn only_lately_counts() {
        let (cheap, dear) = ([(9, 2.0)], [(9, 1000.0)]);
        let all: Vec<_> = (1..=200)
            .map(|ago| (ago, if ago <= 60 { &cheap[..] } else { &dear[..] }))
            .collect();
        // Sixty days before a Monday have nine weekends in them.
        assert_eq!(usual(&days(&all), 12, 4.0), Some((2.0, 2.0, 42)));
    }

    /// `DailyBaselineTests` of the app.
    #[test]
    fn yesterday_has_a_place_among_all_days() {
        let place = |all: &[(i64, f64)]| {
            let all: Vec<_> = all.iter().map(|(ago, cost)| (*ago, [(9, *cost)])).collect();
            let all: Vec<_> = all.iter().map(|(ago, cost)| (*ago, &cost[..])).collect();
            let found = among_all(&days(&all), Day(MONDAY - 1))?;
            Some((found.cost_usd, found.rank, found.of))
        };
        let mut ten: Vec<_> = (1..=10).map(|ago| (ago, ago as f64)).collect();
        ten[0].1 = 9.0;
        // Only the one of ten dollars is higher: the other with nine is not.
        assert_eq!(place(&ten), Some((9.0, 2, 10)));
        // A day without any use is one on which nothing was spent.
        assert_eq!(place(&[(20, 5.0), (10, 1.0), (1, 3.0)]), Some((3.0, 2, 20)));
        assert_eq!(place(&[(7, 5.0), (3, 1.0)]), Some((0.0, 3, 7)));
        // In less than a week every day is the highest of something.
        assert_eq!(place(&[(6, 1.0), (2, 1.0), (1, 5.0)]), None);
        assert_eq!(place(&[]), None);
    }
}
