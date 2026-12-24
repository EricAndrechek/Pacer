//! Where today's spend will likely stand at midnight, and this month's at its end, from what was
//! spent on the days before.
//!
//! The one that `pacer` makes of `pacer-forecast` is the implementation. As with the limits'
//! ([`crate::Forecasts`]), an answer never waits for what takes long: what the forecast goes
//! by, every earlier day, is worked out where nobody waits, and until it is there the answer
//! is [`SpendUnsaid::Building`], and whoever was told so is told again once it is.

use pacer_domain::{AccountId, Day, NanoUsd, UtcMs, Zone};

use crate::Revision;

/// Quarters of an hour on the clock in a day.
pub const QUARTERS_OF_A_DAY: usize = 96;

/// Whose spend.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Spender {
    Everybody,
    Account(AccountId),
    /// What no account is known for.
    Nobody,
}

/// Today as far as it went: what it cost so far.
#[derive(Debug, Clone, PartialEq)]
pub struct SpendAsk {
    pub whose: Spender,
    pub today: Day,
    /// By quarter of an hour on the clock, from midnight: one that the clocks go through twice
    /// has both.
    pub quarters: [NanoUsd; QUARTERS_OF_A_DAY],
    /// Requests of today with no known price.
    pub unpriced: u64,
}

/// How far back what was used changed, as far as the daemon can tell: the revisions at which
/// the days before today, and those before yesterday, last changed, or whose they were. What
/// was worked out of the days before yesterday holds until the second moves: news of today,
/// which can still be of yesterday, has only yesterday read again, and so has a midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DaysFrom {
    pub before_today: Revision,
    pub before_yesterday: Revision,
}

impl DaysFrom {
    /// Both at `revision`: anything may have changed.
    pub fn all(revision: Revision) -> Self {
        Self {
            before_today: revision,
            before_yesterday: revision,
        }
    }
}

/// What is said of where today's spend will stand at midnight.
#[derive(Debug, Clone, PartialEq)]
pub enum SpendOutlook {
    Said(AtMidnight),
    Unsaid(SpendUnsaid),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtMidnight {
    /// In dollars, never under what today cost so far.
    pub usd: f64,
    /// Low and high, in dollars: as wide as held so many of the earlier misses near this hour.
    /// Once there are enough of them.
    pub range: Option<(f64, f64)>,
    /// The rule that said it, in a word of the implementation's (`past-moments`).
    pub rule: String,
    /// How far its earlier forecasts near this hour were from where those days ended, as a
    /// share of what they cost, on average: 0.12 for 12%. None until one of them is known.
    pub typical_miss: Option<f64>,
    /// How many earlier days it goes by.
    pub days: u32,
}

/// What is said of where this month's spend will stand when it ends.
#[derive(Debug, Clone, PartialEq)]
pub enum MonthOutlook {
    Said(AtMonthEnd),
    Unsaid(SpendUnsaid),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtMonthEnd {
    /// In dollars, never under what this month cost so far.
    pub usd: f64,
    /// Low and high, in dollars: as wide as held so many of the earlier misses near this share
    /// of a month. Once there are enough of them.
    pub range: Option<(f64, f64)>,
    /// The rule that said it, in a word of the implementation's (`last-four-weeks`).
    pub rule: String,
    /// How far its earlier forecasts near this share of a month were from where they ended, as
    /// a share of what those cost, on average: 0.25 for 25%.
    pub typical_miss: Option<f64>,
}

/// Why nothing is said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SpendUnsaid {
    /// Being worked out from every earlier day: whoever asks is told once it is there, with a
    /// change of usage.
    Building,
    /// Some of today's requests have no known price, so today cost more than anyone can say,
    /// and a forecast would take them as free.
    Unpriced,
    /// Too little of today has been spent to tell it from another day.
    Early,
    /// Too few earlier days to go by, or to have a record near this hour.
    FirstDays,
    /// Of a month: too few earlier days to go by, or to have a record near this share of a
    /// month, which takes about two months of them.
    FirstMonths,
    /// Near this hour, or this share of a month, the rule with the best record so far is the
    /// pace so far carried on to its end, or it did not miss a fifth less than that pace would
    /// have: the simple rule is as good.
    NoBetterThanPace,
    /// Working it out went wrong. Where the store could not be read it is tried again in a
    /// while, else once the days change; whoever was told so is told again once it works.
    Failed,
}

impl SpendUnsaid {
    /// As the API has it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Building => "building",
            Self::Unpriced => "unpriced",
            Self::Early => "early",
            Self::FirstDays => "firstDays",
            Self::FirstMonths => "firstMonths",
            Self::NoBetterThanPace => "noBetterThanPace",
            Self::Failed => "failed",
        }
    }
}

pub trait SpendForecasts: Send + Sync {
    /// Where `asked.today` will likely end at midnight in `zone`, at `now`: from every day
    /// before it as the store had them at `days`, the revisions at which they last changed.
    ///
    /// Takes about a millisecond. What takes longer, reading the earlier days and working out
    /// what the forecast goes by, is done where nobody waits: until then, what it had of the
    /// same day is answered, and [`SpendUnsaid::Building`] where it has none.
    fn at_midnight(
        &self,
        asked: &SpendAsk,
        days: DaysFrom,
        zone: &Zone,
        now: UtcMs,
    ) -> SpendOutlook;

    /// Where the month of `asked.today` will likely end, as [`SpendForecasts::at_midnight`]
    /// says of the day: from the same days before today, with today as far as it went.
    fn at_month_end(
        &self,
        asked: &SpendAsk,
        days: DaysFrom,
        zone: &Zone,
        now: UtcMs,
    ) -> MonthOutlook;

    /// What it holds, in bytes, as far as it knows.
    fn bytes(&self) -> usize;
}

/// One that is shared: whoever gave it away can still look at it.
impl<T: SpendForecasts + ?Sized> SpendForecasts for std::sync::Arc<T> {
    fn at_midnight(
        &self,
        asked: &SpendAsk,
        days: DaysFrom,
        zone: &Zone,
        now: UtcMs,
    ) -> SpendOutlook {
        (**self).at_midnight(asked, days, zone, now)
    }

    fn at_month_end(
        &self,
        asked: &SpendAsk,
        days: DaysFrom,
        zone: &Zone,
        now: UtcMs,
    ) -> MonthOutlook {
        (**self).at_month_end(asked, days, zone, now)
    }

    fn bytes(&self) -> usize {
        (**self).bytes()
    }
}
