//! Pacer in the background: takes in what is new as it comes, and answers the local
//! API (`core/docs/api.md`).
//!
//! Everything it knows is in the store, so it may end at any moment, however. It does
//! what a command does, only at once and without being asked: with no daemon every
//! command still catches up for itself.
//!
//! Threads that wait, and no async runtime. There are eleven at rest, one of them keeping the
//! file that paused sessions wait on ([`keep_room`]), one more where the API has a port, one
//! where telemetry comes in, one where the Mac's widgets are drawn ([`keep_widgets`]), one from
//! the first time somebody asks where limits will stand at their resets
//! ([`Hub::forecast_with`]), and those that answer: up to four that stay, one more for each
//! request beyond what those are answering at the same time, and one for each stream
//! (`crew.rs`). One of them tells somebody what there is to tell ([`say_alerts`]), and one keeps
//! the settings file ([`keep_settings_file`]).
//!
//! [`follow`] takes in, on the thread it is called on. [`Server`] answers, on others: at the
//! socket always, and at a port where somebody set one ([`keep_port`]).
//! They meet in [`Hub`]. What an agent sends by itself comes through one more door
//! ([`take_telemetry`]) and goes to [`follow`] to be stored: only one thread writes.
//! [`run_errands`] asks servers, as far as they may be asked, and sends what it hears the
//! same way. [`renew`] ends it all when there is a newer Pacer.

mod alerts;
pub mod answers;
mod bell;
#[cfg(unix)]
mod commands;
mod counted;
mod crew;
mod door;
mod errands;
mod follow;
mod hall;
mod http;
mod hub;
mod intake;
mod keep;
mod long;
mod looks;
mod online;
mod own;
mod port;
mod renew;
mod reports;
mod room;
mod routes;
mod runs;
mod server;
mod settings;
mod settings_file;
#[cfg(test)]
mod testing;
mod token;
mod tokens;
mod widgets;

pub use alerts::{Alerting, say_alerts};
#[cfg(unix)]
pub use commands::{
    Asked, Caller, Commands, KIND, LONGEST_SAID, Look, NotHere, Ran, Stream, frames,
};
pub use crew::give_memory_back_with;
pub use door::Door;
pub use errands::{Errand, GLANCE, Looked, NowAndThen, run_errands};
pub use follow::{Follow, follow};
pub use hub::{AskSwitcher, Hub, OnDisk, Parts};
pub use intake::{Intake, is_free, take_telemetry};
pub use keep::{Keep, Midnights, Writing};
pub use looks::{Beside, LONGEST_WAIT_MS, LOOKS, Looks, OPEN_FILES};
pub use online::LimitsOnline;
pub use port::keep_port;
pub use renew::{Renew, StoreIsGone, renew};
pub use reports::{Reports, switch_as_done, switches_as_done};
pub use room::{ROOM, ROOM_FILE, Room, RoomFile, Seen, keep_room};
pub use routes::{Reply, decoded, reply};
pub use runs::{OnlyOne, fell_over, is_running, kept_by, only_one};
pub use server::{GUEST, Server, Standing, endpoints};
pub use settings_file::{Set, SettingsFile, keep_settings_file};
pub use token::{TokenFile, fitting};
pub use tokens::{Refusal, TokenDesk};
pub use widgets::{Put, keep_widgets};
