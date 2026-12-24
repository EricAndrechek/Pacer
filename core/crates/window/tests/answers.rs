// SPDX-License-Identifier: MIT
//! What the window and the tray draw of answers the daemon gave, as recorded for the engine's own
//! tests (`crates/pacer/tests/screens`, `testdata/api`): the rows, the percentages, the colours
//! and the countdowns, at the moment they were recorded.

use pacer_domain::UtcMs;
use pacer_window::answers::{
    self, Accounts, AllLimits, Compared, Daily, Readings, Settings, Usage,
};
use pacer_window::band::Band;
use pacer_window::screen::{self, Engine, Known, Tint};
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
    let path = screen::readings_path("bbbbbbbb-2222-4222-8222-0000000000b2", limit)
        .expect("a window with a reset");
    assert!(path.starts_with("/v1/limits/readings?from=2026-10-13T10:00:00Z&account=bbbbbbbb-"));
    assert!(path.ends_with("&stretch=2016"), "{path}");
    let chart = screen::chart(limit, &at(then()));
    // All under 50%, so green, and in one piece: no reading is far from the one before.
    assert_eq!(chart.runs.len(), 1);
    assert_eq!(chart.runs[0].1, Band::Green);
    assert!(chart.runs[0].0.starts_with("M "));
    assert_eq!(chart.runs[0].0.matches(" L ").count(), 3);
    let (x, y, band) = chart.dot.expect("a dot at the latest");
    assert!(
        (0.0..1.0).contains(&x) && (0.9..1.0).contains(&y),
        "{x} {y}"
    );
    assert_eq!(band, Band::Green);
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
        (UtcMs(start + 2 * hour), 20.0),
        // A day and a half later: more than an eighth of the week.
        (UtcMs(start + 40 * hour), 30.0),
        (UtcMs(start + 41 * hour), 60.0),
    ];
    limit.read_at = None;
    let chart = screen::chart(limit, &at(then()));
    let bands: Vec<Band> = chart.runs.iter().map(|(_, band)| *band).collect();
    // The stretch that rises to 60% has the colour of 60%, as the dot at its end does.
    assert_eq!(bands, [Band::Green, Band::Yellow]);
    assert_eq!(chart.dot.map(|(_, _, band)| band), Some(Band::Yellow));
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
