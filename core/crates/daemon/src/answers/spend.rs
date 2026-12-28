//! Where today's spend will likely stand at midnight, and this month's at its end. The Mac
//! app's Today tile and menu show the first; nothing shows the month's yet.

use pacer_api::{Moment, MonthSpendForecast, SCHEMA_VERSION, SpendForecast, cents, tenth, usd};
use pacer_domain::{Day, NanoUsd};
use pacer_ports::{
    Bucket, Dim, Filter, Grain, MonthOutlook, QUARTERS_OF_A_DAY, SpendAsk, SpendOutlook,
    SpendUnsaid, Spender, StoreResult, UsageQuery,
};

use super::{Answers, Whose};
use crate::keep::Midnights;

impl Answers<'_> {
    /// `/v1/usage/forecast`: of everybody, unless somebody is asked for.
    pub fn spend_forecast(&self, whose: Option<&Whose>) -> StoreResult<SpendForecast> {
        let revision = self.keep.told(self.store)?.0;
        let today = self.today();
        let asked = self.spent_today(whose, today)?;
        let so_far = NanoUsd(asked.quarters.iter().map(|it| it.0).sum());
        let mut answer = SpendForecast {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            revision,
            account: whose.map(Whose::public),
            date: today,
            ends_at: Moment(self.zone.slots_of(Day(today.0 + 1)).from.start()),
            cost_usd: usd(so_far),
            unpriced: asked.unpriced,
            at_midnight_usd: None,
            low_usd: None,
            high_usd: None,
            rule: None,
            typical_miss_percent: None,
            days: None,
            why: None,
        };
        // So much is known without any forecast.
        let outlook = if asked.unpriced > 0 {
            Some(SpendOutlook::Unsaid(SpendUnsaid::Unpriced))
        } else if let Some(forecaster) = self.keep.spend_forecasts() {
            let midnights = Midnights::of(self.zone, self.now);
            let days = self.keep.days_from(self.store, midnights)?;
            Some(forecaster.at_midnight(&asked, days, self.zone, self.now))
        } else {
            None
        };
        if let Some(outlook) = outlook {
            say(&mut answer, outlook);
        }
        Ok(answer)
    }

    /// `/v1/usage/forecast/month`: of everybody, unless somebody is asked for.
    pub fn month_forecast(&self, whose: Option<&Whose>) -> StoreResult<MonthSpendForecast> {
        let revision = self.keep.told(self.store)?.0;
        let today = self.today();
        let month = today.month();
        let first = month.first_day();
        let asked = self.spent_today(whose, today)?;
        let (mut so_far, mut unpriced) =
            (asked.quarters.iter().map(|it| it.0).sum(), asked.unpriced);
        for (_, _, usage) in self.days(whose, Dim::Provider, Some(first), Some(today))? {
            so_far += usage.cost.all().0;
            unpriced += usage.unpriced;
        }
        let cost_usd = usd(NanoUsd(so_far));
        // By the clock on the wall, as the forecast takes it, and never nothing: at midnight on
        // the first nothing was spent, and nothing is the pace.
        #[allow(clippy::cast_precision_loss)] // days and minutes
        let gone = (today.0 - first.0) as f64
            + (self.zone.minute_of_day(self.now) as f64 + 1.0) / (24.0 * 60.0);
        #[allow(clippy::cast_precision_loss)]
        let pace = cost_usd * month.days() as f64 / gone;
        let mut answer = MonthSpendForecast {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            revision,
            account: whose.map(Whose::public),
            month,
            ends_at: Moment(self.zone.slots_of(month.next().first_day()).from.start()),
            cost_usd,
            unpriced,
            pace_usd: cents(pace.max(cost_usd)),
            at_month_end_usd: None,
            low_usd: None,
            high_usd: None,
            rule: None,
            typical_miss_percent: None,
            why: None,
        };
        // So much is known without any forecast.
        let outlook = if unpriced > 0 {
            Some(MonthOutlook::Unsaid(SpendUnsaid::Unpriced))
        } else if let Some(forecaster) = self.keep.spend_forecasts() {
            let midnights = Midnights::of(self.zone, self.now);
            let days = self.keep.days_from(self.store, midnights)?;
            Some(forecaster.at_month_end(&asked, days, self.zone, self.now))
        } else {
            None
        };
        if let Some(outlook) = outlook {
            let shown = Shown::over(cost_usd);
            match outlook {
                MonthOutlook::Said(said) => {
                    let (at, range) = shown.said(said.usd, said.range);
                    answer.at_month_end_usd = Some(at);
                    (answer.low_usd, answer.high_usd) = range.unzip();
                    answer.rule = Some(said.rule);
                    answer.typical_miss_percent = said.typical_miss.map(|miss| tenth(miss * 100.0));
                }
                MonthOutlook::Unsaid(why) => answer.why = Some(why.word()),
            }
        }
        Ok(answer)
    }

    /// What today cost so far, by quarter of an hour on the clock.
    fn spent_today(&self, whose: Option<&Whose>, today: Day) -> StoreResult<SpendAsk> {
        let mut query = UsageQuery {
            span: Some(self.zone.slots_of(today)),
            grain: Grain::Slot,
            zone: self.zone.clone(),
            ..UsageQuery::default()
        };
        let spender = match whose {
            None => Spender::Everybody,
            Some(Whose::Account(account)) => {
                query.filter = Filter {
                    accounts: Some([account.clone()].into()),
                    ..Filter::default()
                };
                Spender::Account(account.clone())
            }
            // No filter can name what is not known.
            Some(Whose::Nobody) => {
                query.by = vec![Dim::Account];
                Spender::Nobody
            }
        };
        let mut asked = SpendAsk {
            whose: spender,
            today,
            quarters: [NanoUsd(0); QUARTERS_OF_A_DAY],
            unpriced: 0,
        };
        for row in self.store.usage(&query)?.value {
            let is_asked = whose != Some(&Whose::Nobody) || row.by.first() == Some(&None);
            let Bucket::Slot(slot) = row.bucket else {
                continue;
            };
            if !is_asked {
                continue;
            }
            let quarter = usize::try_from(self.zone.minute_of_day(slot.start()) / 15);
            // A quarter that the clocks go through twice is one, with both.
            if let Some(sum) = quarter.ok().and_then(|it| asked.quarters.get_mut(it)) {
                sum.0 += row.usage.cost.all().0;
            }
            asked.unpriced += row.usage.unpriced;
        }
        Ok(asked)
    }
}

/// As the forecaster says it, to the cent: never under what today cost so far, also once it
/// is rounded, nor are the ends of its range, and the point is within its range.
fn say(answer: &mut SpendForecast, outlook: SpendOutlook) {
    match outlook {
        SpendOutlook::Said(said) => {
            let (at, range) = Shown::over(answer.cost_usd).said(said.usd, said.range);
            answer.at_midnight_usd = Some(at);
            (answer.low_usd, answer.high_usd) = range.unzip();
            answer.rule = Some(said.rule);
            answer.typical_miss_percent = said.typical_miss.map(|miss| tenth(miss * 100.0));
            answer.days = Some(said.days);
        }
        SpendOutlook::Unsaid(why) => answer.why = Some(why.word()),
    }
}

/// Dollars of a forecast as they are shown: to the cent, and never under what was spent so far.
struct Shown {
    /// The least cent that is not under it.
    least: f64,
}

impl Shown {
    fn over(spent: f64) -> Self {
        let near = cents(spent);
        let least = if near < spent {
            cents(near + 0.01)
        } else {
            near
        };
        Self { least }
    }

    /// A point and its range, rounded and then raised, in that order: the point stays within
    /// its range.
    fn said(&self, usd: f64, range: Option<(f64, f64)>) -> (f64, Option<(f64, f64)>) {
        let shown = |usd: f64| cents(usd).max(self.least);
        // The engine's range is the narrowest span of past misses, which skewed misses leave
        // without a miss of nothing: the point is then outside it. The API says the point is
        // between the two, so the range grows to take it in.
        let range = range.map(|(low, high)| (shown(low.min(usd)), shown(high.max(usd))));
        (shown(usd), range)
    }
}

#[cfg(test)]
mod tests {
    use pacer_ports::AtMidnight;

    use super::*;

    fn answer(cost_usd: f64) -> SpendForecast {
        SpendForecast {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(pacer_domain::UtcMs(0)),
            revision: 1,
            account: None,
            date: Day(0),
            ends_at: Moment(pacer_domain::UtcMs(0)),
            cost_usd,
            unpriced: 0,
            at_midnight_usd: None,
            low_usd: None,
            high_usd: None,
            rule: None,
            typical_miss_percent: None,
            days: None,
            why: None,
        }
    }

    /// Of what was spent to a fraction of a cent, and a forecast a little over it: what is
    /// shown is not under it, nor is its range, and the point is within the range still.
    #[test]
    fn nothing_is_shown_under_what_was_spent_however_it_is_rounded() {
        let cases = [
            // Spent, said, its range; shown, its range.
            (40.004, 40.004, (39.2, 40.006), 40.01, (40.01, 40.01)),
            (40.006, 40.007, (40.006, 52.0), 40.01, (40.01, 52.0)),
            (39.7, 67.244, (58.0, 81.456), 67.24, (58.0, 81.46)),
            (12.0, 12.0, (12.0, 12.0), 12.0, (12.0, 12.0)),
            // A range that left the point out takes it in.
            (10.0, 60.0, (62.0, 70.0), 60.0, (60.0, 70.0)),
        ];
        for (spent, said, range, at, (low, high)) in cases {
            let mut shown = answer(spent);
            let outlook = SpendOutlook::Said(AtMidnight {
                usd: said,
                range: Some(range),
                rule: "past-moments".into(),
                typical_miss: Some(0.123_45),
                days: 40,
            });
            say(&mut shown, outlook);
            let got = (shown.at_midnight_usd, shown.low_usd, shown.high_usd);
            assert_eq!(got, (Some(at), Some(low), Some(high)), "of {spent}");
            assert_eq!(shown.rule.as_deref(), Some("past-moments"));
            // The record in percent, to a tenth, and the days it is of.
            assert_eq!(
                (shown.typical_miss_percent, shown.days),
                (Some(12.3), Some(40))
            );
            assert_eq!(shown.why, None);
        }
        let mut silent = answer(3.0);
        say(
            &mut silent,
            SpendOutlook::Unsaid(SpendUnsaid::NoBetterThanPace),
        );
        assert_eq!(silent.why, Some("noBetterThanPace"));
        assert_eq!((silent.at_midnight_usd, silent.rule), (None, None));
        assert_eq!((silent.typical_miss_percent, silent.days), (None, None));
    }
}
