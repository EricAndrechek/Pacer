//! `scaler.py`: causal per-patch mean and deviation, and an asinh squash.
//!
//! Each patch is normalised with the mean and deviation of every observed value up to its
//! end, so the context never sees statistics of what comes after it. Forecasts come back in
//! the squashed space of the last context patch and are undone with `sinh`. The statistics
//! are float64 and the transforms float32, where the Python computes in each, so the network
//! sees the same inputs.

/// `torch.finfo(float32).eps`.
const FLOAT_EPS: f32 = f32::EPSILON;

/// `max(x, floor)` as torch's clamp and Swift's `max` take it: a NaN `x` stays NaN, so that a
/// degenerate series fails as it did in 0.9 instead of going on with the floor.
#[inline]
fn at_least<T: PartialOrd>(x: T, floor: T) -> T {
    if floor >= x { floor } else { x }
}

/// `compute_causal_statistics` then `causal_patch_loc_scale`, for one row of `t` steps (a
/// whole number of patches): each step's `loc` and `scale`, those of its patch's last step.
pub fn causal_patch_loc_scale(
    data: &[f32],
    observed: &[bool],
    patch: usize,
    minimum_scale: f64,
    loc: &mut [f32],
    scale: &mut [f32],
) {
    // Running sums in float64, as torch.cumsum makes them (one after the other).
    let (mut count, mut total, mut m2, mut previous) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for i in 0..data.len() {
        let w = if observed[i] { 1.0 } else { 0.0 };
        let x = f64::from(data[i]);
        count += w;
        total += w * x;
        let denominator = count.max(1.0);
        let mean = total / denominator;
        let shifted = if i == 0 { 0.0 } else { previous };
        m2 += (x - shifted) * (x - mean) * w;
        let variance = m2 / (denominator - 1.0).max(1.0);
        let deviation = at_least(variance.sqrt(), minimum_scale);
        previous = mean;
        if i % patch == patch - 1 {
            let (l, s) = (mean as f32, deviation as f32);
            loc[i + 1 - patch..=i].fill(l);
            scale[i + 1 - patch..=i].fill(s);
        }
    }
}

/// `asinh((x - loc) / scale)` where observed; 0 where not.
#[inline]
#[must_use]
pub fn squash(x: f32, loc: f32, scale: f32, observed: bool, asinh: bool) -> f32 {
    if !observed {
        return 0.0;
    }
    let s = (x - loc) / at_least(scale, FLOAT_EPS);
    if asinh { s.asinh() } else { s }
}

/// `sinh(x) · scale + loc`, float32.
#[inline]
#[must_use]
pub fn unsquash(x: f32, loc: f32, scale: f32, asinh: bool) -> f32 {
    (if asinh { x.sinh() } else { x }) * scale + loc
}

/// `clamp_nonfinite` over one vector of quantiles: an infinity (a `sinh` that overflowed)
/// becomes the nearest finite value, and a vector with nothing finite becomes 0. NaN is left
/// as it is, so that a real instability still shows.
pub fn clamp_nonfinite(v: &mut [f32]) {
    if !v.iter().any(|x| x.is_infinite()) {
        return;
    }
    let finite = || v.iter().copied().filter(|x| x.is_finite());
    let high = finite().fold(f32::NEG_INFINITY, f32::max);
    let low = finite().fold(f32::INFINITY, f32::min);
    for x in v.iter_mut() {
        if *x == f32::INFINITY {
            *x = high;
        } else if *x == f32::NEG_INFINITY {
            *x = low;
        }
        if x.is_infinite() {
            *x = 0.0;
        }
    }
}

/// A weight, mean and sum of squared deviations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Welford {
    pub w: f64,
    pub mean: f64,
    pub m2: f64,
}

const NOTHING: Welford = Welford {
    w: 0.0,
    mean: 0.0,
    m2: 0.0,
};

/// `welford_combine`. `NOTHING` is its identity up to rounding, which [`cumulative`] repeats
/// as the Python does.
#[inline]
#[must_use]
pub fn combine(a: Welford, b: Welford) -> Welford {
    let w = a.w + b.w;
    let safe = w.max(f64::MIN_POSITIVE);
    let delta = b.mean - a.mean;
    // The Python's order of operations, for its rounding.
    let mut mean = a.mean + delta * b.w / safe;
    let mut m2 = a.m2 + b.m2 + delta * delta * a.w * b.w / safe;
    if w == 0.0 {
        mean = 0.0;
        m2 = 0.0;
    }
    Welford { w, mean, m2 }
}

/// `cumulative_welford`: the inclusive prefix scan of Hillis and Steele, the same merges in
/// the same order as the Python, so the same rounding.
#[must_use]
pub fn cumulative(states: &[Welford]) -> Vec<Welford> {
    let mut current = states.to_vec();
    let n = current.len();
    let mut d = 1;
    while d < n {
        let next = (0..n)
            .map(|i| combine(if i >= d { current[i - d] } else { NOTHING }, current[i]))
            .collect();
        current = next;
        d *= 2;
    }
    current
}

/// `advancing_block_frames` for one row: for each forecast patch, `(loc, scale)` in float64.
/// Patch `j` is normalised with the statistics of the observed context and the block's
/// medians of patches `0..j`, each median undone in its own frame before it is folded in.
#[must_use]
pub fn advancing_block_frames(
    context: &[f32],
    observed: &[bool],
    unsquashed_median: &[f64],
    patches: usize,
    patch: usize,
    minimum_scale: f64,
) -> (Vec<f64>, Vec<f64>) {
    let context_patches = context.len() / patch;
    let mut states = Vec::with_capacity(context_patches + patches);
    for p in 0..context_patches {
        let values = &context[p * patch..][..patch];
        let seen = &observed[p * patch..][..patch];
        let (mut count, mut sum) = (0.0, 0.0);
        for (x, _) in values.iter().zip(seen).filter(|(_, seen)| **seen) {
            count += 1.0;
            sum += f64::from(*x);
        }
        let mean = sum / f64::max(count, 1.0);
        let mut m2 = 0.0;
        for (x, _) in values.iter().zip(seen).filter(|(_, seen)| **seen) {
            let d = f64::from(*x) - mean;
            m2 += d * d;
        }
        states.push(if count == 0.0 {
            NOTHING
        } else {
            Welford { w: count, mean, m2 }
        });
    }
    // The blank forecast patches join the scan with no weight, as in the Python: they change
    // only how many passes it makes, and so its rounding.
    states.extend(std::iter::repeat_n(NOTHING, patches));
    let mut state = cumulative(&states)[context_patches - 1];
    // Medians are clamped about the context's mean, so that a large level survives.
    let offset = state.mean;
    let clip = f64::from(f32::MAX).sqrt() / 1e3;
    let (mut locs, mut scales) = (Vec::with_capacity(patches), Vec::with_capacity(patches));
    let mut folded = vec![0.0; patch];
    for h in 0..patches {
        let variance = at_least(state.m2 / (state.w - 1.0).max(1.0), 0.0);
        let scale = at_least(variance.sqrt(), minimum_scale);
        locs.push(state.mean);
        scales.push(scale);
        let mut sum = 0.0;
        for (i, f) in folded.iter_mut().enumerate() {
            let v = (unsquashed_median[h * patch + i] * scale + state.mean - offset)
                .clamp(-clip, clip)
                + offset;
            *f = v;
            sum += v;
        }
        let mean = sum / patch as f64;
        let m2 = folded.iter().map(|f| (f - mean) * (f - mean)).sum();
        state = combine(
            state,
            Welford {
                w: patch as f64,
                mean,
                m2,
            },
        );
    }
    (locs, scales)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statistics_are_causal_and_per_patch() {
        // Patches of 2: [1, 3] then [5, missing].
        let data = [1.0, 3.0, 5.0, 0.0];
        let observed = [true, true, true, false];
        let (mut loc, mut scale) = ([0.0; 4], [0.0; 4]);
        causal_patch_loc_scale(&data, &observed, 2, 1e-6, &mut loc, &mut scale);
        // After the first patch: mean 2, sample deviation sqrt(2).
        assert_eq!(&loc[..2], &[2.0, 2.0]);
        assert!((scale[0] - 2f32.sqrt()).abs() < 1e-6 && scale[0] == scale[1]);
        // After the second: 1, 3, 5 (the missing step adds nothing): mean 3, deviation 2.
        assert_eq!(&loc[2..], &[3.0, 3.0]);
        assert!((scale[2] - 2.0).abs() < 1e-6);
        // One value alone has no spread: the minimum scale.
        causal_patch_loc_scale(&[4.0, 0.0], &[true, false], 2, 0.5, &mut loc, &mut scale);
        assert_eq!((loc[0], scale[0]), (4.0, 0.5));
    }

    #[test]
    fn squash_and_unsquash_are_inverse() {
        for x in [-30.0f32, -1.0, 0.0, 0.5, 7.0, 1e4] {
            let s = squash(x, 2.0, 3.0, true, true);
            assert!((unsquash(s, 2.0, 3.0, true) - x).abs() <= 1e-4 * x.abs().max(1.0));
        }
        assert_eq!(squash(5.0, 1.0, 2.0, false, true), 0.0);
        assert_eq!(squash(5.0, 1.0, 2.0, true, false), 2.0);
        assert!((squash(1.0, 0.0, 1.0, true, true) - 1f32.asinh()).abs() < 1e-7);
    }

    #[test]
    fn infinities_become_the_nearest_finite_quantile() {
        let mut v = [f32::NEG_INFINITY, 1.0, 2.0, f32::INFINITY];
        clamp_nonfinite(&mut v);
        assert_eq!(v, [1.0, 1.0, 2.0, 2.0]);
        let mut none = [f32::INFINITY, f32::NEG_INFINITY];
        clamp_nonfinite(&mut none);
        assert_eq!(none, [0.0, 0.0]);
        let mut nan = [f32::NAN, 1.0];
        clamp_nonfinite(&mut nan);
        assert!(nan[0].is_nan());
    }

    #[test]
    fn the_scan_is_the_statistics_of_every_prefix() {
        let values = [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0];
        let states: Vec<_> = values
            .iter()
            .map(|x| Welford {
                w: 1.0,
                mean: *x,
                m2: 0.0,
            })
            .collect();
        let scan = cumulative(&states);
        for (k, state) in scan.iter().enumerate() {
            let prefix = &values[..=k];
            let mean = prefix.iter().sum::<f64>() / prefix.len() as f64;
            let m2: f64 = prefix.iter().map(|x| (x - mean) * (x - mean)).sum();
            assert_eq!(state.w, prefix.len() as f64);
            assert!((state.mean - mean).abs() < 1e-12 && (state.m2 - m2).abs() < 1e-12);
        }
        // All eight: mean 5, sum of squares 32.
        assert!((scan[7].mean - 5.0).abs() < 1e-12 && (scan[7].m2 - 32.0).abs() < 1e-12);
        assert_eq!(combine(NOTHING, NOTHING), NOTHING);
    }

    #[test]
    fn each_forecast_patch_takes_in_the_medians_before_it() {
        // One context patch of 2, [1, 3]: mean 2, deviation sqrt(2). A first forecast patch
        // whose median, in that frame, is 0 and 0 (the values 2 and 2).
        let root = 2f64.sqrt();
        let (locs, scales) = advancing_block_frames(
            &[1.0, 3.0],
            &[true, true],
            &[0.0, 0.0, 0.0, 0.0],
            2,
            2,
            1e-6,
        );
        assert_eq!(locs[0], 2.0);
        assert!((scales[0] - root).abs() < 1e-12);
        // The second patch sees 1, 3, 2, 2: mean 2, sum of squares 2, deviation sqrt(2/3).
        assert!((locs[1] - 2.0).abs() < 1e-12);
        assert!((scales[1] - (2.0f64 / 3.0).sqrt()).abs() < 1e-12);
    }
}
