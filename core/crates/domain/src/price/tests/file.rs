//! Reading the published file.

use super::*;

#[test]
fn one_bad_entry_never_loses_the_list() {
    let good = row("claude-x", 2.0, 0.2, "2026-01-01");
    let with = |field: &str, value: Value| {
        let mut row = row("claude-bad", 2.0, 0.2, "2026-01-01");
        row[field] = value;
        row
    };
    let mut negative = with("note", json!("a negative rate"));
    negative["perMTok"]["input"] = json!(-1);
    let mut missing = with("note", json!("a rate missing"));
    missing["perMTok"]
        .as_object_mut()
        .unwrap()
        .remove("cacheWrite1h");
    let unreadable = [
        json!("not a record"),
        json!(null),
        json!({ "model": "claude-bad" }),
        negative,
        missing,
        with("model", json!("")),
        with("perMTok", json!("free")),
        with("effectiveFrom", json!("soon")),
        with("effectiveTo", json!("2026-01-01")),
        with("regionalMultiplier", json!(-1)),
        with("fastMultiplier", json!("twice")),
        with("tierAbovePromptTokens", json!(-5)),
        good.clone(),
    ];
    let unknown = [
        with("provider", json!("someday-cloud")),
        with("region", json!("mars")),
        with("speed", json!("batch")),
    ];
    for catalog_side in [false, true] {
        let bad = [unreadable.as_slice(), unknown.as_slice()].concat();
        let rows = [std::slice::from_ref(&good), &bad].concat();
        let file = match catalog_side {
            false => read(&file(&rows, &[])),
            true => read(&file(&[], &rows)),
        };
        assert_eq!(
            file.skipped(),
            Skipped {
                unknown: 3,
                unreadable: unreadable.len()
            }
        );
        let prices = Prices::from(&file);
        let cost = |model| total(&prices, &request(model, "2026-02-01", input(1)));
        assert_eq!(cost("claude-x"), Some(NanoUsd(2_000)));
        assert_eq!(cost("claude-bad"), None);
    }
}

#[test]
fn a_file_that_is_not_one_is_refused_whole() {
    for (text, error) in [
        ("", PriceFileError::NotAPriceFile),
        ("<html>", PriceFileError::NotAPriceFile),
        ("[]", PriceFileError::NotAPriceFile),
        (
            r#"{"asOf":"2026-06-01","records":[]}"#,
            PriceFileError::NotAPriceFile,
        ),
        (
            r#"{"schema":1,"records":[]}"#,
            PriceFileError::NotAPriceFile,
        ),
        (
            r#"{"schema":1,"asOf":"2026-06-01"}"#,
            PriceFileError::NotAPriceFile,
        ),
        (
            r#"{"schema":2,"asOf":"2026-06-01","records":[]}"#,
            PriceFileError::Newer,
        ),
    ] {
        assert_eq!(PriceFile::read(text), Err(error), "{text}");
    }
    // A broken or missing catalog costs the catalog only.
    let mut half = file(&[row("claude-x", 2.0, 0.2, "2026-01-01")], &[]);
    for catalog in [json!(null), json!("broken"), json!({ "records": 5 })] {
        half["catalog"] = catalog;
        let read = read(&half);
        assert_eq!(read.records().count(), 1);
        assert_eq!(read.checked(), None);
    }
}

#[test]
fn each_part_comes_from_the_copy_that_has_it_newer() {
    let copy = |reviewed: &str, checked: &str, rate| {
        let mut file = file(
            &[row("claude-x", rate, 0.1, "2026-01-01")],
            &[row("claude-y", rate, 0.1, "2026-01-01")],
        );
        file["asOf"] = json!(reviewed);
        file["catalog"]["checkedAt"] = json!(checked);
        read(&file)
    };
    let shipped = copy("2026-12-01", "2026-11-20", 1.0);
    let fetched = copy("2026-11-11", "2026-11-26", 2.0);
    let used = shipped.clone().newest(fetched.clone());
    assert_eq!(used, fetched.clone().newest(shipped.clone()));
    assert_eq!(used.reviewed(), shipped.reviewed());
    assert_eq!(used.checked(), fetched.checked());
    let prices = Prices::from(&used);
    let cost = |model| total(&prices, &request(model, "2026-02-01", input(1)));
    assert_eq!(cost("claude-x"), Some(NanoUsd(1_000)));
    assert_eq!(cost("claude-y"), Some(NanoUsd(2_000)));
    // Nothing read yet is older than anything.
    assert_eq!(PriceFile::default().newest(fetched.clone()), fetched);
    assert_eq!(fetched.clone().newest(PriceFile::default()), fetched);
}

#[test]
fn the_copy_in_this_build_is_whole() {
    let file = PriceFile::bundled();
    // Entries for something newer than this code are fine; broken ones are not.
    assert_eq!(file.skipped().unreadable, 0);
    assert!(file.records().count() > 200);
    assert!(file.reviewed().is_some() && file.checked().is_some());
    let prices = Prices::from(&file);
    for model in ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"] {
        let ask = request(model, "2026-12-01", input(1_000_000));
        assert!(total(&prices, &ask) > Some(NanoUsd(0)), "{model}");
    }
}

/// The catalogs carry no fast-mode multiplier, so a model with fast mode gets
/// it from a curated record, or a fast request of it has no price at all.
/// Opus 5.6's record is reviewed after the catalog row it beats.
#[test]
fn a_fast_opus_5_6_request_costs_twice_a_standard_one() {
    let prices = Prices::from(&PriceFile::bundled());
    for at in ["2026-12-21T20:00:00Z", "2026-12-23"] {
        let standard = total(&prices, &request("claude-opus-5-6", at, input(1_000_000)));
        let quick = total(
            &prices,
            &fast(request("claude-opus-5-6", at, input(1_000_000))),
        );
        assert_eq!(standard, Some(NanoUsd(4_000_000_000)), "{at}");
        assert_eq!(quick, Some(NanoUsd(8_000_000_000)), "{at}");
    }
}

/// Sonnet 5.6 is priced at Sonnet 5.5's rates from its launch day, hours
/// before the catalogs listed it. It has no fast mode, so a fast request of
/// it has no price rather than one borrowed from another model.
#[test]
fn a_sonnet_5_6_request_is_priced_from_its_launch_day() {
    let prices = Prices::from(&PriceFile::bundled());
    for at in ["2026-12-21T08:00:00Z", "2026-12-23"] {
        let standard = total(&prices, &request("claude-sonnet-5-6", at, input(1_000_000)));
        let quick = total(
            &prices,
            &fast(request("claude-sonnet-5-6", at, input(1_000_000))),
        );
        assert_eq!(standard, Some(NanoUsd(2_000_000_000)), "{at}");
        assert_eq!(quick, None, "{at}");
    }
}
