//! A network as a meter's forecast (0.9's `FMMeterModel`, `fm-*-meter` in the arena): from a
//! limit's readings to where it stands at any time to its reset.
//!
//! 1. The meter's burn, summed across its windows and never reset ([`Series`]): a reading
//!    adds how far it rose from the reading before it in its window, and the first of a window
//!    adds all of its value. A meter that resets every window reads to a forecaster as a
//!    crash; this does not. A fall inside a window (the allowance was re-based) adds nothing,
//!    and burn counts again from the lower value. There is no running maximum.
//! 2. That burn on a regular grid ending at now ([`resample_last`]), a gap where the last
//!    reading is older than [`Shape::stale_ms`].
//! 3. The network's quantiles of it to the reset; burn since now, per level never falling and
//!    never below 0 ([`meter_quantiles`]).
//! 4. Read at the times asked for, added to the meter now, held within it and 100.
//!
//! Without a reading in the last [`Shape::stale_ms`] there is nothing to continue, and the
//! forecast is the meter now, flat.
//!
//! **Where this differs from 0.9, on purpose.** 0.9 cut a limit's history at `now` rounded down
//! to five minutes (`ArenaCut`) and read the projection at the real `now`. Here one `now` does
//! both: a caller that wants 0.9's cut passes it as `now` and shifts its times by the rest. No
//! second input: the readings of those last minutes are the freshest the network gets, the
//! context's last step is `now` itself either way, and the numbers they change are inside the
//! network's own spread. History is cut at [`HISTORY_DEPTH_MS`] before `now`, as 0.9's was
//! (`ArenaHistoryBuilder.depthDays`). A forecast is asked of one window only: a reset farther
//! ahead than the window is long (plus a little slack) is an input error, not a long answer.

use pacer_domain::UtcMs;
use pacer_domain::early::is_of_days;

use crate::Error;
use crate::timestral::Timestral;

const MINUTE_MS: i64 = 60_000;

/// 0.9's `ArenaHistoryBuilder.depthDays`: 120 days of readings, the deepest any port reads.
pub const HISTORY_DEPTH_MS: i64 = 120 * 24 * 60 * MINUTE_MS;

/// Whether `end` is no farther after `now` than a window of `length_ms` lasts, with 5% over.
/// Overflow is not within it.
fn within_a_window(length_ms: i64, now: UtcMs, end: UtcMs) -> bool {
    let Some(ahead) = end.0.checked_sub(now.0) else {
        return false;
    };
    length_ms > 0 && ahead <= length_ms.saturating_add(length_ms / 20)
}

/// One reading of a limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// When it was true.
    pub at: UtcMs,
    /// When it was known: a forecast at `now` reads only what was known by then.
    pub known: UtcMs,
    /// How much of the limit was used, 0 to 100; `None` when it was not said.
    pub percent: Option<f64>,
    /// When its window resets, if it said.
    pub resets: Option<UtcMs>,
    /// Whether the limit was in use; an idle reading is not one of any window.
    pub active: bool,
}

/// What the network reads of a limit: its burn every `step_ms` for `steps` steps to now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub step_ms: i64,
    pub steps: usize,
    /// A step whose last reading is older than this is a gap, not the same value again.
    pub stale_ms: i64,
}

impl Shape {
    /// 0.9's, by the window's length: five minutes for 12 hours for a window of hours, a quarter
    /// of an hour for 3 days for a window of days (`model.toml` of `fm-timestral-5m-meter`).
    #[must_use]
    pub fn of_window(length_ms: i64) -> Self {
        let (step, steps) = if is_of_days(length_ms) {
            (15, 288)
        } else {
            (5, 144)
        };
        Self {
            step_ms: step * MINUTE_MS,
            steps,
            stale_ms: 120 * MINUTE_MS,
        }
    }
}

/// One limit's readings as burn, in the order they happened.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub times: Vec<UtcMs>,
    /// The burn summed up to and with each reading.
    pub burn: Vec<f64>,
    /// Each reading's percent as read, 0 when idle.
    pub percent: Vec<f64>,
    pub resets: Vec<Option<UtcMs>>,
    pub active: Vec<bool>,
    pub length_ms: i64,
}

impl Series {
    /// `meter_series`: the readings known at `now` and true by then, of a window `length_ms`
    /// long.
    #[must_use]
    pub fn of(readings: &[Reading], length_ms: i64, now: UtcMs) -> Self {
        let since = now.0.saturating_sub(HISTORY_DEPTH_MS);
        // A percent that is not a number (NaN, or infinite) says nothing: left out, as one not
        // said is. Older than the history's depth is left out too.
        let mut rows: Vec<Reading> = readings
            .iter()
            .filter(|r| {
                r.known <= now
                    && r.at <= now
                    && r.at.0 >= since
                    && r.percent.is_some_and(f64::is_finite)
            })
            .copied()
            .collect();
        // In the order they happened, then were known, then by percent (0.9's store order was
        // `(t_event, util)`); the given order on a full tie (the sort is stable).
        rows.sort_by(|a, b| {
            a.at.cmp(&b.at).then(a.known.cmp(&b.known)).then_with(|| {
                a.percent
                    .unwrap_or(0.0)
                    .total_cmp(&b.percent.unwrap_or(0.0))
            })
        });
        let half = length_ms as f64 / 2.0;
        let mut series = Self {
            times: Vec::with_capacity(rows.len()),
            burn: Vec::with_capacity(rows.len()),
            percent: Vec::with_capacity(rows.len()),
            resets: Vec::with_capacity(rows.len()),
            active: Vec::with_capacity(rows.len()),
            length_ms,
        };
        // The last active reading before: idle ones between do not begin a window, only a
        // reset half a window away does.
        let mut previous: Option<usize> = None;
        let mut running = 0.0;
        for row in rows {
            let Some(percent) = row.percent else {
                continue;
            };
            let active = row.active && row.resets.is_some();
            let value = if active { percent } else { 0.0 };
            let mut rise = 0.0;
            if active {
                let fresh = previous.is_none_or(|p| {
                    let reset = row.resets.map_or(-1, |r| r.0) as f64;
                    let before = series.resets[p].map_or(-1, |r| r.0) as f64;
                    (reset - before).abs() >= half
                });
                rise = at_least(
                    if fresh {
                        value
                    } else {
                        value - previous.map_or(0.0, |p| series.percent[p])
                    },
                    0.0,
                );
            }
            running += rise;
            series.times.push(row.at);
            series.burn.push(running);
            series.percent.push(value);
            series.resets.push(row.resets);
            series.active.push(active);
            if active {
                previous = Some(series.times.len() - 1);
            }
        }
        series
    }

    fn in_window(&self, i: usize, resets: UtcMs) -> bool {
        self.active[i]
            && self.resets[i]
                .is_some_and(|r| ((r.0 - resets.0) as f64).abs() < self.length_ms as f64 / 2.0)
    }

    /// The meter now: the latest reading of the window that resets at `resets`, as read (it
    /// can be below one before it: a re-base).
    #[must_use]
    pub fn used_now(&self, resets: UtcMs) -> Option<f64> {
        (0..self.times.len())
            .rev()
            .find(|i| self.in_window(*i, resets))
            .map(|i| self.percent[i])
    }

    /// The latest active reading's percent.
    #[must_use]
    pub fn last_active(&self) -> Option<f64> {
        (0..self.times.len())
            .rev()
            .find(|i| self.active[*i])
            .map(|i| self.percent[i])
    }
}

/// `max(x, floor)` as Swift and torch take it: a NaN `x` stays NaN.
#[inline]
fn at_least(x: f64, floor: f64) -> f64 {
    if floor >= x { floor } else { x }
}

/// `resample_last`: each time of `grid` takes the last value at or before it, `None` when there
/// is none or it is older than `stale_ms`. `times` rising.
#[must_use]
pub fn resample_last(
    times: &[UtcMs],
    values: &[f64],
    grid: &[UtcMs],
    stale_ms: i64,
) -> Vec<Option<f64>> {
    grid.iter()
        .map(|at| {
            let after = times.partition_point(|t| t <= at);
            let i = after.checked_sub(1)?;
            (at.0 - times[i].0 <= stale_ms).then(|| values[i])
        })
        .collect()
}

/// `steps` times ending at `now`, `step_ms` apart, oldest first.
#[must_use]
pub fn regular_grid(now: UtcMs, step_ms: i64, steps: usize) -> Vec<UtcMs> {
    (0..steps)
        .map(|i| UtcMs(now.0 - step_ms * (steps - 1 - i) as i64))
        .collect()
}

/// The times 0.9 drew a window's forecast at (`episodes.grid_for`): a few close to now, then
/// one every step, and the reset. `None` when the reset is not ahead.
#[must_use]
pub fn reset_grid(length_ms: i64, now: UtcMs, resets: UtcMs) -> Option<Vec<UtcMs>> {
    if resets <= now || !within_a_window(length_ms, now, resets) {
        return None;
    }
    let second = 1_000;
    let (head, step): (&[i64], i64) = if is_of_days(length_ms) {
        (&[MINUTE_MS, 5 * MINUTE_MS, 15 * MINUTE_MS], 30 * MINUTE_MS)
    } else {
        (
            &[30 * second, MINUTE_MS, 2 * MINUTE_MS, 3 * MINUTE_MS],
            5 * MINUTE_MS,
        )
    };
    let mut grid: Vec<UtcMs> = head
        .iter()
        .map(|lead| now.0.checked_add(*lead).map(UtcMs))
        .collect::<Option<_>>()?;
    let mut at = now.0.checked_add(step)?;
    while at < resets.0 {
        grid.push(UtcMs(at));
        at = at.checked_add(step)?;
    }
    grid.retain(|at| *at < resets);
    grid.push(resets);
    Some(grid)
}

/// A meter's forecast at the times asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct MeterForecast {
    /// The meter now.
    pub used: f64,
    /// The levels of [`MeterForecast::at`]; `None` when the forecast is flat, at `used`.
    pub levels: Option<Vec<f64>>,
    /// `[time][level]`: where the meter stands at each time asked for.
    pub at: Vec<Vec<f64>>,
    /// What the network read: burn on [`Shape`]'s grid, `None` in a gap.
    pub context: Vec<Option<f64>>,
    pub step_ms: i64,
    /// Steps forecast, 0 when flat.
    pub horizon: usize,
    /// `[step][level]`: the network's own quantiles of the burn, each step's sorted, and their
    /// levels. `None` when flat.
    pub raw: Option<(Vec<f64>, Vec<Vec<f64>>)>,
}

impl MeterForecast {
    /// The meter at quantile `level` at each time: linear between the levels, held beyond.
    #[must_use]
    pub fn quantile(&self, level: f64) -> Vec<f64> {
        match &self.levels {
            Some(levels) => self
                .at
                .iter()
                .map(|row| interp(level, levels, row))
                .collect(),
            None => self.at.iter().map(|row| row[0]).collect(),
        }
    }

    #[must_use]
    pub fn median(&self) -> Vec<f64> {
        self.quantile(0.5)
    }
}

/// `np.interp` at one point: linear, held at the ends.
#[must_use]
pub fn interp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    let (Some(first), Some(last)) = (xs.first(), xs.last()) else {
        return f64::NAN;
    };
    if x <= *first {
        return ys[0];
    }
    if x >= *last {
        return ys[ys.len() - 1];
    }
    let (mut lo, mut hi) = (0, xs.len() - 1);
    while hi - lo > 1 {
        let mid = usize::midpoint(lo, hi);
        if xs[mid] <= x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let span = xs[hi] - xs[lo];
    if span == 0.0 {
        ys[lo]
    } else {
        ys[lo] + (x - xs[lo]) / span * (ys[hi] - ys[lo])
    }
}

/// How far ahead to forecast: `max(1, ceil((last - now) / step))` steps.
#[must_use]
pub fn horizon_steps(now: UtcMs, last: UtcMs, step_ms: i64) -> usize {
    let step = step_ms.max(1);
    let ahead = last.0.saturating_sub(now.0).saturating_add(step - 1);
    usize::try_from(ahead / step).unwrap_or(0).max(1)
}

/// What a forecast of a limit starts from.
#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    /// The meter now: the latest reading of the window that resets at the given reset; with no
    /// reset given, the latest active reading; else 0.
    pub used: f64,
    /// Whether `used` is a reading of the window asked about: a reset was given and a reading of
    /// that window exists (0.9's `cycleAt`). Without one, a forecast is not made.
    pub in_cycle: bool,
    /// What the network reads: burn on `shape`'s grid to now, `None` in a gap.
    pub context: Vec<Option<f64>>,
    pub shape: Shape,
}

/// The meter now and the network's context, from a limit's readings known at `now`, of a
/// window `length_ms` long that resets at `resets` (`MeterModel.inputs`).
#[must_use]
pub fn start(readings: &[Reading], length_ms: i64, now: UtcMs, resets: Option<UtcMs>) -> Start {
    let shape = Shape::of_window(length_ms);
    let series = Series::of(readings, length_ms, now);
    // With a reset given, only a reading of that window is the meter now: the level of the one
    // before it must never carry into a new window (0.9's `cycleAt` stops that earlier).
    let of_window = resets.map(|r| series.used_now(r));
    let in_cycle = of_window.is_some_and(|used| used.is_some());
    let used = of_window
        .unwrap_or_else(|| series.last_active())
        .unwrap_or(0.0);
    let times = regular_grid(now, shape.step_ms, shape.steps);
    Start {
        used,
        in_cycle,
        context: resample_last(&series.times, &series.burn, &times, shape.stale_ms),
        shape,
    }
}

/// What a forecast asks before it runs the network: that something is asked, that it lies
/// within one window of now, and that a reset, when given, is of a cycle with a reading.
fn plan(
    readings: &[Reading],
    length_ms: i64,
    now: UtcMs,
    resets: Option<UtcMs>,
    grid: &[UtcMs],
) -> Result<(Start, UtcMs), Error> {
    let end = grid.iter().copied().max().ok_or(Error::Input)?;
    if !within_a_window(length_ms, now, end) {
        return Err(Error::Input);
    }
    let start = start(readings, length_ms, now, resets);
    if resets.is_some() && !start.in_cycle {
        return Err(Error::Input);
    }
    Ok((start, end))
}

/// The forecast of one limit, as 0.9's meter model made it: its readings known at `now`, of a
/// window `length_ms` long that resets at `resets`, at the times of `grid`.
pub fn forecast(
    net: &Timestral<'_>,
    readings: &[Reading],
    length_ms: i64,
    now: UtcMs,
    resets: Option<UtcMs>,
    grid: &[UtcMs],
) -> Result<MeterForecast, Error> {
    let (start, end) = plan(readings, length_ms, now, resets, grid)?;
    let Start {
        used,
        context,
        shape,
        ..
    } = start;
    let flat = |context: Vec<Option<f64>>| MeterForecast {
        used,
        levels: None,
        at: grid.iter().map(|_| vec![used.min(100.0)]).collect(),
        context,
        step_ms: shape.step_ms,
        horizon: 0,
        raw: None,
    };
    let Some(Some(last)) = context.last().copied() else {
        return Ok(flat(context));
    };
    if !last.is_finite() || used >= 100.0 {
        return Ok(flat(context));
    }
    let horizon = horizon_steps(now, end, shape.step_ms);
    let (levels, raw) = network_quantiles(net, &context, horizon)?;
    let at = meter_quantiles(&raw, &levels, used, last, shape.step_ms, horizon, now, grid);
    Ok(MeterForecast {
        used,
        levels: Some(at.0),
        at: at.1,
        context,
        step_ms: shape.step_ms,
        horizon,
        raw: Some((levels, raw)),
    })
}

/// What 0.9 showed for a window at its reset: the median on [`reset_grid`], from the meter now
/// (`BurnTrajectory.displayedAtReset`), at most 100.
#[derive(Debug, Clone, PartialEq)]
pub struct AtReset {
    pub percent: f64,
    pub grid: Vec<UtcMs>,
    pub forecast: MeterForecast,
}

/// [`forecast`] on [`reset_grid`], and where it puts the limit at its reset.
pub fn at_reset(
    net: &Timestral<'_>,
    readings: &[Reading],
    length_ms: i64,
    now: UtcMs,
    resets: UtcMs,
) -> Result<AtReset, Error> {
    // A reset not ahead, or a window's length and more ahead, is no question this answers.
    let grid = reset_grid(length_ms, now, resets).ok_or(Error::Input)?;
    let forecast = forecast(net, readings, length_ms, now, Some(resets), &grid)?;
    let median = forecast.median();
    let percent = displayed_at_reset(&median, forecast.used);
    Ok(AtReset {
        percent,
        grid,
        forecast,
    })
}

/// `displayedAtReset` on a median path whose first time is after now and last is the reset:
/// it is read at now as its first value. A meter now above the path's start lifts the whole
/// path by the difference; never below the meter now, never above 100.
#[must_use]
pub fn displayed_at_reset(median: &[f64], used_now: f64) -> f64 {
    let (Some(first), Some(last)) = (median.first(), median.last()) else {
        return used_now.min(100.0);
    };
    let anchor = at_least(used_now - first, 0.0);
    swift_min(100.0, at_least(last + anchor, used_now))
}

/// `min(x, y)` as Swift takes it: `y < x ? y : x`.
#[inline]
fn swift_min(x: f64, y: f64) -> f64 {
    if y < x { y } else { x }
}

/// `FMBackends.quantiles` for one series of one variate: the context cut to the network's,
/// in float32, and each step's quantiles sorted, as float64.
fn network_quantiles(
    net: &Timestral<'_>,
    context: &[Option<f64>],
    horizon: usize,
) -> Result<(Vec<f64>, Vec<Vec<f64>>), Error> {
    let longest = net.config().context_length;
    let kept = &context[context.len().saturating_sub(longest)..];
    let values: Vec<f32> = kept
        .iter()
        .map(|v| v.map_or(f32::NAN, |v| v as f32))
        .collect();
    let out = net.forecast(&values, 1, 1, horizon)?;
    let rows = out
        .curve(0, 0)
        .map(|row| {
            let mut row: Vec<f64> = row.iter().map(|v| f64::from(*v)).collect();
            row.sort_by(f64::total_cmp);
            row
        })
        .collect();
    Ok((out.levels, rows))
}

/// The arithmetic after the network (`meter_quantiles` from the burn on), on its quantiles of
/// the burn `[step][level]`: the levels and `[time][level]` at the times of `grid`. Pure, so
/// that it can be checked on PyTorch's own quantiles.
#[allow(clippy::too_many_arguments)] // each is one of 0.9's
#[must_use]
pub fn meter_quantiles(
    raw: &[Vec<f64>],
    raw_levels: &[f64],
    used: f64,
    last: f64,
    step_ms: i64,
    horizon: usize,
    now: UtcMs,
    grid: &[UtcMs],
) -> (Vec<f64>, Vec<Vec<f64>>) {
    let burn = burn_quantiles(raw, last);
    let (levels, mut burn) = extend_tails(raw_levels, &burn, 0.01, 0.99);
    // np.maximum.accumulate(np.maximum(burn, 0), axis=0), then each row sorted.
    if let Some(width) = burn.first().map(Vec::len) {
        let mut running = vec![f64::NEG_INFINITY; width];
        for row in &mut burn {
            for (k, value) in row.iter_mut().enumerate() {
                running[k] = at_least(at_least(*value, 0.0), running[k]);
                *value = running[k];
            }
            row.sort_by(f64::total_cmp);
        }
    }
    burn.insert(0, vec![0.0; levels.len()]);
    let from: Vec<f64> = (0..=horizon).map(|i| step_ms as f64 * i as f64).collect();
    let to: Vec<f64> = grid.iter().map(|at| (at.0 - now.0) as f64).collect();
    let at = interp_times(&from, &to, &burn)
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|b| swift_min(at_least(used + b, used), 100.0))
                .collect()
        })
        .collect();
    (levels, at)
}

/// Quantiles of the summed burn `[step][level]` to burn since now: per level never falling and
/// never below 0, each step's sorted.
#[must_use]
pub fn burn_quantiles(summed: &[Vec<f64>], last: f64) -> Vec<Vec<f64>> {
    let Some(width) = summed.first().map(Vec::len) else {
        return Vec::new();
    };
    let mut running = vec![f64::NEG_INFINITY; width];
    summed
        .iter()
        .map(|row| {
            let mut out: Vec<f64> = row
                .iter()
                .enumerate()
                .map(|(k, q)| {
                    running[k] = at_least(at_least(q - last, 0.0), running[k]);
                    running[k]
                })
                .collect();
            out.sort_by(f64::total_cmp);
            out
        })
        .collect()
}

/// `extend_tails`: levels `low` and `high` added where the head stops short of them, carried
/// on from its two outermost levels in normal scores (a Gaussian tail), never inward. Every
/// row sorted first.
#[must_use]
pub fn extend_tails(
    levels: &[f64],
    q: &[Vec<f64>],
    low: f64,
    high: f64,
) -> (Vec<f64>, Vec<Vec<f64>>) {
    let mut levels = levels.to_vec();
    let mut q: Vec<Vec<f64>> = q
        .iter()
        .map(|row| {
            let mut row = row.clone();
            row.sort_by(f64::total_cmp);
            row
        })
        .collect();
    if levels.len() >= 2 && levels[0] > low + 1e-9 {
        let (z0, z1) = (ndtri(levels[0]), ndtri(levels[1]));
        for row in &mut q {
            let slope = (row[1] - row[0]) / (z1 - z0);
            row.insert(0, row[0] - at_least(slope, 0.0) * (z0 - ndtri(low)));
        }
        levels.insert(0, low);
    }
    let n = levels.len();
    if n >= 2 && levels[n - 1] < high - 1e-9 {
        let (z0, z1) = (ndtri(levels[n - 2]), ndtri(levels[n - 1]));
        for row in &mut q {
            let slope = (row[n - 1] - row[n - 2]) / (z1 - z0);
            row.push(row[n - 1] + at_least(slope, 0.0) * (ndtri(high) - z1));
        }
        levels.push(high);
    }
    (levels, q)
}

/// `np.interp` of each column of `v` (`[from][k]`) at the times `to`, held beyond the ends.
#[must_use]
pub fn interp_times(from: &[f64], to: &[f64], v: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let Some(width) = v.first().map(Vec::len) else {
        return Vec::new();
    };
    let last = from.len() - 1;
    to.iter()
        .map(|x| {
            if *x <= from[0] {
                return v[0].clone();
            }
            if *x >= from[last] {
                return v[last].clone();
            }
            let (mut lo, mut hi) = (0, last);
            while hi - lo > 1 {
                let mid = usize::midpoint(lo, hi);
                if from[mid] <= *x {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let span = from[hi] - from[lo];
            if span == 0.0 {
                return v[lo].clone();
            }
            let w = (x - from[lo]) / span;
            (0..width)
                .map(|c| v[lo][c] + w * (v[hi][c] - v[lo][c]))
                .collect()
        })
        .collect()
}

/// The standard normal's inverse distribution function: Wichura's AS 241 (PPND16), about 1e-16
/// relative, as scipy's `ndtri`.
#[must_use]
#[allow(clippy::excessive_precision, clippy::unreadable_literal)] // the published coefficients
pub fn ndtri(p: f64) -> f64 {
    if p <= 0.0 {
        return f64::NEG_INFINITY;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    let q = p - 0.5;
    if q.abs() <= 0.425 {
        let r = 0.180625 - q * q;
        let num = ((((((r * 2509.0809287301226727 + 33430.575583588128105) * r
            + 67265.770927008700853)
            * r
            + 45921.953931549871457)
            * r
            + 13731.693765509461125)
            * r
            + 1971.5909503065514427)
            * r
            + 133.14166789178437745)
            * r
            + 3.387132872796366608;
        let den = ((((((r * 5226.495278852545925 + 28729.085735721942674) * r
            + 39307.89580009271061)
            * r
            + 21213.794301586595867)
            * r
            + 5394.1960214247511077)
            * r
            + 687.1870074920579083)
            * r
            + 42.313330701600911252)
            * r
            + 1.0;
        return q * num / den;
    }
    let mut r = if q < 0.0 { p } else { 1.0 - p };
    r = (-r.ln()).sqrt();
    let value = if r <= 5.0 {
        r -= 1.6;
        let num = ((((((r * 7.7454501427834140764e-4 + 0.0227238449892691845833) * r
            + 0.24178072517745061177)
            * r
            + 1.27045825245236838258)
            * r
            + 3.64784832476320460504)
            * r
            + 5.7694972214606914055)
            * r
            + 4.6303378461565452959)
            * r
            + 1.42343711074968357734;
        let den = ((((((r * 1.05075007164441684324e-9 + 5.475938084995344946e-4) * r
            + 0.0151986665636164571966)
            * r
            + 0.14810397642748007459)
            * r
            + 0.68976733498510000455)
            * r
            + 1.6763848301838038494)
            * r
            + 2.05319162663775882187)
            * r
            + 1.0;
        num / den
    } else {
        r -= 5.0;
        let num = ((((((r * 2.01033439929228813265e-7 + 2.71155556874348757815e-5) * r
            + 0.0012426609473880784386)
            * r
            + 0.026532189526576123093)
            * r
            + 0.29656057182850489123)
            * r
            + 1.7848265399172913358)
            * r
            + 5.4637849111641143699)
            * r
            + 6.6579046435011037772;
        let den = ((((((r * 2.04426310338993978564e-15 + 1.4215117583164458887e-7) * r
            + 1.8463183175100546818e-5)
            * r
            + 7.868691311456132591e-4)
            * r
            + 0.0148753612908506148525)
            * r
            + 0.13692988092273580531)
            * r
            + 0.59983220655588793769)
            * r
            + 1.0;
        num / den
    };
    if q < 0.0 { -value } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;
    const WINDOW: i64 = 5 * HOUR;

    fn reading(at: i64, percent: f64, resets: i64) -> Reading {
        Reading {
            at: UtcMs(at),
            known: UtcMs(at),
            percent: Some(percent),
            resets: Some(UtcMs(resets)),
            active: true,
        }
    }

    #[test]
    fn burn_is_summed_across_windows() {
        let next = WINDOW * 2;
        let readings = [
            reading(0, 10.0, WINDOW),
            reading(HOUR, 30.0, WINDOW),
            // A fall in the same window: a re-base, no burn, and burn counts from 25.
            reading(2 * HOUR, 25.0, WINDOW + 1_000),
            reading(3 * HOUR, 40.0, WINDOW),
            // Idle: nothing, and not a new window.
            Reading {
                active: false,
                ..reading(4 * HOUR, 0.0, WINDOW)
            },
            // Not said: left out.
            Reading {
                percent: None,
                ..reading(4 * HOUR + 1, 50.0, WINDOW)
            },
            // The next window: all of its value.
            reading(6 * HOUR, 5.0, next),
            reading(7 * HOUR, 12.0, next),
        ];
        let series = Series::of(&readings, WINDOW, UtcMs(8 * HOUR));
        assert_eq!(series.burn, [10.0, 30.0, 30.0, 45.0, 45.0, 50.0, 57.0]);
        assert_eq!(series.percent[4], 0.0);
        assert_eq!(series.used_now(UtcMs(next)), Some(12.0));
        assert_eq!(series.used_now(UtcMs(WINDOW)), Some(40.0));
        assert_eq!(series.used_now(UtcMs(next + WINDOW)), None);
        assert_eq!(series.last_active(), Some(12.0));
        // What was not known by now is not read.
        let earlier = Series::of(&readings, WINDOW, UtcMs(HOUR + 1));
        assert_eq!(earlier.burn, [10.0, 30.0]);
        let mut late = readings;
        late[1].known = UtcMs(5 * HOUR);
        // At 2 h the 30 is not known yet: from 10 to the 25 after it.
        assert_eq!(
            Series::of(&late, WINDOW, UtcMs(2 * HOUR)).burn,
            [10.0, 25.0]
        );
    }

    #[test]
    fn readings_are_put_in_the_order_they_happened() {
        let readings = [reading(HOUR, 30.0, WINDOW), reading(0, 10.0, WINDOW)];
        let series = Series::of(&readings, WINDOW, UtcMs(2 * HOUR));
        assert_eq!(series.times, [UtcMs(0), UtcMs(HOUR)]);
        assert_eq!(series.burn, [10.0, 30.0]);
    }

    #[test]
    fn a_step_takes_the_last_reading_unless_it_is_stale() {
        let times = [UtcMs(0), UtcMs(10), UtcMs(20)];
        let values = [1.0, 2.0, 3.0];
        let grid = [
            UtcMs(-5),
            UtcMs(0),
            UtcMs(15),
            UtcMs(20),
            UtcMs(29),
            UtcMs(31),
        ];
        assert_eq!(
            resample_last(&times, &values, &grid, 10),
            [None, Some(1.0), Some(2.0), Some(3.0), Some(3.0), None]
        );
        assert_eq!(
            regular_grid(UtcMs(100), 10, 3),
            [UtcMs(80), UtcMs(90), UtcMs(100)]
        );
    }

    #[test]
    fn the_grid_to_a_reset() {
        let minute = MINUTE_MS;
        let grid = reset_grid(WINDOW, UtcMs(0), UtcMs(12 * minute)).unwrap();
        assert_eq!(
            grid.iter().map(|t| t.0 / 1_000).collect::<Vec<_>>(),
            [30, 60, 120, 180, 300, 600, 720]
        );
        let week = 7 * 24 * HOUR;
        let grid = reset_grid(week, UtcMs(0), UtcMs(10 * minute)).unwrap();
        assert_eq!(grid, [UtcMs(minute), UtcMs(5 * minute), UtcMs(10 * minute)]);
        assert_eq!(reset_grid(week, UtcMs(5), UtcMs(5)), None);
    }

    #[test]
    fn shapes_by_the_length_of_the_window() {
        assert_eq!(Shape::of_window(WINDOW).step_ms, 5 * MINUTE_MS);
        assert_eq!(Shape::of_window(WINDOW).steps, 144);
        assert_eq!(Shape::of_window(7 * 24 * HOUR).step_ms, 15 * MINUTE_MS);
        assert_eq!(Shape::of_window(7 * 24 * HOUR).steps, 288);
        assert_eq!(horizon_steps(UtcMs(0), UtcMs(10), 5), 2);
        assert_eq!(horizon_steps(UtcMs(0), UtcMs(11), 5), 3);
        assert_eq!(horizon_steps(UtcMs(0), UtcMs(-50), 5), 1);
    }

    #[test]
    fn burn_never_falls_and_is_never_below_zero() {
        // Summed burn 10 now. Quantiles crossing, below it, and falling.
        let summed = [
            vec![9.0, 12.0, 11.0],
            vec![8.0, 15.0, 13.0],
            vec![10.5, 14.0, 20.0],
        ];
        let burn = burn_quantiles(&summed, 10.0);
        assert_eq!(
            burn,
            [
                vec![0.0, 1.0, 2.0],
                vec![0.0, 3.0, 5.0],
                vec![0.5, 5.0, 10.0]
            ]
        );
    }

    #[test]
    fn the_meter_at_each_time_asked() {
        // Two steps of 10 ms; burn 0 at now, then [1, 2, 4], then [2, 4, 8].
        let raw = [vec![11.0, 12.0, 14.0], vec![12.0, 14.0, 18.0]];
        let levels = [0.01, 0.5, 0.99];
        let grid = [UtcMs(105), UtcMs(110), UtcMs(130)];
        let (got, at) = meter_quantiles(&raw, &levels, 90.0, 10.0, 10, 2, UtcMs(100), &grid);
        assert_eq!(got, levels);
        assert_eq!(at[0], [90.5, 91.0, 92.0]);
        assert_eq!(at[1], [91.0, 92.0, 94.0]);
        // Held past the last step, and never above 100.
        assert_eq!(at[2], [92.0, 94.0, 98.0]);
        let (_, capped) = meter_quantiles(&raw, &levels, 97.0, 10.0, 10, 2, UtcMs(100), &grid);
        assert_eq!(capped[2], [99.0, 100.0, 100.0]);
    }

    #[test]
    fn tails_are_carried_out_to_the_outer_levels() {
        // A head of 0.1, 0.5, 0.9 on a standard normal: the tails are its own.
        let z = ndtri(0.9);
        let (levels, q) = extend_tails(&[0.1, 0.5, 0.9], &[vec![-z, 0.0, z]], 0.01, 0.99);
        assert_eq!(levels, [0.01, 0.1, 0.5, 0.9, 0.99]);
        // The slope between 0.1 and 0.5 in normal scores is 1, so 0.01 sits at its own score.
        assert!((q[0][0] - ndtri(0.01)).abs() < 1e-12);
        assert!((q[0][4] - ndtri(0.99)).abs() < 1e-12);
        // Levels that reach them already are left as they are.
        let (same, rows) = extend_tails(&[0.01, 0.5, 0.99], &[vec![3.0, 1.0, 2.0]], 0.01, 0.99);
        assert_eq!(same, [0.01, 0.5, 0.99]);
        assert_eq!(rows, [vec![1.0, 2.0, 3.0]]);
    }

    #[test]
    fn normal_scores_by_hand() {
        assert_eq!(ndtri(0.5), 0.0);
        // AS 241 as Python's `statistics.NormalDist().inv_cdf` has it (scipy's agrees to 1e-15).
        for (p, z) in [
            (0.975, 1.959_963_984_540_053_4),
            (0.025, -1.959_963_984_540_053_8),
            (0.9, 1.281_551_565_544_600_6),
            (0.01, -2.326_347_874_040_840_8),
            (0.99, 2.326_347_874_040_840_8),
            (1e-10, -6.361_340_902_404_057),
            (1.0 - 1e-10, 6.361_340_889_697_423),
        ] {
            assert!((ndtri(p) - z).abs() <= 1e-14 * z.abs(), "{p}: {}", ndtri(p));
        }
        assert_eq!(ndtri(0.0), f64::NEG_INFINITY);
        assert_eq!(ndtri(1.0), f64::INFINITY);
    }

    #[test]
    fn interpolation_is_held_at_the_ends() {
        let xs = [0.0, 1.0, 3.0];
        let ys = [10.0, 20.0, 40.0];
        assert_eq!(interp(-1.0, &xs, &ys), 10.0);
        assert_eq!(interp(2.0, &xs, &ys), 30.0);
        assert_eq!(interp(9.0, &xs, &ys), 40.0);
        let v = [vec![0.0, 1.0], vec![2.0, 3.0]];
        assert_eq!(
            interp_times(&[0.0, 2.0], &[1.0, 5.0], &v),
            [vec![1.0, 2.0], vec![2.0, 3.0]]
        );
    }

    #[test]
    fn a_reset_too_far_ahead_is_no_question() {
        let week = 7 * 24 * HOUR;
        let now = UtcMs(10 * week);
        let readings = [reading(10 * week - HOUR, 30.0, 10 * week + WINDOW)];
        let ask = |end: i64| {
            plan(
                &readings,
                WINDOW,
                now,
                Some(UtcMs(10 * week + WINDOW)),
                &[UtcMs(end)],
            )
            .map(|_| ())
        };
        // At the reset, and a little beyond (5%), it is a question; a year ahead is not.
        assert_eq!(ask(now.0 + WINDOW), Ok(()));
        assert_eq!(ask(now.0 + WINDOW + WINDOW / 20), Ok(()));
        assert_eq!(ask(now.0 + WINDOW + WINDOW / 10), Err(Error::Input));
        assert_eq!(ask(now.0 + 365 * 24 * HOUR), Err(Error::Input));
        assert_eq!(ask(i64::MAX), Err(Error::Input));
        assert_eq!(ask(i64::MIN), Err(Error::Input));
        // Behind now is not a long one.
        assert_eq!(ask(now.0 - HOUR), Ok(()));
        assert_eq!(
            reset_grid(WINDOW, now, UtcMs(now.0 + 365 * 24 * HOUR)),
            None
        );
        assert_eq!(reset_grid(WINDOW, now, UtcMs(i64::MAX)), None);
        // Near the end of time, and a clock that overflows with it.
        assert_eq!(
            reset_grid(WINDOW, UtcMs(i64::MAX - 1), UtcMs(i64::MAX)),
            None
        );
        assert_eq!(reset_grid(WINDOW, UtcMs(i64::MIN), UtcMs(i64::MAX)), None);
        assert_eq!(reset_grid(0, now, UtcMs(now.0 + 1)), None);
        assert_eq!(reset_grid(-5, now, UtcMs(now.0 + 1)), None);
        assert!(horizon_steps(UtcMs(i64::MIN), UtcMs(i64::MAX), 5) >= 1);
        assert_eq!(horizon_steps(UtcMs(0), UtcMs(10), 0), 10);
        // An empty grid asks nothing.
        assert_eq!(
            plan(&readings, WINDOW, now, Some(UtcMs(10 * week + WINDOW)), &[]).map(|_| ()),
            Err(Error::Input)
        );
    }

    #[test]
    fn a_window_that_just_reset_with_no_reading_of_it_is_no_question() {
        // 89% in the last window, which reset a minute ago; the new one has no reading yet.
        let now = UtcMs(5 * HOUR + 60_000);
        let old = [reading(5 * HOUR - 60_000, 89.0, 5 * HOUR)];
        let new_reset = UtcMs(10 * HOUR);
        let grid = reset_grid(WINDOW, now, new_reset).unwrap();
        assert_eq!(
            plan(&old, WINDOW, now, Some(new_reset), &grid).map(|_| ()),
            Err(Error::Input)
        );
        // The old window's level is not carried into the new one.
        let start = start(&old, WINDOW, now, Some(new_reset));
        assert!(!start.in_cycle);
        assert_eq!(start.used, 0.0);
        // With a reading of the new window it is a question, from that reading.
        let both = [old[0], reading(now.0 - 1_000, 3.0, 10 * HOUR)];
        let (start, _) = plan(&both, WINDOW, now, Some(new_reset), &grid).unwrap();
        assert!(start.in_cycle);
        assert_eq!(start.used, 3.0);
        // With no reset given, the latest active reading is the meter now, as before.
        assert_eq!(super::start(&old, WINDOW, now, None).used, 89.0);
    }

    #[test]
    fn what_is_not_a_number_is_not_a_reading() {
        let mut readings = [
            reading(0, 10.0, WINDOW),
            reading(HOUR, 20.0, WINDOW),
            reading(2 * HOUR, 30.0, WINDOW),
            reading(3 * HOUR, 40.0, WINDOW),
        ];
        readings[1].percent = Some(f64::INFINITY);
        readings[2].percent = Some(f64::NEG_INFINITY);
        readings[3].percent = Some(f64::NAN);
        let series = Series::of(&readings, WINDOW, UtcMs(4 * HOUR));
        assert_eq!(series.times, [UtcMs(0)]);
        assert_eq!(series.burn, [10.0]);
    }

    #[test]
    fn readings_tied_in_time_are_put_in_order_of_percent() {
        let readings = [
            reading(HOUR, 30.0, WINDOW),
            reading(HOUR, 20.0, WINDOW),
            reading(HOUR, 25.0, WINDOW),
        ];
        let series = Series::of(&readings, WINDOW, UtcMs(2 * HOUR));
        assert_eq!(series.percent, [20.0, 25.0, 30.0]);
        // Any order given is the same series.
        let mut turned = readings;
        turned.reverse();
        assert_eq!(Series::of(&turned, WINDOW, UtcMs(2 * HOUR)), series);
    }

    #[test]
    fn history_is_cut_at_a_depth_before_now() {
        let now = UtcMs(200 * 24 * HOUR);
        let edge = now.0 - HISTORY_DEPTH_MS;
        let readings = [
            reading(edge - 1, 10.0, WINDOW),
            reading(edge, 20.0, WINDOW),
            reading(now.0 - HOUR, 30.0, WINDOW),
        ];
        let series = Series::of(&readings, WINDOW, now);
        assert_eq!(series.times, [UtcMs(edge), UtcMs(now.0 - HOUR)]);
        assert_eq!(HISTORY_DEPTH_MS, 120 * 24 * HOUR);
        // Near the start of time it saturates and cuts nothing.
        assert!(
            Series::of(&readings, WINDOW, UtcMs(i64::MIN))
                .times
                .is_empty()
        );
    }

    #[test]
    fn at_the_reset_as_displayed() {
        // A path from 42 to 70; the meter now 40: 70.
        assert_eq!(displayed_at_reset(&[42.0, 55.0, 70.0], 40.0), 70.0);
        // A meter now above the path's start lifts it.
        assert_eq!(displayed_at_reset(&[42.0, 55.0, 70.0], 45.0), 73.0);
        assert_eq!(displayed_at_reset(&[42.0, 99.0], 45.0), 100.0);
        assert_eq!(displayed_at_reset(&[], 45.0), 45.0);
    }
}
