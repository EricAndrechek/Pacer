//! What each kind of token cost, worked out by hand.

use super::*;

/// In billionths, in the order of [`Cost::parts`].
fn parts(prices: &Prices, request: &Request) -> [i64; 5] {
    prices.cost(request).unwrap().parts().map(|part| part.0)
}

fn tokens(counts: [u64; 5]) -> Tokens {
    let [input, output, cache_read, five_minutes, hour] = counts;
    Tokens {
        input: Some(input),
        output: Some(output),
        cache_read: Some(cache_read),
        ..writes(five_minutes, hour)
    }
}

#[test]
fn each_kind_at_its_own_rate() {
    // Opus 5.5, for a million tokens: $4 in, $20 out, $0.20 read, $5 and $8 written.
    let prices = curated();
    let counts = tokens([1_000, 2_000, 50_000, 3_000, 4_000]);
    let ordinary = request("claude-opus-5-5", "2026-10-01", counts);
    let expected = [4_000_000, 40_000_000, 10_000_000, 15_000_000, 32_000_000];
    assert_eq!(parts(&prices, &ordinary), expected);
    // The whole request is twice as dear when it is fast, and a tenth more in the US.
    let quick = fast(ordinary);
    let expected = [8_000_000, 80_000_000, 20_000_000, 30_000_000, 64_000_000];
    assert_eq!(parts(&prices, &quick), expected);
    let in_the_us = Request {
        region: Some("us".into()),
        ..quick
    };
    let expected = [8_800_000, 88_000_000, 22_000_000, 33_000_000, 70_400_000];
    assert_eq!(parts(&prices, &in_the_us), expected);
}

#[test]
fn a_long_prompt_makes_every_kind_dearer() {
    // Haiku 5.5 up to 100,000 tokens of prompt: $0.10 in, $0.50 out, $0.01 read. Over
    // that, five times as much for all of them.
    let prices = curated();
    let ask = |input, read| {
        let counts = tokens([input, 1_000, read, 0, 0]);
        request("claude-haiku-5-5", "2026-12-18", counts)
    };
    let short = parts(&prices, &ask(10_000, 90_000));
    assert_eq!(short, [1_000_000, 500_000, 900_000, 0, 0]);
    let long = parts(&prices, &ask(10_000, 90_001));
    assert_eq!(long, [5_000_000, 2_500_000, 4_500_050, 0, 0]);
}

#[test]
fn what_is_rounded_is_the_whole_and_the_kinds_add_up_to_it() {
    // For one token: 0.5 in, 2.5 out, 0.1 read, 0.625 and 1 written, all in billionths.
    let prices = prices(&[row("claude-x", 0.0005, 0.0001, "2026-01-01")], &[]);
    let cost = |counts| {
        let cost = prices.cost(&request("claude-x", "2026-02-01", tokens(counts)));
        let cost = cost.unwrap();
        (cost.parts().map(|part| part.0), cost.all().0)
    };
    // 0.5, 3, 3.4, 4.025 and 5.025 after each kind. Rounded one by one they would be 6.
    assert_eq!(cost([1, 1, 4, 1, 1]), ([1, 2, 0, 1, 1], 5));
    // What was not used costs nothing, whatever is left over from the kind before.
    assert_eq!(cost([1, 0, 0, 0, 1]), ([1, 0, 0, 0, 1], 2));
    assert_eq!(cost([0, 0, 4, 0, 0]), ([0, 0, 0, 0, 0], 0));
    assert_eq!(cost([0, 0, 5, 0, 0]), ([0, 0, 1, 0, 0], 1));
}
