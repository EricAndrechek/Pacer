//! `pacer forecast-replay --month`: where each calendar month's spend was said to end, at noon
//! of every day of every month that is over, with only the days before it, against where it
//! did; and the same of every thirty days in a row, which is what the forecast learns from.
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

/// Of a month, so many bins of its share gone: five or six days each.
const BINS: usize = 6;

pub fn run(store: &SqliteStore, zone: &Zone, now: UtcMs, asked: &Asked) -> Result<String, Failure> {
    let read = |query: &_| -> StoreResult<_> { Ok(store.usage(query)?.value) };
    let today = zone.day_of(now);
    let all = spent_days(&read, zone, zone.slots_of(today).from)
        .map_err(|error| Failure::no_answer(format!("The store could not be read: {error}.")))?;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Months that ended from {} on; apart, from {}. Frozen {}. Answered by: {}, said only \
         where its record near this share of a month is a fifth better than the average pace's.",
        asked.from,
        asked.split,
        MONTHS_FROZEN,
        MonthRule::Chosen.name()
    );
    let (months, windows) = month_replay(&as_spent(&together(&all)));
    write_kind(&mut out, "all accounts together", &months, &windows, asked);
    let (mut months, mut windows) = (vec![], vec![]);
    for account in all.values() {
        let (of_months, of_windows) = month_replay(&as_spent(account));
        months.extend(of_months);
        windows.extend(of_windows);
    }
    let name = format!("each of {} on its own, added up", all.len());
    write_kind(&mut out, &name, &months, &windows, asked);
    Ok(out)
}

fn is_asked(moment: &MonthMoment, asked: &Asked) -> bool {
    moment.ends >= asked.from && asked.until.is_none_or(|until| moment.ends < until)
}

fn bin(moment: &MonthMoment) -> usize {
    ((moment.share * BINS as f64) as usize).min(BINS - 1)
}

fn write_kind(
    out: &mut String,
    name: &str,
    months: &[MonthMoment],
    windows: &[MonthMoment],
    asked: &Asked,
) {
    let months: Vec<&MonthMoment> = months.iter().filter(|it| is_asked(it, asked)).collect();
    let mut scored: Vec<_> = months.iter().map(|it| (it.month, it.ends)).collect();
    scored.dedup();
    let _ = writeln!(
        out,
        "\n== spend of a calendar month, {name}: {} moments of {} months",
        months.len(),
        scored.len()
    );
    write_table(out, &months);
    for (title, from) in [("apart", asked.split), ("after the freeze", MONTHS_FROZEN)] {
        let late: Vec<&MonthMoment> = months
            .iter()
            .copied()
            .filter(|it| it.ends >= from)
            .collect();
        write_signed(out, title, &late);
    }
    let windows: Vec<&MonthMoment> = windows.iter().filter(|it| is_asked(it, asked)).collect();
    let _ = writeln!(
        out,
        "\n== spend of thirty days in a row, {name}: {} moments of {} thirty days",
        windows.len(),
        windows.len() / 30
    );
    write_table(out, &windows);
    for (title, from) in [("apart", asked.split), ("after the freeze", MONTHS_FROZEN)] {
        let late: Vec<&MonthMoment> = windows
            .iter()
            .copied()
            .filter(|it| it.ends >= from)
            .collect();
        write_signed(out, title, &late);
    }
}

fn write_table(out: &mut String, moments: &[&MonthMoment]) {
    let _ = write!(out, "{:<24} {:>5}", "mean miss, of the month", "all");
    for nth in 0..BINS {
        let _ = write!(out, " {:>5}", format!("<{}/{BINS}", nth + 1));
    }
    let _ = writeln!(out);
    for rule in MonthRule::ALL {
        let (mut all, mut by) = (Sum::default(), [Sum::default(); BINS]);
        for moment in moments {
            all.add(moment.answer.of(rule), moment.truth);
            by[bin(moment)].add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(out, "{:<24} {:>5}", rule.name(), all.mean());
        for sum in &by {
            let _ = write!(out, " {:>5}", sum.mean());
        }
        let _ = writeln!(out);
    }
    let _ = write!(out, "{:<24} {:>5}", "moments", moments.len());
    for nth in 0..BINS {
        let count = moments.iter().filter(|it| bin(it) == nth).count();
        let _ = write!(out, " {count:>5}");
    }
    let _ = writeln!(out);
    let is_said = |it: &&&MonthMoment| it.answer.shown;
    let _ = write!(
        out,
        "{:<24} {:>5}",
        "said at",
        share(moments.iter().filter(is_said).count(), moments.len())
    );
    for nth in 0..BINS {
        let of: Vec<_> = moments.iter().filter(|it| bin(it) == nth).collect();
        let said = of.iter().filter(|it| it.answer.shown).count();
        let _ = write!(out, " {:>5}", share(said, of.len()));
    }
    let _ = writeln!(out);
    for (title, rule) in [("chosen", MonthRule::Chosen), ("pace", MonthRule::Pace)] {
        let (mut all, mut by) = (Sum::default(), [Sum::default(); BINS]);
        for moment in moments.iter().filter(is_said) {
            all.add(moment.answer.of(rule), moment.truth);
            by[bin(moment)].add(moment.answer.of(rule), moment.truth);
        }
        let _ = write!(
            out,
            "{:<24} {:>5}",
            format!("where said, {title}"),
            all.mean()
        );
        for sum in &by {
            let _ = write!(out, " {:>5}", sum.mean());
        }
        let _ = writeln!(out);
    }
    let said: Vec<&MonthMoment> = moments.iter().filter(is_said).copied().collect();
    let _ = writeln!(
        out,
        "where said, the middle miss: chosen {}, pace {}",
        median(&said, MonthRule::Chosen),
        median(&said, MonthRule::Pace),
    );
    let (mut with, mut held, mut width) = (0, 0, 0.0);
    for moment in &said {
        let Some((low, high)) = moment.answer.range else {
            continue;
        };
        with += 1;
        held += usize::from((low - 1e-9..=high + 1e-9).contains(&moment.truth));
        width += (high - low) / moment.truth;
    }
    let _ = writeln!(
        out,
        "range of 80%, where said: given at {}; held {}; mean width {} of the month",
        share(with, said.len()),
        share(held, with),
        match with {
            0 => "-".to_owned(),
            with => format!("{:.0}%", 100.0 * width / with as f64),
        }
    );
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

fn write_signed(out: &mut String, title: &str, moments: &[&MonthMoment]) {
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
