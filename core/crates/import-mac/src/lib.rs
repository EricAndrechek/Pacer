//! Takes in what the Mac app's old store knows and nothing else does any more, once, and
//! holds the result against that store. The rules, and why they are so, are in
//! `core/docs/import-mac.md`; nothing here decides one.
//!
//! - `old`: the file. It is only ever read.
//! - `requests`, `readings`, `logins`, `folders`: one kind of row each, as facts.
//! - `take_in`: all of them into a store, in batches, from where the last run stopped.
//! - `check`: whether everything arrived, from the file itself.
//!
//! What a person set in the app (settings, budgets, collections, merged projects) is not
//! taken in here. Whoever does that has the file as [`OldStore`], and in [`Check::projects`]
//! where the work of each of the app's projects is now.

mod check;
mod error;
mod folders;
mod known;
mod logins;
mod old;
mod readings;
mod requests;
mod take_in;
#[cfg(feature = "testing")]
pub mod testing;

pub use check::{Check, Cost, Held, Landed, Requests, Whose, check};
pub use error::Error;
pub use old::OldStore;
pub use requests::Why;
pub use take_in::{AT_ONCE, Step, TakenIn, Target, Took, take_in};

use pacer_domain::{Extras, ProviderId};

/// The source of every request from there, and what marks the other facts.
pub const SOURCE: &str = "mac-store";

/// The version of these rules. **Raise it when a row becomes another fact than before.**
pub const READER: u32 = 1;

/// Marks a fact that has no field for where it is from.
fn mark(extras: &mut Extras) {
    say(extras, "reader", READER.into());
}

/// Something the app kept, under our own name for it and not the agent's.
fn say(extras: &mut Extras, name: &str, value: serde_json::Value) {
    extras.set(&ProviderId::new(SOURCE), name, value);
}
