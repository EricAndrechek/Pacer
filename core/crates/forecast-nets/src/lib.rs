//! Pretrained forecasting networks, ported by hand, as Pacer 0.9 ran them: from the bytes of a
//! network's weights and a limit's readings to where the limit stands at its reset.
//!
//! One network so far, Timestral 5M (Mistral AI), on the meter's cumulative burn
//! (`fm-timestral-5m-meter` in 0.9's arena). Its code is a translation of 0.9's Swift
//! (`PacerCore/Sources/PacerCore/Forecast/Arena/Kit/FM/`), itself a translation of Mistral AI's
//! Python, step for step, so that its numbers are 0.9's: within 1e-3 of PyTorch's on the
//! fixtures of `testdata/` beside this crate's `src/`.
//!
//! - [`safetensors`] reads the weights where they lie, from `&[u8]`; [`safetensors::AlignedBytes`]
//!   is the heap copy they are read into, aligned so that no second copy is made. This crate
//!   never opens a file, and nothing maps one: a mapping that is cut short or written in place
//!   ends the process or changes what a `&[u8]` promised would not change.
//! - [`tensor`] has the few operations a network is made of: products of matrices, norms,
//!   softmax, activations. The products are [`tensor::Kernels`], plain functions that a network
//!   is given: ours, or faster ones that the program chooses for the machine.
//! - [`timestral`] is the network, its scaler and the forecaster around it.
//! - [`meter`] turns a limit's readings into the series the network reads, and its quantiles
//!   into where the limit stands at any time to its reset.
//! - [`pins`] says which weights are the ones that were measured, and under what licence.
//!
//! Single-threaded. Our kernels sum in a fixed order, so one machine gives the same bits every
//! time; machines of another kind of processor may differ in the last bits, and the system's
//! kernels (Accelerate) from one version of the system to the next. Nothing may depend on an
//! answer's bits: what every kernel is held to is PyTorch's numbers.
//!
//! No window is named here: a limit is its length, and the shape of what the network reads
//! is chosen from that ([`meter::Shape::of_window`]).

#![forbid(unsafe_code)]

pub mod meter;
pub mod pins;
pub mod safetensors;
pub mod tensor;
pub mod timestral;

use std::fmt;

/// Why a network did not load or did not answer. Fixed text, never another library's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The weights are shorter than they say they are.
    Truncated,
    /// The weights' header is not what the format says.
    Header,
    /// A tensor the network needs is missing, or not of the shape it needs.
    Tensor,
    /// A tensor is stored as a type that is not read here.
    Dtype,
    /// The config is not one this port runs.
    Config,
    /// The series is empty or ragged, or nothing is asked for, or it asks for what is not
    /// ported (several variates, a reset beyond a window, a window with no reading).
    Input,
    /// The network said NaN: what it was given is degenerate.
    Unstable,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "the weights are cut short",
            Self::Header => "the weights' header is not safetensors",
            Self::Tensor => "a tensor of the network is missing or of another shape",
            Self::Dtype => "a tensor is of a type that is not read",
            Self::Config => "the network's config is not one this port runs",
            Self::Input => "the series is empty or ragged, or nothing is asked",
            Self::Unstable => "the network said NaN",
        })
    }
}

impl std::error::Error for Error {}
