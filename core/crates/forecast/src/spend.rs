//! What was spent, besides the readings: what the rules that go by spend read. Of each limit's
//! account, in dollars, by model family and quarter hour of UTC.
//!
//! A quarter hour whose requests were not all priced has no amount: nothing is known of what
//! it cost, which is not nothing (`core/README.md`, "Rules to keep in mind"). It still says
//! that something was used then.

use pacer_domain::{Day, Slot, Zone};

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

/// Of each limit, in the order of the series a [`crate::History`] is of: what its account
/// spent. A limit with none, or past the end, spent nothing that is known.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Spend {
    by_series: Vec<Vec<Spent>>,
}

impl Spend {
    /// Nothing known of anybody's.
    pub const NONE: Self = Self {
        by_series: Vec::new(),
    };

    /// In the order of the series; each in any order.
    pub fn new(mut by_series: Vec<Vec<Spent>>) -> Self {
        for spent in &mut by_series {
            spent.sort_by(|a, b| (a.slot, a.family).cmp(&(b.slot, b.family)));
        }
        Self { by_series }
    }

    /// Of the series at `place`, the oldest first.
    pub fn of(&self, place: usize) -> &[Spent] {
        self.by_series.get(place).map_or(&[], Vec::as_slice)
    }
}

/// By weekday, 0 for Sunday, and hour of the clock on the wall.
pub(crate) type Grid = [[f64; 24]; 7];

/// The weekday of a day: 0 for Sunday. 1970-01-01 was a Thursday.
pub(crate) fn weekday(day: Day) -> usize {
    (day.0 + 4).rem_euclid(7) as usize
}

/// Of one account: in which hours of the clock on the wall of each day anything was used.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Activity {
    /// The first day anything was.
    first: Day,
    /// From `first` on, day by day: bit `h` where something was used in hour `h`.
    hours: Vec<u32>,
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
        Some(Self { first, hours })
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
        let mut count = [0.0; 7];
        let mut active: Grid = [[0.0; 24]; 7];
        for nth in 0..days {
            let day = weekday(Day(self.first.0 + nth as i64));
            count[day] += 1.0;
            let hours = self.hours.get(nth).copied().unwrap_or(0);
            for (hour, cell) in active[day].iter_mut().enumerate() {
                if hours & (1 << hour) != 0 {
                    *cell += 1.0;
                }
            }
        }
        for (row, count) in active.iter_mut().zip(count) {
            if count > 0.0 {
                for cell in row.iter_mut() {
                    *cell /= count;
                }
            }
        }
        Some(active)
    }
}
