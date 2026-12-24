//! Where a day's spend will stand at midnight, worked out from what this person spent on the
//! days before: a pure function of what each day cost by each quarter of an hour, which stores
//! nothing.
//!
//! It is the limits' method ([`crate`]) for a window that is a calendar day, with what makes a
//! day of spend other than a limit: its level is dollars and has no cap, so how alike two
//! moments are is how many times more one had spent, and every miss is a share of what the day
//! cost in the end; and when a day began is midnight, so the share of the day gone is the hour
//! on the clock.
//!
//! **Past moments.** Every earlier day on which anything was spent is looked at the same moment
//! of the day: what was added after it then, on top of what was spent so far today. Each is
//! weighed by how like now it was (how much it had spent by then, and in the last two hours),
//! the newer days counting more, and the less the more it says: the middle of that weight is
//! the end that misses least as a share of the day. "Of the same kind of day" weighs weekends
//! and days of work apart as well. "Shaped by the hour" takes the share of a whole day that
//! earlier days had spent by this hour, and scales today by it.
//!
//! **Chosen by record**, as for limits. Each rule is asked at every half hour of every earlier
//! day, with only the days before it, and its miss at midnight counted as a share of what that
//! day cost. Of the moments near this hour, each weighed by how like now it was and the newest
//! counting most, the rule that missed least is picked. **The pick is said only where its own
//! record near this hour is a fifth better than that of the pace so far carried on to
//! midnight**, the simple rule every forecast here has to beat: elsewhere nothing is, and the
//! answer says why. Until less than a twentieth of a usual day is spent, nothing is either.
//!
//! The range is the pick's own: the narrowest one that held four in five of its earlier misses
//! near this hour, as for limits, by how many times what it said the day ended.
//!
//! **An earlier day is scored as it ended up**: its last copies of each request, prices found
//! later and accounts told apart since, all of it at every one of its moments. Today is only
//! what came so far. Where much of a day comes late, a transcript read hours after it was
//! written or another computer's requests, its moments were easier for every rule than today's
//! are, and the record and the range are a little better than what is seen live. Nothing
//! better is open to it: the store keeps no time of when a fact came.
//!
//! A day on which some request has no known price cost more than its sum says. Such a day is
//! neither scored nor looked at, and of such a today nothing is said: a price that is missing
//! is not one of $0.

mod rules;

#[cfg(test)]
mod tests;

use std::collections::VecDeque;

use pacer_domain::Day;

pub use rules::{DAY_CHOSEN_FROM, DayAnswer, DayRule};

/// Quarters of an hour on the clock in a day. One that the clocks go through twice is one, with
/// all of both; one they skip is nothing.
pub const QUARTERS: usize = 96;

// The constants, chosen on 2026-12-23 on a copy of one person's history made on 2026-12-22, by
// the replay (`pacer forecast-replay --spend`) of the days before 2026-11-22 alone. The days from
// then to 2026-12-22 were held out, and looked at once, after the choice. Only days from
// [`DAYS_FROZEN`] on were never seen.

/// From when on days count as proof: 2026-12-23.
pub const DAYS_FROZEN: Day = Day(20_810);

/// Moments of a day that is over are scored at each half hour.
const GRID: usize = 48;
/// "Lately": the last two hours.
const RECENT: f64 = 1.0 / 12.0;
/// "Ends where my last eight days ended."
const LAST: usize = 8;
/// A day counts half as much as one so many days of spend later, in past moments and in the
/// record that chooses. By days that anything was spent on, not by the calendar.
const HALF_LIFE: f64 = 30.0;
/// Days that so many half-lives of newer ones followed are not looked at.
const LOOKED_AT: f64 = 10.0;
/// How far apart two moments still look alike: what they had spent by then, and in the last two
/// hours, as how many times the one the other, on a scale of e (so 0.5 is 1.65 times).
const LEVEL_APART: f64 = 0.5;
const RISE_APART: f64 = 0.7;
/// What is added to both before that, as a share of a usual day: so that $0 and $0.01 are not
/// infinitely unlike.
const CUSHION: f64 = 0.02;
/// What a day of the other kind counts, a weekend for a day of work and the other way round,
/// for [`DayRule::PastKind`].
const OTHER_KIND: f64 = 0.3;
/// Less than this share of a usual day spent is too little to tell today from another: on the
/// days it was chosen on, every rule missed by about all of the day below it, and by about half
/// from it on.
const EARLY: f64 = 0.05;
/// The pick is said only where its record near this hour missed at least this much less than
/// the pace's. With nothing in between, a pick that was merely lucky lately was said, and did
/// worse than the pace from 4:00 to noon on the days it was chosen on: what beat the pace by a
/// fifth so far went on beating it at every hour.
const BETTER_BY: f64 = 0.2;
/// How many moments' worth the net is widened to, by so much each time, so often at most.
const WANTED: f64 = 8.0;
const WIDER: f64 = 1.5;
const STEPS: i32 = 2;
/// The chooser goes by the misses within this much of now's share of the day, once there are
/// so many of them and so many moments' worth like now; they count half as much every so many
/// days of spend.
const CHOOSER_BAND: f64 = 0.1;
const RECORD: usize = 12;
const PICK_MASS: f64 = 3.0;
const PICK_HALF_LIFE: f64 = 10.0;
/// The range: of the misses within this much of now's share of the day, what share it holds,
/// from how many on, and of how many at most, the newest.
const BAND: f64 = 0.05;
const RANGE_HOLDS: f64 = 0.8;
const RANGE_MISSES: usize = 40;
const MOST_MISSES: usize = 200;
const RANGE_GAIN: f64 = 0.01;

/// One day of spend: what it had cost by each quarter of an hour on the clock.
#[derive(Debug, Clone, PartialEq)]
pub struct SpentDay {
    pub day: Day,
    /// In dollars, by the start of each quarter and at its end: the first is nothing, and the
    /// last all of it.
    by: Box<[f64; QUARTERS + 1]>,
    /// Some of its requests have no known price: it cost more than this says.
    pub unpriced: bool,
}

impl SpentDay {
    /// Of what each quarter of an hour cost, in dollars: `quarters[n]` is from `15 n` minutes
    /// past midnight on. What is under nothing is nothing.
    pub fn of(day: Day, quarters: &[f64; QUARTERS], unpriced: bool) -> Self {
        let mut by = Box::new([0.0; QUARTERS + 1]);
        for (nth, spent) in quarters.iter().enumerate() {
            by[nth + 1] = by[nth] + spent.max(0.0);
        }
        Self { day, by, unpriced }
    }

    /// All of it.
    pub fn total(&self) -> f64 {
        self.by[QUARTERS]
    }

    /// By `share` of the day: within a quarter, as if it was spent evenly.
    pub fn by(&self, share: f64) -> f64 {
        let at = share.clamp(0.0, 1.0) * QUARTERS as f64;
        let whole = (at.floor() as usize).min(QUARTERS - 1);
        let part = at - whole as f64;
        self.by[whole] + part * (self.by[whole + 1] - self.by[whole])
    }

    /// Whether the clock's day it is of is a Saturday or a Sunday.
    pub fn is_weekend(&self) -> bool {
        is_weekend(self.day)
    }

    /// Whether what it cost tells what such a day costs: something was, and everything has a
    /// price.
    fn is_known(&self) -> bool {
        !self.unpriced && self.total() > 0.0
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<Self>() + size_of::<[f64; QUARTERS + 1]>()
    }

    /// A day on which nothing was spent.
    pub(crate) fn nothing(day: Day) -> Self {
        Self::of(day, &[0.0; QUARTERS], false)
    }

    /// Of it, what was spent by `share` of it: as if a forecast was asked then.
    pub(crate) fn until(&self, share: f64) -> Self {
        let mut quarters = [0.0; QUARTERS];
        for (nth, spent) in quarters.iter_mut().enumerate() {
            let (from, to) = (
                nth as f64 / QUARTERS as f64,
                (nth + 1) as f64 / QUARTERS as f64,
            );
            *spent = (self.by(to.min(share)) - self.by(from.min(share))).max(0.0);
        }
        Self::of(self.day, &quarters, self.unpriced)
    }
}

/// Whether `day` is a Saturday or a Sunday. The first day of 1970 was a Thursday.
pub(crate) fn is_weekend(day: Day) -> bool {
    (day.0 + 3).rem_euclid(7) >= 5
}

/// Where today's spend will stand at midnight.
#[derive(Debug, Clone, PartialEq)]
pub struct DayForecast {
    /// Nothing where nothing is to be said, and why.
    pub said: Result<AtMidnight, Silent>,
    /// What every rule said, where they were asked.
    pub answer: Option<DayAnswer>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtMidnight {
    /// In dollars, never under what was spent so far.
    pub usd: f64,
    /// The rule it went by.
    pub by: DayRule,
    /// Four in five of the pick's earlier forecasts near this hour ended within theirs: once
    /// there are enough of them.
    pub range: Option<(f64, f64)>,
    /// How far the pick's earlier forecasts near this hour were from where their days ended, as
    /// a share of what those cost, on average: the record that it was said by. None until a
    /// moment near this hour was scored.
    pub typical_miss: Option<f64>,
    /// How many earlier days it goes by.
    pub days: u32,
}

/// Why nothing is said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Silent {
    /// Some of today's requests have no known price: the day costs more than anyone can say.
    Unpriced,
    /// Too little has been spent today to tell it from another day.
    Early,
    /// Too few earlier days to go by, or to have a record near this hour.
    FirstDays,
    /// Near this hour, the pick is the pace so far carried on to midnight, or its record did
    /// not miss a fifth less so far than the pace would have.
    NoBetterThanPace,
}

/// A moment of a day that is over, with what each rule said then.
#[derive(Debug, Clone, PartialEq)]
pub struct DayMoment {
    pub day: Day,
    /// Of the day gone.
    pub share: f64,
    /// Spent by then, and by midnight, in dollars.
    pub level: f64,
    pub truth: f64,
    pub answer: DayAnswer,
}

/// What the rules go by: every earlier day on which something was spent, and what each rule
/// said at its moments. Made from the days in order, and taken on by one more after each
/// midnight.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DayHistory {
    table: Table,
    /// The last day taken in.
    last: Option<Day>,
}

impl DayHistory {
    /// Of `days`, in any order: each one once.
    pub fn of(days: &[SpentDay]) -> Self {
        let mut history = Self::default();
        let mut sorted: Vec<&SpentDay> = days.iter().collect();
        sorted.sort_by_key(|it| it.day);
        for day in sorted {
            history.add(day);
        }
        history
    }

    /// The last day taken in.
    pub fn last(&self) -> Option<Day> {
        self.last
    }

    /// Takes in `day`, which is to be after every one taken in so far: what each rule said at
    /// its moments, from the days before it. Nothing, and nothing changed, of a day that is not
    /// after them. A day whose cost tells nothing, as nothing was spent or something has no
    /// price, is scored and looked at never.
    pub fn add(&mut self, day: &SpentDay) -> Vec<DayMoment> {
        if self.last.is_some_and(|last| day.day <= last) {
            return vec![];
        }
        self.last = Some(day.day);
        if !day.is_known() {
            return vec![];
        }
        let truth = day.total();
        let mut moments = Vec::with_capacity(GRID - 1);
        for nth in 1..GRID {
            let share = grid(nth);
            let now = rules::Now::of(&self.table, day, share, day.by(share));
            let answer = rules::answer(&self.table, &now);
            moments.push((nth, now, answer));
        }
        let scored = moments
            .iter()
            .map(|(_, now, answer)| DayMoment {
                day: day.day,
                share: now.share,
                level: now.level,
                truth,
                answer: answer.clone(),
            })
            .collect();
        self.table.add(day, moments);
        scored
    }

    /// Of `today` at `share` of it, from the days taken in, which are to be before it: what it
    /// spent so far is all of it that was spent by now.
    pub fn forecast(&self, today: &SpentDay, share: f64) -> DayForecast {
        let silent = |why| DayForecast {
            said: Err(why),
            answer: None,
        };
        if today.unpriced {
            return silent(Silent::Unpriced);
        }
        if self.last.is_some_and(|last| last >= today.day) || !(0.0..1.0).contains(&share) {
            return silent(Silent::FirstDays);
        }
        let now = rules::Now::of(&self.table, today, share, today.total());
        if rules::is_early(&now) {
            return silent(Silent::Early);
        }
        let answer = rules::answer(&self.table, &now);
        let said = if answer.day_one || !answer.has_record {
            Err(Silent::FirstDays)
        } else if !answer.shown {
            Err(Silent::NoBetterThanPace)
        } else {
            // The pick's own misses: where it is said, the chosen is the pick, and the chosen's
            // record is the pace's wherever it was not said.
            let range = answer.range(DayRule::Picked).map(|(low, high)| {
                let usd = answer.of(DayRule::Chosen);
                (low.min(usd), high.max(usd))
            });
            Ok(AtMidnight {
                usd: answer.of(DayRule::Chosen),
                by: answer.chosen,
                range,
                typical_miss: rules::typical_miss(&self.table, &now, DayRule::Picked),
                days: answer.days,
            })
        };
        DayForecast {
            said,
            answer: Some(answer),
        }
    }

    /// What it takes, in bytes.
    pub fn bytes(&self) -> usize {
        self.table.bytes()
    }
}

/// Every moment of every day of `days`, the oldest first, and what each rule said then from
/// the days before it.
pub fn day_replay(days: &[SpentDay]) -> Vec<DayMoment> {
    let mut history = DayHistory::default();
    let mut sorted: Vec<&SpentDay> = days.iter().collect();
    sorted.sort_by_key(|it| it.day);
    sorted
        .into_iter()
        .flat_map(|day| history.add(day))
        .collect()
}

/// The share of the day at which moment `nth` of the grid is.
fn grid(nth: usize) -> f64 {
    nth as f64 / GRID as f64
}

/// One earlier day.
#[derive(Debug, Clone, PartialEq)]
struct Done {
    /// Its place among the days taken in.
    nth: u32,
    spent: SpentDay,
}

/// What the rules said at one moment of an earlier day.
#[derive(Debug, Clone, PartialEq)]
struct Record {
    nth: u32,
    level: f64,
    rise: f64,
    weekend: bool,
    truth: f64,
    values: [f64; DayRule::ALL.len()],
}

impl Record {
    /// Of `rule`, as a share of what the day cost.
    fn miss(&self, rule: DayRule) -> f64 {
        (self.values[rule.index()] - self.truth).abs() / self.truth
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Table {
    /// The newest days taken in, the oldest first: [`LOOKED_AT`] half-lives of them.
    done: VecDeque<Done>,
    count: u32,
    /// Of the newest days, what each cost: [`LAST`] of them.
    ends: VecDeque<f64>,
    /// By the moment of the grid: the newest records, oldest first.
    by_moment: Vec<VecDeque<Record>>,
    /// By the moment of the grid: every rule's misses, as shares of the day, each counting
    /// half as much every [`HALF_LIFE`] days.
    misses: Vec<Decayed>,
    /// By rule: how much of its earlier misses its range is to hold, as it stands now.
    levels: [f64; DayRule::ALL.len()],
}

impl Default for Table {
    fn default() -> Self {
        Self {
            done: VecDeque::new(),
            count: 0,
            ends: VecDeque::new(),
            by_moment: vec![VecDeque::new(); GRID],
            misses: vec![Decayed::default(); GRID],
            levels: [RANGE_HOLDS; DayRule::ALL.len()],
        }
    }
}

impl Table {
    fn age_weight(&self, nth: u32, half_life: f64) -> f64 {
        let age = f64::from(self.count - 1 - nth);
        (-age / half_life).exp2()
    }

    /// The moments of the grid within `band` of `share`.
    fn moments_near(share: f64, band: f64) -> impl Iterator<Item = usize> {
        (1..GRID).filter(move |nth| (grid(*nth) - share).abs() < band)
    }

    /// Of one moment of the grid, the newest first.
    fn records_at(&self, nth: usize) -> impl Iterator<Item = &Record> {
        self.by_moment[nth].iter().rev()
    }

    /// What a usual day costs: the middle of the newest ones.
    fn usual(&self) -> Option<f64> {
        let mut ends: Vec<(f64, f64)> = self.ends.iter().map(|end| (*end, 1.0)).collect();
        crate::rules::middle(&mut ends)
    }

    fn add(&mut self, day: &SpentDay, moments: Vec<(usize, rules::Now, DayAnswer)>) {
        let (nth, truth) = (self.count, day.total());
        // Of a moment at which nothing is said, nothing is learnt.
        for (grid, now, answer) in moments.into_iter().filter(|(_, _, it)| !it.early) {
            for (level, range) in self.levels.iter_mut().zip(&answer.ranges) {
                let Some((low, high)) = range else {
                    continue;
                };
                let held = (low - 1e-9..=high + 1e-9).contains(&truth);
                let off = f64::from(u8::from(held)) - RANGE_HOLDS;
                *level = (*level - RANGE_GAIN * off).clamp(0.5, 0.99);
            }
            let record = Record {
                nth,
                level: now.level,
                rise: now.rise,
                weekend: now.weekend,
                truth,
                values: answer.values,
            };
            self.misses[grid].add(nth, &DayRule::ALL.map(|rule| record.miss(rule)));
            let at = &mut self.by_moment[grid];
            at.push_back(record);
            if at.len() > MOST_MISSES {
                at.pop_front();
            }
        }
        self.done.push_back(Done {
            nth,
            spent: day.clone(),
        });
        if self.done.len() > (LOOKED_AT * HALF_LIFE) as usize {
            self.done.pop_front();
        }
        self.ends.push_back(truth);
        if self.ends.len() > LAST {
            self.ends.pop_front();
        }
        self.count += 1;
    }

    fn bytes(&self) -> usize {
        let done: usize = self.done.iter().map(|it| it.spent.bytes()).sum();
        let records: usize = self.by_moment.iter().map(VecDeque::len).sum();
        done + records * size_of::<Record>() + self.misses.len() * size_of::<Decayed>()
    }
}

/// Every rule's misses at one moment of the grid, added up as days end: each counts half as
/// much for every [`HALF_LIFE`] days that ended after it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Decayed {
    nth: u32,
    misses: [f64; DayRule::ALL.len()],
    /// How many days were scored at it, decayed as the misses are: what they are the sum of.
    days: f64,
}

impl Decayed {
    fn add(&mut self, nth: u32, misses: &[f64; DayRule::ALL.len()]) {
        let kept = 0.5_f64.powf(f64::from(nth - self.nth) / HALF_LIFE);
        for (sum, miss) in self.misses.iter_mut().zip(misses) {
            *sum = *sum * kept + miss;
        }
        self.days = self.days * kept + 1.0;
        self.nth = nth;
    }

    /// The sums as they stand once `count` days were taken in: each moment is added to only on
    /// the days it was scored at, so the sums of two moments are decayed to different days
    /// until they are read.
    fn after(&self, count: u32) -> [f64; DayRule::ALL.len()] {
        let kept = self.kept(count);
        self.misses.map(|sum| sum * kept)
    }

    /// The days that [`Decayed::after`] is the sum of, as they stand then.
    fn days_after(&self, count: u32) -> f64 {
        self.days * self.kept(count)
    }

    fn kept(&self, count: u32) -> f64 {
        let newest = count.saturating_sub(1).max(self.nth);
        0.5_f64.powf(f64::from(newest - self.nth) / HALF_LIFE)
    }
}
