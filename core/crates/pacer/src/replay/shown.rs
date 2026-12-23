//! What would be shown of the forecasts, and the claims that a limit may be reached: how often,
//! and how that went. Aggregates only, as the rest of the replay.

use std::fmt::Write;

use pacer_forecast::{KEPT, MARGIN, Moment, Rule, Withheld};

use super::{DAY_MS, bins};

const HOUR_MS: f64 = 60.0 * MINUTE_MS;

const MINUTE_MS: f64 = 60_000.0;

/// Shares of the window, for the claims.
const SHARES: [(f64, f64); 5] = [(0.1, 0.3), (0.3, 0.5), (0.5, 0.7), (0.7, 0.9), (0.9, 1.0)];

pub(super) fn write(out: &mut String, title: &str, length_ms: i64, moments: &[&Moment]) {
    // A day one is said to be one, and nothing is shown of it.
    let moments: Vec<&Moment> = moments
        .iter()
        .copied()
        .filter(|it| !it.answer.day_one)
        .collect();
    let _ = writeln!(
        out,
        "-- shown, {title}: {} moments but those of a day one",
        moments.len()
    );
    if moments.is_empty() {
        return;
    }
    write_shown(out, length_ms, &moments);
    write_margins(out, &moments);
    write_claims(out, &moments);
    write_times(out, length_ms, &moments);
}

#[derive(Default)]
struct Beside {
    count: usize,
    missed: f64,
    pace: f64,
}

impl Beside {
    fn add(&mut self, moment: &Moment) {
        self.count += 1;
        self.missed += (moment.answer.of(KEPT) - moment.truth).abs();
        self.pace += (moment.answer.of(Rule::Pace) - moment.truth).abs();
    }

    fn said(&self) -> String {
        if self.count == 0 {
            return "-".to_owned();
        }
        let of = self.count as f64;
        let (missed, pace) = (self.missed / of, self.pace / of);
        if self.pace < 1e-9 {
            return format!("{missed:.1} against {pace:.1}");
        }
        let more = self.missed / self.pace - 1.0;
        format!("{missed:.1} against {pace:.1} ({:+.0}%)", 100.0 * more)
    }
}

fn share(part: usize, of: usize) -> String {
    match of {
        0 => "-".to_owned(),
        of => format!("{:.0}%", 100.0 * part as f64 / of as f64),
    }
}

/// How often a number is given, by time left, and how much it and the average pace missed
/// where it was, and where it was held back.
fn write_shown(out: &mut String, length_ms: i64, moments: &[&Moment]) {
    let (mut shown, mut paced, mut unsure, mut little) =
        (Beside::default(), Beside::default(), 0, 0);
    for moment in moments {
        match moment.answer.withheld() {
            None => shown.add(moment),
            Some(Withheld::NoBetterThanPace) => {
                paced.add(moment);
                little += usize::from(!moment.answer.score.enough());
            }
            Some(Withheld::Unsure) => unsure += 1,
        }
    }
    let _ = write!(
        out,
        "a number at {} of moments; no better than the pace {} (too little to tell {}); unsure \
         {}. By time left:",
        share(shown.count, moments.len()),
        share(paced.count, moments.len()),
        share(little, moments.len()),
        share(unsure, moments.len())
    );
    let left = |moment: &Moment| (1.0 - moment.share) * length_ms as f64;
    for (label, from, to) in bins(length_ms) {
        let within: Vec<_> = moments
            .iter()
            .filter(|it| (from..to).contains(&left(it)))
            .collect();
        let given = within
            .iter()
            .filter(|it| it.answer.withheld().is_none())
            .count();
        let _ = write!(out, " {label} {}", share(given, within.len()));
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "missed, points: where a number is given {}, the pace's; where no better than the \
         pace {}",
        shown.said(),
        paced.said()
    );
}

/// The gate by the pace alone, at other margins.
fn write_margins(out: &mut String, moments: &[&Moment]) {
    let _ = write!(
        out,
        "better than the pace by a margin of (shown, missed against):"
    );
    for margin in [0.0, 0.05, MARGIN, 0.2] {
        let mut shown = Beside::default();
        for moment in moments {
            if moment.answer.score.beats_pace_by(margin) {
                shown.add(moment);
            }
        }
        let _ = write!(
            out,
            " {margin}: {} {};",
            share(shown.count, moments.len()),
            shown.said()
        );
    }
    let _ = writeln!(out);
}

/// Of moments where the limit was not reached yet: of the claims that it will be, how many were
/// right (precision), and of the windows that were reached after a moment, at how many it was
/// said (recall). As said, and with the record's two in three.
fn write_claims(out: &mut String, moments: &[&Moment]) {
    let open: Vec<&Moment> = moments
        .iter()
        .copied()
        .filter(|it| it.level < 100.0 - 1e-9)
        .collect();
    for (name, said) in [
        (
            "as said",
            (|it: &Moment| it.answer.said.claims) as fn(&Moment) -> bool,
        ),
        ("2 in 3", |it: &Moment| it.answer.may_hit()),
    ] {
        let _ = write!(
            out,
            "may hit, {name} (right of claims; claimed of reached), by share of the window:"
        );
        for (from, to) in SHARES.into_iter().chain([(0.0, 1.0)]) {
            let (mut claims, mut right, mut reached) = (0, 0, 0);
            for moment in open.iter().filter(|it| (from..to).contains(&it.share)) {
                let was = moment.reached.is_some();
                claims += usize::from(said(moment));
                right += usize::from(said(moment) && was);
                reached += usize::from(was);
            }
            let label = if from == 0.0 {
                "all".to_owned()
            } else {
                format!("{from}-{to}")
            };
            let _ = write!(
                out,
                " {label} {right}/{claims} {}, {right}/{reached} {};",
                share(right, claims),
                share(right, reached)
            );
        }
        let _ = writeln!(out);
    }
}

/// Of the claims that were right, how near the crossing was to the time said.
fn write_times(out: &mut String, length_ms: i64, moments: &[&Moment]) {
    // In minutes of a 5-hour limit, in hours of a week.
    let (unit, of) = if length_ms < DAY_MS {
        (MINUTE_MS, "minutes")
    } else {
        (HOUR_MS, "hours")
    };
    for (name, gated) in [("as said", false), ("2 in 3", true)] {
        let mut errors = vec![];
        let (mut held, mut to_go) = (0, vec![]);
        for moment in moments {
            let said = &moment.answer.said;
            let claimed = if gated {
                moment.answer.may_hit()
            } else {
                said.claims
            };
            let (Some(hits_in), Some(reached), true) = (said.hits_in, moment.reached, claimed)
            else {
                continue;
            };
            let reached_in = reached.0 - moment.at.0;
            errors.push((hits_in - reached_in).abs() as f64 / unit);
            to_go.push(reached_in as f64 / unit);
            held += usize::from(said.time_held(Some(reached_in)));
        }
        let given = moments
            .iter()
            .filter(|it| it.answer.hits_in().is_some())
            .count();
        let _ = writeln!(
            out,
            "time to it, {name}: of {} claims that were right and had a time, {} within a \
             quarter or 10 minutes; off by a median {} {of}, of {} to go. Moments it is given \
             at: {}",
            errors.len(),
            share(held, errors.len()),
            median(&mut errors),
            median(&mut to_go),
            given
        );
    }
}

fn median(values: &mut [f64]) -> String {
    values.sort_by(f64::total_cmp);
    match values.get(values.len() / 2) {
        Some(middle) => format!("{middle:.0}"),
        None => "-".to_owned(),
    }
}
