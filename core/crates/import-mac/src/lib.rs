//! Takes in what the Mac app's old store knows and nothing else does any more, once, and
//! holds the result against that store. The rules, and why they are so, are in
//! `core/docs/import-mac.md`; nothing here decides one.
//!
//! - `old`: the file. It is only ever read.
//! - `requests`, `readings`, `logins`, `folders`: one kind of row each, as facts.
//! - `corrected`: what the app has taken back since an earlier import.
//! - `take_in`: all of them into a store, in batches, from where the last run stopped.
//! - `set_up`: what somebody set up in the app, as settings. After all of the above, as it
//!   is about the projects that there are then. `preferences` are beside the file.
//! - `check`: whether everything arrived, from the file itself.

mod check;
mod corrected;
mod error;
mod folders;
mod known;
mod logins;
mod old;
mod preferences;
mod projects;
mod readings;
mod requests;
mod set_up;
mod take_in;
#[cfg(feature = "testing")]
pub mod testing;

pub use check::{Check, Cost, Held, Landed, Requests, Whose, check};
pub use error::Error;
pub use old::OldStore;
pub use requests::{Transcripts, Why};
pub use set_up::{Kind, Left, LeftOut, SetUp, TokenPlace, set_up, set_up_desktops};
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

fn is_marked(extras: &Extras) -> bool {
    extras.get(&ProviderId::new(SOURCE), "reader").is_some()
}

/// Something the app kept, under our own name for it and not the agent's.
/// How much of something is done, from 0 to 1.
#[allow(clippy::cast_precision_loss)] // for a bar on a screen
fn share(done: u64, of: u64) -> f64 {
    if of == 0 {
        return 1.0;
    }
    (done as f64 / of as f64).min(1.0)
}

fn say(extras: &mut Extras, name: &str, value: serde_json::Value) {
    extras.set(&ProviderId::new(SOURCE), name, value);
}
