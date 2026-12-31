//! Where each limit will likely stand at its reset, from what the same limits did before.
//!
//! Two implementations: the one that `pacer` makes of `pacer-forecast`, and the one in
//! [`crate::testing`]. Whoever asks gives the limits, in the words of the domain; what a
//! forecast goes by, and how it is kept, is the implementation's. An answer never waits for
//! what takes long: a forecast that has to be worked out from all of history first is
//! [`Unsaid::Building`] until it is there, and whoever was told so is told again once it is.
//! Nothing it does may hold up any other answer: what goes wrong in it is
//! [`Unsaid::Failed`] of that kind, and no more.

use pacer_domain::{AccountId, LimitId, LimitReading, UtcMs, Zone};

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

/// One limit that is asked about, as `/v1/limits` has it now.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// Its account's place among those of its [`Kind`].
    pub holder: usize,
    /// How full it is now, in percent.
    pub percent: f64,
    /// When its window resets, and how long that is.
    pub resets: Option<UtcMs>,
    pub length_ms: i64,
}

/// One limit whose level now, between its readings, is asked: as `/v1/limits` has it.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveAsk {
    /// Its account's place among those of its [`Kind`].
    pub holder: usize,
    /// The level that `/v1/limits` says, and when it was read last. An estimate is never
    /// under it.
    pub percent: f64,
    pub read_at: UtcMs,
    /// The points that its newest reading is said to: 1 when it is said in whole points. An
    /// estimate goes on across a reading that it floors or rounds to.
    pub step: f64,
    pub resets: Option<UtcMs>,
    pub length_ms: i64,
    /// Where it is one model's: the names of the models it counts. Empty where it counts all.
    pub models: Vec<String>,
    /// What its account's plan is called, where that is known: a new account borrows the
    /// rates of another on the same plan.
    pub plan: Option<String>,
}

/// How full one limit likely is now, between its readings (`core/docs/live-estimate.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct LiveNow {
    /// To show: the estimate cut to a tenth, or the reading where nothing was spent since.
    pub percent: f64,
    pub is_estimate: bool,
    /// The whole points it reached, at most 100.
    pub whole: f64,
    /// `whole` less the reading's whole points, or less 0 after a reset.
    pub added: f64,
    /// Whose rates it goes by, and the rule they are fitted by, in words of the
    /// implementation's (`own`, `per-model`).
    pub basis: String,
    pub rule: String,
    /// When it stops, with nothing new.
    pub until: UtcMs,
    /// Where the next reading will likely be, in whole points, once that can be told.
    pub range: Option<(f64, f64)>,
    /// When what was spent was taken in last: what was stored since is not in it yet.
    pub fed: UtcMs,
}

/// What is said of where one limit will stand at its reset.
#[derive(Debug, Clone, PartialEq)]
pub enum Outlook {
    Said(AtReset),
    Unsaid(Unsaid),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtReset {
    /// In percent of the limit, never under [`Ask::percent`].
    pub percent: f64,
    /// When the window it is of resets: the one of [`Ask::resets`].
    pub resets: UtcMs,
    /// Low and high, in percent: as wide as held so many of the earlier misses at this share
    /// of the window. Once there are enough of them.
    pub range: Option<(f64, f64)>,
    /// The rule that said it, in a word of the implementation's (`average-pace`). Which rule
    /// is chosen, and how, is the implementation's too.
    pub rule: String,
    /// Why `percent` is not to be shown, where its record says so: [`Unsaid::NoBetterThanPace`]
    /// or [`Unsaid::Unsure`].
    pub withheld: Option<Unsaid>,
    /// It says the limit will be reached before it resets, and such a claim near this share of
    /// a window was right often enough on record to be made.
    pub may_hit: bool,
    /// When, where [`Self::may_hit`] and the times said of such claims were near enough on
    /// record.
    pub hits_at: Option<UtcMs>,
    /// What each of the implementation's rules says, for whoever compares them.
    pub compared: Compared,
}

/// Every rule of an implementation, as it says one limit ends, and how each did so far.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Compared {
    /// How many windows of this limit were over, and of the same limit of the kind's other
    /// accounts.
    pub own_windows: u32,
    pub other_windows: u32,
    /// In the implementation's order.
    pub rules: Vec<RuleSaid>,
}

/// What one rule says of where a limit ends, and how it did so far.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleSaid {
    /// In a word, as [`AtReset::rule`].
    pub rule: String,
    /// As [`AtReset::percent`] and [`AtReset::range`].
    pub percent: f64,
    pub range: Option<(f64, f64)>,
    /// How far, on average, what it said at this share of a window was from where windows of
    /// this limit ended, in points of the limit. Nothing before any of them did.
    pub typical_miss: Option<f64>,
    /// It missed less than the average pace, by as much as [`Unsaid::NoBetterThanPace`] asks.
    pub beats_pace: bool,
    /// [`AtReset::percent`] is what it says, and [`AtReset::range`] its range.
    pub kept: bool,
}

/// Why nothing is said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Unsaid {
    /// Being worked out, from all of history or from what was read since: it can take
    /// seconds. Whoever asks is told once it is there, with a change of limits.
    Building,
    /// Nothing was read of a window of it that is open now.
    NotRead,
    /// Its window is in its first tenth: too little has happened to tell it from others.
    Early,
    /// No window of it or of its kind is over yet, to go by: all there is is the pace so far.
    FirstWindow,
    /// It has no moment of reset to stand at.
    NoReset,
    /// Working it out went wrong. It is tried again once the limits change.
    Failed,
    /// What it says missed no less than the average pace near this share of a window so far,
    /// which a pace line shows already.
    NoBetterThanPace,
    /// It says the limit will be reached by the reset, and such a claim near this share of a
    /// window was not right often enough on record to be made.
    Unsure,
}

impl Unsaid {
    /// As the API has it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Building => "building",
            Self::NotRead => "notRead",
            Self::Early => "early",
            Self::FirstWindow => "firstWindow",
            Self::NoReset => "noReset",
            Self::Failed => "failed",
            Self::NoBetterThanPace => "noBetterThanPace",
            Self::Unsure => "unsure",
        }
    }
}

pub trait Forecasts: Send + Sync {
    /// Of each limit in `asked`, in that order, where its window that is open at `now` will
    /// likely stand when it resets. From every reading of the kind's limits that the store
    /// had at `limits`, the revision at which they last changed: what one worked out at `now`
    /// from them would say, whatever was asked before.
    ///
    /// Takes about a millisecond. What takes longer, reading history again and working out
    /// what the forecasts go by, is done where nobody waits: until then, what it had before is
    /// answered where it still holds, and [`Unsaid::Building`] where it does not.
    fn at_reset(
        &self,
        kind: &Kind,
        asked: &[Ask],
        limits: Revision,
        zone: &Zone,
        now: UtcMs,
    ) -> Vec<Outlook>;

    /// Readings of limits were stored that were heard at `read` or later: whoever stores them
    /// says so each time, and says the earliest moment there is when it cannot tell (another
    /// program wrote, or readings found other accounts). A forecast that read only what is new
    /// since it last read reads it all again where that was earlier. Never waits.
    fn heard(&self, _read: UtcMs) {}

    /// The kinds there are, by name, said with each ask: what is kept of any other is let go.
    /// A limit can come to be named anew.
    fn kinds_now(&self, _names: &[&str]) {}

    /// Of each limit in `asked`, in that order, how full it likely is at `now` between its
    /// readings: none where there is no estimate. What it goes by is worked out where nobody
    /// waits; until then there is none, and whoever asked is told once there is, with a change
    /// of limits.
    fn live(&self, _kind: &Kind, asked: &[LiveAsk], _now: UtcMs) -> Vec<Option<LiveNow>> {
        vec![None; asked.len()]
    }

    /// Of each limit in `asked`, whether its live estimate stands down at `now`: it was worked
    /// out, and there is none for a reason of its own (`core/docs/live-estimate.md`, "When it
    /// stands down"), not only none yet. Never waits.
    fn live_down(&self, _kind: &Kind, asked: &[LiveAsk], _now: UtcMs) -> Vec<bool> {
        vec![false; asked.len()]
    }

    /// Requests were stored that were made at `made` or later. Never waits.
    fn used(&self, _made: UtcMs) {}

    /// What was heard last of limits that did not move since they were stored, and so is in
    /// no store. Never waits.
    fn said_again(&self, _readings: &[LimitReading]) {}

    /// What it holds, in bytes, as far as it knows.
    fn bytes(&self) -> usize;
}

/// One that is shared: whoever gave it away can still look at it.
impl<T: Forecasts + ?Sized> Forecasts for std::sync::Arc<T> {
    fn at_reset(
        &self,
        kind: &Kind,
        asked: &[Ask],
        limits: Revision,
        zone: &Zone,
        now: UtcMs,
    ) -> Vec<Outlook> {
        (**self).at_reset(kind, asked, limits, zone, now)
    }

    fn heard(&self, read: UtcMs) {
        (**self).heard(read);
    }

    fn kinds_now(&self, names: &[&str]) {
        (**self).kinds_now(names);
    }

    fn live(&self, kind: &Kind, asked: &[LiveAsk], now: UtcMs) -> Vec<Option<LiveNow>> {
        (**self).live(kind, asked, now)
    }

    fn live_down(&self, kind: &Kind, asked: &[LiveAsk], now: UtcMs) -> Vec<bool> {
        (**self).live_down(kind, asked, now)
    }

    fn used(&self, made: UtcMs) {
        (**self).used(made);
    }

    fn said_again(&self, readings: &[LimitReading]) {
        (**self).said_again(readings);
    }

    fn bytes(&self) -> usize {
        (**self).bytes()
    }
}
