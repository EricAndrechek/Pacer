//! What somebody wants to be told, and where.

use serde::Serialize;
use serde_json::Value;

use super::SettingValue;
use super::fields::{Fields, there};
use crate::{AccountId, Extras, Invalid};

/// Of a provider that resets limits before it is time, where nobody said anything.
pub const EARLY_RESET_IS_ON: bool = true;

/// At how many percent somebody is told that a limit fills.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LimitAlert {
    pub on: bool,
    /// Sorted, each once. None is as good as off.
    pub at: Vec<u8>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl LimitAlert {
    /// Where nobody said anything of the limit with this [identity](crate::LimitReading::identity).
    /// A plan has limits for this model and that beside those for everything, and being told
    /// of each would be too much to ask for nobody.
    pub fn unless_said(limit: &str) -> Self {
        let counts_everything = !limit.contains('|');
        Self {
            on: true,
            at: if counts_everything { vec![75] } else { vec![] },
            extras: Extras::default(),
        }
    }
}

impl SettingValue for LimitAlert {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        Ok(Self {
            on: fields.on()?,
            at: fields.percentages("at")?,
            extras: fields.others(),
        })
    }
}

/// What a rule of somebody's own counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    /// Dollars, today.
    DayCost,
    /// Dollars, today and on the six days before.
    WeekCost,
    /// Tokens that no cache had, in and out, today.
    DayTokens,
}

impl Metric {
    fn named(word: &str) -> Option<Self> {
        match word {
            "day_cost" => Some(Self::DayCost),
            "week_cost" => Some(Self::WeekCost),
            "day_tokens" => Some(Self::DayTokens),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AlertRule {
    pub name: String,
    pub on: bool,
    pub metric: Metric,
    pub above: f64,
    /// Of this account alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl SettingValue for AlertRule {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        let metric = there("metric", fields.text("metric")?)?;
        let account = fields.text("account")?;
        if account.as_ref().is_some_and(|id| !id.contains('/')) {
            return Err(Invalid {
                field: "account",
                problem: "does not say whose it is, as in anthropic/acme",
            });
        }
        Ok(Self {
            name: there("name", fields.text("name")?)?,
            on: fields.on()?,
            metric: Metric::named(&metric).ok_or(Invalid {
                field: "metric",
                problem: "is none of day_cost, week_cost and day_tokens",
            })?,
            above: there("above", fields.amount("above")?)?,
            account: account.map(AccountId::new),
            extras: fields.others(),
        })
    }
}

/// Told when a day has cost that much.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DayCostAlert {
    pub on: bool,
    pub usd: f64,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Default for DayCostAlert {
    fn default() -> Self {
        Self {
            on: false,
            usd: 50.0,
            extras: Extras::default(),
        }
    }
}

impl SettingValue for DayCostAlert {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        Ok(Self {
            on: fields.on()?,
            usd: there("usd", fields.amount("usd")?)?,
            extras: fields.others(),
        })
    }
}

/// An alert with nothing to say about it but whether it is on.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Switched {
    pub on: bool,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Switched {
    pub fn to(on: bool) -> Self {
        let extras = Extras::default();
        Self { on, extras }
    }
}

impl SettingValue for Switched {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        Ok(Self {
            on: fields.on()?,
            extras: fields.others(),
        })
    }
}

/// What a day came to, once it is mostly over.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DaySummary {
    pub on: bool,
    /// Of the day, 0 to 23, where the computer is.
    pub hour: u8,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Default for DaySummary {
    fn default() -> Self {
        Self {
            on: false,
            hour: 21,
            extras: Extras::default(),
        }
    }
}

impl SettingValue for DaySummary {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        let hour = there("hour", fields.whole("hour")?)?;
        let hour = u8::try_from(hour).ok().filter(|hour| *hour < 24);
        Ok(Self {
            on: fields.on()?,
            hour: hour.ok_or(Invalid {
                field: "hour",
                problem: "is not a number from 0 to 23",
            })?,
            extras: fields.others(),
        })
    }
}
