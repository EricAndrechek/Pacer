// SPDX-License-Identifier: MIT
//! `pacer-window`: Pacer's tray icon and window where there is no Mac app. It shows what the
//! daemon answers at its API and keeps nothing of its own (docs/window-design.md).
//!
//! The program as built links Slint under the GNU GPL, version 3, so it is distributed under
//! that licence as a whole; these sources are MIT, as the rest of Pacer.

pub mod answers;
mod app;
pub mod band;
pub mod clock;
pub mod engine;
pub mod feed;
pub mod icon;
pub mod screen;
pub mod single;
pub mod tray;
pub mod ui;
pub mod words;

pub use app::run;

/// The licences of everything built into the program, as `cargo xtask licences window` wrote
/// them.
pub const LICENSES: &str = include_str!("../licenses.txt");

/// The GNU General Public License, version 3, which the program as a whole is under.
pub const COPYING: &str = include_str!("../COPYING");
