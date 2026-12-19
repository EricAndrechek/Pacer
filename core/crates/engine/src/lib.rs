//! What Pacer does, whoever asks and wherever it runs: take in what is new
//! ([`Engine::catch_up`]), work out what it comes to ([`Rules`]), and answer
//! ([`usage`], [`limits`]).
//!
//! It knows facts and interfaces and nothing behind them: no file format, no SQL,
//! no system. A command does all of it once and exits; a daemon does the same
//! each time it is woken.

mod catch_up;
mod folders;
pub mod limits;
mod rules;
#[cfg(test)]
mod testing;
pub mod usage;

pub use catch_up::{Engine, Freshness, Progress, SourceReport, State, Work};
pub use rules::{Rules, price_list};
