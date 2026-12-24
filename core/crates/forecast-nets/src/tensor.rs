//! The few operations the networks are made of, on row-major float32 buffers.
//!
//! The product of matrices is our own. The crates that do it well, `matrixmultiply` and `gemm`,
//! are called through `unsafe`, which this crate does not allow. On these shapes (tens of rows
//! against weights of a few hundred columns) a plain kernel that the compiler vectorizes comes
//! close: on one core of a Graviton4 (Neoverse V2), one product of each of Timestral 5M's
//! eight weight shapes took 0.95 ms with this one and 0.96 ms with `matrixmultiply::sgemm` at
//! 14 rows (an answer for a window of hours), and 3.1 ms against 2.7 ms at 60 (one of days).
//! It sums in one fixed order, so a machine gives the same bits every time.

use std::borrow::Cow;

/// The kernel's block: `ROWS` rows of `a` against `COLUMNS` rows of `b`, `LANES` at a time.
/// A 64-bit Arm has 32 vector registers of 4 lanes and fused multiply-adds: 16 accumulators, 4
/// rows of each side. x86-64's baseline has 16 registers and neither AVX nor fused
/// multiply-adds unless the build asks for them: 8 accumulators.
const ROWS: usize = 4;
#[cfg(target_arch = "aarch64")]
const COLUMNS: usize = 4;
#[cfg(not(target_arch = "aarch64"))]
const COLUMNS: usize = 2;
const LANES: usize = 4;

#[inline(always)]
fn fused(a: f32, b: f32, c: f32) -> f32 {
    #[cfg(any(target_arch = "aarch64", target_feature = "fma"))]
    {
        a.mul_add(b, c)
    }
    #[cfg(not(any(target_arch = "aarch64", target_feature = "fma")))]
    {
        a * b + c
    }
}

/// `c[i·ldc + j] = alpha · Σ_l a[i·lda + l] · b[j·ldb + l]`, for `i < m`, `j < n`, `l < k`:
/// `a` times `b` transposed. That is how `nn.Linear` keeps its weight (`[out, in]`), so the
/// weight is read where it lies, along its rows, as `a` is.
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
    // Each block of the weight is read once and the activations, the smaller, again for each.
    let mut j = 0;
    while j + COLUMNS <= n {
        let mut i = 0;
        while i + ROWS <= m {
            block::<ROWS, COLUMNS>(k, alpha, a, lda, i, b, ldb, j, c, ldc);
            i += ROWS;
        }
        while i < m {
            block::<1, COLUMNS>(k, alpha, a, lda, i, b, ldb, j, c, ldc);
            i += 1;
        }
        j += COLUMNS;
    }
    while j < n {
        let mut i = 0;
        while i + ROWS <= m {
            block::<ROWS, 1>(k, alpha, a, lda, i, b, ldb, j, c, ldc);
            i += ROWS;
        }
        while i < m {
            block::<1, 1>(k, alpha, a, lda, i, b, ldb, j, c, ldc);
            i += 1;
        }
        j += 1;
    }
}

/// `R` rows of `a` from `i` against `C` rows of `b` from `j`.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn block<const R: usize, const C: usize>(
    k: usize,
    alpha: f32,
    a: &[f32],
    lda: usize,
    i: usize,
    b: &[f32],
    ldb: usize,
    j: usize,
    c: &mut [f32],
    ldc: usize,
) {
    let whole = k / LANES;
    let a_rows: [&[f32]; R] = std::array::from_fn(|r| &a[(i + r) * lda..][..k]);
    let b_rows: [&[f32]; C] = std::array::from_fn(|q| &b[(j + q) * ldb..][..k]);
    let a_lanes: [&[[f32; LANES]]; R] = std::array::from_fn(|r| &a_rows[r].as_chunks().0[..whole]);
    let b_lanes: [&[[f32; LANES]]; C] = std::array::from_fn(|q| &b_rows[q].as_chunks().0[..whole]);
    let mut sums = [[[0f32; LANES]; C]; R];
    for t in 0..whole {
        let av: [[f32; LANES]; R] = std::array::from_fn(|r| a_lanes[r][t]);
        let bv: [[f32; LANES]; C] = std::array::from_fn(|q| b_lanes[q][t]);
        for r in 0..R {
            for q in 0..C {
                for l in 0..LANES {
                    sums[r][q][l] = fused(av[r][l], bv[q][l], sums[r][q][l]);
                }
            }
        }
    }
    for r in 0..R {
        for q in 0..C {
            let mut sum = halve(sums[r][q]);
            for l in whole * LANES..k {
                sum = fused(a_rows[r][l], b_rows[q][l], sum);
            }
            c[(i + r) * ldc + j + q] = alpha * sum;
        }
    }
}

/// The lanes' sum, halves first: one fixed order.
#[inline(always)]
fn halve(mut lanes: [f32; LANES]) -> f32 {
    let mut width = LANES;
    while width > 1 {
        width /= 2;
        for l in 0..width {
            lanes[l] += lanes[l + width];
        }
    }
    lanes[0]
}

/// `c[i·ldc + j] = Σ_l a[i·lda + l] · b[l·ldb + j]`: `a` times `b`, row by row of `b`, which
/// is how attention's weights take the values.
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
    for i in 0..m {
        let out = &mut c[i * ldc..][..n];
        out.fill(0.0);
        for l in 0..k {
            let weight = a[i * lda + l];
            for (o, value) in out.iter_mut().zip(&b[l * ldb..][..n]) {
                *o = fused(weight, *value, *o);
            }
        }
    }
}

/// `nn.Linear`: a weight `[out, inp]` and maybe a bias `[out]`.
#[derive(Debug, Clone)]
pub struct Linear<'w> {
    pub weight: Cow<'w, [f32]>,
    pub bias: Option<Cow<'w, [f32]>>,
    pub inp: usize,
    pub out: usize,
}

impl Linear<'_> {
    /// `y[m, out] = x[m, inp] · Wᵀ (+ b)`.
    pub fn apply(&self, x: &[f32], m: usize, y: &mut [f32]) {
        gemm_nt(
            m,
            self.out,
            self.inp,
            1.0,
            x,
            self.inp,
            &self.weight,
            self.inp,
            y,
            self.out,
        );
        if let Some(bias) = &self.bias {
            for row in y[..m * self.out].chunks_exact_mut(self.out) {
                add(row, bias);
            }
        }
    }
}

/// `y += x`, element by element.
pub fn add(y: &mut [f32], x: &[f32]) {
    for (y, x) in y.iter_mut().zip(x) {
        *y += *x;
    }
}

/// `y *= x`, element by element.
pub fn multiply(y: &mut [f32], x: &[f32]) {
    for (y, x) in y.iter_mut().zip(x) {
        *y *= *x;
    }
}

/// `RMSNorm`, token by token: `x · 1/sqrt(mean(x²) + eps) · scale`, from `x` into `y`.
pub fn rms_norm(x: &[f32], scale: &[f32], eps: f32, y: &mut [f32]) {
    let d = scale.len();
    for (x, y) in x.chunks_exact(d).zip(y.chunks_exact_mut(d)) {
        let squares: f32 = x.iter().map(|v| v * v).sum();
        let inverse = 1.0 / (squares / d as f32 + eps).sqrt();
        for ((y, x), s) in y.iter_mut().zip(x).zip(scale) {
            *y = x * inverse * s;
        }
    }
}

/// The same, in place.
pub fn rms_norm_in_place(x: &mut [f32], scale: &[f32], eps: f32) {
    let d = scale.len();
    for x in x.chunks_exact_mut(d) {
        let squares: f32 = x.iter().map(|v| v * v).sum();
        let inverse = 1.0 / (squares / d as f32 + eps).sqrt();
        for (x, s) in x.iter_mut().zip(scale) {
            *x = *x * inverse * s;
        }
    }
}

/// Softmax of each row of `cols`, in place. Every row must hold a finite number (attention's
/// diagonal is never masked).
pub fn softmax_rows(x: &mut [f32], cols: usize) {
    for row in x.chunks_exact_mut(cols) {
        let most = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mut sum = 0.0;
        for v in row.iter_mut() {
            *v = (*v - most).exp();
            sum += *v;
        }
        for v in row.iter_mut() {
            *v /= sum;
        }
    }
}

/// `1 / (1 + e^-x)`.
#[inline]
#[must_use]
pub fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// `x · sigmoid(x)`, torch's silu, in place.
pub fn silu(x: &mut [f32]) {
    for v in x.iter_mut() {
        *v *= sigmoid(*v);
    }
}

/// The logistic sigmoid, in place.
pub fn sigmoid_in_place(x: &mut [f32]) {
    for v in x.iter_mut() {
        *v = sigmoid(*v);
    }
}

/// torch's softplus, beta 1 and threshold 20.
#[inline]
#[must_use]
pub fn softplus(x: f32) -> f32 {
    if x > 20.0 { x } else { x.exp().ln_1p() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The product as the definition says, in f64.
    fn naive_nt(m: usize, n: usize, k: usize, a: &[f32], b: &[f32]) -> Vec<f64> {
        let mut c = vec![0.0; m * n];
        for i in 0..m {
            for j in 0..n {
                c[i * n + j] = (0..k)
                    .map(|l| f64::from(a[i * k + l]) * f64::from(b[j * k + l]))
                    .sum();
            }
        }
        c
    }

    /// Numbers that are exact in float32 and whose products and sums stay exact.
    fn small(count: usize, seed: usize) -> Vec<f32> {
        (0..count)
            .map(|i| ((i * 7 + seed * 13) % 17) as f32 - 8.0)
            .collect()
    }

    #[test]
    fn a_product_by_hand() {
        // [1 2 3; 4 5 6] · [1 0 -1; 2 1 0]ᵀ = [1+0-3, 2+2+0; 4+0-6, 8+5+0].
        let a = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let b = [1.0, 0.0, -1.0, 2.0, 1.0, 0.0];
        let mut c = [0.0; 4];
        gemm_nt(2, 2, 3, 1.0, &a, 3, &b, 3, &mut c, 2);
        assert_eq!(c, [-2.0, 4.0, -2.0, 13.0]);
        gemm_nt(2, 2, 3, 0.5, &a, 3, &b, 3, &mut c, 2);
        assert_eq!(c, [-1.0, 2.0, -1.0, 6.5]);
    }

    #[test]
    fn every_edge_of_the_kernel_gives_the_product() {
        // Rows and columns left over from its blocks, and depths left over from its lanes.
        for (m, n, k) in [
            (1, 1, 1),
            (3, 5, 7),
            (4, 2, 8),
            (9, 3, 17),
            (5, 7, 64),
            (13, 11, 33),
            (6, 4, 9),
            (7, 9, 16),
            (14, 6, 12),
        ] {
            let a = small(m * k, 1);
            let b = small(n * k, 2);
            let mut c = vec![f32::NAN; m * n];
            gemm_nt(m, n, k, 1.0, &a, k, &b, k, &mut c, n);
            let want = naive_nt(m, n, k, &a, &b);
            for (got, want) in c.iter().zip(&want) {
                assert_eq!(f64::from(*got), *want, "{m}x{n}x{k}");
            }
        }
    }

    #[test]
    fn strides_leave_the_rest_of_a_row_alone() {
        // a is 2 × 3 inside rows of 4, c is 2 × 2 inside rows of 3.
        let a = [1.0, 2.0, 3.0, 99.0, 4.0, 5.0, 6.0, 99.0];
        let b = [1.0, 1.0, 1.0, 0.0, 0.0, 2.0];
        let mut c = [7.0; 6];
        gemm_nt(2, 2, 3, 1.0, &a, 4, &b, 3, &mut c, 3);
        assert_eq!(c, [6.0, 6.0, 7.0, 15.0, 12.0, 7.0]);
        let mut d = [0.0; 4];
        // [1 2; 3 4] · [1 0; 1 1] = [3 2; 7 4].
        gemm_nn(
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

    #[test]
    fn a_linear_layer_adds_its_bias() {
        let layer = Linear {
            weight: Cow::Owned(vec![1.0, 2.0, 0.0, -1.0]),
            bias: Some(Cow::Owned(vec![0.5, 10.0])),
            inp: 2,
            out: 2,
        };
        let mut y = [0.0; 4];
        layer.apply(&[1.0, 1.0, 2.0, 3.0], 2, &mut y);
        assert_eq!(y, [3.5, 9.0, 8.5, 7.0]);
    }

    #[test]
    fn rms_norm_by_hand() {
        // [3, 4]: mean of squares 12.5, so each is divided by sqrt(12.5) and scaled.
        let mut y = [0.0; 2];
        rms_norm(&[3.0, 4.0], &[1.0, 2.0], 0.0, &mut y);
        let root = 12.5f32.sqrt();
        assert!((y[0] - 3.0 / root).abs() < 1e-6 && (y[1] - 8.0 / root).abs() < 1e-6);
        // eps keeps a zero token at zero.
        let mut zero = [0.0, 0.0];
        rms_norm_in_place(&mut zero, &[1.0, 1.0], 1e-6);
        assert_eq!(zero, [0.0, 0.0]);
        let mut x = [3.0, 4.0, -6.0, 8.0];
        rms_norm_in_place(&mut x, &[1.0, 1.0], 0.0);
        assert!((x[0] - 3.0 / root).abs() < 1e-6);
        assert!((x[2] + 6.0 / 50f32.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn softmax_leaves_out_what_is_masked() {
        let mut x = [0.0, f32::NEG_INFINITY, 2f32.ln(), 5.0, 5.0, 5.0];
        softmax_rows(&mut x, 3);
        assert!((x[0] - 1.0 / 3.0).abs() < 1e-6);
        assert_eq!(x[1], 0.0);
        assert!((x[2] - 2.0 / 3.0).abs() < 1e-6);
        assert!(x[3..].iter().all(|v| (v - 1.0 / 3.0).abs() < 1e-6));
        // Large numbers do not overflow: the largest is taken off first.
        let mut big = [1000.0, 1000.0];
        softmax_rows(&mut big, 2);
        assert_eq!(big, [0.5, 0.5]);
    }

    #[test]
    fn the_activations_by_hand() {
        assert_eq!(sigmoid(0.0), 0.5);
        assert!((sigmoid(2.0) - 0.880_797_1).abs() < 1e-6);
        let mut x = [0.0, 1.0, -1.0];
        silu(&mut x);
        assert_eq!(x[0], 0.0);
        assert!((x[1] - 0.731_058_6).abs() < 1e-6);
        assert!((x[2] + 0.268_941_4).abs() < 1e-6);
        assert!((softplus(0.0) - 2f32.ln()).abs() < 1e-7);
        assert_eq!(softplus(25.0), 25.0);
        assert!(softplus(-30.0) > 0.0 && softplus(-30.0) < 1e-12);
    }
}
