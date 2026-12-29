//! Whether the kernels this program chooses (`src/nets.rs`) are worth choosing: Timestral 5M's
//! answers of hours and of days with them against the same answers with the network's own
//! portable kernels, taken in turn in this one process, so that the machine's speed and what
//! else it runs cancel out. And whether they leave the process with no more threads than it
//! had: a forecast is one thread's work. One test in a file of its own, so that no other test
//! runs beside it.

#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)] // in what the tests share

#[path = "../src/nets.rs"]
mod nets;
#[path = "../../forecast-nets/tests/pytorch/mod.rs"]
mod pytorch;

use std::time::Instant;

use pacer_forecast_nets::tensor::Kernels;
use pacer_forecast_nets::timestral::Timestral;

/// How many times as fast as the portable kernels the chosen ones must be, at the least, for
/// an answer of hours and one of days, in the dev profile that CI tests in. Measured on an
/// Apple-silicon Mac (release; dev): Accelerate 2.8 and 3.8 times (2.5–2.9 and 2.8–2.9); on a
/// Xeon, AVX2 1.65 (release) and 2.1 (dev), and on GitHub's runners, whose processors differ,
/// 1.39 to 2.6 (dev). The bounds leave a margin for a busy runner: kernels that were not chosen
/// at all measure 1.0.
fn at_least(kernels: &Kernels) -> Option<[f64; 2]> {
    match kernels.name {
        "accelerate" => Some([1.8, 2.2]),
        "avx2-fma" => Some([1.15, 1.15]),
        _ => None,
    }
}

#[test]
#[allow(clippy::disallowed_methods)] // a measurement of time, on purpose
fn the_kernels_chosen_here_are_faster_and_stay_on_one_thread() {
    let test = "the_kernels_chosen_here_are_faster_and_stay_on_one_thread";
    let Some(portable) = pytorch::network(test, Kernels::PORTABLE) else {
        return;
    };
    let chosen = portable.clone().with_kernels(nets::kernels());
    let before = threads();
    let bounds = at_least(chosen.kernels());
    for (i, (name, context, horizon)) in pytorch::hours_and_days().into_iter().enumerate() {
        let answer = |net: &Timestral<'_>| {
            let began = Instant::now();
            std::hint::black_box(net.forecast(&context, 1, 1, horizon).unwrap());
            began.elapsed().as_secs_f64() * 1e3
        };
        for _ in 0..3 {
            answer(&portable);
            answer(&chosen);
        }
        let rounds = if horizon > 100 { 15 } else { 31 };
        let (mut ours, mut theirs): (Vec<f64>, Vec<f64>) = (0..rounds)
            .map(|_| (answer(&portable), answer(&chosen)))
            .unzip();
        let median = |times: &mut Vec<f64>| {
            times.sort_by(f64::total_cmp);
            times[times.len() / 2]
        };
        let (ours, theirs) = (median(&mut ours), median(&mut theirs));
        let ratio = ours / theirs;
        pytorch::say(&format!(
            "{name}: {theirs:.2} ms with {}, {ours:.2} ms with portable: {ratio:.2} times as fast",
            chosen.kernels().name
        ));
        if let Some(bounds) = bounds {
            assert!(
                ratio >= bounds[i],
                "{name}: {} is {ratio:.2} times as fast as portable, under {}",
                chosen.kernels().name,
                bounds[i]
            );
        }
    }
    // A thread that ended meanwhile (one of the harness's) leaves fewer.
    let after = threads();
    pytorch::say(&format!("threads: {before:?} before, {after:?} after"));
    if let (Some(before), Some(after)) = (before, after) {
        assert!(
            after <= before,
            "{} left {after} threads where there were {before}",
            chosen.kernels().name
        );
    }
}

/// This process's threads, where the system says it.
#[allow(clippy::disallowed_methods)] // `ps`, which a test may start
fn threads() -> Option<usize> {
    if cfg!(target_os = "linux") {
        return Some(std::fs::read_dir("/proc/self/task").ok()?.count());
    }
    if cfg!(target_os = "macos") {
        // A line for each thread, under a line of headings.
        let pid = std::process::id().to_string();
        let out = std::process::Command::new("ps")
            .args(["-M", "-p", &pid])
            .output()
            .ok()?;
        return String::from_utf8(out.stdout)
            .ok()?
            .lines()
            .count()
            .checked_sub(1);
    }
    None
}
