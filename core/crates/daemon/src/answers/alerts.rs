//! What there is to judge for the alerts (`crate::alerts`).

use std::collections::BTreeMap;
use std::ops::Range;

use pacer_alerts::{Budget, Elsewhere, Level, Limit, Login, Memory, Spent, Sums, Wants};
use pacer_api::usd;
use pacer_domain::{AccountId, Day, LimitScope, UtcMs};
use pacer_engine::SetUp;
use pacer_engine::limits::{LimitNow, levels_elsewhere};
use pacer_ports::{Dim, StoreResult};

use super::Answers;
use super::accounts::{label, renew_sentence};

/// The basis of a live estimate whose rates are another account's: no alert goes by it.
const BORROWED: &str = "tier";

/// For a limit whose length nobody said.
const USUAL_LENGTH_MS: i64 = 24 * 60 * 60 * 1000;

impl Answers<'_> {
    /// Every limit of every account. `wants` and `memory` may know one by another name than it
    /// has now.
    pub(crate) fn limits_to_judge(
        &self,
        wants: &Wants,
        memory: &Memory,
    ) -> StoreResult<Vec<Limit>> {
        let known = self.keep.accounts(self.store, self.now)?;
        let current = known.current().map(|current| &current.account);
        // As every answer of this moment has them: they are judged after each change to them,
        // which is when every screen asks for them too, and working them out is a dozen
        // statements for each limit there is.
        let every = self.keep.limits(self.store, self.now)?;
        // Of several logins that nobody named, it is the one that was heard last.
        let mut limits: BTreeMap<_, &LimitNow> = BTreeMap::new();
        // A level that somebody read is told of, and that it was reset is. A refusal with none, right
        // after a reset, would take the place of both.
        for limit in every.iter().filter(|limit| !limit.is_only_refused) {
            let reading = &limit.reading;
            let (agent, account) = (reading.provider.clone(), reading.account.clone());
            let key = (agent, account, reading.identity());
            let is_newer = |other: &&LimitNow| other.reading.at < limit.reading.at;
            if limits.get(&key).is_none_or(is_newer) {
                limits.insert(key, limit);
            }
        }
        // Only where somebody asked for alerts by them.
        let (estimates, downs) = match wants.estimates() {
            true => {
                let shown: Vec<&LimitNow> = limits.values().copied().collect();
                let asking = self.asking(&every);
                let asking = asking.as_ref();
                (self.lives(asking, &shown), self.lives_down(asking, &shown))
            }
            false => (vec![None; limits.len()], vec![false; limits.len()]),
        };
        let to_judge = limits.iter().zip(estimates).zip(downs);
        let to_judge = to_judge.map(|((((agent, account, identity), limit), live), down)| {
            let is_own = |name: &str| {
                let key = (agent.clone(), account.clone(), name.to_owned());
                limit.is_also(name) && !limits.contains_key(&key)
            };
            let heard = wants.names(agent).chain(memory.names(agent));
            let mut names = vec![identity.clone()];
            for name in heard.filter(|name| is_own(name)) {
                if !names.iter().any(|it| it == name) {
                    names.push(name.to_owned());
                }
            }
            let LimitNow {
                reading, window, ..
            } = limit;
            let has_others = known.heard.len() > 1;
            Limit {
                agent: agent.clone(),
                account: account.clone(),
                names,
                label: self.names.label(reading),
                account_label: has_others.then(|| label(account.as_ref(), &known)),
                length_ms: reading.length_ms.unwrap_or(USUAL_LENGTH_MS),
                is_in_front: reading.scope == LimitScope::Account && account.as_ref() == current,
                level: Level {
                    at: reading.at,
                    percent: window.percent,
                    resets: reading.resets,
                },
                estimate: live
                    .filter(|live| live.is_estimate && live.basis != BORROWED)
                    .map(|live| live.whole),
                estimate_down: down,
            }
        });
        Ok(to_judge.collect())
    }

    /// Of each account whose login ends, as whoever asks for limits said last. `None` while
    /// nothing is said of them.
    pub(crate) fn logins_to_judge(&self) -> StoreResult<Option<Vec<Login>>> {
        let Some(logins) = self.logins else {
            return Ok(None);
        };
        let known = self.keep.accounts(self.store, self.now)?;
        let logins = logins.iter().map(|end| Login {
            end: end.clone(),
            label: label(Some(&end.account), &known),
            renew: renew_sentence(end.renew),
        });
        Ok(Some(logins.collect()))
    }

    /// What the limits of the other accounts did in `time`.
    pub(crate) fn limits_elsewhere(
        &self,
        limit: &Limit,
        time: &Range<UtcMs>,
    ) -> StoreResult<Vec<Elsewhere>> {
        let Some(account) = &limit.account else {
            return Ok(vec![]); // nobody knows who the others are
        };
        let others = levels_elsewhere(self.store, &limit.agent, account, time)?;
        let others = others.into_iter().map(|other| Elsewhere {
            is_same: limit
                .names
                .iter()
                .any(|it| it == other.limit.window.as_str()),
            length_ms: other.length_ms,
            levels: other
                .levels
                .iter()
                .map(|level| Level {
                    at: level.at,
                    percent: level.percent,
                    resets: level.resets,
                })
                .collect(),
        });
        Ok(others.collect())
    }

    /// What was spent, as far as `wants` has a use for it at `hour`.
    pub(crate) fn spent_to_judge(&self, wants: &Wants, hour: u8) -> StoreResult<Spent> {
        let today = self.today();
        let from = if wants.needs_week() {
            today.0 - 6
        } else {
            today.0
        };
        let tomorrow = Some(Day(today.0 + 1));
        let mut spent = Spent::default();
        for (day, account, usage) in self.days(None, Dim::Account, Some(Day(from)), tomorrow)? {
            let cost = usd(usage.cost.all());
            let add = |sums: &mut Sums| {
                if day == today {
                    sums.today += cost;
                    sums.tokens += (usage.tokens.input.sum + usage.tokens.output.sum) as f64;
                } else {
                    sums.before += cost;
                }
            };
            add(&mut spent.all);
            if let Some(account) = account {
                add(spent.accounts.entry(AccountId::new(account)).or_default());
            }
        }
        if wants.summary_hour().is_some_and(|from| hour >= from) {
            let mut models = self.days(None, Dim::Model, Some(today), tomorrow)?;
            models.sort_by_key(|(_, _, usage)| std::cmp::Reverse(usage.cost.all()));
            spent.models = models.into_iter().filter_map(|(_, it, _)| it).collect();
        }
        if wants.has_budgets() {
            let known = self.keep.projects(self.store, None)?;
            let budgets = SetUp::read(self.store)?;
            let budgets = budgets.budgets(self.store, &known, self.zone, today)?;
            let budgets = budgets.into_iter().filter(|it| it.budget.on);
            spent.budgets = budgets
                .map(|it| Budget {
                    project: it.project.to_string(),
                    name: known
                        .name(it.project.as_str())
                        .unwrap_or_else(|| it.project.to_string()),
                    day_usd: it.budget.day_usd,
                    week_usd: it.budget.week_usd,
                    spent: Sums {
                        today: usd(it.today),
                        before: usd(it.week) - usd(it.today),
                        tokens: 0.0,
                    },
                })
                .collect();
        }
        Ok(spent)
    }
}
