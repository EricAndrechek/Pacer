//! What the person said about two projects.

use serde::{Deserialize, Serialize};

use crate::fact::FactKey;
use crate::{Extras, ProjectId, SettingChange, SettingScope, UtcMs, WriterId};

const KEY: &str = "project.pair";

/// The person's answer about two projects, to a suggestion or unasked. It wins
/// over anything Pacer works out, and holds for every folder of either project,
/// later ones too.
///
/// Kept as a setting, one for each pair: the latest word on a pair stands on
/// every machine, and taking it back removes the setting, so that Pacer's own
/// rule applies again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChoice {
    pub project: ProjectId,
    /// What both are shown as, when they are one.
    pub other: ProjectId,
    /// One project, or two that stay two.
    pub one: bool,
    pub at: UtcMs,
}

#[derive(Serialize, Deserialize)]
struct Value {
    project: ProjectId,
    other: ProjectId,
    one: bool,
}

impl ProjectChoice {
    pub fn setting(&self, writer: WriterId) -> SettingChange {
        let value = Value {
            project: self.project.clone(),
            other: self.other.clone(),
            one: self.one,
        };
        SettingChange {
            value: serde_json::to_value(value).ok(),
            ..Self::taken_back(&self.project, &self.other, self.at, writer)
        }
    }

    /// Removes what was said about two projects, whichever of them came first.
    pub fn taken_back(a: &ProjectId, b: &ProjectId, at: UtcMs, writer: WriterId) -> SettingChange {
        let pair = FactKey::join(&[KEY, a.min(b).as_str(), a.max(b).as_str()]);
        SettingChange {
            key: pair.as_str().to_owned(),
            scope: SettingScope::Everywhere,
            value: None,
            at,
            writer,
            extras: Extras::default(),
        }
    }

    /// `None` for another setting, and for a choice that was taken back.
    pub fn read(setting: &SettingChange) -> Option<Self> {
        setting.key.strip_prefix(KEY)?.strip_prefix('/')?;
        let value: Value = serde_json::from_value(setting.value.clone()?).ok()?;
        Some(Self {
            project: value.project,
            other: value.other,
            one: value.one,
            at: setting.at,
        })
    }

    /// The later of two is heard first; two made at the same moment, always in
    /// the same order.
    pub(super) fn order(&self) -> impl Ord + '_ {
        (self.at, self.one, &self.project, &self.other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_a_setting_of_the_pair() {
        let (a, b) = (ProjectId::new("git:x/a"), ProjectId::new("git:x/b"));
        let writer = WriterId::new("w1");
        let choice = |project: &ProjectId, other: &ProjectId, one| ProjectChoice {
            project: project.clone(),
            other: other.clone(),
            one,
            at: UtcMs(1),
        };
        let merged = choice(&b, &a, true);
        let setting = merged.setting(writer.clone());
        assert_eq!(ProjectChoice::read(&setting), Some(merged));

        let separate = choice(&a, &b, false).setting(writer.clone());
        let undone = ProjectChoice::taken_back(&a, &b, UtcMs(2), writer.clone());
        assert_eq!(setting.slot(), separate.slot());
        assert_eq!(setting.slot(), undone.slot());
        assert_eq!(ProjectChoice::read(&undone), None);

        let another = choice(&a, &ProjectId::new("git:x/c"), true).setting(writer);
        assert_ne!(setting.slot(), another.slot());
    }
}
