//! Whether there was something in what agents wrote that this Pacer does not know.

use serde::Serialize;

use crate::Moment;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Understood {
    /// Not that all of it was read: something new can be waiting.
    pub all_understood: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_understood: Vec<NotUnderstood>,
}

/// More was used than is counted, as an agent says it in a way of its own.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotUnderstood {
    pub agent: String,
    pub lines: u64,
    /// When the first and the last of them were written, to the quarter of an hour.
    pub since: Moment,
    pub until: Moment,
    /// The versions of the agent that wrote them, if they say.
    pub clients: Vec<String>,
    /// Of requests that are counted, the numbers that are not. Empty for whole lines.
    pub numbers: Vec<String>,
    /// Nearly every line since then is one of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nothing_since: Option<Moment>,
    /// Nothing of it can be read again, so a newer Pacer cannot read it either: the agent
    /// deleted it since, or told it once.
    pub deleted: bool,
}

impl From<Vec<NotUnderstood>> for Understood {
    fn from(not_understood: Vec<NotUnderstood>) -> Self {
        Self {
            all_understood: not_understood.is_empty(),
            not_understood,
        }
    }
}

impl Default for Understood {
    fn default() -> Self {
        vec![].into()
    }
}
