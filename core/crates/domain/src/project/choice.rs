//! What the person said about two projects.

use serde::Serialize;
use serde_json::Value;

use crate::settings::fields::{Fields, there};
use crate::settings::{SettingName, SettingValue};
use crate::{Extras, Invalid, ProjectId, SettingChange, UtcMs};

/// Whether two projects are one, as a setting says it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectPair {
    pub project: ProjectId,
    /// What both are shown as, when they are one.
    pub other: ProjectId,
    /// One project, or two that stay two.
    pub one: bool,
    #[serde(flatten)]
    pub extras: Extras,
}

impl ProjectPair {
    pub fn name(&self) -> SettingName {
        SettingName::ProjectPair(self.project.clone(), self.other.clone())
    }
}

impl SettingValue for ProjectPair {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        let pair = Self {
            project: ProjectId::new(there("project", fields.text("project")?)?),
            other: ProjectId::new(there("other", fields.text("other")?)?),
            one: there("one", fields.flag("one")?)?,
            extras: fields.others(),
        };
        if pair.project == pair.other {
            return Err(Invalid {
                field: "other",
                problem: "is the same project",
            });
        }
        Ok(pair)
    }
}

/// The person's answer about two projects, to a suggestion or unasked. It wins
/// over anything Pacer works out, and holds for every folder of either project,
/// later ones too.
///
/// Kept as a setting, one for each pair: the latest word on a pair stands on
/// every machine, and taking it back removes the setting, so that Pacer's own
/// rule applies again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChoice {
    pub pair: ProjectPair,
    pub at: UtcMs,
}

impl ProjectChoice {
    /// `None` for another setting, and for a choice that was taken back or makes no sense.
    pub fn read(setting: &SettingChange) -> Option<Self> {
        let name = SettingName::read(&setting.key)?;
        let pair = ProjectPair::read(setting.value.as_ref()?).ok()?;
        (pair.name().key() == name.key()).then_some(Self {
            pair,
            at: setting.at,
        })
    }

    /// The later of two is heard first; two made at the same moment, always in
    /// the same order.
    pub(super) fn order(&self) -> impl Ord + '_ {
        (self.at, self.pair.one, &self.pair.project, &self.pair.other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WriterId;

    #[test]
    fn a_choice_is_a_setting_of_the_pair() {
        let (a, b) = (ProjectId::new("git:x/a"), ProjectId::new("git:x/b"));
        let pair = |project: &ProjectId, other: &ProjectId, one| ProjectPair {
            project: project.clone(),
            other: other.clone(),
            one,
            extras: Extras::default(),
        };
        let setting = |pair: &ProjectPair, is_said: bool| {
            let value = is_said.then(|| pair.value());
            let name = pair.name();
            name.change(value, UtcMs(1), WriterId::new("w1"))
        };
        let merged = pair(&b, &a, true);
        let said = setting(&merged, true);
        let choice = ProjectChoice::read(&said);
        assert_eq!(choice.map(|choice| choice.pair), Some(merged.clone()));

        let separate = setting(&pair(&a, &b, false), true);
        let undone = setting(&merged, false);
        assert_eq!(said.slot(), separate.slot());
        assert_eq!(said.slot(), undone.slot());
        assert_eq!(ProjectChoice::read(&undone), None);

        let another = setting(&pair(&a, &ProjectId::new("git:x/c"), true), true);
        assert_ne!(said.slot(), another.slot());
        // The value of one pair under the name of another.
        let mixed = SettingChange {
            key: another.key,
            ..said
        };
        assert_eq!(ProjectChoice::read(&mixed), None);
    }
}
