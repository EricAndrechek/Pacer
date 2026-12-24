// SPDX-License-Identifier: MIT
//! What the window draws again when it is given an answer: nothing where the answer changes
//! nothing that is shown. Drawn with no display by Slint's software renderer into a buffer that
//! it keeps, so that it says which part it drew.
//!
//! The window is given what is known at every answer of the daemon and every minute, and while
//! agents work an answer comes every few seconds. (A row that did change has Slint draw nearly
//! all of the page again, as the page is one layout: that is not held to anything here.)

use std::rc::Rc;

use pacer_window::answers::{self, Accounts, AllLimits, Compared, Daily, Readings, Usage};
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

fn read<T: for<'a> serde::Deserialize<'a>>(path: &str) -> T {
    let path = format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    answers::read(&text).unwrap_or_else(|| panic!("{path} does not read"))
}

fn known() -> Known {
    let accounts: Accounts = read("crates/pacer/tests/screens/accounts.json");
    let limits: AllLimits = read("crates/pacer/tests/screens/limits.json");
    let daily: Daily = read("testdata/api/usage-daily.json");
    let usage: Usage = read("crates/pacer/tests/screens/usage-of-accounts-today.json");
    let compared: Compared = read("crates/pacer/tests/screens/compared.json");
    let readings: Readings = read("crates/pacer/tests/screens/readings-of-a-window.json");
    let mut known = Known {
        accounts: screen::accounts(&accounts, &limits),
        today: screen::today(&daily, &usage, Some(&compared)),
        totals: screen::totals(&usage),
        ..Known::default()
    };
    for limit in known.accounts.iter_mut().flat_map(|it| &mut it.limits) {
        limit.line = screen::line(&readings, limit);
    }
    known
}

const WIDE: u32 = 1000;
const HIGH: u32 = 720;

/// Draws what there is to draw, and says how much of the window that was: 0 for nothing.
fn drawn(window: &Rc<MinimalSoftwareWindow>, pixels: &mut [Rgb8Pixel]) -> f64 {
    slint::platform::update_timers_and_animations();
    let mut area = 0;
    window.draw_if_needed(|renderer| {
        let region = renderer.render(pixels, WIDE as usize);
        let size = region.bounding_box_size();
        area = size.width * size.height;
    });
    f64::from(area) / f64::from(WIDE * HIGH)
}

#[test]
fn an_answer_that_changes_nothing_that_is_shown_draws_nothing() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    slint::platform::set_platform(Box::new(Headless(window.clone()))).expect("one platform");
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
    window.set_size(PhysicalSize::new(WIDE, HIGH));
    let zone = Fixed(-240);
    let time = Time {
        now: answers::moment(Some("2026-10-15T20:00:00Z")).expect("a moment"),
        zone: &zone,
        hour12: true,
    };
    let mut known = known();
    let main = MainWindow::new().expect("the window");
    main.set_follow_system(false);
    main.show().expect("shown");
    let mut pixels = vec![Rgb8Pixel::new(0, 0, 0); (WIDE * HIGH) as usize];
    let mut given = ui::Drawn::default();
    let fill = |known: &Known, given: &mut ui::Drawn| {
        ui::fill(&main, given, known, Engine::Answering, "", &time);
    };

    fill(&known, &mut given);
    assert!(
        drawn(&window, &mut pixels) > 0.9,
        "the first time, all of it"
    );

    // The same again, as when the daemon tells of a change that is not shown here, and as at
    // most minutes: nothing is drawn.
    fill(&known, &mut given);
    let again = drawn(&window, &mut pixels);
    assert!(again == 0.0, "the same answer drew {again} of the window");

    // What a window without this memory did at every answer: all of it, whatever changed.
    fill(&known, &mut ui::Drawn::default());
    let anew = drawn(&window, &mut pixels);
    assert!(anew > 0.5, "models given anew drew {anew} of the window");

    // One limit moved, and it is drawn; and after it, again nothing. (The window has the models
    // of the line above now, so what it was given is remembered from here.)
    let mut given = ui::Drawn::default();
    fill(&known, &mut given);
    drawn(&window, &mut pixels);
    let before = known.accounts[1].limits[0].used.expect("a level");
    known.accounts[1].limits[0].used = Some(before + 7.0);
    fill(&known, &mut given);
    assert!(
        drawn(&window, &mut pixels) > 0.0,
        "a limit moved and nothing was drawn"
    );
    fill(&known, &mut given);
    assert!(drawn(&window, &mut pixels) == 0.0);

    // So does an account's line of totals, which changes with every request.
    known.totals[0].1.turns += 1;
    fill(&known, &mut given);
    assert!(
        drawn(&window, &mut pixels) > 0.0,
        "the totals moved and nothing was drawn"
    );
    fill(&known, &mut given);
    assert!(drawn(&window, &mut pixels) == 0.0);
}
