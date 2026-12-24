//! `forecaster.py` `TimestralForecaster`: quantiles block by block around the network, with
//! the test-time augmentation 0.9 ran it with (both of its options on):
//!
//! - symmetric averaging forecasts the context and its negation, reflects the second
//!   forecast back (`-Q(1 - p)`) and averages the two. Both run as one batch of twice the
//!   series: rows of different series never meet, so that is the same as two calls;
//! - non-negative clipping holds the forecast at 0 or more for a series whose observed
//!   context has nothing below 0.
//!
//! A horizon longer than a block is forecast block by block, each block's median fed back as
//! context.

use crate::Error;
use crate::timestral::network::Timestral;
use crate::timestral::scaler::{advancing_block_frames, causal_patch_loc_scale, clamp_nonfinite};

/// Patches decoded in one pass (`per_shot_horizon_patches`), at most the network's block.
const PER_SHOT: usize = 32;
/// Quantiles are held within this many of the context's last deviations of its range
/// (`quantile_real_cap_k`).
const CAP_DEVIATIONS: f32 = 1e4;
/// A median beyond this is fed back as 0 (`extreme_value_threshold`).
const EXTREME: f32 = 1e30;

/// `(series, variates, steps, levels)` quantiles, row-major, rising along the levels.
#[derive(Debug, Clone, PartialEq)]
pub struct Quantiles {
    pub levels: Vec<f64>,
    pub series: usize,
    pub variates: usize,
    pub steps: usize,
    pub values: Vec<f32>,
}

impl Quantiles {
    /// The quantiles of one series' variate at each step.
    pub fn curve(&self, series: usize, variate: usize) -> impl Iterator<Item = &[f32]> {
        let q = self.levels.len();
        let at = (series * self.variates + variate) * self.steps * q;
        self.values[at..][..self.steps * q].chunks_exact(q)
    }
}

impl Timestral<'_> {
    /// Quantiles of `steps` steps after `context`: `series × variates` rows of the same
    /// length, one after another, NaN where a value is missing.
    pub fn forecast(
        &self,
        context: &[f32],
        series: usize,
        variates: usize,
        steps: usize,
    ) -> Result<Quantiles, Error> {
        // Several variates (which the network attends across) are not held to PyTorch's numbers
        // by any fixture yet, so they are not offered.
        if variates != 1 {
            return Err(Error::Input);
        }
        let rows = series * variates;
        if steps == 0 || rows == 0 || context.is_empty() || !context.len().is_multiple_of(rows) {
            return Err(Error::Input);
        }
        let t = context.len() / rows;
        let levels = &self.config.quantile_knots;
        if !levels
            .iter()
            .zip(levels.iter().rev())
            .all(|(a, b)| (a + b - 1.0).abs() < 1e-9)
        {
            return Err(Error::Config);
        }
        let nq = levels.len();
        // `_as_context`: NaN is unobserved, with the value 0.
        let observed: Vec<bool> = context.iter().map(|x| x.is_finite()).collect();
        let inputs: Vec<f32> = context
            .iter()
            .map(|x| if x.is_finite() { *x } else { 0.0 })
            .collect();
        // The mirrored pass forecasts -context; both are one batch of twice the series.
        let mut both_inputs = inputs.clone();
        both_inputs.extend(inputs.iter().map(|x| -x));
        let mut both_observed = observed.clone();
        both_observed.extend_from_slice(&observed);
        let both =
            self.forecast_raw(&both_inputs, &both_observed, 2 * series, variates, t, steps)?;
        let half = rows * steps * nq;
        let mut out = vec![0.0f32; half];
        for i in 0..rows * steps {
            for k in 0..nq {
                out[i * nq + k] = 0.5 * (both[i * nq + k] + (-both[half + i * nq + (nq - 1 - k)]));
            }
        }
        // `nonnegative_context`: something observed, and nothing below 0.
        for row in 0..rows {
            let span = row * t..(row + 1) * t;
            let mut seen = inputs[span.clone()]
                .iter()
                .zip(&observed[span])
                .filter(|(_, seen)| **seen)
                .peekable();
            let any = seen.peek().is_some();
            if any && seen.all(|(x, _)| *x >= 0.0) {
                for value in &mut out[row * steps * nq..][..steps * nq] {
                    *value = value.max(0.0);
                }
            }
        }
        Ok(Quantiles {
            levels: levels.clone(),
            series,
            variates,
            steps,
            values: out,
        })
    }

    /// `_forecast_raw`: one pass, `(series, variates, t)` to `(series, variates, h, q)`.
    fn forecast_raw(
        &self,
        inputs: &[f32],
        observed: &[bool],
        series: usize,
        variates: usize,
        t: usize,
        h: usize,
    ) -> Result<Vec<f32>, Error> {
        let c = &self.config;
        let (ps, nq) = (c.patch_size, c.quantiles());
        let rows = series * variates;
        let longest = c.context_length;
        // Filled forward, cut to the context the network takes, then padded on the left to a
        // whole number of patches.
        let kept = t.min(longest);
        let pad = (ps - kept % ps) % ps;
        let tp = kept + pad;
        let mut values = Vec::with_capacity(rows * tp);
        let mut seen = Vec::with_capacity(rows * tp);
        for r in 0..rows {
            let span = r * t..(r + 1) * t;
            let filled = fill_forward(&inputs[span.clone()], &observed[span.clone()]);
            values.extend(std::iter::repeat_n(0.0, pad));
            values.extend_from_slice(&filled[t - kept..]);
            seen.extend(std::iter::repeat_n(false, pad));
            seen.extend_from_slice(&observed[span][t - kept..]);
        }
        let decoded = self.decode(&values, &seen, rows, variates, tp, h);
        // `_cap_quantiles`.
        let mut out = vec![0.0f32; rows * h * nq];
        let (mut loc, mut scale) = (vec![0.0; tp], vec![0.0; tp]);
        for r in 0..rows {
            let row = &values[r * tp..][..tp];
            let row_seen = &seen[r * tp..][..tp];
            let observed_values = || {
                row.iter()
                    .zip(row_seen)
                    .filter(|(_, s)| **s)
                    .map(|(x, _)| *x)
            };
            let mut high = observed_values().fold(f32::NEG_INFINITY, f32::max);
            let mut low = observed_values().fold(f32::INFINITY, f32::min);
            if high == f32::NEG_INFINITY {
                high = 0.0;
            }
            if low == f32::INFINITY {
                low = 0.0;
            }
            causal_patch_loc_scale(row, row_seen, ps, c.minimum_scale, &mut loc, &mut scale);
            let margin = scale[tp - 1] * CAP_DEVIATIONS;
            let (low, high) = (low - margin, high + margin);
            for (o, d) in out[r * h * nq..][..h * nq]
                .iter_mut()
                .zip(&decoded[r * h * nq..][..h * nq])
            {
                // NaN goes through, to be refused below.
                *o = if d.is_nan() { *d } else { d.max(low).min(high) };
            }
        }
        if out.iter().any(|x| x.is_nan()) {
            return Err(Error::Unstable);
        }
        Ok(out)
    }

    /// `_block_ar_decode`: block by block on `(rows, t)`, to `(rows, h, q)`. After each block
    /// the context grows by its median.
    fn decode(
        &self,
        inputs: &[f32],
        observed: &[bool],
        rows: usize,
        per_series: usize,
        t: usize,
        h: usize,
    ) -> Vec<f32> {
        let c = &self.config;
        let (ps, nq, median) = (c.patch_size, c.quantiles(), c.median());
        let per_shot = PER_SHOT.clamp(1, c.block_size);
        let longest = c.context_length;
        // The rows of one series share a group (`arange(b).repeat_interleave(v)`).
        let groups: Vec<usize> = (0..rows).map(|r| r / per_series.max(1)).collect();
        let (mut context, mut seen, mut ct) = (inputs.to_vec(), observed.to_vec(), t);
        let mut blocks: Vec<Vec<f32>> = Vec::new();
        let mut remaining = h.div_ceil(ps);
        while remaining > 0 {
            let block = per_shot.min(remaining);
            let length = block * ps;
            let mut q = self.predict_block(&context, &seen, rows, &groups, block);
            self.refine(&mut q, &context, &seen, rows, ct);
            remaining -= block;
            if remaining > 0 {
                // What is fed back: the median, with extreme values made 0.
                let mut grown = Vec::with_capacity(rows * (ct + length));
                let mut grown_seen = Vec::with_capacity(rows * (ct + length));
                for r in 0..rows {
                    grown.extend_from_slice(&context[r * ct..][..ct]);
                    grown_seen.extend_from_slice(&seen[r * ct..][..ct]);
                    for i in 0..length {
                        let back = q[(r * length + i) * nq + median];
                        grown.push(if back.is_finite() && back.abs() < EXTREME {
                            back
                        } else {
                            0.0
                        });
                        grown_seen.push(true);
                    }
                }
                ct += length;
                (context, seen) = (grown, grown_seen);
                if ct > longest {
                    let keep = ps.max(longest / ps * ps);
                    let cut = |all: &[f32]| -> Vec<f32> {
                        (0..rows)
                            .flat_map(|r| all[r * ct + ct - keep..][..keep].iter().copied())
                            .collect()
                    };
                    let cut_seen: Vec<bool> = (0..rows)
                        .flat_map(|r| seen[r * ct + ct - keep..][..keep].iter().copied())
                        .collect();
                    context = cut(&context);
                    seen = cut_seen;
                    ct = keep;
                }
            }
            blocks.push(q);
        }
        // The blocks one after another, the first `h` steps.
        let mut out = vec![0.0f32; rows * h * nq];
        for r in 0..rows {
            let mut step = 0;
            for block in &blocks {
                let length = block.len() / (rows * nq);
                for i in 0..length.min(h - step) {
                    out[(r * h + step) * nq..][..nq]
                        .copy_from_slice(&block[(r * length + i) * nq..][..nq]);
                    step += 1;
                }
            }
        }
        out
    }

    /// `_refine_block`: from the frame of the last context patch, which the network answers
    /// in, to the advancing frame it was trained in. The first forecast patch keeps the last
    /// context patch's frame; each later one is undone with `advancing_block_frames`.
    fn refine(&self, q: &mut [f32], context: &[f32], observed: &[bool], rows: usize, t: usize) {
        let c = &self.config;
        let (ps, nq, median) = (c.patch_size, c.quantiles(), c.median());
        let steps = q.len() / (rows * nq);
        let patches = steps / ps;
        if patches <= 1 {
            return;
        }
        let (mut loc, mut scale) = (vec![0.0; t], vec![0.0; t]);
        for r in 0..rows {
            let row = &context[r * t..][..t];
            let row_seen = &observed[r * t..][..t];
            causal_patch_loc_scale(row, row_seen, ps, c.minimum_scale, &mut loc, &mut scale);
            let (loc0, scale0) = (loc[t - 1], scale[t - 1]);
            let in_frame: Vec<f64> = (0..patches * ps)
                .map(|i| {
                    (f64::from(q[(r * steps + i) * nq + median]) - f64::from(loc0))
                        / f64::from(scale0)
                })
                .collect();
            let (locs, scales) =
                advancing_block_frames(row, row_seen, &in_frame, patches, ps, c.minimum_scale);
            for j in 0..patches {
                let (lj, sj) = if j == 0 {
                    (loc0, scale0)
                } else {
                    (locs[j] as f32, scales[j] as f32)
                };
                for i in 0..ps {
                    let p = &mut q[(r * steps + j * ps + i) * nq..][..nq];
                    for value in p.iter_mut() {
                        *value = (*value - loc0) / scale0 * sj + lj;
                    }
                    clamp_nonfinite(p);
                }
            }
        }
    }
}

/// `ffill_with_mask` for one row: a missing value takes the last observed one before it, and
/// leading missing ones take the first step's (0 when that was missing too).
#[must_use]
pub fn fill_forward(values: &[f32], observed: &[bool]) -> Vec<f32> {
    if observed.iter().all(|seen| *seen) {
        return values.to_vec();
    }
    let mut last = 0;
    values
        .iter()
        .zip(observed)
        .enumerate()
        .map(|(i, (value, seen))| {
            if *seen {
                last = i;
            }
            let filled = if *seen { *value } else { values[last] };
            if filled.is_nan() { 0.0 } else { filled }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_takes_the_last_value_before_it() {
        let filled = fill_forward(
            &[0.0, 0.0, 3.0, 0.0, 0.0, 5.0],
            &[false, false, true, false, false, true],
        );
        assert_eq!(filled, [0.0, 0.0, 3.0, 3.0, 3.0, 5.0]);
        // A first step that was observed leads.
        let filled = fill_forward(&[2.0, 0.0, 4.0], &[true, false, true]);
        assert_eq!(filled, [2.0, 2.0, 4.0]);
        assert_eq!(fill_forward(&[1.0, 2.0], &[true, true]), [1.0, 2.0]);
    }
}
