use std::fmt;
use std::sync::Arc;

use serde::de::{Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// An id is an opaque string with its own type, so a session can never be
/// passed where a model is meant. None of them is parsed for meaning.
///
/// Its text is shared by every copy of it: a fact has some ten of them, facts are copied
/// wherever they are read and kept, and a copy of each id used to be an allocation of its own
/// (a third of all the daemon made, `core/docs/cost.md`).
macro_rules! ids {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(Arc<str>);

        impl $name {
            pub fn new(id: impl AsRef<str>) -> Self {
                Self(Arc::from(id.as_ref()))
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

        // As the text alone, which is what a record has.
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
                to.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
                from.deserialize_str(Text).map(Self)
            }
        }
    )+};
}

/// Reads a text into the one allocation an id keeps.
struct Text;

impl Visitor<'_> for Text {
    type Value = Arc<str>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E>(self, text: &str) -> Result<Arc<str>, E> {
        Ok(Arc::from(text))
    }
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
        Self::new(format!("{realm}/{id}"))
    }

    /// Who bills this account. The whole id when it names no realm.
    pub fn realm(&self) -> &str {
        self.0.split_once('/').map_or(&*self.0, |(realm, _)| realm)
    }
}

impl Unit {
    pub fn usd() -> Self {
        Self::new("usd")
    }
}
