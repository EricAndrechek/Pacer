//! How Pacer is used, once a day: what it runs on, which parts of it are on, and what the
//! day before came to. Every field is a number, a yes or no, or a word of [`crate::words`].

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::price::Prices;
use pacer_domain::{Day, ModelId, Usage};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::bands;
use crate::machine::Machine;
use crate::tally::Tally;
use crate::words::{Command, Installed, Plan, Source, Version};

/// Of a day. Whoever uses more has the rest in one sum.
const MOST_MODELS: usize = 12;

/// Something that happened, by its name in PostHog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub name: String,
    pub properties: Map<String, Value>,
}

/// Which parts of Pacer are on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Parts {
    pub service: bool,
    pub readings_plugin: bool,
    pub agents_plugin: bool,
    pub statusline_step: bool,
    pub background_requests: bool,
    pub limits_online: bool,
    pub prices_online: bool,
    pub automatic_updates: bool,
    /// The other switch, for crash reports and performance.
    pub crash_reports: bool,
}

/// What the store and the settings say. The rest is in the [`Tally`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Daily {
    /// The last whole day here, which the numbers are of.
    #[serde(serialize_with = "day")]
    pub day: Day,
    pub installed: Installed,
    pub parts: Parts,
    pub plans: BTreeSet<Plan>,
    pub sources: BTreeSet<Source>,
    /// How many accounts, sessions and projects something was used by on that day.
    #[serde(serialize_with = "roughly")]
    pub accounts: usize,
    #[serde(serialize_with = "roughly")]
    pub sessions: usize,
    #[serde(serialize_with = "roughly")]
    pub projects: usize,
    /// How many models were used on that day that have no price, counted by their names as
    /// the list has them: Pacer 0.9's `data.unpriced_model`, which counts each model that
    /// turns up without one. Exact, as it is a few at most, and no name is told.
    pub unpriced_models: usize,
    /// In megabytes.
    #[serde(serialize_with = "as_power_of_two")]
    pub store_mb: u64,
    #[serde(skip)]
    pub models: Vec<OfModel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OfModel {
    pub model: Model,
    pub usage: Usage,
}

/// A model in our own price list, by the name it has there, or `other`: a gateway can call
/// its models whatever it likes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Model(String);

impl Model {
    pub fn of(list: &Prices, model: Option<&ModelId>) -> Self {
        let name = model.and_then(|model| list.name(model));
        Self(name.unwrap_or("other").to_owned())
    }

    fn other() -> Self {
        Self("other".to_owned())
    }

    #[cfg(test)]
    pub fn named(name: &str) -> Self {
        Self(name.to_owned())
    }
}

fn day<S: Serializer>(day: &Day, to: S) -> Result<S::Ok, S::Error> {
    to.collect_str(day)
}

fn roughly<S: Serializer>(number: &usize, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_u64(bands::count(*number))
}

fn as_power_of_two<S: Serializer>(number: &u64, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_u64(bands::power_of_two(*number))
}

/// The same model by several names is one, and the most used come first.
fn added_up(models: &[OfModel]) -> Vec<OfModel> {
    let mut by_name: BTreeMap<Model, Usage> = BTreeMap::new();
    for of in models {
        by_name.entry(of.model.clone()).or_default().add(&of.usage);
    }
    let in_order = |by_name: BTreeMap<Model, Usage>| {
        let all = by_name.into_iter();
        let mut all: Vec<_> = all.map(|(model, usage)| OfModel { model, usage }).collect();
        all.sort_by_key(|of| Reverse(of.usage.tokens.all()));
        all
    };
    let mut all = in_order(by_name);
    if all.len() <= MOST_MODELS {
        return all;
    }
    let rest = all.split_off(MOST_MODELS - 1);
    let mut by_name: BTreeMap<_, _> = all.into_iter().map(|of| (of.model, of.usage)).collect();
    for of in rest {
        by_name.entry(Model::other()).or_default().add(&of.usage);
    }
    in_order(by_name)
}

/// The messages of one day: one for all of it, and one for each model.
pub fn events(daily: &Daily, tally: &Tally, machine: &Machine, version: &Version) -> Vec<Event> {
    let models = added_up(&daily.models);
    let mut all = Usage::default();
    models.iter().for_each(|of| all.add(&of.usage));
    // `pacer gate` says 10 when work is to pause.
    let pauses = tally.commands.get(&Command::of("gate"));
    let pauses = pauses.and_then(|codes| codes.get(&10)).copied();
    let times = tally.times.iter();
    let times: BTreeMap<_, _> = times.map(|(what, it)| (what.word(), it.told())).collect();
    let counted = json!({
        "commands": tally.commands,
        "pauses": { "made": pauses.unwrap_or(0), "ended": tally.pauses },
        "daemon_starts": tally.starts,
        "models": models.len(),
    });
    // Usage and performance have a switch each, and this needs both.
    let performance = match daily.parts.crash_reports {
        true => json!({
            "times_ms": times,
            "memory_mb": tally.memory.map(|(now, _)| now),
            "memory_most_mb": tally.memory.map(|(_, most)| most),
            "crashes": tally.crashes,
        }),
        false => Value::Null,
    };
    let event = |name: &str, parts: [Value; 3], usage: &Usage| {
        let system = json!({
            "$lib": "pacer-core",
            "$lib_version": version.text(),
            "$os": machine.system(),
            // No profile of a person, and no place looked up by where it came from.
            "$process_person_profile": false,
            "$ip": null,
            "$geoip_disable": true,
            "version": version.text(),
        });
        let all = [system, json_of(machine), used(usage)].into_iter();
        let all = all.chain(parts).filter_map(|part| match part {
            Value::Object(fields) => Some(fields),
            _ => None,
        });
        Event {
            name: name.to_owned(),
            properties: all.flatten().collect(),
        }
    };
    let day = [json_of(daily), counted, performance];
    let mut events = vec![event("core_daily", day, &all)];
    let day = daily.day.to_string();
    events.extend(models.iter().map(|of| {
        let model = json!({ "day": day, "model": of.model.0 });
        let parts = [model, Value::Null, Value::Null];
        event("core_daily_model", parts, &of.usage)
    }));
    events
}

fn json_of(value: &impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or_default()
}

/// As they are: two people's sums are added up, and a band cannot be.
fn used(usage: &Usage) -> Value {
    let tokens = &usage.tokens;
    json!({
        "requests": usage.requests,
        "tokens_input": tokens.input.sum,
        "tokens_output": tokens.output.sum,
        "tokens_thinking": tokens.thinking.sum,
        "tokens_cache_read": tokens.cache_read.sum,
        "tokens_cache_write_5m": tokens.cache_write_5m.sum,
        "tokens_cache_write_1h": tokens.cache_write_1h.sum,
        "tokens_input_mixed": tokens.input_mixed.sum,
        // To the cent. A bill is nobody's to add up to the last digit.
        "cost_usd": (usage.cost.all().0 as f64 / 1e7).round() / 100.0,
        "requests_without_price": usage.unpriced,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{a_daily, a_machine, usage};

    fn told(daily: &Daily, tally: &Tally) -> Vec<Event> {
        let version = Version::read("0.1.0").unwrap();
        events(daily, tally, &a_machine(), &version)
    }

    #[test]
    fn a_day_is_one_message_and_one_for_each_model() {
        let events = told(&a_daily(), &Tally::default());
        let names: Vec<_> = events.iter().map(|event| event.name.as_str()).collect();
        assert_eq!(
            names,
            ["core_daily", "core_daily_model", "core_daily_model"]
        );
        let all = &events[0].properties;
        assert_eq!(all["day"], "2026-12-18");
        assert_eq!(all["requests"], 5);
        assert_eq!(all["cost_usd"], 1.25);
        assert_eq!(all["distribution"], "debian");
        assert_eq!(all["sessions"], 20);
        assert_eq!(all["store_mb"], 128);
        assert_eq!(all["unpriced_models"], 1);
        assert_eq!(all["parts"]["service"], true);
        assert_eq!(all["plans"], json!(["Ultra"]));
        let of_models = [&events[1].properties, &events[2].properties];
        assert_eq!(
            of_models.map(|it| it["model"].clone()),
            ["claude-opus-5-5", "other"]
        );
        assert_eq!(of_models.map(|it| it["requests"].clone()), [3, 2]);
        // PostHog is to make nobody of it.
        assert_eq!(all["$process_person_profile"], false);
        assert_eq!(all["$geoip_disable"], true);
        assert_eq!(all["$ip"], Value::Null);
    }

    #[test]
    fn performance_needs_the_other_switch_too() {
        let mut tally = Tally::default();
        tally.time(crate::words::Timed::of("gate"), 5);
        let mut daily = a_daily();
        for on in [true, false] {
            daily.parts.crash_reports = on;
            let all = &told(&daily, &tally)[0].properties;
            for name in ["times_ms", "memory_mb", "memory_most_mb", "crashes"] {
                assert_eq!(all.contains_key(name), on, "{name}");
            }
            assert_eq!(all["parts"]["crash_reports"], on);
        }
    }

    #[test]
    fn the_same_model_by_two_names_is_one_and_many_are_summed_up() {
        let mut daily = a_daily();
        let of = |name: &str, requests| OfModel {
            model: Model(name.to_owned()),
            usage: usage(requests),
        };
        daily.models = vec![of("one", 1), of("other", 5), of("one", 2)];
        let events = told(&daily, &Tally::default());
        let models: Vec<_> = events[1..]
            .iter()
            .map(|it| it.properties["model"].clone())
            .collect();
        assert_eq!(models, ["other", "one"]);

        let many = (1..=30).map(|number| of(&format!("model-{number}"), number));
        daily.models = many.collect();
        let events = told(&daily, &Tally::default());
        assert_eq!(events.len(), 1 + MOST_MODELS);
        // The few that are used least are more together than any alone.
        assert_eq!(events[1].properties["model"], "other");
        let sum: u64 = events[1..]
            .iter()
            .filter_map(|it| it.properties["requests"].as_u64())
            .sum();
        assert_eq!(Some(sum), events[0].properties["requests"].as_u64());
    }

    #[test]
    fn only_names_from_the_price_list_are_said() {
        let file = include_str!("../../../../site/public/price-history.json");
        let file = pacer_domain::price::PriceFile::read(file).unwrap();
        let list = Prices::from(&file);
        for (model, expected) in [
            (Some("claude-opus-5-5"), "claude-opus-5-5"),
            (Some("claude-opus-5-5[1m]"), "claude-opus-5-5"),
            (Some("us.anthropic.claude-opus-5-5-v1:0"), "claude-opus-5-5"),
            (Some("acme-secret-model"), "other"),
            (Some("alice@acme.example"), "other"),
            (None, "other"),
        ] {
            let model = model.map(ModelId::new);
            assert_eq!(Model::of(&list, model.as_ref()).0, expected, "{model:?}");
        }
    }
}
