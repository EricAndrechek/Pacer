//! Counting: the tokens of one request, and sums of them that can be undone.

use serde::{Deserialize, Serialize};

use crate::fact::{Invalid, bounded};
use crate::request::Request;
use crate::total::UsageTotal;

/// What one request used. The kinds never overlap: their sum is everything the
/// request read and wrote. `None` means the provider did not say, which is not
/// the same as zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// Input read at the full price: neither from a cache nor written to one.
    #[serde(rename = "in", default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    #[serde(rename = "out", default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<u64>,
    /// Written to a cache that lasts five minutes. Priced apart from the next.
    #[serde(rename = "cache_5m", default, skip_serializing_if = "Option::is_none")]
    pub cache_write_5m: Option<u64>,
    /// Written to a cache that lasts an hour.
    #[serde(rename = "cache_1h", default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h: Option<u64>,
    /// Input from a provider that does not say how much of it was cached. Never
    /// set together with `input` or a cache kind for the same tokens.
    #[serde(rename = "in_mixed", default, skip_serializing_if = "Option::is_none")]
    pub input_mixed: Option<u64>,
    /// The part of `output` spent thinking. Already inside `output`, so it is
    /// never added to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<u64>,
}

impl Tokens {
    /// Whether it says anything of what was read or written to a cache, zero included.
    pub fn says_input(&self) -> bool {
        self.inputs().iter().any(Option::is_some)
    }

    /// Whether all that it says is zero. That is no news of a request that another copy has
    /// tokens for: a session that was forked begins with such copies. One that says nothing
    /// at all could not be read, which is something else.
    pub fn is_only_zeros(&self) -> bool {
        let mut said = self.inputs().into_iter().chain([self.output]).flatten();
        said.next() == Some(0) && said.all(|count| count == 0)
    }

    fn inputs(&self) -> [Option<u64>; 5] {
        let Self {
            input,
            cache_read,
            cache_write_5m,
            cache_write_1h,
            input_mixed,
            output: _,
            thinking: _,
        } = *self;
        [
            input,
            cache_read,
            cache_write_5m,
            cache_write_1h,
            input_mixed,
        ]
    }

    pub(crate) fn check(&self) -> Result<(), Invalid> {
        let Self {
            input,
            output,
            cache_read,
            cache_write_5m,
            cache_write_1h,
            input_mixed,
            thinking,
        } = self;
        for count in [
            input,
            output,
            cache_read,
            cache_write_5m,
            cache_write_1h,
            input_mixed,
            thinking,
        ] {
            bounded("tokens", *count)?;
        }
        Ok(())
    }
}

/// A sum, and how many of the things summed reported a number at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub sum: u64,
    pub reported: u64,
}

impl Tally {
    /// `None` when nothing reported it, so it is never shown as zero.
    pub fn known(self) -> Option<u64> {
        (self.reported > 0).then_some(self.sum)
    }
}

impl From<Option<u64>> for Tally {
    fn from(count: Option<u64>) -> Self {
        Self {
            sum: count.unwrap_or(0),
            reported: u64::from(count.is_some()),
        }
    }
}

/// [`Tokens`], summed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenTotals {
    pub input: Tally,
    pub output: Tally,
    pub cache_read: Tally,
    pub cache_write_5m: Tally,
    pub cache_write_1h: Tally,
    pub input_mixed: Tally,
    /// Inside `output`; see [`Tokens::thinking`].
    pub thinking: Tally,
}

impl TokenTotals {
    /// Everything read and written. Leaves `thinking` out: `output` has it.
    pub fn all(&self) -> u64 {
        [
            self.input,
            self.output,
            self.cache_read,
            self.cache_write_5m,
            self.cache_write_1h,
            self.input_mixed,
        ]
        .iter()
        .map(|tally| tally.sum)
        .sum()
    }
}

impl From<&Tokens> for TokenTotals {
    fn from(tokens: &Tokens) -> Self {
        Self {
            input: tokens.input.into(),
            output: tokens.output.into(),
            cache_read: tokens.cache_read.into(),
            cache_write_5m: tokens.cache_write_5m.into(),
            cache_write_1h: tokens.cache_write_1h.into(),
            input_mixed: tokens.input_mixed.into(),
            thinking: tokens.thinking.into(),
        }
    }
}

/// Billionths of a US dollar. Whole numbers, because sums of fractions depend on
/// the order they are added in and a total must not.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct NanoUsd(pub i64);

/// What requests cost, by the kind of token that was paid for. Each amount has the kind's
/// own rate in it, and the speed and the region of the request.
///
/// Their sum is the cost. It is kept nowhere beside them, so that the two cannot differ.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Cost {
    pub input: NanoUsd,
    pub output: NanoUsd,
    pub cache_read: NanoUsd,
    pub cache_write_5m: NanoUsd,
    pub cache_write_1h: NanoUsd,
}

impl Cost {
    pub fn all(&self) -> NanoUsd {
        let parts = self.parts().into_iter();
        NanoUsd(parts.fold(0, |sum, NanoUsd(part)| sum.wrapping_add(part)))
    }

    /// In the order of the fields.
    pub fn parts(&self) -> [NanoUsd; 5] {
        let Self {
            input,
            output,
            cache_read,
            cache_write_5m,
            cache_write_1h,
        } = *self;
        [input, output, cache_read, cache_write_5m, cache_write_1h]
    }

    pub fn add(&mut self, other: &Self) {
        self.combine(other, i64::wrapping_add);
    }

    fn combine(&mut self, other: &Self, money: fn(i64, i64) -> i64) {
        let (mine, theirs) = (self.parts(), other.parts());
        *self = std::array::from_fn(|kind| NanoUsd(money(mine[kind].0, theirs[kind].0))).into();
    }
}

/// The opposite of [`Cost::parts`].
impl From<[NanoUsd; 5]> for Cost {
    fn from([input, output, cache_read, cache_write_5m, cache_write_1h]: [NanoUsd; 5]) -> Self {
        Self {
            input,
            output,
            cache_read,
            cache_write_5m,
            cache_write_1h,
        }
    }
}

/// What a group of requests used and cost. Adding and taking away are exact
/// opposites, so a store can keep totals by small changes and still agree with a
/// count from scratch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub requests: u64,
    pub tokens: TokenTotals,
    /// The cost of the requests that have a price.
    pub cost: Cost,
    /// Requests with no known price. They are missing from `cost`, and whoever
    /// shows it has to say so: an unpriced request is not a free one.
    pub unpriced: u64,
}

impl Usage {
    pub fn of_request(request: &Request, cost: Option<Cost>) -> Self {
        Self::of(1, &request.tokens, cost)
    }

    pub fn of_total(total: &UsageTotal, cost: Option<Cost>) -> Self {
        Self::of(total.requests.unwrap_or(0), &total.tokens, cost)
    }

    fn of(requests: u64, tokens: &Tokens, cost: Option<Cost>) -> Self {
        let unpriced = if cost.is_none() { requests } else { 0 };
        Self {
            requests,
            tokens: tokens.into(),
            cost: cost.unwrap_or_default(),
            unpriced,
        }
    }

    /// What the requests with a price cost. `None` when there are requests and none of them
    /// has one: that is no cost, and not one of zero.
    pub fn known_cost(&self) -> Option<Cost> {
        let is_unknown = self.unpriced > 0 && self.unpriced >= self.requests;
        (!is_unknown).then_some(self.cost)
    }

    pub fn add(&mut self, other: &Self) {
        self.combine(other, u64::wrapping_add, i64::wrapping_add);
    }

    /// Undoes [`Usage::add`] of the same value.
    pub fn take_away(&mut self, other: &Self) {
        self.combine(other, u64::wrapping_sub, i64::wrapping_sub);
    }

    // Wrapping, so that a total built from values in any order can always be
    // undone; a checked fact is far too small to wrap a real one.
    fn combine(&mut self, other: &Self, count: fn(u64, u64) -> u64, money: fn(i64, i64) -> i64) {
        let (mine, theirs) = (&mut self.tokens, &other.tokens);
        for (a, b) in [
            (&mut mine.input, theirs.input),
            (&mut mine.output, theirs.output),
            (&mut mine.cache_read, theirs.cache_read),
            (&mut mine.cache_write_5m, theirs.cache_write_5m),
            (&mut mine.cache_write_1h, theirs.cache_write_1h),
            (&mut mine.input_mixed, theirs.input_mixed),
            (&mut mine.thinking, theirs.thinking),
        ] {
            a.sum = count(a.sum, b.sum);
            a.reported = count(a.reported, b.reported);
        }
        self.requests = count(self.requests, other.requests);
        self.unpriced = count(self.unpriced, other.unpriced);
        self.cost.combine(&other.cost, money);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_reported_is_not_zero() {
        let silent = Tokens {
            output: Some(5),
            ..Tokens::default()
        };
        let zero = Tokens {
            output: Some(5),
            thinking: Some(0),
            ..Tokens::default()
        };
        assert_eq!(TokenTotals::from(&silent).thinking.known(), None);
        assert_eq!(TokenTotals::from(&zero).thinking.known(), Some(0));
    }

    #[test]
    fn thinking_is_inside_output() {
        let tokens = Tokens {
            input: Some(10),
            output: Some(5),
            thinking: Some(4),
            ..Tokens::default()
        };
        assert_eq!(TokenTotals::from(&tokens).all(), 15);
    }

    #[test]
    fn taking_away_undoes_adding() {
        let tokens = |n, thinking| Tokens {
            input: Some(n),
            thinking,
            ..Tokens::default()
        };
        let cost = |parts: [i64; 5]| Some(Cost::from(parts.map(NanoUsd)));
        let one = Usage::of(1, &tokens(3, None), cost([1, 2, 3, 4, 5]));
        let two = Usage::of(1, &tokens(4, Some(1)), None);
        let three = Usage::of(1, &tokens(5, None), cost([10, 0, 30, 0, 50]));
        let mut sum = one;
        sum.add(&two);
        assert_eq!((sum.requests, sum.unpriced), (2, 1));
        assert_eq!(sum.cost.all(), NanoUsd(15));
        sum.add(&three);
        assert_eq!(Some(sum.cost), cost([11, 2, 33, 4, 55]));
        sum.take_away(&two);
        sum.take_away(&three);
        assert_eq!(sum, one);
    }
}
