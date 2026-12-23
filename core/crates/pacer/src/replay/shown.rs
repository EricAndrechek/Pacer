//! What would be shown of the forecasts: how often, and how that went. Aggregates only, as the
//! rest of the replay.

use std::fmt::Write;

use pacer_forecast::{KEPT, MARGIN, Moment, Rule, Withheld};

use super::bins;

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
    let (mut shown, mut paced, mut little) = (Beside::default(), Beside::default(), 0);
    for moment in moments {
        match moment.answer.withheld() {
            None => shown.add(moment),
            Some(Withheld::NoBetterThanPace) => {
                paced.add(moment);
                little += usize::from(!moment.answer.score.enough());
            }
        }
    }
    let _ = write!(
        out,
        "a number at {} of moments; no better than the pace {} (too little to tell {}). By \
         time left:",
        share(shown.count, moments.len()),
        share(paced.count, moments.len()),
        share(little, moments.len())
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
