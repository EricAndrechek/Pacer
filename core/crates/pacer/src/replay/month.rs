//! `pacer forecast-replay --month`: where each calendar month's spend was said to end, at noon
//! of every day of every month that is over, with only the days before that noon, against where
//! it did; and the same of every thirty days in a row, which is what the forecast learns from.
//! Each miss is a share of what that month cost, and what is printed is those added up: no
//! account, no day and no amount.

use std::collections::BTreeMap;
use std::fmt::Write;

use pacer_domain::{UtcMs, Zone};
use pacer_forecast::{MONTHS_FROZEN, MonthMoment, MonthRule, month_replay};
use pacer_ports::{StoreResult, Views};
use pacer_store_sqlite::SqliteStore;

use super::Asked;
use super::spend::{Sum, share};
use crate::Failure;
use crate::spend_forecast::{as_spent, spent_days, together};

/// Days of a month, so many at a time, for the table of every rule.
const DAYS: usize = 5;
/// The longest month.
const LONGEST: usize = 31;

pub fn run(store: &SqliteStore, zone: &Zone, now: UtcMs, asked: &Asked) -> Result<String, Failure> {
    let read = |query: &_| -> StoreResult<_> { Ok(store.usage(query)?.value) };
    let today = zone.day_of(now);
    let all = spent_days(&read, zone, zone.slots_of(today).from)
        .map_err(|error| Failure::no_answer(format!("The store could not be read: {error}.")))?;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Months that ended from {} on; apart, from {}. Frozen {}. Answered by: {}, said only \
         where its record near this share of a month is a fifth better than the average \
         pace's and it missed less at two in three of those moments, and the average pace \
         elsewhere. Each moment is noon of a day; each miss a share of what that month cost.",
        asked.from,
        asked.split,
        MONTHS_FROZEN,
        MonthRule::Chosen.name()
    );
    let (months, windows) = month_replay(&as_spent(&together(&all)));
    write_kind(
        &mut out,
        "all accounts together",
        &months,
        &windows,
        asked,
        true,
    );
    let (mut months, mut windows) = (vec![], vec![]);
    for account in all.values() {
        let (of_months, of_windows) = month_replay(&as_spent(account));
        months.extend(of_months);
        windows.extend(of_windows);
    }
    let name = format!("each of {} on its own, added up", all.len());
    write_kind(&mut out, &name, &months, &windows, asked, false);
    Ok(out)
}

fn is_asked(moment: &MonthMoment, asked: &Asked) -> bool {
    moment.ends >= asked.from && asked.until.is_none_or(|until| moment.ends < until)
}

/// Of `name`, whose ranges are `given` or, as of one account alone, not: then what they would
/// have held is printed, which is why they are not.
fn write_kind(
    out: &mut String,
    name: &str,
    months: &[MonthMoment],
    windows: &[MonthMoment],
    asked: &Asked,
    given: bool,
) {
    let months: Vec<&MonthMoment> = months.iter().filter(|it| is_asked(it, asked)).collect();
    let _ = writeln!(
        out,
        "\n== spend of a calendar month, {name}: {} moments of {} months",
        months.len(),
        count(&months)
    );
    write_by_day(out, &months, asked);
    write_rules(out, &months, LONGEST);
    write_said(out, &months, given);
    let windows: Vec<&MonthMoment> = windows.iter().filter(|it| is_asked(it, asked)).collect();
    let _ = writeln!(
        out,
        "\n== spend of thirty days in a row, {name}, which it learns from: {} moments of {} \
         thirty days",
        windows.len(),
        count(&windows)
    );
    write_rules(out, &windows, 30);
    write_said(out, &windows, given);
    for (title, from) in [("apart", asked.split), ("after the freeze", MONTHS_FROZEN)] {
        let late: Vec<&MonthMoment> = windows
            .iter()
            .copied()
            .filter(|it| it.ends >= from)
            .collect();
        write_line(out, title, &late);
    }
}

/// How many months, or thirty days, the moments are of: each has one at noon of its first day.
/// Those of every account end on the same days, so the days they end on would not tell them.
fn count(moments: &[&MonthMoment]) -> usize {
    moments.iter().filter(|it| it.nth == 0).count()
}

/// Where said and at every moment, by the day of the month: what is said against the average
/// pace at the same moments. Then the same of every day, of those from the split on, and of
/// those after the freeze.
fn write_by_day(out: &mut String, moments: &[&MonthMoment], asked: &Asked) {
    let _ = writeln!(
        out,
        "{:<18} {:>7} {:>6} | {:>11} {:>6} | {:>11} {:>6}",
        "mean miss, by day", "moments", "said", "said:chosen", "pace", "all:chosen", "pace"
    );
    for nth in 0..LONGEST {
        let of: Vec<&MonthMoment> = moments.iter().copied().filter(|it| it.nth == nth).collect();
        if !of.is_empty() {
            write_row(out, &format!("{}", nth + 1), &of);
        }
    }
    write_row(out, "all", moments);
    for (title, from) in [("apart", asked.split), ("after the freeze", MONTHS_FROZEN)] {
        let late: Vec<&MonthMoment> = moments
            .iter()
            .copied()
            .filter(|it| it.ends >= from)
            .collect();
        write_row(out, title, &late);
    }
}

fn write_row(out: &mut String, title: &str, moments: &[&MonthMoment]) {
    let said: Vec<&MonthMoment> = moments
        .iter()
        .copied()
        .filter(|it| it.answer.shown)
        .collect();
    let mean = |of: &[&MonthMoment], rule: MonthRule| {
        let mut sum = Sum::default();
        for moment in of {
            sum.add(moment.answer.of(rule), moment.truth);
        }
        sum.mean()
    };
    let _ = writeln!(
        out,
        "{:<18} {:>7} {:>6} | {:>11} {:>6} | {:>11} {:>6}",
        title,
        moments.len(),
        share(said.len(), moments.len()),
        mean(&said, MonthRule::Chosen),
        mean(&said, MonthRule::Pace),
        mean(moments, MonthRule::Chosen),
        mean(moments, MonthRule::Pace),
    );
}

/// Every rule's mean miss, by so many days of the month at a time.
fn write_rules(out: &mut String, moments: &[&MonthMoment], longest: usize) {
    let bins = longest.div_ceil(DAYS);
    let bin = |moment: &MonthMoment| (moment.nth / DAYS).min(bins - 1);
    let _ = write!(out, "{:<24} {:>5}", "mean miss, of the month", "all");
    for nth in 0..bins {
        let (from, to) = (nth * DAYS + 1, ((nth + 1) * DAYS).min(longest));
        let _ = write!(out, " {:>6}", format!("{from}-{to}"));
    }
    let _ = writeln!(out);
    for rule in MonthRule::ALL {
        let (mut all, mut by) = (Sum::default(), vec![Sum::default(); bins]);
        for moment in moments {
            all.add(moment.answer.of(rule), moment.truth);
            by[bin(moment)].add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(out, "{:<24} {:>5}", rule.name(), all.mean());
        for sum in &by {
            let _ = write!(out, " {:>6}", sum.mean());
        }
        let _ = writeln!(out);
    }
    let _ = write!(out, "{:<24} {:>5}", "said at", "");
    for nth in 0..bins {
        let of: Vec<_> = moments.iter().filter(|it| bin(it) == nth).collect();
        let said = of.iter().filter(|it| it.answer.shown).count();
        let _ = write!(out, " {:>6}", share(said, of.len()));
    }
    let _ = writeln!(out);
    for (title, rule) in [
        ("where said, chosen", MonthRule::Chosen),
        ("where said, pace", MonthRule::Pace),
    ] {
        let (mut all, mut by) = (Sum::default(), vec![Sum::default(); bins]);
        for moment in moments.iter().filter(|it| it.answer.shown) {
            all.add(moment.answer.of(rule), moment.truth);
            by[bin(moment)].add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(out, "{:<24} {:>5}", title, all.mean());
        for sum in &by {
            let _ = write!(out, " {:>6}", sum.mean());
        }
        let _ = writeln!(out);
    }
}

/// The middle miss where said, the range, and which rule was said.
fn write_said(out: &mut String, moments: &[&MonthMoment], given: bool) {
    let said: Vec<&MonthMoment> = moments
        .iter()
        .copied()
        .filter(|it| it.answer.shown)
        .collect();
    let _ = writeln!(
        out,
        "where said, the middle miss: chosen {}, pace {}",
        median(&said, MonthRule::Chosen),
        median(&said, MonthRule::Pace),
    );
    for (title, of) in [
        ("where said", &said),
        ("at every moment", &moments.to_vec()),
    ] {
        let (mut with, mut held, mut width) = (0, 0, 0.0);
        for moment in of {
            let Some((low, high)) = moment.answer.range else {
                continue;
            };
            with += 1;
            held += usize::from((low - 1e-9..=high + 1e-9).contains(&moment.truth));
            width += (high - low) / moment.truth;
        }
        let _ = writeln!(
            out,
            "range of 80%{}, {title}: given at {}; held {}; mean width {} of the month",
            if given {
                ""
            } else {
                " (none is given of one account: had they been)"
            },
            share(with, of.len()),
            share(held, with),
            match with {
                0 => "-".to_owned(),
                #[allow(clippy::cast_precision_loss)]
                with => format!("{:.0}%", 100.0 * width / with as f64),
            }
        );
    }
    let mut chosen: BTreeMap<&str, usize> = BTreeMap::new();
    for moment in &said {
        *chosen.entry(moment.answer.chosen.name()).or_default() += 1;
    }
    let chosen: Vec<_> = chosen
        .iter()
        .map(|(name, count)| format!("{name} {count}"))
        .collect();
    let _ = writeln!(out, "chosen, where said: {}", chosen.join(", "));
}

/// The middle miss, as a share of the month.
fn median(moments: &[&MonthMoment], rule: MonthRule) -> String {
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

/// Of `moments`, where said and over all of them, and every rule's mean miss, signed too.
fn write_line(out: &mut String, title: &str, moments: &[&MonthMoment]) {
    let said: Vec<&MonthMoment> = moments
        .iter()
        .copied()
        .filter(|it| it.answer.shown)
        .collect();
    let mut both = (Sum::default(), Sum::default());
    for moment in &said {
        both.0
            .add(moment.answer.of(MonthRule::Chosen), moment.truth);
        both.1.add(moment.answer.of(MonthRule::Pace), moment.truth);
    }
    let _ = write!(
        out,
        "{title}: {} moments, said at {}, where said chosen {} pace {}; mean miss (mean said - \
         truth):",
        moments.len(),
        share(said.len(), moments.len()),
        both.0.mean(),
        both.1.mean(),
    );
    for rule in MonthRule::ALL {
        let mut sum = Sum::default();
        for moment in moments {
            sum.add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(out, " {} {} ({})", rule.name(), sum.mean(), sum.signed());
    }
    let _ = writeln!(out);
}
