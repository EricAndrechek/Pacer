//! `/`: who is answering. What a command asks before it trusts a daemon.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::SCHEMA_VERSION;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    pub name: Cow<'static, str>,
    pub version: Cow<'static, str>,
    pub schema_version: u32,
    /// The store it keeps, to tell it from a daemon with another data folder.
    pub store: String,
    /// Sources of which everything is in the store and that are watched, so that it
    /// stays so, as `claude-code/transcripts`. A command need not look at these.
    pub up_to_date: Vec<String>,
    /// Folders nobody has looked at yet, whose projects go by their paths until then.
    pub folders_left: usize,
    pub endpoints: Vec<Cow<'static, str>>,
}

impl About {
    pub const NAME: &'static str = "Pacer";

    pub fn new(version: &'static str, store: String, endpoints: &[&'static str]) -> Self {
        Self {
            name: Self::NAME.into(),
            version: version.into(),
            schema_version: SCHEMA_VERSION,
            store,
            up_to_date: vec![],
            folders_left: 0,
            endpoints: endpoints.iter().map(|path| Cow::from(*path)).collect(),
        }
    }
}
