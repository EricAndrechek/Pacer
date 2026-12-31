use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fact::{FactKey, Invalid, moment, named, spelled};
use crate::{AccountId, Extras, UtcMs, WriterId};

/// Where a setting holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "ScopeFields", into = "ScopeFields")]
pub enum SettingScope {
    Everywhere,
    Machine(WriterId),
    Account(AccountId),
    /// One this version does not know. The change is kept and passed on, and
    /// answers no question of this version's.
    Other {
        word: String,
        of: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
struct ScopeFields {
    scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope_of: Option<String>,
}

impl From<ScopeFields> for SettingScope {
    fn from(ScopeFields { scope, scope_of }: ScopeFields) -> Self {
        match (scope.as_str(), scope_of) {
            ("everywhere", None) => Self::Everywhere,
            ("machine", Some(of)) => Self::Machine(WriterId::new(of)),
            ("account", Some(of)) => Self::Account(AccountId::new(of)),
            (_, of) => Self::Other { word: scope, of },
        }
    }
}

impl From<SettingScope> for ScopeFields {
    fn from(scope: SettingScope) -> Self {
        let (word, scope_of) = match scope {
            SettingScope::Everywhere => ("everywhere", None),
            SettingScope::Machine(writer) => ("machine", Some(writer.to_string())),
            SettingScope::Account(account) => ("account", Some(account.to_string())),
            SettingScope::Other { word, of } => {
                return Self {
                    scope: word,
                    scope_of: of,
                };
            }
        };
        Self {
            scope: word.to_owned(),
            scope_of,
        }
    }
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
        Self::slot_of(&self.key, &self.scope)
    }

    /// The same, for who looks for what was said of one.
    pub fn slot_of(key: &str, scope: &SettingScope) -> FactKey {
        let ScopeFields { scope, scope_of } = scope.clone().into();
        FactKey::join(&["setting", key, &scope, &scope_of.unwrap_or_default()])
    }

    pub fn check(&self) -> Result<(), Invalid> {
        named("setting", &self.key)?;
        let ScopeFields { scope, scope_of } = self.scope.clone().into();
        named("scope", &scope)?;
        scope_of.map_or(Ok(()), |of| named("scope_of", &of))?;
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
