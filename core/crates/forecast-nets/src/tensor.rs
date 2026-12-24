//! The few operations the networks are made of, on row-major float32 buffers.
//!
//! A network multiplies its matrices with the [`Kernels`] it is given. Ours,
//! [`Kernels::PORTABLE`], are safe Rust that the compiler vectorizes: on these shapes (tens of
//! rows against weights of a few hundred columns) they came close to `matrixmultiply` and
//! `gemm` on one core of a Graviton4 (0.95 ms against 0.96 for one product of each of
//! Timestral 5M's eight weight shapes at 14 rows, an answer for a window of hours; 3.1 ms
//! against 2.7 at 60, one of days). They sum in one fixed order, so a machine of one kind gives
//! the same bits every time, and these tests hold each kernel to its bits ([`golden`]).
//!
//! Faster ones are the system's or the processor's, and this crate does not call either: that
//! takes `unsafe`. The program chooses them (`crates/pacer`, `nets.rs`) and hands them in:
//! Accelerate on a Mac, and on x86-64 with AVX2 the kernel below compiled for it
//! ([`gemm_nt_avx2_fma`]), which sums as a 64-bit Arm does. Accelerate's bits are its own and
//! may change with macOS, so nothing may depend on an answer's bits: what a kernel is held to
//! is PyTorch's numbers.
//!
//! The activations take e^x from [`exp`], ours, the same bits on every machine and with any C
//! library: Linux releases link musl, the tests run on glibc, and a Mac has its own.

use std::borrow::Cow;

/// `c[i·ldc + j] = alpha · Σ_l a[i·lda + l] · b[j·ldb + l]`, for `i < m`, `j < n`, `l < k`:
/// `(m, n, k, alpha, a, lda, b, ldb, c, ldc)`, as BLAS's `sgemm` takes it with `b` transposed.
pub type GemmNt = fn(usize, usize, usize, f32, &[f32], usize, &[f32], usize, &mut [f32], usize);

/// `c[i·ldc + j] = Σ_l a[i·lda + l] · b[l·ldb + j]`: `(m, n, k, a, lda, b, ldb, c, ldc)`.
pub type GemmNn = fn(usize, usize, usize, &[f32], usize, &[f32], usize, &mut [f32], usize);

/// The products of matrices a network is computed with. Each gives the product to float32's
/// rounding, and every row and column of `c` it is asked for; which bits, its order of sums
/// decides.
#[derive(Debug, Clone, Copy)]
pub struct Kernels {
    /// What a test or a log calls them.
    pub name: &'static str,
    pub nt: GemmNt,
    pub nn: GemmNn,
}

impl Kernels {
    /// Ours, as the compiler makes them for every processor of this kind.
    pub const PORTABLE: Self = Self {
        name: "portable",
        nt: gemm_nt,
        nn: gemm_nn,
    };
}

impl Default for Kernels {
    fn default() -> Self {
        Self::PORTABLE
    }
}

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
/// Whether this build multiplies and adds in one rounding.
const FUSED: bool = cfg!(any(target_arch = "aarch64", target_feature = "fma"));

#[inline(always)]
fn fused<const F: bool>(a: f32, b: f32, c: f32) -> f32 {
    if F { a.mul_add(b, c) } else { a * b + c }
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
    blocks::<ROWS, COLUMNS, FUSED>(m, n, k, alpha, a, lda, b, ldb, c, ldc);
}

/// [`gemm_nt`] with a fused multiply-add at each step, in blocks of 4 × 4: what [`gemm_nt`] is
/// on a 64-bit Arm, and [`gemm_nt_avx2_fma`] on x86-64. Elsewhere each multiply-add is a call to
/// the C library's, which every C library rounds once, so its bits are the same and it is slow.
#[allow(clippy::too_many_arguments)]
pub fn gemm_nt_fused(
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
    blocks::<4, 4, true>(m, n, k, alpha, a, lda, b, ldb, c, ldc);
}

/// [`gemm_nt_fused`], compiled for a processor with AVX2 and FMA: 1.7 times as fast on x86-64 (a Xeon),
/// with the bits of a 64-bit Arm.
///
/// # Safety
///
/// Only on a processor that has AVX2 and FMA, which `pacer-platform-native` asks before it
/// calls this; it is safe Rust otherwise.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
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
    blocks::<4, 4, true>(m, n, k, alpha, a, lda, b, ldb, c, ldc);
}

/// The product, block by block. Each block of the weight is read once and the activations,
/// the smaller, again for each.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn blocks<const R: usize, const C: usize, const F: bool>(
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
    let mut j = 0;
    while j + C <= n {
        let mut i = 0;
        while i + R <= m {
            block::<R, C, F>(k, alpha, a, lda, i, b, ldb, j, c, ldc);
            i += R;
        }
        // The rows left two at a time, so that each block of the weight is read once more and
        // not twice: the network's 14 rows leave two. Each number is summed as in any block.
        while R > 2 && i + 2 <= m {
            block::<2, C, F>(k, alpha, a, lda, i, b, ldb, j, c, ldc);
            i += 2;
        }
        while i < m {
            block::<1, C, F>(k, alpha, a, lda, i, b, ldb, j, c, ldc);
            i += 1;
        }
        j += C;
    }
    while j < n {
        let mut i = 0;
        while i + R <= m {
            block::<R, 1, F>(k, alpha, a, lda, i, b, ldb, j, c, ldc);
            i += R;
        }
        while i < m {
            block::<1, 1, F>(k, alpha, a, lda, i, b, ldb, j, c, ldc);
            i += 1;
        }
        j += 1;
    }
}

/// `R` rows of `a` from `i` against `C` rows of `b` from `j`.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn block<const R: usize, const C: usize, const F: bool>(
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
                    sums[r][q][l] = fused::<F>(av[r][l], bv[q][l], sums[r][q][l]);
                }
            }
        }
    }
    for r in 0..R {
        for q in 0..C {
            let mut sum = halve(sums[r][q]);
            for l in whole * LANES..k {
                sum = fused::<F>(a_rows[r][l], b_rows[q][l], sum);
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
    rows::<FUSED>(m, n, k, a, lda, b, ldb, c, ldc);
}

/// [`gemm_nn`] with a fused multiply-add at each step, as [`gemm_nt_fused`] is to [`gemm_nt`].
#[allow(clippy::too_many_arguments)]
pub fn gemm_nn_fused(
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
    rows::<true>(m, n, k, a, lda, b, ldb, c, ldc);
}

/// [`gemm_nn_fused`] compiled for AVX2 and FMA, as [`gemm_nt_avx2_fma`] is.
///
/// # Safety
///
/// As for [`gemm_nt_avx2_fma`].
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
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
    rows::<true>(m, n, k, a, lda, b, ldb, c, ldc);
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn rows<const F: bool>(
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
                *o = fused::<F>(weight, *value, *o);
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
    pub fn apply(&self, kernels: &Kernels, x: &[f32], m: usize, y: &mut [f32]) {
        (kernels.nt)(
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
        // The powers first and their sum after, so that the first loop is vectorized; the sum
        // is taken in the order it always was.
        for v in row.iter_mut() {
            *v = exp(*v - most);
        }
        let sum = row.iter().fold(0.0, |sum, v| sum + v);
        for v in row.iter_mut() {
            *v /= sum;
        }
    }
}

/// e^x, in float32: Cephes's `expf` (a reduction by ln 2 in two parts and a polynomial of
/// degree 6), within 2 units in the last place of the true value. Only additions and
/// multiplications, each rounded once (Rust fuses none of them), so every machine gives the
/// same bits, whatever its C library, and the compiler vectorizes a loop of it.
///
/// A result below float32's smallest normal number (x under -87.34) is 0, and one above its
/// largest is infinity; NaN stays NaN. 0 where the C library would give a number under 1.2e-38
/// changes nothing the networks compute: a softmax's masked scores must be exactly 0.
#[inline]
#[must_use]
pub fn exp(x: f32) -> f32 {
    /// `ln(f32::MAX)` and `ln(f32::MIN_POSITIVE)`.
    const HIGH: f32 = 88.72284;
    const LOW: f32 = -87.33655;
    /// ln 2 in its first 9 bits, so that `n` times it is exact, and the rest of it.
    const LN2_HIGH: f32 = 0.693_359_4;
    const LN2_LOW: f32 = -0.000_212_194_44;
    /// 1.5 · 2^23: a sum this large has no fraction, so adding it and taking it away rounds
    /// to the nearest whole number.
    const ROUND: f32 = 12_582_912.0;
    let z = x.clamp(LOW, HIGH);
    let n = (z * std::f32::consts::LOG2_E + ROUND) - ROUND;
    let r = (z - n * LN2_HIGH) - n * LN2_LOW;
    let p = ((((0.000_198_756_91 * r + 0.001_398_199_9) * r + 0.008_333_452) * r + 0.041_665_796)
        * r
        + 0.166_666_66)
        * r
        + 0.5;
    let y = p * (r * r) + r + 1.0;
    // 2^n is two powers of 2, each a normal float32 for every n here (-126 to 128).
    let n = n as i32;
    let half = n >> 1;
    let y = y * power_of_two(half) * power_of_two(n - half);
    if x > HIGH {
        f32::INFINITY
    } else if x < LOW {
        0.0
    } else {
        y
    }
}

/// 2^n, for n from -126 to 127.
#[inline(always)]
fn power_of_two(n: i32) -> f32 {
    f32::from_bits(((n + 127) as u32) << 23)
}

/// `1 / (1 + e^-x)`.
#[inline]
#[must_use]
pub fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + exp(-x))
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
    if x > 20.0 { x } else { exp(x).ln_1p() }
}

/// What each portable kernel and [`exp`] give on fixed numbers, as one hash: a change to an
/// order of sums, to a block or to the polynomial changes it. The same on every machine, as the
/// operations are IEEE's and the C library's multiply-add rounds once (that of x86-64's
/// baseline is not fused, so it has a hash of its own). Public for the program's tests, which
/// hold the kernels it chooses to them.
pub mod golden {
    use super::*;

    /// [`gemm_nt_fused`] and [`gemm_nn_fused`]: [`Kernels::PORTABLE`] on a 64-bit Arm, and
    /// the kernels for x86-64 with AVX2.
    pub const FUSED: u64 = 0xfd2c_ed96_51cc_577b;
    /// The kernels in blocks of 4 × 2 without fusing: [`Kernels::PORTABLE`] on x86-64.
    pub const PLAIN: u64 = 0xf54d_fec8_b8b3_420a;
    /// [`exp`].
    pub const EXP: u64 = 0x8764_761d_9336_8b7f;

    /// Timestral 5M's shapes for an answer of hours (14 rows), and every edge of the blocks.
    const SHAPES: [(usize, usize, usize); 9] = [
        (14, 768, 64),
        (14, 192, 768),
        (14, 576, 192),
        (14, 14, 32),
        (13, 11, 33),
        (5, 7, 9),
        (6, 4, 3),
        (1, 3, 5),
        (1, 1, 1),
    ];

    /// FNV-1a over the bits of every product of `nt` and `nn` on [`SHAPES`].
    #[must_use]
    pub fn of_kernels(kernels: &Kernels) -> u64 {
        let mut hash = Hash::new();
        for (seed, (m, n, k)) in SHAPES.into_iter().enumerate() {
            let a = numbers(m * k, 2 * seed);
            let b = numbers(n * k, 2 * seed + 1);
            let mut c = vec![0.0; m * n];
            (kernels.nt)(m, n, k, 0.5, &a, k, &b, k, &mut c, n);
            hash.add(&c);
            // `a` as m × k times `b` as k × n.
            (kernels.nn)(m, n, k, &a, k, &b, n, &mut c, n);
            hash.add(&c);
        }
        hash.0
    }

    /// FNV-1a over the bits of [`exp`] at 20,001 points from -90 to 90, and at its edges.
    #[must_use]
    pub fn of_exp() -> u64 {
        let mut hash = Hash::new();
        let points: Vec<f32> = (-10_000..=10_000)
            .map(|i| exp(i as f32 * 0.009))
            .chain(
                [
                    0.0,
                    -0.0,
                    f32::MIN_POSITIVE,
                    88.72283,
                    -87.33654,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                ]
                .map(exp),
            )
            .collect();
        hash.add(&points);
        hash.0
    }

    /// Numbers in [-0.5, 0.5) from a seed (xorshift), the same on every machine.
    #[must_use]
    pub fn numbers(count: usize, seed: usize) -> Vec<f32> {
        let mut state = (seed as u32).wrapping_mul(2_654_435_761).wrapping_add(1);
        (0..count)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state >> 8) as f32 / (1u32 << 24) as f32 - 0.5
            })
            .collect()
    }

    struct Hash(u64);

    impl Hash {
        fn new() -> Self {
            Self(0xcbf2_9ce4_8422_2325)
        }

        fn add(&mut self, values: &[f32]) {
            for value in values {
                for byte in value.to_bits().to_le_bytes() {
                    self.0 ^= u64::from(byte);
                    self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
    }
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

    const FUSED_KERNELS: Kernels = Kernels {
        name: "fused",
        nt: gemm_nt_fused,
        nn: gemm_nn_fused,
    };
    /// x86-64's portable kernels, on any machine.
    const PLAIN_KERNELS: Kernels = Kernels {
        name: "plain",
        nt: plain_nt,
        nn: plain_nn,
    };

    #[allow(clippy::too_many_arguments)]
    fn plain_nt(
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
        blocks::<4, 2, false>(m, n, k, alpha, a, lda, b, ldb, c, ldc);
    }

    #[allow(clippy::too_many_arguments)]
    fn plain_nn(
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
        rows::<false>(m, n, k, a, lda, b, ldb, c, ldc);
    }

    #[test]
    fn a_product_by_hand() {
        // [1 2 3; 4 5 6] · [1 0 -1; 2 1 0]ᵀ = [1+0-3, 2+2+0; 4+0-6, 8+5+0].
        let a = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let b = [1.0, 0.0, -1.0, 2.0, 1.0, 0.0];
        for kernels in [Kernels::PORTABLE, FUSED_KERNELS, PLAIN_KERNELS] {
            let mut c = [0.0; 4];
            (kernels.nt)(2, 2, 3, 1.0, &a, 3, &b, 3, &mut c, 2);
            assert_eq!(c, [-2.0, 4.0, -2.0, 13.0], "{}", kernels.name);
            (kernels.nt)(2, 2, 3, 0.5, &a, 3, &b, 3, &mut c, 2);
            assert_eq!(c, [-1.0, 2.0, -1.0, 6.5], "{}", kernels.name);
        }
    }

    #[test]
    fn every_edge_of_the_kernel_gives_the_product() {
        // Rows and columns left over from its blocks, and depths left over from its lanes.
        for kernels in [Kernels::PORTABLE, FUSED_KERNELS, PLAIN_KERNELS] {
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
                (kernels.nt)(m, n, k, 1.0, &a, k, &b, k, &mut c, n);
                let want = naive_nt(m, n, k, &a, &b);
                for (got, want) in c.iter().zip(&want) {
                    assert_eq!(f64::from(*got), *want, "{} {m}x{n}x{k}", kernels.name);
                }
            }
        }
    }

    #[test]
    fn strides_leave_the_rest_of_a_row_alone() {
        for kernels in [Kernels::PORTABLE, FUSED_KERNELS, PLAIN_KERNELS] {
            // a is 2 × 3 inside rows of 4, c is 2 × 2 inside rows of 3.
            let a = [1.0, 2.0, 3.0, 99.0, 4.0, 5.0, 6.0, 99.0];
            let b = [1.0, 1.0, 1.0, 0.0, 0.0, 2.0];
            let mut c = [7.0; 6];
            (kernels.nt)(2, 2, 3, 1.0, &a, 4, &b, 3, &mut c, 3);
            assert_eq!(c, [6.0, 6.0, 7.0, 15.0, 12.0, 7.0], "{}", kernels.name);
            let mut d = [0.0; 4];
            // [1 2; 3 4] · [1 0; 1 1] = [3 2; 7 4].
            let (x, y) = ([1.0, 2.0, 3.0, 4.0], [1.0, 0.0, 1.0, 1.0]);
            (kernels.nn)(2, 2, 2, &x, 2, &y, 2, &mut d, 2);
            assert_eq!(d, [3.0, 2.0, 7.0, 4.0], "{}", kernels.name);
        }
    }

    /// The bits of each kernel, on every machine. A new hash means a new order of sums: say why
    /// in the commit, and hold the network to PyTorch again.
    #[test]
    fn each_kernel_keeps_its_bits() {
        let fused = golden::of_kernels(&FUSED_KERNELS);
        let plain = golden::of_kernels(&PLAIN_KERNELS);
        assert_eq!(
            (fused, plain),
            (golden::FUSED, golden::PLAIN),
            "{fused:#018x} {plain:#018x}"
        );
        let portable = golden::of_kernels(&Kernels::PORTABLE);
        #[cfg(target_arch = "aarch64")]
        assert_eq!(portable, golden::FUSED);
        #[cfg(all(target_arch = "x86_64", not(target_feature = "fma")))]
        assert_eq!(portable, golden::PLAIN);
        let _ = portable;
    }

    #[test]
    fn exp_keeps_its_bits() {
        let exp = golden::of_exp();
        assert_eq!(exp, golden::EXP, "{exp:#018x}");
    }

    #[test]
    fn exp_is_within_two_units_in_the_last_place() {
        let mut worst = 0.0f64;
        for i in -873_365..=887_228 {
            let x = i as f32 * 1e-4;
            let want = f64::from(x).exp();
            let got = f64::from(exp(x));
            // A unit in the last place of the true value, as float32.
            let unit = f64::from((want as f32).abs().next_up() - (want as f32).abs());
            worst = worst.max((got - want).abs() / unit);
        }
        assert!(worst <= 2.0, "{worst} units");
    }

    #[test]
    fn exp_at_its_edges() {
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(exp(-0.0), 1.0);
        assert!((exp(1.0) - std::f32::consts::E).abs() <= f32::EPSILON * 3.0);
        assert_eq!(exp(f32::NEG_INFINITY), 0.0);
        assert_eq!(exp(-88.0), 0.0);
        assert_eq!(exp(f32::INFINITY), f32::INFINITY);
        assert_eq!(exp(89.0), f32::INFINITY);
        assert!(exp(88.72).is_finite() && exp(88.72) > 3.3e38);
        assert!(exp(-87.33) >= f32::MIN_POSITIVE * 0.99);
        assert!(exp(f32::NAN).is_nan());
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
        layer.apply(&Kernels::PORTABLE, &[1.0, 1.0, 2.0, 3.0], 2, &mut y);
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
        // A row that may read only itself has weight exactly 1 there.
        let mut alone = [3.0, f32::NEG_INFINITY, f32::NEG_INFINITY];
        softmax_rows(&mut alone, 3);
        assert_eq!(alone, [1.0, 0.0, 0.0]);
    }

    #[test]
    fn the_activations_by_hand() {
        assert_eq!(sigmoid(0.0), 0.5);
        assert!((sigmoid(2.0) - 0.880_797_1).abs() < 1e-6);
        assert_eq!(sigmoid(100.0), 1.0);
        assert_eq!(sigmoid(-100.0), 0.0);
        let mut x = [0.0, 1.0, -1.0];
        silu(&mut x);
        assert_eq!(x[0], 0.0);
        assert!((x[1] - 0.731_058_6).abs() < 1e-6);
        assert!((x[2] + 0.268_941_4).abs() < 1e-6);
        let mut x = [0.5, -2.0];
        sigmoid_in_place(&mut x);
        assert!((x[0] - 0.622_459_3).abs() < 1e-6 && (x[1] - 0.119_202_92).abs() < 1e-6);
        assert!((softplus(0.0) - 2f32.ln()).abs() < 1e-7);
        assert_eq!(softplus(25.0), 25.0);
        assert!(softplus(-30.0) > 0.0 && softplus(-30.0) < 1e-12);
    }
}
