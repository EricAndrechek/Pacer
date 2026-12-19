//! Why the server of a provider says nothing of an account's limits.

use serde::Serialize;

use crate::Moment;

/// What is in the way. A session on this computer can still say how full the limits are, so
/// this is worth telling only once the last reading is an old one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Trouble {
    pub why: Why,
    /// When the server is asked again, where that is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_try_at: Option<Moment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Why {
    /// Somebody turned it off, or this Pacer cannot.
    Off,
    /// There is no login of the account here that Pacer can read and may ask with.
    NoLogin,
    /// The login ended. The next session renews it.
    LoginEnded,
    /// The server does not take the login any more.
    SignedOut,
    /// The server does not say it, as where an organization does not allow it.
    Refused,
    TooOften,
    /// Nobody was reached.
    NoNetwork,
    /// The answer has a form that this version does not know.
    NotUnderstood,
}

impl From<Why> for Trouble {
    fn from(why: Why) -> Self {
        Self {
            why,
            next_try_at: None,
        }
    }
}
