use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind};
use crate::{Extras, ProviderId, UtcMs, WriterId};

/// What a store's machine was like from `at` on. Written again only when
/// something changed; the last one is what it is now.
///
/// The name is personal: people name a computer after themselves. It is for this
/// person's own screens and never leaves the machine by itself, in telemetry or
/// any other way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// The time zone's name in the zone database: `Europe/London`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Kind for MachineObservation {
    fn key(&self) -> FactKey {
        FactKey::join(&["machine", self.writer.as_str()]).with(self.at.0)
    }

    fn check(&self) -> Result<(), Invalid> {
        Ok(())
    }
}
