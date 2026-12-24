// SPDX-License-Identifier: MIT
//! The window drawn with no display, by Slint's software renderer, from recorded answers: light
//! and dark, the dashboard, Settings and the engine missing. The pictures go to
//! `target/pictures`, which git ignores, for a person to look at; the test checks that each was
//! drawn and that dark is dark.

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::rc::Rc;

use pacer_domain::UtcMs;
use pacer_window::answers::{
    self, Accounts, AllLimits, Compared, Daily, Readings, Sessions, Settings, Usage,
};
use pacer_window::screen::{self, Engine, Known};
use pacer_window::ui::{self, MainWindow};
use pacer_window::words::{Fixed, Time};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, PhysicalSize, PlatformError, Rgb8Pixel};

struct Headless(Rc<MinimalSoftwareWindow>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

fn recorded(path: &str) -> String {
    let path = format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn read<T: for<'a> serde::Deserialize<'a>>(path: &str) -> T {
    answers::read(&recorded(path)).unwrap_or_else(|| panic!("{path} does not read"))
}

fn known() -> Known {
    let accounts: Accounts = read("crates/pacer/tests/screens/accounts.json");
    let limits: AllLimits = read("crates/pacer/tests/screens/limits.json");
    let daily: Daily = read("testdata/api/usage-daily.json");
    let usage: Usage = read("crates/pacer/tests/screens/usage-of-accounts-today.json");
    let compared: Compared = read("crates/pacer/tests/screens/compared.json");
    let settings: Settings = read("crates/pacer/tests/screens/settings.json");
    let readings: Readings = read("crates/pacer/tests/screens/readings-of-a-window.json");
    let sessions: Sessions = answers::read(
        r#"{ "sessions": [ { "sessionId": "s-busy", "model": "claude-fable-5", "project": "storefront",
            "lastActiveAt": "2026-10-15T19:58:00Z" } ] }"#,
    )
    .expect("sessions");
    let session_use: Usage = answers::read(
        r#"{ "rows": [ { "costUSD": 39.04, "firstAt": "2026-10-15T18:04:00Z",
            "lastAt": "2026-10-15T19:58:00Z", "requests": 40 } ] }"#,
    )
    .expect("a session's use");
    let mut known = Known {
        accounts: screen::accounts(&accounts, &limits),
        today: screen::today(&daily, &usage, Some(&compared)),
        totals: screen::totals(&usage),
        now: None,
        settings: screen::settings(&settings),
    };
    // The one window with recorded readings has them; the others climb evenly to where they
    // were read, so every chart has a line to draw.
    for (nth, account) in known.accounts.iter_mut().enumerate() {
        for limit in &mut account.limits {
            if nth == 1 && limit.line.is_empty() {
                limit.line = screen::line(&readings, limit);
            }
            if !limit.line.is_empty() {
                continue;
            }
            let (Some(start), Some(read), Some(used)) =
                (limit.starts_at(), limit.read_at, limit.used)
            else {
                continue;
            };
            let steps = 24;
            limit.line = (0..=steps)
                .map(|step| {
                    let share = f64::from(step) / f64::from(steps);
                    let at = start.0 + ((read.0 - start.0) as f64 * share) as i64;
                    (UtcMs(at), used * share * share.sqrt())
                })
                .collect();
        }
    }
    if let Some(today) = &mut known.today {
        today.ratio = Some(1.6);
    }
    let zone = Fixed(-240);
    let time = Time {
        now: answers::moment(Some("2026-10-15T20:00:00Z")).expect("a moment"),
        zone: &zone,
        hour12: true,
    };
    known.now = Some(screen::now(&usage, &sessions, Some(&session_use), &time));
    known
}

/// The picture of what is shown, and its average brightness.
fn draw(window: &Rc<MinimalSoftwareWindow>, width: u32, height: u32, name: &str) -> f64 {
    slint::platform::update_timers_and_animations();
    let mut pixels = vec![Rgb8Pixel::new(0, 0, 0); (width * height) as usize];
    let drawn = window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, width as usize);
    });
    assert!(drawn, "{name} was not drawn");
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|pixel| [pixel.r, pixel.g, pixel.b])
        .collect();
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/pictures");
    std::fs::create_dir_all(&folder).expect("a folder for pictures");
    let file = File::create(folder.join(format!("{name}.png"))).expect("a picture file");
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a PNG header");
    writer.write_image_data(&bytes).expect("a PNG");
    let distinct: std::collections::HashSet<[u8; 3]> = pixels
        .iter()
        .map(|pixel| [pixel.r, pixel.g, pixel.b])
        .collect();
    assert!(
        distinct.len() > 50,
        "{name} is nearly blank: {} colours",
        distinct.len()
    );
    let sum: f64 = bytes.iter().map(|byte| f64::from(*byte)).sum();
    sum / bytes.len() as f64
}

#[test]
fn the_window_draws_in_light_and_in_dark() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Headless(window.clone()))).expect("one platform");
    let scale = 2.0;
    let (width, height) = (1000, 720);
    let (pixels_wide, pixels_high) = (
        (width as f32 * scale) as u32,
        (height as f32 * scale) as u32,
    );
    window.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    window.set_size(PhysicalSize::new(pixels_wide, pixels_high));

    let zone = Fixed(-240);
    let time = Time {
        now: answers::moment(Some("2026-10-15T20:00:00Z")).expect("a moment"),
        zone: &zone,
        hour12: true,
    };
    let known = known();
    let main = MainWindow::new().expect("the window");
    main.set_version(ui::version());
    main.set_app_icon(ui::app_icon());
    main.show().expect("shown");
    let mut brightness = Vec::new();
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        main.set_follow_system(false);
        main.set_dark_wanted(dark);
        main.set_page(0);
        ui::fill(
            &main,
            &mut ui::Drawn::default(),
            &known,
            Engine::Answering,
            "",
            &time,
        );
        window.request_redraw();
        brightness.push(draw(
            &window,
            pixels_wide,
            pixels_high,
            &format!("dashboard-{theme}"),
        ));

        main.set_page(1);
        window.request_redraw();
        draw(
            &window,
            pixels_wide,
            pixels_high,
            &format!("settings-{theme}"),
        );

        main.set_page(0);
        ui::fill(
            &main,
            &mut ui::Drawn::default(),
            &known,
            Engine::NotAnswering,
            "",
            &time,
        );
        window.request_redraw();
        draw(
            &window,
            pixels_wide,
            pixels_high,
            &format!("not-answering-{theme}"),
        );

        ui::fill(
            &main,
            &mut ui::Drawn::default(),
            &Known::default(),
            Engine::NotRunning,
            "",
            &time,
        );
        window.request_redraw();
        draw(
            &window,
            pixels_wide,
            pixels_high,
            &format!("not-running-{theme}"),
        );

        let one = Known {
            accounts: known.accounts[..1].to_vec(),
            ..known.clone()
        };
        ui::fill(
            &main,
            &mut ui::Drawn::default(),
            &one,
            Engine::Answering,
            "",
            &time,
        );
        window.request_redraw();
        draw(
            &window,
            pixels_wide,
            pixels_high,
            &format!("one-account-{theme}"),
        );
    }
    assert!(
        brightness[1] < brightness[0] / 2.0,
        "dark is not dark: {brightness:?}"
    );
}
