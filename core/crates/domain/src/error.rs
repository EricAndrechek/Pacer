use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, named};
use crate::open::open_enum;
use crate::{Extras, ModelId, ProviderId, SessionId, UtcMs, WindowId, WriterId};

open_enum! {
    ErrorKind {
        /// The account has used a limit up.
        LimitReached = "limit_reached",
        /// Too many requests at once; trying again soon works.
        TooFast = "too_fast",
        Overloaded = "overloaded",
        /// The login was refused.
        Login = "login",
        Failed = "failed",
    }
}

/// A request the provider refused or failed. Its message is not kept: it can
/// hold anything, and the kind and status are what Pacer uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderError {
    pub provider: ProviderId,
    pub writer: WriterId,
    pub at: UtcMs,
    #[serde(rename = "error")]
    pub kind: ErrorKind,
    /// The HTTP status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelId>,
    /// The limit that was reached, when the provider named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowId>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Kind for ProviderError {
    fn key(&self) -> FactKey {
        // A request that is tried again fails again under the same id.
        let session = self.session.as_ref().map_or("", SessionId::as_str);
        let request = self.request.as_deref().unwrap_or_default();
        let at = self.at.0.to_string();
        FactKey::join(&[
            "error",
            self.provider.as_str(),
            self.writer.as_str(),
            session,
            request,
            &at,
        ])
    }

    fn check(&self) -> Result<(), Invalid> {
        named("error", self.kind.as_str())
    }
}
