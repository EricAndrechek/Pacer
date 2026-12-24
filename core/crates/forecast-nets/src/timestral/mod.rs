//! Timestral (Mistral AI), a hand port of `github.com/mistralai/timestral` at
//! `a534bdbd244d64f3d9d743f46c7bf6fc330ed4ff`, by way of 0.9's Swift. The code is Apache-2.0;
//! the weights are Mistral AI's under their own licence ([`crate::pins`]).
//!
//! ```text
//! config.json, model.safetensors ──▶ Timestral::load ──▶ Timestral::forecast ──▶ Quantiles
//! ```

pub mod config;
pub mod forecaster;
pub mod network;
pub mod scaler;

pub use config::Config;
pub use forecaster::Quantiles;
pub use network::Timestral;
