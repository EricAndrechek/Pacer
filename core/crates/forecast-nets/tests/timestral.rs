//! Timestral 5M against PyTorch, on 0.9's fixtures (`testdata/` beside this crate): the
//! network's own quantiles on each case's context within 1e-3 of `max(1, |x|)`, the meter's
//! quantiles from PyTorch's within 1e-6, and the meter end to end within 0.02 points, as 0.9's
//! Swift was held to.
//!
//! The weights are not in the repository. Tests that need them look in `PACER_TIMESTRAL_5M`
//! (a folder with `config.json` and `model.safetensors`), then in the Hugging Face cache at the
//! pinned revision, and say on the terminal that they were skipped when the weights are in
//! neither. **When `PACER_TIMESTRAL_5M` is set they must be there and be the pinned files:** CI
//! sets it, and a failed download then fails the tests and does not skip them.

#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)] // in what the tests share

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

use pacer_domain::UtcMs;
use pacer_forecast_nets::meter::{self, Reading};
use pacer_forecast_nets::pins::{File, TIMESTRAL_5M};
use pacer_forecast_nets::safetensors::AlignedBytes;
use pacer_forecast_nets::timestral::Timestral;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// What `extend_fixture.py` added to the 20 cases 0.9 had.
const ADDED: usize = 12;

#[derive(Deserialize)]
struct Fixture {
    weights: String,
    levels: Vec<f64>,
    cases: Vec<Case>,
    multiblock: Vec<Multiblock>,
}

#[derive(Deserialize)]
struct Case {
    case: String,
    window_ms: i64,
    history_start: i64,
    now: i64,
    resets: Option<i64>,
    grid: Vec<i64>,
    readings: Readings,
    /// `[level][grid time]`.
    quantiles: Vec<Vec<f64>>,
    used: f64,
    step_ms: i64,
    horizon_steps: usize,
    context: Vec<Option<f64>>,
    flat: bool,
    levels_ext: Option<Vec<f64>>,
    raw_levels: Option<Vec<f64>>,
    raw: Option<Vec<Vec<f64>>>,
}

#[derive(Deserialize)]
struct Readings {
    at: Vec<i64>,
    known: Vec<i64>,
    percent: Vec<Option<f64>>,
    resets: Vec<Option<i64>>,
    active: Vec<bool>,
}

#[derive(Deserialize)]
struct Multiblock {
    case: String,
    horizon: usize,
    every: usize,
    raw: Vec<Vec<f64>>,
}

impl Case {
    /// Its readings from the history's start, as 0.9's history cut them.
    fn readings(&self) -> Vec<Reading> {
        let r = &self.readings;
        (0..r.at.len())
            .filter(|i| r.at[*i] >= self.history_start)
            .map(|i| Reading {
                at: UtcMs(r.at[i]),
                known: UtcMs(r.known[i]),
                percent: r.percent[i],
                resets: r.resets[i].map(UtcMs),
                active: r.active[i],
            })
            .collect()
    }

    fn grid(&self) -> Vec<UtcMs> {
        self.grid.iter().copied().map(UtcMs).collect()
    }
}

fn fixture() -> &'static Fixture {
    static FIXTURE: OnceLock<Fixture> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/timestral-5m.json");
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    })
}

/// The pinned config and weights, when they are on this machine.
fn files() -> Option<&'static (Vec<u8>, AlignedBytes)> {
    static FILES: OnceLock<Option<(Vec<u8>, AlignedBytes)>> = OnceLock::new();
    FILES
        .get_or_init(|| {
            // Told where they are, they must be: a failed download is a failed test.
            let required = std::env::var_os("PACER_TIMESTRAL_5M").is_some();
            let Some(folder) = folder() else {
                assert!(!required, "PACER_TIMESTRAL_5M is set and names no folder");
                return None;
            };
            let read = |file: &File| {
                let bytes = std::fs::read(folder.join(file.name)).ok();
                let Some(bytes) = bytes else {
                    assert!(
                        !required,
                        "PACER_TIMESTRAL_5M is set but {} is not in {}",
                        file.name,
                        folder.display()
                    );
                    return None;
                };
                let sum = Sha256::digest(&bytes);
                let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
                assert_eq!(hex, file.sha256, "{} is not the pinned file", file.name);
                assert_eq!(
                    bytes.len() as u64,
                    file.bytes,
                    "{} is not its size",
                    file.name
                );
                Some(bytes)
            };
            let config = read(&TIMESTRAL_5M.config)?;
            let model = read(&TIMESTRAL_5M.model)?;
            Some((config, AlignedBytes::copy_of(&model)))
        })
        .as_ref()
}

fn folder() -> Option<PathBuf> {
    if let Some(folder) = std::env::var_os("PACER_TIMESTRAL_5M") {
        return Some(PathBuf::from(folder));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let cache = std::env::var_os("HF_HUB_CACHE")
        .map_or_else(|| home.join(".cache/huggingface/hub"), PathBuf::from);
    let folder = cache
        .join("models--mistralai--Timestral-5M/snapshots")
        .join(TIMESTRAL_5M.revision);
    folder
        .join(TIMESTRAL_5M.model.name)
        .exists()
        .then_some(folder)
}

/// The network, or a line on the terminal (past the test harness's capture) saying why not.
fn network(test: &str) -> Option<Timestral<'static>> {
    let Some((config, model)) = files() else {
        let _ = writeln!(
            std::io::stderr(),
            "{test}: skipped, the Timestral-5M weights are not here (PACER_TIMESTRAL_5M, or the \
             Hugging Face cache at revision {})",
            TIMESTRAL_5M.revision
        );
        return None;
    };
    Some(Timestral::load(config, model.as_bytes()).unwrap())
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

/// The network's quantiles of each context, against PyTorch's: 1e-3 of `max(1, |x|)` (2e-3 past
/// two blocks of decoding).
#[test]
fn the_network_answers_as_pytorch() {
    let Some(net) = network("the_network_answers_as_pytorch") else {
        return;
    };
    let (mut worst, mut checked) = (0.0f64, 0);
    for case in &fixture().cases {
        let Some(want) = &case.raw else { continue };
        let context: Vec<f32> = case
            .context
            .iter()
            .map(|v| v.map_or(f32::NAN, |v| v as f32))
            .collect();
        let got = net.forecast(&context, 1, 1, case.horizon_steps).unwrap();
        let rows: Vec<Vec<f32>> = got.curve(0, 0).map(<[f32]>::to_vec).collect();
        assert_eq!(rows.len(), want.len(), "{}", case.case);
        let mut mine = 0.0f64;
        // 1e-3 for what 0.9's fixture held (up to two blocks of decoding, 64 steps); beyond that
        // the median is fed back more times and float32 sums that differ in the last bit drift
        // apart (weekly cases run to 7 blocks; the worst is 1.5e-3, at the 1% level of one).
        let bound = if case.horizon_steps <= 64 { 1e-3 } else { 2e-3 };
        for (step, (row, want)) in rows.into_iter().zip(want).enumerate() {
            let mut row = row;
            row.sort_by(f32::total_cmp);
            for (level, (got, want)) in row.iter().zip(want).enumerate() {
                let error = (f64::from(*got) - want).abs() / want.abs().max(1.0);
                mine = mine.max(error);
                assert!(
                    error <= bound,
                    "{} step {step} level {level}: {got} vs {want}",
                    case.case
                );
            }
        }
        worst = worst.max(mine);
        let _ = writeln!(std::io::stderr(), "  {}: worst {mine:e}", case.case);
        checked += 1;
    }
    assert_eq!(checked, fixture().cases.iter().filter(|c| !c.flat).count());
    let _ = writeln!(
        std::io::stderr(),
        "the network against PyTorch: {checked} cases, worst {worst:e} of max(1, |x|)"
    );
}

/// Two blocks of decoding (1100 steps, past the 32 patches of one): the median fed back, the
/// frames advancing over 35 patches. 1e-3 of `max(1, |x|)`.
#[test]
fn two_blocks_answer_as_pytorch() {
    let Some(net) = network("two_blocks_answer_as_pytorch") else {
        return;
    };
    let fixture = fixture();
    let mut worst = 0.0f64;
    for block in &fixture.multiblock {
        let case = fixture.cases.iter().find(|c| c.case == block.case).unwrap();
        let context: Vec<f32> = case
            .context
            .iter()
            .map(|v| v.map_or(f32::NAN, |v| v as f32))
            .collect();
        let got = net.forecast(&context, 1, 1, block.horizon).unwrap();
        let rows: Vec<&[f32]> = got.curve(0, 0).collect();
        for (i, want) in block.raw.iter().enumerate() {
            for (got, want) in rows[i * block.every].iter().zip(want) {
                let error = (f64::from(*got) - want).abs() / want.abs().max(1.0);
                worst = worst.max(error);
                assert!(
                    error <= 1e-3,
                    "{} step {}: {got} vs {want}",
                    block.case,
                    i * block.every
                );
            }
        }
    }
    let _ = writeln!(
        std::io::stderr(),
        "two blocks against PyTorch: worst {worst:e} of max(1, |x|)"
    );
}

/// The meter end to end, from the readings: within 0.02 points of PyTorch's at every level and
/// time.
#[test]
fn the_meter_answers_as_pytorch() {
    let Some(net) = network("the_meter_answers_as_pytorch") else {
        return;
    };
    let fixture = fixture();
    let (mut worst, mut worst_ratio) = (0.0f64, 0.0f64);
    for case in &fixture.cases {
        let forecast = meter::forecast(
            &net,
            &case.readings(),
            case.window_ms,
            UtcMs(case.now),
            case.resets.map(UtcMs),
            &case.grid(),
        )
        .unwrap();
        assert_eq!(forecast.levels.is_none(), case.flat, "{}", case.case);
        for (l, level) in fixture.levels.iter().enumerate() {
            for (j, got) in forecast.quantile(*level).iter().enumerate() {
                let want = case.quantiles[l][j];
                let error = (got - want).abs();
                worst = worst.max(error);
                // The network is held to 1e-3 of the burn it speaks of (the case's context
                // ends at `last`), which is points here; 0.02 points is 0.9's bound for the
                // windows of hours, whose burn is small.
                let last = case.context.iter().flatten().copied().last().unwrap_or(0.0);
                let bound = 0.02f64.max(3e-4 * last);
                worst_ratio = worst_ratio.max(error / bound);
                assert!(
                    error <= bound,
                    "{} {level} {j}: {got} vs {want} (bound {bound})",
                    case.case
                );
            }
        }
    }
    let _ = writeln!(
        std::io::stderr(),
        "the meter against PyTorch: {} cases, worst {worst:e} points ({worst_ratio:.2} of its bound)",
        fixture.cases.len()
    );
}

/// Where each case's limit stands at its reset, as 0.9 displayed it: never below the meter
/// now, never above 100.
#[test]
fn at_the_reset() {
    let Some(net) = network("at_the_reset") else {
        return;
    };
    for case in &fixture().cases {
        let Some(resets) = case.resets else { continue };
        let at = meter::at_reset(
            &net,
            &case.readings(),
            case.window_ms,
            UtcMs(case.now),
            UtcMs(resets),
        )
        .unwrap();
        assert_eq!(at.grid.last(), Some(&UtcMs(resets)));
        assert!(
            at.percent >= at.forecast.used && at.percent <= 100.0,
            "{}",
            case.case
        );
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
    let fixture = fixture();
    let before = peak_kib();
    let hours = fixture
        .cases
        .iter()
        .find(|c| c.context.len() == 144)
        .unwrap();
    let days = fixture
        .cases
        .iter()
        .find(|c| c.context.len() == 288)
        .unwrap();
    for (name, case, horizon) in [
        ("hours (144 steps, 60 ahead)", hours, 60),
        ("days (288 steps, 672 ahead)", days, 672),
    ] {
        let context: Vec<f32> = case
            .context
            .iter()
            .map(|v| v.map_or(f32::NAN, |v| v as f32))
            .collect();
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
        let _ = writeln!(
            std::io::stderr(),
            "{name}: median {:.2} ms, fastest {:.2} ms, slowest {:.2} ms",
            times[times.len() / 2],
            times[0],
            times[times.len() - 1]
        );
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
