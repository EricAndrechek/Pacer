//! What Pacer does, whoever asks and wherever it runs: take in what is new
//! ([`Engine::catch_up`]), work out what it comes to ([`Rules`]), and answer
//! ([`usage`], [`limits`]), with what they leave out ([`missing`]).
//!
//! It knows facts and interfaces and nothing behind them: no file format, no SQL,
//! no system. A command does all of it once and exits; a daemon does the same
//! each time it is woken.

mod accounts;
mod catch_up;
mod change;
mod folders;
pub mod limits;
mod machine;
pub mod missing;
mod projects;
mod remember;
mod rules;
mod sessions;
mod set_up;
#[cfg(test)]
mod testing;
pub mod usage;

pub use accounts::{Current, Described, Heard, KnownAccounts, logins_left};
pub use catch_up::{
    Engine, Freshness, NEVER, News, Progress, SourceReport, State, Work, cannot_wait,
};
pub use projects::KnownProjects;
pub use rules::{Rules, price_list};
pub use sessions::{
    SessionNow, SessionUsed, began_in, last_session, models_of, session_now, sessions_in,
    sessions_now, sessions_used,
};
pub use set_up::{BudgetUse, Held, SetUp, choices, holds, settings_here};
