//! What a day cost, in all and by project, and what it came to in the end. Each is told once
//! a day.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::Day;
use pacer_domain::settings::Metric;
use pacer_ports::Notice;

use crate::memory::OfDay;
use crate::{Budget, Facts, Memory, Say, Spent, Sums, Wants, words};

/// In [`OfDay::said`].
pub(crate) const SUMMARY: &str = "summary";

pub fn judge(facts: &Facts, spent: &Spent, wants: &Wants, memory: &mut Memory, say: &mut Say) {
    let today = facts.today;
    // Somebody flew west, and it is yesterday once more.
    if memory.day.as_ref().map(|it| it.day) == Some(Day(today.0 + 1)) {
        return;
    }
    // Seen for the first time, it only says where it stands: none of it is news.
    let is_first = memory.day.is_none();
    let known = match memory.day.take().filter(|it| it.day == today) {
        Some(known) => known,
        None => OfDay {
            day: today,
            cost: if is_first { spent.all.today } else { 0.0 },
            said: BTreeSet::new(),
            before: BTreeMap::new(),
        },
    };
    let mut of = Judged { known, is_first };
    let mut tell = |key: &str, title: String, body: String, is_quiet: bool| {
        say.post.push(Notice {
            id: format!("day/{today}/{key}"),
            title,
            body,
            is_quiet,
            can_mute: false,
        });
    };

    if let Some(usd) = wants.day_cost.on.then_some(wants.day_cost.usd) {
        let key = format!("cost/{usd}");
        if of.rises_to(&key, spent.all.today, usd) {
            let today = spent.all.today;
            let body = format!("Today's cost reached ${today:.2} (threshold ${usd:.2}).");
            tell(&key, "Pacer spend warning".to_owned(), body, false);
        }
    }
    of.known.cost = spent.all.today;

    for budget in &spent.budgets {
        let Budget { project, name, .. } = budget;
        let of_day = Sums {
            before: 0.0,
            ..budget.spent
        };
        for (period, limit, sums) in [
            ("daily", budget.day_usd, of_day),
            ("weekly", budget.week_usd, budget.spent),
        ] {
            let key = format!("budget/{period}/{project}");
            let Some(limit) = limit.filter(|limit| of.reaches(&key, sums, *limit)) else {
                continue;
            };
            let sum = words::cost(sums.today + sums.before);
            let limit = words::cost(limit);
            let body = format!("{name} {period} budget reached {sum} (limit {limit}).");
            tell(&key, "Pacer project budget".to_owned(), body, false);
        }
    }

    for (id, rule) in &wants.rules {
        // Of an account that is gone it says nothing, which is not the same as zero.
        let sums = match &rule.account {
            Some(account) => spent.accounts.get(account),
            None => Some(&spent.all),
        };
        let Some(sums) = sums else {
            continue;
        };
        let of_day = |today| Sums {
            today,
            ..Sums::default()
        };
        let (what, sums) = match rule.metric {
            Metric::DayCost => ("Today's cost (USD)", of_day(sums.today)),
            Metric::WeekCost => ("Weekly cost (USD)", *sums),
            Metric::DayTokens => ("Today's uncached tokens", of_day(sums.tokens)),
        };
        let shown = match rule.metric {
            Metric::DayTokens => words::tokens,
            Metric::DayCost | Metric::WeekCost => words::cost,
        };
        let key = format!("rule/{id}");
        if of.reaches(&key, sums, rule.above) {
            let (sum, above) = (shown(sums.today + sums.before), shown(rule.above));
            let body = format!("{what} reached {sum} (threshold {above}).");
            tell(&key, format!("Pacer alert: {}", rule.name), body, false);
        }
    }

    let has_cost = spent.all.today > 0.0;
    if wants.is_summary_due(facts.hour) && has_cost && of.is_new(SUMMARY) {
        let title = "Pacer daily summary".to_owned();
        tell(SUMMARY, title, summary(spent), true);
    }
    memory.day = Some(of.known);
}

struct Judged {
    known: OfDay,
    is_first: bool,
}

impl Judged {
    /// Whether this was not said yet, and is from now on. So it is asked last, once all else
    /// is given: what was not said must not count as said.
    fn is_new(&mut self, key: &str) -> bool {
        self.known.said.insert(key.to_owned()) && !self.is_first
    }

    /// Whether the day's cost comes to `usd` just now.
    fn rises_to(&mut self, key: &str, cost: f64, usd: f64) -> bool {
        let rises = self.known.cost < usd && usd <= cost;
        usd > 0.0 && rises && self.is_new(key)
    }

    /// Whether `sums` come to `limit`, or did already when somebody set that. What was used
    /// on the days before and is only read now, as with an import, is no news: where it is
    /// over by that alone, nothing is said.
    fn reaches(&mut self, key: &str, sums: Sums, limit: f64) -> bool {
        let before = self.known.before.entry(key.to_owned());
        let late = (sums.before - *before.or_insert(sums.before)).max(0.0);
        let sum = sums.today + sums.before;
        limit > 0.0 && sum - late >= limit && self.is_new(key)
    }
}

fn summary(spent: &Spent) -> String {
    let cost = words::cost_exact(spent.all.today);
    // Without who sells it.
    let name = |model: &String| model.rsplit('/').next().unwrap_or(model).to_owned();
    match &spent.models[..] {
        [] => format!("{cost} today."),
        [only] => format!("{cost} today on {}.", name(only)),
        [top, ..] => {
            let count = spent.models.len();
            format!("{cost} today across {count} models. Top: {}.", name(top))
        }
    }
}

#[cfg(test)]
mod tests;
