// SPDX-License-Identifier: MIT
//! What is drawn, from what the daemon answered: the rows, percentages, colours, countdowns and
//! chart points of the window, and the rows and icon of the tray. Nothing here knows Slint, a
//! socket or the system's clock: the answers, the moment and the time zone come in, so every
//! word on the screen can be tested against recorded answers.

use pacer_domain::{Day, UtcMs};
use serde_json::Value;

use crate::answers::{self, Accounts, AllLimits, Compared, Daily, Readings, Settings, Usage};
use crate::band::Band;
use crate::words::{self, Time};

const SECOND: i64 = 1000;
const HOUR: i64 = 3600 * SECOND;
const DAY: i64 = 24 * HOUR;

/// What the daemon said, as the window keeps it between answers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Known {
    pub accounts: Vec<AccountKnown>,
    pub today: Option<TodayKnown>,
    pub settings: Vec<SettingKnown>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccountKnown {
    /// `None` for limits that nobody knows the owner of.
    pub id: Option<String>,
    pub name: String,
    pub signed_in: bool,
    pub limits: Vec<LimitKnown>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LimitKnown {
    pub identity: String,
    pub label: String,
    /// A model's own, which the API lists apart.
    pub scoped: bool,
    pub used: Option<f64>,
    pub resets_at: Option<UtcMs>,
    pub length_ms: Option<i64>,
    pub read_at: Option<UtcMs>,
    pub burn_per_hour: Option<f64>,
    pub active: bool,
    pub reset_early_at: Option<UtcMs>,
    /// The readings since the window began, the oldest first.
    pub line: Vec<(UtcMs, f64)>,
}

impl LimitKnown {
    pub fn starts_at(&self) -> Option<UtcMs> {
        Some(UtcMs(self.resets_at?.0 - self.length_ms?))
    }

    /// "5H", "7D", or the model's name: the menu's short name.
    pub fn short(&self) -> String {
        if self.scoped {
            return self.label.to_uppercase();
        }
        match self.length_ms {
            Some(length) if length < DAY => format!("{}H", (length / HOUR).max(1)),
            Some(length) => format!("{}D", length / DAY),
            None => self.label.to_uppercase(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TodayKnown {
    pub date: Day,
    /// Absent where none of today's requests has a known price.
    pub cost: Option<f64>,
    pub requests: u64,
    pub unpriced: u64,
    pub tokens: u64,
    /// When today ends here, which nothing at `/v1/changes` tells.
    pub ends_at: Option<UtcMs>,
    /// Today by this hour against the same weekdays.
    pub ratio: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingKnown {
    pub name: String,
    pub value: Option<Value>,
    pub problem: Option<String>,
}

/// The accounts with limits, in the order of `/v1/accounts`, with what each one's are.
pub fn accounts(accounts: &Accounts, limits: &AllLimits) -> Vec<AccountKnown> {
    let mut found = Vec::new();
    for of in &limits.accounts {
        let account = of
            .account
            .as_deref()
            .and_then(|id| accounts.accounts.iter().find(|one| one.id == id));
        let name = account
            .and_then(|one| one.label.clone().or(one.display_name.clone()))
            .unwrap_or_else(|| {
                if of.account.is_some() {
                    "Account"
                } else {
                    "Unattributed"
                }
                .to_owned()
            });
        let signed_in = account.is_some_and(|one| {
            one.is_active || accounts.active_account_id.as_deref() == Some(one.id.as_str())
        });
        let mut limits: Vec<LimitKnown> = of
            .windows()
            .into_iter()
            .map(|(window, scoped)| LimitKnown {
                label: window
                    .label
                    .clone()
                    .unwrap_or_else(|| window.identity.clone()),
                identity: window.identity,
                scoped,
                used: window.used_percent,
                resets_at: answers::moment(window.resets_at.as_deref()),
                length_ms: window.length_seconds.map(|seconds| seconds * SECOND),
                read_at: answers::moment(window.sampled_at.as_deref()),
                burn_per_hour: window.recent_burn_percent_per_hour,
                active: window.is_active == Some(true),
                reset_early_at: answers::moment(window.reset_early_at.as_deref()),
                line: Vec::new(),
            })
            .collect();
        // The shortest first, a model's own after the others of its length.
        limits.sort_by(|a, b| {
            let key = |limit: &LimitKnown| (limit.length_ms.unwrap_or(i64::MAX), limit.scoped);
            key(a)
                .cmp(&key(b))
                .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
                .then_with(|| a.identity.cmp(&b.identity))
        });
        if !limits.is_empty() {
            found.push(AccountKnown {
                id: of.account.clone(),
                name,
                signed_in,
                limits,
            });
        }
    }
    found
}

/// The question for a chart's readings: since the window began, about one dot for each pixel.
pub fn readings_path(account: &str, limit: &LimitKnown) -> Option<String> {
    let starts = limit.starts_at()?;
    let length_seconds = limit.length_ms? / SECOND;
    let stretch = (length_seconds / 300).max(1);
    Some(format!(
        "/v1/limits/readings?from={}&account={}&window={}&stretch={stretch}",
        pacer_api::Moment(starts),
        escape(account),
        escape(&limit.identity)
    ))
}

/// The readings of this limit, in the order they came.
pub fn line(readings: &Readings, limit: &LimitKnown) -> Vec<(UtcMs, f64)> {
    let starts = limit.starts_at();
    readings
        .readings
        .iter()
        .filter(|reading| reading.window == limit.identity)
        .filter_map(|reading| {
            let at = answers::moment(Some(reading.at.as_str()))?;
            Some((at, reading.used_percent?))
        })
        .filter(|(at, _)| starts.is_none_or(|starts| *at >= starts))
        .collect()
}

/// Today, from `/v1/usage/daily` (which day it is), `/v1/usage` of it and `/v1/usage/compared`.
pub fn today(daily: &Daily, usage: &Usage, compared: Option<&Compared>) -> Option<TodayKnown> {
    let date = Day::read(daily.today.as_deref()?)?;
    let mut today = TodayKnown {
        date,
        cost: None,
        requests: 0,
        unpriced: 0,
        tokens: 0,
        ends_at: answers::moment(usage.to.as_deref()),
        ratio: None,
    };
    let mut priced = false;
    let mut cost = 0.0;
    for row in &usage.rows {
        if let Some(usd) = row.cost_usd {
            priced = true;
            cost += usd;
        }
        today.requests += row.requests.unwrap_or(0);
        today.unpriced += row.unpriced.unwrap_or(0);
        today.tokens += row.tokens();
    }
    // Nothing used is $0. Something used of which nothing has a price is not known.
    today.cost = (priced || today.requests == 0).then_some(cost);
    today.ratio = compared
        .and_then(|compared| compared.today.as_ref())
        .filter(|it| it.date.as_deref() == daily.today.as_deref())
        .and_then(|it| it.ratio)
        .filter(|ratio| *ratio > 0.0);
    Some(today)
}

pub fn settings(answer: &Settings) -> Vec<SettingKnown> {
    let plain = answer
        .settings
        .iter()
        .filter(|setting| setting.about.is_empty());
    plain
        .map(|setting| SettingKnown {
            name: setting.name.clone(),
            value: setting.value.clone(),
            problem: setting.problem.clone(),
        })
        .collect()
}

/// How the daemon is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Engine {
    /// Not asked yet.
    #[default]
    Looking,
    Answering,
    /// Nothing at its door.
    NotRunning,
    /// It was there and stopped answering, or answers what nobody can read.
    NotAnswering,
}

pub const NOT_RUNNING: &str = "Pacer's engine is not running.";
pub const NOT_ANSWERING: &str = "Pacer's engine is not answering";

/// A coloured capsule beside a number.
#[derive(Debug, Clone, PartialEq)]
pub struct Chip {
    pub text: String,
    pub tint: Tint,
    pub tip: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    Grey,
    Band(Band),
}

/// One limit as its column draws it, at a moment.
#[derive(Debug, Clone, PartialEq)]
pub struct LimitView {
    /// The eyebrow: "5-HOUR".
    pub title: String,
    pub caption: String,
    /// "37%", or "--" with no reading.
    pub used: String,
    /// "/ 80%": where the even pace is by now. Empty without a reset.
    pub even: String,
    pub band: Option<Band>,
    pub age: String,
    pub tip: String,
    pub chips: Vec<Chip>,
    pub active: bool,
    pub chart: Chart,
    /// Instead of the chart: a title and a line under it.
    pub waiting: Option<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chart {
    /// The used line, in runs of one colour: SVG path commands in a box of 1000 × 1000, y down.
    pub runs: Vec<(String, Band)>,
    /// Where the latest reading is, as shares of the width and the height from the top.
    pub dot: Option<(f32, f32, Band)>,
    /// The axis's gridlines, as shares of the width, and its labels.
    pub grid: Vec<f32>,
    pub labels: Vec<(f32, String)>,
}

/// The even pace, from 0% at the window's start to 100% at its reset: the same for every chart.
pub const EVEN: &str = "M 0 1000 L 1000 0";

/// A gridline at 0, 50 and 100%.
pub const LEVELS: &str = "M 0 0 L 1000 0 M 0 500 L 1000 500 M 0 1000 L 1000 1000";

pub fn limit_view(limit: &LimitKnown, time: &Time) -> LimitView {
    let now = time.now;
    let over = limit.resets_at.is_some_and(|resets| now.0 >= resets.0);
    let used = if over { None } else { limit.used };
    let band = used.map(Band::of);
    let read_age = limit.read_at.map(|at| (now.0 - at.0) / SECOND);
    let even = match (limit.starts_at(), limit.length_ms, over) {
        (Some(starts), Some(length), false) if length > 0 => {
            let share = ((now.0 - starts.0) as f64 / length as f64).clamp(0.0, 1.0);
            format!("/ {}", words::percent(share * 100.0))
        }
        _ => String::new(),
    };
    let caption = match limit.resets_at {
        Some(_) if over => "cycle reset · awaiting".to_owned(),
        Some(resets) => words::reset_caption(time, resets, limit.length_ms),
        None => "resets unknown".to_owned(),
    };
    let mut chips = Vec::new();
    if let (Some(burn), Some(age), false) = (limit.burn_per_hour, read_age, over)
        && burn >= 0.05
        && age <= 30 * 60
    {
        let text = if burn >= 9.95 {
            format!("+{burn:.0}%/hr")
        } else {
            format!("+{burn:.1}%/hr")
        };
        chips.push(Chip {
            text,
            tint: Tint::Grey,
            tip: "Over the last 30 minutes of readings.".to_owned(),
        });
    }
    if used.is_some_and(|used| used >= 100.0) {
        chips.push(Chip {
            text: "at the limit".to_owned(),
            tint: Tint::Band(Band::Red),
            tip: "You're at the top of this window: usage can't climb further until it resets."
                .to_owned(),
        });
    }
    if let Some(early) = limit.reset_early_at.filter(|_| !over) {
        let when = time.weekday_clock(early);
        chips.push(Chip {
            text: format!("reset early {when}"),
            tint: Tint::Grey,
            tip: format!(
                "Reset before its scheduled time, {when}: the meter fell to zero mid-cycle with \
                 its reset time unchanged."
            ),
        });
    }
    let waiting = if over {
        Some((
            "Awaiting first sample of new cycle".to_owned(),
            "Pacer will plot the new cycle once a fresh sample arrives.".to_owned(),
        ))
    } else if used.is_none() {
        Some(("no reading yet".to_owned(), String::new()))
    } else {
        None
    };
    let age = match read_age {
        Some(age) if !over => format!("read {}", words::age(age)),
        _ => String::new(),
    };
    let tip = match (used, read_age) {
        (Some(used), Some(age)) => format!("read {} {}", words::percent(used), words::age(age)),
        _ => "No reading yet".to_owned(),
    };
    LimitView {
        title: limit.label.to_uppercase(),
        caption,
        used: used.map_or_else(|| "--".to_owned(), words::percent),
        even,
        band,
        age,
        tip,
        chips,
        active: limit.active,
        chart: if waiting.is_some() {
            Chart::default()
        } else {
            chart(limit, time)
        },
        waiting,
    }
}

/// The chart of one limit: its readings in the window, broken where they stop for long, in the
/// colour of each piece's start; the dot at the latest; the axis of hours or of days.
pub fn chart(limit: &LimitKnown, time: &Time) -> Chart {
    let (Some(starts), Some(length)) = (limit.starts_at(), limit.length_ms) else {
        return Chart::default();
    };
    if length <= 0 {
        return Chart::default();
    }
    let x = |at: UtcMs| ((at.0 - starts.0) as f64 / length as f64).clamp(0.0, 1.0);
    let y = |used: f64| (1.0 - used / 100.0).clamp(0.0, 1.0);
    let mut points: Vec<(UtcMs, f64)> = limit.line.clone();
    if let (Some(at), Some(used)) = (limit.read_at, limit.used)
        && points.last().is_none_or(|(last, _)| at.0 > last.0)
        && at.0 >= starts.0
    {
        points.push((at, used));
    }
    let gap = length / 8;
    let mut runs: Vec<(String, Band)> = Vec::new();
    let mut open: Option<(String, Band)> = None;
    for pair in points.windows(2) {
        let ((from_at, from), (to_at, to)) = (pair[0], pair[1]);
        // The colour of where it arrives, so that the stretch that crossed into a band has it,
        // as the number and the dot do.
        let band = Band::of(to);
        if to_at.0 - from_at.0 > gap {
            runs.extend(open.take());
            continue;
        }
        let point = |at: UtcMs, used: f64| format!("{:.1} {:.1}", x(at) * 1000.0, y(used) * 1000.0);
        match &mut open {
            Some((commands, open_band)) if *open_band == band => {
                commands.push_str(&format!(" L {}", point(to_at, to)));
            }
            _ => {
                runs.extend(open.take());
                open = Some((
                    format!("M {} L {}", point(from_at, from), point(to_at, to)),
                    band,
                ));
            }
        }
    }
    runs.extend(open);
    let dot = points
        .last()
        .map(|(at, used)| (x(*at) as f32, y(*used) as f32, Band::of(*used)));
    let (grid, labels) = axis(starts, length, time);
    Chart {
        runs,
        dot,
        grid,
        labels,
    }
}

/// Hours for a window of six hours or less, else the days: a line at each midnight and the
/// day's name under its middle. None within 8% of the reset, where the end is.
fn axis(starts: UtcMs, length: i64, time: &Time) -> (Vec<f32>, Vec<(f32, String)>) {
    let ends = starts.0 + length;
    let share = |at: i64| ((at - starts.0) as f64 / length as f64) as f32;
    let room = ends - length * 8 / 100;
    let (mut grid, mut labels) = (Vec::new(), Vec::new());
    if length <= 6 * HOUR {
        let offset = time.zone.minutes_east(starts) * 60 * SECOND;
        let mut at = (starts.0 + offset).div_euclid(HOUR) * HOUR + HOUR - offset;
        while at < room {
            grid.push(share(at));
            labels.push((share(at), time.hour_tick(UtcMs(at))));
            at += HOUR;
        }
    } else {
        let mut day = time.day_of(starts);
        loop {
            day = Day(day.0 + 1);
            let midnight = time.start_of(day, UtcMs(starts.0)).0;
            if midnight >= room {
                break;
            }
            grid.push(share(midnight));
            let middle = midnight + DAY / 2;
            if middle < room {
                labels.push((share(middle), words::weekday_short(day).to_owned()));
            }
        }
        // The day the window began, where enough of it is left to have a name.
        let first = time.day_of(starts);
        let middle = time.start_of(first, starts).0 + DAY / 2;
        if middle > starts.0 + length * 4 / 100 && middle < room {
            labels.insert(0, (share(middle), words::weekday_short(first).to_owned()));
        }
    }
    (grid, labels)
}

/// One account's block of the pace card.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountView {
    pub name: String,
    pub signed_in: bool,
    pub limits: Vec<LimitView>,
}

/// Today's card.
#[derive(Debug, Clone, PartialEq)]
pub struct TodayView {
    /// "$12.3", the one number of the card.
    pub cost: String,
    pub cost_tip: String,
    pub remark: Option<Chip>,
    /// "5.0K tokens".
    pub tokens: String,
    pub tokens_tip: String,
}

pub fn today_view(today: &TodayKnown) -> TodayView {
    let (cost, cost_tip) = match today.cost {
        Some(cost) if today.unpriced > 0 => (
            words::cost(cost),
            format!(
                "{}, and {} requests without a known price",
                words::cost_exact(cost),
                words::grouped(today.unpriced as i64)
            ),
        ),
        Some(cost) => (words::cost(cost), words::cost_exact(cost)),
        None => (
            "—".to_owned(),
            "No price is known yet for today's requests".to_owned(),
        ),
    };
    let weekday = words::weekday(today.date);
    let remark = today.ratio.map(|ratio| {
        let up = ratio >= 1.3;
        let down = ratio <= 0.7 && today.cost.is_some_and(|cost| cost > 1.0);
        if up || down {
            let times = if ratio >= 10.0 {
                format!("{ratio:.0}×")
            } else {
                format!("{ratio:.1}×")
            };
            let band = match (up, ratio >= 3.0) {
                (true, true) => Band::Red,
                (true, false) => Band::Orange,
                (false, _) => Band::Green,
            };
            Chip {
                text: format!("{times} usual {weekday} spend"),
                tint: Tint::Band(band),
                tip: format!(
                    "Dollars spent so far today vs the median spent by this hour on your {weekday}s"
                ),
            }
        } else {
            Chip {
                text: format!("on your usual {weekday} pace"),
                tint: Tint::Grey,
                tip: format!("Spend so far vs the median spend by this hour on your {weekday}s"),
            }
        }
    });
    TodayView {
        cost,
        cost_tip,
        remark,
        tokens: format!("{} tokens", words::tokens(today.tokens)),
        tokens_tip: format!("{} tokens", words::grouped(today.tokens as i64)),
    }
}

/// The tray: its icon, its tooltip and its menu's rows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrayView {
    /// How full the limit that the icon shows is, and its band. `None`: a grey ring.
    pub icon: Option<(f64, Band)>,
    /// "42%", beside the icon where the desktop shows a label.
    pub label: String,
    pub tooltip: String,
    /// A line above everything, as when the engine is not running.
    pub notice: Option<String>,
    pub blocks: Vec<TrayBlock>,
    /// "Today  $12.3".
    pub today: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrayBlock {
    pub header: Option<String>,
    pub rows: Vec<String>,
    pub caption: Option<String>,
}

pub fn tray_view(known: &Known, engine: Engine, time: &Time) -> TrayView {
    let now = time.now;
    let several = known.accounts.len() > 1;
    let live = |limit: &LimitKnown| {
        let over = limit.resets_at.is_some_and(|resets| now.0 >= resets.0);
        limit.used.filter(|_| !over)
    };
    let blocks = known
        .accounts
        .iter()
        .map(|account| TrayBlock {
            header: several.then(|| match account.signed_in {
                true => format!("{} · signed in", account.name),
                false => account.name.clone(),
            }),
            rows: account
                .limits
                .iter()
                .map(|limit| {
                    let value = live(limit).map_or_else(|| "—".to_owned(), words::percent);
                    format!("{}  {value}", limit.short())
                })
                .collect(),
            caption: caption(&account.limits, now),
        })
        .collect();
    // Of the account that is signed in, the limit nearest its end: the one used the most, and
    // of two that are level the one that resets first.
    let account = known
        .accounts
        .iter()
        .find(|account| account.signed_in)
        .or(known.accounts.first());
    let nearest = account.and_then(|account| {
        let used = account
            .limits
            .iter()
            .filter_map(|limit| Some((limit, live(limit)?)));
        used.max_by(|(a, a_used), (b, b_used)| {
            a_used.total_cmp(b_used).then_with(|| {
                let reset = |limit: &LimitKnown| limit.resets_at.map_or(i64::MAX, |at| at.0);
                reset(b).cmp(&reset(a))
            })
        })
    });
    let notice = match engine {
        Engine::NotRunning => Some(NOT_RUNNING.to_owned()),
        Engine::NotAnswering => Some(format!("{NOT_ANSWERING}.")),
        Engine::Looking | Engine::Answering => None,
    };
    let (icon, label, tooltip) = match nearest {
        Some((limit, used)) => {
            let resets = limit
                .resets_at
                .map(|at| format!(" · resets in {}", words::roughly((at.0 - now.0) / SECOND)))
                .unwrap_or_default();
            (
                Some((used, Band::of(used))),
                words::percent(used),
                format!("{} {}{resets}", limit.label, words::percent(used)),
            )
        }
        None => (None, String::new(), "Pacer — collecting…".to_owned()),
    };
    TrayView {
        icon,
        label,
        tooltip: notice.clone().unwrap_or(tooltip),
        notice,
        blocks,
        today: known
            .today
            .as_ref()
            .map(|today| format!("Today  {}", today_view(today).cost)),
    }
}

/// The menu's one line of when an account's limits reset, as the Mac's: those that are full,
/// the soonest first, then the fullest of the others where its reset reads differently.
fn caption(limits: &[LimitKnown], now: UtcMs) -> Option<String> {
    let mut facts: Vec<String> = Vec::new();
    let resets = |limit: &LimitKnown| {
        let at = limit.resets_at.filter(|at| at.0 > now.0)?;
        Some(words::roughly((at.0 - now.0) / SECOND))
    };
    let mut full: Vec<&LimitKnown> = limits
        .iter()
        .filter(|limit| limit.used.is_some_and(|used| used >= 100.0))
        .collect();
    full.sort_by_key(|limit| limit.resets_at.map_or(i64::MAX, |at| at.0));
    for limit in full.iter().take(2) {
        if let Some(when) = resets(limit) {
            facts.push(format!("{} resets in {when}", limit.label));
        }
    }
    let fullest = limits
        .iter()
        .filter(|limit| limit.used.is_some_and(|used| used < 100.0))
        .max_by(|a, b| a.used.unwrap_or(0.0).total_cmp(&b.used.unwrap_or(0.0)));
    if facts.len() < 2
        && let Some(limit) = fullest
        && let Some(when) = resets(limit)
        && !facts.iter().any(|fact| fact.ends_with(&format!(" {when}")))
    {
        facts.push(format!("{} resets in {when}", limit.label));
    }
    (!facts.is_empty()).then(|| facts.join(" · "))
}

/// The moments at which an answer changes and nothing says so: the next reset, and the end of
/// today. The earliest after `after`.
pub fn next_moment(known: &Known, after: UtcMs) -> Option<UtcMs> {
    let resets = known
        .accounts
        .iter()
        .flat_map(|account| &account.limits)
        .filter_map(|limit| limit.resets_at);
    let ends = known.today.as_ref().and_then(|today| today.ends_at);
    resets.chain(ends).filter(|at| at.0 > after.0).min()
}

/// A switch of Settings.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchView {
    pub name: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    pub on: bool,
    /// Whether the daemon said anything of it.
    pub known: bool,
}

/// The switches, in the order Settings shows them: the setting, its title and what it does.
pub const SWITCHES: [(&str, &str, &str); 4] = [
    (
        "alerts.on",
        "Alerts on this computer",
        "Notices for your limits and spending, shown by this computer.",
    ),
    (
        "alert.reset",
        "When a limit resets",
        "A notice when a limit is reset at its time.",
    ),
    (
        "alert.early_reset",
        "When a limit resets early",
        "A notice when Anthropic resets a limit before its time.",
    ),
    (
        "online.limits",
        "Ask Anthropic how full the limits are",
        "Without it, limits come only from your Claude Code sessions.",
    ),
];

pub fn switches(known: &[SettingKnown]) -> Vec<SwitchView> {
    SWITCHES
        .iter()
        .map(|(name, title, detail)| {
            let setting = known.iter().find(|setting| setting.name == *name);
            let value = setting.and_then(|setting| setting.value.as_ref());
            SwitchView {
                name,
                title,
                detail,
                on: value.is_some_and(is_on),
                known: value.is_some(),
            }
        })
        .collect()
}

fn is_on(value: &Value) -> bool {
    match value {
        Value::Bool(on) => *on,
        Value::Object(fields) => fields.get("on") == Some(&Value::Bool(true)),
        _ => false,
    }
}

/// What to `PUT` to turn a switch on or off: the value as it came, with only `on` changed, so a
/// field this window does not know stays (core/docs/api.md, "A value is replaced whole").
pub fn switched(known: &[SettingKnown], name: &str, on: bool) -> String {
    let value = known
        .iter()
        .find(|setting| setting.name == name)
        .and_then(|setting| setting.value.clone());
    let value = match value {
        Some(Value::Object(mut fields)) => {
            fields.insert("on".to_owned(), Value::Bool(on));
            Value::Object(fields)
        }
        Some(Value::Bool(_)) => Value::Bool(on),
        // Nothing said yet: the shape that settings.md gives each one.
        _ if name.starts_with("alert.") => serde_json::json!({ "on": on }),
        _ => Value::Bool(on),
    };
    value.to_string()
}

/// A part of a URL's query.
pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
