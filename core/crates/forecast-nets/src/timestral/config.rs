//! `config.py` `TimestralConfig`: the fields that change the forward pass, read from the
//! `config.json` that comes with the weights.

use serde::Deserialize;

use crate::Error;

/// A network's shape and the choices it was trained with.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Config {
    pub patch_size: usize,
    pub d_model: usize,
    pub num_heads: usize,
    pub mlp_hidden_dim: usize,
    pub block_schedule: Vec<Layer>,
    pub quantile_knots: Vec<f64>,
    pub block_size: usize,
    pub context_length: usize,
    #[serde(default = "rope_theta")]
    pub rope_theta: f64,
    #[serde(default = "rope_partial_factor")]
    pub rope_partial_factor: f64,
    #[serde(default = "norm_eps")]
    pub norm_eps: f64,
    #[serde(default)]
    pub attn_bias: bool,
    #[serde(default)]
    pub mlp_bias: bool,
    #[serde(default = "sdpa_sigmoid")]
    pub time_attn_gate: Gate,
    #[serde(default = "sdpa_sigmoid")]
    pub variate_attn_gate: Gate,
    #[serde(default = "minimum_scale")]
    pub minimum_scale: f64,
    #[serde(default = "yes")]
    pub use_asinh: bool,
    #[serde(default)]
    pub stabilize_with_global: bool,
    #[serde(default = "yes")]
    pub attend_missing_patches: bool,
    #[serde(default = "quantile_width_factor")]
    pub quantile_width_factor: f64,
    /// Covariates are not ported: the network runs on its target series alone. The 5M config
    /// says `true` (its weights have the layers), which is the same network when no covariate
    /// is given, as none is here.
    #[serde(default)]
    pub covariate_enabled: bool,
    /// Whether the context and the horizon attend apart. This port has only the split one.
    #[serde(default = "yes")]
    pub split_context_horizon_attn: bool,
}

/// A layer of the schedule: which attention it runs before its MLP, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    Time,
    Variate,
    TimeVariate,
    VariateTime,
}

impl Layer {
    /// Its attentions in order: `true` across time, `false` across the series' variates.
    #[must_use]
    pub fn axes(self) -> &'static [bool] {
        match self {
            Self::Time => &[true],
            Self::Variate => &[false],
            Self::TimeVariate => &[true, false],
            Self::VariateTime => &[false, true],
        }
    }
}

/// What gates an attention's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    None,
    /// `out · sigmoid(x · W_g)`.
    SdpaSigmoid,
}

fn rope_theta() -> f64 {
    10_000.0
}
fn rope_partial_factor() -> f64 {
    0.5
}
fn norm_eps() -> f64 {
    1e-6
}
fn sdpa_sigmoid() -> Gate {
    Gate::SdpaSigmoid
}
fn minimum_scale() -> f64 {
    1e-6
}
fn yes() -> bool {
    true
}
fn quantile_width_factor() -> f64 {
    2.0
}

impl Config {
    /// `config.json`, checked as `config.py` checks it.
    pub fn parse(json: &[u8]) -> Result<Self, Error> {
        let config: Self = serde_json::from_slice(json).map_err(|_| Error::Config)?;
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<(), Error> {
        let fine = self.patch_size > 0
            && self.d_model > 0
            && self.mlp_hidden_dim > 0
            && !self.block_schedule.is_empty()
            && self.rope_theta > 0.0
            && self.minimum_scale > 0.0
            // The one attention this port has (config.py's default).
            && self.split_context_horizon_attn
            && self.num_heads > 0
            && self.d_model.is_multiple_of(self.num_heads)
            && self.rope_dim() > 0
            && self.rope_dim().is_multiple_of(2)
            && self.rope_dim() <= self.head_dim()
            && self.block_size > 0
            && self.context_length >= self.patch_size
            && self.quantile_knots.contains(&0.5)
            && self.quantile_knots.windows(2).all(|pair| pair[0] < pair[1])
            // The advancing refine frame needs it off (config.py refuses it too).
            && !self.stabilize_with_global;
        if fine { Ok(()) } else { Err(Error::Config) }
    }

    #[must_use]
    pub fn head_dim(&self) -> usize {
        self.d_model / self.num_heads
    }

    /// Head dimensions turned by RoPE: `int(head_dim · rope_partial_factor)`.
    #[must_use]
    pub fn rope_dim(&self) -> usize {
        // As Python's int() of a float: toward zero.
        (self.head_dim() as f64 * self.rope_partial_factor) as usize
    }

    #[must_use]
    pub fn quantiles(&self) -> usize {
        self.quantile_knots.len()
    }

    /// Where 0.5 is among the knots, which [`Config::parse`] made sure of.
    #[must_use]
    pub fn median(&self) -> usize {
        self.quantile_knots
            .iter()
            .position(|knot| *knot == 0.5)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIVE_M: &str = r#"{"patch_size": 32, "d_model": 192, "num_heads": 3, "mlp_hidden_dim": 512,
        "block_schedule": ["time", "time", "time", "time_variate", "time", "time", "time", "time_variate"],
        "quantile_knots": [0.01, 0.05, 0.1, 0.15, 0.2, 0.25, 0.3, 0.35, 0.4, 0.45, 0.5, 0.55, 0.6, 0.65,
            0.7, 0.75, 0.8, 0.85, 0.9, 0.95, 0.99],
        "block_size": 32, "context_length": 32768, "rope_theta": 10000.0, "rope_partial_factor": 0.5,
        "norm_eps": 1e-06, "attn_bias": false, "mlp_bias": false, "time_attn_gate": "sdpa_sigmoid",
        "variate_attn_gate": "sdpa_sigmoid", "minimum_scale": 1e-06, "use_asinh": true,
        "stabilize_with_global": false, "covariate_enabled": true, "split_context_horizon_attn": true,
        "attend_missing_patches": true, "quantile_width_factor": 3.0}"#;

    #[test]
    fn the_five_m_config_reads() {
        let config = Config::parse(FIVE_M.as_bytes()).unwrap();
        assert_eq!(config.head_dim(), 64);
        assert_eq!(config.rope_dim(), 32);
        assert_eq!(config.quantiles(), 21);
        assert_eq!(config.median(), 10);
        assert_eq!(config.block_schedule[3], Layer::TimeVariate);
        assert_eq!(config.block_schedule[3].axes(), &[true, false]);
        assert_eq!(config.quantile_width_factor, 3.0);
        assert_eq!(config.time_attn_gate, Gate::SdpaSigmoid);
    }

    #[test]
    fn an_empty_schedule_is_refused() {
        let start = FIVE_M.find(r#""block_schedule": ["#).unwrap();
        let end = FIVE_M[start..].find(']').unwrap() + start + 1;
        let changed = format!(
            "{}\"block_schedule\": []{}",
            &FIVE_M[..start],
            &FIVE_M[end..]
        );
        assert_eq!(Config::parse(changed.as_bytes()), Err(Error::Config));
    }

    #[test]
    fn a_config_this_port_does_not_run_is_refused() {
        for (from, to) in [
            (r#""num_heads": 3"#, r#""num_heads": 5"#),
            (
                r#""stabilize_with_global": false"#,
                r#""stabilize_with_global": true"#,
            ),
            (
                r#""time_attn_gate": "sdpa_sigmoid""#,
                r#""time_attn_gate": "softmax_gate""#,
            ),
            (r#""time_variate", "time""#, r#""time_variate", "space""#),
            (r#""mlp_hidden_dim": 512"#, r#""mlp_hidden_dim": 0"#),
            (r#""d_model": 192"#, r#""d_model": 0"#),
            (r#""block_size": 32"#, r#""block_size": 0"#),
            (r#""patch_size": 32"#, r#""patch_size": 0"#),
            (r#""context_length": 32768"#, r#""context_length": 16"#),
            (
                r#""split_context_horizon_attn": true"#,
                r#""split_context_horizon_attn": false"#,
            ),
            (r#"0.45, 0.5, 0.55"#, r#"0.45, 0.55"#),
            (r#"0.01, 0.05"#, r#"0.05, 0.01"#),
            (
                r#""rope_partial_factor": 0.5"#,
                r#""rope_partial_factor": 0.01"#,
            ),
        ] {
            let changed = FIVE_M.replace(from, to);
            assert_ne!(changed, FIVE_M, "{from}");
            assert_eq!(
                Config::parse(changed.as_bytes()),
                Err(Error::Config),
                "{to}"
            );
        }
    }
}
