//! The same answers as the Mac app. `core/testdata/prices/` is written by the
//! Swift rules (`PriceVectorTests.swift`), which are tested on the same files.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::name::{Area, Cloud, Offer};
use super::{PriceFile, Prices};
use crate::{ProviderId, Request};

pub(super) const LIST: &str = include_str!("../../../../testdata/prices/list.json");
const REQUESTS: &str = include_str!("../../../../testdata/prices/requests.json");
const RULES: &str = include_str!("../../../../testdata/prices/rules.json");
const NAMES: &str = include_str!("../../../../testdata/prices/names.json");

fn vectors(text: &str) -> Vec<Value> {
    let vectors: Vec<Value> = serde_json::from_str(text).unwrap();
    assert!(!vectors.is_empty());
    vectors
}

/// A request with these fields, and what every request has and no price looks at.
pub(super) fn request(vector: &Value) -> Request {
    let mut fields = json!({
        "provider": "claude-code", "writer": "w1", "source": "transcript", "reader": 1,
        "request": "req_1", "done": true,
    });
    let all = fields.as_object_mut().unwrap();
    all.extend(vector.as_object().unwrap().clone());
    serde_json::from_value(fields).unwrap()
}

/// How many of `vectors` this code answers as Swift did; every other is named.
fn check(prices: &Prices, vectors: &[Value], about: &str) {
    let mut wrong = Vec::new();
    for vector in vectors {
        let expected = match &vector["nano_usd"] {
            Value::Null => None,
            cost => Some(cost.as_i64().unwrap()),
        };
        // Null is an answer. A vector without the field would prove nothing.
        assert!(vector.get("nano_usd").is_some(), "{vector}");
        let cost = prices.cost(&request(vector)).map(|cost| cost.all().0);
        if cost != expected {
            wrong.push(format!("{cost:?} instead of {vector}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{about}: {} of {} differ, first:\n{}",
        wrong.len(),
        vectors.len(),
        wrong[..wrong.len().min(5)].join("\n")
    );
}

#[test]
fn every_price_in_the_list_on_both_sides_of_every_change() {
    let prices = Prices::from(&PriceFile::read(LIST).unwrap());
    check(&prices, &vectors(REQUESTS), "the real list");
}

/// A store reprices only the models whose version is another, so a cost may never
/// change behind a version that stayed. Each record of the list is changed in each
/// way that can matter, and every request asked again.
#[test]
fn no_cost_changes_behind_a_version_that_stays() {
    let list: Value = serde_json::from_str(LIST).unwrap();
    let requests: Vec<_> = vectors(REQUESTS).iter().map(request).collect();
    let models: HashSet<_> = requests.iter().filter_map(|r| r.model.clone()).collect();
    let agent = ProviderId::new("claude-code");
    let answers = |list: &Value| {
        let prices = Prices::from(&PriceFile::read(&list.to_string()).unwrap());
        let costs: Vec<_> = requests.iter().map(|r| prices.cost(r)).collect();
        let versions: HashMap<_, _> = models
            .iter()
            .map(|m| (m, prices.cost_version(&agent, m)))
            .collect();
        (costs, versions)
    };
    let (costs, versions) = answers(&list);
    let mut costs_changed = 0;
    let records = list["records"].as_array().unwrap().len();
    for index in 0..records {
        for (field, value) in [
            (
                "perMTok",
                json!({ "input": 7, "output": 7, "cacheRead": 7, "cacheWrite5m": 7, "cacheWrite1h": 7 }),
            ),
            ("fastMultiplier", json!(3)),
            ("regionalMultiplier", json!(1.5)),
            ("effectiveTo", json!("2030-01-01")),
            ("effectiveFrom", json!("2020-01-01")),
            ("model", json!("claude-nobody")),
        ] {
            let mut changed = list.clone();
            changed["records"][index][field] = value;
            let (new_costs, new_versions) = answers(&changed);
            for ((before, after), request) in costs.iter().zip(new_costs).zip(&requests) {
                if *before != after {
                    costs_changed += 1;
                    let model = request.model.as_ref().unwrap();
                    assert_ne!(
                        versions[model], new_versions[model],
                        "{field} of {index}: {request:?}"
                    );
                }
            }
        }
    }
    assert!(costs_changed > 100, "{costs_changed}");
}

#[test]
fn every_rule_about_which_price_applies() {
    for rule in vectors(RULES) {
        let file = PriceFile::read(&rule["list"].to_string()).unwrap();
        assert_eq!(file.skipped(), Default::default(), "{}", rule["name"]);
        let about = format!("{}: {}", rule["name"], rule["proves"]);
        check(
            &Prices::from(&file),
            rule["requests"].as_array().unwrap(),
            &about,
        );
    }
}

#[test]
fn every_spelling_of_a_models_name() {
    for vector in vectors(NAMES) {
        let word = |field: &str| vector[field].as_str().unwrap();
        let expected = Offer {
            model: word("model").to_owned(),
            cloud: Cloud::named(word("cloud")).unwrap(),
            area: Area::named(word("area")).unwrap(),
        };
        assert_eq!(Offer::parse(word("name")), expected, "{vector}");
    }
}
