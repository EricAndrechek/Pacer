//! Timestral 5M against PyTorch, on 0.9's fixtures (`testdata/` beside this crate's `src/`), for
//! any kernels: this crate's tests hold [`Kernels::PORTABLE`] to them, and the program's
//! (`crates/pacer/tests/nets.rs`, which takes this file in by its path) the kernels it
//! chooses for the machine. Every kernel is held to PyTorch's numbers, never to another
//! kernel's bits.
//!
//! The weights are not in the repository. They are looked for in `PACER_TIMESTRAL_5M` (a folder
//! with `config.json` and `model.safetensors`), then in the Hugging Face cache at the pinned
//! revision, and a test says on the terminal that it was skipped when they are in neither.
//! **When `PACER_TIMESTRAL_5M` is set they must be there and be the pinned files:** CI sets it,
//! and a failed download then fails the tests and does not skip them.

#![allow(dead_code)] // each of the two test crates uses a part
#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)] // in what the tests share

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

use pacer_domain::UtcMs;
use pacer_forecast_nets::meter::{self, Reading};
use pacer_forecast_nets::pins::{File, TIMESTRAL_5M};
use pacer_forecast_nets::safetensors::AlignedBytes;
use pacer_forecast_nets::tensor::Kernels;
use pacer_forecast_nets::timestral::Timestral;
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
pub struct Fixture {
    pub weights: String,
    pub levels: Vec<f64>,
    pub cases: Vec<Case>,
    pub multiblock: Vec<Multiblock>,
}

#[derive(Deserialize)]
pub struct Case {
    pub case: String,
    pub window_ms: i64,
    pub history_start: i64,
    pub now: i64,
    pub resets: Option<i64>,
    pub grid: Vec<i64>,
    pub readings: Readings,
    /// `[level][grid time]`.
    pub quantiles: Vec<Vec<f64>>,
    pub used: f64,
    pub step_ms: i64,
    pub horizon_steps: usize,
    pub context: Vec<Option<f64>>,
    pub flat: bool,
    pub levels_ext: Option<Vec<f64>>,
    pub raw_levels: Option<Vec<f64>>,
    pub raw: Option<Vec<Vec<f64>>>,
}

#[derive(Deserialize)]
pub struct Readings {
    pub at: Vec<i64>,
    pub known: Vec<i64>,
    pub percent: Vec<Option<f64>>,
    pub resets: Vec<Option<i64>>,
    pub active: Vec<bool>,
}

#[derive(Deserialize)]
pub struct Multiblock {
    pub case: String,
    pub horizon: usize,
    pub every: usize,
    pub raw: Vec<Vec<f64>>,
}

impl Case {
    /// Its readings from the history's start, as 0.9's history cut them.
    pub fn readings(&self) -> Vec<Reading> {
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

    pub fn grid(&self) -> Vec<UtcMs> {
        self.grid.iter().copied().map(UtcMs).collect()
    }

    /// What the network reads: NaN where nothing was.
    pub fn series(&self) -> Vec<f32> {
        self.context
            .iter()
            .map(|v| v.map_or(f32::NAN, |v| v as f32))
            .collect()
    }
}

pub fn fixture() -> &'static Fixture {
    static FIXTURE: OnceLock<Fixture> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        serde_json::from_slice(include_bytes!("../../testdata/timestral-5m.json")).unwrap()
    })
}

/// The pinned config and weights, when they are on this machine.
pub fn files() -> Option<&'static (Vec<u8>, AlignedBytes)> {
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

/// The network with these kernels, or a line on the terminal (past the test harness's
/// capture) saying why not.
pub fn network(test: &str, kernels: Kernels) -> Option<Timestral<'static>> {
    let Some((config, model)) = files() else {
        say(&format!(
            "{test}: skipped, the Timestral-5M weights are not here (PACER_TIMESTRAL_5M, or the \
             Hugging Face cache at revision {})",
            TIMESTRAL_5M.revision
        ));
        return None;
    };
    Some(
        Timestral::load(config, model.as_bytes())
            .unwrap()
            .with_kernels(kernels),
    )
}

/// On the terminal, past the harness's capture.
pub fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// The network's quantiles of each context, against PyTorch's: 1e-3 of `max(1, |x|)` (2e-3 past
/// two blocks of decoding). The worst, as a part of `max(1, |x|)`.
pub fn the_network_answers_as_pytorch(net: &Timestral<'_>) -> f64 {
    let (mut worst, mut checked) = (0.0f64, 0);
    for case in &fixture().cases {
        let Some(want) = &case.raw else { continue };
        let got = net
            .forecast(&case.series(), 1, 1, case.horizon_steps)
            .unwrap();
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
                    "{} with {} step {step} level {level}: {got} vs {want}",
                    case.case,
                    net.kernels().name
                );
            }
        }
        worst = worst.max(mine);
        say(&format!("  {}: worst {mine:e}", case.case));
        checked += 1;
    }
    assert_eq!(checked, fixture().cases.iter().filter(|c| !c.flat).count());
    say(&format!(
        "the network with {} against PyTorch: {checked} cases, worst {worst:e} of max(1, |x|)",
        net.kernels().name
    ));
    worst
}

/// Two blocks of decoding (1100 steps, past the 32 patches of one): the median fed back, the
/// frames advancing over 35 patches. 1e-3 of `max(1, |x|)`; the worst.
pub fn two_blocks_answer_as_pytorch(net: &Timestral<'_>) -> f64 {
    let fixture = fixture();
    let mut worst = 0.0f64;
    for block in &fixture.multiblock {
        let case = fixture.cases.iter().find(|c| c.case == block.case).unwrap();
        let got = net.forecast(&case.series(), 1, 1, block.horizon).unwrap();
        let rows: Vec<&[f32]> = got.curve(0, 0).collect();
        for (i, want) in block.raw.iter().enumerate() {
            for (got, want) in rows[i * block.every].iter().zip(want) {
                let error = (f64::from(*got) - want).abs() / want.abs().max(1.0);
                worst = worst.max(error);
                assert!(
                    error <= 1e-3,
                    "{} with {} step {}: {got} vs {want}",
                    block.case,
                    net.kernels().name,
                    i * block.every
                );
            }
        }
    }
    say(&format!(
        "two blocks with {} against PyTorch: worst {worst:e} of max(1, |x|)",
        net.kernels().name
    ));
    worst
}

/// The meter end to end, from the readings: within 0.02 points of PyTorch's at every level and
/// time. The worst, in points.
pub fn the_meter_answers_as_pytorch(net: &Timestral<'_>) -> f64 {
    let fixture = fixture();
    let (mut worst, mut worst_ratio) = (0.0f64, 0.0f64);
    for case in &fixture.cases {
        let forecast = meter::forecast(
            net,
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
                    "{} with {} {level} {j}: {got} vs {want} (bound {bound})",
                    case.case,
                    net.kernels().name
                );
            }
        }
    }
    say(&format!(
        "the meter with {} against PyTorch: {} cases, worst {worst:e} points ({worst_ratio:.2} of \
         its bound)",
        net.kernels().name,
        fixture.cases.len()
    ));
    worst
}

/// Where each case's limit stands at its reset, as 0.9 displayed it: never below the meter
/// now, never above 100.
pub fn at_the_reset(net: &Timestral<'_>) {
    for case in &fixture().cases {
        let Some(resets) = case.resets else { continue };
        let at = meter::at_reset(
            net,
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

/// The fixture's first case of a window of hours (144 steps read) and of days (288), and the
/// steps each is asked for: what the timings are taken on.
pub fn hours_and_days() -> [(&'static str, Vec<f32>, usize); 2] {
    let case = |steps: usize| {
        fixture()
            .cases
            .iter()
            .find(|c| c.context.len() == steps)
            .unwrap()
            .series()
    };
    [
        ("hours (144 steps, 60 ahead)", case(144), 60),
        ("days (288 steps, 672 ahead)", case(288), 672),
    ]
}
