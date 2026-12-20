//! Every minute of every limit.

use std::collections::BTreeMap;

use pacer_domain::{AccountLinks, LimitReading, WriterId};

use super::Held;
use crate::error::Result;
use crate::old::OldStore;
use crate::readings::{Minutes, Series, minutes};

/// What the old file has, and beside it what this store was seen to have. One reading of a
/// store is shown at a time, as there can be a million of them.
pub struct Readings<'a> {
    owners: &'a AccountLinks,
    series: BTreeMap<Series, Minutes>,
    /// Rows that name no limit, or no share.
    pub unnamed: u64,
}

impl<'a> Readings<'a> {
    pub fn read(old: &OldStore, owners: &'a AccountLinks, writer: &WriterId) -> Result<Self> {
        let owner = |reading: &_| owners.account_of_reading(reading).cloned();
        let (series, unnamed) = minutes(old, owner, writer)?;
        Ok(Self {
            owners,
            series,
            unnamed,
        })
    }

    /// How many limits, counted once for each source.
    pub fn limits(&self) -> usize {
        self.series.len()
    }

    /// Of a minute that this store has twice, as from two logins, the last one counts.
    pub fn see(&mut self, reading: &LimitReading) {
        let mut limit = reading.limit();
        limit.account = self.owners.account_of_reading(reading).cloned();
        let series = Series {
            limit,
            source: reading.source.clone(),
        };
        let minute = reading.at.0.div_euclid(60_000);
        let there = self.series.get_mut(&series);
        if let Some(last) = there.and_then(|minutes| minutes.get_mut(&minute))
            && let Some(share) = reading.amount.used_fraction()
            && last.here.is_none_or(|(at, _)| at <= reading.at)
        {
            last.here = Some((reading.at, share));
        }
    }

    pub fn held(&self) -> Held {
        let mut held = Held::default();
        for last in self.series.values().flat_map(BTreeMap::values) {
            held.there += 1;
            let is = |share: f64, percent: f64| (share * 100.0 - percent).abs() < 1e-6;
            match last.here {
                None => held.missing += 1,
                Some((at, _)) if at > last.at => {} // a later one of the same minute
                Some((at, share)) => {
                    let (low, high) = last.percent;
                    let is_same = at == last.at && (is(share, low) || is(share, high));
                    held.wrong += u64::from(!is_same);
                }
            }
        }
        held
    }
}
