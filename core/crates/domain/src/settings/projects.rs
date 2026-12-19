//! What somebody said of one project.

use serde::Serialize;
use serde_json::Value;

use super::SettingValue;
use super::fields::{Fields, there};
use crate::{Extras, Invalid};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectColor {
    /// `#2f80ed`.
    pub hex: String,
    #[serde(flatten)]
    pub extras: Extras,
}

impl SettingValue for ProjectColor {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        Ok(Self {
            hex: there("hex", fields.color("hex")?)?,
            extras: fields.others(),
        })
    }
}

/// Dollars that a project may cost.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectBudget {
    pub on: bool,
    /// On one day of the calendar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub day_usd: Option<f64>,
    /// Today and on the six days before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub week_usd: Option<f64>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl SettingValue for ProjectBudget {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        let budget = Self {
            on: fields.on()?,
            day_usd: fields.amount("day_usd")?,
            week_usd: fields.amount("week_usd")?,
            extras: fields.others(),
        };
        if budget.day_usd.or(budget.week_usd).is_none() {
            return Err(Invalid {
                field: "the budget",
                problem: "has neither day_usd nor week_usd",
            });
        }
        Ok(budget)
    }
}
