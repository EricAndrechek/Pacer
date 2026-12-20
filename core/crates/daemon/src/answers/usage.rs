//! What was used: today, by day, by model.

use std::collections::BTreeMap;
use std::sync::Arc;

use pacer_api::{
    AccountUsage, Cost, DailyUsage, DayRow, ModelRow, ModelUsage, Moment, SCHEMA_VERSION,
    TodayTokens, usd,
};
use pacer_domain::{Day, NanoUsd, Slot, SlotSpan, Usage};
use pacer_ports::{Bucket, Dim, Filter, Grain, StoreResult, UsageQuery};

use super::{Answers, Whose};
use crate::keep::{Before, UsedBefore};

const USUAL_DAYS: i64 = 30;
const MOST_DAYS: i64 = 3650;

/// What one thing used on one day.
type DayOf = (Day, Option<String>, Usage);

impl Answers<'_> {
    /// By day, and by `dim` within each. The oldest first. `from` one day on, and
    /// `until` another, which is left out.
    pub(super) fn days(
        &self,
        whose: Option<&Whose>,
        dim: Dim,
        from: Option<Day>,
        until: Option<Day>,
    ) -> StoreResult<Vec<DayOf>> {
        let mut by = vec![dim];
        let mut filter = Filter::default();
        match whose {
            None => {}
            Some(Whose::Account(account)) => filter.accounts = Some([account.clone()].into()),
            // No filter can name what is not known.
            Some(Whose::Nobody) => by.push(Dim::Account),
        }
        let is_nobodys = by.len() > 1;
        let start = |day| self.zone.slots_of(day).from;
        let span = SlotSpan {
            from: from.map_or(Slot(i64::MIN), start),
            to: until.map_or(Slot(i64::MAX), start),
        };
        let is_all = from.is_none() && until.is_none();
        let rows = self.store.usage(&UsageQuery {
            filter,
            span: (!is_all).then_some(span),
            grain: Grain::Day,
            zone: self.zone.clone(),
            by,
            ..UsageQuery::default()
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
        let before = self.before(today)?;
        let is_its = |account: &Option<String>| match whose {
            None => true,
            Some(Whose::Account(id)) => account.as_deref() == Some(id.as_str()),
            Some(Whose::Nobody) => account.is_none(),
        };
        // Summed in whole numbers: fractions of a dollar add up to other sums in
        // another order.
        let (mut in_week, mut in_month, mut ever) = (0, 0, 0);
        for (_, used) in before.by.iter().filter(|(account, _)| is_its(account)) {
            in_week += used.in_week.0;
            in_month += used.in_month.0;
            ever += used.ever.cost.all().0;
        }
        let (mut since, mut used) = (NanoUsd(0), Usage::default());
        for (day, _, usage) in self.days(whose, Dim::Provider, Some(today), None)? {
            since.0 += usage.cost.all().0;
            if day == today {
                used.add(&usage);
            }
        }
        let cost = Cost {
            today: usd(used.cost.all()),
            week: usd(NanoUsd(in_week + since.0)),
            month: usd(NanoUsd(in_month + since.0)),
            all_time: usd(NanoUsd(ever + since.0)),
        };
        let tokens = &used.tokens;
        let tokens = TodayTokens {
            today_input: tokens.input.sum,
            today_output: tokens.output.sum,
            today_cache_read: tokens.cache_read.sum,
            today_total: tokens.input.sum + tokens.output.sum,
        };
        Ok((cost, tokens))
    }

    /// All of the past is behind it, and it is asked for after every few lines.
    fn before(&self, today: Day) -> StoreResult<Arc<Before>> {
        let midnight = self.zone.slots_of(today).from;
        self.keep.before(self.store, midnight, || {
            let week = Day(today.0 - 6);
            let mut by = BTreeMap::new();
            for (day, account, usage) in self.days(None, Dim::Account, None, Some(today))? {
                let used = by.entry(account).or_insert_with(|| UsedBefore {
                    in_week: NanoUsd(0),
                    in_month: NanoUsd(0),
                    ever: Usage::default(),
                    first: day,
                    last: day,
                });
                let cost = usage.cost.all().0;
                if day >= week {
                    used.in_week.0 += cost;
                }
                if day.month() == today.month() {
                    used.in_month.0 += cost;
                }
                used.ever.add(&usage);
                used.first = day.min(used.first);
                used.last = day.max(used.last);
            }
            Ok(Before { midnight, by })
        })
    }

    /// `/v1/usage/daily`: the last `days`, with today.
    pub fn daily(&self, days: Option<i64>, whose: Option<&Whose>) -> StoreResult<DailyUsage> {
        let today = self.today();
        let days = days.unwrap_or(USUAL_DAYS).clamp(1, MOST_DAYS);
        let first = Day(today.0 - days + 1);
        let since = SlotSpan {
            from: self.zone.slots_of(first).from,
            to: Slot(i64::MAX),
        };
        let rows = self.days(whose, Dim::Model, Some(first), None)?;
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
            understood: self.understood(Some(since))?,
        })
    }

    /// `/v1/usage/models`: all there ever was, the costliest first.
    pub fn models(&self, whose: Option<&Whose>) -> StoreResult<ModelUsage> {
        let models = told(sums(self.days(whose, Dim::Model, None, None)?));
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
            understood: self.understood(None)?,
        })
    }

    /// What each account used, and what nobody is known for.
    pub(super) fn by_account(&self) -> StoreResult<Vec<(Option<String>, AccountUsage)>> {
        let today = self.today();
        let mut sums: BTreeMap<_, _> = sums(self.days(None, Dim::Account, Some(today), None)?);
        for (account, before) in &self.before(today)?.by {
            let its = (Usage::default(), before.first, before.last);
            let (sum, first, last) = sums.entry(account.clone()).or_insert(its);
            sum.add(&before.ever);
            *first = before.first.min(*first);
            *last = before.last.max(*last);
        }
        Ok(told(sums))
    }
}

/// What was used of each, and the first and the last day.
type Sums = BTreeMap<Option<String>, (Usage, Day, Day)>;

fn sums(days: Vec<DayOf>) -> Sums {
    let mut sums = Sums::new();
    for (day, id, usage) in days {
        let (sum, first, last) = sums.entry(id).or_insert((Usage::default(), day, day));
        sum.add(&usage);
        *first = day.min(*first);
        *last = day.max(*last);
    }
    sums
}

fn told(sums: Sums) -> Vec<(Option<String>, AccountUsage)> {
    let sums = sums.into_iter();
    sums.map(|(id, (sum, first, last))| (id, AccountUsage::new(&sum, first, last)))
        .collect()
}
