//! What was used: today, by day, by model.

use pacer_api::{
    AccountUsage, Cost, DailyUsage, DayRow, ModelRow, ModelUsage, Moment, SCHEMA_VERSION,
    TodayTokens, usd,
};
use pacer_domain::{Day, NanoUsd, SlotSpan, Usage};
use pacer_ports::{Bucket, Dim, Filter, Grain, StoreResult, UsageQuery};

use super::{Answers, Whose};

const USUAL_DAYS: i64 = 30;
const MOST_DAYS: i64 = 3650;

/// What one thing used on one day.
type DayOf = (Day, Option<String>, Usage);

impl Answers<'_> {
    /// By day, and by `dim` within each. The oldest first.
    fn days(&self, whose: Option<&Whose>, dim: Dim, from: Option<Day>) -> StoreResult<Vec<DayOf>> {
        let mut by = vec![dim];
        let mut filter = Filter::default();
        match whose {
            None => {}
            Some(Whose::Account(account)) => filter.accounts = Some([account.clone()].into()),
            // No filter can name what is not known.
            Some(Whose::Nobody) => by.push(Dim::Account),
        }
        let is_nobodys = by.len() > 1;
        let span = from.map(|from| SlotSpan {
            from: self.zone.slots_of(from).from,
            // Everything, as there are clocks that are wrong.
            to: pacer_domain::Slot(i64::MAX),
        });
        let rows = self.store.usage(&UsageQuery {
            filter,
            span,
            grain: Grain::Day,
            zone: self.zone.clone(),
            by,
        })?;
        let mut days = Vec::new();
        for mut row in rows.value {
            if is_nobodys && row.by.pop().flatten().is_some() {
                continue;
            }
            if let Bucket::Day(day) = row.bucket {
                days.push((day, row.by.pop().flatten(), row.usage));
            }
        }
        Ok(days)
    }

    pub(super) fn costs(&self, whose: Option<&Whose>) -> StoreResult<(Cost, TodayTokens)> {
        let today = self.today();
        let week = Day(today.0 - 6);
        // Summed in whole numbers: fractions of a dollar add up to other sums in
        // another order.
        let mut sums = [NanoUsd(0); 4];
        let mut used_today = Usage::default();
        for (day, _, usage) in self.days(whose, Dim::Provider, None)? {
            let reach = [
                day == today,
                day >= week,
                day.month() >= today.month(),
                true,
            ];
            for (sum, is_in) in sums.iter_mut().zip(reach) {
                if is_in {
                    sum.0 += usage.cost.0;
                }
            }
            if day == today {
                used_today.add(&usage);
            }
        }
        let [today, week, month, all_time] = sums.map(usd);
        let cost = Cost {
            today,
            week,
            month,
            all_time,
        };
        let tokens = &used_today.tokens;
        let tokens = TodayTokens {
            today_input: tokens.input.sum,
            today_output: tokens.output.sum,
            today_cache_read: tokens.cache_read.sum,
            today_total: tokens.input.sum + tokens.output.sum,
        };
        Ok((cost, tokens))
    }

    /// `/v1/usage/daily`: the last `days`, with today.
    pub fn daily(&self, days: Option<i64>, whose: Option<&Whose>) -> StoreResult<DailyUsage> {
        let today = self.today();
        let days = days.unwrap_or(USUAL_DAYS).clamp(1, MOST_DAYS);
        let rows = self.days(whose, Dim::Model, Some(Day(today.0 - days + 1)))?;
        let rows = rows
            .into_iter()
            .filter_map(|(day, model, usage)| Some(DayRow::new(day, today, model?, &usage)));
        let mut rows: Vec<_> = rows.collect();
        rows.sort_by(|a, b| (a.date, &a.model).cmp(&(b.date, &b.model)));
        Ok(DailyUsage {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            account: whose.map(Whose::public),
            today,
            rows,
        })
    }

    /// `/v1/usage/models`: all there ever was, the costliest first.
    pub fn models(&self, whose: Option<&Whose>) -> StoreResult<ModelUsage> {
        let models = sums(self.days(whose, Dim::Model, None)?);
        let models = models
            .into_iter()
            .filter_map(|(model, usage)| Some((model?, usage)));
        let mut models: Vec<_> = models
            .map(|(model, usage)| ModelRow { model, usage })
            .collect();
        models.sort_by(|a, b| {
            let cost = b.usage.cost_usd.total_cmp(&a.usage.cost_usd);
            cost.then_with(|| a.model.cmp(&b.model))
        });
        Ok(ModelUsage {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            account: whose.map(Whose::public),
            models,
        })
    }

    /// What each account used, and what nobody is known for.
    pub(super) fn by_account(&self) -> StoreResult<Vec<(Option<String>, AccountUsage)>> {
        Ok(sums(self.days(None, Dim::Account, None)?))
    }
}

fn sums(days: Vec<DayOf>) -> Vec<(Option<String>, AccountUsage)> {
    let mut sums = std::collections::BTreeMap::new();
    for (day, id, usage) in days {
        let (sum, first, last) = sums.entry(id).or_insert((Usage::default(), day, day));
        sum.add(&usage);
        *first = day.min(*first);
        *last = day.max(*last);
    }
    let sums = sums.into_iter();
    sums.map(|(id, (sum, first, last))| (id, AccountUsage::new(&sum, first, last)))
        .collect()
}
