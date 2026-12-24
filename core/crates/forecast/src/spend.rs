//! What was spent, besides the readings: what the rules that go by spend read. Of each limit's
//! account, in dollars, by model family and quarter hour of UTC.
//!
//! A quarter hour whose requests were not all priced has no amount: nothing is known of what
//! it cost, which is not nothing (`core/README.md`, "Rules to keep in mind"). It still says
//! that something was used then.

use std::collections::BTreeMap;

use pacer_domain::{AccountId, Day, Slot, Zone};

/// The model families a limit of one model counts, as 0.9 had them (`KitSpend.families`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Family {
    Fable,
    Opus,
    Sonnet,
    Haiku,
    Other,
}

impl Family {
    /// Of a model's name, by the family it names: any other is [`Family::Other`].
    pub fn of(model: &str) -> Self {
        let model = model.to_ascii_lowercase();
        [
            ("fable", Self::Fable),
            ("opus", Self::Opus),
            ("sonnet", Self::Sonnet),
            ("haiku", Self::Haiku),
        ]
        .into_iter()
        .find(|(name, _)| model.contains(name))
        .map_or(Self::Other, |(_, family)| family)
    }
}

/// What one family spent in one quarter hour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spent {
    pub slot: Slot,
    pub family: Family,
    /// None where a request of it had no price.
    pub dollars: Option<f64>,
}

/// Of each account: what it spent. An account with none spent nothing that is known.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Spend {
    by_account: BTreeMap<AccountId, Vec<Spent>>,
}

impl Spend {
    /// Nothing known of anybody's.
    pub const NONE: Self = Self {
        by_account: BTreeMap::new(),
    };

    /// Of each account, in any order.
    pub fn new(by_account: impl IntoIterator<Item = (AccountId, Vec<Spent>)>) -> Self {
        let mut spend = Self::NONE;
        for (account, spent) in by_account {
            spend.by_account.entry(account).or_default().extend(spent);
        }
        for spent in spend.by_account.values_mut() {
            spent.sort_by_key(|it| (it.slot, it.family));
        }
        spend
    }

    /// Of `account`, the oldest first.
    pub fn of(&self, account: &AccountId) -> &[Spent] {
        self.by_account.get(account).map_or(&[], Vec::as_slice)
    }
}

/// By weekday, 0 for Sunday, and hour of the clock on the wall.
pub(crate) type Grid = [[f64; 24]; 7];

/// The weekday of a day: 0 for Sunday. 1970-01-01 was a Thursday.
pub(crate) fn weekday(day: Day) -> usize {
    (day.0 + 4).rem_euclid(7) as usize
}

/// Of one account: in which hours of the clock on the wall of each day anything was used, as
/// running counts, so that what it says of any day is read in one go of the week's hours and
/// not of every day before it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Activity {
    /// The first day anything was.
    first: Day,
    /// From `first` on, day by day, up to the last day anything was: of each hour, on how many
    /// days of the same weekday up to and with this one something was used then.
    upto: Vec<[u16; 24]>,
}

impl Activity {
    /// Nothing where nothing was spent.
    pub fn of(spent: &[Spent], zone: &Zone) -> Option<Self> {
        let mut found: Vec<(Day, u32)> = vec![];
        for one in spent {
            let at = one.slot.start();
            let used = one.dollars.is_none_or(|dollars| dollars > 0.0);
            let hour = u32::from(used) << (zone.minute_of_day(at) / 60);
            found.push((zone.day_of(at), hour));
        }
        let first = found.iter().map(|(day, _)| *day).min()?;
        let last = found.iter().map(|(day, _)| *day).max()?;
        let mut hours = vec![0_u32; usize::try_from(last.0 - first.0 + 1).ok()?];
        for (day, hour) in found {
            hours[(day.0 - first.0) as usize] |= hour;
        }
        let mut upto: Vec<[u16; 24]> = Vec::with_capacity(hours.len());
        for (nth, used) in hours.iter().enumerate() {
            let mut counts = nth.checked_sub(7).map_or([0; 24], |before| upto[before]);
            for (hour, count) in counts.iter_mut().enumerate() {
                if used & (1 << hour) != 0 {
                    // A weekday counted more than 65,535 times is 1,256 years of them.
                    *count = count.saturating_add(1);
                }
            }
            upto.push(counts);
        }
        Some(Self { first, upto })
    }

    /// How often anything was used at each weekday and hour, over the days from the first up
    /// to `today`, without it: what 0.9's diurnal model was shrunk toward
    /// (`EngineFeatures.buildActivityGrid`). Days nothing was used on count too, so a quiet
    /// Saturday makes Saturdays quieter. Nothing before a whole day is over.
    pub fn grid(&self, today: Day) -> Option<Grid> {
        let days = usize::try_from(today.0 - self.first.0).ok()?;
        if days == 0 {
            return None;
        }
        let mut active: Grid = [[0.0; 24]; 7];
        // The last day of each weekday before today: how many there were of it, and on how
        // many of them each hour was used.
        for back in 0..days.min(7) {
            let nth = days - 1 - back;
            let day = weekday(Day(self.first.0 + nth as i64));
            let count = (nth / 7 + 1) as f64;
            // Past the last day anything was used, the last of the same weekday before it.
            let stored = match nth.checked_sub(self.upto.len()) {
                None => Some(nth),
                Some(past) => nth.checked_sub((past / 7 + 1) * 7),
            };
            let Some(counts) = stored.map(|stored| self.upto[stored]) else {
                continue;
            };
            for (cell, used) in active[day].iter_mut().zip(counts) {
                *cell = f64::from(used) / count;
            }
        }
        Some(active)
    }

    pub fn bytes(&self) -> usize {
        size_of::<Self>() + self.upto.capacity() * size_of::<[u16; 24]>()
    }
}
