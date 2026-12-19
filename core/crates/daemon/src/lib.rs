//! Pacer in the background: takes in what is new as it comes, and answers the local
//! API (`core/docs/api.md`).
//!
//! Everything it knows is in the store, so it may end at any moment, however. It does
//! what a command does, only at once and without being asked: with no daemon every
//! command still catches up for itself.
//!
//! Threads that wait, and no async runtime. There are five at rest, and one more for
//! each connection, of which this computer has a handful.
//!
//! [`follow`] takes in, on the thread it is called on. [`Server`] answers, on others.
//! They meet in [`Hub`]. What an agent pushes by itself, as with OpenTelemetry, would
//! be one more door of the server whose messages go to [`follow`] to be stored: only
//! one thread writes. [`renew`] ends it all when there is a newer Pacer.

pub mod answers;
mod bell;
mod door;
mod follow;
mod http;
mod hub;
mod keep;
mod renew;
mod routes;
mod server;

pub use door::{Door, OnlyOne, only_one};
pub use follow::{Follow, follow};
pub use hub::{Hub, Parts};
pub use keep::Keep;
pub use renew::{GLANCE, Looked, Renew, renew};
pub use routes::{Reply, reply};
pub use server::{Server, endpoints};
