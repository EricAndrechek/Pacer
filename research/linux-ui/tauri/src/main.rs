//! The pace card and the Today tile in Tauri 2: the page draws, Rust asks the engine and keeps
//! the tray (Tauri's own, libayatana-appindicator on Linux).

use std::sync::Mutex;
use std::time::Duration;

use pacer_ui_proto::{self as proto, Palette, Screen};
use serde_json::{Value, json};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, Wry};

/// The newest screen, for a page that asks as it opens.
struct Latest(Mutex<Option<Screen>>);

#[tauri::command]
fn screen(latest: tauri::State<'_, Latest>) -> Value {
    page(latest.0.lock().ok().and_then(|it| it.clone()).as_ref())
}

#[tauri::command]
fn first_frame() {
    proto::mark_first_frame();
}

/// What the page draws: the words are made here, as in the other three.
fn page(screen: Option<&Screen>) -> Value {
    let p = Palette::new(proto::is_dark());
    let palette = json!({
        "background": p.background.hex(), "card": p.card.hex(), "border": p.border.hex(),
        "text": p.text.hex(), "secondary": p.secondary.hex(), "grid": p.grid.hex(),
        "even": p.even.hex(), "chip": p.chip.hex(),
    });
    let Some(screen) = screen else { return json!({ "palette": palette }) };
    let columns: Vec<Value> = screen
        .columns
        .iter()
        .map(|limit| {
            json!({
                "label": limit.label, "big": limit.big(), "chip": limit.chip(),
                "resets": limit.resets_in, "band": p.band(limit.band).hex(), "line": limit.line,
            })
        })
        .collect();
    json!({ "palette": palette, "account": screen.account, "today": screen.today(), "columns": columns })
}

/// The page's 560 points. On macOS Tauri's ordinary title bar lies over the page (a full-size
/// content view, `tauri-runtime-wry`'s `TitleBarStyle::Visible`), and the web view moves the page
/// down by the title bar's 32 points: the window is that much taller for the same page.
#[cfg(target_os = "macos")]
const HEIGHT: f64 = 592.0;
#[cfg(not(target_os = "macos"))]
const HEIGHT: f64 = 560.0;

fn open(app: &AppHandle) {
    if app.get_webview_window("main").is_some() {
        return;
    }
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Pacer")
        .inner_size(900.0, HEIGHT)
        .build();
    if let Err(error) = window {
        eprintln!("proto: no window: {error}");
    }
}

fn menu(app: &AppHandle, rows: &[String]) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::new(app)?;
    for row in rows {
        menu.append(&MenuItem::new(app, row, false, None::<&str>)?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "open", "Open", true, None::<&str>)?)?;
    menu.append(&MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?)?;
    Ok(menu)
}

/// A 16 × 16 ring, as the others have.
fn icon() -> Image<'static> {
    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16i32 {
        for x in 0..16i32 {
            let distance = (x * 2 - 15).pow(2) + (y * 2 - 15).pow(2);
            let alpha = if (100..=225).contains(&distance) { 255 } else { 0 };
            rgba.extend_from_slice(&[0x30, 0xa4, 0x4f, alpha]);
        }
    }
    Image::new_owned(rgba, 16, 16)
}

fn main() {
    proto::mark_main();
    let folder = proto::folder();
    proto::wait_for_daemon(&folder, Duration::from_secs(10));
    let first = proto::load(&folder);
    let since = first.as_ref().map_or(0, |screen| screen.revision);
    let rows = first.as_ref().map(Screen::tray_rows).unwrap_or_default();
    let app = tauri::Builder::default()
        .manage(Latest(Mutex::new(first)))
        .invoke_handler(tauri::generate_handler![screen, first_frame])
        .setup(move |app| {
            let handle = app.handle().clone();
            open(&handle);
            TrayIconBuilder::with_id("pacer")
                .icon(icon())
                .title("Pacer")
                .menu(&menu(&handle, &rows)?)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => open(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            let mut shown = rows.clone();
            proto::watch(folder.clone(), since, move |screen| {
                let rows = screen.tray_rows();
                let _ = handle.emit("screen", page(Some(&screen)));
                if let Ok(mut latest) = handle.state::<Latest>().0.lock() {
                    *latest = Some(screen);
                }
                if rows != shown {
                    shown = rows.clone();
                    let app = handle.clone();
                    let _ = handle.run_on_main_thread(move || {
                        if let (Some(tray), Ok(menu)) = (app.tray_by_id("pacer"), menu(&app, &rows)) {
                            let _ = tray.set_menu(Some(menu));
                        }
                    });
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the app builds");
    // Closing the last window leaves the tray; only Quit ends it.
    app.run(|_, event| {
        if let RunEvent::ExitRequested { code: None, api, .. } = event {
            api.prevent_exit();
        }
    });
}
