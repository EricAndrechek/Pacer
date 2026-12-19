//! How a Linux Pacer finds, checks and installs its next version. (On a Mac,
//! Sparkle does this for the whole app.)
//!
//! [`Updater::run`] does everything: the daemon calls it every [`CHECK_EVERY`],
//! `pacer update` when a person asks. The feed and its keys are described in
//! `core/docs/update-feed.md`.
//!
//! What can be trusted is decided in one place, [`open`], and by signatures alone:
//! not by the address, the certificate or whoever stores the files.

mod error;
mod feed;
mod origin;
mod program;
mod signature;
mod version;

#[cfg(feature = "self-update")]
mod choice;
#[cfg(feature = "self-update")]
mod install;
#[cfg(feature = "self-update")]
mod network;
#[cfg(test)]
mod testing;
#[cfg(feature = "self-update")]
mod updater;

use std::time::Duration;

pub use error::UpdateError;
pub use feed::{Build, FORMAT, Feed, Release, Sha256, target};
pub use origin::{Asked, Origin, RECEIPT, is_in_app};
pub use pacer_ports::NetworkError;
pub use program::Program;
pub use signature::{Ed25519Key, MlDsa65Key, TrustedKeys, close, open};
pub use version::Version;

#[cfg(feature = "self-update")]
pub use choice::Choice;
#[cfg(feature = "self-update")]
pub use network::Network;
#[cfg(feature = "self-update")]
pub use updater::{Outcome, TryOut, Updater};

/// How often the daemon looks, as the Mac app does.
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// Where the feed of a channel lies. The second is the same file in the repository,
/// for when the site cannot be reached. A program knows only the addresses it was
/// built with, so neither may ever move.
pub fn feed_addresses(channel: &str) -> [String; 2] {
    [
        "https://pacer.andrechek.com",
        "https://raw.githubusercontent.com/EricAndrechek/Pacer/main/site/public",
    ]
    .map(|place| format!("{place}/updates/{channel}.feed"))
}
