//! What somebody said of one account.

use serde::Serialize;
use serde_json::Value;

use super::SettingValue;
use super::fields::{Fields, there};
use crate::{Extras, Invalid};

/// What the person calls it, whatever its provider does.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AccountName {
    pub name: String,
    #[serde(flatten)]
    pub extras: Extras,
}

impl SettingValue for AccountName {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        Ok(Self {
            name: there("name", fields.text("name")?)?.trim().to_owned(),
            extras: fields.others(),
        })
    }
}
