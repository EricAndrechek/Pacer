//! The tray of the three Rust toolkits: a StatusNotifierItem over D-Bus (`ksni`), which every
//! Linux desktop with a tray shows (KDE, GNOME with the AppIndicator extension, Xfce, sway's
//! bars). It is the same in all three, as none of them has a tray of its own on Linux.

use std::sync::Arc;

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem};

type Action = Arc<dyn Fn() + Send + Sync>;

struct PacerTray {
    rows: Vec<String>,
    open: Action,
    quit: Action,
}

impl ksni::Tray for PacerTray {
    fn id(&self) -> String {
        "pacer-proto".to_owned()
    }

    fn title(&self) -> String {
        "Pacer".to_owned()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        // A 16 × 16 ring, so that a desktop has something to draw.
        let mut data = Vec::with_capacity(16 * 16 * 4);
        for y in 0..16i32 {
            for x in 0..16i32 {
                let distance = ((x * 2 - 15).pow(2) + (y * 2 - 15).pow(2)) as f32;
                let alpha = if (100.0..=225.0).contains(&distance) { 255 } else { 0 };
                data.extend_from_slice(&[alpha, 0x30, 0xa4, 0x4f]);
            }
        }
        vec![ksni::Icon { width: 16, height: 16, data }]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.open)();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let rows = self.rows.iter().map(|row| {
            let row = StandardItem { label: row.clone(), enabled: false, ..Default::default() };
            MenuItem::Standard(row)
        });
        let open = StandardItem {
            label: "Open".to_owned(),
            activate: Box::new(|tray: &mut Self| (tray.open)()),
            ..Default::default()
        };
        let quit = StandardItem {
            label: "Quit".to_owned(),
            activate: Box::new(|tray: &mut Self| (tray.quit)()),
            ..Default::default()
        };
        let mut menu: Vec<MenuItem<Self>> = rows.collect();
        menu.extend([MenuItem::Separator, open.into(), quit.into()]);
        menu
    }
}

pub struct Tray(Handle<PacerTray>);

impl Tray {
    /// On the session bus; `None` where there is none. `open` and `quit` are called on the
    /// tray's own thread.
    pub fn start(open: impl Fn() + Send + Sync + 'static, quit: impl Fn() + Send + Sync + 'static) -> Option<Tray> {
        let tray = PacerTray { rows: vec!["…".to_owned()], open: Arc::new(open), quit: Arc::new(quit) };
        match tray.spawn() {
            Ok(handle) => Some(Tray(handle)),
            Err(error) => {
                eprintln!("proto: no tray: {error}");
                None
            }
        }
    }

    pub fn show(&self, rows: Vec<String>) {
        self.0.update(|tray| {
            if tray.rows != rows {
                tray.rows = rows;
            }
        });
    }
}
