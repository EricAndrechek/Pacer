//! What somebody wants to be told. The app had some of it in its preferences and some as
//! rows; here each limit has one setting and each rule of somebody's own another.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::UtcMs;
use pacer_domain::settings::{DayCostAlert, DaySummary, SettingName};
use pacer_source_claude::mac::{self, Limit};
use pacer_source_claude::provider;
use serde_json::{Value, json};

use super::{Left, NO_TIME, Wish, Wishes};
use crate::error::Result;
use crate::old::{ALERTS, OldStore, filled, int, real, time};
use crate::preferences::{
    DAY_COST, DAY_COST_ABOVE, DAY_SUMMARY, DAY_SUMMARY_HOUR, EARLY_RESET, Preferences, RESET,
};

/// Whether the app says any alert at all is not taken over: until it is gone it still says
/// them itself.
pub fn alerts(old: &OldStore, wishes: &mut Wishes) -> Result<()> {
    if let Some(preferences) = &old.preferences {
        of_preferences(preferences, wishes);
    }
    let mut limits: BTreeMap<String, Percentages> = BTreeMap::new();
    for rule in rules(old)? {
        if rule.metric == "rate_limit_pct" {
            let limit = rule.about.as_deref().and_then(Limit::of_alert);
            // The app goes by its preferences for a limit that counts everything.
            let limit = limit.filter(|it| it.model_name.is_some() || it.surface.is_some());
            let limit = limit.and_then(|limit| limit.identity());
            let at = rule.above.map(|at| at.round() as i64);
            let at = at.filter(|at| (1..=99).contains(at));
            // Here a limit has one setting for every account, and somebody who wanted to hear
            // of one account did not ask to hear of all.
            match (limit, at, &rule.account) {
                (Some(limit), Some(at), None) => {
                    let of = limits.entry(limit).or_default();
                    of.said_at = of.said_at.max(rule.said_at);
                    of.all.insert(at);
                    if rule.on {
                        of.on.insert(at);
                    }
                }
                (_, _, Some(_)) => wishes.leave(Left::OfOneAccount),
                _ => wishes.leave(Left::Unreadable),
            }
            continue;
        }
        match rule.value() {
            Some((name, value)) => wishes.add(Wish::new(name, value, rule.said_at)),
            None => wishes.leave(Left::Unreadable),
        }
    }
    for (limit, percentages) in limits {
        wishes.add(limit_alert(limit, &percentages));
    }
    Ok(())
}

/// Every one that somebody had for a limit, and those of them that were not switched off.
struct Percentages {
    all: BTreeSet<i64>,
    on: BTreeSet<i64>,
    said_at: UtcMs,
}

impl Default for Percentages {
    fn default() -> Self {
        Self {
            all: BTreeSet::new(),
            on: BTreeSet::new(),
            said_at: NO_TIME,
        }
    }
}

fn limit_alert(limit: String, said: &Percentages) -> Wish {
    let name = SettingName::AlertLimit {
        agent: provider(),
        limit,
    };
    let is_on = !said.on.is_empty();
    let at = if is_on { &said.on } else { &said.all };
    Wish::new(name, json!({"at": at, "on": is_on}), said.said_at)
}

fn of_preferences(said: &Preferences, wishes: &mut Wishes) {
    for (name, window) in mac::ALERTS_OF_WINDOWS {
        let limit = Limit::of_window(window).identity();
        if let (Some(at), Some(limit)) = (said.text(name), limit) {
            let at: BTreeSet<i64> = at
                .split(',')
                .filter_map(|one| one.trim().parse().ok())
                .filter(|one| (1..=99).contains(one))
                .collect();
            let said = Percentages {
                on: at.clone(),
                all: at,
                said_at: NO_TIME,
            };
            wishes.add(limit_alert(limit, &said));
        }
    }
    // Of two that belong together, the app has the same for the one that was never changed as
    // this core has.
    let cost = (said.flag(DAY_COST), said.number(DAY_COST_ABOVE));
    if cost != (None, None) {
        let usual = DayCostAlert::default();
        let value = json!({"on": cost.0.unwrap_or(usual.on), "usd": cost.1.unwrap_or(usual.usd)});
        wishes.add(Wish::new(SettingName::AlertDayCost, value, NO_TIME));
    }
    let summary = (said.flag(DAY_SUMMARY), said.number(DAY_SUMMARY_HOUR));
    if summary != (None, None) {
        let usual = DaySummary::default();
        let hour = summary.1.unwrap_or(usual.hour.into()) as i64;
        let value = json!({"on": summary.0.unwrap_or(usual.on), "hour": hour});
        wishes.add(Wish::new(SettingName::AlertDaySummary, value, NO_TIME));
    }
    for (name, setting) in [
        (RESET, SettingName::AlertReset),
        (EARLY_RESET, SettingName::AlertEarlyReset),
    ] {
        if let Some(on) = said.flag(name) {
            wishes.add(Wish::new(setting, json!({"on": on}), NO_TIME));
        }
    }
}

struct Rule {
    id: Option<String>,
    name: Option<String>,
    metric: String,
    above: Option<f64>,
    on: bool,
    /// The limit it is about.
    about: Option<String>,
    account: Option<String>,
    said_at: UtcMs,
}

impl Rule {
    /// One of cost or tokens.
    fn value(&self) -> Option<(SettingName, Value)> {
        let (metric, usual_name) = match self.metric.as_str() {
            "today_cost" => ("day_cost", "Today's cost"),
            "weekly_cost" => ("week_cost", "Cost of 7 days"),
            "today_tokens" => ("day_tokens", "Today's uncached tokens"),
            _ => return None,
        };
        let name = self.name.as_deref().unwrap_or(usual_name);
        let mut value = json!({
            "name": name, "on": self.on, "metric": metric, "above": self.above?,
        });
        if let Some(account) = &self.account {
            value["account"] = mac::account(account)?.as_str().into();
        }
        Some((SettingName::AlertRule(self.id.clone()?), value))
    }
}

fn rules(old: &OldStore) -> Result<Vec<Rule>> {
    let columns = [
        "ZID",
        "ZNAME",
        "ZMETRIC",
        "ZTHRESHOLDVALUE",
        "ZENABLED",
        "ZSCOPEDWINDOW",
        "ZACCOUNTID",
        "ZCREATEDAT",
    ];
    old.rows(&ALERTS, &columns, |row| {
        Ok(Rule {
            id: filled(row, 0)?,
            name: filled(row, 1)?.filter(|name| !name.trim().is_empty()),
            metric: filled(row, 2)?.unwrap_or_default(),
            above: real(row, 3)?,
            on: int(row, 4)? != Some(0),
            about: filled(row, 5)?,
            account: filled(row, 6)?,
            said_at: time(row, 7)?.unwrap_or(NO_TIME),
        })
    })
}
