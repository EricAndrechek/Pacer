//! Where a limit will stand when it resets, worked out from what this person's limits did
//! before: a pure function of facts and the clock, which stores nothing.
//!
//! **Past moments** (design A of the study behind it). Finished windows of the same limit are
//! looked at the same share of the window. Each is weighed by how much it looked like now:
//! the share gone, the level, how much it rose lately, and for a window shorter than a day the
//! hour on the clock. Newer windows count more, and those of the person's other accounts less.
//! The net is widened until about a dozen moments' worth are in it, twice at most: past that,
//! moments that do not look like now say less than none. The answer is the middle of "the
//! level now, and what was added after each of them", never under the level and never over the
//! whole limit. From half the window on, more and more of the pace of its last tenth is taken
//! in, all of it at the end: what a window does near its end, the moments of other weeks say
//! least well.
//!
//! **Chosen by record.** That, past moments alone, "ends where my last eight ended", "stays
//! where it is" and the average pace are each scored at every moment of every window of the
//! same length that is over. Of the moments near this share of the window, each weighed by
//! how much it looked like now and the newest counting most, the rule that missed least is
//! picked. The pick is said where picking has missed less so far than the first of them, near
//! this share of the window; elsewhere, the first. One person uses up each login before the
//! next, another never comes near the end of one: the record tells which, and nothing here
//! names either.
//!
//! With nothing to go by, it is the pace so far, said as such. In the first tenth of a window
//! nothing is said, as too little has happened to tell one window from another.
//!
//! No window is named here. Everything is a share of the window's own length, so a limit of
//! hours, of a week, of one model or of a calendar day is the same code.
//!
//! The range is the rule's own: the narrowest one that would have held so much of its earlier
//! misses at that share of the window, the newer counting more, once there are enough of
//! them. How much follows how often its ranges held so far, so that four in five did.
//!
//! **A day's spend** ([`DayHistory`]) is the same method for where a calendar day's dollars
//! end at midnight, with what makes that other than a limit: no cap, misses as a share of what
//! the day cost, and a pick that is said only where it beat the pace so far on this person's
//! own days near this hour.
//! **Pacer 0.9's curve fits** are asked too, each through the readings of the open window so
//! far ([`Rule::FITS`]), and so are rules worked out elsewhere and handed in ([`Foreign`]). A
//! rule with nothing to say at a moment is not scored there ([`Answer::had`]).
//!
//! **A month's spend** ([`MonthHistory`]) is said as a day's is, where it beat the pace of the
//! month so far near this share of a month, by a fifth and at two in three of the moments: what
//! was spent so far, and what is left of the month at what such days cost lately. It learns from
//! every thirty days in a row, as a person has had too few calendar months to learn from.

mod claims;
mod days;
mod diurnal;
mod fits;
mod foreign;
mod months;
pub mod now;
mod rules;
mod spend;
mod table;
mod windows;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use pacer_domain::{AccountId, Day, UtcMs, Zone};

pub use claims::{MARGIN, Said, Score, Withheld};
pub use days::{
    AtMidnight, DAY_CHOSEN_FROM, DAYS_FROZEN, DayAnswer, DayForecast, DayHistory, DayMoment,
    DayRule, QUARTERS, Silent, SpentDay, day_replay,
};
pub use foreign::{Foreign, Value};
pub use months::{
    AtMonthEnd, MONTH_CHOSEN_FROM, MONTHS_FROZEN, MonthAnswer, MonthForecast, MonthHistory,
    MonthMoment, MonthRule, MonthSilent, month_replay,
};
pub use rules::{Answer, CHOSEN_FROM, Rule};
pub use spend::{Family, Spend, Spent};
pub use table::Moment;
pub use windows::Series;

use crate::spend::{Activity, Grid};
use crate::table::Walk;
use crate::windows::Mark;

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

// The constants, chosen on 2026-12-22 and 23 (UTC) on a copy of history made on 2026-12-22.
// Every window that reset before 2026-12-23 00:00 UTC was seen while they were chosen, so only
// windows that reset after that prove anything.

/// From when on they count as proof.
pub const FROZEN: UtcMs = UtcMs(1_797_984_000_000);

/// Nothing is said in the first tenth of a window.
const FIRST: f64 = 0.1;
/// Snapshots of a finished window at each twelfth of it.
const GRID: usize = 12;
/// Past moments are looked at within this much of now's share of the window.
const BAND: f64 = 0.08;
/// How many moments' worth the net is widened to.
const WANTED: f64 = 12.0;
/// How far apart, in percents of the limit and in hours, two moments still look alike.
const LEVEL_POINTS: f64 = 6.0;
const RISE_POINTS: f64 = 3.0;
const HOURS_APART: f64 = 2.0;
/// "Lately": the last tenth of the window.
const RECENT: f64 = 0.1;
/// The net is this much wider at each step, and is widened so many times at most. With no
/// end to it, weekly limits missed by twice as much: they mostly end full, and the moments
/// that ended full from far below now said that this one would too.
const WIDER: f64 = 1.5;
const STEPS: i32 = 2;
/// The pace of the last tenth is taken in from this share of the window on.
const RECENT_FROM: f64 = 0.5;
/// A window counts half as much as one that ended so many windows of its limit later. By
/// count, not by time: measured on 2026-12-22, ageing by time missed more for 5-hour limits
/// at every half-life tried, and so did ageing an account's windows by how long it rested.
/// So the last windows of an account nobody used for months count as if they were recent.
const HALF_LIFE: f64 = 24.0;
/// Windows of a limit that so many half-lives of newer ones followed count for less than a
/// thousandth, and are not looked at: so an answer takes as long after years as after months.
const LOOKED_AT: f64 = 10.0;
/// What a window of another account of the same person counts.
const OTHER_ACCOUNT: f64 = 0.3;
/// "Ends where my last eight ended."
const LAST: usize = 8;
/// The chooser goes by the misses within this much of now's share of the window, and only
/// once there are so many of them.
const CHOOSER_BAND: f64 = 0.25;
const RECORD: usize = 12;
/// What the pick goes by counts half as much every so many windows of its limit, and it
/// picks once there are so many moments' worth like now. Chosen on 2026-12-22, with the
/// rest frozen: 4 to 6 windows, and 3 moments' worth, did as well as each other.
const PICK_HALF_LIFE: f64 = 6.0;
const PICK_MASS: f64 = 3.0;
/// The range: what share of the earlier misses it holds, from how many on, and of how many
/// at most, the newest. Of those of moments that rose lately, or did not, as now, once there
/// are enough of them: a limit nobody is using misses little.
const RANGE_HOLDS: f64 = 0.8;
const RANGE_MISSES: usize = 40;
const MOST_MISSES: usize = 200;
/// How far one moment's range holding, or not, moves how much the next ranges hold. Chosen on
/// 2026-12-22: 0.005 to 0.02 held 80–85% on every kind of limit in both stretches of history.
const RANGE_GAIN: f64 = 0.01;

/// What [`forecast`] answers with.
pub const KEPT: Rule = Rule::Chosen;

/// What the rules go by besides the readings: whose each series is, in their order, and what
/// each account spent and rules worked out elsewhere said of it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Besides {
    /// Of each series, in their order: none past the end.
    pub accounts: Vec<Option<AccountId>>,
    pub spend: Spend,
    pub foreign: Arc<Foreign>,
}

/// [`Besides`], as the rules read it: made once, in the zone of the walk. Of what was spent,
/// only when anything was ([`Activity`]): that is all a rule reads of it.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct By {
    /// Of each series, in their order: none past the end.
    accounts: Arc<[Option<AccountId>]>,
    /// Of each series' account.
    activity: Arc<[Option<Activity>]>,
    foreign: Arc<Foreign>,
}

impl By {
    pub fn of(besides: &Besides, zone: &Zone) -> Self {
        let accounts: Arc<[Option<AccountId>]> = besides.accounts.clone().into();
        Self {
            activity: Self::activity(&accounts, &besides.spend, zone),
            accounts,
            foreign: besides.foreign.clone(),
        }
    }

    fn activity(
        accounts: &[Option<AccountId>],
        spend: &Spend,
        zone: &Zone,
    ) -> Arc<[Option<Activity>]> {
        let of = |account: &Option<AccountId>| Activity::of(spend.of(account.as_ref()?), zone);
        accounts.iter().map(of).collect()
    }

    /// Whose the series at `place` is.
    pub fn account(&self, place: usize) -> Option<&AccountId> {
        self.accounts.get(place)?.as_ref()
    }

    /// How often its account used anything at each weekday and hour before `today`.
    pub fn prior(&self, place: usize, today: Day) -> Option<Grid> {
        self.activity.get(place)?.as_ref()?.grid(today)
    }

    pub fn foreign(&self) -> &Foreign {
        &self.foreign
    }

    pub fn bytes(&self) -> usize {
        let accounts = self.accounts.len() * size_of::<Option<AccountId>>()
            + self
                .accounts
                .iter()
                .flatten()
                .map(|it| it.as_str().len())
                .sum::<usize>();
        let activity = self
            .activity
            .iter()
            .flatten()
            .map(Activity::bytes)
            .sum::<usize>()
            + self.activity.len() * size_of::<Option<Activity>>();
        accounts + activity + self.foreign.bytes()
    }
}

/// Where a limit will stand at its reset.
#[derive(Debug, Clone, PartialEq)]
pub struct Forecast {
    /// In percent of the limit.
    pub at_reset: f64,
    pub resets: UtcMs,
    /// The rule it went by: [`Rule::Pace`] while nothing else is known, "at this pace".
    pub by: Rule,
    /// Four in five of the moments so far were within theirs. Once there are enough earlier
    /// misses at this share of the window.
    pub range: Option<(f64, f64)>,
    /// Everything that every rule said.
    pub answer: Answer,
    /// Why `at_reset` is not to be shown, if it is not, by the record of what was said before
    /// near this share of the window ([`Answer::withheld`]).
    pub withheld: Option<Withheld>,
    /// It may reach the limit before `resets`: it says so, and such claims near this share of
    /// the window were right often enough so far.
    pub may_hit: bool,
    /// When, where the times said were near enough so far.
    pub hits_at: Option<UtcMs>,
}

/// Of the window of `asked` that is open at `now`: nothing when none is, in its first tenth, or
/// when it was never read. `others` are the same person's other limits of the same kind, the
/// same limit of another account. Only what was known at `now` counts: readings dated later,
/// and windows that end later, are as if they were not there. Windows not as long as the
/// open one are left out.
///
/// It goes through the whole history each time: about a fifth of a second for a 5-hour limit
/// of six accounts' last few months, some fifteen seconds for two years of six used day and
/// night. Whoever asks more than once keeps a [`History`], and takes it on.
pub fn forecast(asked: &Series, others: &[Series], zone: &Zone, now: UtcMs) -> Option<Forecast> {
    let length_ms = asked.open_at(now.0)?.length_ms;
    let mut all = vec![asked];
    all.extend(others);
    History::new(&all, length_ms, zone, now).forecast(&all, 0, zone, now)
}

/// What the rules go by for one kind of limit, the same limit of a person's accounts: made
/// once, then asked as often as wanted, and taken on as time goes by.
///
/// It is of the series it was made of, in that order: given others, or the same in another
/// order, or one more, it answers nothing and [`update`](Self::update) refuses, and a new one
/// is to be made. Readings are taken to come in the order they are dated: one dated before it
/// was made that is heard after wants a new one too, as it changes what was known then. That
/// is not looked for: [`holds`](Self::holds) and `update` tell series apart only by their
/// windows that are over, and a reading that came late into the window open then, or into one
/// before the last, can pass. So whoever keeps one takes it on no further than readings can no
/// longer come late, and asks of a later moment a [clone](Clone) taken on to it.
///
/// It keeps only what an answer can still look at, so what it holds stops growing once each
/// limit has that many windows behind it: measured on 2026-12-22, 0.5 MB for the 5-hour
/// limits of six accounts' last few months, and 1 MB after two years of six used day and
/// night (47 MB when it kept everything). Nor does it need the windows it walked past again:
/// whoever keeps one can have the series [forget](Series::forget) them, up to [`Self::at`].
///
/// Two are equal where everything they go by is: made at once, or taken on step by step from
/// series read a page at a time, they then answer the same to the bit.
#[derive(Clone, PartialEq)]
pub struct History {
    walk: Walk,
    /// Of each series, as it was when last walked.
    marks: Vec<Mark>,
    /// Made of series that forgot nothing: else it answers nothing.
    of_all: bool,
    /// What it goes by besides, as it walks on and answers.
    by: By,
}

impl History {
    /// Of `series` up to `now`, for windows `length_ms` long: those of other lengths are left
    /// out. Of a series that [forgot](Series::forget) windows, one that answers nothing, as
    /// what it forgot is what this is made of.
    pub fn new(series: &[&Series], length_ms: i64, zone: &Zone, now: UtcMs) -> Self {
        Self::new_with(series, length_ms, zone, now, &Besides::default())
    }

    /// [`Self::new`], going by `besides` as well.
    pub fn new_with(
        series: &[&Series],
        length_ms: i64,
        zone: &Zone,
        now: UtcMs,
        besides: &Besides,
    ) -> Self {
        let of_all = !series.iter().any(|one| one.forgot_any());
        let by = By::of(besides, zone);
        let mut walk = Walk::new(series.len(), length_ms);
        if of_all {
            walk.to(series, zone, now.0, &by);
        }
        Self {
            marks: marks(series, walk.until()),
            walk,
            of_all,
            by,
        }
    }

    /// From now on it goes by `spend`, what is known of what was spent as it is now: of the
    /// same accounts, and with what was handed in as it was. What it walked past stays as it
    /// was.
    pub fn spent(&mut self, spend: &Spend, zone: &Zone) {
        self.by.activity = By::activity(&self.by.accounts, spend, zone);
    }

    /// What it was handed in of rules worked out elsewhere: to hand on to one made anew.
    pub fn foreign(&self) -> &Arc<Foreign> {
        &self.by.foreign
    }

    /// When it is of: when it was made, or the last time it was taken on to. The series it is
    /// of may forget what was over by then.
    pub fn at(&self) -> UtcMs {
        UtcMs(self.walk.until())
    }

    /// How long the windows it is of are: those of other lengths are left out.
    pub fn length_ms(&self) -> i64 {
        self.walk.table.length_ms()
    }

    /// Whether it answers at `now`, for the same `series` with whatever was read since: they
    /// are those it was made of, no window of them ended between, and `now` is not before.
    /// Where it holds, it answers as it would taken on to `now`: what an answer goes by
    /// changes only as windows end.
    pub fn holds(&self, series: &[&Series], now: UtcMs) -> bool {
        let (made, length_ms) = (self.walk.until(), self.walk.table.length_ms());
        now.0 >= made
            && self.of_all
            && self.is_of(series)
            && !series
                .iter()
                .any(|one| one.ended_between(length_ms, made, now.0))
    }

    /// Takes it on to `now`, as if it had been made then: only what happened since is walked.
    /// False, and nothing changed, for other series or a `now` before it was made.
    pub fn update(&mut self, series: &[&Series], zone: &Zone, now: UtcMs) -> bool {
        if now.0 < self.walk.until() || !self.of_all || !self.is_of(series) {
            return false;
        }
        self.walk.to(series, zone, now.0, &self.by);
        self.marks = marks(series, self.walk.until());
        true
    }

    fn is_of(&self, series: &[&Series]) -> bool {
        series.len() == self.marks.len()
            && series
                .iter()
                .zip(&self.marks)
                .all(|(one, mark)| one.mark(self.walk.until()) == *mark)
    }

    /// Of `series[asked]`, as [`forecast`] has it. Nothing as well when it no longer
    /// [holds](Self::holds), or when the window open is not of its length.
    pub fn forecast(
        &self,
        series: &[&Series],
        asked: usize,
        zone: &Zone,
        now: UtcMs,
    ) -> Option<Forecast> {
        if !self.holds(series, now) {
            return None;
        }
        let length_ms = self.walk.table.length_ms();
        let window = series.get(asked)?.open_at(now.0)?;
        if window.length_ms != length_ms {
            return None;
        }
        let state = rules::Now::of(window, now.0, length_ms, zone)?;
        let prior = self.by.prior(asked, zone.day_of(now));
        let table = &self.walk.table;
        let given = rules::given(
            table,
            asked,
            window,
            &state,
            zone,
            &self.by,
            prior.as_ref(),
            None,
        );
        let answer = rules::answer(table, asked, &state, &given);
        let kept = if answer.day_one { Rule::Pace } else { KEPT };
        Some(Forecast {
            at_reset: answer.of(kept),
            resets: UtcMs(state.resets),
            by: if kept == Rule::Chosen {
                answer.chosen
            } else {
                kept
            },
            range: answer.range(kept).filter(|_| !answer.day_one),
            withheld: answer.withheld(),
            may_hit: answer.may_hit(),
            hits_at: answer.hits_in().map(|ms| UtcMs(now.0.saturating_add(ms))),
            answer,
        })
    }

    /// What it takes, in bytes: what it walked, and what it goes by besides.
    pub fn bytes(&self) -> usize {
        self.walk.table.bytes() + self.by.bytes()
    }
}

fn marks(series: &[&Series], at: i64) -> Vec<Mark> {
    series.iter().map(|one| one.mark(at)).collect()
}

/// How many past moments and windows a walk to the end of `series` weighed, for a test.
#[cfg(test)]
pub(crate) fn weighed(series: &[Series], zone: &Zone) -> usize {
    let all: Vec<&Series> = series.iter().collect();
    let until = all.iter().filter_map(|one| one.last_heard()).max();
    let mut walk = Walk::new(all.len(), series[0].length_ms());
    walk.to(&all, zone, until.unwrap_or(i64::MIN), &By::default());
    walk.table.weighed.0.get()
}

/// Every moment of every finished window of `series`, the same limit of a person's accounts,
/// and what each rule said then from what was known then. Windows not as long as the newest
/// of the first are left out. Also what the windows and the table took in the end, in bytes.
/// Nothing of series that [forgot](Series::forget) any window.
pub fn replay(series: &[Series], zone: &Zone) -> (Vec<Moment>, usize) {
    replay_with(series, zone, &Besides::default())
}

/// [`replay`], going by `besides` as well.
pub fn replay_with(series: &[Series], zone: &Zone, besides: &Besides) -> (Vec<Moment>, usize) {
    let (moments, _, bytes) = walked(series, zone, besides, &[]);
    (moments, bytes)
}

/// What every rule said at each share of `shares` of every finished window of `series`, as
/// [`replay`] has it at the moments of its grid, from what was known then: those moments count
/// for nothing, so what is said at the others is as without them. A share before the first
/// tenth of a window says nothing.
pub fn replay_at(series: &[Series], zone: &Zone, shares: &[f64], besides: &Besides) -> Vec<Moment> {
    walked(series, zone, besides, shares).1
}

fn walked(
    series: &[Series],
    zone: &Zone,
    besides: &Besides,
    shares: &[f64],
) -> (Vec<Moment>, Vec<Moment>, usize) {
    let Some(length_ms) = series.first().map(Series::length_ms) else {
        return (vec![], vec![], 0);
    };
    if series.iter().any(Series::forgot_any) {
        return (vec![], vec![], 0);
    }
    let all: Vec<&Series> = series.iter().collect();
    let until = all.iter().filter_map(|one| one.last_heard()).max();
    let by = By::of(besides, zone);
    let mut walk = Walk::new(all.len(), length_ms);
    let (moments, probed) = walk.probing(&all, zone, until.unwrap_or(i64::MIN), &by, shares);
    let windows: usize = all.iter().map(|one| one.bytes()).sum();
    (moments, probed, walk.table.bytes() + by.bytes() + windows)
}
