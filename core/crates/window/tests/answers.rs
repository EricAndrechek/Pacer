// SPDX-License-Identifier: MIT
//! What the window and the tray draw of answers the daemon gave, as recorded for the engine's own
//! tests (`crates/pacer/tests/screens`, `testdata/api`): the rows, the percentages, the colours
//! and the countdowns, at the moment they were recorded.

use pacer_domain::UtcMs;
use pacer_window::answers::{
    self, Accounts, AllLimits, Compared, Daily, Reading, Readings, Settings, Usage,
};
use pacer_window::band::{Band, PaceBand};
use pacer_window::screen::{self, Engine, Known, LimitKnown, Since, Tint};
use pacer_window::tray::{self, Action, Row};
use pacer_window::words::{Fixed, Time};

fn recorded(path: &str) -> String {
    let path = format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn read<T: for<'a> serde::Deserialize<'a>>(path: &str) -> T {
    answers::read(&recorded(path)).unwrap_or_else(|| panic!("{path} does not read"))
}

/// The answers' `generatedAt`.
fn then() -> UtcMs {
    answers::moment(Some("2026-10-15T20:00:00Z")).expect("a moment")
}

/// New York in October: four hours behind.
const EASTERN: Fixed = Fixed(-240);

fn at(now: UtcMs) -> Time<'static> {
    Time {
        now,
        zone: &EASTERN,
        hour12: true,
    }
}

fn known() -> Known {
    let accounts: Accounts = read("crates/pacer/tests/screens/accounts.json");
    let limits: AllLimits = read("crates/pacer/tests/screens/limits.json");
    let daily: Daily = read("testdata/api/usage-daily.json");
    let usage: Usage = read("crates/pacer/tests/screens/usage-of-accounts-today.json");
    let compared: Compared = read("crates/pacer/tests/screens/compared.json");
    let settings: Settings = read("crates/pacer/tests/screens/settings.json");
    Known {
        accounts: screen::accounts(&accounts, &limits),
        today: screen::today(&daily, &usage, Some(&compared)),
        settings: screen::settings(&settings),
        ..Known::default()
    }
}

#[test]
fn the_accounts_come_in_their_order_with_the_shortest_limit_first() {
    let known = known();
    let names: Vec<(&str, bool)> = known
        .accounts
        .iter()
        .map(|account| (account.name.as_str(), account.signed_in))
        .collect();
    assert_eq!(names, [("Account 00a1", true), ("Account 00b2", false)]);
    let labels: Vec<Vec<&str>> = known
        .accounts
        .iter()
        .map(|account| {
            account
                .limits
                .iter()
                .map(|limit| limit.label.as_str())
                .collect()
        })
        .collect();
    assert_eq!(
        labels,
        [vec!["5-hour", "7-day", "Fable"], vec!["5-hour", "7-day"]]
    );
}

#[test]
fn a_limit_reads_as_the_macs_pace_column() {
    let known = known();
    let time = at(then());
    let first = &known.accounts[0];
    let session = screen::limit_view(&first.limits[0], &time);
    assert_eq!(session.title, "5-HOUR");
    assert_eq!(session.used, "37%");
    // Four hours of its length gone, out of 5.
    assert_eq!(session.even, "/ 80%");
    assert_eq!(session.band, Some(Band::Green));
    assert_eq!(session.caption, "resets in 1 hr. · 5:00 PM");
    assert_eq!(session.age, "read 5m ago");
    let chips: Vec<&str> = session
        .chips
        .iter()
        .map(|chip| chip.text.as_str())
        .collect();
    assert_eq!(chips, ["+32%/hr"]);
    assert!(session.waiting.is_none());

    let week = screen::limit_view(&first.limits[1], &time);
    assert_eq!(week.title, "7-DAY");
    assert_eq!(week.used, "44%");
    // 77 of 168 hours.
    assert_eq!(week.even, "/ 46%");
    assert_eq!(week.caption, "resets in 3 days · Mon 11 AM");
    assert_eq!(week.chips[0].text, "+4.0%/hr");

    let model = screen::limit_view(&first.limits[2], &time);
    assert_eq!(
        (model.title.as_str(), model.used.as_str()),
        ("FABLE", "16%")
    );
    assert_eq!(first.limits[2].short(), "FABLE");

    let second = &known.accounts[1];
    let quiet = screen::limit_view(&second.limits[0], &time);
    assert_eq!(
        (quiet.used.as_str(), quiet.age.as_str()),
        ("2%", "read 40m ago")
    );
    assert!(quiet.chips.is_empty(), "no burn is told of it");
    let early = screen::limit_view(&second.limits[1], &time);
    assert_eq!(early.used, "6%");
    let chip = &early.chips[0];
    assert_eq!(
        (chip.text.as_str(), chip.tint),
        ("reset early Thu 3 PM", Tint::Grey)
    );
}

#[test]
fn each_band_is_the_macs_usage_band() {
    let mut known = known();
    let limit = &mut known.accounts[0].limits[0];
    for (used, band) in [
        (49.4, Band::Green),
        (50.0, Band::Yellow),
        (74.9, Band::Yellow),
        (75.0, Band::Orange),
        (89.9, Band::Orange),
        (90.0, Band::Red),
    ] {
        limit.used = Some(used);
        assert_eq!(
            screen::limit_view(limit, &at(then())).band,
            Some(band),
            "{used}"
        );
    }
    limit.used = Some(100.0);
    let full = screen::limit_view(limit, &at(then()));
    assert_eq!(full.chips[1].text, "at the limit");
    assert_eq!(full.chips[1].tint, Tint::Band(Band::Red));
}

#[test]
fn a_limit_past_its_reset_waits_for_the_new_cycle() {
    let known = known();
    let limit = &known.accounts[0].limits[0];
    let later = UtcMs(then().0 + 2 * 3600 * 1000);
    let view = screen::limit_view(limit, &at(later));
    assert_eq!(view.used, "--");
    assert_eq!(view.even, "");
    assert_eq!(view.caption, "cycle reset · awaiting");
    assert_eq!(
        view.waiting.map(|(title, _)| title),
        Some("Awaiting first sample of new cycle".to_owned())
    );
    // The reset is a moment nothing at /v1/changes tells of: the feed asks again at it.
    assert_eq!(screen::next_moment(&known, then()), limit.resets_at);
}

#[test]
fn the_chart_draws_the_readings_and_the_even_pace_between_the_window_s_ends() {
    let mut known = known();
    let readings: Readings = read("crates/pacer/tests/screens/readings-of-a-window.json");
    let limit = &mut known.accounts[1].limits[1];
    limit.line = screen::line(&readings, limit);
    assert_eq!(limit.line.len(), 4);
    let path = screen::readings_path(
        "bbbbbbbb-2222-4222-8222-0000000000b2",
        std::slice::from_ref(limit),
    )
    .expect("a window with a reset");
    assert!(path.starts_with("/v1/limits/readings?from=2026-10-13T10:00:00Z&account=bbbbbbbb-"));
    assert!(path.ends_with("&stretch=1500"), "{path}");
    assert!(!path.contains("window="), "{path}");
    let chart = screen::chart(limit, &at(then()));
    // The window began Oct 13 10:00Z and lasts 168 hours. The even pace at the readings is 33.3%
    // (18:00 Oct 15, 56 hours in) and 33.9% and 34.1% (57 and 57.3 hours in). The first is read
    // at 30%, within 5 points of it: on pace. The next two, 2% and 1%, are far below: green.
    // The hour between the first and the second is more than the half hour of a gap, and the
    // level fell 28 points across it (the meter was reset, or not read): the Mac breaks the line
    // there, and the first reading stands alone, a point. The other two, 10 minutes apart, are
    // one line, green.
    assert_eq!(chart.runs.len(), 1);
    assert_eq!(chart.runs[0].1, PaceBand::Green);
    assert!(chart.runs[0].0.starts_with("M "));
    assert_eq!(chart.runs[0].0.matches(" L ").count(), 2);
    assert_eq!(chart.lone.len(), 1);
    assert_eq!(chart.lone[0].2, PaceBand::OnPace);
    let (x, y, band) = chart.dot.expect("a dot at the latest");
    assert!(
        (0.0..1.0).contains(&x) && (0.9..1.0).contains(&y),
        "{x} {y}"
    );
    assert_eq!(band, PaceBand::Green);
    // A line at each midnight inside the week, and the days' names under them; none near the
    // reset, and none for the first morning, too little of which is in the window to name.
    assert_eq!(chart.grid.len(), 6);
    let days: Vec<&str> = chart.labels.iter().map(|(_, day)| day.as_str()).collect();
    assert_eq!(days, ["Wed", "Thu", "Fri", "Sat", "Sun", "Mon"]);
    // The even pace is always the same line, from the start at 0% to the reset at 100%.
    assert_eq!(screen::EVEN, "M 0 1000 L 1000 0");
}

#[test]
fn a_long_silence_breaks_the_line() {
    let mut known = known();
    let limit = &mut known.accounts[0].limits[1];
    let start = limit.starts_at().expect("a start").0;
    let hour = 3600 * 1000;
    limit.line = vec![
        (UtcMs(start + hour), 10.0),
        (UtcMs(start + hour + 600_000), 20.0),
        // A day and a half later: more than an eighth of the week.
        (UtcMs(start + 40 * hour), 30.0),
        (UtcMs(start + 40 * hour + 600_000), 60.0),
    ];
    limit.read_at = None;
    let chart = screen::chart(limit, &at(then()));
    let bands: Vec<PaceBand> = chart.runs.iter().map(|(_, band)| *band).collect();
    // One hour is 0.595 points of the even pace (100 / 168). The readings of hour 1 and hour 40:
    // 10% at pace 0.6 is 9.4 above it (yellow, as it is under 15 above), and 30% at pace 23.8 is
    // 6.2 above (yellow). The stretches that start there have those colours, and the silence
    // between hours 2 and 40 is no stretch. The dot is the last reading, 60% at pace 24.4: red.
    assert_eq!(bands, [PaceBand::Yellow, PaceBand::Yellow]);
    assert_eq!(chart.dot.map(|(_, _, band)| band), Some(PaceBand::Red));
}

#[test]
fn today_is_one_cost_with_its_tokens() {
    let known = known();
    let today = known.today.as_ref().expect("today");
    let view = screen::today_view(today);
    assert_eq!(view.cost, "$0.44");
    assert_eq!(view.cost_tip, "$0.44");
    assert_eq!(view.tokens, "799K tokens");
    assert_eq!(view.tokens_tip, "798,588 tokens");
    // compared.json has no today: too few days like it to say.
    assert!(view.remark.is_none());
    let mut busy = today.clone();
    busy.ratio = Some(1.6);
    let remark = screen::today_view(&busy).remark.expect("a remark");
    assert_eq!(remark.text, "1.6× usual Thursday spend");
    assert_eq!(remark.tint, Tint::Band(Band::Orange));
    busy.ratio = Some(1.0);
    let usual = screen::today_view(&busy).remark.expect("a remark");
    assert_eq!(usual.text, "on your usual Thursday pace");
}

#[test]
fn the_tray_menu_is_the_macs_dropdown() {
    let known = known();
    let view = screen::tray_view(&known, Engine::Answering, &at(then()));
    let rows = tray::rows(&view);
    let text = |row: &Row| match row {
        Row::Text(text) => text.clone(),
        Row::Separator => "—".to_owned(),
        Row::Button(action) => format!("[{}]", action.title()),
    };
    let rows: Vec<String> = rows.iter().map(text).collect();
    assert_eq!(
        rows,
        [
            "Account 00a1 · signed in",
            "5H  37%",
            "7D  44%",
            "FABLE  16%",
            "7-day resets in 4 days",
            "—",
            "Account 00b2",
            "5H  2%",
            "7D  6%",
            "7-day resets in 5 days",
            "—",
            "Today  $0.44",
            "—",
            "[Open Pacer]",
            "[Settings…]",
            "—",
            "[Quit Pacer]",
        ]
    );
    // The signed-in account's limit nearest its end: the most used.
    assert_eq!(view.icon, Some((44.0, Band::Green)));
    assert_eq!(view.label, "44%");
    assert_eq!(view.tooltip, "7-day 44% · resets in 4 days");
    assert_eq!(Action::Quit.title(), "Quit Pacer");
}

#[test]
fn without_the_engine_the_tray_says_so() {
    let view = screen::tray_view(&Known::default(), Engine::NotRunning, &at(then()));
    let rows = tray::rows(&view);
    assert_eq!(
        rows[0],
        Row::Text("Pacer's engine is not running.".to_owned())
    );
    assert_eq!(view.icon, None);
    assert_eq!(view.tooltip, "Pacer's engine is not running.");
}

#[test]
fn settings_are_switched_without_losing_what_this_window_does_not_know() {
    let known = known();
    let switches = screen::switches(&known.settings);
    let states: Vec<(&str, bool, bool)> = switches
        .iter()
        .map(|switch| (switch.name, switch.on, switch.known))
        .collect();
    assert_eq!(
        states,
        [
            ("alerts.on", true, true),
            ("alert.reset", false, true),
            ("alert.early_reset", true, true),
            ("online.limits", true, true),
        ]
    );
    assert_eq!(
        screen::switched(&known.settings, "alerts.on", false),
        "false"
    );
    assert_eq!(
        screen::switched(&known.settings, "alert.reset", true),
        r#"{"on":true}"#
    );
    assert_eq!(
        screen::switched(&known.settings, "alert.day_cost", true),
        r#"{"on":true,"usd":50}"#
    );
    assert_eq!(
        pacer_api::setting_path("alert.reset", &[]),
        "/v1/settings/alert.reset"
    );
}

/// A window of 300 minutes that began at moment 0, read at the 120th minute, with the readings of
/// its first two hours every half hour.
fn short_window(line: &[(i64, f64)]) -> screen::LimitKnown {
    const MINUTE: i64 = 60_000;
    screen::LimitKnown {
        length_ms: Some(300 * MINUTE),
        resets_at: Some(UtcMs(300 * MINUTE)),
        read_at: line.last().map(|(minute, _)| UtcMs(minute * MINUTE)),
        used: line.last().map(|(_, used)| *used),
        line: line
            .iter()
            .map(|(minute, used)| (UtcMs(minute * MINUTE), *used))
            .collect(),
        ..screen::LimitKnown::default()
    }
}

#[test]
fn the_line_is_coloured_by_pace_as_the_mac_does() {
    // The even pace is at 10, 20, 30 and 40% at minutes 30, 60, 90 and 120. Each stretch has the
    // colour of its earlier reading against the pace at that moment:
    //   minute   0: 0%  at pace  0 -> on pace (within 5 points)
    //   minute  30: 3%  at pace 10 -> green (7 below, more than 5)
    //   minute  60: 26% at pace 20 -> yellow (6 above; 25 is still on pace)
    //   minute  90: 46% at pace 30 -> red (16 above; 45 is still yellow)
    //   minute 120: 36% at pace 40 -> on pace (4 below), which only the dot has.
    let limit = short_window(&[(0, 0.0), (30, 3.0), (60, 26.0), (90, 46.0), (120, 36.0)]);
    let zone = Fixed(0);
    let time = Time {
        now: UtcMs(120 * 60_000),
        zone: &zone,
        hour12: false,
    };
    let chart = screen::chart(&limit, &time);
    let bands: Vec<PaceBand> = chart.runs.iter().map(|(_, band)| *band).collect();
    assert_eq!(
        bands,
        [
            PaceBand::OnPace,
            PaceBand::Green,
            PaceBand::Yellow,
            PaceBand::Red
        ]
    );
    assert_eq!(chart.dot.map(|(_, _, band)| band), Some(PaceBand::OnPace));
}

#[test]
fn the_short_windows_axis_is_in_clock_times() {
    let limit = short_window(&[(0, 0.0), (30, 3.0)]);
    let zone = Fixed(0);
    // A window that began at 17:00 UTC, as a clock of 12 hours and of 24 shows its hours.
    let began = 17 * 3_600_000;
    let mut limit = limit;
    limit.resets_at = Some(UtcMs(began + 300 * 60_000));
    for (hour12, expected) in [
        (true, ["6p", "7p", "8p", "9p"]),
        (false, ["18", "19", "20", "21"]),
    ] {
        let time = Time {
            now: UtcMs(began),
            zone: &zone,
            hour12,
        };
        let chart = screen::chart(&limit, &time);
        let labels: Vec<&str> = chart.labels.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(labels, expected);
    }
}

#[test]
fn the_header_says_the_turns_and_the_dates_and_now_says_the_rate() {
    let usage: Usage = read("crates/pacer/tests/screens/usage-of-accounts-today.json");
    let totals = screen::totals(&usage);
    let time = at(then());
    let first = totals.first().expect("an account").1.clone();
    // 4 requests on one day.
    assert_eq!(screen::totals_line(&first, &time), "4 turns · Oct 15");
    let many = screen::TotalsKnown {
        turns: 24_565,
        first_at: answers::moment(Some("2026-06-10T15:00:00Z")),
        last_at: answers::moment(Some("2026-09-18T15:00:00Z")),
    };
    assert_eq!(
        screen::totals_line(&many, &time),
        "24,565 turns · Jun 10 – Sep 18"
    );

    let sessions: answers::Sessions = answers::read(
        r#"{ "sessions": [ { "sessionId": "s1", "model": "claude-fable-5", "project": "storefront",
            "lastActiveAt": "2026-10-15T19:58:00Z" } ] }"#,
    )
    .expect("sessions");
    let session_use: Usage = answers::read(
        r#"{ "rows": [ { "costUSD": 39.04, "firstAt": "2026-10-15T18:04:00Z",
            "lastAt": "2026-10-15T19:58:00Z" } ] }"#,
    )
    .expect("use");
    let hours: Usage = answers::read(
        r#"{ "rows": [ { "costUSD": 34.84, "requests": 60, "input": 1000, "output": 2000,
            "cacheRead": 66000000 } ] }"#,
    )
    .expect("hours");
    let known = screen::now(&hours, &sessions, Some(&session_use), &time);
    let view = screen::now_view(&known, &time);
    assert_eq!(view.rate, "$34.8");
    // 18:04 to 19:58 is 114 minutes, 1.9 hours.
    assert_eq!(view.line, "storefront · 1.9 hr session · $39.0");
    assert!(view.live);
    // Twenty minutes on, it is no longer running: the line is the hour's, and the chip an age.
    let later = at(UtcMs(then().0 + 20 * 60_000));
    let view = screen::now_view(&known, &later);
    assert!(!view.live);
    assert_eq!(view.last_sample, "last sample 22m ago");
    assert_eq!(view.line, "66.0M tokens · 60 samples this hour");
    // Nothing spent: nothing is running.
    let quiet = screen::now(&Usage::default(), &sessions, None, &later);
    let view = screen::now_view(&quiet, &later);
    assert_eq!(
        view.quiet,
        Some((
            "Nothing running.".to_owned(),
            "Last activity 22m ago — Fable 5.".to_owned()
        ))
    );
}

#[test]
fn a_silence_that_hid_nothing_is_no_break_and_a_lone_reading_is_a_point() {
    let mut known = known();
    let limit = &mut known.accounts[0].limits[1];
    let start = limit.starts_at().expect("a start").0;
    let hour = 3600 * 1000;
    limit.read_at = None;
    // Two hours of silence with the level where it was (under 2 points): one line.
    limit.line = vec![
        (UtcMs(start + hour), 10.0),
        (UtcMs(start + 3 * hour), 11.0),
        (UtcMs(start + 3 * hour + 60_000), 11.5),
    ];
    let chart = screen::chart(limit, &at(then()));
    assert_eq!(chart.runs.len(), 1);
    assert!(chart.lone.is_empty());
    // A reading between two gaps, each across which the level moved.
    limit.line = vec![
        (UtcMs(start + hour), 10.0),
        (UtcMs(start + hour + 60_000), 10.5),
        (UtcMs(start + 5 * hour), 30.0),
        (UtcMs(start + 9 * hour), 50.0),
        (UtcMs(start + 9 * hour + 60_000), 51.0),
    ];
    let chart = screen::chart(limit, &at(then()));
    assert_eq!(chart.runs.len(), 2);
    assert_eq!(chart.lone.len(), 1);
}

#[test]
fn the_rate_asks_for_the_last_sixty_minutes() {
    let time = at(UtcMs(1_000_000 * 60_000 + 25_000));
    assert_eq!(
        screen::hours_path(&time),
        format!(
            "/v1/usage?from={}",
            pacer_api::Moment(UtcMs((1_000_000 - 60) * 60_000))
        )
    );
    assert_eq!(screen::next_minute(&time).0, 1_000_001 * 60_000);
}

/// A zone that is an hour further east from `from` on.
struct Changes {
    from: i64,
}

impl pacer_window::words::Local for Changes {
    fn minutes_east(&self, at: UtcMs) -> i64 {
        if at.0 >= self.from { 60 } else { 0 }
    }
}

#[test]
fn the_days_of_a_week_with_a_clock_change_have_their_own_midnights() {
    let mut known = known();
    let limit = &mut known.accounts[0].limits[1];
    limit.line = Vec::new();
    let starts = limit.starts_at().expect("a start").0;
    let day = 24 * 3_600_000;
    // The clock goes forward two days and a bit into the week.
    let zone = Changes {
        from: starts + 2 * day + 3_600_000,
    };
    let time = Time {
        now: UtcMs(starts + day),
        zone: &zone,
        hour12: true,
    };
    let chart = screen::chart(limit, &time);
    let length = limit.length_ms.expect("a length") as f64;
    // Every line is at a local midnight: before the change at a UTC midnight, after it an hour
    // earlier than that.
    for share in &chart.grid {
        let at = starts + (f64::from(*share) * length).round() as i64;
        let local = at + if at >= zone.from { 3_600_000 } else { 0 };
        assert!(
            (local.rem_euclid(day)).abs() < 2000 || (day - local.rem_euclid(day)) < 2000,
            "{share} is at {local} local"
        );
    }
    assert!(chart.grid.len() >= 5);
}

const MINUTE: i64 = 60_000;
const WEEK: i64 = 7 * 24 * 60 * MINUTE;

/// A week's limit that began two days before the recorded answers, as last read at `read`.
fn week(read: Option<(UtcMs, f64)>) -> LimitKnown {
    LimitKnown {
        identity: "seven_day".to_owned(),
        label: "7-day".to_owned(),
        used: read.map(|(_, used)| used),
        read_at: read.map(|(at, _)| at),
        resets_at: Some(UtcMs(then().0 + 5 * WEEK / 7)),
        length_ms: Some(WEEK),
        ..LimitKnown::default()
    }
}

#[test]
fn a_chart_that_grows_by_what_came_since_is_the_one_asked_whole() {
    let starts = week(None).starts_at().expect("a window");
    // A day of readings a minute apart, as sessions tell them: rising, and back to nothing in
    // the middle, as when Anthropic resets a limit early.
    let raw: Vec<(UtcMs, f64)> = (0..1440)
        .map(|nth| (UtcMs(starts.0 + nth * MINUTE), (nth % 700) as f64 * 0.05))
        .collect();
    // What the daemon answers once `heard` of them are stored, asked from `from`.
    let answer = |from: UtcMs, heard: usize| Readings {
        readings: (raw[..heard].iter().filter(|(at, _)| *at >= from))
            .map(|(at, used)| Reading {
                window: "seven_day".to_owned(),
                at: pacer_api::Moment(*at).to_string(),
                used_percent: Some(*used),
            })
            .collect(),
    };
    let whole = |heard: usize| {
        let mut limits = [week(Some(raw[heard - 1]))];
        limits[0].line = screen::line(&answer(starts, heard), &limits[0]);
        screen::thin(&mut limits);
        limits
    };

    // Whole after the first hour, and from then on what came since, every seven minutes.
    let mut known = whole(60);
    let mut longest = 0;
    for heard in (67..raw.len()).step_by(7).chain([raw.len()]) {
        let mut now = [week(Some(raw[heard - 1]))];
        let Since::From(from) = screen::readings_since(&known, &now) else {
            panic!("a limit that was read again is asked whole, or not at all");
        };
        // Two minutes back from the last that was heard, for one that is told late.
        let last = known[0].line.last().expect("a line").0;
        assert_eq!(from.0, last.0 - 2 * MINUTE);
        let answer = answer(from, heard);
        longest = longest.max(answer.readings.len());
        now[0].line = screen::line_grown(&known, &now[0], from, &answer);
        screen::thin(&mut now);
        known = now;
    }
    assert!(longest <= 10, "an answer of {longest} readings");
    assert_eq!(known[0].line, whole(raw.len())[0].line);
    // Thinned as the daemon thins a whole answer: the ends of each 25 minutes, and the fall.
    let dots = known[0].line.len();
    assert!(
        dots > 100 && dots < raw.len() / 10,
        "{dots} of {}",
        raw.len()
    );
    assert!(known[0].line.contains(&raw[699]) && known[0].line.contains(&raw[700]));
}

#[test]
fn a_chart_is_asked_whole_when_there_is_nothing_to_go_on_from() {
    let read = (UtcMs(then().0 - 10 * MINUTE), 40.0);
    let mut before = [week(Some(read))];
    before[0].line = vec![(UtcMs(read.0.0 - MINUTE), 39.0), read];

    // Told of a change that read no limit of this account again: nothing is asked.
    assert_eq!(screen::readings_since(&before, &before), Since::Nothing);
    // The reset is said anew with each reading, some seconds off: the same cycle.
    let mut again = [week(Some((then(), 41.0)))];
    again[0].resets_at = again[0].resets_at.map(|at| UtcMs(at.0 + 7_000));
    assert!(matches!(
        screen::readings_since(&before, &again),
        Since::From(_)
    ));
    // The next cycle has its own line.
    let mut next = [week(Some((then(), 1.0)))];
    next[0].resets_at = next[0].resets_at.map(|at| UtcMs(at.0 + WEEK));
    assert_eq!(screen::readings_since(&before, &next), Since::Whole);
    // So has a limit that was not there.
    let mut two = [week(Some((then(), 41.0))), week(Some((then(), 3.0)))];
    two[1].identity = "five_hour".to_owned();
    assert_eq!(screen::readings_since(&before, &two), Since::Whole);
    // And one of which no reading was heard yet.
    before[0].line.clear();
    let again = [week(Some((then(), 41.0)))];
    assert_eq!(screen::readings_since(&before, &again), Since::Whole);
}
