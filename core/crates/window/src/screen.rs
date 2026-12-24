// SPDX-License-Identifier: MIT
//! What is drawn, from what the daemon answered: the rows, percentages, colours, countdowns and
//! chart points of the window, and the rows and icon of the tray. Nothing here knows Slint, a
//! socket or the system's clock: the answers, the moment and the time zone come in, so every
//! word on the screen can be tested against recorded answers.

use pacer_domain::{Day, UtcMs};
use serde_json::Value;

use crate::answers::{
    self, Accounts, AllLimits, Compared, Daily, Readings, Sessions, Settings, Usage,
};
use crate::band::{Band, PaceBand};
use crate::words::{self, Time};

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 3600 * SECOND;
const DAY: i64 = 24 * HOUR;

/// Readings further apart than this leave a gap in the chart (the Mac's `ReadingCoverage.maxGap`).
const MAX_GAP: i64 = 30 * 60 * SECOND;

/// What the daemon said, as the window keeps it between answers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Known {
    pub accounts: Vec<AccountKnown>,
    pub today: Option<TodayKnown>,
    /// What is happening now, as the Mac's Now card has it.
    pub now: Option<NowKnown>,
    /// How much each account has used all told, by the account's id.
    pub totals: Vec<(String, TotalsKnown)>,
    pub settings: Vec<SettingKnown>,
}

/// All an account has used: the header's "24,565 turns · Jun 10 – Sep 18".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TotalsKnown {
    pub turns: u64,
    pub first_at: Option<UtcMs>,
    pub last_at: Option<UtcMs>,
}

/// The last hour or two, and the session used last.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NowKnown {
    /// The last 60 minutes, for the rate of the last hour.
    pub hour_cost: f64,
    pub hour_tokens: u64,
    pub hour_requests: u64,
    pub session: Option<SessionKnown>,
    /// When the next minute begins, which nothing at `/v1/changes` tells.
    pub ends_at: Option<UtcMs>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionKnown {
    pub project: String,
    pub model: Option<String>,
    pub first_at: Option<UtcMs>,
    pub last_at: UtcMs,
    pub cost: Option<f64>,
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

/// The question for the charts of one account: all its windows at once, from where the longest
/// began, thinned to about a dot for each pixel of the shortest, and to under the half hour that
/// is a gap (`stretch=1500`, as `docs/api.md` has it).
pub fn readings_path(account: &str, limits: &[LimitKnown]) -> Option<String> {
    let starts = limits.iter().filter_map(LimitKnown::starts_at).min()?;
    readings_from(account, limits, starts)
}

/// The same question for what came since `from` alone.
pub fn readings_from(account: &str, limits: &[LimitKnown], from: UtcMs) -> Option<String> {
    Some(format!(
        "/v1/limits/readings?from={}&account={}&stretch={}",
        pacer_api::Moment(from),
        escape(account),
        stretch(limits)?,
    ))
}

/// The seconds that the charts of one account are thinned to.
fn stretch(limits: &[LimitKnown]) -> Option<i64> {
    let shortest = limits.iter().filter_map(|limit| limit.length_ms).min()?;
    Some((shortest / SECOND / 300).clamp(1, 25 * 60))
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

/// What of an account's readings is asked for after a change, its limits having been `before`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Since {
    /// No limit was read again: the lines are as they were.
    Nothing,
    /// What came since then, to go after what there is.
    From(UtcMs),
    /// All of it: a limit is new or in another cycle, or there is no line to go on from.
    Whole,
}

/// A reading can be told a while after it was made, by a session that was slower than another:
/// what came in the last minutes is asked for once more each time.
const TOLD_LATE: i64 = 2 * MINUTE;

/// The answer of a week of one login is the longest that there is, 0.5 to 1 MB even thinned, and
/// a limit is read again every few seconds while agents work: asked whole at each of those it
/// was most of what the daemon did for a window. Only what came since is asked.
pub fn readings_since(before: &[LimitKnown], now: &[LimitKnown]) -> Since {
    let mut read_again = false;
    for limit in now {
        let Some(was) = before.iter().find(|it| it.identity == limit.identity) else {
            return Since::Whole;
        };
        // As the Mac's `RateLimitCycle.contains`: the reset is said anew with every reading
        // and differs by some seconds, so the same cycle is one within half a window.
        let same_cycle = match (was.resets_at, limit.resets_at, limit.length_ms) {
            (Some(was), Some(resets), Some(length)) => (was.0 - resets.0).abs() < length / 2,
            (None, None, _) => true,
            _ => false,
        };
        if !same_cycle || was.length_ms != limit.length_ms {
            return Since::Whole;
        }
        read_again |= was.read_at != limit.read_at || was.used != limit.used;
    }
    if !read_again {
        return Since::Nothing;
    }
    let heard_to = before.iter().filter_map(|it| it.line.last()).map(|it| it.0);
    match heard_to.max() {
        // To the second, as the question is written.
        Some(at) => Since::From(UtcMs((at.0 - TOLD_LATE).div_euclid(SECOND) * SECOND)),
        None => Since::Whole,
    }
}

/// The line of `limit` once `readings` says what came since `from`: what there was up to then,
/// and after it what the answer has.
pub fn line_grown(
    before: &[LimitKnown],
    limit: &LimitKnown,
    from: UtcMs,
    readings: &Readings,
) -> Vec<(UtcMs, f64)> {
    let mut grown = line_kept(before, limit);
    grown.retain(|(at, _)| *at < from);
    grown.extend(line(readings, limit));
    grown
}

/// Leaves out of every line of an account what the daemon leaves out of an answer with
/// `stretch`: a reading between two others of its stretch of time, in height too. The daemon
/// thins what one answer has, and a line that grows by many small answers would keep every
/// reading of a week without this, 20 000 of them for a login that several programs ask about.
/// Whatever the order they are left out in, the same ones are: leaving one out neither makes
/// another one lie between its neighbours nor stops it from doing so.
pub fn thin(limits: &mut [LimitKnown]) {
    let Some(stretch) = stretch(limits) else {
        return;
    };
    let length = stretch * SECOND;
    for limit in limits {
        let line = &limit.line;
        let of = |nth: usize| line[nth].0.0.div_euclid(length);
        let between = |nth: usize| {
            nth > 0
                && nth + 1 < line.len()
                && of(nth - 1) == of(nth + 1)
                && (line[nth - 1].1..=line[nth + 1].1).contains(&line[nth].1)
        };
        let mut between = (0..line.len()).map(between).collect::<Vec<_>>().into_iter();
        limit.line.retain(|_| !between.next().unwrap_or_default());
    }
}

/// The line that `limit` had among `before`, for while nobody asks for a newer one: what of it
/// is in the window that the limit is in now.
pub fn line_kept(before: &[LimitKnown], limit: &LimitKnown) -> Vec<(UtcMs, f64)> {
    let starts = limit.starts_at();
    let before = before.iter().find(|it| it.identity == limit.identity);
    let line = before.into_iter().flat_map(|it| &it.line);
    line.filter(|(at, _)| starts.is_none_or(|starts| *at >= starts))
        .copied()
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

/// What an account has used all told, from `/v1/usage?by=account`.
pub fn totals(usage: &Usage) -> Vec<(String, TotalsKnown)> {
    usage
        .rows
        .iter()
        .filter_map(|row| {
            let id = row.account.clone()?;
            Some((
                id,
                TotalsKnown {
                    turns: row.requests.unwrap_or(0),
                    first_at: answers::moment(row.first_at.as_deref()),
                    last_at: answers::moment(row.last_at.as_deref()),
                },
            ))
        })
        .collect()
}

/// The question for the last hour, which is how the Mac rates "$/hr": from the start of the
/// current minute less 60 minutes (`HappeningNow` asks `from: minute - 3600`), asked again at
/// each minute.
pub fn hours_path(time: &Time) -> String {
    let minute = time.now.0.div_euclid(MINUTE) * MINUTE;
    format!("/v1/usage?from={}", pacer_api::Moment(UtcMs(minute - HOUR)))
}

/// The Now card from the last two hours of use, the session used last and what it cost.
pub fn now(
    hours: &Usage,
    sessions: &Sessions,
    session_use: Option<&Usage>,
    time: &Time,
) -> NowKnown {
    let mut now = NowKnown {
        ends_at: Some(next_minute(time)),
        ..NowKnown::default()
    };
    for row in &hours.rows {
        now.hour_cost += row.cost_usd.unwrap_or(0.0);
        now.hour_tokens += row.tokens();
        now.hour_requests += row.requests.unwrap_or(0);
    }
    now.session = sessions.sessions.first().and_then(|row| {
        let last_at = answers::moment(row.last_active_at.as_deref())?;
        let used = session_use.and_then(|usage| usage.rows.first());
        let project = row
            .project
            .clone()
            .filter(|name| !name.is_empty())
            .or_else(|| {
                let path = row.project_path.as_deref()?;
                path.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        Some(SessionKnown {
            project,
            model: row.model.clone(),
            first_at: used.and_then(|used| answers::moment(used.first_at.as_deref())),
            last_at,
            cost: used.and_then(|used| used.cost_usd),
        })
    });
    now
}

/// Nothing at `/v1/changes` tells that a minute has gone, which moves what the last hour is.
pub fn next_minute(time: &Time) -> UtcMs {
    UtcMs(time.now.0.div_euclid(MINUTE) * MINUTE + MINUTE)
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
    pub runs: Vec<(String, PaceBand)>,
    /// Readings alone between two gaps, which no line joins: drawn as points.
    pub lone: Vec<(f32, f32, PaceBand)>,
    /// Where the latest reading is, as shares of the width and the height from the top.
    pub dot: Option<(f32, f32, PaceBand)>,
    /// The axis's gridlines, as shares of the width, and its labels.
    pub grid: Vec<f32>,
    pub labels: Vec<(f32, String)>,
}

/// The even pace, from 0% at the window's start to 100% at its reset: the same for every chart.
pub const EVEN: &str = "M 0 1000 L 1000 0";

/// A gridline at 0, 50 and 100%.
pub const LEVELS: &str = "M 0 0 L 1000 0 M 0 500 L 1000 500 M 0 1000 L 1000 1000";

pub fn limit_view(limit: &LimitKnown, time: &Time) -> LimitView {
    limit_view_after(limit, time, None)
}

/// As [`limit_view`], with what the same column drew last and of what. A limit that is as it was
/// then has its line as it was, and the line is the long work of a view: every reading of a week
/// is written out for it, at every answer and every minute, of every limit.
pub fn limit_view_after(
    limit: &LimitKnown,
    time: &Time,
    before: Option<(&LimitKnown, &LimitView)>,
) -> LimitView {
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
        chart: match before {
            _ if waiting.is_some() => Chart::default(),
            Some((known, view)) if known == limit && view.waiting.is_none() => {
                chart_again(limit, time, &view.chart)
            }
            _ => chart(limit, time),
        },
        waiting,
    }
}

/// The chart of a limit that is as it was when `before` was drawn of it: the line is of the
/// limit alone, and the axis is in the clock times of here, which is asked each time.
fn chart_again(limit: &LimitKnown, time: &Time, before: &Chart) -> Chart {
    match (limit.starts_at(), limit.length_ms) {
        (Some(starts), Some(length)) if length > 0 => {
            let (grid, labels) = axis(starts, length, time);
            Chart {
                grid,
                labels,
                ..before.clone()
            }
        }
        _ => Chart::default(),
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
    // Cut where Pacer was not reading and the limit moved meanwhile, as the Mac does
    // (`ReadingCoverage.hidesChange`, #421, #423): more than half an hour between two readings
    // that are two points or more apart. A week that only sessions tell of stays one line.
    let mut pieces: Vec<Vec<(UtcMs, f64)>> = Vec::new();
    for (index, point) in points.iter().enumerate() {
        let hides = index > 0 && {
            let (earlier_at, earlier) = points[index - 1];
            point.0.0 - earlier_at.0 > MAX_GAP && (point.1 - earlier).abs() >= 2.0
        };
        match pieces.last_mut() {
            Some(piece) if !hides => piece.push(*point),
            _ => pieces.push(vec![*point]),
        }
    }
    let mut runs: Vec<(String, PaceBand)> = Vec::new();
    let mut lone: Vec<(f32, f32, PaceBand)> = Vec::new();
    // Where the even pace is at a moment, as the Mac's `PaceBand` compares a reading with it.
    let pace_band = |at: UtcMs, used: f64| PaceBand::of(used, x(at) * 100.0);
    let point = |at: UtcMs, used: f64| format!("{:.1} {:.1}", x(at) * 1000.0, y(used) * 1000.0);
    for piece in &pieces {
        // A lone reading between two gaps is a point, not a line of nothing.
        if let [(at, used)] = piece.as_slice() {
            // The latest reading has its dot already.
            if points.last().is_none_or(|last| last.0 != *at) {
                lone.push((x(*at) as f32, y(*used) as f32, pace_band(*at, *used)));
            }
            continue;
        }
        let mut open: Option<(String, PaceBand)> = None;
        for pair in piece.windows(2) {
            let ((from_at, from), (to_at, to)) = (pair[0], pair[1]);
            // The colour of where the stretch starts, as the Mac's chart has it: a stretch is
            // coloured by its earlier reading against the even pace at that moment.
            let band = pace_band(from_at, from);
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
    }
    let dot = points
        .last()
        .map(|(at, used)| (x(*at) as f32, y(*used) as f32, pace_band(*at, *used)));
    let (grid, labels) = axis(starts, length, time);
    Chart {
        runs,
        lone,
        dot,
        grid,
        labels,
    }
}

/// The first moment of `day` here, at the offset in force at that moment: the offset is asked at
/// the day's start in UTC, and again at what that gave, which is right unless a change falls
/// within a day of it.
fn day_start(time: &Time, day: Day) -> UtcMs {
    let guess = time.start_of(day, UtcMs(day.0 * DAY));
    time.start_of(day, guess)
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
        // Each day's own start, at the offset of that day: after a clock change in the week the
        // later days are an hour off the first one's.
        let start_of = |day: Day| day_start(time, day);
        let mut day = time.day_of(starts);
        loop {
            day = Day(day.0 + 1);
            let midnight = start_of(day).0;
            if midnight >= room {
                break;
            }
            grid.push(share(midnight));
            let middle = (midnight + start_of(Day(day.0 + 1)).0) / 2;
            if middle < room {
                labels.push((share(middle), words::weekday_short(day).to_owned()));
            }
        }
        // The day the window began, where enough of it is left to have a name.
        let first = time.day_of(starts);
        let middle = (start_of(first).0 + start_of(Day(first.0 + 1)).0) / 2;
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

/// The Now card: the rate of the last hour, and what is running.
#[derive(Debug, Clone, PartialEq)]
pub struct NowView {
    /// "$34.8", or empty while nothing was spent.
    pub rate: String,
    pub rate_tip: String,
    /// What is under it.
    pub line: String,
    pub line_tip: String,
    /// The chip: "live", or "last sample 3m ago" in words.
    pub live: bool,
    pub last_sample: String,
    /// Where nothing was spent this hour: the two lines of "Nothing running."
    pub quiet: Option<(String, String)>,
}

/// A session counts as running when it was used in the last ten minutes, as the Mac has it.
const RUNNING: i64 = 600;

pub fn now_view(now: &NowKnown, time: &Time) -> NowView {
    let age = now
        .session
        .as_ref()
        .map(|session| (time.now.0 - session.last_at.0).div_euclid(SECOND));
    let live = age.is_some_and(|age| age < RUNNING);
    let last_sample = match (live, age) {
        (false, Some(age)) => format!("last sample {}", words::age(age)),
        _ => String::new(),
    };
    let mut view = NowView {
        rate: String::new(),
        rate_tip: String::new(),
        line: String::new(),
        line_tip: String::new(),
        live,
        last_sample,
        quiet: None,
    };
    if now.hour_tokens == 0 && now.hour_cost == 0.0 {
        view.quiet = Some(match (&now.session, age) {
            (Some(session), Some(age)) => (
                "Nothing running.".to_owned(),
                format!(
                    "Last activity {}{}.",
                    words::age(age),
                    session
                        .model
                        .as_deref()
                        .map(|model| format!(" — {}", pacer_domain::model_display_name(model)))
                        .unwrap_or_default()
                ),
            ),
            _ => (
                "No samples yet. This tile lights up as Claude Code activity hits the store."
                    .to_owned(),
                String::new(),
            ),
        });
        return view;
    }
    view.rate = words::cost(now.hour_cost);
    view.rate_tip = format!(
        "{} over the last hour — {} tokens, {} samples",
        words::cost_exact(now.hour_cost),
        words::grouped(now.hour_tokens as i64),
        words::grouped(now.hour_requests as i64)
    );
    match now.session.as_ref().filter(|_| live) {
        Some(session) => {
            let duration = session
                .first_at
                .map(|first| (session.last_at.0 - first.0).max(0) as f64 / HOUR as f64)
                .map(|hours| {
                    if hours < 1.0 {
                        format!("{} min", ((hours * 60.0).round() as i64).max(1))
                    } else {
                        format!("{hours:.1} hr")
                    }
                });
            let mut parts = vec![session.project.clone()];
            if let Some(duration) = duration {
                parts.push(format!("{duration} session"));
            }
            if let Some(cost) = session.cost {
                parts.push(words::cost(cost));
            }
            view.line = parts.join(" · ");
            if let Some(cost) = session.cost {
                view.line_tip = format!("Session total {}", words::cost_exact(cost));
            }
        }
        None => {
            let samples = now.hour_requests;
            view.line = if samples > 0 {
                format!(
                    "{} tokens · {} sample{} this hour",
                    words::tokens(now.hour_tokens),
                    samples,
                    if samples == 1 { "" } else { "s" }
                )
            } else {
                format!("{} tokens this hour", words::tokens(now.hour_tokens))
            };
        }
    }
    view
}

/// "24,565 turns · Jun 10 – Sep 18", as the Mac's account header has it; empty without turns.
pub fn totals_line(totals: &TotalsKnown, time: &Time) -> String {
    if totals.turns == 0 {
        return String::new();
    }
    let mut parts = vec![format!("{} turns", words::grouped(totals.turns as i64))];
    if let (Some(first), Some(last)) = (totals.first_at, totals.last_at) {
        let (first, last) = (
            words::day_month(time.day_of(first)),
            words::day_month(time.day_of(last)),
        );
        parts.push(if first == last {
            last
        } else {
            format!("{first} – {last}")
        });
    }
    parts.join(" · ")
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
    let hour = known.now.as_ref().and_then(|now| now.ends_at);
    resets
        .chain(ends)
        .chain(hour)
        .filter(|at| at.0 > after.0)
        .min()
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
