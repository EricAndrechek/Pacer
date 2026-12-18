//! One offer's price history: which record prices a moment.

use super::decimal::Factor;
use super::name::Offer;
use crate::{Tokens, UtcMs};

/// Ten-billionths of a dollar for a million tokens, or 10⁻¹⁶ dollars for one.
/// Fine enough for every rate the price file can hold, which makes them whole
/// numbers.
pub(super) type Rate = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rates {
    pub input: Rate,
    pub output: Rate,
    pub cache_read: Rate,
    pub cache_write_5m: Rate,
    pub cache_write_1h: Rate,
}

/// What a record says: the rates, and what they are multiplied by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Price {
    pub rates: Rates,
    /// For fast mode. `None`: the model has no known fast price.
    pub fast: Option<Factor>,
    /// For an endpoint, or data kept, in one region.
    pub regional: Factor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Speed {
    Standard,
    Fast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    /// Checked by a person, last at `reviewed`.
    Curated { reviewed: UtcMs },
    /// Merged from public price catalogs by a scheduled job.
    Catalog,
}

/// One price, and the time it was in effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Record {
    pub offer: Offer,
    pub speed: Speed,
    /// Applies to requests whose prompt is larger than this. 0 is every request.
    pub above: u64,
    pub price: Price,
    pub from: UtcMs,
    /// The first moment it no longer holds. `None`: still in effect.
    pub to: Option<UtcMs>,
    pub source: Source,
}

impl Record {
    fn covers(&self, at: UtcMs) -> bool {
        self.from <= at && self.to.is_none_or(|to| at < to)
    }

    fn reviewed(&self) -> Option<UtcMs> {
        match self.source {
            Source::Curated { reviewed } => Some(reviewed),
            Source::Catalog => None,
        }
    }
}

/// The price above one prompt size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Tier {
    pub above: u64,
    pub price: Price,
}

/// A stretch of time in which nothing changes. Tiers are highest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Segment {
    pub from: UtcMs,
    pub standard: Vec<Tier>,
    pub fast: Vec<Tier>,
}

impl Segment {
    fn same_prices(&self, other: &Self) -> bool {
        self.standard == other.standard && self.fast == other.fast
    }
}

/// The tier that prices a request, all of it: not only the tokens above the line.
pub(super) fn tier_for(tiers: &[Tier], prompt: u64) -> Option<&Tier> {
    let reached = |tier: &&Tier| tier.above == 0 || prompt > tier.above;
    tiers.iter().find(reached).or(tiers.last())
}

/// Everything a request read: it decides the tier, cache hits included.
pub(super) fn prompt_size(tokens: &Tokens) -> u64 {
    [
        tokens.input,
        tokens.cache_read,
        tokens.cache_write_5m,
        tokens.cache_write_1h,
    ]
    .into_iter()
    .flatten()
    .fold(0, u64::saturating_add)
}

/// Never empty, oldest first; the first segment reaches back forever.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Timeline(Vec<Segment>);

impl Timeline {
    /// From every record of one offer.
    pub fn new(records: &[Record]) -> Self {
        let mut changes: Vec<UtcMs> = records
            .iter()
            .flat_map(|record| [Some(record.from), record.to])
            .flatten()
            .collect();
        changes.push(UtcMs(i64::MIN));
        changes.sort_unstable();
        let mut segments: Vec<Segment> = changes
            .into_iter()
            .map(|from| Segment {
                from,
                standard: tiers(records, Speed::Standard, from),
                fast: tiers(records, Speed::Fast, from),
            })
            .collect();
        // A record that changes hands at the same numbers changes no price.
        segments.dedup_by(|next, last| next.same_prices(last));
        Self(segments)
    }

    pub fn segments(&self) -> &[Segment] {
        &self.0
    }

    pub fn at(&self, at: UtcMs) -> &Segment {
        let started = self.0.partition_point(|segment| segment.from <= at);
        &self.0[started.saturating_sub(1)]
    }
}

fn tiers(records: &[Record], speed: Speed, at: UtcMs) -> Vec<Tier> {
    let of_speed = || records.iter().filter(move |record| record.speed == speed);
    let mut sizes: Vec<u64> = of_speed().map(|record| record.above).collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    sizes.dedup();
    sizes
        .into_iter()
        .filter_map(|above| {
            let known: Vec<_> = of_speed().filter(|record| record.above == above).collect();
            let mut covering = known.clone();
            covering.retain(|record| record.covers(at));
            // Use from before the first record, or from a gap, takes the nearest
            // ordinary price. A premium that was not in effect did not exist.
            if covering.is_empty() && speed == Speed::Standard && above == 0 {
                covering = nearest(known, at);
            }
            let price = decide(&covering)?.price;
            Some(Tier { above, price })
        })
        .collect()
}

/// The records that started last before `at`, or else those that started first.
fn nearest(mut records: Vec<&Record>, at: UtcMs) -> Vec<&Record> {
    let starts = || records.iter().map(|record| record.from);
    let start = starts().filter(|from| *from <= at).max().or(starts().min());
    records.retain(|record| Some(record.from) == start);
    records
}

/// A curated record beats a catalog one, with one exception: a catalog price
/// that opened after the review, with other numbers, is news the reviewer did not
/// have, and beats a curated record still in effect. Without that a curated price
/// would hold its model's price forever. Then the later start.
fn decide<'a>(records: &[&'a Record]) -> Option<&'a Record> {
    let latest = |wanted: &dyn Fn(&Record) -> bool| {
        let found = records.iter().copied().filter(|record| wanted(record));
        found.max_by_key(|record| record.from)
    };
    let Some(curated) = latest(&|record| record.reviewed().is_some()) else {
        return latest(&|_| true);
    };
    if curated.to.is_some() {
        return Some(curated);
    }
    let news = latest(&|record| {
        record.source == Source::Catalog
            && Some(record.from) > curated.reviewed()
            && record.price != curated.price
    });
    news.or(Some(curated))
}
