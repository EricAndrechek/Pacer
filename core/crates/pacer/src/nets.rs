//! What the networks multiply their matrices with on this machine: Accelerate on a Mac, the
//! network's own kernel compiled for AVX2 and FMA on an x86-64 that has them, and elsewhere
//! (a 64-bit Arm with Linux, an older x86-64) the network's own as it is built for any
//! processor of the kind. On Timestral 5M that is 2.8 (hours) to 3.8 (days) times as fast on an
//! Apple-silicon Mac, one thread, and 1.65 to 1.7 times on a Xeon (release); a 64-bit Arm's own
//! kernel was as fast as any other one tried there.
//!
//! The tests hold these to PyTorch's numbers (`tests/nets.rs`), and to being faster and
//! staying on one thread (`tests/nets_speed.rs`). Both take this file in by its path, so that
//! what they test is what is chosen here.

// The program forecasts with no network yet; its tests do.
#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "nothing in the program forecasts with a network yet"
    )
)]

use pacer_forecast_nets::tensor::Kernels;
#[cfg(any(target_os = "macos", target_arch = "x86_64"))]
use pacer_platform_native::blas;

/// The kernels for this Mac: Accelerate's.
#[cfg(target_os = "macos")]
pub fn kernels() -> Kernels {
    Kernels {
        name: "accelerate",
        nt: blas::accelerate_nt,
        nn: blas::accelerate_nn,
    }
}

/// The kernels for this x86-64: ours compiled for AVX2 and FMA where it has them.
#[cfg(all(target_arch = "x86_64", not(target_os = "macos")))]
pub fn kernels() -> Kernels {
    if blas::has_avx2_fma() {
        Kernels {
            name: "avx2-fma",
            nt: blas::gemm_nt_avx2_fma,
            nn: blas::gemm_nn_avx2_fma,
        }
    } else {
        Kernels::PORTABLE
    }
}

/// The kernels for this machine: ours.
#[cfg(not(any(target_os = "macos", target_arch = "x86_64")))]
pub fn kernels() -> Kernels {
    Kernels::PORTABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small whole numbers, whose products and sums are exact with any kernel.
    #[test]
    fn the_kernels_chosen_here_multiply() {
        let kernels = kernels();
        // [1 2 3; 4 5 6] in rows of 4, times [1 1 1; 0 0 2]ᵀ, into rows of 3.
        let a = [1.0, 2.0, 3.0, 99.0, 4.0, 5.0, 6.0, 99.0];
        let b = [1.0, 1.0, 1.0, 0.0, 0.0, 2.0];
        let mut c = [7.0; 6];
        (kernels.nt)(2, 2, 3, 1.0, &a, 4, &b, 3, &mut c, 3);
        assert_eq!(c, [6.0, 6.0, 7.0, 15.0, 12.0, 7.0], "{}", kernels.name);
        let mut d = [0.0; 4];
        let (x, y) = ([1.0, 2.0, 3.0, 4.0], [1.0, 0.0, 1.0, 1.0]);
        (kernels.nn)(2, 2, 2, &x, 2, &y, 2, &mut d, 2);
        assert_eq!(d, [3.0, 2.0, 7.0, 4.0], "{}", kernels.name);
    }
}
