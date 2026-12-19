//! What Pacer does, whoever asks and wherever it runs: take in what is new
//! ([`Engine::catch_up`]), work out what it comes to ([`Rules`]), and answer
//! ([`usage`]).
//!
//! It knows facts and interfaces and nothing behind them: no file format, no SQL,
//! no system. A command does all of it once and exits; a daemon does the same
//! each time it is woken.

mod accounts;
mod catch_up;
mod folders;
mod limits;
mod machine;
mod projects;
mod rules;
mod sessions;
#[cfg(test)]
mod testing;
pub mod usage;

pub use accounts::{Current, Heard, KnownAccounts};
pub use catch_up::{Engine, Freshness, NEVER, News, Progress, SourceReport, State, Work};
pub use limits::limits_now;
pub use projects::KnownProjects;
pub use rules::{Rules, price_list};
pub use sessions::{SessionNow, last_session, models_of, session_now, sessions_now};
