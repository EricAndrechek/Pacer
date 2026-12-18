//! When a store has to work costs out again.

use super::*;

fn version(prices: &Prices, model: &str) -> u64 {
    prices.cost_version(&ProviderId::new("claude-code"), &ModelId::new(model))
}

/// Every name the real list can be asked for.
fn names() -> Vec<ModelId> {
    let list: Value = serde_json::from_str(LIST).unwrap();
    let rows = ["/records", "/catalog/records"]
        .map(|part| list.pointer(part).unwrap().as_array().unwrap().clone())
        .concat();
    let mut models: Vec<_> = rows
        .iter()
        .map(|row| row["model"].as_str().unwrap())
        .collect();
    models.sort_unstable();
    models.dedup();
    let spelled = |model: &&str| {
        [
            "{}",
            "{}@20260101",
            "azure_ai/{}",
            "us.anthropic.{}",
            "eu.anthropic.{}",
        ]
        .map(|form| ModelId::new(form.replace("{}", model)))
    };
    models.iter().flat_map(spelled).collect()
}

fn versions(file: &Value) -> Vec<(ModelId, u64)> {
    let prices = Prices::from(&read(file));
    let with_version = |model: ModelId| (model.clone(), version(&prices, model.as_str()));
    names().into_iter().map(with_version).collect()
}

#[test]
fn a_changed_price_changes_the_versions_of_that_model_and_no_other() {
    let list: Value = serde_json::from_str(LIST).unwrap();
    let before = versions(&list);
    let mut decided = 0;
    for part in ["/records", "/catalog/records"] {
        for index in 0..list.pointer(part).unwrap().as_array().unwrap().len() {
            let mut changed = list.clone();
            let row = &mut changed.pointer_mut(part).unwrap()[index];
            row["perMTok"]["output"] = json!(row["perMTok"]["output"].as_f64().unwrap() + 0.5);
            let model = row["model"].as_str().unwrap().to_owned();
            let after = versions(&changed);
            let moved: Vec<_> = before.iter().zip(&after).filter(|(a, b)| a != b).collect();
            for ((name, _), _) in &moved {
                assert_eq!(Offer::parse(name.as_str()).model, model);
            }
            decided += usize::from(!moved.is_empty());
            // A record that curated ones hide prices nothing, so it moves nothing.
            assert!(part != "/records" || !moved.is_empty(), "{model} {index}");
        }
    }
    assert!(decided > 100, "{decided}");
}

#[test]
fn a_version_is_about_the_prices_not_about_the_file() {
    let list: Value = serde_json::from_str(LIST).unwrap();
    let before = versions(&list);

    // Another order, newer dates, notes, fields and records for other models.
    let mut same = list.clone();
    same["records"].as_array_mut().unwrap().reverse();
    same["records"]
        .as_array_mut()
        .unwrap()
        .push(row("claude-new-9", 1.0, 0.1, "2027-01-01"));
    same["catalog"]["records"].as_array_mut().unwrap().reverse();
    same["catalog"]["checkedAt"] = json!("2027-01-01");
    same["records"][0]["note"] = json!("looked at again");
    same["anything"] = json!({ "new": true });
    assert_eq!(versions(&same), before);

    // One record cut in two at the same price says nothing new.
    let one = versions_of(&[row("claude-x", 2.0, 0.2, "2026-01-01")]);
    let mut first = row("claude-x", 2.0, 0.2, "2026-01-01");
    first["effectiveTo"] = json!("2026-03-01");
    let second = row("claude-x", 2.0, 0.2, "2026-03-01");
    assert_eq!(versions_of(&[first.clone(), second]), one);
    // At another price, or with another date, it does.
    let dearer = row("claude-x", 3.0, 0.3, "2026-03-01");
    let cut = versions_of(&[first.clone(), dearer]);
    assert_ne!(cut, one);
    first["effectiveTo"] = json!("2026-03-02");
    assert_ne!(
        versions_of(&[first, row("claude-x", 3.0, 0.3, "2026-03-02")]),
        cut
    );
}

fn versions_of(curated: &[Value]) -> u64 {
    version(&prices(curated, &[]), "claude-x")
}

#[test]
fn a_premium_that_appears_changes_the_version() {
    let plain = versions_of(&[row("claude-x", 2.0, 0.2, "2026-01-01")]);
    for field in ["regionalMultiplier", "fastMultiplier"] {
        let mut with = row("claude-x", 2.0, 0.2, "2026-01-01");
        with[field] = json!(1.1);
        assert_ne!(versions_of(&[with]), plain, "{field}");
    }
    // A model nobody has a price for, until one arrives.
    let other = row("claude-y", 2.0, 0.2, "2026-01-01");
    assert_eq!(versions_of(&[other]), versions_of(&[]));
    assert_ne!(plain, versions_of(&[]));
}

/// Stores on every machine compare these numbers, so they may not move with the
/// compiler, the platform or a refactoring. A rule that changes costs raises
/// `RULES`, and then they all do.
#[test]
fn versions_are_the_same_on_every_machine() {
    let prices = Prices::from(&PriceFile::read(LIST).unwrap());
    let version = |model| version(&prices, model);
    assert_eq!(
        [
            "claude-opus-5-5",
            "claude-haiku-5-5",
            "us.anthropic.claude-sonnet-4-5"
        ]
        .map(version),
        [
            16_312_503_530_504_243_752,
            5_344_813_472_019_361_210,
            4_450_794_760_960_620_420,
        ]
    );
    assert_eq!(version("gpt-9"), 0);
}
