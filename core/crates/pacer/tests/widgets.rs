//! The file that the widgets of the Mac app are drawn from. `screens/widgets.json` is all of
//! one, of the history that the app's own code answered from. One that is meant to be another
//! is written down by a run with `PACER_RECORD=1`.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::cast_possible_truncation
)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Lines, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::history::{history, ms, names, stored, testdata};
use common::{Daemon, Home, OPUS, PACER, line, wait_for};
use pacer_api::{Moment, write};
use pacer_daemon::answers::Answers;
use pacer_daemon::{Keep, LimitsOnline};
use pacer_domain::{Switcher, UtcMs, Zone};
use serde_json::Value;

/// What is drawn of the history at its end, after this was asked at other times before.
fn drawn_after(times: &[&str]) -> Value {
    let (history, home) = (history(), Home::new());
    let store = stored(&history, &home);
    let keep = Keep::default();
    let mut text = Vec::new();
    for time in times.iter().chain([&&*history.now]) {
        let answers = Answers {
            store: &store,
            names: &names(),
            keep: &keep,
            lag: None,
            online: &LimitsOnline::default(),
            said_again: &[],
            version: "0",
            switcher: &Switcher::default,
            logins: None,
            zone: &Zone::utc(),
            now: ms(time),
        };
        text.clear();
        write(&answers.widgets().unwrap(), &mut text).unwrap();
    }
    serde_json::from_slice(&text).unwrap()
}

/// Laid out to be read. The store is another one each time, and with it what stands for a
/// folder in it.
fn text(drawn: &Value) -> String {
    let mut text = serde_json::to_string_pretty(drawn).unwrap() + "\n";
    for project in drawn["projects"].as_array().unwrap() {
        let [id, name] = ["id", "name"].map(|field| project[field].as_str().unwrap());
        text = text.replace(id, &format!("id-of-{name}"));
    }
    text
}

#[test]
fn all_that_a_widget_draws_is_in_it() {
    let text = text(&drawn_after(&[]));
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/screens/widgets.json");
    if std::env::var_os("PACER_RECORD").is_some() {
        fs::write(&file, &text).unwrap();
    }
    assert_eq!(text, fs::read_to_string(&file).unwrap());
    assert!(!text.contains("/work"), "a path: {text}");
}

/// Most of it is kept from one time to the next, and only what is new is read.
#[test]
fn it_is_the_same_whenever_it_was_made_before() {
    let once = text(&drawn_after(&[]));
    let times = [
        "2026-10-14T21:30:00Z", // another day
        "2026-10-15T16:20:00Z",
        "2026-10-15T19:41:00Z",
        "2026-10-15T19:56:00Z",
    ];
    for first in 0..times.len() {
        assert_eq!(text(&drawn_after(&times[first..])), once);
    }
}

/// Of the week in the history: 40%, 41% the next day, and 44% hours later.
#[test]
fn a_line_breaks_only_where_a_rise_was_missed() {
    let drawn = drawn_after(&[]);
    let week = &drawn["accounts"][0]["windows"][1];
    let points = week["points"].as_array().unwrap().iter();
    let gaps: Vec<bool> = points.map(|point| point["afterGap"] == true).collect();
    assert_eq!(gaps, [false, false, true]);
}

/// The accounts, with what nobody is known for, are everything.
#[test]
fn it_adds_up_to_what_the_app_says() {
    let mut sums: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    for account in drawn_after(&[])["accounts"].as_array().unwrap() {
        for day in account["days"].as_array().unwrap() {
            let of = |field: &str| -> f64 {
                let all = day[field].as_object().unwrap().values();
                all.map(|cost| cost.as_f64().unwrap()).sum()
            };
            let cost = day["costUSD"].as_f64().unwrap();
            assert!((of("models") - cost).abs() < 1e-9, "{day}");
            assert!((of("projects") - cost).abs() < 1e-9, "{day}");
            let date = day["date"].as_str().unwrap().to_owned();
            let sum = sums.entry(date).or_default();
            sum.0 += cost;
            sum.1 += day["totalTokens"].as_f64().unwrap();
        }
    }
    let app: Value = serde_json::from_str(&testdata("api/usage-daily.json")).unwrap();
    let mut apps: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    let first = app["rows"][0]["date"].as_str().unwrap();
    for row in app["rows"].as_array().unwrap() {
        let sum = apps.entry(row["date"].as_str().unwrap().to_owned());
        let sum = sum.or_default();
        sum.0 += row["costUSD"].as_f64().unwrap_or(0.0);
        for kind in [
            "input",
            "output",
            "cacheRead",
            "cacheCreation5m",
            "cacheCreation1h",
        ] {
            sum.1 += row[kind].as_f64().unwrap();
        }
    }
    // The app's answer is of 30 days, and this of 90.
    sums.retain(|date, _| date.as_str() >= first);
    assert!(apps.len() > 3);
    assert_eq!(
        sums.keys().collect::<Vec<_>>(),
        apps.keys().collect::<Vec<_>>()
    );
    for (date, (cost, tokens)) in &sums {
        let (apps_cost, apps_tokens) = apps[date];
        assert!(
            (cost - apps_cost).abs() < 1e-9,
            "{date}: {cost}, the app {apps_cost}"
        );
        assert!((tokens - apps_tokens).abs() < 0.5, "{date}: {tokens}");
    }
}

fn start(home: &Home, file: &Path) -> Daemon {
    let options = format!("daemon --widget-file {}", file.display());
    let mut command = home.command_of(Path::new(PACER), &options);
    command.env("PACER_TEST_WIDGETS_EVERY_MS", "20");
    let daemon = Daemon::started(command, home);
    daemon.wait_until_up_to_date();
    daemon
}

struct Told(Lines<BufReader<UnixStream>>);

impl Told {
    fn by(daemon: &Daemon) -> Self {
        let mut line = UnixStream::connect(&daemon.socket).unwrap();
        line.write_all(b"GET /v1/changes HTTP/1.1\r\n\r\n").unwrap();
        Self(BufReader::new(line).lines())
    }

    /// Waits for the next word of the file.
    fn of_widgets(&mut self) {
        let mut lines = self.0.by_ref().map(Result::unwrap);
        assert!(lines.any(|line| line.starts_with("data: ") && line.contains("\"widgets\"")));
    }
}

#[test]
fn the_file_is_there_when_asked_for_and_changes_when_something_in_it_does() {
    let home = Home::new();
    // Not longer ago than what is drawn.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let ago = |ms| {
        let moment = Moment(UtcMs(now.as_millis() as i64 - ms)).to_string();
        moment.trim_end_matches('Z').to_owned()
    };
    let (first, second) = (&ago(60_000), &ago(30_000));
    home.transcript("acme/s1.jsonl", &[line(first, "1", OPUS, "/work/acme")]);
    let file: PathBuf = home.path("group/widgets.json");
    let tokens = || -> Option<u64> {
        let file: Value = serde_json::from_slice(&fs::read(&file).ok()?).unwrap();
        file["accounts"][0]["session"]["totalTokens"].as_u64()
    };

    // Not without its folder, which is for whoever shares it to make. That is said once.
    let mut daemon = start(&home, &file);
    home.transcript("acme/s1.jsonl", &[line(second, "2", OPUS, "/work/acme")]);
    wait_for("the second line", || home.requests() == 2);
    assert!(!file.exists());
    daemon.signal("-TERM");
    let _ = daemon.process.wait();
    let log = daemon.log();
    let said = log.matches("The widgets' file cannot be written: ").count();
    assert_eq!(said, 1, "{log}");

    fs::create_dir(home.path("group")).unwrap();
    let daemon = start(&home, &file);
    let mut told = Told::by(&daemon);
    told.of_widgets();
    let once = tokens().unwrap();
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with(r#"{"version":1,"#), "{text}");
    assert!(
        text.contains(r#""name":"acme""#) && !text.contains("/work"),
        "{text}"
    );

    home.transcript("acme/s1.jsonl", &[line(second, "3", OPUS, "/work/acme")]);
    told.of_widgets();
    assert_eq!(tokens(), Some(once / 2 * 3));

    // Nothing in it is different for this one, so it stays the same file. Whoever comes is
    // told of it all the same: they may not have seen it yet.
    let number = || fs::metadata(&file).unwrap().ino();
    let was = number();
    drop(daemon);
    let daemon = start(&home, &file);
    Told::by(&daemon).of_widgets();
    assert_eq!(number(), was);
    let names = fs::read_dir(home.path("group")).unwrap();
    assert_eq!(names.count(), 1);
}

/// Nothing new was used, but the widgets would go on showing two.
#[test]
fn two_projects_that_somebody_joins_are_one_in_it() {
    let home = Home::new();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let ago = Moment(UtcMs(now.as_millis() as i64 - 60_000)).to_string();
    let ago = ago.trim_end_matches('Z');
    home.transcript("acme/s1.jsonl", &[line(ago, "1", OPUS, "/work/acme")]);
    home.transcript("old/s2.jsonl", &[line(ago, "2", OPUS, "/work/old-acme")]);
    fs::create_dir(home.path("group")).unwrap();
    let file = home.path("group/widgets.json");
    let projects = || -> Vec<String> {
        let file: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let all = file["projects"].as_array().unwrap().iter();
        all.map(|it| it["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // As the app's service names it. No shell reads that.
    let daemon = start(&home, Path::new("~/group/widgets.json"));
    let mut told = Told::by(&daemon);
    told.of_widgets();
    wait_for("both projects", || projects() == ["acme", "old-acme"]);

    let joined = home.command("projects join old-acme /work/acme").output();
    assert!(joined.unwrap().status.success());
    wait_for("one of them", || projects() == ["acme"]);
}

/// A reading that says what the last one said, or a part of a percent more, has no widget look
/// different: the file stays as it is, and nobody is told to draw. Until 2026-12-24 it was
/// written for each of them, when a limit was read being in it.
#[test]
fn what_no_widget_shows_differently_is_not_written_again() {
    let home = Home::new();
    let inbox = home.data().join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    fs::create_dir(home.path("group")).unwrap();
    home.transcript("acme/s1.jsonl", &[]);
    let file = home.path("group/widgets.json");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let now = now.as_millis() as i64;
    let said = |ago_ms: i64, share: &str| {
        let at = now - ago_ms;
        let reading = serde_json::json!({
            "v": 1, "at": at, "session": "s1", "client": "2.1.330",
            "account": "0a1b2c3d-0000-4000-8000-000000000001", "model": OPUS, "status": 200,
            "limits": {
                "unified-5h-utilization": share,
                // To the minute, as a widget has it: all three readings below are of one 120th
                // of the window, from a minute and a half before the last whole minute.
                "unified-5h-reset": ((now / 60_000 + 61) * 60).to_string(),
                "unified-5h-status": "allowed",
            },
        });
        fs::write(
            inbox.join(format!("plugin-s1-{at}.json")),
            reading.to_string(),
        )
        .unwrap();
    };
    let taken_in = || {
        wait_for("an empty inbox", || {
            let left = fs::read_dir(&inbox).unwrap().flatten();
            left.filter(|it| it.path().is_file()).count() == 0
        });
    };
    let window = || -> Option<Value> {
        let file: Value = serde_json::from_slice(&fs::read(&file).ok()?).ok()?;
        Some(file["accounts"][0]["windows"][0].clone())
    };
    let percent = || window().and_then(|window| window["usedPercent"].as_f64());

    said(30_000, "0.25");
    let daemon = start(&home, &file);
    wait_for("the first reading", || percent() == Some(25.0));
    let number = || fs::metadata(&file).unwrap().ino();
    // What the start still has to say is written by now or soon: the writer looks every 20 ms,
    // and the file with the first reading in it may be followed by one with what the read-in
    // finished after it. Not that, but a reading that changes nothing, is what is tested.
    let (began, mut settled) = (Instant::now(), (number(), Instant::now()));
    while settled.1.elapsed() < Duration::from_millis(400) {
        assert!(
            began.elapsed() < Duration::from_secs(30),
            "the file is never at rest"
        );
        std::thread::sleep(Duration::from_millis(20));
        if number() != settled.0 {
            settled = (number(), Instant::now());
        }
    }
    let (was, read) = (number(), window().unwrap()["sampledAt"].clone());

    said(20_000, "0.25");
    said(10_000, "0.253");
    taken_in();
    let limits = || daemon.get("/v1/limits");
    wait_for("the daemon to know it", || limits().contains("25.3"));
    // Many times what the file is kept by here.
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(number(), was);
    assert_eq!(window().unwrap()["sampledAt"], read);

    said(5_000, "0.31");
    wait_for("the reading that shows", || percent() == Some(31.0));
    assert_ne!(number(), was);
    assert_ne!(window().unwrap()["sampledAt"], read);
}
