//! `pacer forecast-replay`, for whoever works on the forecasts and nobody else: not in
//! `pacer --help`. Each rule is asked at past moments of every finished window in the store,
//! with only what was known then, and its misses at the reset are counted.
//!
//! It opens the store to read and never writes to it, takes in nothing new, and neither
//! starts a daemon nor asks one. What it prints is in percents of limits, added up: no
//! account, no time and no level of any one window.
//!
//! The bars a forecast is to meet are the study's (2026-12-20, "How to prove it"), and are
//! not worked out here: a mean miss at the reset of at most 6.7 points for 5-hour limits, 8.8
//! for weekly ones and 7.3 for one model's weekly limit, which is what the app's own forecasts
//! missed by; by time left never worse than the average pace, and weekly with 1 to 3 days
//! left at most 5; a range of 80% that holds 75–90%.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write;

use lexopt::prelude::{Long, Short, ValueExt};
use pacer_domain::gate::names_match;
use pacer_domain::{
    AccountId, Amount, Day, LimitId, LimitReading, LimitScope, UtcMs, Zone, same_cycle,
};
use pacer_forecast::{
    Besides, FROZEN, History, KEPT, Moment, Rule, Series, forecast, replay_at, replay_with,
};
use pacer_platform_native::SystemClock;
use pacer_platform_native::process::Stopwatch;
use pacer_ports::{Clock, Views};
use pacer_store_sqlite::SqliteStore;

use crate::args::misused;
use crate::{Failure, foresight, open, usage};

mod live;
mod shown;

const HELP: &str = "\
pacer forecast-replay [options]: for those who work on the forecasts. Asks each
rule at past moments of every window that is over, with only what was known
then, and says how far it missed the level at the reset. PACER_DATA_DIR names
the store; it is only read.

  --from DAY        only windows that reset on DAY or later; 2026-10-25 if not
                    given, and with --month every month
  --until DAY       only windows that reset before DAY
  --split DAY       also those that reset on DAY or later, apart; 2026-12-21,
                    with --spend 2026-11-22 and with --month 2026-10-01: where
                    what was held out begins
  --halve-from DAY  a test of limits: as if from DAY on every limit filled half
                    as fast
  --spend           where each day's spend ended at midnight, instead of limits:
                    its misses as a share of what the day cost, by the hour
  --month           where each calendar month's spend ended, instead of limits,
                    and that of every thirty days in a row: its misses as a
                    share of what it cost, by the day of the month. DAY above
                    is the one it ends on
  --live            the live estimate between readings instead: how far it and
                    the reading alone missed the next reading, by its age, on
                    the last 30 days of each limit
  --bases WHICH     with --live, newest (the reading an estimate is built on) or
                    all (every source's newest)
  --spend-at WHEN   with --live, reading (what was spent when the reading that
                    scores it came, its own moment: the default) or age (at
                    the age scored)
  --by-account      with --live, each account's limits apart, by number
  --at-cuts SHARES  instead, what each rule said at these shares (0.1,0.55,...)
                    of every window that is over, a line a moment, with its
                    account and reset: for the owner's parity tool, and for
                    nobody else to see

Moments before a limit was given back early, and those of windows nobody read
in their last tenth, are counted apart and not scored. What would be shown, and
the claims that a limit may be reached, are told of all of them and, apart, of
those from the split on.
";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const HOUR_MS: i64 = 60 * 60 * 1000;

mod month;
mod spend;

struct Asked {
    from: Day,
    until: Option<Day>,
    split: Day,
    halve_from: Option<Day>,
    live: bool,
    switches: live::Switches,
    spend: bool,
    at_cuts: Option<Vec<f64>>,
    month: bool,
}

pub fn run(words: Vec<OsString>) -> Result<String, Failure> {
    let Some(asked) = read(words)? else {
        return Ok(HELP.to_owned());
    };
    let here = open::find_places()?;
    // Never one made by asking: a folder without a store, or with an empty file that opening
    // would make into one, is a mistake.
    if !SqliteStore::is_whole_in(&here.data) {
        return Err(Failure::misused(format!(
            "There is no store in {}.",
            here.data.display()
        )));
    }
    let store =
        SqliteStore::open(&here.data).map_err(|error| open::cannot_open(&error, &here.data))?;
    if store.was_older() {
        return Err(Failure::no_answer(
            "The store is of an older Pacer, and only a daemon may bring it up to date.",
        ));
    }
    let now = SystemClock.now();
    if asked.live {
        let (_, rules) = crate::prices::Saved::read(&here.data);
        return live::run(&store, &rules, now, asked.switches)
            .map_err(|error| Failure::no_answer(format!("The store could not be read: {error}.")));
    }
    let zone = usage::zone(now);
    if asked.month {
        return month::run(&store, &zone, now, &asked);
    }
    if asked.spend {
        return spend::run(&store, &zone, now, &asked);
    }
    let halve = asked.halve_from.map(|day| UtcMs(day.0 * DAY_MS));
    let cannot = |error| Failure::no_answer(format!("The store could not be read: {error}."));
    let kinds = kinds(&store, now, halve).map_err(cannot)?;
    if let Some(cuts) = &asked.at_cuts {
        return at_cuts(&store, &kinds, cuts, &zone).map_err(cannot);
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Windows that reset from {} on; apart, from {}. Frozen {}. Answered by: {}.",
        asked.from,
        asked.split,
        Day(FROZEN.0.div_euclid(DAY_MS)),
        KEPT.name()
    );
    for Kind {
        name,
        series,
        accounts,
    } in kinds
    {
        let besides = Besides {
            spend: foresight::spend(&store, &accounts).map_err(cannot)?,
            accounts,
            ..Besides::default()
        };
        let watch = Stopwatch::start();
        let (moments, bytes) = replay_with(&series, &zone, &besides);
        let walked = watch.time();
        let timing = Timing {
            answers: moments.len(),
            walked_ms: walked.as_secs_f64() * 1000.0,
            bytes,
            alone: alone(&series, &zone),
        };
        let length = series.first().map_or(0, Series::length_ms);
        write_kind(&mut out, &name, length, &moments, &asked, &timing);
    }
    Ok(out)
}

/// Where the days held out of choosing the constants begin: of the limits' forecasts, of the
/// day's spend, and of the month's.
const HELD_OUT: [&str; 3] = ["2026-12-21", "2026-11-22", "2026-10-01"];

/// What `--month` goes from, unless asked otherwise: before anybody used Claude Code.
const EVERY_MONTH: &str = "2020-01-01";

fn read(words: Vec<OsString>) -> Result<Option<Asked>, Failure> {
    let mut asked = Asked {
        from: day("2026-10-25")?,
        until: None,
        halve_from: None,
        live: false,
        split: Day(i64::MIN),
        switches: live::Switches::default(),
        spend: false,
        at_cuts: None,
        month: false,
    };
    let (mut split, mut from) = (None, None);
    let mut words = lexopt::Parser::from_args(words);
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(None),
            Long("from") => {
                from = Some(day(&words
                    .value()
                    .map_err(misused)?
                    .string()
                    .map_err(misused)?)?)
            }
            Long("until") => {
                asked.until = Some(day(&words
                    .value()
                    .map_err(misused)?
                    .string()
                    .map_err(misused)?)?)
            }
            Long("halve-from") => {
                asked.halve_from = Some(day(&words
                    .value()
                    .map_err(misused)?
                    .string()
                    .map_err(misused)?)?)
            }
            Long("live") => asked.live = true,
            Long(name @ ("bases" | "spend-at")) => {
                let name = name.to_owned();
                let value = words.value().map_err(misused)?.string().map_err(misused)?;
                asked
                    .switches
                    .set(&name, &value)
                    .map_err(Failure::misused)?;
            }
            Long("by-account") => asked.switches.by_account = true,
            Long("split") => {
                split = Some(day(&words
                    .value()
                    .map_err(misused)?
                    .string()
                    .map_err(misused)?)?);
            }
            Long("spend") => asked.spend = true,
            Long("at-cuts") => {
                let shares = words.value().map_err(misused)?.string().map_err(misused)?;
                asked.at_cuts = Some(cuts(&shares)?);
            }
            Long("month") => asked.month = true,
            other => return Err(misused(other.unexpected())),
        }
    }
    let of_spend = asked.spend || asked.month;
    if of_spend && asked.halve_from.is_some() {
        return Err(Failure::misused(
            "--halve-from is a test of limits: spend has nothing to fill.",
        ));
    }
    if of_spend && asked.at_cuts.is_some() {
        return Err(Failure::misused("--at-cuts is of limits, not of spend."));
    }
    if usize::from(asked.spend) + usize::from(asked.month) + usize::from(asked.live) > 1 {
        return Err(Failure::misused(
            "--spend, --month or --live: one at a time.",
        ));
    }
    let held_out = match (asked.spend, asked.month) {
        (_, true) => HELD_OUT[2],
        (true, _) => HELD_OUT[1],
        _ => HELD_OUT[0],
    };
    asked.split = match split {
        Some(split) => split,
        None => day(held_out)?,
    };
    // A person has had few months: all of them, unless asked otherwise.
    asked.from = match (from, asked.month) {
        (Some(from), _) => from,
        (None, true) => day(EVERY_MONTH)?,
        (None, false) => asked.from,
    };
    Ok(Some(asked))
}

/// Shares of a window, each from 0 to 1, by commas.
fn cuts(text: &str) -> Result<Vec<f64>, Failure> {
    let wrong = || Failure::misused(format!("“{text}” are no shares of a window: 0.1,0.55 are."));
    let shares: Option<Vec<f64>> = text.split(',').map(|it| it.trim().parse().ok()).collect();
    let shares = shares.filter(|it| it.iter().all(|share| (0.0..1.0).contains(share)));
    shares.filter(|it| !it.is_empty()).ok_or_else(wrong)
}

fn day(text: &str) -> Result<Day, Failure> {
    Day::read(text).ok_or_else(|| Failure::misused(format!("“{text}” is no day: 2026-10-25 is.")))
}

/// One kind of limit, the same window, scope and length, with one series for each account that
/// has it.
struct Kind {
    name: String,
    series: Vec<Series>,
    /// Of each series.
    accounts: Vec<Option<AccountId>>,
}

/// Each kind of limit. A model's limit that one source names and another only numbers is one.
fn kinds(
    store: &SqliteStore,
    now: UtcMs,
    halve: Option<UtcMs>,
) -> pacer_ports::StoreResult<Vec<Kind>> {
    let mut kinds: BTreeMap<String, Kind> = BTreeMap::new();
    for one in ones(store, now)? {
        let mut readings = vec![];
        for part in &one.parts {
            readings.extend(store.limit_history(part, UtcMs(0))?.value);
        }
        if let Some(from) = halve {
            halved(&mut readings, from);
        }
        if let Some(series) = Series::of(&readings) {
            let name = format!("{} ({})", one.kind, span(series.length_ms()));
            let kind = kinds.entry(name.clone()).or_insert_with(|| Kind {
                name,
                series: vec![],
                accounts: vec![],
            });
            kind.series.push(series);
            kind.accounts.push(one.limit.account);
        }
    }
    Ok(kinds.into_values().collect())
}

/// A limit of one account, as all its sources have it.
struct One {
    /// The name of its kind, which the same limit of other accounts shares.
    kind: String,
    /// What it is shown as.
    limit: LimitId,
    /// It is a model's, and nobody has said which model.
    numbered: bool,
    /// The limits that are it.
    parts: Vec<LimitId>,
}

/// Every limit of every account, those that are one together: a model's limit that one source
/// names and another only numbers is one.
fn ones(store: &SqliteStore, now: UtcMs) -> pacer_ports::StoreResult<Vec<One>> {
    let mut limits: BTreeMap<LimitId, bool> = BTreeMap::new();
    for reading in store.latest_limits(None, now)?.value {
        let numbered = limits.entry(reading.limit()).or_default();
        *numbered |= reading.scope_is_number;
    }
    let models = store.limit_models()?.value;
    let named_as = |limit: &LimitId| -> Option<LimitId> {
        let number = limit.scope_of.as_deref()?;
        let seen: Vec<_> = models
            .iter()
            .filter(|known| known.provider == limit.provider && known.number == number)
            .collect();
        let mut named = limits.iter().filter(|(other, numbered)| {
            let alike = (&other.provider, &other.account, &other.window, &other.scope)
                == (&limit.provider, &limit.account, &limit.window, &limit.scope);
            let of = other.scope_of.as_deref().unwrap_or_default();
            alike && !**numbered && seen.iter().any(|known| names_match(&known.model, of))
        });
        let (first, _) = named.next()?;
        named.next().is_none().then(|| first.clone())
    };
    // By kind, then by account: the limits that are one.
    let mut found: BTreeMap<(String, LimitId), (bool, Vec<LimitId>)> = BTreeMap::new();
    for (limit, numbered) in &limits {
        let named = match numbered {
            true if limit.scope == LimitScope::Model => named_as(limit),
            _ => None,
        };
        let is_numbered = *numbered && named.is_none();
        let one = named.unwrap_or_else(|| limit.clone());
        let kind = LimitId {
            account: None,
            ..one.clone()
        };
        let entry = found.entry((name_of(&kind), one)).or_default();
        entry.0 |= is_numbered && limit.scope == LimitScope::Model;
        entry.1.push(limit.clone());
    }
    let ones = found
        .into_iter()
        .map(|((kind, limit), (numbered, parts))| One {
            kind,
            limit,
            numbered,
            parts,
        });
    Ok(ones.collect())
}

/// What every rule said at each of `cuts` of every window that is over, a line a moment: the
/// kind, the account, the reset, the share, where it ended, whether that is scored, and what
/// each rule said, `-` where it had nothing to say.
fn at_cuts(
    store: &SqliteStore,
    kinds: &[Kind],
    cuts: &[f64],
    zone: &Zone,
) -> pacer_ports::StoreResult<String> {
    let mut out = String::from("kind\taccount\tresets\tcut\ttruth\tscored");
    for rule in Rule::ALL {
        let _ = write!(out, "\t{}", rule.name());
    }
    out.push('\n');
    for kind in kinds {
        let besides = Besides {
            spend: foresight::spend(store, &kind.accounts)?,
            accounts: kind.accounts.clone(),
            ..Besides::default()
        };
        for moment in replay_at(&kind.series, zone, cuts, &besides) {
            let account = kind.accounts[moment.series].as_ref();
            // The share asked: the moment is the start of a millisecond.
            let cut = cuts.iter().copied().min_by(|a, b| {
                let off = |share: f64| (share - moment.share).abs();
                off(*a).total_cmp(&off(*b))
            });
            let _ = write!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}",
                kind.name,
                account.map_or("-", AccountId::as_str),
                moment.resets.0,
                cut.unwrap_or(moment.share),
                moment.truth,
                scored(&&moment)
            );
            for rule in Rule::ALL {
                let _ = if moment.answer.had(rule) {
                    write!(out, "\t{}", moment.answer.of(rule))
                } else {
                    write!(out, "\t-")
                };
            }
            out.push('\n');
        }
    }
    Ok(out)
}

/// What the readings would have said had every limit filled half as fast from `from` on: what
/// a window had before stays, what it gained after counts half. A fall stays a fall.
fn halved(readings: &mut [LimitReading], from: UtcMs) {
    readings.sort_by_key(|reading| reading.at);
    // The level of each window that was open at `from`, by when it resets.
    let mut before: Vec<(UtcMs, f64)> = vec![];
    for reading in readings.iter_mut() {
        let (Some(fraction), Some(length)) = (reading.amount.used_fraction(), reading.length_ms)
        else {
            continue;
        };
        let cycle = reading.resets.and_then(|resets| {
            before
                .iter_mut()
                .find(|(at, _)| same_cycle(Some(resets), *at, length))
        });
        if reading.at < from {
            match (cycle, reading.resets) {
                (Some((_, level)), _) => *level = level.max(fraction),
                (None, Some(resets)) => before.push((resets, fraction)),
                (None, None) => {}
            }
            continue;
        }
        let was = cycle.map_or(0.0, |(_, level)| *level);
        let halved = if fraction < was {
            fraction
        } else {
            was + (fraction - was) / 2.0
        };
        reading.amount = Amount::share(halved);
    }
}

fn name_of(kind: &LimitId) -> String {
    match &kind.scope_of {
        Some(of) => format!("{} of {of}", kind.window),
        None => kind.window.to_string(),
    }
}

fn span(length_ms: i64) -> String {
    if length_ms % DAY_MS == 0 {
        format!("{} d", length_ms / DAY_MS)
    } else {
        format!("{} h", length_ms as f64 / HOUR_MS as f64)
    }
}

struct Timing {
    answers: usize,
    walked_ms: f64,
    bytes: usize,
    alone: Option<Alone>,
}

/// One answer of the window open at the newest reading, as one who asks would have it.
struct Alone {
    /// From scratch, history and all.
    scratch_ms: f64,
    /// From a [`History`] kept, and what that took.
    kept_ms: f64,
    kept_bytes: usize,
    /// Taking a kept history on by a day.
    day_ms: f64,
}

/// Without what was spent, which [`forecast`] does not take.
fn alone(series: &[Series], zone: &Zone) -> Option<Alone> {
    let (newest, asked) = series
        .iter()
        .enumerate()
        .filter_map(|(place, one)| Some((one.last_heard()?, place)))
        .max()?;
    let others: Vec<_> = series
        .iter()
        .enumerate()
        .filter(|(place, _)| *place != asked)
        .map(|(_, one)| one.clone())
        .collect();
    let now = UtcMs(newest);
    let watch = Stopwatch::start();
    let said = forecast(&series[asked], &others, zone, now)?;
    let scratch_ms = watch.time().as_secs_f64() * 1000.0;
    // As a daemon would: made a day before, and taken on since.
    let mut all: Vec<&Series> = vec![&series[asked]];
    all.extend(&others);
    let length = series[asked].length_ms();
    let mut kept = History::new(&all, length, zone, UtcMs(now.0 - DAY_MS));
    let watch = Stopwatch::start();
    kept.update(&all, zone, now).then_some(())?;
    let day_ms = watch.time().as_secs_f64() * 1000.0;
    let watch = Stopwatch::start();
    let again = kept.forecast(&all, 0, zone, now)?;
    let kept_ms = watch.time().as_secs_f64() * 1000.0;
    // Taken on, it says what one made at once does, to the bit.
    (format!("{again:?}") == format!("{said:?}")).then_some(Alone {
        scratch_ms,
        kept_ms,
        kept_bytes: kept.bytes(),
        day_ms,
    })
}

#[derive(Default)]
struct Sum {
    count: usize,
    missed: f64,
    signed: f64,
}

impl Sum {
    fn add(&mut self, said: f64, truth: f64) {
        self.count += 1;
        self.missed += (said - truth).abs();
        self.signed += said - truth;
    }

    fn mean(&self) -> String {
        match self.count {
            0 => "-".to_owned(),
            count => format!("{:.1}", self.missed / count as f64),
        }
    }

    fn signed(&self) -> String {
        match self.count {
            0 => "-".to_owned(),
            count => format!("{:+.1}", self.signed / count as f64),
        }
    }
}

fn windows_of(moments: &[&Moment]) -> usize {
    let mut seen: Vec<_> = moments.iter().map(|it| (it.series, it.resets)).collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

/// Whether where its window ended tells how it would have ended: not before a fall, which no
/// rule says, nor of a window nobody read at its end.
fn scored(moment: &&Moment) -> bool {
    !moment.fell_later && !moment.unread_end
}

fn write_kind(
    out: &mut String,
    name: &str,
    length_ms: i64,
    moments: &[Moment],
    asked: &Asked,
    timing: &Timing,
) {
    let starts = |day: Day| UtcMs(day.0 * DAY_MS);
    let all: Vec<&Moment> = moments
        .iter()
        .filter(|it| it.resets >= starts(asked.from))
        .filter(|it| asked.until.is_none_or(|until| it.resets < starts(until)))
        .collect();
    let fell: Vec<&Moment> = all.iter().copied().filter(|it| it.fell_later).collect();
    let unread: Vec<&Moment> = all
        .iter()
        .copied()
        .filter(|it| it.unread_end && !it.fell_later)
        .collect();
    let fresh: Vec<&Moment> = all.iter().copied().filter(scored).collect();
    let _ = writeln!(out, "\n== {name}: {} limits", count_series(moments));
    let _ = writeln!(
        out,
        "{} moments in {} windows scored; not scored: {} before the limit was given back \
         early ({} windows), {} of windows nobody read in their last tenth ({})",
        fresh.len(),
        windows_of(&fresh),
        fell.len(),
        windows_of(&fell),
        unread.len(),
        windows_of(&unread)
    );
    let _ = writeln!(
        out,
        "A day one (past moments had nothing and said the pace): {}",
        fresh.iter().filter(|it| it.answer.day_one).count()
    );
    // Mean miss by time left.
    let bins = bins(length_ms);
    // Of each rule, at the moments it had an answer at, and how many of them those were.
    let _ = write!(out, "{:<20} {:>6}", "mean miss, points", "all");
    for (label, _, _) in &bins {
        let _ = write!(out, " {label:>8}");
    }
    let _ = writeln!(out, " {:>8}", "had");
    let left = |moment: &Moment| (1.0 - moment.share) * length_ms as f64;
    for rule in Rule::ALL {
        let had: Vec<&Moment> = fresh
            .iter()
            .copied()
            .filter(|it| it.answer.had(rule))
            .collect();
        let mut all = Sum::default();
        for moment in &had {
            all.add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(out, "{:<20} {:>6}", rule.name(), all.mean());
        for (_, from, to) in &bins {
            let mut sum = Sum::default();
            for moment in had.iter().filter(|it| (*from..*to).contains(&left(it))) {
                sum.add(moment.answer.of(rule), moment.truth);
            }
            let _ = write!(out, " {:>8}", sum.mean());
        }
        let share = 100.0 * had.len() as f64 / fresh.len().max(1) as f64;
        let _ = writeln!(out, " {:>7.0}%", share);
    }
    let _ = write!(out, "{:<20} {:>6}", "moments", fresh.len());
    for (_, from, to) in &bins {
        let count = fresh.iter().filter(|it| (*from..*to).contains(&left(it)));
        let _ = write!(out, " {:>8}", count.count());
    }
    let _ = writeln!(out);
    write_ranges(out, &fresh);
    write_history(out, &fresh);
    write_chosen(out, &fresh);
    let apart: Vec<&Moment> = fresh
        .iter()
        .copied()
        .filter(|it| it.resets >= starts(asked.split))
        .collect();
    for (title, moments) in [("all", &fresh), ("apart", &apart)] {
        shown::write(out, title, length_ms, moments);
    }
    for (title, from) in [("apart", starts(asked.split)), ("after the freeze", FROZEN)] {
        let late: Vec<&Moment> = moments
            .iter()
            .filter(|it| it.resets >= from)
            .filter(scored)
            .collect();
        write_signed(out, title, &late);
    }
    let _ = writeln!(
        out,
        "time: {:.3} ms an answer ({} answers, table made as it went, {:.0} ms in all); \
         windows and table {:.0} kB",
        timing.walked_ms / timing.answers.max(1) as f64,
        timing.answers,
        timing.walked_ms,
        timing.bytes as f64 / 1000.0
    );
    if let Some(alone) = &timing.alone {
        let _ = writeln!(
            out,
            "the newest moment: {:.1} ms from scratch; {:.3} ms from a kept history of {:.0} \
             kB, which took {:.1} ms to take on by a day",
            alone.scratch_ms,
            alone.kept_ms,
            alone.kept_bytes as f64 / 1000.0,
            alone.day_ms
        );
    }
}

fn count_series(moments: &[Moment]) -> usize {
    let mut series: Vec<_> = moments.iter().map(|it| it.series).collect();
    series.sort_unstable();
    series.dedup();
    series.len()
}

/// Time left, in hours for a window of a day or less and in days for longer ones, as the
/// study had them.
fn bins(length_ms: i64) -> Vec<(String, f64, f64)> {
    let (unit, name, edges): (i64, &str, [f64; 3]) = if length_ms > DAY_MS {
        (DAY_MS, "d", [1.0, 3.0, 5.0])
    } else {
        (HOUR_MS, "h", [1.0, 2.0, 3.0])
    };
    let unit = unit as f64;
    let mut bins = vec![(format!("<{}{name}", edges[0]), 0.0, edges[0] * unit)];
    for pair in edges.windows(2) {
        bins.push((
            format!("{}-{}{name}", pair[0], pair[1]),
            pair[0] * unit,
            pair[1] * unit,
        ));
    }
    bins.push((
        format!(">{}{name}", edges[2]),
        edges[2] * unit,
        f64::INFINITY,
    ));
    bins
}

/// How often the range held: over every moment it was given at, which is what it is made
/// for, and, apart, where the limit still moved after the moment, which picks moments by how
/// they ended and so is only a second look.
fn write_ranges(out: &mut String, moments: &[&Moment]) {
    for rule in [Rule::Past, Rule::PastAndRecent, KEPT] {
        let (mut with, mut held, mut moved, mut moved_held, mut width) = (0, 0, 0, 0, 0.0);
        for moment in moments {
            let Some((low, high)) = moment.answer.range(rule) else {
                continue;
            };
            let is_held = (low - 1e-9..=high + 1e-9).contains(&moment.truth);
            with += 1;
            held += usize::from(is_held);
            width += high - low;
            if moment.truth > moment.level + 1e-9 {
                moved += 1;
                moved_held += usize::from(is_held);
            }
        }
        let share = |part: usize, of: usize| match of {
            0 => "-".to_owned(),
            of => format!("{:.0}%", 100.0 * part as f64 / of as f64),
        };
        let _ = writeln!(
            out,
            "range of 80%, {}: given at {} of moments; held {}; where it still moved {} ({} \
             moments); mean width {}",
            rule.name(),
            share(with, moments.len()),
            share(held, with),
            share(moved_held, moved),
            moved,
            match with {
                0 => "-".to_owned(),
                with => format!("{:.1}", width / with as f64),
            }
        );
    }
}

/// As the study had it: by how many windows of its own the limit had behind it.
fn write_history(out: &mut String, moments: &[&Moment]) {
    let _ = write!(out, "by own windows before:");
    for (from, to) in [
        (0, 0),
        (1, 2),
        (3, 5),
        (6, 10),
        (11, 20),
        (21, 50),
        (51, u32::MAX),
    ] {
        let (mut pace, mut past, mut kept) = (Sum::default(), Sum::default(), Sum::default());
        for moment in moments
            .iter()
            .filter(|it| (from..=to).contains(&it.answer.own_windows))
        {
            pace.add(moment.answer.of(Rule::Pace), moment.truth);
            past.add(moment.answer.of(Rule::Past), moment.truth);
            kept.add(moment.answer.of(KEPT), moment.truth);
        }
        if pace.count > 0 {
            let to = if to == u32::MAX {
                "".to_owned()
            } else {
                format!("-{to}")
            };
            let _ = write!(
                out,
                " {from}{to}: pace {} past {} kept {} ({});",
                pace.mean(),
                past.mean(),
                kept.mean(),
                pace.count
            );
        }
    }
    let _ = writeln!(out);
}

fn write_chosen(out: &mut String, moments: &[&Moment]) {
    let mut chosen: BTreeMap<&str, usize> = BTreeMap::new();
    for moment in moments {
        *chosen.entry(moment.answer.chosen.name()).or_default() += 1;
    }
    let chosen: Vec<_> = chosen
        .iter()
        .map(|(name, count)| format!("{name} {count}"))
        .collect();
    let _ = writeln!(out, "chosen: {}", chosen.join(", "));
}

fn write_signed(out: &mut String, title: &str, moments: &[&Moment]) {
    let _ = write!(
        out,
        "{title}: {} moments in {} windows; mean miss (mean said - truth):",
        moments.len(),
        windows_of(moments)
    );
    for rule in Rule::ALL {
        let mut sum = Sum::default();
        for moment in moments.iter().filter(|it| it.answer.had(rule)) {
            sum.add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(out, " {} {} ({})", rule.name(), sum.mean(), sum.signed());
    }
    let _ = writeln!(out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(line: &str) -> Result<Option<Asked>, Failure> {
        read(line.split_whitespace().map(OsString::from).collect())
    }

    #[test]
    fn days_are_asked_for_by_name_and_the_help_is_short() {
        let given = asked("--from 2026-11-01 --until 2026-12-01 --halve-from 2026-11-15")
            .unwrap()
            .unwrap();
        assert_eq!(given.from, Day::read("2026-11-01").unwrap());
        assert_eq!(given.until, Day::read("2026-12-01"));
        assert_eq!(given.halve_from, Day::read("2026-11-15"));
        assert_eq!(given.split, Day::read("2026-12-21").unwrap());
        let spend = asked("--spend").unwrap().unwrap();
        assert_eq!(spend.split, Day::read("2026-11-22").unwrap());
        let split = asked("--spend --split 2026-12-01").unwrap().unwrap();
        assert_eq!(split.split, Day::read("2026-12-01").unwrap());
        assert!(asked("--spend --halve-from 2026-11-15").is_err());
        assert!(asked("--help").unwrap().is_none());
        assert!(asked("--from yesterday").is_err());
        assert!(asked("--frob").is_err());
        let cuts = asked("--at-cuts 0.1,0.325,0.925").unwrap().unwrap();
        assert_eq!(cuts.at_cuts, Some(vec![0.1, 0.325, 0.925]));
        assert!(asked("--at-cuts 0.1,1.5").is_err());
        assert!(asked("--at-cuts soon").is_err());
        assert!(HELP.lines().all(|line| line.chars().count() <= 80));
    }

    #[test]
    fn halving_keeps_what_was_there_and_halves_what_came_after() {
        let length = 7 * DAY_MS;
        let resets = UtcMs(10 * DAY_MS);
        let at = |day: i64, percent: f64| LimitReading {
            at: UtcMs(day * DAY_MS),
            resets: Some(resets),
            length_ms: Some(length),
            amount: Amount::share(percent / 100.0),
            ..limit_reading()
        };
        let mut readings = vec![at(4, 20.0), at(5, 40.0), at(6, 60.0), at(7, 10.0)];
        halved(&mut readings, UtcMs(5 * DAY_MS + 1));
        let percents: Vec<f64> = readings
            .iter()
            .filter_map(|it| it.amount.used_fraction())
            .map(|it| (it * 1000.0).round() / 10.0)
            .collect();
        // What it had by then stays; then half of what it gained; a fall stays one.
        assert_eq!(percents, [20.0, 40.0, 50.0, 10.0]);
    }

    fn limit_reading() -> LimitReading {
        serde_json::from_str(
            r#"{"provider":"claude-code","writer":"w","at":0,"source":"s","window":"w",
                "window_kind":"fixed","scope":"account"}"#,
        )
        .unwrap()
    }
}
