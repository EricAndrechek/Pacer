//! Pacer 0.9's curve fits (`BurnTrajectoryModels.swift`, `TrendEstimator.swift`): each fits
//! the readings of the open window so far and draws its line on to the reset. What is said is
//! what 0.9 showed of a line ([`displayed`]): moved up to the level now, never under it, and
//! never over the whole limit.
//!
//! Ported as they were, the arithmetic in the same order, so that they say what 0.9 said of the
//! same readings: 0.9's own record is what they are checked against
//! (`core/tools/parity/forecast-0.9.py`). A fit that has too little to go by says nothing, as in
//! 0.9: it is not scored there ([`crate::Answer::had`]).

use crate::windows::Window;

const HOUR_MS: f64 = 3_600_000.0;
const HOUR_S: f64 = 3_600.0;

/// 0.9 fit on every poll it made, most a minute apart and a tenth more than five, and the
/// windows here keep only the readings that changed the level. A line fitted through the
/// changes alone weighs a stretch that stayed put as two readings, however long it lasted: so
/// between them a poll is put back every so often, at the level then, but none where nobody
/// read the window ([`crate::windows::UNREAD_MS`]), which 0.9 had no readings of either. On the
/// owner's history (2026-12-23, `core/docs/forecast-roster.md`) a poll a minute came no closer
/// to what 0.9 said. `diurnal-rate` learns from the same polls, each counted as the minutes of
/// 0.9's it stands for ([`crate::diurnal::Cells::learn`]).
pub(crate) const POLL_MS: i64 = 5 * 60_000;

/// `linear-recent`: the line is fitted through this share of the window, the newest.
const LINEAR_LOOKBACK: f64 = 0.3;
/// `recency-weighted` and `damped-acceleration`: a reading counts half as much this share of the
/// window older.
const HALF_LIFE: f64 = 0.15;
/// `kalman-trend`: how much its pace may change (points an hour per root hour) and how far a
/// reading is off (points). 0.9 fixed both and never tuned them.
const PROCESS_NOISE: f64 = 0.5;
const MEASUREMENT_NOISE: f64 = 0.5;

/// What a fit sees of a window at one moment, as 0.9's `PartialCycle` had it: times in hours
/// since the window began, or since it last fell, which 0.9 began a window again at.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Seen {
    /// When it began, in milliseconds.
    pub start_ms: i64,
    /// Hours since `start_ms`, and the level then. The oldest first, none after now.
    pub points: Vec<(f64, f64)>,
    pub now: f64,
    pub resets: f64,
    /// The same, in milliseconds.
    pub now_ms: i64,
    pub resets_ms: i64,
    /// The level now.
    pub used: f64,
}

impl Seen {
    /// Of `window` at `at`, from what was read by then: the readings that changed its level,
    /// and a poll every [`POLL_MS`] after each, at its level, up to the next or to `at`, but
    /// for the stretches nobody read, and from the last reading on, where that was long ago.
    /// After a fall, only what came since, as 0.9 had it. A window opens at nothing: where it
    /// was first read later, that is a reading too, as in 0.9. Nothing before its first reading.
    pub fn of(window: &Window, at: i64) -> Option<Self> {
        let changes = window.changes();
        let known = &changes[..changes.partition_point(|(when, _)| *when <= at)];
        // The level falls only where the limit was given back.
        let fell = known.windows(2).rposition(|pair| pair[1].1 < pair[0].1);
        let known = &known[fell.map_or(0, |before| before + 1)..];
        let (first, _) = *known.first()?;
        let start_ms = if fell.is_some() { first } else { window.start };
        let hours = |ms: i64| (ms - start_ms) as f64 / HOUR_MS;
        let mut points = Vec::with_capacity(known.len() + 1);
        if fell.is_none() && first > start_ms + 1_000 {
            points.push((0.0, 0.0));
        }
        polled(window, known, at, POLL_MS, |ms, level| {
            points.push((hours(ms), level));
        });
        let used = known.last().map(|(_, level)| *level)?;
        Some(Self {
            start_ms,
            points,
            now: hours(at),
            resets: hours(window.resets),
            now_ms: at,
            resets_ms: window.resets,
            used,
        })
    }

    /// Of readings as they are, as 0.9's `PartialCycle` made them: those after `now` are left
    /// out, and a window first read after it began opens at nothing.
    #[cfg(test)]
    pub fn of_readings(
        start_ms: i64,
        readings: &[(i64, f64)],
        now_ms: i64,
        resets_ms: i64,
    ) -> Self {
        let hours = |ms: i64| (ms - start_ms) as f64 / HOUR_MS;
        let mut points: Vec<(f64, f64)> = readings
            .iter()
            .filter(|(at, _)| *at <= now_ms)
            .map(|(at, level)| (hours(*at), *level))
            .collect();
        if readings
            .first()
            .is_some_and(|(at, _)| *at > start_ms + 1_000)
        {
            points.insert(0, (0.0, 0.0));
        }
        let used = points.last().map_or(0.0, |(_, level)| *level);
        Self {
            start_ms,
            points,
            now: hours(now_ms),
            resets: hours(resets_ms),
            now_ms,
            resets_ms,
            used,
        }
    }

    /// How long the window is, in hours: from when it began, or last fell, to its reset.
    fn duration(&self) -> f64 {
        self.resets
    }
}

/// `known`, readings of `window` that changed its level up to `at`, each with a poll put back
/// every `step` after it, at its level, up to the next or to where it was read until by `at`
/// ([`Window::read_until`]), but none in a stretch nobody read, as 0.9 had none there: each
/// given to `put` in order, when in milliseconds and the level then.
pub(crate) fn polled(
    window: &Window,
    known: &[(i64, f64)],
    at: i64,
    step: i64,
    mut put: impl FnMut(i64, f64),
) {
    // Of the stretches nobody read, those over by then: one still going on at `at` is where
    // reading stopped, and is known only as that.
    let until = window.read_until(at);
    let unread = window.unread();
    let unread = &unread[..unread.partition_point(|(_, to)| *to <= at)];
    let mut last = None;
    for (nth, (when, level)) in known.iter().enumerate() {
        let next = known
            .get(nth + 1)
            .map_or(until.saturating_add(1), |(next, _)| *next);
        let mut poll = *when;
        let gaps = &unread[unread.partition_point(|(from, _)| *from < *when)..];
        for (from, to) in gaps.iter().take_while(|(from, _)| *from < next) {
            while poll < *from {
                put(poll, *level);
                poll += step;
            }
            // The last reading before it, and the first after, if it did not change.
            put(*from, *level);
            last = Some(*from);
            poll = *to;
        }
        while poll < next {
            put(poll, *level);
            last = Some(poll);
            poll += step;
        }
    }
    if until < at && last.is_some_and(|last| last < until) {
        let level = known.last().map_or(0.0, |(_, level)| *level);
        put(until, level);
    }
}

/// A fitted line, to be read at any time: hours since the window began.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Curve {
    /// `slope · t + intercept`.
    Line { slope: f64, intercept: f64 },
    /// `base + per_hour · (t − origin)`.
    From {
        base: f64,
        per_hour: f64,
        origin: f64,
    },
    /// A trend, read from `now` on.
    Trend { fit: Trend, now: f64 },
    /// `ceiling · (1 − e^(−k t))`.
    Saturating { ceiling: f64, k: f64 },
}

impl Curve {
    pub fn at(&self, t: f64) -> f64 {
        match *self {
            Self::Line { slope, intercept } => slope * t + intercept,
            Self::From {
                base,
                per_hour,
                origin,
            } => base + per_hour * (t - origin),
            Self::Trend { fit, now } => fit.after(t - now),
            Self::Saturating { ceiling, k } => ceiling * (1.0 - (-k * t).exp()),
        }
    }
}

/// What 0.9 showed of a line, and graded (`BurnTrajectory.displayedAtReset`): moved up so that
/// it passes through the level now, never down, as a smoothed line sits under a reading that
/// just jumped; then never under the level, nor over the whole limit. Nothing of a line that
/// is no number.
pub(crate) fn displayed(curve: &Curve, seen: &Seen) -> Option<f64> {
    let anchor = (seen.used - curve.at(seen.now)).max(0.0);
    let value = (curve.at(seen.resets) + anchor).max(seen.used).min(100.0);
    value.is_finite().then_some(value)
}

/// `linear-recent`: a least-squares line through the readings of the last [`LINEAR_LOOKBACK`]
/// of the window, or through all of them where that has fewer than two.
pub(crate) fn linear_recent(seen: &Seen) -> Option<Curve> {
    let cutoff = seen.now - seen.duration() * LINEAR_LOOKBACK;
    let recent = seen.points.iter().filter(|(t, _)| *t >= cutoff).count();
    let (slope, intercept) = if recent >= 2 {
        line(seen.points.iter().filter(|(t, _)| *t >= cutoff))?
    } else if seen.points.len() >= 2 {
        line(seen.points.iter())?
    } else {
        return None;
    };
    Some(Curve::Line { slope, intercept })
}

/// The least-squares line, summed in 0.9's order.
fn line<'a>(points: impl Iterator<Item = &'a (f64, f64)> + Clone) -> Option<(f64, f64)> {
    let n = points.clone().count() as f64;
    let sx = points.clone().fold(0.0, |sum, (x, _)| sum + x);
    let sy = points.clone().fold(0.0, |sum, (_, y)| sum + y);
    let sxx = points.clone().fold(0.0, |sum, (x, _)| sum + x * x);
    let sxy = points.fold(0.0, |sum, (x, y)| sum + x * y);
    let det = n * sxx - sx * sx;
    if det.abs() <= 1e-9 {
        return None;
    }
    Some(((n * sxy - sx * sy) / det, (sy * sxx - sx * sxy) / det))
}

/// `recent-rate`: how far the level rose over the last hour, or the last day of a window a day
/// long or longer, held from the newest reading on. From where the window began, at nothing,
/// where it began within that. Never less than none. Nothing over less than five minutes.
pub(crate) fn recent_rate(seen: &Seen) -> Option<Curve> {
    let (&(last_at, last), true) = (seen.points.last()?, seen.points.len() >= 2) else {
        return None;
    };
    let lookback = if seen.duration() >= 24.0 { 24.0 } else { 1.0 };
    let from = seen.now - lookback;
    let start = if from > 0.0 {
        seen.points.iter().rev().find(|(t, _)| *t <= from)
    } else {
        None
    };
    let (t0, u0) = start.copied().unwrap_or((0.0, 0.0));
    let span = (last_at - t0) * HOUR_S;
    if span < 5.0 * 60.0 {
        return None;
    }
    let per_second = ((last - u0) / span).max(0.0);
    Some(Curve::From {
        base: last,
        per_hour: per_second * HOUR_S,
        origin: last_at,
    })
}

/// `recency-weighted`: [`trend`] with no bend.
pub(crate) fn recency_weighted(seen: &Seen) -> Option<Curve> {
    let duration = seen.duration() * HOUR_S;
    let fit = trend(
        &seen.points,
        seen.now,
        &Knobs {
            least: 3,
            span_s: (duration * 0.05).max(300.0),
            half_life_s: duration * HALF_LIFE,
            tau_s: 3_600.0,
            bend: 0.0,
        },
    )?;
    Some(Curve::Trend { fit, now: seen.now })
}

/// `damped-acceleration`: [`trend`] with its bend, fading over the time left.
pub(crate) fn damped_acceleration(seen: &Seen) -> Option<Curve> {
    let duration = seen.duration() * HOUR_S;
    let left = ((seen.resets - seen.now) * HOUR_S).max(3_600.0);
    let fit = trend(
        &seen.points,
        seen.now,
        &Knobs {
            least: 4,
            span_s: (duration * 0.05).max(300.0),
            half_life_s: duration * HALF_LIFE,
            tau_s: left,
            bend: 1.0,
        },
    )?;
    Some(Curve::Trend { fit, now: seen.now })
}

/// `kalman-trend`: a level and its pace, filtered reading by reading, and carried on from the
/// newest at that pace.
pub(crate) fn kalman_trend(seen: &Seen) -> Option<Curve> {
    let points = &seen.points;
    if points.len() < 3 {
        return None;
    }
    let (mut level, mut slope) = (points[0].1, 0.0);
    let (mut p00, mut p01, mut p11) = (25.0, 0.0, 25.0);
    let q = PROCESS_NOISE * PROCESS_NOISE;
    let r = MEASUREMENT_NOISE * MEASUREMENT_NOISE;
    let mut last_t = points[0].0;
    for &(t, value) in &points[1..] {
        let dt = (t - last_t).max(1e-3);
        last_t = t;
        level += slope * dt;
        let np00 = p00 + 2.0 * dt * p01 + dt * dt * p11 + q * dt * dt * dt / 3.0;
        let np01 = p01 + dt * p11 + q * dt * dt / 2.0;
        let np11 = p11 + q * dt;
        let innovation = value - level;
        let denominator = np00 + r;
        if denominator <= 1e-12 {
            return None;
        }
        let (k0, k1) = (np00 / denominator, np01 / denominator);
        level += k0 * innovation;
        slope += k1 * innovation;
        p00 = (1.0 - k0) * np00;
        p01 = (1.0 - k0) * np01;
        p11 = np11 - k1 * np01;
    }
    (level.is_finite() && slope.is_finite()).then_some(Curve::From {
        base: level,
        per_hour: slope,
        origin: last_t,
    })
}

/// `saturating`: `L · (1 − e^(−k t))`, a rise that slows toward a ceiling. Each ceiling from
/// 1.05 to 2.5 times the highest reading is tried, with the `k` that fits it best through the
/// origin, and the one closest to the readings is kept.
pub(crate) fn saturating(seen: &Seen) -> Option<Curve> {
    let points = &seen.points;
    let highest = points.iter().map(|(_, y)| *y).reduce(f64::max)?;
    if points.len() < 3 || highest <= 0.0 {
        return None;
    }
    let mut best: Option<(f64, f64, f64)> = None;
    // Added up as 0.9 did, so that the same ceilings are tried.
    let mut ceiling = 1.05;
    while ceiling <= 2.5 {
        let most = (highest * ceiling).max(highest + 1.0);
        let (mut sk, mut ss) = (0.0, 0.0);
        // The same level gives the same logarithm: worked out once for each run of it.
        let mut last: Option<(f64, f64)> = None;
        for &(s, y) in points.iter().filter(|(_, y)| *y > 0.0 && *y < most * 0.999) {
            let z = match last {
                Some((was, z)) if was.to_bits() == y.to_bits() => z,
                _ => -(1.0 - y / most).ln(),
            };
            last = Some((y, z));
            sk += s * z;
            ss += s * s;
        }
        if ss > 1e-9 {
            let k = sk / ss;
            if k > 0.0 {
                let mut sse = 0.0;
                for &(s, y) in points {
                    let said = most * (1.0 - (-k * s).exp());
                    sse += (said - y) * (said - y);
                }
                if best.is_none_or(|(least, _, _)| sse < least) {
                    best = Some((sse, most, k));
                }
            }
        }
        ceiling += 0.05;
    }
    let (_, ceiling, k) = best?;
    Some(Curve::Saturating { ceiling, k })
}

/// `TrendEstimator`'s knobs, as 0.9's two trend fits set them.
pub(crate) struct Knobs {
    /// Readings needed, and how far apart the first and the last must be, in seconds.
    pub least: usize,
    pub span_s: f64,
    /// A reading this old counts half as much.
    pub half_life_s: f64,
    /// How fast the bend fades, in seconds.
    pub tau_s: f64,
    /// How far the bend may move the pace, as a share of it: none at 0.
    pub bend: f64,
}

/// A level and pace by a line weighted toward the newest readings, with a bend from the
/// curvature of the same, weighted parabola: one that fades and is held within a share of the
/// pace, so that it never runs away nor turns the line round (`TrendEstimator`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Trend {
    /// At now.
    pub level: f64,
    pub per_hour: f64,
    /// As the parabola has it: before the bend is held.
    pub accel: f64,
    pub tau_hours: f64,
    pub bend: f64,
}

impl Trend {
    /// The bend as it is used: held so that the pace it adds is at most [`Self::bend`] of the
    /// pace.
    pub fn effective_accel(&self) -> f64 {
        if self.tau_hours <= 0.0 {
            return 0.0;
        }
        let most = self.bend * self.per_hour.abs();
        if !most.is_finite() {
            return self.accel;
        }
        let cap = most / self.tau_hours;
        (-cap).max(cap.min(self.accel))
    }

    /// Where it is `hours` from now.
    pub fn after(&self, hours: f64) -> f64 {
        let linear = self.level + self.per_hour * hours;
        let accel = self.effective_accel();
        if self.tau_hours <= 0.0 || accel == 0.0 {
            return linear;
        }
        let tau = self.tau_hours;
        linear + accel * tau * (hours - tau * (1.0 - (-hours / tau).exp()))
    }
}

/// `TrendEstimator.fit`, of the readings up to `now`: hours, and the level then, the oldest
/// first.
pub(crate) fn trend(points: &[(f64, f64)], now: f64, knobs: &Knobs) -> Option<Trend> {
    let half_life = knobs.half_life_s / HOUR_S;
    if half_life <= 0.0 {
        return None;
    }
    let points = &points[..points.partition_point(|(t, _)| *t <= now)];
    let (&(first, _), &(last, _)) = (points.first()?, points.last()?);
    if points.len() < knobs.least || (last - first) * HOUR_S < knobs.span_s {
        return None;
    }
    // In half-lives from now, so that the sums stay of one size whether the readings span
    // minutes or weeks: 2^u is a reading's weight, 1 now.
    let (mut s0, mut s1, mut s2, mut s3, mut s4) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let (mut t0, mut t1, mut t2) = (0.0, 0.0, 0.0);
    let mut distinct = 0;
    let mut before: Option<f64> = None;
    for &(t, v) in points {
        let u = (t - now) / half_life;
        let w = 2.0_f64.powf(u);
        let u2 = u * u;
        s0 += w;
        s1 += w * u;
        s2 += w * u2;
        s3 += w * u2 * u;
        s4 += w * u2 * u2;
        t0 += w * v;
        t1 += w * v * u;
        t2 += w * v * u2;
        if before.is_none_or(|before| before.to_bits() != u.to_bits()) {
            distinct += 1;
        }
        before = Some(u);
    }
    let (a, b) = solve_linear(s0, s1, s2, t0, t1)?;
    let mut accel = 0.0;
    if distinct >= 3
        && let Some(c) = solve_quadratic([s0, s1, s2, s3, s4], [t0, t1, t2])
    {
        accel = 2.0 * c / (half_life * half_life);
    }
    Some(Trend {
        level: a,
        per_hour: b / half_life,
        accel,
        tau_hours: knobs.tau_s / HOUR_S,
        bend: knobs.bend,
    })
}

fn solve_linear(s0: f64, s1: f64, s2: f64, t0: f64, t1: f64) -> Option<(f64, f64)> {
    let det = s0 * s2 - s1 * s1;
    if det.abs() <= epsilon(&[s0, s2]) {
        return None;
    }
    Some(((t0 * s2 - t1 * s1) / det, (s0 * t1 - s1 * t0) / det))
}

/// The curvature of the weighted parabola, by Cramer's rule: nothing where it is near singular.
fn solve_quadratic(s: [f64; 5], t: [f64; 3]) -> Option<f64> {
    let [s0, s1, s2, s3, s4] = s;
    let [t0, t1, t2] = t;
    let det = det3([s0, s1, s2, s1, s2, s3, s2, s3, s4]);
    if det.abs() <= epsilon(&[s0, s2, s4]) {
        return None;
    }
    Some(det3([s0, s1, t0, s1, s2, t1, s2, s3, t2]) / det)
}

fn det3(m: [f64; 9]) -> f64 {
    let [a, b, c, d, e, f, g, h, i] = m;
    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
}

/// Near singular, for sums of any size.
fn epsilon(diagonals: &[f64]) -> f64 {
    let scale = diagonals.iter().fold(0.0, |sum, it| sum + it.abs());
    1e-12 * (scale * scale).max(1.0)
}

#[cfg(test)]
mod tests;
