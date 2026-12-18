use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fact::{FactKey, Invalid, moment, named, spelled};
use crate::{AccountId, Extras, UtcMs, WriterId};

/// Where a setting holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "scope", content = "scope_of", rename_all = "snake_case")]
pub enum SettingScope {
    Everywhere,
    Machine(WriterId),
    Account(AccountId),
}

/// A setting someone changed. The latest change wins, on every machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingChange {
    #[serde(rename = "name")]
    pub key: String,
    #[serde(flatten)]
    pub scope: SettingScope,
    /// `None` removes it: the default applies again. The removal is a change like
    /// any other, or an older value from another machine would bring it back.
    pub value: Option<Value>,
    pub at: UtcMs,
    pub writer: WriterId,
    #[serde(flatten)]
    pub extras: Extras,
}

impl SettingChange {
    /// The setting that was changed, the same for every change of it.
    pub fn slot(&self) -> FactKey {
        let (scope, of) = match &self.scope {
            SettingScope::Everywhere => ("everywhere", ""),
            SettingScope::Machine(writer) => ("machine", writer.as_str()),
            SettingScope::Account(account) => ("account", account.as_str()),
        };
        FactKey::join(&["setting", &self.key, scope, of])
    }

    pub fn check(&self) -> Result<(), Invalid> {
        named("setting", &self.key)?;
        named("writer", self.writer.as_str())?;
        moment("at", self.at)
    }

    /// The change that stands, of two to the same setting.
    #[must_use]
    pub fn merge(self, other: Self) -> Self {
        let later = (self.at, &self.writer).cmp(&(other.at, &other.writer));
        if later
            .then_with(|| spelled(&self).cmp(&spelled(&other)))
            .is_ge()
        {
            self
        } else {
            other
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_change_wins_and_a_removal_is_a_change() {
        let change = |at, value: Option<u64>| SettingChange {
            key: "gate.safe_percent".into(),
            scope: SettingScope::Everywhere,
            value: value.map(Value::from),
            at: UtcMs(at),
            writer: WriterId::new("w1"),
            extras: Extras::default(),
        };
        assert_eq!(change(1, Some(90)).merge(change(2, None)), change(2, None));
        assert_eq!(change(2, None).merge(change(1, Some(90))), change(2, None));
    }
}
