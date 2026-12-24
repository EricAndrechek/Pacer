// SPDX-License-Identifier: MIT
//! The tray on Windows: `tray-icon`, made and changed on the thread of the window's event loop,
//! which pumps its messages.

use std::sync::Arc;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use super::{Action, Row, rows};
use crate::icon;
use crate::screen::TrayView;

const SIZE: u32 = 32;

pub struct Tray {
    icon: TrayIcon,
}

impl Tray {
    /// On the window's thread, before or while its event loop runs. `act` is called there too.
    pub fn start(act: impl Fn(Action) + Send + Sync + 'static) -> Option<Tray> {
        let _ = MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let action = match event.id.0.as_str() {
                "open" => Action::Open,
                "settings" => Action::Settings,
                "quit" => Action::Quit,
                _ => return,
            };
            act(action);
        })));
        let view = TrayView::default();
        let built = TrayIconBuilder::new()
            .with_tooltip("Pacer")
            .with_icon(picture(&view)?)
            .with_menu(Box::new(menu(&view)))
            .build();
        match built {
            Ok(icon) => Some(Tray { icon }),
            Err(error) => {
                eprintln!("pacer-window: no tray ({error})");
                None
            }
        }
    }

    pub fn show(&self, view: &TrayView) {
        if let Some(picture) = picture(view) {
            let _ = self.icon.set_icon(Some(picture));
        }
        let _ = self.icon.set_tooltip(Some(&view.tooltip));
        self.icon.set_menu(Some(Box::new(menu(view))));
    }

    pub fn is_shown(&self) -> bool {
        true
    }
}

fn picture(view: &TrayView) -> Option<Icon> {
    Icon::from_rgba(icon::ring(SIZE, view.icon), SIZE, SIZE).ok()
}

fn menu(view: &TrayView) -> Menu {
    let menu = Menu::new();
    for row in rows(view) {
        let _ = match row {
            Row::Text(text) => menu.append(&MenuItem::new(text, false, None)),
            Row::Separator => menu.append(&PredefinedMenuItem::separator()),
            Row::Button(action) => {
                let id = match action {
                    Action::Open => "open",
                    Action::Settings => "settings",
                    Action::Quit => "quit",
                };
                menu.append(&MenuItem::with_id(id, action.title(), true, None))
            }
        };
    }
    menu
}
