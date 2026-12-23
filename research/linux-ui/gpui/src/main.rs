//! The pace card and the Today tile in GPUI, with the tray of `pacer-ui-proto`.

use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, Bounds, Context, Entity, Hsla, IntoElement, PathBuilder, Pixels, Point, QuitMode, Render,
    SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, canvas, div, point,
    prelude::*, px, relative, rgb, size,
};
use gpui_platform::application;
use pacer_ui_proto::tray::Tray;
use pacer_ui_proto::{self as proto, Column as Limit, Palette, Rgb, Screen};

enum Event {
    Screen(Screen),
    Open,
    Quit,
}

/// The newest screen, which every open window draws.
struct Feed {
    screen: Option<Screen>,
}

struct PaceView {
    feed: Entity<Feed>,
    palette: Palette,
}

fn main() {
    proto::mark_main();
    let folder = proto::folder();
    proto::wait_for_daemon(&folder, Duration::from_secs(10));
    let screen = proto::load(&folder);
    let since = screen.as_ref().map_or(0, |screen| screen.revision);
    application().run(move |cx: &mut App| {
        // Off macOS it ends with the last window by default; the tray stays.
        cx.set_quit_mode(QuitMode::Explicit);
        let feed = cx.new(|_| Feed { screen });
        open(cx, feed.clone());

        let (tell, mut told) = mpsc::unbounded::<Event>();
        let send = |event: fn() -> Event| {
            let tell = tell.clone();
            move || drop(tell.unbounded_send(event()))
        };
        let tray = Tray::start(send(|| Event::Open), send(|| Event::Quit));
        proto::watch(folder, since, move |screen| {
            if let Some(tray) = &tray {
                tray.show(screen.tray_rows());
            }
            let _ = tell.unbounded_send(Event::Screen(screen));
        });
        cx.spawn(async move |cx| {
            while let Some(event) = told.next().await {
                cx.update(|cx| match event {
                    Event::Screen(screen) => feed.update(cx, |feed, cx| {
                        feed.screen = Some(screen);
                        cx.notify();
                    }),
                    Event::Open if cx.windows().is_empty() => open(cx, feed.clone()),
                    Event::Open => {}
                    Event::Quit => cx.quit(),
                });
            }
        })
        .detach();
    });
}

fn open(cx: &mut App, feed: Entity<Feed>) {
    let bounds = Bounds::centered(None, size(px(900.), px(560.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some("Pacer".into()), ..Default::default() }),
        ..Default::default()
    };
    let opened = cx.open_window(options, |_, cx| {
        cx.new(|cx| {
            cx.observe(&feed, |_, _, cx| cx.notify()).detach();
            PaceView { feed, palette: Palette::new(proto::is_dark()) }
        })
    });
    opened.detach_and_log_err(cx);
}

fn color(rgb_: Rgb) -> Hsla {
    rgb(rgb_.u32()).into()
}

impl Render for PaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let page = div()
            .size_full()
            .bg(color(p.background))
            .font_family("Inter")
            // GPUI's own is the golden ratio, which the other three do not have.
            .line_height(relative(1.25))
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.));
        let Some(screen) = self.feed.read(cx).screen.clone() else {
            return page.text_color(color(p.secondary)).child("Waiting for the engine…");
        };
        if !proto::first_frame_marked() {
            window.on_next_frame(|_, _| proto::mark_first_frame());
        }
        let columns = div()
            .flex()
            .gap(px(16.))
            .children(screen.columns.iter().map(|limit| self.limit(limit)));
        let pace = card(p)
            .child(div().text_size(px(15.)).text_color(color(p.text)).child("Rate-limit pace"))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(color(p.secondary))
                    .child(SharedString::from(screen.account.clone())),
            )
            .child(columns);
        let today = card(p)
            .w(px(220.))
            .gap(px(6.))
            .child(div().text_size(px(15.)).text_color(color(p.text)).child("Today"))
            .child(div().text_size(px(34.)).text_color(color(p.text)).child(screen.today()))
            .child(div().text_size(px(12.)).text_color(color(p.secondary)).child("spent so far"));
        page.child(pace).child(today)
    }
}

fn card(p: Palette) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(16.))
        .bg(color(p.card))
        .border_1()
        .border_color(color(p.border))
        .rounded(px(10.))
}

impl PaceView {
    fn limit(&self, limit: &Limit) -> impl IntoElement {
        let p = self.palette;
        let band = color(p.band(limit.band));
        let chip = div()
            .text_size(px(11.))
            .text_color(color(p.text))
            .bg(color(p.chip))
            .rounded(px(9.))
            .px(px(8.))
            .py(px(2.))
            .child(limit.chip());
        let line = limit.line.clone();
        let chart = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let at = |x: f32, y: f32| -> Point<Pixels> {
                    point(
                        bounds.origin.x + bounds.size.width * x,
                        bounds.origin.y + bounds.size.height * (1.0 - y / 100.0),
                    )
                };
                let mut stroke = |builder: PathBuilder, points: &[(f32, f32)], color: Hsla| {
                    let mut builder = builder;
                    for (nth, &(x, y)) in points.iter().enumerate() {
                        match nth {
                            0 => builder.move_to(at(x, y)),
                            _ => builder.line_to(at(x, y)),
                        }
                    }
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, color);
                    }
                };
                for y in [0.0, 25.0, 50.0, 75.0, 100.0] {
                    stroke(PathBuilder::stroke(px(1.)), &[(0.0, y), (1.0, y)], color(p.grid));
                }
                let even = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.), px(4.)]);
                stroke(even, &[(0.0, 0.0), (1.0, 100.0)], color(p.even));
                stroke(PathBuilder::stroke(px(2.)), &line, band);
            },
        )
        .w_full()
        .h(px(180.));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(8.))
            .child(div().text_size(px(13.)).text_color(color(p.secondary)).child(limit.label.clone()))
            .child(div().text_size(px(26.)).text_color(band).child(limit.big()))
            .child(div().flex().child(chip))
            .child(chart)
            .child(div().text_size(px(11.)).text_color(color(p.secondary)).child(limit.resets_in.clone()))
    }
}
