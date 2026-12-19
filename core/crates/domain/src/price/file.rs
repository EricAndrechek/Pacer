//! The published price file: `https://pacer.andrechek.com/price-history.json`,
//! described by `site/public/price-history.schema.json`.
//!
//! It has two parts with a clock each: `records`, checked by a person, and
//! `catalog`, merged from public catalogs by a job that runs every few hours.

use std::collections::BTreeSet;
use std::fmt;

use serde::Deserialize;
use serde_json::Value;

use super::date::moment;
use super::decimal::{FACTOR_ONE, factor, rate};
use super::name::{Area, Cloud, Offer};
use super::timeline::{Price, Rates, Record, Source, Speed};
use crate::UtcMs;

/// The site's own file, so there is no second copy to forget: a build has the
/// prices of the commit it was built from. The linker leaves it out of a program
/// that never calls [`PriceFile::bundled`].
const BUNDLED: &str = include_str!("../../../../../site/public/price-history.json");

const SCHEMA: u64 = 1;

/// So far apart may two clocks be, and the day it is in two places.
const AHEAD_MS: i64 = 2 * 24 * 60 * 60 * 1000;

/// One copy of the price file, read.
///
/// One bad entry never loses the rest. What could not be used is counted, so that
/// whoever fetched the copy can say so.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PriceFile {
    curated: Part,
    catalog: Part,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Part {
    records: Vec<Record>,
    /// When it was last checked. `None` is older than every time.
    checked: Option<UtcMs>,
    skipped: Skipped,
}

/// Entries of a price file that are not used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Skipped {
    /// For a cloud, region or speed this version does not know, so it could not
    /// price anything with them. Expected when the file is newer than Pacer.
    pub unknown: usize,
    /// Wrong: a field missing, a price that is not one, a window that ends before
    /// it starts, or the same record twice (the first is kept).
    pub unreadable: usize,
}

/// Why a whole copy cannot be used. The copy already in use stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceFileError {
    NotAPriceFile,
    /// Written for a newer Pacer, which changed what the fields mean.
    Newer,
    /// It says that it was checked on a day that has not come yet. Kept, it would be taken
    /// for newer than every true one until then.
    Ahead,
    /// Models that had a price have none in it. Whoever publishes it never takes one out,
    /// as what was used last year is still shown with its cost.
    Less,
}

impl fmt::Display for PriceFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAPriceFile => "not a price file",
            Self::Newer => "a price file for a newer version of Pacer",
            Self::Ahead => "dated in the future, or the clock of this computer is behind",
            Self::Less => "without prices that were known before",
        })
    }
}

impl std::error::Error for PriceFileError {}

impl PriceFile {
    /// # Errors
    /// When nothing in `text` can be trusted to be a price. Single bad entries
    /// are skipped instead: [`PriceFile::skipped`].
    pub fn read(text: &str) -> Result<Self, PriceFileError> {
        let file: Value = serde_json::from_str(text).map_err(|_| PriceFileError::NotAPriceFile)?;
        match file["schema"].as_u64() {
            Some(SCHEMA) => {}
            Some(newer) if newer > SCHEMA => return Err(PriceFileError::Newer),
            _ => return Err(PriceFileError::NotAPriceFile),
        }
        // The review date decides which record wins, so no curated record can be
        // used without it.
        let reviewed = clock(&file["asOf"]).ok_or(PriceFileError::NotAPriceFile)?;
        let records = file["records"]
            .as_array()
            .ok_or(PriceFileError::NotAPriceFile)?;
        let catalog = &file["catalog"];
        let listed = catalog["records"].as_array();
        Ok(Self {
            curated: Part::read(records, Some(reviewed), |row| {
                let own = row.reviewed_at.as_deref().map(moment);
                Some(Source::Curated {
                    reviewed: own.unwrap_or(Some(reviewed))?,
                })
            }),
            catalog: Part::read(
                listed.map_or(&[], Vec::as_slice),
                clock(&catalog["checkedAt"]).or(clock(&catalog["changedAt"])),
                |_| Some(Source::Catalog),
            ),
        })
    }

    /// The copy this build carries, for a machine that has never been online.
    pub fn bundled() -> Self {
        // A test reads it, so a build that gets here with a bad one was never
        // tested; then every model is unpriced, and shown as unpriced.
        Self::read(BUNDLED).unwrap_or_default()
    }

    /// Each part from whichever copy has it newer, `other` when they are the same
    /// age. A new release can carry a newer review than the last download, while
    /// the download has the newer catalog, and neither may cost the other its part.
    #[must_use]
    pub fn newest(self, other: Self) -> Self {
        let later = |mine: Part, theirs: Part| {
            if theirs.checked >= mine.checked {
                theirs
            } else {
                mine
            }
        };
        Self {
            curated: later(self.curated, other.curated),
            catalog: later(self.catalog, other.catalog),
        }
    }

    /// Whether this one, just downloaded, is kept in the place of `saved`. `used` is what is
    /// counted by until now, from that one and what the build carries.
    ///
    /// # Errors
    /// When it cannot be right. Its numbers were looked at when it was read.
    pub fn replaces(
        &self,
        saved: Option<&Self>,
        used: &Self,
        now: UtcMs,
    ) -> Result<bool, PriceFileError> {
        let parts = |file: &Self| [file.curated.checked, file.catalog.checked];
        let latest = Some(UtcMs(now.0.saturating_add(AHEAD_MS)));
        if parts(self).iter().any(|checked| *checked > latest) {
            return Err(PriceFileError::Ahead);
        }
        // Each part for itself: what a person has checked is not made up for by a catalog.
        let has_all = |mine: &Part, theirs: &Part| {
            let mine: BTreeSet<_> = mine.models().collect();
            theirs.models().all(|model| mine.contains(model))
        };
        if !has_all(&self.curated, &used.curated) || !has_all(&self.catalog, &used.catalog) {
            return Err(PriceFileError::Less);
        }
        let is_older = |than: &Self| {
            let mut pairs = parts(self).into_iter().zip(parts(than));
            pairs.any(|(mine, theirs)| mine < theirs)
        };
        let mut pairs = parts(self).into_iter().zip(parts(used));
        let is_newer = pairs.any(|(mine, theirs)| mine > theirs);
        Ok(is_newer && !saved.is_some_and(is_older))
    }

    /// When a person last checked the curated prices.
    pub fn reviewed(&self) -> Option<UtcMs> {
        self.curated.checked
    }

    /// When the job last confirmed the catalog prices. It does so at least weekly,
    /// so an old time means the job stopped or this machine cannot reach the site.
    pub fn checked(&self) -> Option<UtcMs> {
        self.catalog.checked
    }

    pub fn skipped(&self) -> Skipped {
        let (a, b) = (self.curated.skipped, self.catalog.skipped);
        Skipped {
            unknown: a.unknown + b.unknown,
            unreadable: a.unreadable + b.unreadable,
        }
    }

    pub(super) fn records(&self) -> impl Iterator<Item = &Record> {
        self.curated.records.iter().chain(&self.catalog.records)
    }
}

impl Part {
    fn models(&self) -> impl Iterator<Item = &str> {
        self.records
            .iter()
            .map(|record| record.offer.model.as_str())
    }

    fn read(
        rows: &[Value],
        checked: Option<UtcMs>,
        source: impl Fn(&Row) -> Option<Source>,
    ) -> Self {
        let mut part = Self {
            checked,
            ..Self::default()
        };
        for row in rows {
            let row = Row::deserialize(row).ok();
            let Some(row) = row.filter(|row| !row.model.is_empty()) else {
                part.skipped.unreadable += 1;
                continue;
            };
            let Some((offer, speed)) = row.offer() else {
                part.skipped.unknown += 1;
                continue;
            };
            let record = source(&row).and_then(|source| row.record(offer, speed, source));
            match record {
                Some(record) if !part.records.iter().any(|known| same_slot(known, &record)) => {
                    part.records.push(record);
                }
                _ => part.skipped.unreadable += 1,
            }
        }
        part
    }
}

fn same_slot(a: &Record, b: &Record) -> bool {
    (a.from, a.above, a.speed) == (b.from, b.above, b.speed) && a.offer == b.offer
}

fn clock(value: &Value) -> Option<UtcMs> {
    value.as_str().and_then(moment)
}

/// What both kinds of record have in common and Pacer uses. Other fields (where a
/// price was checked, notes, which rates a catalog did not publish) are for people.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    model: String,
    provider: Option<String>,
    region: Option<String>,
    speed: Option<String>,
    tier_above_prompt_tokens: Option<u64>,
    effective_from: String,
    effective_to: Option<String>,
    per_m_tok: PerMillion,
    fast_multiplier: Option<f64>,
    regional_multiplier: Option<f64>,
    reviewed_at: Option<String>,
}

/// US dollars for a million tokens, as Anthropic publishes them.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PerMillion {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write_5m: f64,
    cache_write_1h: f64,
}

impl Row {
    /// `None` when it is for something this version has no word for.
    fn offer(&self) -> Option<(Offer, Speed)> {
        let word = |field: &Option<String>, usual| field.as_deref().unwrap_or(usual).to_owned();
        let offer = Offer {
            model: self.model.to_lowercase(),
            cloud: Cloud::named(&word(&self.provider, "anthropic"))?,
            area: Area::named(&word(&self.region, "global"))?,
        };
        let speed = match word(&self.speed, "standard").as_str() {
            "standard" => Speed::Standard,
            "fast" => Speed::Fast,
            _ => return None,
        };
        Some((offer, speed))
    }

    /// `None` when a number or a date is wrong.
    fn record(&self, offer: Offer, speed: Speed, source: Source) -> Option<Record> {
        let from = moment(&self.effective_from)?;
        let to = match &self.effective_to {
            Some(to) => Some(moment(to).filter(|to| *to > from)?),
            None => None,
        };
        let fast = match self.fast_multiplier {
            Some(times) => Some(factor(times)?),
            None => None,
        };
        Some(Record {
            offer,
            speed,
            above: self.tier_above_prompt_tokens.unwrap_or(0),
            price: Price {
                rates: Rates {
                    input: rate(self.per_m_tok.input)?,
                    output: rate(self.per_m_tok.output)?,
                    cache_read: rate(self.per_m_tok.cache_read)?,
                    cache_write_5m: rate(self.per_m_tok.cache_write_5m)?,
                    cache_write_1h: rate(self.per_m_tok.cache_write_1h)?,
                },
                fast,
                regional: self.regional_multiplier.map_or(Some(FACTOR_ONE), factor)?,
            },
            from,
            to,
            source,
        })
    }
}
