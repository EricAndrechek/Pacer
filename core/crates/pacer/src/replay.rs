//! `pacer forecast-replay`, for whoever works on the forecasts and nobody else: not in
//! `pacer --help`. Each rule is asked at past moments of every finished window in the store,
//! with only what was known then, and its misses at the reset are counted.
//!
//! It opens the store to read and never writes to it, takes in nothing new, and neither
//! starts a daemon nor asks one. What it prints is in percents of limits and in dollars,
//! added up over every account of a kind: no account, and no time and no level of any one
//! window. The spending is the store's, at the price in effect when each request was made.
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
use pacer_domain::{Amount, Day, LimitId, LimitReading, LimitScope, Slot, UtcMs, Zone, same_cycle};
use pacer_forecast::{
    FROZEN, History, Instead, KEPT, Moment, Rule, Series, Spend, forecast, replay,
};
use pacer_platform_native::SystemClock;
use pacer_platform_native::process::Stopwatch;
use pacer_ports::{Bucket, Clock, Dim, Grain, UsageQuery, Views};
use pacer_store_sqlite::SqliteStore;

use crate::args::misused;
use crate::{Failure, open, usage};

const HELP: &str = "\
pacer forecast-replay [options]: for those who work on the forecasts. Asks each
rule at past moments of every window that is over, with only what was known
then, and says how far it missed the level at the reset. PACER_DATA_DIR names
the store; it is only read.

  --from DAY        only windows that reset on DAY or later; 2026-10-25 if not
                    given
  --until DAY       only windows that reset before DAY
  --split TIME      also those that reset at TIME or later, apart: a DAY, or one
                    with THH:MMZ; 2026-12-21T16:00Z
  --halve-from DAY  a test: as if from DAY on every limit filled half as fast
  --no-spend        as if nothing were known of what was spent

Moments before a limit was given back early, and those of windows nobody read
in their last tenth, are counted apart and not scored.
";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const HOUR_MS: i64 = 60 * 60 * 1000;

struct Asked {
    from: Day,
    until: Option<Day>,
    split: UtcMs,
    halve_from: Option<Day>,
    spend: bool,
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
    let zone = usage::zone(now);
    let halve = asked.halve_from.map(|day| UtcMs(day.0 * DAY_MS));
    let unreadable = |error| Failure::no_answer(format!("The store could not be read: {error}."));
    let spending = match asked.spend {
        true => Some(spending(&store).map_err(unreadable)?),
        false => None,
    };
    let kinds = kinds(&store, now, halve, spending.as_ref()).map_err(unreadable)?;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Windows that reset from {} on; apart, from {}. Frozen {}. Answered by: {}.",
        asked.from,
        moment_name(asked.split),
        Day(FROZEN.0.div_euclid(DAY_MS)),
        KEPT.name()
    );
    if let Some(spending) = &spending {
        let _ = writeln!(
            out,
            "Spending: {} accounts, ${:.0} in all; {:.1}% of requests had no price and are not in it.",
            spending.dollars.len(),
            spending.total,
            100.0 * spending.unpriced as f64 / spending.requests.max(1) as f64
        );
    }
    for Kind {
        name,
        series,
        whose,
        paid,
    } in kinds
    {
        let watch = Stopwatch::start();
        let (moments, bytes) = replay(&series, &zone);
        let walked = watch.time();
        let timing = Timing {
            answers: moments.len(),
            walked_ms: walked.as_secs_f64() * 1000.0,
            bytes,
            alone: alone(&series, &zone),
        };
        let length = series.first().map_or(0, Series::length_ms);
        write_kind(&mut out, &name, length, &moments, &asked, &timing);
        if let Some(spending) = &spending {
            write_rates(&mut out, &paid, asked.split);
            write_mix(&mut out, &moments, &whose, spending, length, asked.split);
        }
    }
    Ok(out)
}

/// Midnight of a day, or a moment of it.
fn moment_name(at: UtcMs) -> String {
    let day = Day(at.0.div_euclid(DAY_MS));
    match at.0.rem_euclid(DAY_MS) {
        0 => day.to_string(),
        ms => format!("{day}T{:02}:{:02}Z", ms / HOUR_MS, ms % HOUR_MS / 60_000),
    }
}

fn read(words: Vec<OsString>) -> Result<Option<Asked>, Failure> {
    let mut asked = Asked {
        from: day("2026-10-25")?,
        until: None,
        halve_from: None,
        split: time("2026-12-21T16:00Z")?,
        spend: true,
    };
    let mut words = lexopt::Parser::from_args(words);
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(None),
            Long("from") => {
                asked.from = day(&words.value().map_err(misused)?.string().map_err(misused)?)?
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
            Long("split") => {
                asked.split = time(&words.value().map_err(misused)?.string().map_err(misused)?)?
            }
            Long("no-spend") => asked.spend = false,
            other => return Err(misused(other.unexpected())),
        }
    }
    Ok(Some(asked))
}

fn day(text: &str) -> Result<Day, Failure> {
    Day::read(text).ok_or_else(|| Failure::misused(format!("“{text}” is no day: 2026-10-25 is.")))
}

/// A day, or a moment of it in UTC: `2026-12-21T16:00Z`.
fn time(text: &str) -> Result<UtcMs, Failure> {
    let no = || Failure::misused(format!("“{text}” is no time: 2026-12-21T16:00Z is."));
    let (date, clock) = match text.split_once('T') {
        Some((date, clock)) => (date, Some(clock)),
        None => (text, None),
    };
    let midnight = Day::read(date).ok_or_else(no)?.0 * DAY_MS;
    let Some(clock) = clock else {
        return Ok(UtcMs(midnight));
    };
    let (hours, minutes) = clock
        .strip_suffix('Z')
        .and_then(|clock| clock.split_once(':'))
        .ok_or_else(no)?;
    let (hours, minutes) = (hours.parse::<i64>(), minutes.parse::<i64>());
    let (Ok(hours @ 0..24), Ok(minutes @ 0..60)) = (hours, minutes) else {
        return Err(no());
    };
    Ok(UtcMs(midnight + hours * HOUR_MS + minutes * 60_000))
}

/// What each account spent, by model and by quarter hour, in dollars.
struct Spending {
    dollars: BTreeMap<String, BTreeMap<String, Vec<(Slot, f64)>>>,
    total: f64,
    requests: u64,
    unpriced: u64,
}

/// From the store's sums, at the price in effect when each request was made. Requests no
/// account is known for are in no limit's spending.
fn spending(store: &SqliteStore) -> pacer_ports::StoreResult<Spending> {
    let query = UsageQuery {
        grain: Grain::Slot,
        by: vec![Dim::Account, Dim::Model],
        ..UsageQuery::default()
    };
    let mut spending = Spending {
        dollars: BTreeMap::new(),
        total: 0.0,
        requests: 0,
        unpriced: 0,
    };
    for row in store.usage(&query)?.value {
        let Bucket::Slot(slot) = row.bucket else {
            continue;
        };
        let (Some(Some(account)), Some(model)) = (row.by.first(), row.by.get(1)) else {
            continue;
        };
        let model = model.clone().unwrap_or_default();
        // Not a request (rule 2): never counted, wherever it comes from.
        if model == "<synthetic>" {
            continue;
        }
        spending.requests += row.usage.requests;
        spending.unpriced += row.usage.unpriced;
        let dollars = row.usage.cost.all().0 as f64 / 1e9;
        spending.total += dollars;
        let of = spending.dollars.entry(account.clone()).or_default();
        of.entry(model).or_default().push((slot, dollars));
    }
    Ok(spending)
}

/// Whose spending a series is paid in: its account, and of a limit of one model that model.
#[derive(Debug, Clone, Default)]
struct Whose {
    account: Option<String>,
    model: Option<String>,
}

impl Whose {
    fn of(limit: &LimitId) -> Self {
        Self {
            account: limit.account.as_ref().map(|it| it.as_str().to_owned()),
            model: match limit.scope {
                LimitScope::Model => limit.scope_of.clone(),
                _ => None,
            },
        }
    }

    /// What it was spent on, by model.
    fn models<'a>(
        &self,
        spending: &'a Spending,
    ) -> impl Iterator<Item = (&'a String, &'a Vec<(Slot, f64)>)> {
        let of = self
            .account
            .as_ref()
            .and_then(|it| spending.dollars.get(it));
        let model = self.model.clone();
        of.into_iter().flatten().filter(move |(name, _)| {
            model
                .as_deref()
                .is_none_or(|wanted| names_match(name, wanted))
        })
    }

    /// Dollars by quarter hour.
    fn slots(&self, spending: &Spending) -> BTreeMap<i64, f64> {
        let mut by: BTreeMap<i64, f64> = BTreeMap::new();
        for (_, slots) in self.models(spending) {
            for (slot, dollars) in slots {
                *by.entry(slot.0).or_default() += dollars;
            }
        }
        by
    }
}

/// Each kind of limit, with one series for each account that has it: the same window, scope
/// and length. A model's limit that one source names and another only numbers is one.
fn kinds(
    store: &SqliteStore,
    now: UtcMs,
    halve: Option<UtcMs>,
    spending: Option<&Spending>,
) -> pacer_ports::StoreResult<Vec<Kind>> {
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
    let mut found: BTreeMap<(String, LimitId), Vec<&LimitId>> = BTreeMap::new();
    for (limit, numbered) in &limits {
        let one = match numbered {
            true if limit.scope == LimitScope::Model => named_as(limit),
            _ => None,
        };
        let one = one.unwrap_or_else(|| limit.clone());
        let kind = LimitId {
            account: None,
            ..one.clone()
        };
        found.entry((name_of(&kind), one)).or_default().push(limit);
    }
    let mut kinds: BTreeMap<String, Kind> = BTreeMap::new();
    for ((kind, one), parts) in found {
        let mut readings = vec![];
        for part in parts {
            readings.extend(store.limit_history(part, UtcMs(0))?.value);
        }
        if let Some(from) = halve {
            halved(&mut readings, from);
        }
        let whose = Whose::of(&one);
        if let Some(mut series) = Series::of(&readings) {
            let slots = spending.map(|spending| whose.slots(spending));
            if let Some(slots) = &slots
                && whose.account.is_some()
            {
                series =
                    series.with_spend(Spend::of(slots.iter().map(|(at, it)| (Slot(*at), *it))));
            }
            let name = format!("{kind} ({})", span(series.length_ms()));
            let kind = kinds.entry(name.clone()).or_insert_with(|| Kind {
                name,
                ..Kind::default()
            });
            kind.series.push(series);
            kind.paid.push(
                slots
                    .map(|slots| paid_by_day(&readings, &slots))
                    .unwrap_or_default(),
            );
            kind.whose.push(whose);
        }
    }
    Ok(kinds.into_values().collect())
}

/// One kind of limit: a series of each account that has it, whose spending each is paid in,
/// and what each rose by and was spent on it day by day.
#[derive(Default)]
struct Kind {
    name: String,
    series: Vec<Series>,
    whose: Vec<Whose>,
    paid: Vec<BTreeMap<Day, (f64, f64)>>,
}

/// What a limit rose by in each UTC day, and the dollars spent on what it counts then, from its
/// readings alone: each window from when it began, or was given back, to its last reading.
/// Of windows still open too.
fn paid_by_day(readings: &[LimitReading], slots: &BTreeMap<i64, f64>) -> BTreeMap<Day, (f64, f64)> {
    let mut dated: Vec<(i64, i64, i64, f64)> = readings
        .iter()
        .filter(|it| !it.undated)
        .filter_map(|it| {
            let percent = it.amount.used_fraction()? * 100.0;
            Some((it.at.0, it.resets?.0, it.length_ms?, percent))
        })
        .collect();
    dated.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.3.total_cmp(&b.3)));
    // Stretches: when each began and how full, when its window resets, and the level after
    // each reading that raised it.
    struct Stretch {
        start: (i64, f64),
        resets: i64,
        length: i64,
        levels: Vec<(i64, f64)>,
    }
    let mut stretches: Vec<Stretch> = vec![];
    for (at, resets, length, percent) in dated {
        if resets <= at {
            continue;
        }
        let begins = match stretches.last_mut() {
            Some(last) if same_cycle(Some(UtcMs(resets)), UtcMs(last.resets), last.length) => {
                let level = last.levels.last().map_or(last.start.1, |it| it.1);
                if percent > level {
                    last.levels.push((at, percent));
                }
                // Given back: what it counts from is another.
                (percent < level - 10.0).then_some((at, percent))
            }
            // Of a window before it, heard late.
            Some(last) if resets < last.resets => None,
            _ => Some((resets - length, 0.0)),
        };
        if let Some(start) = begins {
            stretches.push(Stretch {
                start,
                resets,
                length,
                levels: vec![(at, percent)],
            });
        }
    }
    let mut days: BTreeMap<Day, (f64, f64)> = BTreeMap::new();
    for stretch in &stretches {
        let Some(&(end, _)) = stretch.levels.last() else {
            continue;
        };
        let level = |at: i64| -> f64 {
            let known = stretch.levels.partition_point(|(when, _)| *when <= at);
            known
                .checked_sub(1)
                .map_or(stretch.start.1, |last| stretch.levels[last].1)
        };
        let start = stretch.start.0;
        for day in start.div_euclid(DAY_MS)..=end.div_euclid(DAY_MS) {
            let (from, to) = (start.max(day * DAY_MS), end.min((day + 1) * DAY_MS));
            let points = level(to) - level(from);
            let first = from.div_euclid(SLOT_MS_I64) + i64::from(from % SLOT_MS_I64 != 0);
            let last = to.div_euclid(SLOT_MS_I64);
            let dollars: f64 = match first < last {
                true => slots.range(first..last).map(|(_, it)| it).sum(),
                false => 0.0,
            };
            let sum = days.entry(Day(day)).or_default();
            sum.0 += points;
            sum.1 += dollars;
        }
    }
    days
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
    let mut kept = History::new(&all, series[asked].length_ms(), zone, UtcMs(now.0 - DAY_MS));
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
    let _ = write!(
        out,
        "{:<20} {:>6} {:>7}",
        "mean miss, points", "all", "signed"
    );
    for (label, _, _) in &bins {
        let _ = write!(out, " {label:>8}");
    }
    let _ = writeln!(out);
    let left = |moment: &Moment| (1.0 - moment.share) * length_ms as f64;
    for rule in Rule::ALL {
        let mut all = Sum::default();
        for moment in &fresh {
            all.add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(
            out,
            "{:<20} {:>6} {:>7}",
            rule.name(),
            all.mean(),
            all.signed()
        );
        for (_, from, to) in &bins {
            let mut sum = Sum::default();
            for moment in fresh.iter().filter(|it| (*from..*to).contains(&left(it))) {
                sum.add(moment.answer.of(rule), moment.truth);
            }
            let _ = write!(out, " {:>8}", sum.mean());
        }
        let _ = writeln!(out);
    }
    let _ = write!(out, "{:<20} {:>6} {:>7}", "moments", fresh.len(), "");
    for (_, from, to) in &bins {
        let count = fresh.iter().filter(|it| (*from..*to).contains(&left(it)));
        let _ = write!(out, " {:>8}", count.count());
    }
    let _ = writeln!(out);
    write_ranges(out, &fresh);
    write_history(out, &fresh);
    write_chosen(out, &fresh);
    write_instead(out, &fresh);
    for (title, from) in [("apart", asked.split), ("after the freeze", FROZEN)] {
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

/// How often the spend rules said what the points rules do, and why.
fn write_instead(out: &mut String, moments: &[&Moment]) {
    let mut why: BTreeMap<Instead, usize> = BTreeMap::new();
    for moment in moments {
        if let Some(instead) = moment.answer.instead {
            *why.entry(instead).or_default() += 1;
        }
    }
    let by: usize = why.values().sum();
    let reasons: Vec<_> = why
        .iter()
        .map(|(why, count)| format!("{} {count}", why.name()))
        .collect();
    let _ = writeln!(
        out,
        "spend rules went by points at {by} of {} moments ({:.0}%): {}",
        moments.len(),
        100.0 * by as f64 / moments.len().max(1) as f64,
        if reasons.is_empty() {
            "-".to_owned()
        } else {
            reasons.join(", ")
        }
    );
}

/// The week a moment is in, by its Monday.
fn week_of(at: UtcMs) -> Day {
    let day = at.0.div_euclid(DAY_MS);
    // 1970-01-01 was a Thursday.
    Day(day - (day + 3).rem_euclid(7))
}

/// The points a dollar bought, week by week and lately day by day, of windows still open too:
/// from what each limit rose by and what was spent on what it counts. Also against what each
/// limit's dollar bought before `split`, so that limits of other plans count alike: 1.00 is
/// as before, 0.50 is a limit made twice as large.
fn write_rates(out: &mut String, paid: &[BTreeMap<Day, (f64, f64)>], split: UtcMs) {
    let split_day = Day(split.0.div_euclid(DAY_MS));
    // By week and by day: points, dollars, and dollars at each limit's rate before.
    let mut weeks: BTreeMap<Day, (f64, f64, f64)> = BTreeMap::new();
    let mut days: BTreeMap<Day, (f64, f64, f64)> = BTreeMap::new();
    for days_of in paid {
        let (points, dollars) = days_of
            .range(..split_day)
            .fold((0.0, 0.0), |sum, (_, it)| (sum.0 + it.0, sum.1 + it.1));
        if points <= 0.0 || dollars <= 0.0 {
            continue;
        }
        let rate = points / dollars;
        for (day, (points, dollars)) in days_of {
            let at = UtcMs(day.0 * DAY_MS);
            for (key, sums) in [(week_of(at), &mut weeks), (*day, &mut days)] {
                let sum = sums.entry(key).or_default();
                sum.0 += points;
                sum.1 += dollars;
                sum.2 += dollars * rate;
            }
        }
    }
    let line = |(day, (points, dollars, expected)): (&Day, &(f64, f64, f64))| {
        if *dollars <= 0.0 {
            return format!("{day} -");
        }
        let against = if *expected > 0.0 {
            format!("{:.2}", points / expected)
        } else {
            "-".to_owned()
        };
        format!("{day} {:.3}/$ {against} (${dollars:.0})", points / dollars)
    };
    let weekly: Vec<_> = weeks.iter().map(line).collect();
    let _ = writeln!(
        out,
        "points a dollar bought, by week (Monday; against before {}): {}",
        moment_name(split),
        weekly.join("; ")
    );
    let recent = Day(split_day.0 - 7);
    let daily: Vec<_> = days.range(recent..).map(line).collect();
    let _ = writeln!(out, "and by day from {recent}: {}", daily.join("; "));
}

/// Whether the points a dollar buys depend on which models it was spent on: of windows that
/// reset before `split` and rose at least 5 points, the points a dollar bought against the
/// middle of their limit's, where a model had less of the spending than its middle, and more.
fn write_mix(
    out: &mut String,
    moments: &[Moment],
    whose: &[Whose],
    spending: &Spending,
    length_ms: i64,
    split: UtcMs,
) {
    if whose.iter().any(|it| it.model.is_some()) {
        let _ = writeln!(out, "models: one model's limit, so one model's spending");
        return;
    }
    // Of each window: its limit, the points a dollar bought, and the dollars by model.
    let mut seen = std::collections::BTreeSet::new();
    let mut windows: Vec<(usize, f64, BTreeMap<String, f64>)> = vec![];
    for moment in moments {
        let Some((points, dollars)) = moment.paid else {
            continue;
        };
        let fresh = seen.insert((moment.series, moment.resets));
        if !fresh || moment.resets >= split || points < 5.0 || dollars <= 0.0 {
            continue;
        }
        let (from, to) = (
            (moment.resets.0 - length_ms).div_euclid(SLOT_MS_I64),
            moment.resets.0.div_euclid(SLOT_MS_I64),
        );
        let mut by: BTreeMap<String, f64> = BTreeMap::new();
        for (model, slots) in whose[moment.series].models(spending) {
            let spent: f64 = slots
                .iter()
                .filter(|(slot, _)| (from..to).contains(&slot.0))
                .map(|(_, dollars)| dollars)
                .sum();
            *by.entry(family(model)).or_default() += spent;
        }
        windows.push((moment.series, points / dollars, by));
    }
    let middle = |values: &mut Vec<f64>| -> Option<f64> {
        values.sort_by(f64::total_cmp);
        values.get(values.len() / 2).copied()
    };
    let mut of: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    for (series, rate, _) in &windows {
        of.entry(*series).or_default().push(*rate);
    }
    let middles: BTreeMap<usize, f64> = of
        .into_iter()
        .filter_map(|(series, mut rates)| Some((series, middle(&mut rates)?)))
        .collect();
    let mut total: BTreeMap<String, f64> = BTreeMap::new();
    for (_, _, by) in &windows {
        for (family, dollars) in by {
            *total.entry(family.clone()).or_default() += dollars;
        }
    }
    let all: f64 = total.values().sum();
    let mut parts = vec![];
    for (family, dollars) in &total {
        if *dollars < 0.05 * all {
            continue;
        }
        let mut shares: Vec<(f64, f64)> = windows
            .iter()
            .filter_map(|(series, rate, by)| {
                let spent: f64 = by.values().sum();
                let share = by.get(family).copied().unwrap_or(0.0) / spent;
                Some((share, rate / middles.get(series)?))
            })
            .collect();
        shares.sort_by(|a, b| a.0.total_cmp(&b.0));
        let half = shares.len() / 2;
        let mut less: Vec<f64> = shares[..half].iter().map(|it| it.1).collect();
        let mut more: Vec<f64> = shares[half..].iter().map(|it| it.1).collect();
        let (Some(less), Some(more)) = (middle(&mut less), middle(&mut more)) else {
            continue;
        };
        parts.push(format!(
            "{family} {:.0}% of dollars: less {less:.2}, more {more:.2}",
            100.0 * dollars / all
        ));
    }
    let _ = writeln!(
        out,
        "models ({} windows; a dollar's points against the middle of its limit's): {}",
        windows.len(),
        parts.join("; ")
    );
}

const SLOT_MS_I64: i64 = pacer_domain::SLOT_MS;

/// A model's family, by the words in its name that say it.
fn family(model: &str) -> String {
    let model = model.to_lowercase();
    for name in ["opus", "sonnet", "haiku", "fable"] {
        if model.contains(name) {
            return name.to_owned();
        }
    }
    "other".to_owned()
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
        for moment in moments {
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
        assert_eq!(moment_name(given.split), "2026-12-21T16:00Z");
        assert!(given.spend);
        let split = asked("--split 2026-12-21 --no-spend").unwrap().unwrap();
        assert_eq!(
            split.split,
            UtcMs(Day::read("2026-12-21").unwrap().0 * DAY_MS)
        );
        assert!(!split.spend);
        let split = asked("--split 2026-12-21T07:05Z").unwrap().unwrap();
        assert_eq!(moment_name(split.split), "2026-12-21T07:05Z");
        for wrong in ["2026-12-21T24:00Z", "2026-12-21T16:00", "2026-12-21T16"] {
            assert!(asked(&format!("--split {wrong}")).is_err(), "{wrong}");
        }
        assert!(asked("--help").unwrap().is_none());
        assert!(asked("--from yesterday").is_err());
        assert!(asked("--frob").is_err());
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
