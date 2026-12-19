//! Pacer in the background: takes in what is new as it comes, and answers the local
//! API (`core/docs/api.md`).
//!
//! Everything it knows is in the store, so it may end at any moment, however. It does
//! what a command does, only at once and without being asked: with no daemon every
//! command still catches up for itself.
//!
//! Threads that wait, and no async runtime. There are eight at rest, one more where telemetry
//! comes in and one where the Mac's widgets are drawn ([`keep_widgets`]), and one for each
//! connection, of which this computer has a handful. One of them tells somebody what there is
//! to tell ([`say_alerts`]).
//!
//! [`follow`] takes in, on the thread it is called on. [`Server`] answers, on others.
//! They meet in [`Hub`]. What an agent sends by itself comes through one more door
//! ([`take_telemetry`]) and goes to [`follow`] to be stored: only one thread writes.
//! [`run_errands`] asks servers, as far as they may be asked, and sends what it hears the
//! same way. [`renew`] ends it all when there is a newer Pacer.

mod alerts;
pub mod answers;
mod bell;
mod door;
mod errands;
mod follow;
mod hall;
mod http;
mod hub;
mod intake;
mod keep;
mod long;
mod renew;
mod routes;
mod server;
mod settings;
#[cfg(test)]
mod testing;
mod widgets;

pub use alerts::{Alerting, say_alerts};
pub use door::{Door, OnlyOne, only_one};
pub use errands::{Errand, GLANCE, Looked, NowAndThen, run_errands};
pub use follow::{Follow, follow};
pub use hub::{Hub, Parts};
pub use intake::{Intake, is_free, take_telemetry};
pub use keep::Keep;
pub use renew::{Renew, renew};
pub use routes::{Reply, decoded, reply};
pub use server::{GUEST, Server, endpoints};
pub use widgets::{Put, keep_widgets};
