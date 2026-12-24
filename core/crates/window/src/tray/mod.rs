// SPDX-License-Identifier: MIT
//! The tray: a StatusNotifierItem over D-Bus on Linux (`ksni`, without GTK), `tray-icon` on
//! Windows. Both draw the same [`TrayView`]: the icon, its tooltip and the menu's rows, then
//! Open Pacer, Settings… and Quit Pacer.

use crate::screen::TrayView;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::Tray;
#[cfg(windows)]
pub use windows::Tray;

/// What a press in the menu asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    Settings,
    Quit,
}

pub const OPEN: &str = "Open Pacer";
pub const SETTINGS: &str = "Settings…";
pub const QUIT: &str = "Quit Pacer";

/// A row of the menu, in order, as both trays build it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Words to read, not to press.
    Text(String),
    Separator,
    Button(Action),
}

impl Action {
    pub fn title(self) -> &'static str {
        match self {
            Action::Open => OPEN,
            Action::Settings => SETTINGS,
            Action::Quit => QUIT,
        }
    }
}

/// The menu of a [`TrayView`].
pub fn rows(view: &TrayView) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(notice) = &view.notice {
        rows.push(Row::Text(notice.clone()));
        rows.push(Row::Separator);
    }
    for block in &view.blocks {
        if let Some(header) = &block.header {
            rows.push(Row::Text(header.clone()));
        }
        rows.extend(block.rows.iter().cloned().map(Row::Text));
        if let Some(caption) = &block.caption {
            rows.push(Row::Text(caption.clone()));
        }
        rows.push(Row::Separator);
    }
    if let Some(today) = &view.today {
        rows.push(Row::Text(today.clone()));
        rows.push(Row::Separator);
    }
    rows.extend([
        Row::Button(Action::Open),
        Row::Button(Action::Settings),
        Row::Separator,
        Row::Button(Action::Quit),
    ]);
    rows
}

/// Where neither tray is: nothing to show, and closing the window ends the program.
#[cfg(not(any(target_os = "linux", windows)))]
pub struct Tray;

#[cfg(not(any(target_os = "linux", windows)))]
impl Tray {
    pub fn start(_: impl Fn(Action) + Send + Sync + 'static) -> Option<Tray> {
        None
    }

    pub fn show(&self, _: &TrayView) {}

    pub fn is_shown(&self) -> bool {
        false
    }
}
