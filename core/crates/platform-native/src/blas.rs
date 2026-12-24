//! Products of matrices for the networks, faster than `pacer-forecast-nets` makes them in safe
//! Rust: the system's own on a Mac (Accelerate's `cblas_sgemm`), and on x86-64 that crate's own
//! kernel compiled for AVX2 and FMA, for a processor that has both. Each is a plain function of
//! the shape `pacer_forecast_nets::tensor::Kernels` holds; the program chooses among them
//! (`crates/pacer/src/nets.rs`).
//!
//! The `unsafe` is a call into Accelerate after every row and column it will read or write has
//! been checked to lie in the slices, and a call to a function compiled for AVX2 and FMA after
//! the processor said it has them. A call that fails the checks goes to the portable kernel,
//! which does with it what it always did.
//!
//! Accelerate's bits are its own: the same run after run on one Mac, and not promised from one
//! kind of Mac or one macOS to the next. What it is held to is PyTorch's numbers, in the
//! program's tests (`crates/pacer/tests/nets.rs`).

#[cfg(target_os = "macos")]
pub use accelerate::{gemm_nn as accelerate_nn, gemm_nt as accelerate_nt};
#[cfg(target_arch = "x86_64")]
pub use x86::{gemm_nn_avx2_fma, gemm_nt_avx2_fma, has_avx2_fma};

/// Whether a `rows × columns` matrix whose rows begin `stride` apart fits in `len` numbers, and
/// its stride is one BLAS takes (at least a row); with every number as BLAS's `int` counts.
#[cfg(any(target_os = "macos", test))]
fn fits(rows: usize, columns: usize, stride: usize, len: usize) -> Option<()> {
    let small = |n: usize| i32::try_from(n).is_ok();
    let last = (rows.checked_sub(1)?)
        .checked_mul(stride)?
        .checked_add(columns)?;
    (stride >= columns.max(1) && last <= len && small(rows) && small(columns) && small(stride))
        .then_some(())
}

#[cfg(target_os = "macos")]
mod accelerate {
    use std::cell::Cell;

    use pacer_forecast_nets::tensor;

    use super::fits;

    // cblas.h
    const ROW_MAJOR: i32 = 101;
    const NO_TRANSPOSE: i32 = 111;
    const TRANSPOSE: i32 = 112;
    /// `BLAS_THREADING_SINGLE_THREADED` (vecLib's thread_api.h, macOS 15 and later).
    const SINGLE_THREADED: u32 = 1;

    #[link(name = "Accelerate", kind = "framework")]
    unsafe extern "C" {
        /// The name `ACCELERATE_NEW_LAPACK` gives it (macOS 13.3 and later), with 32-bit `int`s.
        #[link_name = "cblas_sgemm$NEWLAPACK"]
        fn cblas_sgemm(
            order: i32,
            transpose_a: i32,
            transpose_b: i32,
            m: i32,
            n: i32,
            k: i32,
            alpha: f32,
            a: *const f32,
            lda: i32,
            b: *const f32,
            ldb: i32,
            beta: f32,
            c: *mut f32,
            ldc: i32,
        );
        #[link_name = "BLASSetThreading"]
        fn blas_set_threading(threading: u32) -> i32;
    }

    thread_local! {
        static ONE_THREAD: Cell<bool> = const { Cell::new(false) };
    }

    /// Accelerate on this thread alone, as a forecast is one thread's work and the daemon's
    /// others must not wait for cores. Accelerate keeps the setting for each thread, so it is
    /// asked once on each.
    fn on_this_thread() {
        ONE_THREAD.with(|asked| {
            if !asked.get() {
                // SAFETY: it takes a number, which it says it supports or not, and no pointer.
                let _ = unsafe { blas_set_threading(SINGLE_THREADED) };
                asked.set(true);
            }
        });
    }

    /// `c = alpha · a · bᵀ`, `a` being `m × k`, `b` `n × k` and `c` `m × n`, by Accelerate.
    #[allow(clippy::too_many_arguments)] // the shape of every GEMM
    pub fn gemm_nt(
        m: usize,
        n: usize,
        k: usize,
        alpha: f32,
        a: &[f32],
        lda: usize,
        b: &[f32],
        ldb: usize,
        c: &mut [f32],
        ldc: usize,
    ) {
        let fit = (m > 0 && n > 0 && k > 0)
            .then_some(())
            .and(fits(m, k, lda, a.len()))
            .and(fits(n, k, ldb, b.len()))
            .and(fits(m, n, ldc, c.len()));
        if fit.is_none() {
            return tensor::gemm_nt(m, n, k, alpha, a, lda, b, ldb, c, ldc);
        }
        on_this_thread();
        // SAFETY: every row and column of `a`, `b` and `c` it reads or writes lies in its slice
        // (checked above), with every number an `int`; `c` is borrowed alone, so it overlaps
        // neither; and with beta 0 nothing of `c` is read.
        unsafe {
            cblas_sgemm(
                ROW_MAJOR,
                NO_TRANSPOSE,
                TRANSPOSE,
                m as i32,
                n as i32,
                k as i32,
                alpha,
                a.as_ptr(),
                lda as i32,
                b.as_ptr(),
                ldb as i32,
                0.0,
                c.as_mut_ptr(),
                ldc as i32,
            );
        }
    }

    /// `c = a · b`, `a` being `m × k`, `b` `k × n` and `c` `m × n`, by Accelerate.
    #[allow(clippy::too_many_arguments)]
    pub fn gemm_nn(
        m: usize,
        n: usize,
        k: usize,
        a: &[f32],
        lda: usize,
        b: &[f32],
        ldb: usize,
        c: &mut [f32],
        ldc: usize,
    ) {
        let fit = (m > 0 && n > 0 && k > 0)
            .then_some(())
            .and(fits(m, k, lda, a.len()))
            .and(fits(k, n, ldb, b.len()))
            .and(fits(m, n, ldc, c.len()));
        if fit.is_none() {
            return tensor::gemm_nn(m, n, k, a, lda, b, ldb, c, ldc);
        }
        on_this_thread();
        // SAFETY: as in `gemm_nt`.
        unsafe {
            cblas_sgemm(
                ROW_MAJOR,
                NO_TRANSPOSE,
                NO_TRANSPOSE,
                m as i32,
                n as i32,
                k as i32,
                1.0,
                a.as_ptr(),
                lda as i32,
                b.as_ptr(),
                ldb as i32,
                0.0,
                c.as_mut_ptr(),
                ldc as i32,
            );
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use pacer_forecast_nets::tensor;

    /// Whether this processor has AVX2 and FMA, which every x86-64 since 2013 (Intel) and 2015
    /// (AMD) has, and the baseline that Rust builds for does not assume.
    #[must_use]
    pub fn has_avx2_fma() -> bool {
        std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
    }

    /// `pacer-forecast-nets`'s fused kernel, compiled for AVX2 and FMA: the bits of a 64-bit
    /// Arm, 1.7 times as fast as x86-64's portable kernel on a Xeon. Without them, the same kernel as it is
    /// compiled for any x86-64, with the same bits.
    #[allow(clippy::too_many_arguments)] // the shape of every GEMM
    pub fn gemm_nt_avx2_fma(
        m: usize,
        n: usize,
        k: usize,
        alpha: f32,
        a: &[f32],
        lda: usize,
        b: &[f32],
        ldb: usize,
        c: &mut [f32],
        ldc: usize,
    ) {
        if !has_avx2_fma() {
            return tensor::gemm_nt_fused(m, n, k, alpha, a, lda, b, ldb, c, ldc);
        }
        // SAFETY: the processor has AVX2 and FMA, all that the function was compiled for; it is
        // safe Rust otherwise.
        unsafe { tensor::gemm_nt_avx2_fma(m, n, k, alpha, a, lda, b, ldb, c, ldc) }
    }

    /// The same for [`tensor::gemm_nn_fused`].
    #[allow(clippy::too_many_arguments)]
    pub fn gemm_nn_avx2_fma(
        m: usize,
        n: usize,
        k: usize,
        a: &[f32],
        lda: usize,
        b: &[f32],
        ldb: usize,
        c: &mut [f32],
        ldc: usize,
    ) {
        if !has_avx2_fma() {
            return tensor::gemm_nn_fused(m, n, k, a, lda, b, ldb, c, ldc);
        }
        // SAFETY: as in `gemm_nt_avx2_fma`.
        unsafe { tensor::gemm_nn_avx2_fma(m, n, k, a, lda, b, ldb, c, ldc) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_fits_is_what_blas_reads() {
        // Two rows of 3 in rows of 4: the last number is the 7th.
        assert!(fits(2, 3, 4, 7).is_some());
        assert!(fits(2, 3, 4, 6).is_none());
        // A stride shorter than a row is refused, as BLAS refuses it.
        assert!(fits(2, 3, 2, 100).is_none());
        // No rows, or more than an `int` counts, or an end past usize, never fit.
        assert!(fits(0, 3, 3, 100).is_none());
        assert!(fits(1, 3, (i32::MAX as usize) + 1, usize::MAX).is_none());
        assert!(fits(usize::MAX, 2, 2, usize::MAX).is_none());
    }

    #[cfg(any(target_os = "macos", target_arch = "x86_64"))]
    mod products {
        use pacer_forecast_nets::tensor::{self, GemmNn, GemmNt, Kernels, golden};

        #[cfg(target_os = "macos")]
        use super::super::{accelerate_nn as nn, accelerate_nt as nt};
        #[cfg(all(target_arch = "x86_64", not(target_os = "macos")))]
        use super::super::{gemm_nn_avx2_fma as nn, gemm_nt_avx2_fma as nt};

        const KERNELS: Kernels = Kernels {
            name: "here",
            nt: nt as GemmNt,
            nn: nn as GemmNn,
        };

        #[test]
        fn a_product_by_hand_with_strides() {
            // [1 2 3; 4 5 6] in rows of 4, times [1 1 1; 0 0 2]ᵀ, into rows of 3.
            let a = [1.0, 2.0, 3.0, 99.0, 4.0, 5.0, 6.0, 99.0];
            let b = [1.0, 1.0, 1.0, 0.0, 0.0, 2.0];
            let mut c = [7.0; 6];
            (KERNELS.nt)(2, 2, 3, 1.0, &a, 4, &b, 3, &mut c, 3);
            assert_eq!(c, [6.0, 6.0, 7.0, 15.0, 12.0, 7.0]);
            (KERNELS.nt)(2, 2, 3, -0.5, &a, 4, &b, 3, &mut c, 3);
            assert_eq!(c, [-3.0, -3.0, 7.0, -7.5, -6.0, 7.0]);
            // [1 2; 3 4] · [1 0; 1 1] = [3 2; 7 4].
            let mut d = [0.0; 4];
            (KERNELS.nn)(
                2,
                2,
                2,
                &[1.0, 2.0, 3.0, 4.0],
                2,
                &[1.0, 0.0, 1.0, 1.0],
                2,
                &mut d,
                2,
            );
            assert_eq!(d, [3.0, 2.0, 7.0, 4.0]);
        }

        /// Within float32's rounding of the portable kernel's product, on the network's shapes.
        #[test]
        fn the_product_is_the_portable_ones() {
            for (m, n, k) in [(14, 768, 64), (60, 192, 768), (13, 11, 33), (1, 1, 1)] {
                let a = golden::numbers(m * k, 1);
                let b = golden::numbers(n * k, 2);
                let (mut mine, mut theirs) = (vec![0.0; m * n], vec![0.0; m * n]);
                (KERNELS.nt)(m, n, k, 1.0, &a, k, &b, k, &mut mine, n);
                tensor::gemm_nt(m, n, k, 1.0, &a, k, &b, k, &mut theirs, n);
                for (mine, theirs) in mine.iter().zip(&theirs) {
                    assert!(
                        (mine - theirs).abs() <= 1e-5 * (k as f32).sqrt(),
                        "{m}x{n}x{k}"
                    );
                }
                (KERNELS.nn)(m, n, k, &a, k, &b, n, &mut mine, n);
                tensor::gemm_nn(m, n, k, &a, k, &b, n, &mut theirs, n);
                for (mine, theirs) in mine.iter().zip(&theirs) {
                    assert!(
                        (mine - theirs).abs() <= 1e-5 * (k as f32).sqrt(),
                        "{m}x{n}x{k}"
                    );
                }
            }
        }

        /// A call that does not fit is the portable kernel's: here, a `c` too short.
        #[test]
        #[should_panic = "out of bounds"]
        fn a_product_that_does_not_fit_is_the_portable_kernels() {
            let mut c = [0.0; 3];
            (KERNELS.nt)(2, 2, 1, 1.0, &[1.0, 2.0], 1, &[1.0, 2.0], 1, &mut c, 2);
        }

        /// No row, no column or no depth: what the portable kernel does with it.
        #[test]
        fn an_empty_product() {
            let mut c = [5.0; 4];
            (KERNELS.nt)(0, 2, 3, 1.0, &[], 3, &[0.0; 6], 3, &mut c, 2);
            assert_eq!(c, [5.0; 4]);
            (KERNELS.nt)(2, 2, 0, 1.0, &[], 0, &[], 0, &mut c, 2);
            assert_eq!(c, [0.0; 4]);
        }
    }

    /// The kernel for x86-64 with AVX2 sums as the fused kernel does, which is a 64-bit Arm's.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_has_the_fused_kernels_bits() {
        use pacer_forecast_nets::tensor::{Kernels, golden};
        let kernels = Kernels {
            name: "avx2-fma",
            nt: gemm_nt_avx2_fma,
            nn: gemm_nn_avx2_fma,
        };
        assert_eq!(golden::of_kernels(&kernels), golden::FUSED);
    }
}
