//! What somebody said of one project.

use serde::Serialize;
use serde_json::{Value, json};

use super::SettingValue;
use super::fields::{Fields, there};
use crate::{Extras, Invalid};

/// What a project is drawn in. One of the two is there.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectColor {
    /// `#2f80ed`: what somebody chose, which counts before everything else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hex: Option<String>,
    /// What the Mac app up to 0.9 made up the colour of, in [`SEED_DIGITS`]. Nobody says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

/// A number of 64 bits, in hexadecimal and with every zero: no JSON number has room for it.
const SEED_DIGITS: usize = 16;

/// Its field, for who has a value and not what it says.
pub const COLOR_SEED: &str = "seed";

impl SettingValue for ProjectColor {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        let hex = fields.color("hex")?;
        let seed = fields.text(COLOR_SEED)?;
        let is_digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        let is_seed = |seed: &String| seed.len() == SEED_DIGITS && seed.bytes().all(is_digit);
        if !seed.as_ref().is_none_or(is_seed) {
            return Err(Invalid {
                field: COLOR_SEED,
                problem: "is not 16 hexadecimal digits such as 0123456789abcdef",
            });
        }
        if seed.is_none() {
            there("hex", hex.as_ref())?;
        }
        Ok(Self {
            hex,
            seed,
            extras: fields.others(),
        })
    }
}

impl ProjectColor {
    /// `value` with the seed that was there before, if there is none in it. Whoever sets a
    /// colour or takes it back knows of no seed, and without it the project would not go back
    /// to the colour that it had.
    pub fn keeping_seed(value: Option<Value>, before: Option<&Value>) -> Option<Value> {
        let seed = before.and_then(|before| Self::read(before).ok()?.seed);
        let Some(seed) = seed else {
            return value;
        };
        let mut value = value.unwrap_or_else(|| json!({}));
        if let Some(fields) = value.as_object_mut() {
            fields.entry(COLOR_SEED).or_insert_with(|| seed.into());
        }
        Some(value)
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
