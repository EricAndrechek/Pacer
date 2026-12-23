//! The menu bar item of the three Rust toolkits on macOS: an NSStatusItem through `tray-icon`,
//! as none of them has one of its own. Tauri has its own, which is the same crate.
//!
//! AppKit wants it made and changed on the main thread, so `start` and `show` send their work
//! to the main queue.

use std::cell::RefCell;
use std::sync::Arc;

use dispatch2::DispatchQueue;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

struct State {
    // Dropping it takes the item out of the menu bar.
    _icon: TrayIcon,
    menu: Menu,
    rows: Vec<MenuItem>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Stands for the item on the main thread, from any thread.
pub struct Tray;

impl Tray {
    /// From any thread: AppKit's part is done on the main queue, which every toolkit's run loop
    /// serves, once it runs.
    pub fn start(open: impl Fn() + Send + Sync + 'static, quit: impl Fn() + Send + Sync + 'static) -> Option<Tray> {
        DispatchQueue::main().exec_async(move || build(open, quit));
        Some(Tray)
    }

    pub fn show(&self, rows: Vec<String>) {
        DispatchQueue::main().exec_async(move || {
            STATE.with_borrow_mut(|state| {
                let Some(state) = state else { return };
                let same = state.rows.len() == rows.len()
                    && state.rows.iter().zip(&rows).all(|(item, text)| item.text() == *text);
                if same {
                    return;
                }
                for item in state.rows.drain(..) {
                    let _ = state.menu.remove(&item);
                }
                for (nth, text) in rows.iter().enumerate() {
                    let item = MenuItem::new(text, false, None);
                    let _ = state.menu.insert(&item, nth);
                    state.rows.push(item);
                }
                eprintln!("proto: menu rows {}", rows.join(" | "));
            });
        });
    }
}

fn build(open: impl Fn() + Send + Sync + 'static, quit: impl Fn() + Send + Sync + 'static) {
    let menu = Menu::new();
    let row = MenuItem::new("…", false, None);
    let open_item = MenuItem::new("Open", true, None);
    let quit_item = MenuItem::new("Quit", true, None);
    let built = menu
        .append(&row)
        .and_then(|_| menu.append(&PredefinedMenuItem::separator()))
        .and_then(|_| menu.append(&open_item))
        .and_then(|_| menu.append(&quit_item));
    if let Err(error) = built {
        eprintln!("proto: no menu: {error}");
        return;
    }
    let (open_id, quit_id) = (open_item.id().clone(), quit_item.id().clone());
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        if event.id == open_id {
            open();
        } else if event.id == quit_id {
            quit();
        }
    })));
    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu.clone()))
        .with_title("Pacer")
        .with_icon(ring())
        .build();
    match icon {
        Ok(icon) => {
            STATE.set(Some(State { _icon: icon, menu, rows: vec![row] }));
            eprintln!("proto: menu bar item made");
        }
        Err(error) => eprintln!("proto: no menu bar item: {error}"),
    }
}

/// The 16 × 16 ring of the Linux tray.
fn ring() -> Icon {
    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16i32 {
        for x in 0..16i32 {
            let distance = (x * 2 - 15).pow(2) + (y * 2 - 15).pow(2);
            let alpha = if (100..=225).contains(&distance) { 255 } else { 0 };
            rgba.extend_from_slice(&[0x30, 0xa4, 0x4f, alpha]);
        }
    }
    Icon::from_rgba(rgba, 16, 16).expect("a 16 × 16 icon")
}
