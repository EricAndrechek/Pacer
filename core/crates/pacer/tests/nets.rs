//! Timestral 5M with the kernels this program chooses for the machine (`src/nets.rs`), held to
//! PyTorch's numbers by the checks `pacer-forecast-nets` holds its own kernels to (its
//! `tests/pytorch/`). Both files are taken in by their paths, so that what is tested is what
//! is chosen and what is checked. Accelerate's bits are its own, so it is held to PyTorch's
//! numbers only; the kernels of x86-64 with AVX2 and of a 64-bit Arm also to their bits.
//!
//! Without the weights the tests that need them say so and pass, as `pytorch/mod.rs` says;
//! CI names them, and there they must be.

#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)] // in what the tests share

#[path = "../src/nets.rs"]
mod nets;
#[path = "../../forecast-nets/tests/pytorch/mod.rs"]
mod pytorch;

use pacer_forecast_nets::tensor::golden;

#[test]
fn the_kernels_chosen_here() {
    #[cfg(target_os = "macos")]
    let expected = "accelerate";
    #[cfg(all(target_arch = "x86_64", not(target_os = "macos")))]
    let expected = if std::arch::is_x86_feature_detected!("avx2")
        && std::arch::is_x86_feature_detected!("fma")
    {
        "avx2-fma"
    } else {
        "portable"
    };
    #[cfg(not(any(target_os = "macos", target_arch = "x86_64")))]
    let expected = "portable";
    assert_eq!(nets::kernels().name, expected);
}

/// x86-64 with AVX2 sums as a 64-bit Arm does, and each as the fused kernel's hash says.
#[test]
fn the_kernels_chosen_here_keep_their_bits() {
    let kernels = nets::kernels();
    match kernels.name {
        "avx2-fma" => assert_eq!(golden::of_kernels(&kernels), golden::FUSED),
        "portable" if cfg!(target_arch = "aarch64") => {
            assert_eq!(golden::of_kernels(&kernels), golden::FUSED);
        }
        _ => {}
    }
}

#[test]
fn the_network_answers_as_pytorch() {
    if let Some(net) = pytorch::network("the_network_answers_as_pytorch", nets::kernels()) {
        pytorch::the_network_answers_as_pytorch(&net);
    }
}

#[test]
fn two_blocks_answer_as_pytorch() {
    if let Some(net) = pytorch::network("two_blocks_answer_as_pytorch", nets::kernels()) {
        pytorch::two_blocks_answer_as_pytorch(&net);
    }
}

#[test]
fn the_meter_answers_as_pytorch() {
    if let Some(net) = pytorch::network("the_meter_answers_as_pytorch", nets::kernels()) {
        pytorch::the_meter_answers_as_pytorch(&net);
    }
}

#[test]
fn at_the_reset() {
    if let Some(net) = pytorch::network("at_the_reset", nets::kernels()) {
        pytorch::at_the_reset(&net);
    }
}
