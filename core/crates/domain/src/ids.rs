use std::fmt;

use serde::{Deserialize, Serialize};

/// An id is an opaque string with its own type, so a session can never be
/// passed where a model is meant. None of them is parsed for meaning.
macro_rules! ids {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    )+};
}

ids! {
    /// The agent that did the work, such as `claude-code`: lowercase letters,
    /// digits and dashes.
    ProviderId;
    /// The store that wrote a fact: a random id made with the store, never a
    /// hardware id. This is the "machine" of a fact.
    WriterId;
    /// Who pays: `<realm>/<id>`, the realm being the company that bills.
    AccountId;
    SessionId;
    /// One prompt and everything the agent did for it.
    TurnId;
    ModelId;
    /// One limit of an account, named by its provider. Never interpreted: what
    /// the limit is like is in the reading's other fields.
    WindowId;
    /// How a fact reached Pacer, such as `transcript` or `statusline`.
    SourceId;
    /// Which of a machine's logins; a machine's ordinary login has none.
    LoginId;
    /// Worked out from what was observed about a folder; never stored in a fact.
    ProjectId;
    /// What an amount counts: `usd`, `credits`, `requests`, `prompts`…
    Unit;
}

impl AccountId {
    pub fn in_realm(realm: &str, id: &str) -> Self {
        Self(format!("{realm}/{id}"))
    }

    /// Who bills this account. The whole id when it names no realm.
    pub fn realm(&self) -> &str {
        self.0
            .split_once('/')
            .map_or(self.0.as_str(), |(realm, _)| realm)
    }
}

impl Unit {
    pub fn usd() -> Self {
        Self::new("usd")
    }
}
