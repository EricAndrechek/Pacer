//! Timestral 5M against PyTorch, on 0.9's fixtures (`testdata/` beside this crate), with this
//! crate's own kernels ([`Kernels::PORTABLE`]): the network's own quantiles on each case's
//! context within 1e-3 of `max(1, |x|)`, the meter's quantiles from PyTorch's within 1e-6, and
//! the meter end to end within 0.02 points, as 0.9's Swift was held to. The checks are in
//! `pytorch/`, which the program's tests hold the kernels it chooses to as well.
//!
//! The weights are not in the repository: where they are looked for, and when a test that
//! needs them is skipped, is in `pytorch/mod.rs`.

#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)] // in what the tests share

mod pytorch;

use std::io::Write;

use pacer_domain::UtcMs;
use pacer_forecast_nets::meter;
use pacer_forecast_nets::pins::TIMESTRAL_5M;
use pacer_forecast_nets::tensor::Kernels;
use pytorch::{fixture, say};

/// What `extend_fixture.py` added to the 20 cases 0.9 had.
const ADDED: usize = 12;

fn network(test: &str) -> Option<pacer_forecast_nets::timestral::Timestral<'static>> {
    pytorch::network(test, Kernels::PORTABLE)
}

#[test]
fn the_fixture_is_of_the_pinned_weights() {
    let fixture = fixture();
    assert_eq!(
        fixture.weights,
        format!("{}@{}", TIMESTRAL_5M.repo, TIMESTRAL_5M.revision)
    );
    assert_eq!(fixture.cases.len(), 20 + ADDED);
}

/// The meter now and the context the network reads, from the readings (no network).
#[test]
fn the_context_is_the_one_pytorch_read() {
    for case in &fixture().cases {
        let start = meter::start(
            &case.readings(),
            case.window_ms,
            UtcMs(case.now),
            case.resets.map(UtcMs),
        );
        assert_eq!(start.used, case.used, "{}", case.case);
        assert_eq!(start.shape.step_ms, case.step_ms, "{}", case.case);
        assert_eq!(start.context.len(), case.context.len(), "{}", case.case);
        for (got, want) in start.context.iter().zip(&case.context) {
            match (got, want) {
                (Some(got), Some(want)) => assert!((got - want).abs() < 1e-6, "{}", case.case),
                (None, None) => {}
                _ => panic!("{}: {got:?} where PyTorch read {want:?}", case.case),
            }
        }
        if !case.flat {
            let end = UtcMs(*case.grid.last().unwrap());
            assert_eq!(
                meter::horizon_steps(UtcMs(case.now), end, case.step_ms),
                case.horizon_steps
            );
        }
    }
}

/// The arithmetic after the network, on PyTorch's own quantiles (no network): 1e-6.
#[test]
fn the_meter_from_pytorchs_quantiles() {
    let fixture = fixture();
    let (mut worst, mut checked) = (0.0f64, 0);
    for case in &fixture.cases {
        let (Some(raw), Some(levels)) = (&case.raw, &case.raw_levels) else {
            continue;
        };
        let last = case.context.last().unwrap().unwrap();
        let (got_levels, at) = meter::meter_quantiles(
            raw,
            levels,
            case.used,
            last,
            case.step_ms,
            case.horizon_steps,
            UtcMs(case.now),
            &case.grid(),
        );
        assert_eq!(Some(&got_levels), case.levels_ext.as_ref());
        for (l, level) in fixture.levels.iter().enumerate() {
            for (j, row) in at.iter().enumerate() {
                let got = meter::interp(*level, &got_levels, row);
                let want = case.quantiles[l][j];
                worst = worst.max((got - want).abs());
                // The fixture's raw outputs are rounded to 6 decimals, and the tails carried out
                // from them multiply that by a few, to under 1e-6.
                assert!(
                    (got - want).abs() <= 1e-6,
                    "{} {level} {j}: {got} vs {want}",
                    case.case
                );
            }
        }
        checked += 1;
    }
    // PyTorch's quantiles are kept for every case that is not flat.
    assert_eq!(checked, fixture.cases.iter().filter(|c| !c.flat).count());
    eprintln!("the meter from PyTorch's quantiles: worst {worst:e} points");
}

#[test]
fn the_pinned_weights_load() {
    let Some(net) = network("the_pinned_weights_load") else {
        return;
    };
    assert_eq!(net.parameters(), 5_208_960);
    assert_eq!(net.config().d_model, 192);
    assert_eq!(net.config().block_schedule.len(), 8);
    assert_eq!(net.config().quantiles(), 21);
}

/// Several variates are not held to PyTorch's numbers by any fixture, so they are refused.
#[test]
fn several_variates_are_not_offered() {
    let Some(net) = network("several_variates_are_not_offered") else {
        return;
    };
    let context = vec![1.0f32; 64];
    assert!(net.forecast(&context, 1, 2, 4).is_err());
    assert!(net.forecast(&context, 2, 1, 4).is_ok());
    assert!(net.forecast(&context, 1, 0, 4).is_err());
}

#[test]
fn the_network_answers_as_pytorch() {
    if let Some(net) = network("the_network_answers_as_pytorch") {
        pytorch::the_network_answers_as_pytorch(&net);
    }
}

#[test]
fn two_blocks_answer_as_pytorch() {
    if let Some(net) = network("two_blocks_answer_as_pytorch") {
        pytorch::two_blocks_answer_as_pytorch(&net);
    }
}

#[test]
fn the_meter_answers_as_pytorch() {
    if let Some(net) = network("the_meter_answers_as_pytorch") {
        pytorch::the_meter_answers_as_pytorch(&net);
    }
}

#[test]
fn at_the_reset() {
    if let Some(net) = network("at_the_reset") {
        pytorch::at_the_reset(&net);
    }
}

/// How long an answer takes and what it holds: `cargo test --release -p pacer-forecast-nets
/// --test timestral -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
#[allow(clippy::disallowed_methods)] // a measurement of time, on purpose
fn timings() {
    use std::time::Instant;
    let Some(net) = network("timings") else {
        return;
    };
    let before = peak_kib();
    for (name, context, horizon) in pytorch::hours_and_days() {
        for _ in 0..3 {
            net.forecast(&context, 1, 1, horizon).unwrap();
        }
        let mut times: Vec<f64> = (0..50)
            .map(|_| {
                let began = Instant::now();
                net.forecast(&context, 1, 1, horizon).unwrap();
                began.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        times.sort_by(f64::total_cmp);
        say(&format!(
            "{name}: median {:.2} ms, fastest {:.2} ms, slowest {:.2} ms",
            times[times.len() / 2],
            times[0],
            times[times.len() - 1]
        ));
    }
    let _ = writeln!(
        std::io::stderr(),
        "peak resident {:?} KiB before forecasting (weights read in), {:?} KiB after",
        before,
        peak_kib()
    );
}

/// The process's peak resident set, where the system says it.
fn peak_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}
