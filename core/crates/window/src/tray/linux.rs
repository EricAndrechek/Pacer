// SPDX-License-Identifier: MIT
//! The tray on Linux: a StatusNotifierItem, which KDE, Xfce, sway's bars and GNOME with the
//! AppIndicator extension show. Its own thread is ksni's; the window is told through `act`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem};

use super::{Action, Row, rows};
use crate::icon;
use crate::screen::TrayView;

type Act = Arc<dyn Fn(Action) + Send + Sync>;

struct Item {
    view: TrayView,
    act: Act,
    shown: Arc<AtomicBool>,
}

/// The sizes a panel picks from.
const SIZES: [u32; 5] = [16, 22, 24, 32, 48];

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "pacer".to_owned()
    }

    fn title(&self) -> String {
        "Pacer".to_owned()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        SIZES
            .iter()
            .map(|&size| ksni::Icon {
                width: size as i32,
                height: size as i32,
                data: icon::argb(&icon::ring(size, self.view.icon)),
            })
            .collect()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Pacer".to_owned(),
            description: self.view.tooltip.clone(),
            ..Default::default()
        }
    }

    /// Beside the icon, where the desktop shows it (GNOME's AppIndicator extension), as the
    /// Mac's menu bar has its percentage.
    fn x_ayatana_label(&self) -> String {
        self.view.label.clone()
    }

    fn x_ayatana_label_guide(&self) -> String {
        "100%".to_owned()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.act)(Action::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        rows(&self.view)
            .into_iter()
            .map(|row| match row {
                Row::Text(label) => MenuItem::Standard(StandardItem {
                    label: escape(&label),
                    enabled: false,
                    ..Default::default()
                }),
                Row::Separator => MenuItem::Separator,
                Row::Button(action) => MenuItem::Standard(StandardItem {
                    label: action.title().to_owned(),
                    activate: Box::new(move |item: &mut Self| (item.act)(action)),
                    ..Default::default()
                }),
            })
            .collect()
    }

    fn watcher_online(&self) {
        self.shown.store(true, Ordering::SeqCst);
    }

    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        // Kept, so it comes back with the desktop's tray; until then closing the window ends
        // the program.
        self.shown.store(false, Ordering::SeqCst);
        true
    }
}

/// dbusmenu reads `_` as the mark of a mnemonic.
fn escape(label: &str) -> String {
    label.replace('_', "__")
}

pub struct Tray {
    handle: Handle<Item>,
    shown: Arc<AtomicBool>,
}

impl Tray {
    /// On the session bus; `None` where there is no bus. `act` is called on the tray's thread.
    pub fn start(act: impl Fn(Action) + Send + Sync + 'static) -> Option<Tray> {
        // Shown unless ksni says otherwise: with no watcher it calls `watcher_offline` before
        // `spawn` returns, so nothing may set this after it.
        let shown = Arc::new(AtomicBool::new(true));
        let item = Item {
            view: TrayView {
                tooltip: "Pacer — collecting…".to_owned(),
                ..TrayView::default()
            },
            act: Arc::new(act),
            shown: shown.clone(),
        };
        // A desktop without a tray is no error: the item is there for when one comes.
        match item.assume_sni_available(true).spawn() {
            Ok(handle) => Some(Tray { handle, shown }),
            Err(error) => {
                eprintln!("pacer-window: no tray ({error})");
                None
            }
        }
    }

    pub fn show(&self, view: &TrayView) {
        self.handle.update(|item| {
            if item.view != *view {
                item.view = view.clone();
            }
        });
    }

    /// Whether a tray shows it, so that closing the window leaves something to come back from.
    pub fn is_shown(&self) -> bool {
        self.shown.load(Ordering::SeqCst)
    }
}
