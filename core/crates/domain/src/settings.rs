//! What people set up, as `core/docs/settings.md` has it: the names that settings have, and
//! the values. A value is read here and nowhere else, so that nobody stores one that the next
//! reader cannot use.

mod accounts;
mod alerts;
mod api;
mod collections;
mod desktop;
pub(crate) mod fields;
mod menubar;
mod name;
mod projects;
mod spare;

pub use accounts::AccountName;
pub use alerts::{
    AlertRule, DayCostAlert, DaySummary, EARLY_RESET_IS_ON, LimitAlert, Metric, Switched,
};
pub use api::ApiPort;
pub use collections::{Collection, CollectionFolders, is_in};
pub use desktop::DesktopFolders;
pub use menubar::{Chip, MenuBar, USED};
pub use name::{ONE_OF_EACH, SettingName, words};
pub use projects::{COLOR_SEED, ProjectBudget, ProjectColor};
pub use spare::{SpareFolders, at_home, is_inside};

use serde::Serialize;
use serde_json::Value;

use crate::Invalid;

/// The value of one kind of setting.
pub trait SettingValue: Sized + Serialize {
    /// Says which field is wrong. Fields that nobody here knows are none of them.
    fn read(value: &Value) -> Result<Self, Invalid>;

    fn value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
