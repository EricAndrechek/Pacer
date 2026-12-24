// SPDX-License-Identifier: MIT
//! From what [`screen`] worked out to the window's Slint properties. The only place that knows
//! both.

use std::rc::Rc;

use slint::{Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::band::{Band, PaceBand};
use crate::icon;
use crate::screen::{self, Chip, Engine, Known, LimitView, Tint};
use crate::words::Time;

/// What Slint makes of `ui/window.slint`, which follows its own rules, not this crate's.
#[allow(
    clippy::all,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods
)]
mod made {
    slint::include_modules!();
}

pub use made::*;

fn band_index(band: Option<Band>) -> i32 {
    match band {
        None => -1,
        Some(Band::Green) => 0,
        Some(Band::Yellow) => 1,
        Some(Band::Orange) => 2,
        Some(Band::Red) => 3,
    }
}

fn pace_index(band: PaceBand) -> i32 {
    match band {
        PaceBand::Green => 0,
        PaceBand::OnPace => 1,
        PaceBand::Yellow => 2,
        PaceBand::Red => 3,
    }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(rows)))
}

fn chip(chip: &Chip) -> ChipData {
    ChipData {
        text: chip.text.as_str().into(),
        tip: chip.tip.as_str().into(),
        tint: match chip.tint {
            Tint::Grey => -1,
            Tint::Band(band) => band_index(Some(band)),
        },
    }
}

fn limit(view: &LimitView) -> LimitData {
    let grid: Vec<String> = view
        .chart
        .grid
        .iter()
        .map(|at| format!("M {0:.1} 0 L {0:.1} 1000", at * 1000.0))
        .collect();
    let (dot_x, dot_y, dot_band) = view.chart.dot.unwrap_or((0.0, 0.0, PaceBand::OnPace));
    LimitData {
        title: view.title.as_str().into(),
        caption: view.caption.as_str().into(),
        used: view.used.as_str().into(),
        even: view.even.as_str().into(),
        band: band_index(view.band),
        age: view.age.as_str().into(),
        tip: view.tip.as_str().into(),
        chips: model(view.chips.iter().map(chip).collect()),
        active: view.active,
        runs: model(
            view.chart
                .runs
                .iter()
                .map(|(commands, band)| RunData {
                    commands: commands.as_str().into(),
                    band: pace_index(*band),
                })
                .collect(),
        ),
        lones: model(
            view.chart
                .lone
                .iter()
                .map(|(x, y, band)| LoneData {
                    x: *x,
                    y: *y,
                    band: pace_index(*band),
                })
                .collect(),
        ),
        // An empty path is not drawn; a Path with none would be an error.
        grid: if grid.is_empty() {
            "M 0 0".into()
        } else {
            grid.join(" ").into()
        },
        labels: model(
            view.chart
                .labels
                .iter()
                .map(|(at, text)| LabelData {
                    at: *at,
                    text: text.as_str().into(),
                })
                .collect(),
        ),
        has_dot: view.chart.dot.is_some(),
        dot_x,
        dot_y,
        dot_band: pace_index(dot_band),
        waiting: view.waiting.is_some(),
        waiting_title: view.waiting.as_ref().map_or("", |(title, _)| title).into(),
        waiting_detail: view
            .waiting
            .as_ref()
            .map_or("", |(_, detail)| detail)
            .into(),
    }
}

/// What the dashboard and Settings draw, as of `time`.
pub fn fill(window: &MainWindow, known: &Known, engine: Engine, note: &str, time: &Time) {
    let accounts: Vec<AccountData> = known
        .accounts
        .iter()
        .map(|account| AccountData {
            name: account.name.as_str().into(),
            signed_in: account.signed_in,
            summary: account
                .id
                .as_deref()
                .and_then(|id| known.totals.iter().find(|(of, _)| of == id))
                .map(|(_, totals)| screen::totals_line(totals, time))
                .unwrap_or_default()
                .into(),
            limits: model(
                account
                    .limits
                    .iter()
                    .map(|known| limit(&screen::limit_view(known, time)))
                    .collect(),
            ),
        })
        .collect();
    window.set_accounts(model(accounts));
    let nothing = known.accounts.is_empty() && known.today.is_none();
    let (banner, missing_title, missing_detail) = match engine {
        Engine::NotRunning if nothing => (
            "",
            screen::NOT_RUNNING.to_owned(),
            "Start it with “systemctl --user start pacer”, or “pacer daemon” in a terminal. \
             This window shows your limits as soon as it answers."
                .to_owned(),
        ),
        Engine::NotRunning | Engine::NotAnswering if !nothing => {
            (screen::NOT_ANSWERING, String::new(), String::new())
        }
        Engine::NotAnswering => (
            "",
            format!("{}.", screen::NOT_ANSWERING),
            "It may be busy starting. This window tries again every few seconds.".to_owned(),
        ),
        Engine::Looking if nothing => ("", "Looking for Pacer's engine…".to_owned(), String::new()),
        _ => ("", String::new(), String::new()),
    };
    window.set_banner(banner.into());
    window.set_missing_title(missing_title.into());
    window.set_missing_detail(missing_detail.into());
    match &known.today {
        Some(today) => {
            let view = screen::today_view(today);
            window.set_has_today(true);
            window.set_today_cost(view.cost.into());
            window.set_today_cost_tip(view.cost_tip.into());
            window.set_has_remark(view.remark.is_some());
            if let Some(remark) = &view.remark {
                window.set_today_remark(chip(remark));
            }
            window.set_today_tokens(view.tokens.into());
            window.set_today_tokens_tip(view.tokens_tip.into());
        }
        None => window.set_has_today(false),
    }
    match &known.now {
        Some(now) => {
            let view = screen::now_view(now, time);
            window.set_has_now(true);
            window.set_now_rate(view.rate.into());
            window.set_now_rate_tip(view.rate_tip.into());
            window.set_now_line(view.line.into());
            window.set_now_line_tip(view.line_tip.into());
            window.set_now_live(view.live);
            window.set_now_last_sample(view.last_sample.into());
            let (title, detail) = view.quiet.unwrap_or_default();
            window.set_now_quiet_title(title.into());
            window.set_now_quiet_detail(detail.into());
        }
        None => window.set_has_now(false),
    }
    fill_switches(window, known);
    window.set_settings_note(note.into());
}

/// The switches are only set again when they change: a Switch that was pressed holds its own
/// state, and a new model is what puts the daemon's back.
pub fn fill_switches(window: &MainWindow, known: &Known) {
    let switches: Vec<SwitchData> = screen::switches(&known.settings)
        .into_iter()
        .map(|switch| SwitchData {
            name: switch.name.into(),
            title: switch.title.into(),
            detail: switch.detail.into(),
            on: switch.on,
            known: switch.known,
        })
        .collect();
    window.set_switches(model(switches));
}

/// The window's own icon: the ring three quarters round, in the even pace's blue.
pub fn app_icon() -> Image {
    let size = 64;
    let pixels = icon::ring_of(size, 0.75, crate::band::even_blue(false));
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&pixels, size, size);
    Image::from_rgba8(buffer)
}

pub fn version() -> SharedString {
    env!("CARGO_PKG_VERSION").into()
}
