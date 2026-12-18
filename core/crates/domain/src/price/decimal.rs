//! The price file's numbers as whole ones. A rate is a decimal with a few places;
//! kept as a binary fraction it would be off in the last digits, and so would
//! every cost worked out from it.

use super::timeline::Rate;

/// A multiplier in millionths: 1.1 is 1,100,000.
pub(super) type Factor = u64;

pub(super) const FACTOR_ONE: Factor = 1_000_000;
const RATE_ONE: f64 = 1e10;

/// More than any model has cost for a million tokens, by far. Up to here the
/// product below is off by less than a quarter, so rounding gives back the exact
/// decimal that was written.
const MOST_DOLLARS: f64 = 100_000.0;
const MOST_TIMES: f64 = 100.0;

pub(super) fn rate(dollars_per_million: f64) -> Option<Rate> {
    whole(dollars_per_million, RATE_ONE, MOST_DOLLARS)
}

pub(super) fn factor(times: f64) -> Option<Factor> {
    whole(times, FACTOR_ONE as f64, MOST_TIMES)
}

fn whole(number: f64, one: f64, most: f64) -> Option<u64> {
    // Also false for NaN.
    (0.0..=most)
        .contains(&number)
        .then(|| (number * one).round() as u64)
}
