//! `pacer forecast-replay --spend`: where each day's spend was said to end at midnight, at
//! every half hour of every day that is over, with only the days before it, against where it
//! did. Each miss is a share of what that day cost, and what is printed is those added up:
//! no account, no day and no amount.

use std::fmt::Write;

use pacer_domain::{Day, UtcMs, Zone};
use pacer_forecast::{DAYS_FROZEN, DayMoment, DayRule, day_replay};
use pacer_ports::{StoreResult, Views};
use pacer_store_sqlite::SqliteStore;

use super::Asked;
use crate::Failure;
use crate::spend_forecast::{as_spent, spent_days, together};

/// Hours of the day, so many at a time.
const HOURS: usize = 2;

pub fn run(store: &SqliteStore, zone: &Zone, now: UtcMs, asked: &Asked) -> Result<String, Failure> {
    let read = |query: &_| -> StoreResult<_> { Ok(store.usage(query)?.value) };
    let today = zone.day_of(now);
    let all = spent_days(&read, zone, zone.slots_of(today).from)
        .map_err(|error| Failure::no_answer(format!("The store could not be read: {error}.")))?;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Days from {} on; apart, from {}. Frozen {}. Answered by: {}, said only where its \
         record near the hour is a fifth better than the average pace's.",
        asked.from,
        asked.split,
        DAYS_FROZEN,
        DayRule::Chosen.name()
    );
    let days = as_spent(&together(&all));
    write_kind(
        &mut out,
        "all accounts together",
        &days,
        &day_replay(&days),
        asked,
    );
    let mut each = vec![];
    let mut pooled = vec![];
    for account in all.values() {
        let days = as_spent(account);
        pooled.extend(day_replay(&days));
        each.extend(days);
    }
    let name = format!("each of {} on its own, added up", all.len());
    write_kind(&mut out, &name, &each, &pooled, asked);
    Ok(out)
}

/// Whether `moment` is of a day that `asked` is about.
fn is_asked(moment: &DayMoment, asked: &Asked) -> bool {
    moment.day >= asked.from && asked.until.is_none_or(|until| moment.day < until)
}

#[derive(Default, Clone, Copy)]
pub(super) struct Sum {
    count: usize,
    missed: f64,
    signed: f64,
}

impl Sum {
    pub(super) fn add(&mut self, said: f64, truth: f64) {
        self.count += 1;
        self.missed += (said - truth).abs() / truth;
        self.signed += (said - truth) / truth;
    }

    pub(super) fn mean(&self) -> String {
        match self.count {
            0 => "-".to_owned(),
            count => format!("{:.0}%", 100.0 * self.missed / count as f64),
        }
    }

    pub(super) fn signed(&self) -> String {
        match self.count {
            0 => "-".to_owned(),
            count => format!("{:+.0}%", 100.0 * self.signed / count as f64),
        }
    }
}

/// The middle miss, as a share of the day.
fn median(moments: &[&DayMoment], rule: DayRule) -> String {
    let mut misses: Vec<f64> = moments
        .iter()
        .map(|it| (it.answer.of(rule) - it.truth).abs() / it.truth)
        .collect();
    if misses.is_empty() {
        return "-".to_owned();
    }
    misses.sort_by(f64::total_cmp);
    format!("{:.0}%", 100.0 * misses[misses.len() / 2])
}

fn hour(moment: &DayMoment) -> usize {
    ((moment.share * 24.0) as usize / HOURS).min(24 / HOURS - 1)
}

fn write_kind(
    out: &mut String,
    name: &str,
    days: &[pacer_forecast::SpentDay],
    moments: &[DayMoment],
    asked: &Asked,
) {
    let asked_days = days
        .iter()
        .filter(|it| it.day >= asked.from && asked.until.is_none_or(|until| it.day < until));
    let (mut unpriced, mut nothing) = (0, 0);
    for day in asked_days {
        if day.unpriced {
            unpriced += 1;
        } else if day.total() <= 0.0 {
            nothing += 1;
        }
    }
    let asked_moments: Vec<&DayMoment> = moments.iter().filter(|it| is_asked(it, asked)).collect();
    let early = asked_moments.iter().filter(|it| it.answer.early).count();
    // What is said nothing of is not scored: too little was spent to tell.
    let fresh: Vec<&DayMoment> = asked_moments
        .iter()
        .copied()
        .filter(|it| !it.answer.early)
        .collect();
    let mut scored: Vec<Day> = fresh.iter().map(|it| it.day).collect();
    scored.dedup();
    let _ = writeln!(out, "\n== spend of a day, {name}");
    let _ = writeln!(
        out,
        "{} moments of {} days scored; not scored: {} days with a request of no known price, \
         {} that cost nothing",
        fresh.len(),
        scored.len(),
        unpriced,
        nothing
    );
    let _ = writeln!(
        out,
        "Early (too little spent yet), not scored: {} of the moments. A day one (no earlier \
         day, all said the pace): {}",
        share(early, asked_moments.len()),
        fresh.iter().filter(|it| it.answer.day_one).count()
    );
    let bins = 24 / HOURS;
    let _ = write!(out, "{:<24} {:>5}", "mean miss, of the day", "all");
    for bin in 0..bins {
        let _ = write!(out, " {:>5}", format!("{}h", (bin + 1) * HOURS));
    }
    let _ = writeln!(out);
    for rule in DayRule::ALL {
        let (mut all, mut by) = (Sum::default(), vec![Sum::default(); bins]);
        for moment in &fresh {
            all.add(moment.answer.of(rule), moment.truth);
            by[hour(moment)].add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(out, "{:<24} {:>5}", rule.name(), all.mean());
        for sum in &by {
            let _ = write!(out, " {:>5}", sum.mean());
        }
        let _ = writeln!(out);
    }
    let _ = write!(out, "{:<24} {:>5}", "moments", fresh.len());
    for bin in 0..bins {
        let count = fresh.iter().filter(|it| hour(it) == bin).count();
        let _ = write!(out, " {count:>5}");
    }
    let _ = writeln!(out);
    write_said(out, &fresh, bins);
    write_range(out, &fresh);
    write_chosen(out, &fresh);
    for (title, from) in [("apart", asked.split), ("after the freeze", DAYS_FROZEN)] {
        let late: Vec<&DayMoment> = moments
            .iter()
            .filter(|it| it.day >= from && asked.until.is_none_or(|until| it.day < until))
            .filter(|it| !it.answer.early)
            .collect();
        write_signed(out, title, &late);
    }
}

/// Where a number is said, and how it did there against the pace at the same moments.
fn write_said(out: &mut String, moments: &[&DayMoment], bins: usize) {
    let is_said = |it: &&&DayMoment| it.answer.shown;
    let _ = write!(
        out,
        "{:<24} {:>5}",
        "said at",
        share(moments.iter().filter(is_said).count(), moments.len())
    );
    for bin in 0..bins {
        let of: Vec<_> = moments.iter().filter(|it| hour(it) == bin).collect();
        let said = of.iter().filter(|it| it.answer.shown).count();
        let _ = write!(out, " {:>5}", share(said, of.len()));
    }
    let _ = writeln!(out);
    for rule in [DayRule::Chosen, DayRule::Pace] {
        let (mut all, mut by) = (Sum::default(), vec![Sum::default(); bins]);
        for moment in moments.iter().filter(is_said) {
            all.add(moment.answer.of(rule), moment.truth);
            by[hour(moment)].add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(
            out,
            "{:<24} {:>5}",
            format!("where said, {}", short(rule)),
            all.mean()
        );
        for sum in &by {
            let _ = write!(out, " {:>5}", sum.mean());
        }
        let _ = writeln!(out);
    }
    let said: Vec<&DayMoment> = moments.iter().filter(is_said).copied().collect();
    let _ = writeln!(
        out,
        "where said, the middle miss: chosen {}, pace {}",
        median(&said, DayRule::Chosen),
        median(&said, DayRule::Pace),
    );
}

fn short(rule: DayRule) -> &'static str {
    match rule {
        DayRule::Chosen => "chosen",
        DayRule::Pace => "pace",
        other => other.name(),
    }
}

pub(super) fn share(part: usize, of: usize) -> String {
    match of {
        0 => "-".to_owned(),
        of => format!("{:.0}%", 100.0 * part as f64 / of as f64),
    }
}

/// How often the pick's range held where it was given, and how wide it was, as a share of the
/// day.
fn write_range(out: &mut String, moments: &[&DayMoment]) {
    let (mut with, mut held, mut width) = (0, 0, 0.0);
    for moment in moments.iter().filter(|it| it.answer.shown) {
        let Some((low, high)) = moment.answer.range(DayRule::Picked) else {
            continue;
        };
        with += 1;
        held += usize::from((low - 1e-9..=high + 1e-9).contains(&moment.truth));
        width += (high - low) / moment.truth;
    }
    let said = moments.iter().filter(|it| it.answer.shown).count();
    let _ = writeln!(
        out,
        "range of 80%, where said: given at {}; held {}; mean width {} of the day",
        share(with, said),
        share(held, with),
        match with {
            0 => "-".to_owned(),
            with => format!("{:.0}%", 100.0 * width / with as f64),
        }
    );
}

fn write_chosen(out: &mut String, moments: &[&DayMoment]) {
    let mut chosen: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for moment in moments.iter().filter(|it| it.answer.shown) {
        *chosen.entry(moment.answer.chosen.name()).or_default() += 1;
    }
    let chosen: Vec<_> = chosen
        .iter()
        .map(|(name, count)| format!("{name} {count}"))
        .collect();
    let _ = writeln!(out, "chosen, where said: {}", chosen.join(", "));
}

fn write_signed(out: &mut String, title: &str, moments: &[&DayMoment]) {
    let mut days: Vec<Day> = moments.iter().map(|it| it.day).collect();
    days.dedup();
    let _ = write!(
        out,
        "{title}: {} moments of {} days; mean miss (mean said - truth):",
        moments.len(),
        days.len()
    );
    for rule in DayRule::ALL {
        let mut sum = Sum::default();
        for moment in moments {
            sum.add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(out, " {} {} ({})", rule.name(), sum.mean(), sum.signed());
    }
    let _ = writeln!(out);
}
