//! Where each limit will likely stand at its reset, from what the same limits did before.
//!
//! Two implementations: the one that `pacer` makes of `pacer-forecast`, and the one in
//! [`crate::testing`]. Whoever asks gives the limits, in the words of the domain; what a
//! forecast goes by, and how it is kept, is the implementation's. An answer never waits for
//! what takes long: a forecast that has to be worked out from all of history first is
//! [`Unsaid::Building`] until it is there.

use pacer_domain::{AccountId, LimitId, UtcMs, Zone};

use crate::Revision;

/// One kind of limit: the same limit of each of a person's accounts. The forecast of one of
/// them goes by the windows of all, its own counting most.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Kind {
    /// The same at every ask, and of no other kind.
    pub name: String,
    /// Each account that ever had it, in an order that is the same at every ask, and what
    /// nobody knows the account of as one more. An account that is new to it can be anywhere.
    pub accounts: Vec<Holder>,
}

/// One account's limit of a [`Kind`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Holder {
    pub account: Option<AccountId>,
    /// The limits that are this one on that account. More than one where a source names a
    /// limit that another only numbers.
    pub limits: Vec<LimitId>,
}

/// What is said of where one limit will stand at its reset.
#[derive(Debug, Clone, PartialEq)]
pub enum Outlook {
    Said(AtReset),
    Unsaid(Unsaid),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtReset {
    /// In percent of the limit, never under the level now.
    pub percent: f64,
    /// When the window it is of resets.
    pub resets: UtcMs,
    /// Low and high, in percent: as wide as held so many of the earlier misses at this share
    /// of the window. Once there are enough of them.
    pub range: Option<(f64, f64)>,
    /// The rule that said it, in a word of the implementation's (`average-pace`). Which rule
    /// is chosen, and how, is the implementation's too.
    pub rule: String,
}

/// Why nothing is said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Unsaid {
    /// Being worked out from all of history, which can take seconds. It is there when asked
    /// again later, and whoever asks is told so with a change of limits.
    Building,
    /// Nothing was read of a window of it that is open now.
    NotRead,
    /// Its window is in its first tenth: too little has happened to tell it from others.
    Early,
    /// No window of it or of its kind is over yet, to go by: all there is is the pace so far.
    FirstWindow,
}

impl Unsaid {
    /// As the API has it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Building => "building",
            Self::NotRead => "notRead",
            Self::Early => "early",
            Self::FirstWindow => "firstWindow",
        }
    }
}

pub trait Forecasts: Send + Sync {
    /// Of each account of `kind` at the places in `asked`, in that order, where its window
    /// that is open at `now` will likely stand when it resets. From every reading of the
    /// kind's limits that the store had at `limits`, the revision at which they last changed.
    ///
    /// Takes about a millisecond. What takes longer, reading all of history again and
    /// working out what the forecasts go by, is done where nobody waits: until then, what it
    /// had before is answered, and [`Unsaid::Building`] where it had nothing.
    fn at_reset(
        &self,
        kind: &Kind,
        asked: &[usize],
        limits: Revision,
        zone: &Zone,
        now: UtcMs,
    ) -> Vec<Outlook>;

    /// What it holds, in bytes, as far as it knows.
    fn bytes(&self) -> usize;
}
