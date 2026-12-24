//! Where a calendar month's spend will stand at its end, worked out from what this person spent
//! on the days before: a pure function of what each day cost by each quarter of an hour, which
//! stores nothing.
//!
//! **The rules.** What was spent so far this month, and the rest of it at some rate: the pace of
//! the month so far ("the average pace", the simple rule every forecast here has to beat), what
//! a day of the last four or the last two weeks cost, or what each kind of day cost lately,
//! weekends and days of work apart, for each day that is left. What is left of today is the
//! share of a day that the days before spent after this hour: at noon of one who works in the
//! morning, little.
//!
//! **Any thirty days are a month to learn from.** A person has had a handful of calendar months,
//! and a month's end comes once a month: too few to tell which rule does best where. But a
//! person's work does not know where a month begins. So every rule is asked at noon of every day
//! of every thirty days in a row that are over, from each day on, with only the days before that
//! noon, and its miss counted as a share of what the thirty days cost. Of the moments near this
//! share of the month, the newest counting most, the rule that missed least is picked.
//!
//! **The pick is said only where its own record near this share of a month is a fifth better
//! than that of the average pace, and it missed less than the pace at two in three of those
//! moments**: elsewhere nothing is, and the answer says why. The fifth is the day forecast's
//! ([`crate::DayHistory`]), the two in three what the limits ask of a claim that one may be
//! reached. Thirty days that began a day apart share all but one day, so the record is of
//! about as many months as there were, and a mean a fifth better came, on days 6 to 10 of a
//! month, of a few months in which the pace was far off: said there, the pick missed more than
//! the pace did. Asked to win at two in three as well, it was said in the first days of a month,
//! where the pace knows least. From then on the pace was as good as any rule, and nothing is
//! said.
//!
//! The range is the pick's own: the narrowest one that held so much of its earlier misses near
//! this share of the month, as how many times what it said the month cost, once there are two
//! months of such thirty days. Only a range that is said is given, and the moments at which one
//! is said are those where the pace knows least, which are the harder ones: so how much it holds
//! follows how often the ranges said near this share held, that four in five do, once for each
//! thirty days.
//!
//! A day on which some request has no known price cost more than its sum says. Thirty days with
//! one such day are not scored, its cost is not counted in any rate, and of a month with one
//! nothing is said: a price that is missing is not one of $0. A day on which nothing was used,
//! from the first one on which something was, is a day that cost nothing.

mod rules;

#[cfg(test)]
mod tests;

use std::collections::VecDeque;

use pacer_domain::{Day, Month};

use crate::days::SpentDay;

pub use rules::{MONTH_CHOSEN_FROM, MonthAnswer, MonthRule};

// The constants, chosen on 2026-12-23 and 24 on a copy of one person's history made on
// 2026-12-22, by the replay (`pacer forecast-replay --month`): eight calendar months, and so too
// few to choose much by. Most are the day forecast's. On 2026-12-23 they were chosen on the
// months that ended before 2026-10-01; on 2026-12-24 the two in three, the record of two months
// and a range that follows those said were chosen looking at every month there was, as the
// record of the first choice was said on days 6 to 10 where the pace did better. So no month
// before [`MONTHS_FROZEN`] was held out of them, and only thirty days that end from then on, and
// calendar months from January 2027, prove anything.

/// From when on days count as proof: 2026-12-23.
pub const MONTHS_FROZEN: Day = Day(20_810);

/// The months that are learnt from are so many days in a row.
const WINDOW: usize = 30;
/// "The last two weeks" and "the last four weeks". Of one week, a busy one or a quiet one
/// decided too much: the range held two in three where it was to hold four in five.
const WEEK: usize = 14;
const WEEKS: usize = 28;
/// A day counts half as much as one so many days later, in what a kind of day cost lately.
const KIND_HALF_LIFE: f64 = 14.0;
/// Days kept to work out the rates from: so many half-lives of them.
const KEPT: usize = WINDOW + 10 * KIND_HALF_LIFE as usize;
/// The pick is said only where its record near this share of the month missed at least this
/// much less than the average pace's, as for a day's spend; and where it missed less than the
/// pace at so many of those moments, as the limits ask of a claim that one may be reached. With
/// a fifth alone, what was said on days 6 to 10 missed more than the pace; at three in five as
/// well, too; at three in four nothing was said of all accounts together.
const BETTER_BY: f64 = 0.2;
const WINS: f64 = 2.0 / 3.0;
/// Thirty days count half as much as those that ended so many days later, in the record that
/// tells whether the pick beat the pace.
const HALF_LIFE: f64 = 60.0;
/// The chooser goes by the misses within this much of now's share of the month, once there are
/// so many thirty days of them, the newest counting half as much every so many days. Thirty days
/// that began a day apart share all but one: sixty of them are about two months, as for the
/// range.
const CHOOSER_BAND: f64 = 0.1;
const RECORD: usize = 60;
const PICK_HALF_LIFE: f64 = 30.0;
/// The range: of the misses within this much of now's share of the month, what share it holds,
/// from how many thirty days on, and of how many at most, the newest; and how far one range said
/// holding, or not, moves how much the next hold. At 0.05 they were wider, and held no more.
const BAND: f64 = 0.05;
const RANGE_HOLDS: f64 = 0.8;
const RANGE_WINDOWS: usize = 60;
const MOST_WINDOWS: usize = 180;
const RANGE_GAIN: f64 = 0.02;

/// Where this month's spend will stand when it ends.
#[derive(Debug, Clone, PartialEq)]
pub struct MonthForecast {
    /// Nothing where nothing is to be said, and why.
    pub said: Result<AtMonthEnd, MonthSilent>,
    /// What every rule said, where they were asked.
    pub answer: Option<MonthAnswer>,
    /// What this month cost so far, of the requests with a price, and that carried on at the
    /// same pace to its end, in dollars: there whenever anything was asked.
    pub spent: f64,
    pub pace: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtMonthEnd {
    /// In dollars, never under what was spent so far.
    pub usd: f64,
    /// The rule it went by.
    pub by: MonthRule,
    /// Four in five of the pick's earlier forecasts near this share of a month ended within
    /// theirs: once there are enough of them.
    pub range: Option<(f64, f64)>,
    /// How far the pick's earlier forecasts near this share of a month were from where their
    /// thirty days ended, as a share of what those cost, on average: the record it was said by.
    pub typical_miss: Option<f64>,
}

/// Why nothing is said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MonthSilent {
    /// Some request of this month has no known price: the month costs more than anyone can say.
    Unpriced,
    /// Too few earlier days to go by, or to have a record near this share of a month: about
    /// three months of them, as the first thirty days are over after one.
    FirstMonths,
    /// Near this share of a month, the pick is the average pace, or it did not miss a fifth less
    /// so far than the pace would have, or not less than it at two in three of those moments.
    NoBetterThanPace,
}

/// A moment of a month, or of thirty days, that is over, with what each rule said then.
#[derive(Debug, Clone, PartialEq)]
pub struct MonthMoment {
    /// The calendar month; none for thirty days from any day on.
    pub month: Option<Month>,
    /// Its last day.
    pub ends: Day,
    /// Which of its days it is at noon of, from 0.
    pub nth: usize,
    /// Of the month gone.
    pub share: f64,
    /// Spent by then, and by the end, in dollars.
    pub level: f64,
    pub truth: f64,
    pub answer: MonthAnswer,
}

/// What a day cost lately: in dollars, of the days with every price known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rates {
    pub week: f64,
    pub weeks: f64,
    /// Days of work, and weekends.
    pub kind: [f64; 2],
    /// Of what a day cost, the share that came after this hour.
    pub rest: f64,
}

/// Thirty days that are not over yet, and what each rule said at each of their noons so far.
#[derive(Debug, Clone, PartialEq)]
struct Open {
    from: Day,
    /// Of the days of it that are over.
    spent: f64,
    priced: bool,
    answers: Vec<MonthAnswer>,
}

/// What the rules said at noon of one day of thirty that are over.
#[derive(Debug, Clone, PartialEq)]
struct Record {
    /// Its place among the thirty days scored.
    nth: u32,
    truth: f64,
    values: [f64; MonthRule::ALL.len()],
}

impl Record {
    /// Of `rule`, as a share of what the thirty days cost.
    fn miss(&self, rule: MonthRule) -> f64 {
        (self.values[rule.index()] - self.truth).abs() / self.truth
    }
}

/// Every rule's misses at one noon of thirty days, added up as each thirty days end, and how
/// often the pick missed less than the pace: each counts half as much for every [`HALF_LIFE`]
/// thirty days that ended after it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Decayed {
    nth: u32,
    pub misses: [f64; MonthRule::ALL.len()],
    /// At how many of them the pick missed less than the pace, a tie counting half, and how many
    /// there were.
    pub wins: f64,
    pub moments: f64,
}

impl Decayed {
    fn add(&mut self, nth: u32, misses: &[f64; MonthRule::ALL.len()]) {
        let kept = 0.5_f64.powf(f64::from(nth - self.nth) / HALF_LIFE);
        for (sum, miss) in self.misses.iter_mut().zip(misses) {
            *sum = *sum * kept + miss;
        }
        let (picked, pace) = (
            misses[MonthRule::Picked.index()],
            misses[MonthRule::Pace.index()],
        );
        // Misses of less than a billionth apart are the same: the rounding of the dollars.
        let win = match picked - pace {
            apart if apart < -1e-9 => 1.0,
            apart if apart > 1e-9 => 0.0,
            _ => 0.5,
        };
        self.wins = self.wins * kept + win;
        self.moments = self.moments * kept + 1.0;
        self.nth = nth;
    }

    /// As it stands once `count` thirty days were scored: each noon is added to as each thirty
    /// days end, so all are decayed to the same newest one when read.
    pub fn after(&self, count: u32) -> Self {
        let newest = count.saturating_sub(1).max(self.nth);
        let kept = 0.5_f64.powf(f64::from(newest - self.nth) / HALF_LIFE);
        Self {
            nth: newest,
            misses: self.misses.map(|sum| sum * kept),
            wins: self.wins * kept,
            moments: self.moments * kept,
        }
    }
}

/// What the rules go by: the newest days, and what each rule said at the noons of every thirty
/// days that are over. Made from the days in order, and taken on by one more after each
/// midnight.
#[derive(Debug, Clone, PartialEq)]
pub struct MonthHistory {
    /// The newest days, the oldest first: [`KEPT`] of them.
    kept: VecDeque<SpentDay>,
    open: VecDeque<Open>,
    /// How many thirty days were scored.
    count: u32,
    /// By the day of the thirty, from 0: the newest records, oldest first.
    by_noon: Vec<VecDeque<Record>>,
    misses: Vec<Decayed>,
    /// By the day of the thirty: how much of the pick's earlier misses its range is to hold,
    /// as it stands now.
    levels: Vec<f64>,
}

impl Default for MonthHistory {
    fn default() -> Self {
        Self {
            kept: VecDeque::new(),
            open: VecDeque::new(),
            count: 0,
            by_noon: vec![VecDeque::new(); WINDOW],
            misses: vec![Decayed::default(); WINDOW],
            levels: vec![RANGE_HOLDS; WINDOW],
        }
    }
}

impl MonthHistory {
    /// Of the days before `until`, in any order, each one once: from the first on which
    /// anything was spent, with nothing spent on any that is not among them.
    pub fn of(days: &[SpentDay], until: Day) -> Self {
        let mut history = Self::default();
        let mut sorted: Vec<&SpentDay> = days.iter().filter(|it| it.day < until).collect();
        sorted.sort_by_key(|it| it.day);
        for day in sorted {
            history.add(day);
        }
        history.fill_until(until);
        history
    }

    /// The last day taken in.
    pub fn last(&self) -> Option<Day> {
        self.kept.back().map(|it| it.day)
    }

    /// Takes in `day`, which is to be after every one taken in so far, and every day between
    /// as one that cost nothing; nothing before the first day on which anything was spent.
    /// Returns the moments of the thirty days that ended with it, if they were scored.
    pub fn add(&mut self, day: &SpentDay) -> Vec<MonthMoment> {
        let Some(last) = self.last() else {
            if day.total() <= 0.0 && !day.unpriced {
                return vec![];
            }
            return self.take(day);
        };
        if day.day <= last {
            return vec![];
        }
        let mut moments = vec![];
        for nothing in last.0 + 1..day.day.0 {
            moments.extend(self.take(&SpentDay::nothing(Day(nothing))));
        }
        moments.extend(self.take(day));
        moments
    }

    /// Takes in every day before `until` that is not, as one that cost nothing.
    pub fn fill_until(&mut self, until: Day) {
        if let Some(last) = self.last() {
            for nothing in last.0 + 1..until.0 {
                self.take(&SpentDay::nothing(Day(nothing)));
            }
        }
    }

    fn take(&mut self, day: &SpentDay) -> Vec<MonthMoment> {
        let rates = Rates::of(self.kept.iter().rev(), 0.5);
        self.open.push_back(Open {
            from: day.day,
            spent: 0.0,
            priced: true,
            answers: Vec::with_capacity(WINDOW),
        });
        // Each at noon of this day, with only what was spent before it.
        let answers: Vec<MonthAnswer> = self
            .open
            .iter()
            .map(|open| {
                let at = usize::try_from(day.day.0 - open.from.0).unwrap_or(0);
                let spent = open.spent + day.by(0.5);
                rules::answer(
                    self,
                    &rules::Now::of(open.from, WINDOW, at, 0.5, spent, rates),
                )
            })
            .collect();
        for (open, answer) in self.open.iter_mut().zip(answers) {
            open.answers.push(answer);
            open.spent += day.total();
            open.priced &= !day.unpriced;
        }
        self.kept.push_back(day.clone());
        if self.kept.len() > KEPT {
            self.kept.pop_front();
        }
        let ended = self
            .open
            .front()
            .is_some_and(|it| it.answers.len() == WINDOW);
        let Some(open) = ended.then(|| self.open.pop_front()).flatten() else {
            return vec![];
        };
        if !open.priced || open.spent <= 0.0 {
            return vec![];
        }
        self.score(open, day.day)
    }

    /// The thirty days of `open` ended on `ends`: what each rule said at each noon is scored.
    fn score(&mut self, open: Open, ends: Day) -> Vec<MonthMoment> {
        let (nth, truth) = (self.count, open.spent);
        let mut moments = Vec::with_capacity(WINDOW);
        for (at, answer) in open.answers.into_iter().enumerate() {
            // Only a range that is said is given, and the moments at which one is said are the
            // harder ones, as the pace missed most there: held to four in five at every moment,
            // those said held seven in ten.
            if let Some((low, high)) = answer.range.filter(|_| answer.shown) {
                let held = (low - 1e-9..=high + 1e-9).contains(&truth);
                let off = f64::from(u8::from(held)) - RANGE_HOLDS;
                let level = &mut self.levels[at];
                *level = (*level - RANGE_GAIN * off).clamp(0.5, 0.99);
            }
            let record = Record {
                nth,
                truth,
                values: answer.values,
            };
            self.misses[at].add(nth, &MonthRule::ALL.map(|rule| record.miss(rule)));
            let records = &mut self.by_noon[at];
            records.push_back(record);
            if records.len() > MOST_WINDOWS {
                records.pop_front();
            }
            moments.push(MonthMoment {
                month: None,
                ends,
                nth: at,
                share: noon(at, WINDOW),
                level: answer.level,
                truth,
                answer,
            });
        }
        self.count += 1;
        moments
    }

    /// Of this month at `share` of `today`, from the days taken in, which are to be every day
    /// before it: what it spent so far is all of it that was spent by now.
    pub fn forecast(&self, today: &SpentDay, share: f64) -> MonthForecast {
        let month = today.day.month();
        let (first, length) = (month.first_day(), month.days());
        let this_month = self.kept.iter().filter(|it| it.day >= first);
        let (mut spent, mut unpriced) = (today.total(), today.unpriced);
        for kept in this_month {
            spent += kept.total();
            unpriced |= kept.unpriced;
        }
        let at = usize::try_from(today.day.0 - first.0).unwrap_or(0);
        let share = share.clamp(0.0, 1.0);
        let rates = Rates::of(self.kept.iter().rev(), share);
        let now = rules::Now::of(first, length, at, share, spent, rates);
        let silent = |why| MonthForecast {
            said: Err(why),
            answer: None,
            spent,
            pace: now.pace(),
        };
        if unpriced {
            return silent(MonthSilent::Unpriced);
        }
        let follows = self.last().is_some_and(|last| last.0 + 1 == today.day.0);
        if !follows || !(0.0..1.0).contains(&share) {
            return silent(MonthSilent::FirstMonths);
        }
        let answer = rules::answer(self, &now);
        let said = if answer.no_days || !answer.has_record {
            Err(MonthSilent::FirstMonths)
        } else if !answer.shown {
            Err(MonthSilent::NoBetterThanPace)
        } else {
            let usd = answer.of(MonthRule::Chosen);
            Ok(AtMonthEnd {
                usd,
                by: answer.chosen,
                range: answer
                    .range
                    .map(|(low, high)| (low.min(usd), high.max(usd))),
                typical_miss: rules::typical_miss(self, &now, MonthRule::Picked),
            })
        };
        MonthForecast {
            said,
            answer: Some(answer),
            spent,
            pace: now.pace(),
        }
    }

    /// What it takes, in bytes.
    pub fn bytes(&self) -> usize {
        let kept: usize = self.kept.iter().map(SpentDay::bytes).sum();
        let open: usize = self.open.iter().map(|it| it.answers.len()).sum();
        let records: usize = self.by_noon.iter().map(VecDeque::len).sum();
        kept + open * size_of::<MonthAnswer>() + records * size_of::<Record>()
    }

    /// The records near `share` of thirty days: of each noon within `band` of it, the newest
    /// [`MOST_WINDOWS`].
    fn noons_near(share: f64, band: f64) -> impl Iterator<Item = usize> {
        #[allow(clippy::cast_precision_loss)]
        (0..WINDOW).filter(move |at| ((*at as f64 + 0.5) / WINDOW as f64 - share).abs() < band)
    }

    fn age_weight(&self, nth: u32, half_life: f64) -> f64 {
        let age = f64::from(self.count.saturating_sub(1).saturating_sub(nth));
        (-age / half_life).exp2()
    }
}

/// The share of a month of `length` days gone at noon of its day `at`, from 0.
#[allow(clippy::cast_precision_loss)]
fn noon(at: usize, length: usize) -> f64 {
    (at as f64 + 0.5) / length as f64
}

/// Every calendar month of `days` that is over and whose every day is known, at noon of each of
/// its days, with what each rule said then from the days before; and every thirty days in a row,
/// as the forecast scores them for itself. The oldest first.
pub fn month_replay(days: &[SpentDay]) -> (Vec<MonthMoment>, Vec<MonthMoment>) {
    let by_day: std::collections::BTreeMap<Day, &SpentDay> =
        days.iter().map(|it| (it.day, it)).collect();
    let (Some(first), Some(last)) = (by_day.keys().next(), by_day.keys().next_back()) else {
        return (vec![], vec![]);
    };
    let mut history = MonthHistory::default();
    let (mut months, mut windows) = (vec![], vec![]);
    // Of the month that is going on, if it began after the first day.
    let mut month: Option<(Vec<MonthMoment>, bool)> = None;
    for day in first.0..=last.0 {
        let day = Day(day);
        let nothing = SpentDay::nothing(day);
        let spent = by_day.get(&day).copied().unwrap_or(&nothing);
        let (first_day, length) = (day.month().first_day(), day.month().days());
        if day == first_day && day > *first {
            month = Some((vec![], true));
        }
        if let Some((moments, whole)) = &mut month {
            let forecast = history.forecast(&spent.until(0.5), 0.5);
            *whole &= !spent.unpriced;
            if let Some(answer) = forecast.answer {
                let at = usize::try_from(day.0 - first_day.0).unwrap_or(0);
                moments.push(MonthMoment {
                    month: Some(day.month()),
                    ends: Day(first_day.0 + length as i64 - 1),
                    nth: at,
                    share: noon(at, length),
                    level: answer.level,
                    truth: 0.0,
                    answer,
                });
            } else {
                *whole = false;
            }
        }
        windows.extend(history.add(spent));
        let ends = Day(first_day.0 + length as i64 - 1);
        if day == ends
            && let Some((moments, whole)) = month.take()
            && whole
        {
            let truth: f64 = (first_day.0..=ends.0)
                .filter_map(|it| by_day.get(&Day(it)).map(|it| it.total()))
                .sum();
            if truth > 0.0 {
                months.extend(moments.into_iter().map(|it| MonthMoment { truth, ..it }));
            }
        }
    }
    (months, windows)
}
