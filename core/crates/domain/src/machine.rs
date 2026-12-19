use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind};
use crate::{Extras, ProviderId, UtcMs, WriterId};

/// What a store's machine was like from `at` on, and which file the store was in.
/// Written with the first facts of a store, and again only when something changed; the
/// last one is what it is now.
///
/// A store keeps its id when it is copied: in a container whose data is kept, every
/// start looks like another machine. What was written since is told apart by this fact
/// instead. It names no hardware, not even hashed.
///
/// The name is personal: people name a computer after themselves. It is for this
/// person's own screens and never leaves the machine by itself, in telemetry or
/// any other way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineObservation {
    /// `pacer`: no agent says any of this.
    pub provider: ProviderId,
    pub writer: WriterId,
    pub at: UtcMs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// With its major version: `macos 26`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    /// `mac`, `linux`, `wsl` or `container`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The version of the Pacer that wrote this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pacer: Option<String>,
    /// The time zone's name in the zone database: `Europe/London`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<StoreFile>,
    #[serde(flatten)]
    pub extras: Extras,
}

/// What tells the file of a store from a copy of it, and a move does not change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreFile {
    /// When the file was made. Not every file system says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<UtcMs>,
    /// Its number in the file system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inode: Option<u64>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl MachineObservation {
    /// Whether it says nothing that `last` did not.
    pub fn repeats(&self, last: &Self) -> bool {
        let last = Self {
            at: self.at,
            provider: self.provider.clone(),
            ..last.clone()
        };
        *self == last
    }
}

impl Kind for MachineObservation {
    fn key(&self) -> FactKey {
        FactKey::join(&["machine", self.writer.as_str()]).with(self.at.0)
    }

    fn check(&self) -> Result<(), Invalid> {
        Ok(())
    }
}
