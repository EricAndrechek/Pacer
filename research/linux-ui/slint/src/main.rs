//! The pace card and the Today tile in Slint, with the tray of `pacer-ui-proto`.

use std::cell::RefCell;
use std::time::Duration;

use pacer_ui_proto::tray::Tray;
use pacer_ui_proto::{self as proto, Palette, Rgb, Screen, svg};
use slint::{CloseRequestResponse, Color, ComponentHandle, ModelRc, RenderingState, SharedString, VecModel};

slint::include_modules!();

thread_local! {
    /// The window while it is open: closing it drops it, as the app's usual state is the tray.
    static WINDOW: RefCell<Option<AppWindow>> = const { RefCell::new(None) };
    static SCREEN: RefCell<Option<Screen>> = const { RefCell::new(None) };
}

fn main() -> Result<(), slint::PlatformError> {
    proto::mark_main();
    let folder = proto::folder();
    proto::wait_for_daemon(&folder, Duration::from_secs(10));
    let screen = proto::load(&folder);
    let since = screen.as_ref().map_or(0, |screen| screen.revision);
    SCREEN.set(screen);
    open()?;

    let tray = Tray::start(
        || drop(slint::invoke_from_event_loop(|| drop(open()))),
        || drop(slint::invoke_from_event_loop(|| drop(slint::quit_event_loop()))),
    );
    proto::watch(folder, since, move |screen| {
        if let Some(tray) = &tray {
            tray.show(screen.tray_rows());
        }
        let _ = slint::invoke_from_event_loop(move || {
            SCREEN.set(Some(screen));
            WINDOW.with_borrow(|window| window.as_ref().map(show));
        });
    });
    // Not `run`, which ends with the last window.
    slint::run_event_loop_until_quit()
}

fn open() -> Result<(), slint::PlatformError> {
    if WINDOW.with_borrow(Option::is_some) {
        return Ok(());
    }
    let window = AppWindow::new()?;
    let palette = Palette::new(proto::is_dark());
    window.set_colors(Colors {
        background: color(palette.background),
        card: color(palette.card),
        border: color(palette.border),
        text: color(palette.text),
        secondary: color(palette.secondary),
        grid: color(palette.grid),
        even: color(palette.even),
        chip: color(palette.chip),
    });
    window.set_grid(svg::grid().into());
    window.set_even(svg::even_dashes().into());
    show(&window);
    window.window().on_close_requested(|| {
        // Dropped after this returns, not while Slint is still in the window's handler.
        let _ = slint::invoke_from_event_loop(|| drop(WINDOW.take()));
        CloseRequestResponse::HideWindow
    });
    let marking = window.window().set_rendering_notifier(|state, _| {
        if let RenderingState::AfterRendering = state
            && SCREEN.with_borrow(Option::is_some)
        {
            proto::mark_first_frame();
        }
    });
    if let Err(error) = marking {
        // The software renderer has none: the first turn of the event loop after showing it,
        // which comes just before the frame rather than after it.
        eprintln!("proto: no rendering notifier ({error:?}): the first frame is timed from a timer");
        slint::Timer::single_shot(Duration::ZERO, || {
            if SCREEN.with_borrow(Option::is_some) {
                proto::mark_first_frame();
            }
        });
    }
    window.show()?;
    WINDOW.set(Some(window));
    Ok(())
}

fn show(window: &AppWindow) {
    SCREEN.with_borrow(|screen| {
        let Some(screen) = screen else { return };
        let palette = Palette::new(proto::is_dark());
        let limits = screen.columns.iter().map(|limit| Limit {
            label: limit.label.as_str().into(),
            big: limit.big().into(),
            chip: limit.chip().into(),
            resets: limit.resets_in.as_str().into(),
            band: color(palette.band(limit.band)),
            used: svg::used(&limit.line).into(),
        });
        window.set_limits(ModelRc::new(VecModel::from(limits.collect::<Vec<_>>())));
        window.set_account(SharedString::from(screen.account.as_str()));
        window.set_today(screen.today().into());
    });
}

fn color(rgb: Rgb) -> Color {
    Color::from_rgb_u8(rgb.0, rgb.1, rgb.2)
}
