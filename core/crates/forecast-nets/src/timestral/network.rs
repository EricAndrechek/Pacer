//! `layers.py`, `masks.py` and `model.py`: the network and its forecast of one block.
//!
//! Each row is normalised causally per patch, patches are embedded from `[values, missing]`,
//! and a transformer runs across time and across the variates of a series over the context's
//! patches followed by learned forecast-query tokens. The quantiles of every step to come are
//! read from those tokens. The attention masks are made here from what was observed, as the
//! Python makes them.
//!
//! Only the path without covariates is ported: no forecast of a limit gives the network
//! anything but the limit's own series. `struct-timestral-*`, which does, waits for its own
//! port (stage 3.3 of the plan), with its fixture.

use std::borrow::Cow;

use crate::Error;
use crate::safetensors::SafeTensors;
use crate::tensor::{
    Kernels, Linear, add, multiply, rms_norm, rms_norm_in_place, sigmoid_in_place, silu,
    softmax_rows, softplus,
};
use crate::timestral::config::{Config, Gate};
use crate::timestral::scaler::{causal_patch_loc_scale, clamp_nonfinite, squash, unsquash};

/// What attention may not read: added to its scores.
const BLOCKED: f32 = f32::NEG_INFINITY;

/// `ResidualBlock`: `output(silu(hidden(x))) + residual(x)`.
#[derive(Debug, Clone)]
struct Residual<'w> {
    hidden: Linear<'w>,
    output: Linear<'w>,
    residual: Linear<'w>,
}

#[derive(Debug, Clone)]
struct Attention<'w> {
    /// Across time; else across the variates of a series.
    time: bool,
    norm: Cow<'w, [f32]>,
    qkv: Linear<'w>,
    o: Linear<'w>,
    gate: Option<Linear<'w>>,
}

#[derive(Debug, Clone)]
struct Block<'w> {
    attentions: Vec<Attention<'w>>,
    mlp_norm: Cow<'w, [f32]>,
    w12: Linear<'w>,
    w3: Linear<'w>,
}

/// A Timestral network, its weights borrowed from the bytes they were read from.
#[derive(Debug, Clone)]
pub struct Timestral<'w> {
    pub(crate) config: Config,
    parameters: usize,
    /// What its matrices are multiplied with.
    kernels: Kernels,
    patch_proj: Residual<'w>,
    forecast_query: Cow<'w, [f32]>,
    layers: Vec<Block<'w>>,
    out_norm: Cow<'w, [f32]>,
    head: Residual<'w>,
    /// `SinCosRoPE`'s table: `head_dim / 2` entries, 0 from `rope_dim / 2` on (no turn for
    /// the dimensions it leaves alone).
    inv_freq: Vec<f32>,
}

impl<'w> Timestral<'w> {
    /// The network of `config.json` and `model.safetensors`. Every tensor it needs must be
    /// there, of its exact shape.
    pub fn load(config: &[u8], weights: &'w [u8]) -> Result<Self, Error> {
        let config = Config::parse(config)?;
        let file = SafeTensors::parse(weights)?;
        let (d, ps) = (config.d_model, config.patch_size);
        let linear =
            |name: &str, inp: usize, out: usize, bias: bool| -> Result<Linear<'w>, Error> {
                Ok(Linear {
                    weight: file.floats(&format!("{name}.weight"), &[out, inp])?,
                    bias: if bias {
                        Some(file.floats(&format!("{name}.bias"), &[out])?)
                    } else {
                        None
                    },
                    inp,
                    out,
                })
            };
        let residual = |name: &str, inp, hidden, out, bias| -> Result<Residual<'w>, Error> {
            Ok(Residual {
                hidden: linear(&format!("{name}.hidden_layer"), inp, hidden, bias)?,
                output: linear(&format!("{name}.output_layer"), hidden, out, bias)?,
                residual: linear(&format!("{name}.residual_layer"), inp, out, bias)?,
            })
        };
        let mut layers = Vec::with_capacity(config.block_schedule.len());
        for (i, kind) in config.block_schedule.iter().enumerate() {
            let p = format!("transformer.layers.{i}");
            let mut attentions = Vec::new();
            for (j, time) in kind.axes().iter().enumerate() {
                let gate = if *time {
                    config.time_attn_gate
                } else {
                    config.variate_attn_gate
                };
                let bias = config.attn_bias;
                attentions.push(Attention {
                    time: *time,
                    norm: file.floats(&format!("{p}.attn_norms.{j}.scale"), &[d])?,
                    qkv: linear(&format!("{p}.attns.{j}.wQKV"), d, 3 * d, bias)?,
                    o: linear(&format!("{p}.attns.{j}.wO"), d, d, bias)?,
                    gate: match gate {
                        Gate::SdpaSigmoid => {
                            Some(linear(&format!("{p}.attns.{j}._gate"), d, d, bias)?)
                        }
                        Gate::None => None,
                    },
                });
            }
            let f = config.mlp_hidden_dim;
            layers.push(Block {
                attentions,
                mlp_norm: file.floats(&format!("{p}.mlp_norm.scale"), &[d])?,
                w12: linear(&format!("{p}.mlp.w12"), d, 2 * f, config.mlp_bias)?,
                w3: linear(&format!("{p}.mlp.w3"), f, d, config.mlp_bias)?,
            });
        }
        // `_build_inv_freq`, in float32 as torch makes it.
        let (hd, rd) = (config.head_dim(), config.rope_dim());
        let mut inv_freq = vec![0.0f32; hd / 2];
        for (k, inv) in inv_freq.iter_mut().take(rd / 2).enumerate() {
            *inv = 1.0 / (config.rope_theta as f32).powf((2 * k) as f32 / rd as f32);
        }
        Ok(Self {
            patch_proj: residual("representation.patch_proj", 2 * ps, 4 * d, d, true)?,
            forecast_query: file.floats("representation.forecast_query", &[d])?,
            layers,
            out_norm: file.floats("transformer.out_norm.scale", &[d])?,
            head: residual("head.projection", d, 4 * d, ps * config.quantiles(), false)?,
            inv_freq,
            parameters: file.parameters()?,
            kernels: Kernels::PORTABLE,
            config,
        })
    }

    /// The same network, its matrices multiplied with `kernels` ([`Kernels::PORTABLE`] until
    /// then). Its answers then have their bits, not those of [`Kernels::PORTABLE`].
    #[must_use]
    pub fn with_kernels(mut self, kernels: Kernels) -> Self {
        self.kernels = kernels;
        self
    }

    /// What its matrices are multiplied with.
    #[must_use]
    pub fn kernels(&self) -> &Kernels {
        &self.kernels
    }

    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// How many numbers its weights hold.
    #[must_use]
    pub fn parameters(&self) -> usize {
        self.parameters
    }

    /// `_predict_context_only`: `rows` rows of `t` steps (a whole number of patches), each
    /// of the series `groups` says, then `h` forecast patches after them. Quantiles in the
    /// rows' own units, `(rows, h · patch, quantiles)`, rising along the last.
    pub(crate) fn predict_block(
        &self,
        inputs: &[f32],
        observed: &[bool],
        rows: usize,
        groups: &[usize],
        h: usize,
    ) -> Vec<f32> {
        let c = &self.config;
        let ps = c.patch_size;
        let t = inputs.len() / rows;
        let (context, seq) = (t / ps, t / ps + h);
        let mut loc = vec![0.0; rows * t];
        let mut scale = vec![0.0; rows * t];
        for r in 0..rows {
            let span = r * t..(r + 1) * t;
            causal_patch_loc_scale(
                &inputs[span.clone()],
                &observed[span.clone()],
                ps,
                c.minimum_scale,
                &mut loc[span.clone()],
                &mut scale[span],
            );
        }
        let scaled: Vec<f32> = (0..rows * t)
            .map(|i| squash(inputs[i], loc[i], scale[i], observed[i], c.use_asinh))
            .collect();

        // Masks and positions, from what was observed only.
        let seen = observed_patches(observed, rows, context, ps);
        let valid = key_validity(&seen, rows, context, c.attend_missing_patches);
        let time_mask = forecast_time_mask(context, h, &valid, rows);
        let variate_mask = variate_mask(groups, &valid, rows, context, h);
        let first = group_first_observed(&seen, rows, context, groups);
        let mut positions = vec![0i64; rows * seq];
        for r in 0..rows {
            for p in 0..seq {
                positions[r * seq + p] = p as i64 - first[r] as i64;
            }
        }

        let d = c.d_model;
        let mut x = vec![0.0; rows * seq * d];
        self.embed(&scaled, observed, rows, t, &mut x, seq);
        for r in 0..rows {
            for p in context..seq {
                x[(r * seq + p) * d..][..d].copy_from_slice(&self.forecast_query);
            }
        }
        self.transformer(
            &mut x,
            rows,
            seq,
            &time_mask,
            variate_mask.as_deref(),
            &positions,
        );
        // Every step of a row's last context patch has that patch's frame.
        let anchor = |r: usize| {
            (
                loc[r * t + (context - 1) * ps],
                scale[r * t + (context - 1) * ps],
            )
        };
        self.head_quantiles(&x, rows, seq, context, h, anchor)
    }

    /// `PatchRepresentation`: `[values, missing]` of each patch through the patch block, into
    /// the first `t / patch` tokens of each row of `x`.
    fn embed(
        &self,
        scaled: &[f32],
        observed: &[bool],
        rows: usize,
        t: usize,
        x: &mut [f32],
        seq: usize,
    ) {
        let (ps, d) = (self.config.patch_size, self.config.d_model);
        let n = t / ps;
        let m = rows * n;
        let mut input = vec![0.0; m * 2 * ps];
        for (patch, values) in input.chunks_exact_mut(2 * ps).enumerate() {
            let (r, p) = (patch / n, patch % n);
            for i in 0..ps {
                let k = r * t + p * ps + i;
                values[i] = scaled[k];
                values[ps + i] = if observed[k] { 0.0 } else { 1.0 };
            }
        }
        let mut out = vec![0.0; m * d];
        residual_block(&self.patch_proj, &self.kernels, &input, m, &mut out);
        for r in 0..rows {
            x[r * seq * d..][..n * d].copy_from_slice(&out[r * n * d..][..n * d]);
        }
    }

    /// `Transformer.forward`, with its RoPE tables and last norm, in place.
    fn transformer(
        &self,
        x: &mut [f32],
        rows: usize,
        seq: usize,
        time_mask: &[f32],
        variate_mask: Option<&[f32]>,
        positions: &[i64],
    ) {
        let c = &self.config;
        let (d, hd) = (c.d_model, c.head_dim());
        let half = hd / 2;
        let m = rows * seq;
        let eps = c.norm_eps as f32;
        // SinCosRoPE: freqs = position · inv_freq (float32), emb = [freqs, freqs].
        let mut cos = vec![0.0; m * hd];
        let mut sin = vec![0.0; m * hd];
        for (i, position) in positions.iter().enumerate() {
            let position = *position as f32;
            for k in 0..half {
                let f = self.inv_freq[k] * position;
                let (s, c) = f.sin_cos();
                cos[i * hd + k] = c;
                cos[i * hd + half + k] = c;
                sin[i * hd + k] = s;
                sin[i * hd + half + k] = s;
            }
        }
        let rope = Rope {
            cos: &cos,
            sin: &sin,
        };
        let mut xn = vec![0.0; m * d];
        for layer in &self.layers {
            for attention in &layer.attentions {
                rms_norm(x, &attention.norm, eps, &mut xn);
                if attention.time {
                    self.time_attention(attention, &xn, rows, seq, time_mask, &rope, x);
                } else {
                    self.variate_attention(attention, &xn, rows, seq, variate_mask, x);
                }
            }
            rms_norm(x, &layer.mlp_norm, eps, &mut xn);
            mlp(layer, &self.kernels, &xn, m, x);
        }
        rms_norm_in_place(x, &self.out_norm, eps);
    }

    /// Attention across time: RoPE on q and k, a masked softmax over the row's tokens, the
    /// gate and `wO`, added to `residual`. `TwoStreamMask`'s separate passes over context and
    /// horizon are one masked pass here: the context never reads the horizon, so both work
    /// out the same.
    #[allow(clippy::too_many_arguments)]
    fn time_attention(
        &self,
        a: &Attention<'_>,
        xn: &[f32],
        rows: usize,
        seq: usize,
        mask: &[f32],
        rope: &Rope<'_>,
        residual: &mut [f32],
    ) {
        let c = &self.config;
        let (d, heads, hd) = (c.d_model, c.num_heads, c.head_dim());
        let m = rows * seq;
        let mut qkv = vec![0.0; m * 3 * d];
        a.qkv.apply(&self.kernels, xn, m, &mut qkv);
        let mut out = vec![0.0; m * d];
        let (mut q, mut k, mut v) = (
            vec![0.0; seq * hd],
            vec![0.0; seq * hd],
            vec![0.0; seq * hd],
        );
        let mut scores = vec![0.0; seq * seq];
        let mut o = vec![0.0; seq * hd];
        let alpha = 1.0 / (hd as f32).sqrt();
        for r in 0..rows {
            for h in 0..heads {
                for s in 0..seq {
                    let token = r * seq + s;
                    let src = &qkv[token * 3 * d..][..3 * d];
                    let (qs, rest) = src.split_at(d);
                    let (ks, vs) = rest.split_at(d);
                    rope.turn(token, heads, h, qs, &mut q[s * hd..][..hd]);
                    rope.turn(token, heads, h, ks, &mut k[s * hd..][..hd]);
                    // The fused projection's layout is (qkv, head_dim, n_heads).
                    for (e, value) in v[s * hd..][..hd].iter_mut().enumerate() {
                        *value = vs[e * heads + h];
                    }
                }
                (self.kernels.nt)(seq, seq, hd, alpha, &q, hd, &k, hd, &mut scores, seq);
                add(&mut scores, &mask[r * seq * seq..][..seq * seq]);
                softmax_rows(&mut scores, seq);
                (self.kernels.nn)(seq, hd, seq, &scores, seq, &v, hd, &mut o, hd);
                // Heads are concatenated head first: (heads, head_dim).
                for s in 0..seq {
                    out[(r * seq + s) * d + h * hd..][..hd].copy_from_slice(&o[s * hd..][..hd]);
                }
            }
        }
        finish_attention(a, &self.kernels, xn, &mut out, m, residual);
    }

    /// Attention across the variates of a series, token slot by token slot, with no position.
    /// A row that may read no other row (one series of one variate: a limit's meter) reads
    /// only itself, so what it gets is its own value vector.
    fn variate_attention(
        &self,
        a: &Attention<'_>,
        xn: &[f32],
        rows: usize,
        seq: usize,
        mask: Option<&[f32]>,
        residual: &mut [f32],
    ) {
        let c = &self.config;
        let (d, heads, hd) = (c.d_model, c.num_heads, c.head_dim());
        let m = rows * seq;
        let mut qkv = vec![0.0; m * 3 * d];
        a.qkv.apply(&self.kernels, xn, m, &mut qkv);
        let mut out = vec![0.0; m * d];
        // Whether the row at slot `s` may read no other row.
        let alone = |s: usize, r: usize| -> bool {
            if rows <= 1 {
                return true;
            }
            let Some(mask) = mask else { return false };
            (0..rows).all(|other| other == r || mask[(s * rows + r) * rows + other] != 0.0)
        };
        let alpha = 1.0 / (hd as f32).sqrt();
        let (mut q, mut k, mut v) = (
            vec![0.0; rows * hd],
            vec![0.0; rows * hd],
            vec![0.0; rows * hd],
        );
        let mut scores = vec![0.0; rows * rows];
        let mut o = vec![0.0; rows * hd];
        for s in 0..seq {
            if (0..rows).all(|r| alone(s, r)) {
                for r in 0..rows {
                    let src = &qkv[(r * seq + s) * 3 * d + 2 * d..][..d];
                    let dst = &mut out[(r * seq + s) * d..][..d];
                    for h in 0..heads {
                        for e in 0..hd {
                            dst[h * hd + e] = src[e * heads + h];
                        }
                    }
                }
                continue;
            }
            for h in 0..heads {
                for r in 0..rows {
                    let src = &qkv[(r * seq + s) * 3 * d..][..3 * d];
                    for e in 0..hd {
                        q[r * hd + e] = src[e * heads + h];
                        k[r * hd + e] = src[d + e * heads + h];
                        v[r * hd + e] = src[2 * d + e * heads + h];
                    }
                }
                (self.kernels.nt)(rows, rows, hd, alpha, &q, hd, &k, hd, &mut scores, rows);
                if let Some(mask) = mask {
                    add(&mut scores, &mask[s * rows * rows..][..rows * rows]);
                }
                // A row allowed only itself has weight exactly 1 on itself: its value again.
                softmax_rows(&mut scores, rows);
                (self.kernels.nn)(rows, hd, rows, &scores, rows, &v, hd, &mut o, hd);
                for r in 0..rows {
                    out[(r * seq + s) * d + h * hd..][..hd].copy_from_slice(&o[r * hd..][..hd]);
                }
            }
        }
        finish_attention(a, &self.kernels, xn, &mut out, m, residual);
    }

    /// `QuantileHead` on the forecast tokens `[from, from + count)` of each row, made monotone,
    /// then undone with each row's frame (`denormalize_quantiles`): `(rows, count · patch, q)`.
    fn head_quantiles(
        &self,
        x: &[f32],
        rows: usize,
        seq: usize,
        from: usize,
        count: usize,
        anchor: impl Fn(usize) -> (f32, f32),
    ) -> Vec<f32> {
        let c = &self.config;
        let (d, ps, nq) = (c.d_model, c.patch_size, c.quantiles());
        let m = rows * count;
        let mut tokens = vec![0.0; m * d];
        for r in 0..rows {
            tokens[r * count * d..][..count * d]
                .copy_from_slice(&x[(r * seq + from) * d..][..count * d]);
        }
        let mut raw = vec![0.0; m * ps * nq];
        residual_block(&self.head, &self.kernels, &tokens, m, &mut raw);
        let widths = quantile_widths(&c.quantile_knots, c.quantile_width_factor);
        let median = c.median();
        let mut out = vec![0.0; m * ps * nq];
        for r in 0..rows {
            let (loc, scale) = anchor(r);
            for j in 0..count * ps {
                let at = (r * count * ps + j) * nq;
                let dst = &mut out[at..][..nq];
                monotone_quantiles(&raw[at..][..nq], dst, median, &widths);
                for value in dst.iter_mut() {
                    *value = unsquash(*value, loc, scale, c.use_asinh);
                }
                clamp_nonfinite(dst);
            }
        }
        out
    }
}

/// The RoPE tables of every token.
struct Rope<'a> {
    cos: &'a [f32],
    sin: &'a [f32],
}

impl Rope<'_> {
    /// Head `h` of one token's q or k (`src`, laid out `(head_dim, heads)`), turned by its
    /// position into `dst`: `x · cos + rotate_half(x) · sin`, with `rotate_half` `(-x2, x1)`.
    fn turn(&self, token: usize, heads: usize, h: usize, src: &[f32], dst: &mut [f32]) {
        let hd = dst.len();
        let half = hd / 2;
        let (cos, sin) = (&self.cos[token * hd..][..hd], &self.sin[token * hd..][..hd]);
        for e in 0..hd {
            let x = src[e * heads + h];
            let turned = if e < half {
                -src[(e + half) * heads + h]
            } else {
                src[(e - half) * heads + h]
            };
            dst[e] = x * cos[e] + turned * sin[e];
        }
    }
}

fn residual_block(b: &Residual<'_>, kernels: &Kernels, x: &[f32], m: usize, y: &mut [f32]) {
    let mut hidden = vec![0.0; m * b.hidden.out];
    b.hidden.apply(kernels, x, m, &mut hidden);
    silu(&mut hidden);
    b.output.apply(kernels, &hidden, m, y);
    let mut skip = vec![0.0; m * b.residual.out];
    b.residual.apply(kernels, x, m, &mut skip);
    add(&mut y[..m * b.residual.out], &skip);
}

/// The gate (`out · sigmoid(x · W_g)`), `wO`, and the residual's sum.
fn finish_attention(
    a: &Attention<'_>,
    kernels: &Kernels,
    xn: &[f32],
    out: &mut [f32],
    m: usize,
    residual: &mut [f32],
) {
    if let Some(gate) = &a.gate {
        let mut g = vec![0.0; m * gate.out];
        gate.apply(kernels, xn, m, &mut g);
        sigmoid_in_place(&mut g);
        multiply(out, &g);
    }
    let mut y = vec![0.0; m * a.o.out];
    a.o.apply(kernels, out, m, &mut y);
    add(residual, &y);
}

/// `FusedSwiGLU`: `w3(gate · silu(up))`, with `gate, up = w12(x).chunk(2)`, added to `residual`.
fn mlp(layer: &Block<'_>, kernels: &Kernels, xn: &[f32], m: usize, residual: &mut [f32]) {
    let f = layer.w3.inp;
    let mut u = vec![0.0; m * 2 * f];
    layer.w12.apply(kernels, xn, m, &mut u);
    let mut z = vec![0.0; m * f];
    for (z, u) in z.chunks_exact_mut(f).zip(u.chunks_exact(2 * f)) {
        z.copy_from_slice(&u[f..]);
        silu(z);
        multiply(z, &u[..f]);
    }
    let mut y = vec![0.0; m * layer.w3.out];
    layer.w3.apply(kernels, &z, m, &mut y);
    add(residual, &y);
}

/// `width_factor · dp` for each level (float32), `dp` the gap in probability to the next
/// level toward the median.
#[must_use]
pub fn quantile_widths(levels: &[f64], factor: f64) -> Vec<f32> {
    let median = levels
        .iter()
        .position(|level| *level == 0.5)
        .unwrap_or_default();
    let mut gaps = vec![0.0f64; levels.len()];
    for i in median + 1..levels.len() {
        gaps[i] = levels[i] - levels[i - 1];
    }
    for i in 0..median {
        gaps[i] = levels[i + 1] - levels[i];
    }
    // torch: `width_factor * widths_t`, widths_t float32.
    gaps.iter().map(|gap| factor as f32 * *gap as f32).collect()
}

/// `monotone_quantiles`: the median is free, and the others fan out from it as
/// `median ∓ cumsum(width · softplus(raw))`.
pub fn monotone_quantiles(raw: &[f32], out: &mut [f32], median: usize, widths: &[f32]) {
    let middle = raw[median];
    out[median] = middle;
    let mut sum = 0.0;
    for i in median + 1..raw.len() {
        sum += widths[i] * softplus(raw[i]);
        out[i] = middle + sum;
    }
    sum = 0.0;
    for i in (0..median).rev() {
        sum += widths[i] * softplus(raw[i]);
        out[i] = middle - sum;
    }
    for value in out.iter_mut() {
        *value = value.clamp(-f32::MAX, f32::MAX);
    }
}

/// `(rows, n)`: whether any step of each patch was observed.
#[must_use]
pub fn observed_patches(observed: &[bool], rows: usize, n: usize, ps: usize) -> Vec<bool> {
    (0..rows * n)
        .map(|patch| observed[patch * ps..][..ps].iter().any(|seen| *seen))
        .collect()
}

/// `compute_enc_key_validity`: a patch may be read if it was observed, or (with
/// `attend_missing`) once its row's series has begun.
#[must_use]
pub fn key_validity(seen: &[bool], rows: usize, n: usize, attend_missing: bool) -> Vec<bool> {
    if !attend_missing {
        return seen.to_vec();
    }
    let mut valid = seen.to_vec();
    for r in 0..rows {
        let mut begun = false;
        for p in 0..n {
            begun |= seen[r * n + p];
            valid[r * n + p] = seen[r * n + p] || begun;
        }
    }
    valid
}

/// `build_forecast_time_mask`, to add (0 reads, -inf does not), `(rows, s, s)` for
/// `s = context + h`: the context causal over the patches that may be read (its diagonal
/// always open), each forecast token reading the whole readable context and the forecast
/// tokens up to itself.
#[must_use]
pub fn forecast_time_mask(context: usize, h: usize, valid: &[bool], rows: usize) -> Vec<f32> {
    let s = context + h;
    let mut mask = vec![BLOCKED; rows * s * s];
    for r in 0..rows {
        let base = r * s * s;
        for i in 0..context {
            for j in 0..=i {
                if valid[r * context + j] || j == i {
                    mask[base + i * s + j] = 0.0;
                }
            }
        }
        for i in 0..h {
            for j in 0..context {
                if valid[r * context + j] {
                    mask[base + (context + i) * s + j] = 0.0;
                }
            }
            for j in 0..=i {
                mask[base + (context + i) * s + context + j] = 0.0;
            }
        }
    }
    mask
}

/// `build_two_stream_variate_mask` without covariates, to add, `(context + h, rows, rows)`, or
/// `None` for one row: a row reads the other rows of its series, on a context slot only those
/// that may be read there, and always itself.
#[must_use]
pub fn variate_mask(
    groups: &[usize],
    valid: &[bool],
    rows: usize,
    context: usize,
    h: usize,
) -> Option<Vec<f32>> {
    if rows <= 1 {
        return None;
    }
    let slots = context + h;
    let mut mask = vec![BLOCKED; slots * rows * rows];
    for s in 0..slots {
        for q in 0..rows {
            for k in 0..rows {
                let reads = groups[q] == groups[k] && (s >= context || valid[k * context + s]);
                if reads || q == k {
                    mask[(s * rows + q) * rows + k] = 0.0;
                }
            }
        }
    }
    Some(mask)
}

/// `group_first_observed_patch(...)[inverse]`: for each row, the first patch any row of its
/// series observed (0 if none did).
#[must_use]
pub fn group_first_observed(seen: &[bool], rows: usize, n: usize, groups: &[usize]) -> Vec<usize> {
    let first = |group: usize| {
        (0..rows)
            .filter(|r| groups[*r] == group)
            .filter_map(|r| (0..n).find(|p| seen[r * n + p]))
            .min()
            .unwrap_or_default()
    };
    groups.iter().map(|group| first(*group)).collect()
}
