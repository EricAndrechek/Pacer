//! The envelope every fact shares: who said it, when, its key, what it must
//! satisfy, and which of two copies of it is kept.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::{
    AccountLink, FolderObservation, LimitReading, MachineObservation, ProviderError, ProviderId,
    Request, SessionEvent, UsageTotal, UtcMs, WriterId,
};

/// Fields Pacer has no name for, kept, exported and merged as they came.
///
/// Two kinds arrive here and cannot collide. What a provider said is stored
/// under `<provider>.<name>` ([`Extras::set`]). A name without a dot was written
/// by a newer Pacer, and is written back untouched. Every part of a fact that is an
/// object of its own has them too.
///
/// A copy shares them with what it was copied from, until one of the two is changed: a request
/// has a dozen, every fact is copied wherever it is read, and each copy used to allocate each
/// name and value again (half of all that reading a request allocated, `core/docs/cost.md`).
#[derive(Clone, Default)]
pub struct Extras(Option<Arc<BTreeMap<String, Value>>>);

/// What a fact without any has.
static NONE: BTreeMap<String, Value> = BTreeMap::new();

impl Extras {
    fn all(&self) -> &BTreeMap<String, Value> {
        self.0.as_deref().unwrap_or(&NONE)
    }

    /// Its own, to change: what shared them keeps what it had.
    fn own(&mut self) -> &mut BTreeMap<String, Value> {
        Arc::make_mut(self.0.get_or_insert_with(Arc::default))
    }

    pub fn set(&mut self, provider: &ProviderId, name: &str, value: Value) {
        self.own().insert(format!("{provider}.{name}"), value);
    }

    pub fn get(&self, provider: &ProviderId, name: &str) -> Option<&Value> {
        self.all().get(&format!("{provider}.{name}"))
    }

    pub fn is_empty(&self) -> bool {
        self.all().is_empty()
    }

    pub(crate) fn remove(&mut self, name: &str) {
        if self.all().contains_key(name) {
            self.own().remove(name);
        }
    }

    /// Takes what `other` has.
    pub fn append(&mut self, other: &mut Self) {
        if self.is_empty() {
            *self = std::mem::take(other);
        } else if !other.is_empty() {
            self.own().append(other.own());
        }
    }

    /// Adds what `other` has and this does not.
    pub(crate) fn fill(&mut self, other: &Self) {
        for (name, value) in other.all() {
            if !self.all().contains_key(name) {
                self.own().insert(name.clone(), value.clone());
            }
        }
    }
}

impl PartialEq for Extras {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(mine), Some(theirs)) if Arc::ptr_eq(mine, theirs) => true,
            _ => self.all() == other.all(),
        }
    }
}

impl Eq for Extras {}

// As the fields alone, which is how they were printed before they were shared.
impl fmt::Debug for Extras {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Extras").field(self.all()).finish()
    }
}

impl Serialize for Extras {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        self.all().serialize(to)
    }
}

impl<'de> Deserialize<'de> for Extras {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        Ok(BTreeMap::deserialize(from)?.into_iter().collect())
    }
}

impl FromIterator<(String, Value)> for Extras {
    fn from_iter<T: IntoIterator<Item = (String, Value)>>(fields: T) -> Self {
        let fields: BTreeMap<String, Value> = fields.into_iter().collect();
        // None makes no allocation, and most facts of some kinds have none.
        Self((!fields.is_empty()).then(|| Arc::new(fields)))
    }
}

/// Names one fact, the same on every machine that has it, and begins with the
/// kind of fact it names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FactKey(String);

impl FactKey {
    /// Joins with `/`, escaping it inside a part so two facts can never share a
    /// key by the accident of what their ids contain.
    ///
    /// Written into one text: a key is made of every reading that is stored or settled, and
    /// used to take two allocations for each of its parts.
    pub(crate) fn join(parts: &[&str]) -> Self {
        // With room for the number that [`Self::with`] adds to most.
        let room = parts.iter().map(|part| part.len() + 1).sum::<usize>() + 12;
        let mut key = String::with_capacity(room);
        for (place, part) in parts.iter().enumerate() {
            if place > 0 {
                key.push('/');
            }
            let mut rest = *part;
            while let Some(at) = rest.find(['%', '/']) {
                key.push_str(&rest[..at]);
                key.push_str(if rest[at..].starts_with('%') {
                    "%25"
                } else {
                    "%2F"
                });
                rest = &rest[at + 1..];
            }
            key.push_str(rest);
        }
        Self(key)
    }

    /// What was joined.
    pub(crate) fn parts(key: &str) -> Vec<String> {
        let parts = key.split('/');
        parts
            .map(|part| part.replace("%2F", "/").replace("%25", "%"))
            .collect()
    }

    /// This key with one more part, a number.
    pub(crate) fn with(mut self, last: i64) -> Self {
        use fmt::Write;
        self.0.push('/');
        // Writing to a text cannot fail.
        let _ = write!(self.0, "{last}");
        self
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for FactKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why a fact cannot be accepted. Names the field, never its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub field: &'static str,
    pub problem: &'static str,
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.field, self.problem)
    }
}

impl std::error::Error for Invalid {}

/// What every kind of fact defines.
pub(crate) trait Kind: Serialize + PartialEq {
    fn key(&self) -> FactKey;

    /// Checks on the fields only this kind has.
    fn check(&self) -> Result<(), Invalid>;

    /// Its writer and the others, for a kind whose key several machines can share.
    fn writers(&mut self) -> Option<(&mut WriterId, &mut Vec<WriterId>)> {
        None
    }

    /// Gives both copies what is kept of every copy, whichever one wins.
    fn pool(&mut self, _other: &mut Self) {}

    /// Leaves, of what was pooled, what the copy does not say itself.
    fn take_out_own(&mut self) {}

    /// Whether this copy is kept over `other`, which has the same key and, by then,
    /// the same writers. A total order that looks only at the two copies, so the
    /// answer never depends on which arrived first. Unless a kind has a better
    /// reason, the copy that spells out smaller is kept: arbitrary, and the same
    /// everywhere.
    fn beats(&self, other: &Self) -> bool {
        spelled(self) < spelled(other)
    }
}

/// A copy as text, its fields sorted by name: the last tie-break. Sorted, because
/// a field this version keeps in `extras` is an ordinary one to a newer Pacer, and
/// both must choose the same copy.
pub(crate) fn spelled<T: Serialize + ?Sized>(fact: &T) -> String {
    serde_json::to_value(fact)
        .map(|fields| fields.to_string())
        .unwrap_or_default()
}

/// Gives both copies the writers of either: the smallest is `writer`, the others
/// follow in order.
pub(crate) fn share_writers<K: Kind>(mine: &mut K, theirs: &mut K) {
    let (Some((writer, others)), Some((their_writer, their_others))) =
        (mine.writers(), theirs.writers())
    else {
        return;
    };
    if writer == their_writer && others == their_others {
        return;
    }
    let mut all: BTreeSet<_> = others.drain(..).chain(their_others.drain(..)).collect();
    all.extend([writer.clone(), their_writer.clone()]);
    if let Some(first) = all.pop_first() {
        writer.clone_from(&first);
        *their_writer = first;
    }
    others.extend(all);
    their_others.clone_from(others);
}

/// The copy to keep of two with the same key, known to everyone who had either.
pub(crate) fn keep<K: Kind>(mut mine: K, mut theirs: K) -> K {
    // First, so that who wrote a copy has no say in which one is kept: merging
    // changes that, and the answer would depend on what was merged before.
    share_writers(&mut mine, &mut theirs);
    mine.pool(&mut theirs);
    let mut kept = if theirs.beats(&mine) { theirs } else { mine };
    kept.take_out_own();
    kept
}

/// Checks that the writers are as [`share_writers`] leaves them, or two machines
/// would write one fact differently.
pub(crate) fn in_order(writer: &WriterId, others: &[WriterId]) -> Result<(), Invalid> {
    let all: Vec<_> = std::iter::once(writer).chain(others).collect();
    if all.is_sorted_by(|a, b| a < b) {
        Ok(())
    } else {
        Err(Invalid {
            field: "other_writers",
            problem: "is not sorted after the writer",
        })
    }
}

macro_rules! facts {
    ($($(#[$meta:meta])* $variant:ident($kind:ty) = $word:literal),+ $(,)?) => {
        /// Something observed. Never edited; a better copy of the same fact
        /// replaces a worse one by [`Fact::merge`].
        #[derive(Debug, Clone, PartialEq)]
        pub enum Fact {
            $($(#[$meta])* $variant($kind),)+
        }

        impl Fact {
            /// The word for this kind of fact in a record and in its key.
            pub fn kind(&self) -> &'static str {
                match self { $(Self::$variant(_) => $word,)+ }
            }

            pub fn provider(&self) -> &ProviderId {
                match self { $(Self::$variant(fact) => &fact.provider,)+ }
            }

            /// The machine it is from, the first of them when several have it.
            pub fn writer(&self) -> &WriterId {
                match self { $(Self::$variant(fact) => &fact.writer,)+ }
            }

            pub fn at(&self) -> UtcMs {
                match self { $(Self::$variant(fact) => fact.at,)+ }
            }

            /// Unique among every fact of every machine.
            pub fn key(&self) -> FactKey {
                match self { $(Self::$variant(fact) => Kind::key(fact),)+ }
            }

            /// Whether the fact may be stored. A source drops and counts one
            /// that may not; a store refuses the whole batch.
            pub fn check(&self) -> Result<(), Invalid> {
                provider_name(self.provider())?;
                named("writer", self.writer().as_str())?;
                moment("at", self.at())?;
                match self { $(Self::$variant(fact) => Kind::check(fact),)+ }
            }

            /// The copy to keep of two with the same key, with the writers of
            /// both: what is known about a machine's folders and logins holds for
            /// its facts, whichever copy of them is kept. The same answer in any
            /// order and however often a copy is seen.
            #[must_use]
            pub fn merge(self, other: Self) -> Self {
                debug_assert_eq!(self.key(), other.key());
                match (self, other) {
                    $((Self::$variant(mine), Self::$variant(theirs)) => {
                        Self::$variant(keep(mine, theirs))
                    })+
                    (mine, _) => mine,
                }
            }

            pub(crate) fn from_json(kind: &str, json: &str) -> Option<serde_json::Result<Self>> {
                match kind {
                    $($word => Some(serde_json::from_str::<$kind>(json).map(|mut fact| {
                        for envelope in crate::record::ENVELOPE {
                            fact.extras.remove(envelope);
                        }
                        Self::$variant(fact)
                    })),)+
                    _ => None,
                }
            }
        }

        impl Serialize for Fact {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                match self { $(Self::$variant(fact) => fact.serialize(s),)+ }
            }
        }

        $(impl From<$kind> for Fact {
            fn from(fact: $kind) -> Self {
                Self::$variant(fact)
            }
        })+
    };
}

facts! {
    Request(Request) = "request",
    Limit(LimitReading) = "limit",
    Session(SessionEvent) = "session",
    Folder(FolderObservation) = "folder",
    Account(AccountLink) = "account",
    Total(UsageTotal) = "total",
    Error(ProviderError) = "error",
    Machine(MachineObservation) = "machine",
}

/// More than any one request, limit or day holds, and small enough that sums of
/// millions of them stay exact.
const MOST: u64 = 1_000_000_000_000;

pub(crate) fn bounded(field: &'static str, count: Option<u64>) -> Result<(), Invalid> {
    match count {
        Some(count) if count > MOST => Err(Invalid {
            field,
            problem: "is too large",
        }),
        _ => Ok(()),
    }
}

pub(crate) fn amount(field: &'static str, amount: Option<f64>) -> Result<(), Invalid> {
    match amount {
        Some(amount) if !amount.is_finite() => Err(Invalid {
            field,
            problem: "is not a number",
        }),
        _ => Ok(()),
    }
}

pub(crate) fn named(field: &'static str, id: &str) -> Result<(), Invalid> {
    if id.is_empty() {
        Err(Invalid {
            field,
            problem: "is empty",
        })
    } else {
        Ok(())
    }
}

pub(crate) fn moment(field: &'static str, at: UtcMs) -> Result<(), Invalid> {
    if at >= UtcMs(0) && at < UtcMs::END {
        Ok(())
    } else {
        Err(Invalid {
            field,
            problem: "is not a plausible time",
        })
    }
}

fn provider_name(provider: &ProviderId) -> Result<(), Invalid> {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    named("provider", provider.as_str())?;
    if provider.as_str().chars().all(plain) {
        Ok(())
    } else {
        Err(Invalid {
            field: "provider",
            problem: "has a character other than a-z, 0-9 and -",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// serde_json sorts a map by name unless some crate in the build turns on its
    /// `preserve_order` feature, which would quietly change which copies are kept.
    #[test]
    fn a_copy_is_spelled_with_its_fields_in_order() {
        #[derive(Serialize)]
        struct Newer {
            b: u8,
            a: u8,
        }
        #[derive(Serialize)]
        struct Older {
            b: u8,
            #[serde(flatten)]
            extras: Extras,
        }
        let extras = Extras::from_iter([("a".to_owned(), Value::from(1))]);
        assert_eq!(spelled(&Newer { b: 2, a: 1 }), r#"{"a":1,"b":2}"#);
        assert_eq!(
            spelled(&Older { b: 2, extras }),
            spelled(&Newer { b: 2, a: 1 })
        );
    }

    /// A copy shares its fields until one of the two is changed, and then only that one is.
    #[test]
    fn a_changed_copy_of_extras_leaves_the_other_as_it_was() {
        let provider = ProviderId::new("acme");
        let mut first = Extras::default();
        first.set(&provider, "a", Value::from(1));
        let mut copy = first.clone();
        assert_eq!(copy, first);
        copy.set(&provider, "b", Value::from(2));
        assert_eq!(first.get(&provider, "b"), None);
        assert_eq!(copy.get(&provider, "a"), Some(&Value::from(1)));
        assert_ne!(copy, first);
        let mut filled = first.clone();
        filled.fill(&copy);
        assert_eq!(filled, copy);
        assert_eq!(first.get(&provider, "b"), None);
        let mut taken = Extras::default();
        taken.append(&mut filled);
        assert_eq!(taken, copy);
        assert!(filled.is_empty());
        // One that was emptied is one that never had any.
        assert_eq!(filled, Extras::default());
        taken.remove("acme.a");
        taken.remove("acme.b");
        assert_eq!(taken, Extras::default());
        assert_eq!(copy.get(&provider, "a"), Some(&Value::from(1)));
        assert_eq!(format!("{:?}", Extras::default()), "Extras({})");
        assert_eq!(spelled(&copy), r#"{"acme.a":1,"acme.b":2}"#);
        let read: Extras = serde_json::from_str(r#"{"acme.b":2,"acme.a":1}"#).unwrap();
        assert_eq!(read, copy);
    }

    /// A key is stored, and a store holds the keys of every Pacer before this one: however
    /// it is written, it is the text that joining the escaped parts gives, to the byte.
    #[test]
    fn a_key_is_its_escaped_parts_with_slashes_between() {
        let spelled_out = |parts: &[&str]| {
            let escaped: Vec<_> = parts
                .iter()
                .map(|part| part.replace('%', "%25").replace('/', "%2F"))
                .collect();
            escaped.join("/")
        };
        let cases: [&[&str]; 7] = [
            &[""],
            &["", ""],
            &[
                "limit",
                "claude-code",
                "account",
                "anthropic/acme",
                "five_hour",
                "",
                "",
            ],
            &["a/b", "c%d", "%2F", "/", "%", "//%%", "é/ü%", "plain"],
            &["%25", "%2F%25"],
            &["x", "", "y/"],
            &["/leading", "trailing/", "%leading", "trailing%"],
        ];
        for parts in cases {
            let key = FactKey::join(parts);
            assert_eq!(key.as_str(), spelled_out(parts), "{parts:?}");
            let owned: Vec<String> = parts.iter().map(|part| (*part).to_owned()).collect();
            assert_eq!(FactKey::parts(key.as_str()), owned, "{parts:?}");
            for last in [0, 7, -3, i64::MAX, i64::MIN] {
                let with = FactKey::join(parts).with(last);
                assert_eq!(with.as_str(), format!("{}/{last}", spelled_out(parts)));
            }
        }
    }
}
