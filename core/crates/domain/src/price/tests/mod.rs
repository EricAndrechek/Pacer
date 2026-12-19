mod file;
mod kinds;
mod versions;

use serde_json::{Value, json};

use super::date::moment;
use super::vectors::LIST;
use super::*;

const DOLLAR: i64 = 1_000_000_000;

fn request(model: &str, at: &str, tokens: Tokens) -> Request {
    let at = moment(at).unwrap().0;
    Request {
        tokens,
        ..vectors::request(&json!({ "model": model, "at": at }))
    }
}

fn fast(request: Request) -> Request {
    Request {
        speed: Some("fast".into()),
        ..request
    }
}

fn input(count: u64) -> Tokens {
    Tokens {
        input: Some(count),
        ..Tokens::default()
    }
}

fn output(count: u64) -> Tokens {
    Tokens {
        output: Some(count),
        ..Tokens::default()
    }
}

fn reads(count: u64) -> Tokens {
    Tokens {
        cache_read: Some(count),
        ..Tokens::default()
    }
}

fn writes(five_minutes: u64, hour: u64) -> Tokens {
    Tokens {
        cache_write_5m: Some(five_minutes),
        cache_write_1h: Some(hour),
        ..Tokens::default()
    }
}

/// A row of the price file at `rate` dollars a million for input, and the usual
/// multiples of it for the rest.
fn row(model: &str, rate: f64, read: f64, from: &str) -> Value {
    json!({
        "model": model, "effectiveFrom": from,
        "perMTok": { "input": rate, "output": rate * 5.0, "cacheRead": read,
                     "cacheWrite5m": rate * 1.25, "cacheWrite1h": rate * 2.0 },
    })
}

fn file(curated: &[Value], catalog: &[Value]) -> Value {
    json!({
        "schema": 1, "asOf": "2026-06-01", "records": curated,
        "catalog": { "changedAt": "2026-06-01", "checkedAt": "2026-12-01", "records": catalog },
    })
}

fn read(file: &Value) -> PriceFile {
    PriceFile::read(&file.to_string()).unwrap()
}

fn prices(curated: &[Value], catalog: &[Value]) -> Prices {
    Prices::from(&read(&file(curated, catalog)))
}

/// The real curated prices, beside a catalog that disagrees as the catalogs once
/// did: Sonnet 5 at $3, and Sonnet 5.5 reading its cache at $0.20 to this day.
fn curated() -> Prices {
    let mut list: Value = serde_json::from_str(LIST).unwrap();
    list["catalog"]["records"] = json!([
        row("claude-sonnet-5", 3.0, 0.3, "2026-06-30"),
        row("claude-sonnet-5-5", 2.0, 0.2, "2026-09-28"),
    ]);
    Prices::from(&read(&list))
}

fn total(prices: &Prices, request: &Request) -> Option<NanoUsd> {
    prices.cost(request).map(|cost| cost.all())
}

#[track_caller]
fn costs(prices: &Prices, request: &Request, dollars: f64) {
    let expected = Some(NanoUsd((dollars * DOLLAR as f64).round() as i64));
    let about = (&request.model, request.at, &request.speed);
    assert_eq!(total(prices, request), expected, "{about:?}");
}

// ---- Worked out by hand from Anthropic's price page and release notes. The same
// cases as `CuratedPriceHistoryTests.swift` and `PriceTierVariantTests.swift`.

#[test]
fn sonnet_5_cost_two_and_ten_dollars_throughout() {
    let prices = curated();
    // Launch, its introductory time, after the rise that never came, and later.
    for day in ["2026-06-30", "2026-08-31", "2026-09-01", "2026-10-21"] {
        costs(
            &prices,
            &request("claude-sonnet-5", day, input(1_000_000)),
            2.0,
        );
        costs(
            &prices,
            &request("claude-sonnet-5", day, output(1_000_000)),
            10.0,
        );
    }
}

#[test]
fn sonnet_5_5_read_its_cache_at_20_cents_until_7_october_then_10() {
    let prices = curated();
    let ask = |at, tokens| request("claude-sonnet-5-5", at, tokens);
    for (at, dollars) in [
        ("2026-09-28", 0.20),
        ("2026-10-06T23:59:59.999Z", 0.20),
        ("2026-10-07", 0.10),
        ("2026-12-18", 0.10),
    ] {
        costs(&prices, &ask(at, reads(1_000_000)), dollars);
        // Nothing else moved.
        costs(&prices, &ask(at, input(1_000_000)), 2.0);
        costs(&prices, &ask(at, output(1_000_000)), 10.0);
        costs(&prices, &ask(at, writes(1_000_000, 0)), 2.5);
        costs(&prices, &ask(at, writes(0, 1_000_000)), 4.0);
    }
}

#[test]
fn opus_4_7_had_a_fast_mode_from_12_may_to_24_july() {
    let prices = curated();
    let ask = |day, tokens| fast(request("claude-opus-4-7", day, tokens));
    costs(&prices, &ask("2026-06-01", input(1_000_000)), 30.0);
    costs(&prices, &ask("2026-05-12", output(1_000_000)), 150.0);
    for day in ["2026-04-20", "2026-05-11", "2026-07-24", "2026-08-01"] {
        assert_eq!(prices.cost(&ask(day, input(1_000))), None, "{day}");
        let ordinary = request("claude-opus-4-7", day, input(1_000_000));
        costs(&prices, &ordinary, 5.0);
    }
}

#[test]
fn opus_4_6_fast_mode_cost_more_over_200k_only_at_its_launch() {
    let prices = curated();
    let long = || input(250_000);
    let ask = |day, tokens| fast(request("claude-opus-4-6", day, tokens));
    assert_eq!(prices.cost(&ask("2026-02-06", input(1_000))), None);
    assert_eq!(prices.cost(&ask("2026-06-29", input(1_000))), None);
    // At launch $30 and $150, and $60, $225 and $6 for cache reads over 200k.
    costs(&prices, &ask("2026-02-10", input(100_000)), 3.0);
    costs(&prices, &ask("2026-02-10", output(1_000_000)), 150.0);
    costs(&prices, &ask("2026-02-10", long()), 15.0);
    let mixed = Tokens {
        input: Some(100),
        output: Some(1_000_000),
        ..reads(250_000)
    };
    costs(&prices, &ask("2026-02-10", mixed), 0.006 + 225.0 + 1.5);
    // Then $30 at any size, while the ordinary price still had its higher tier.
    costs(&prices, &ask("2026-03-01", long()), 7.5);
    let ordinary = |day| request("claude-opus-4-6", day, long());
    costs(&prices, &ordinary("2026-03-01"), 2.5);
    costs(&prices, &ordinary("2026-04-10"), 1.25);
    costs(&prices, &ask("2026-04-10", input(1_000_000)), 30.0);
}

#[test]
fn sonnet_4_and_4_5_cost_double_over_200k_until_30_april() {
    let prices = curated();
    let ask = |model, day| request(model, day, input(250_000));
    for (model, day, dollars) in [
        ("claude-sonnet-4", "2025-07-01", 0.75),
        ("claude-sonnet-4", "2025-08-12", 1.5),
        ("claude-sonnet-4", "2026-04-29", 1.5),
        ("claude-sonnet-4", "2026-05-01", 0.75),
        ("claude-sonnet-4-5", "2026-04-29", 1.5),
        ("claude-sonnet-4-5", "2026-05-01", 0.75),
    ] {
        costs(&prices, &ask(model, day), dollars);
    }
}

#[test]
fn haiku_5_5_costs_five_times_as_much_over_100k_on_every_token() {
    let prices = curated();
    let ask = |tokens| request("claude-haiku-5-5", "2026-10-15", tokens);
    costs(&prices, &ask(input(100_000)), 0.01);
    costs(&prices, &ask(input(100_001)), 0.050_000_5);
    // 9k input, 80k reads, 10k written: 99k. Two thousand more input: over.
    let tokens = |input| Tokens {
        input: Some(input),
        output: Some(1_000),
        cache_write_5m: Some(10_000),
        ..reads(80_000)
    };
    costs(
        &prices,
        &ask(tokens(9_000)),
        0.0009 + 0.0005 + 0.0008 + 0.00125,
    );
    costs(
        &prices,
        &ask(tokens(11_000)),
        0.0055 + 0.0025 + 0.004 + 0.00625,
    );
}

#[test]
fn mythos_preview_costs_25_and_125() {
    let prices = curated();
    let ask = |tokens| request("claude-mythos-preview", "2026-05-01", tokens);
    costs(&prices, &ask(input(1_000_000)), 25.0);
    costs(&prices, &ask(output(1_000_000)), 125.0);
    costs(&prices, &ask(writes(1_000_000, 0)), 31.25);
    costs(&prices, &ask(writes(0, 1_000_000)), 50.0);
    costs(&prices, &ask(reads(1_000_000)), 2.5);
}

#[test]
fn fast_mode_doubles_opus_5_5_on_every_kind_and_the_us_adds_a_tenth() {
    let prices = curated();
    let tokens = Tokens {
        input: Some(1_000),
        output: Some(2_000),
        cache_read: Some(50_000),
        ..writes(3_000, 4_000)
    };
    let quick = fast(request("claude-opus-5-5", "2026-10-01", tokens));
    let dollars = 0.008 + 0.08 + 0.02 + 0.03 + 0.064;
    costs(&prices, &quick, dollars);
    let in_the_us = Request {
        region: Some("us".into()),
        ..quick
    };
    costs(&prices, &in_the_us, dollars * 1.1);
    // Bedrock's US endpoint, which these prices do not list, costs the same tenth.
    let name = "us.anthropic.claude-opus-5-5-v1:0";
    costs(&prices, &request(name, "2026-10-01", input(1_000_000)), 4.4);
}

// ---- What has no price

#[test]
fn what_is_not_known_is_never_zero() {
    let prices = curated();
    let known = request("claude-opus-5-5", "2026-10-01", input(1));
    assert_eq!(total(&prices, &known), Some(NanoUsd(4_000)));
    assert_eq!(Prices::default().cost(&known), None);
    for (request, why) in [
        (
            Request {
                model: None,
                ..known.clone()
            },
            "no model",
        ),
        (request("gpt-9", "2026-10-01", input(1)), "another model"),
        (
            request("claude-opus-5-5", "2026-10-01", Tokens::default()),
            "no counts",
        ),
        (
            request(
                "claude-opus-5-5",
                "2026-10-01",
                Tokens {
                    input_mixed: Some(9),
                    ..output(5)
                },
            ),
            "input that may have been cached",
        ),
    ] {
        assert_eq!(prices.cost(&request), None, "{why}");
    }
    // Reported as nothing is another matter.
    let empty = request("claude-opus-5-5", "2026-10-01", input(0));
    assert_eq!(total(&prices, &empty), Some(NanoUsd(0)));
}

#[test]
fn a_fraction_of_a_billionth_rounds_to_the_nearest_half_up() {
    // $0.0005 a million is half a billionth for one token.
    let prices = prices(&[row("claude-x", 0.0005, 0.0001, "2026-01-01")], &[]);
    let cost = |tokens| total(&prices, &request("claude-x", "2026-02-01", tokens));
    assert_eq!(cost(input(1)), Some(NanoUsd(1)));
    assert_eq!(cost(input(2)), Some(NanoUsd(1)));
    assert_eq!(cost(reads(4)), Some(NanoUsd(0)));
    // Summed first, rounded once: 0.4 + 0.1 is a half.
    let both = Tokens {
        input: Some(1),
        ..reads(4)
    };
    assert_eq!(cost(both), Some(NanoUsd(1)));
}

#[test]
fn numbers_no_request_can_have_are_refused_not_wrapped() {
    let mut dear = row("claude-x", 20_000.0, 1.0, "2026-01-01");
    dear["fastMultiplier"] = json!(100);
    let prices = prices(&[dear], &[]);
    let absurd = fast(request("claude-x", "2026-02-01", input(u64::MAX)));
    assert_eq!(prices.cost(&absurd), None);
}
