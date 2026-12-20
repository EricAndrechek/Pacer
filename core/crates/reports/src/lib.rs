//! What Pacer tells its authors: that it crashed, that something is wrong, and once a day
//! how it is used. Not to be confused with `telemetry` elsewhere in the core, which is what
//! Claude Code tells Pacer.
//!
//! `core/docs/reports.md` has what is sent, when and how somebody turns it off. The rules,
//! each in one place:
//!
//! - A message is built from [`words`], which cannot hold what somebody wrote. The one
//!   exception is [`feedback`], which somebody wrote to us.
//! - It goes out through [`sentry::envelope`], [`sentry::said`] or [`posthog::batch`], and all
//!   of them clean it.
//! - Only a daemon sends ([`reporter`]). Everybody else leaves a [`notes::note`].
//! - Somebody's no ([`consent`]) is read anew before each message.

pub mod bands;
pub mod consent;
pub mod crash;
pub mod daily;
pub mod feedback;
mod file;
pub mod id;
pub mod machine;
pub mod notes;
pub mod posthog;
pub mod problem;
pub mod reporter;
pub mod scrub;
pub mod sentry;
pub mod state;
pub mod tally;
#[cfg(test)]
mod testing;
mod time;
pub mod words;
