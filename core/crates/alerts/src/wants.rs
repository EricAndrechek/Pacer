//! What somebody wants to be told (`core/docs/settings.md`, "Alerts").

use std::collections::BTreeMap;

use pacer_domain::settings::{
    AlertRule, DayCostAlert, DaySummary, LimitAlert, Metric, SettingName, SettingValue, Switched,
};
use pacer_domain::{AccountId, ProviderId, SettingChange, UtcMs};

use crate::{Limit, Memory};

#[derive(Debug, Default)]
pub struct Wants {
    on: bool,
    limits: BTreeMap<(ProviderId, String), Said<LimitAlert>>,
    mutes: BTreeMap<(ProviderId, Option<AccountId>, String), Said<UtcMs>>,
    has_budgets: bool,
    pub(crate) rules: BTreeMap<String, AlertRule>,
    pub(crate) day_cost: DayCostAlert,
    pub(crate) reset: bool,
    pub(crate) early_reset: bool,
    pub(crate) login: bool,
    pub(crate) day_summary: DaySummary,
    pub(crate) estimates: bool,
}

/// What was said last, which can be that it is taken back.
#[derive(Debug)]
struct Said<T> {
    at: UtcMs,
    value: Option<T>,
}

impl<T: SettingValue> Said<T> {
    /// `None` when nobody here can use the value: that counts as if nothing was said.
    fn read(change: &SettingChange) -> Option<Self> {
        let value = change.value.as_ref().map(T::read).transpose().ok()?;
        let at = change.at;
        Some(Self { at, value })
    }
}

/// What holds for a limit with several names: what was said of the one it is shown by, or
/// else what was said last of any other, as it is with projects.
fn of<'a, T: 'a>(limit: &Limit, said: impl Fn(&str) -> Option<&'a Said<T>>) -> Option<&'a T> {
    let (shown, others) = limit.names.split_first()?;
    let others = || {
        let said = others.iter().filter_map(|name| said(name));
        said.max_by_key(|said| said.at)
    };
    said(shown).or_else(others)?.value.as_ref()
}

impl Wants {
    /// Of all settings that hold on this computer.
    pub fn read(settings: impl IntoIterator<Item = (SettingName, SettingChange)>) -> Self {
        let mut wants = Self::default();
        let mut said = BTreeMap::new();
        for (name, change) in settings {
            match name {
                SettingName::AlertLimit { agent, limit } => {
                    let said = Said::read(&change);
                    wants.limits.extend(said.map(|said| ((agent, limit), said)));
                }
                SettingName::AlertsMutedUntil {
                    agent,
                    account,
                    limit,
                } => {
                    let said = Said::read(&change);
                    let key = (agent, account, limit);
                    wants.mutes.extend(said.map(|said| (key, said)));
                }
                SettingName::AlertRule(id) => {
                    let rule = Said::read(&change).and_then(|said| said.value);
                    let rule = rule.filter(|rule: &AlertRule| rule.on);
                    wants.rules.extend(rule.map(|rule| (id, rule)));
                }
                SettingName::ProjectBudget(_) => wants.has_budgets |= change.value.is_some(),
                name => drop(said.insert(name, change.value)),
            }
        }
        let holds = |name: SettingName| {
            let value = said.get(&name).and_then(Option::as_ref);
            name.holding(value).unwrap_or_default()
        };
        let is_on = |name| Switched::read(&holds(name)).is_ok_and(|it| it.on);
        wants.on = holds(SettingName::AlertsOn) == true;
        wants.day_cost = DayCostAlert::read(&holds(SettingName::AlertDayCost)).unwrap_or_default();
        wants.day_summary =
            DaySummary::read(&holds(SettingName::AlertDaySummary)).unwrap_or_default();
        wants.reset = is_on(SettingName::AlertReset);
        wants.early_reset = is_on(SettingName::AlertEarlyReset);
        wants.login = is_on(SettingName::AlertLogin);
        wants.estimates = is_on(SettingName::AlertEstimates);
        wants
    }

    /// Whether the thresholds of limits are judged on live estimates too.
    pub fn estimates(&self) -> bool {
        self.on && self.estimates
    }

    /// Whether this computer says anything.
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// The identities by which somebody said something of a limit of `agent`.
    pub fn names<'a>(&'a self, agent: &'a ProviderId) -> impl Iterator<Item = &'a str> {
        let limits = self.limits.keys().map(|(of, name)| (of, name));
        let mutes = self.mutes.keys().map(|(of, _, name)| (of, name));
        let all = limits.chain(mutes).filter(move |(of, _)| *of == agent);
        all.map(|(_, name)| name.as_str())
    }

    /// Whether somebody wants to be told when a project has used up its budget.
    pub fn has_budgets(&self) -> bool {
        self.has_budgets
    }

    /// Whether what was spent has to be counted for any of it, at this `hour` of the day.
    pub fn needs_spent(&self, hour: u8, memory: &Memory) -> bool {
        let wants_sums = self.day_cost.on || self.has_budgets || !self.rules.is_empty();
        wants_sums || self.is_summary_due(hour) && !memory.has_summed_up()
    }

    /// The same for what the six days before today cost.
    pub fn needs_week(&self) -> bool {
        let is_weekly = |rule: &AlertRule| rule.metric == Metric::WeekCost;
        self.rules.values().any(is_weekly)
    }

    /// From which hour on a day is summed up, if it is to be.
    pub fn summary_hour(&self) -> Option<u8> {
        self.day_summary.on.then_some(self.day_summary.hour)
    }

    pub(crate) fn is_summary_due(&self, hour: u8) -> bool {
        self.summary_hour().is_some_and(|from| hour >= from)
    }

    pub(crate) fn limit(&self, limit: &Limit) -> LimitAlert {
        let key = |name: &str| (limit.agent.clone(), name.to_owned());
        let said = of(limit, |name| self.limits.get(&key(name)));
        let shown = limit.names.first().map_or("", String::as_str);
        said.cloned()
            .unwrap_or_else(|| LimitAlert::unless_said(shown))
    }

    pub(crate) fn is_muted(&self, limit: &Limit, now: UtcMs) -> bool {
        let key = |name: &str| (limit.agent.clone(), limit.account.clone(), name.to_owned());
        of(limit, |name| self.mutes.get(&key(name))).is_some_and(|until| *until > now)
    }

    /// Every setting that keeps `limit` quiet, or would if another did not.
    pub(crate) fn mutes(&self, limit: &Limit, now: UtcMs) -> Vec<SettingName> {
        let names = limit.names.iter().map(|name| {
            let (agent, account) = (limit.agent.clone(), limit.account.clone());
            (agent, account, name.clone())
        });
        let is_open = |said: &Said<UtcMs>| said.value.is_some_and(|until| until > now);
        let muted = names.filter(|key| self.mutes.get(key).is_some_and(is_open));
        let muted = muted.map(|(agent, account, limit)| SettingName::AlertsMutedUntil {
            agent,
            account,
            limit,
        });
        muted.collect()
    }
}
