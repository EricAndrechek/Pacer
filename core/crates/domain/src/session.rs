use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, in_order, named};
use crate::open::open_enum;
use crate::{Extras, ProviderId, SessionId, UtcMs, WriterId};

open_enum! {
    SessionEventKind {
        Started = "started",
        Named = "named",
        /// The session moved to another folder.
        Folder = "folder",
        Ended = "ended",
    }
}

/// Something that happened to a session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEvent {
    pub provider: ProviderId,
    pub writer: WriterId,
    /// See [`crate::Request::other_writers`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_writers: Vec<WriterId>,
    pub at: UtcMs,
    pub session: SessionId,
    pub event: SessionEventKind,
    /// The new name; `None` in a `named` event means the name was removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Kind for SessionEvent {
    fn key(&self) -> FactKey {
        let at = self.at.0.to_string();
        FactKey::join(&[
            "session",
            self.provider.as_str(),
            self.session.as_str(),
            self.event.as_str(),
            &at,
        ])
    }

    fn writers(&mut self) -> Option<(&mut WriterId, &mut Vec<WriterId>)> {
        Some((&mut self.writer, &mut self.other_writers))
    }

    fn check(&self) -> Result<(), Invalid> {
        in_order(&self.writer, &self.other_writers)?;
        named("session", self.session.as_str())?;
        named("event", self.event.as_str())
    }
}
