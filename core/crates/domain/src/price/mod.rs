//! What a request cost: the published price history, and which price applies.
//!
//! A request is priced at the rate in effect when it was made, so a price change
//! never rewrites the past. Each request is priced by itself: its price depends on
//! its own time and on the size of its own prompt, so the summed tokens of a day
//! have no single price.
//!
//! Pure: whoever can reach the network fetches the file and hands over its text.

mod date;
mod decimal;
mod file;
mod name;
mod timeline;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vectors;

use std::collections::HashMap;

use sha2::{Digest, Sha256};

pub use file::{PriceFile, PriceFileError, Skipped};

use crate::{Cost, ModelId, NanoUsd, ProviderId, Request, Tokens, UtcMs};
use decimal::{FACTOR_ONE, Factor};
use name::{Area, Cloud, Offer};
use timeline::{Rates, Record, Tier, Timeline, prompt_size, tier_for};

/// Part of every version. Raise it when the rules in this module change what a
/// request costs, so that every store works its costs out again.
const RULES: u32 = 1;

/// Every price in a [`PriceFile`], ready to price requests.
#[derive(Debug, Clone, Default)]
pub struct Prices {
    /// By [`Offer::model`]. A model is sold in a handful of places.
    models: HashMap<String, Vec<Sold>>,
}

#[derive(Debug, Clone)]
struct Sold {
    cloud: Cloud,
    area: Area,
    timeline: Timeline,
}

impl From<&PriceFile> for Prices {
    fn from(file: &PriceFile) -> Self {
        let mut by_offer: HashMap<&Offer, Vec<Record>> = HashMap::new();
        for record in file.records() {
            let records = by_offer.entry(&record.offer).or_default();
            records.push(record.clone());
        }
        let mut models: HashMap<String, Vec<Sold>> = HashMap::new();
        for (offer, records) in by_offer {
            models.entry(offer.model.clone()).or_default().push(Sold {
                cloud: offer.cloud,
                area: offer.area,
                timeline: Timeline::new(&records),
            });
        }
        Self { models }
    }
}

impl Prices {
    /// What `request` cost. `None`, never zero, when that is not known: the model
    /// has no price, or none for the speed it ran at, or the request does not say
    /// what it used.
    pub fn cost(&self, request: &Request) -> Option<Cost> {
        let mut offer = Offer::parse(request.model.as_ref()?.as_str());
        // Where the data was kept can have a price of its own on Anthropic's API.
        // A cloud's endpoint already says it in the model's name.
        let kept = request.region.as_deref().and_then(Area::of_residency);
        if let (Cloud::Anthropic, Some(area)) = (offer.cloud, kept) {
            offer.area = area;
        }
        let (timeline, regional) = self.find(&offer)?;
        let segment = timeline.at(request.at);

        let tokens = priceable(&request.tokens)?;
        let prompt = prompt_size(tokens);
        let standard = tier_for(&segment.standard, prompt)?;
        let is_fast = |speed: &str| speed.eq_ignore_ascii_case("fast");
        let (tier, speed) = if request.speed.as_deref().is_some_and(is_fast) {
            match tier_for(&segment.fast, prompt) {
                Some(own_price) => (own_price, FACTOR_ONE),
                // Never the standard rate in its place: that would be a guess.
                None => (standard, standard.price.fast?),
            }
        } else {
            (standard, FACTOR_ONE)
        };
        amount(tokens, &tier.price.rates, speed, premium(tier, regional))
    }

    /// Changes when a price `model` has or had changes: what a store compares to
    /// find the models whose costs are out of date. A price for another model
    /// leaves it alone, and so does a record that only restates one. It is made
    /// from the prices and nothing else, so every machine with the same file has
    /// the same one. 0 is a model without a price.
    ///
    /// Which agent made the request does not matter yet: a name costs the same
    /// from all of them. It is asked for because a store keeps its models apart by
    /// agent, and one could come to bill its own way.
    pub fn cost_version(&self, _agent: &ProviderId, model: &ModelId) -> u64 {
        let offer = Offer::parse(model.as_str());
        // Every place a request with this name can be priced from; see `cost`.
        let mut areas = vec![offer.area];
        if offer.cloud == Cloud::Anthropic {
            areas.extend([Area::Us, Area::Eu]);
        }
        let places = areas.into_iter().map(|area| {
            let offer = Offer {
                area,
                ..offer.clone()
            };
            self.find(&offer)
        });
        let places: Vec<_> = places.collect();
        if places.iter().all(Option::is_none) {
            return 0;
        }
        let mut hash = Sha256::new();
        hash.update(RULES.to_le_bytes());
        for place in places {
            hash.update([u8::from(place.is_some())]);
            if let Some((timeline, regional)) = place {
                put(&mut hash, timeline, regional);
            }
        }
        let mut first = [0; 8];
        first.copy_from_slice(&hash.finalize()[..8]);
        u64::from_le_bytes(first)
    }

    /// What the published list calls `model`. A cloud's name for one can have anything in
    /// it; this is a name from the list itself, or none.
    pub fn name(&self, model: &ModelId) -> Option<&str> {
        let offer = Offer::parse(model.as_str());
        let (name, _) = self.models.get_key_value(&offer.model)?;
        Some(name)
    }

    /// The prices for `offer`, and whether its regional premium comes on top.
    ///
    /// A place the list does not have for this model is priced like the same model
    /// on Anthropic's API, or else on a cloud's global endpoint, which Anthropic
    /// prices alike. It is never priced like another model.
    fn find(&self, offer: &Offer) -> Option<(&Timeline, bool)> {
        let sold = self.models.get(&offer.model)?;
        let at = |cloud, area| {
            let place = sold.iter().find(|s| s.cloud == cloud && s.area == area);
            place.map(|sold| &sold.timeline)
        };
        if let Some(own) = at(offer.cloud, offer.area) {
            return Some((own, false));
        }
        [
            Cloud::Anthropic,
            Cloud::Vertex,
            Cloud::Foundry,
            Cloud::Bedrock,
        ]
        .into_iter()
        .find_map(|cloud| at(cloud, Area::Global))
        .map(|timeline| (timeline, offer.area != Area::Global))
    }
}

fn premium(tier: &Tier, regional: bool) -> Factor {
    if regional {
        tier.price.regional
    } else {
        FACTOR_ONE
    }
}

/// A kind of token nobody reported adds nothing, but a request that reports none
/// at all did not cost nothing. Neither can input be priced when it is not known
/// how much of it came from a cache, at a tenth of the price or less.
fn priceable(tokens: &Tokens) -> Option<&Tokens> {
    let reported = [
        tokens.input,
        tokens.output,
        tokens.cache_read,
        tokens.cache_write_5m,
        tokens.cache_write_1h,
    ];
    let mixed = tokens.input_mixed.unwrap_or(0) > 0;
    (!mixed && reported.iter().any(Option::is_some)).then_some(tokens)
}

/// Exact until the last step, which rounds to the nearest billionth of a dollar,
/// halves up. `None` is a sum no request can reach.
///
/// What is rounded is the running sum after each kind, and a kind's part is how much it
/// went up by. So the parts add up to the rounded whole, whatever each of them was
/// rounded by, which is always less than one billionth.
fn amount(tokens: &Tokens, rates: &Rates, speed: Factor, area: Factor) -> Option<Cost> {
    // Rates are in 10⁻¹⁶ dollars for a token, each multiplier in millionths.
    const NANO: u128 = 10_u128.pow(16 - 9 + 6 + 6);
    let mut parts = [NanoUsd(0); 5];
    let (mut exact, mut before) = (0_u128, 0);
    for (part, (count, rate)) in parts.iter_mut().zip([
        (tokens.input, rates.input),
        (tokens.output, rates.output),
        (tokens.cache_read, rates.cache_read),
        (tokens.cache_write_5m, rates.cache_write_5m),
        (tokens.cache_write_1h, rates.cache_write_1h),
    ]) {
        let count = u128::from(count.unwrap_or(0));
        exact = exact.checked_add(count * u128::from(rate))?;
        let paid = exact.checked_mul(u128::from(speed))?;
        let paid = paid.checked_mul(u128::from(area))?;
        let nanos = i64::try_from(paid.checked_add(NANO / 2)? / NANO).ok()?;
        *part = NanoUsd(nanos - before);
        before = nanos;
    }
    Some(parts.into())
}

/// Writes a history down for [`Prices::cost_version`].
fn put(hash: &mut Sha256, timeline: &Timeline, regional: bool) {
    let mut put = |number: u64| hash.update(number.to_le_bytes());
    put(timeline.segments().len() as u64);
    for segment in timeline.segments() {
        let UtcMs(from) = segment.from;
        put(from as u64);
        for tiers in [&segment.standard, &segment.fast] {
            put(tiers.len() as u64);
            for tier in tiers {
                let rates = &tier.price.rates;
                put(tier.above);
                put(rates.input);
                put(rates.output);
                put(rates.cache_read);
                put(rates.cache_write_5m);
                put(rates.cache_write_1h);
                put(u64::from(tier.price.fast.is_some()));
                put(tier.price.fast.unwrap_or(0));
                put(premium(tier, regional));
            }
        }
    }
}

/// One of Anthropic's models by the name every spelling of it comes to: `claude-opus-5-6`
/// for `claude-opus-5-6[1m]`, a dated id, a Bedrock or a Vertex one. `None` for a name that
/// is not a Claude's, such as a gateway's own.
pub fn claude_name(name: &str) -> Option<String> {
    let offer = Offer::parse(name);
    (offer.cloud != Cloud::Other && offer.model.starts_with("claude-")).then_some(offer.model)
}
