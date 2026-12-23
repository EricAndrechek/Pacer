//! The pace card and the Today tile in iced, with the tray of `pacer-ui-proto`.

use std::path::PathBuf;
use std::time::Duration;

use iced::futures::channel::mpsc::Sender;
use iced::widget::canvas::{self, Frame, Geometry, LineDash, Path, Stroke};
use iced::widget::{column, container, row, text};
use iced::{
    Border, Color, Element, Font, Length, Point, Rectangle, Renderer, Size, Subscription, Task,
    Theme, mouse, window,
};
use pacer_ui_proto::tray::Tray;
use pacer_ui_proto::{self as proto, Column as Limit, Palette, Rgb, Screen};

#[derive(Debug, Clone)]
enum Message {
    Screen(Screen),
    Open,
    Quit,
    Opened,
    Closed(window::Id),
    Frame,
}

struct App {
    screen: Option<Screen>,
    window: Option<window::Id>,
    palette: Palette,
    dark: bool,
    feed: (PathBuf, u64),
}

fn main() -> iced::Result {
    proto::mark_main();
    let folder = proto::folder();
    proto::wait_for_daemon(&folder, Duration::from_secs(10));
    let screen = proto::load(&folder);
    let since = screen.as_ref().map_or(0, |screen| screen.revision);
    let boot = move || {
        let (id, open) = window::open(settings());
        let dark = proto::is_dark();
        let app = App {
            screen: screen.clone(),
            window: Some(id),
            palette: Palette::new(dark),
            dark,
            feed: (folder.clone(), since),
        };
        (app, open.map(|_| Message::Opened))
    };
    iced::daemon(boot, App::update, App::view)
        .subscription(App::subscription)
        .title(|_: &App, _| "Pacer".to_owned())
        .theme(|app: &App, _| if app.dark { Theme::Dark } else { Theme::Light })
        .default_font(Font::with_name("Inter"))
        .run()
}

fn settings() -> window::Settings {
    window::Settings { size: Size::new(900.0, 560.0), ..Default::default() }
}

/// The engine's changes and the tray's clicks, as messages.
fn feed(feed: &(PathBuf, u64)) -> impl iced::futures::Stream<Item = Message> + use<> {
    let (folder, since) = feed.clone();
    iced::stream::channel(16, move |output: Sender<Message>| async move {
        let send = |message: Message| {
            let output = output.clone();
            move || drop(output.clone().try_send(message.clone()))
        };
        let tray = Tray::start(send(Message::Open), send(Message::Quit));
        let mut output = output.clone();
        proto::watch(folder, since, move |screen| {
            if let Some(tray) = &tray {
                tray.show(screen.tray_rows());
            }
            let _ = output.try_send(Message::Screen(screen));
        });
        std::future::pending::<()>().await
    })
}

impl App {
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Screen(screen) => self.screen = Some(screen),
            Message::Open if self.window.is_none() => {
                let (id, open) = window::open(settings());
                self.window = Some(id);
                return open.map(|_| Message::Opened);
            }
            Message::Open | Message::Opened => {}
            Message::Closed(id) if self.window == Some(id) => self.window = None,
            Message::Closed(_) => {}
            Message::Quit => return iced::exit(),
            Message::Frame if self.screen.is_some() => proto::mark_first_frame(),
            Message::Frame => {}
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut all = vec![
            Subscription::run_with(self.feed.clone(), feed),
            window::close_events().map(Message::Closed),
        ];
        // Only until the first frame: listening to frames keeps iced drawing them.
        if !proto::first_frame_marked() {
            all.push(window::frames().map(|_| Message::Frame));
        }
        Subscription::batch(all)
    }

    fn view(&self, _: window::Id) -> Element<'_, Message> {
        let p = self.palette;
        let Some(screen) = &self.screen else {
            return background(p, text("Waiting for the engine…").color(color(p.secondary)).into());
        };
        let columns = row(screen.columns.iter().map(|limit| self.limit(limit))).spacing(16);
        let pace = column![
            text("Rate-limit pace").size(15).color(color(p.text)),
            text(&screen.account).size(12).color(color(p.secondary)),
            columns,
        ]
        .spacing(10);
        let today = column![
            text("Today").size(15).color(color(p.text)),
            text(screen.today()).size(34).color(color(p.text)),
            text("spent so far").size(12).color(color(p.secondary)),
        ]
        .spacing(6);
        let page = column![card(p, pace.into()), row![card(p, today.into()).width(220)]].spacing(16);
        background(p, page.into())
    }

    fn limit<'a>(&'a self, limit: &'a Limit) -> Element<'a, Message> {
        let p = self.palette;
        let band = color(p.band(limit.band));
        let chip = container(text(limit.chip()).size(11).color(color(p.text)))
            .padding([2, 8])
            .style(move |_| container::Style {
                background: Some(color(p.chip).into()),
                border: Border { radius: 9.0.into(), ..Default::default() },
                ..Default::default()
            });
        let chart = canvas(Chart { limit, palette: p }).width(Length::Fill).height(180);
        column![
            text(&limit.label).size(13).color(color(p.secondary)),
            text(limit.big()).size(26).color(band),
            chip,
            chart,
            text(&limit.resets_in).size(11).color(color(p.secondary)),
        ]
        .spacing(8)
        .width(Length::Fill)
        .into()
    }
}

fn canvas<'a>(chart: Chart<'a>) -> canvas::Canvas<Chart<'a>, Message> {
    canvas::Canvas::new(chart)
}

fn color(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb.0, rgb.1, rgb.2)
}

fn card<'a>(p: Palette, content: Element<'a, Message>) -> container::Container<'a, Message> {
    container(content).padding(16).width(Length::Fill).style(move |_| container::Style {
        background: Some(color(p.card).into()),
        border: Border { radius: 10.0.into(), width: 1.0, color: color(p.border) },
        ..Default::default()
    })
}

fn background<'a>(p: Palette, content: Element<'a, Message>) -> Element<'a, Message> {
    container(content)
        .padding(20)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(color(p.background).into()),
            ..Default::default()
        })
        .into()
}

/// The used line over the window, and the dashed even line from 0% at its start to 100% at its
/// reset.
struct Chart<'a> {
    limit: &'a Limit,
    palette: Palette,
}

impl canvas::Program<Message> for Chart<'_> {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let p = self.palette;
        let mut frame = Frame::new(renderer, bounds.size());
        let (width, height) = (bounds.width, bounds.height);
        let at = |x: f32, y: f32| Point::new(x * width, height - y / 100.0 * height);
        for y in [0.0, 25.0, 50.0, 75.0, 100.0] {
            let grid = Stroke::default().with_color(color(p.grid)).with_width(1.0);
            frame.stroke(&Path::line(at(0.0, y), at(1.0, y)), grid);
        }
        let even = Stroke {
            line_dash: LineDash { segments: &[5.0, 4.0], offset: 0 },
            ..Stroke::default().with_color(color(p.even)).with_width(1.5)
        };
        frame.stroke(&Path::line(at(0.0, 0.0), at(1.0, 100.0)), even);
        let used = Path::new(|path| {
            for (nth, &(x, y)) in self.limit.line.iter().enumerate() {
                match nth {
                    0 => path.move_to(at(x, y)),
                    _ => path.line_to(at(x, y)),
                }
            }
        });
        let band = color(p.band(self.limit.band));
        frame.stroke(&used, Stroke::default().with_color(band).with_width(2.0));
        vec![frame.into_geometry()]
    }
}
