//! What the tests here share: one account with some limits, and somebody who tells what they
//! are told.

use std::ops::Range;

use pacer_domain::settings::SettingName;
use pacer_domain::{AccountId, Day, ProviderId, UtcMs, WriterId};
use serde_json::{Value, json};

use crate::{
    DAY_MS, Elsewhere, Facts, HOUR_MS, Level, Limit, Login, MINUTE_MS, Memory, Say, Spent, Wants,
    judge,
};

/// Noon UTC on 18 December 2026.
pub const NOON: UtcMs = UtcMs(1_797_595_200_000);
pub const WEEK_MS: i64 = 7 * DAY_MS;

pub fn minutes(count: i64) -> UtcMs {
    UtcMs(NOON.0 + count * MINUTE_MS)
}

pub fn agent() -> ProviderId {
    ProviderId::new("agent-a")
}

pub fn account(name: &str) -> AccountId {
    AccountId::in_realm("acme", name)
}

/// The week that counts everything, of the account in use.
pub fn week(level: Level) -> Limit {
    Limit {
        agent: agent(),
        account: Some(account("one")),
        names: vec!["week".into()],
        label: "7-day".into(),
        account_label: None,
        length_ms: WEEK_MS,
        is_in_front: true,
        level,
        estimate: None,
        estimate_down: false,
    }
}

pub fn hours(level: Level) -> Limit {
    Limit {
        names: vec!["hours".into()],
        label: "5-hour".into(),
        length_ms: 5 * HOUR_MS,
        ..week(level)
    }
}

/// So many minutes from noon.
pub fn level(minute: i64, percent: f64, resets: Option<UtcMs>) -> Level {
    Level {
        at: minutes(minute),
        percent,
        resets,
    }
}

/// Settings, with what they say. `null` takes back.
pub fn wants(settings: &[(SettingName, Value)]) -> Wants {
    let on = (SettingName::AlertsOn, json!(true));
    let settings = settings.iter().cloned().chain([on]).enumerate();
    Wants::read(settings.map(|(nth, (name, value))| {
        let value = Some(value).filter(|value| !value.is_null());
        let change = name.change(value, UtcMs(nth as i64), WriterId::new("w1"));
        (name, change)
    }))
}

pub fn at_percent(limit: &str, at: &[u8]) -> (SettingName, Value) {
    let limit = limit.to_owned();
    let agent = agent();
    let name = SettingName::AlertLimit { agent, limit };
    (name, json!({ "on": true, "at": at }))
}

/// A computer that is told of limits and costs, one after the other.
pub struct Told {
    pub memory: Memory,
    pub wants: Wants,
    pub others: Vec<Elsewhere>,
    pub today: Day,
    pub hour: u8,
}

impl Told {
    pub fn with(settings: &[(SettingName, Value)]) -> Self {
        Self {
            memory: Memory::default(),
            wants: wants(settings),
            others: vec![],
            today: Day(20_805),
            hour: 12,
        }
    }

    /// As after the program was started again.
    pub fn restart(&mut self) {
        self.memory = Memory::read(&self.memory.bytes());
    }

    pub fn judge(&mut self, now: UtcMs, limits: &[Limit], spent: Option<&Spent>) -> Say {
        let others = &self.others;
        let elsewhere = |_: &Limit, time: Range<UtcMs>| {
            let its = others.iter().cloned().map(|mut it| {
                it.levels.retain(|level| time.contains(&level.at));
                it
            });
            its.collect()
        };
        let facts = Facts {
            now,
            today: self.today,
            hour: self.hour,
            limits,
            spent,
            elsewhere: &elsewhere,
            logins: None,
        };
        judge(&facts, &self.wants, &mut self.memory)
    }

    /// What is said when the logins are as they are at `now`.
    pub fn logins(&mut self, now: UtcMs, logins: &[Login]) -> Say {
        let facts = Facts {
            now,
            today: self.today,
            hour: self.hour,
            limits: &[],
            spent: None,
            elsewhere: &|_, _| vec![],
            logins: Some(logins),
        };
        judge(&facts, &self.wants, &mut self.memory)
    }

    /// What is said of one limit as soon as it is read.
    pub fn hears(&mut self, limit: &Limit) -> Vec<String> {
        let say = self.judge(limit.level.at, std::slice::from_ref(limit), None);
        say.post.into_iter().map(|notice| notice.body).collect()
    }

    pub fn spends(&mut self, spent: &Spent) -> Vec<String> {
        let say = self.judge(NOON, &[], Some(spent));
        let said = say.post.into_iter();
        said.map(|notice| format!("{}: {}", notice.title, notice.body))
            .collect()
    }
}
