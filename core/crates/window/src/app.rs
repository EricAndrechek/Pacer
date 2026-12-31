// SPDX-License-Identifier: MIT
//! The program's life: the tray from the start, the window while it is open, the feed always.
//! Everything that touches Slint runs on its event loop's thread; the feed, the tray's D-Bus and
//! a setting being saved run on threads of their own and hand over with `invoke_from_event_loop`.

use std::cell::RefCell;
use std::time::Duration;

use slint::{CloseRequestResponse, ComponentHandle, Timer, TimerMode};

use crate::clock;
use crate::engine::{Engine, Trouble};
use crate::feed::{self, Told, Watched};
use crate::screen::{self, Known};
use crate::single;
use crate::tray::{Action, Tray};
use crate::ui::{self, MainWindow};
use crate::words::Time;

pub const DASHBOARD: i32 = 0;
pub const SETTINGS: i32 = 1;

struct App {
    engine: Engine,
    known: Known,
    state: screen::Engine,
    window: Option<MainWindow>,
    /// What the window was last given, so that an answer draws only what it changes.
    drawn: ui::Drawn,
    /// Tells the feed whether there is a window, which it asks more for.
    watched: Watched,
    page: i32,
    /// What Settings says of the last change it asked for.
    note: String,
    tray: Option<Tray>,
    /// What the tray was last given: the same again is not given.
    tray_given: Option<screen::TrayView>,
    minute: Timer,
    zone: clock::System,
    hour12: bool,
    /// `light` or `dark` from `PACER_WINDOW_THEME`, for pictures; else the system's.
    theme: Option<bool>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app(work: impl FnOnce(&mut App) + 'static) {
    APP.with(|app| {
        // A callback that comes while the app is being changed waits its turn.
        match app.try_borrow_mut() {
            Ok(mut app) => {
                if let Some(app) = app.as_mut() {
                    work(app);
                }
            }
            Err(_) => later(work),
        }
    });
}

/// On the event loop, after what runs now. A closure that must be `Send` cannot carry one that
/// is not, so this is for the main thread's own work.
fn later(work: impl FnOnce(&mut App) + 'static) {
    let work: Box<dyn FnOnce(&mut App)> = Box::new(work);
    PENDING.with(|pending| pending.borrow_mut().push(work));
    let _ = slint::invoke_from_event_loop(|| {
        let all = PENDING.with(|pending| std::mem::take(&mut *pending.borrow_mut()));
        for work in all {
            with_app(work);
        }
    });
}

type Pending = Vec<Box<dyn FnOnce(&mut App)>>;

thread_local! {
    static PENDING: RefCell<Pending> = const { RefCell::new(Vec::new()) };
}

/// From another thread.
fn send(work: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(work));
}

/// Runs until Quit, or until the window closes where there is no tray to come back from.
pub fn run(tray_only: bool) -> Result<(), String> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()
        .map_err(|error| format!("cannot open a window here ({error})"))?;
    let engine = Engine::find();
    if let Some(socket) = single::place(&engine.data) {
        if single::tell_other(&socket, !tray_only) {
            return Ok(());
        }
        // Without it more than one may run, which does no harm but a second icon.
        let _ = single::listen(&socket, || send(|app| app.open(DASHBOARD)));
    }
    let tray = Tray::start(|action| send(move |app| app.act(action)));
    let theme = match std::env::var("PACER_WINDOW_THEME").as_deref() {
        Ok("dark") => Some(true),
        Ok("light") => Some(false),
        _ => None,
    };
    let watched = Watched::default();
    let app = App {
        engine: engine.clone(),
        known: Known::default(),
        state: screen::Engine::Looking,
        window: None,
        drawn: ui::Drawn::default(),
        watched: watched.clone(),
        page: DASHBOARD,
        note: String::new(),
        tray,
        tray_given: None,
        minute: Timer::default(),
        zone: clock::System,
        hour12: clock::hour12(),
        theme,
    };
    let shown = app.tray.as_ref().is_some_and(Tray::is_shown);
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    // The window first, so that the feed's first questions are those of what is shown.
    if !tray_only || !shown {
        with_app(|app| app.open(DASHBOARD));
    }
    feed::follow(engine, watched, |told| send(move |app| app.told(told)));
    with_app(App::tick_each_minute);
    let ran = slint::run_event_loop_until_quit().map_err(|error| error.to_string());
    // The window, the tray and the timer go before Slint's platform does.
    APP.with(|cell| cell.borrow_mut().take());
    ran
}

impl App {
    fn time(&self) -> Time<'_> {
        Time {
            now: clock::now(),
            zone: &self.zone,
            hour12: self.hour12,
        }
    }

    fn told(&mut self, told: Told) {
        self.known = told.known;
        self.state = told.engine;
        self.draw();
    }

    fn draw(&mut self) {
        // Not `self.time()`: what was given is kept beside what it borrows.
        let time = Time {
            now: clock::now(),
            zone: &self.zone,
            hour12: self.hour12,
        };
        if let Some(tray) = &self.tray {
            // Every answer and every minute comes by here, and most change nothing in the
            // tray: giving it the same again has it draw its icons and build its menu to find
            // that out.
            let view = screen::tray_view(&self.known, self.state, &time);
            if self.tray_given.as_ref() != Some(&view) {
                tray.show(&view);
                self.tray_given = Some(view);
            }
        }
        let Some(window) = &self.window else {
            return;
        };
        let (known, note) = (&self.known, &self.note);
        ui::fill(window, &mut self.drawn, known, self.state, note, &time);
    }

    /// Again at each minute, from what is known: the countdowns and the ages move with the
    /// clock, and asking the daemon again would tell nothing new.
    fn tick_each_minute(&mut self) {
        let now = clock::now().0;
        let to_next = 60_000 - now.rem_euclid(60_000) + 50;
        self.minute.start(
            TimerMode::SingleShot,
            Duration::from_millis(to_next as u64),
            || {
                with_app(|app| {
                    app.draw();
                    app.tick_each_minute();
                });
            },
        );
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Open => self.open(DASHBOARD),
            Action::Settings => self.open(SETTINGS),
            Action::Quit => {
                let _ = slint::quit_event_loop();
            }
        }
    }

    fn open(&mut self, page: i32) {
        self.page = page;
        if let Some(window) = &self.window {
            window.set_page(page);
            let _ = window.show();
            return;
        }
        let window = match MainWindow::new() {
            Ok(window) => window,
            Err(error) => {
                eprintln!("pacer-window: cannot make the window ({error})");
                return;
            }
        };
        if let Some(dark) = self.theme {
            window.set_follow_system(false);
            window.set_dark_wanted(dark);
        }
        window.set_version(ui::version());
        window.set_app_icon(ui::app_icon());
        window.set_page(page);
        window.on_show_page(|page| {
            with_app(move |app| {
                app.page = page;
                if let Some(window) = &app.window {
                    window.set_page(page);
                }
            });
        });
        window.on_switch_changed(|name, on| with_app(move |app| app.change(name.as_str(), on)));
        window.window().on_close_requested(|| {
            with_app(App::closed);
            CloseRequestResponse::HideWindow
        });
        // A new window has nothing of what the last one was given.
        let mut drawn = ui::Drawn::default();
        let time = self.time();
        ui::fill(
            &window,
            &mut drawn,
            &self.known,
            self.state,
            &self.note,
            &time,
        );
        self.drawn = drawn;
        if let Err(error) = window.show() {
            eprintln!("pacer-window: cannot show the window ({error})");
            return;
        }
        self.window = Some(window);
        self.watched.set(true);
    }

    /// The window goes, and with it everything it held; the tray stays where there is one.
    fn closed(&mut self) {
        if self.tray.as_ref().is_some_and(Tray::is_shown) {
            // Not while Slint is still in its close: on the next turn of the loop.
            later(|app| {
                app.window = None;
                app.drawn = ui::Drawn::default();
                app.watched.set(false);
            });
        } else {
            let _ = slint::quit_event_loop();
        }
    }

    /// Has the daemon store a switch, on a thread of its own; its event redraws Settings.
    fn change(&mut self, name: &str, on: bool) {
        let body = screen::switched(&self.known.settings, name, on);
        let path = pacer_api::setting_path(name, &[]);
        let engine = self.engine.clone();
        self.note.clear();
        let spawned = std::thread::Builder::new()
            .name("pacer-window-setting".to_owned())
            .spawn(move || {
                let said = engine.put(&path, &body);
                send(move |app| app.saved(said.err()));
            });
        if spawned.is_err() {
            self.saved(Some(Trouble::NotAnswering));
        }
    }

    fn saved(&mut self, trouble: Option<Trouble>) {
        self.note = match trouble {
            None => String::new(),
            Some(Trouble::NotRunning) => {
                "Pacer's engine is not running, so nothing was saved.".to_owned()
            }
            Some(Trouble::NotAnswering) => {
                "Pacer's engine is not answering, so nothing was saved.".to_owned()
            }
            Some(Trouble::Said(403, _)) => {
                "Pacer's engine asks for its token to change settings, and this window has none."
                    .to_owned()
            }
            Some(Trouble::Said(_, said)) => format!("Pacer's engine did not save it: {said}"),
        };
        if !self.note.is_empty() {
            // The switch goes back to what the daemon has.
            self.drawn.switches_again();
        }
        self.draw();
    }
}
