//! What the real program tells its makers, with two servers in their place that write down
//! every byte. Nothing here can reach the real ones: a build for tests has no address of
//! theirs, and all else goes through a proxy that does not exist.

#![cfg(all(unix, feature = "online"))]
// These start the program and wait, and a helper that fails is a failed test.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use common::limits::{HOUR, MINUTE, World};
use common::makers::{Daemon, Makers};
use common::{Home, OPUS, line, wait_for};
use pacer_online::testing::Reply;
use serde_json::{Value, json};

/// In every place where something of a person's can be.
const MARKER: &str = "ACMEMARKER";

/// A day ago, as a transcript has it.
fn yesterday() -> String {
    let now = std::time::SystemTime::now();
    let now = now.duration_since(std::time::UNIX_EPOCH).unwrap();
    let day = pacer_domain::Day(i64::try_from(now.as_secs()).unwrap() / 86_400 - 1);
    format!("{day}T12:00:00.000")
}

/// Claude Code was used by somebody who has a marker in everything they have.
fn somebody(home: &Home) {
    let folder = home.path(&format!("{MARKER}-work/{MARKER}-project"));
    fs::create_dir_all(&folder).unwrap();
    home.git(&folder, "init -q");
    let remote = format!("https://{MARKER}.example/{MARKER}/{MARKER}.git");
    home.git(&folder, &format!("remote add origin {remote}"));
    home.git(&folder, &format!("config user.email {MARKER}@acme.example"));
    let cwd = folder.to_str().unwrap();
    let day = yesterday();
    let mut lines = vec![
        line(&day, "1", OPUS, cwd),
        line(&day, "2", &format!("{MARKER}-model"), cwd),
        json!({ "type": "user", "timestamp": format!("{day}Z"), "sessionId": "s1", "cwd": cwd,
            "message": { "role": "user", "content": format!("a prompt with {MARKER}") } })
        .to_string(),
        json!({ "type": "custom-title", "sessionId": "s1", "customTitle": format!("{MARKER} name") })
            .to_string(),
        json!({ "type": "assistant", "timestamp": format!("{day}Z"), "sessionId": "s1",
            "isApiErrorMessage": true, "error": format!("{MARKER} failed"),
            "message": { "model": "<synthetic>", "content": [{ "type": "text", "text": MARKER }] } })
        .to_string(),
        // A number of a kind that nobody knows yet, one whose name is no name, and one
        // that is of no tokens.
        line(&day, "3", OPUS, cwd).replace(
            "\"input_tokens\":10",
            &format!("\"input_tokens\":10,\"novel_tokens\":5,\"{MARKER} tokens\":5,\"queue_ms\":7"),
        ),
        format!("{{\"type\":\"assistant\",\"{MARKER}\":"),
    ];
    lines.push(String::new());
    home.transcript(&format!("-{MARKER}-project/s1.jsonl"), &lines);
    let account = json!({ "oauthAccount": { "accountUuid": format!("{MARKER}-account"),
        "emailAddress": format!("{MARKER}@acme.example"),
        "organizationName": format!("{MARKER} Inc"), "displayName": MARKER } });
    fs::write(home.path(".claude.json"), account.to_string()).unwrap();
    let settings = json!({ "env": { "SECRET": MARKER } }).to_string();
    fs::write(home.path(".claude/settings.json"), settings).unwrap();
}

fn mine(command: &mut Command) {
    command
        .env("USER", format!("{MARKER}-user"))
        .env("LOGNAME", format!("{MARKER}-user"))
        .env("HOSTNAME", format!("{MARKER}-host"))
        .env("ANTHROPIC_API_KEY", format!("sk-ant-{MARKER}"));
}

#[test]
fn what_somebody_says_is_sent_unless_it_is_to_stay() {
    let (home, makers) = (Home::new(), Makers::new());
    let say = |words: &str, variable: Option<(&str, &str)>| {
        let mut command = makers.command(&home, &format!("feedback {words}"));
        command.envs(variable);
        let done = command.output().unwrap();
        assert!(done.status.success());
        String::from_utf8(done.stdout).unwrap()
    };
    // No daemon ever ran here, so nobody would send it.
    let said = say("too early", None);
    assert!(said.contains("nothing was sent anywhere"), "{said}");
    let daemon = Daemon::answering(makers.command(&home, "daemon"));
    for (words, variable) in [
        ("--local stays here", None),
        ("stays too", Some(("PACER_FEEDBACK", "local"))),
        ("and this", Some(("PACER_TELEMETRY", "off"))),
    ] {
        let said = say(words, variable);
        assert!(
            said.contains("nothing was sent anywhere"),
            "{words}: {said}"
        );
        assert!(said.contains("https://github.com/"), "{words}: {said}");
    }
    let there = home.path("acme").display().to_string();
    let said = say(&format!("gate in {there} said GO at 97%"), None);
    assert!(said.contains("sends the text to its makers"), "{said}");
    let feedback = || {
        let mut events = makers.events();
        events.retain(|event| event["contexts"]["feedback"].is_object());
        events
    };
    wait_for("what somebody said", || !feedback().is_empty());
    makers.run(&home, "telemetry crashes off");
    let said = say("after a no", None);
    assert!(said.contains("nothing was sent anywhere"), "{said}");
    drop(daemon);
    let events = feedback();
    assert_eq!(events.len(), 1, "{events:?}");
    let message = &events[0]["contexts"]["feedback"]["message"];
    assert_eq!(message, "gate in ~/acme said GO at 97%");
    // All of it is kept here, as it was said.
    let kept = fs::read_to_string(home.path(".claude/pace/feedback.jsonl")).unwrap();
    assert_eq!(kept.lines().count(), 6);
    assert!(kept.contains(&there));
}

#[test]
fn nothing_of_a_persons_is_in_any_byte() {
    let (home, makers) = (Home::new(), Makers::new());
    somebody(&home);
    // Crashes of a command and of the daemon, so that there are some.
    let mut daemon = makers.command(&home, "daemon");
    mine(&mut daemon);
    let daemon = Daemon::answering(daemon);
    wait_for("the first day", || !makers.days().is_empty());
    for words in [
        "usage all --by project,session".to_owned(),
        format!("usage --project {MARKER}"),
        format!("usage {MARKER}"),
        format!("{MARKER} {MARKER}"),
        format!("gate --model {MARKER}"),
        "status".to_owned(),
        "report".to_owned(),
        "json".to_owned(),
        "accounts".to_owned(),
        "doctor".to_owned(),
        "telemetry".to_owned(),
        "sessions".to_owned(),
        "mode".to_owned(),
        format!("feedback --local {MARKER}"),
    ] {
        let mut command = makers.command(&home, &words);
        mine(&mut command);
        command.output().unwrap();
    }
    let mut command = makers.command(&home, &format!("usage --project {MARKER}"));
    mine(&mut command);
    command.env("PACER_TEST_PANIC", "command").output().unwrap();
    wait_for("the crash", || makers.crashes().len() == 1);
    wait_for("a problem", || {
        let text = makers.all();
        text.contains("usage.novel_tokens")
    });
    let events = makers.events();
    let mut uncounted = events
        .iter()
        .filter(|event| event["logentry"]["formatted"] == "Something that was used is not counted");
    let uncounted = uncounted.next().unwrap();
    assert_eq!(uncounted["extra"]["names"], json!(["usage.novel_tokens"]));
    assert_eq!(uncounted["tags"]["client"], "2.1.330");
    drop(daemon);
    let all = makers.all();
    let secrets = [
        MARKER.to_owned(),
        MARKER.to_lowercase(),
        "acme.example".to_owned(),
        home.path("").display().to_string(),
        "pacer-cli-".to_owned(),
    ];
    for file in ["store.sqlite", "reports/state.json"] {
        assert!(home.data().join(file).exists(), "{file}");
    }
    let about = home.json("usage all");
    assert_eq!(about["total"]["requests"], 3);
    for secret in secrets {
        assert!(!all.contains(&secret), "{secret} in {all}");
    }
    // And of whoever runs this test. `art` is in `start` too, so only as a word.
    for name in ["hostname", "whoami"] {
        let said = Command::new(name).output().unwrap().stdout;
        let said = String::from_utf8(said).unwrap().trim().to_owned();
        let is_word = |(at, _): (usize, &str)| {
            let (before, after) = (&all[..at], &all[at + said.len()..]);
            !before.ends_with(char::is_alphanumeric) && !after.starts_with(char::is_alphanumeric)
        };
        assert!(said.len() > 2);
        assert!(!all.match_indices(&*said).any(is_word), "{name} in {all}");
    }
    // And it was about this person, or there would be nothing to hide.
    let day = &makers.days()[0]["batch"];
    assert_eq!(day[0]["properties"]["requests"], 3);
    assert_eq!(day[0]["properties"]["sessions"], 1);
    assert_eq!(day[0]["properties"]["projects"], 1);
    assert!(all.contains("\"model\":\"claude-opus-4-5\""), "{all}");
    assert!(all.contains("\"model\":\"other\""), "{all}");
}

#[test]
fn the_names_of_what_is_sent_are_these_and_no_others() {
    let (home, makers) = (Home::new(), Makers::new());
    somebody(&home);
    let daemon = Daemon::answering(makers.command(&home, "daemon"));
    wait_for("the first day", || !makers.days().is_empty());
    drop(daemon);
    let day = &makers.days()[0];
    let names =
        |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(names(day), ["api_key", "batch"]);
    assert_eq!(
        names(&day["batch"][0]),
        ["event", "properties", "timestamp", "uuid"]
    );
    // Whoever adds one here adds it to `docs/telemetry-plan.md` too.
    let expected = "$geoip_disable $ip $lib $lib_version $os $process_person_profile accounts \
                    commands cost_usd crashes daemon_starts day distinct_id distribution \
                    distribution_version installed kind libc memory_mb memory_most_mb models parts \
                    pauses plans processor projects requests requests_without_price sessions \
                    sources store_mb times_ms tokens_cache_read tokens_cache_write_1h \
                    tokens_cache_write_5m tokens_input tokens_input_mixed tokens_output \
                    tokens_thinking unpriced_models version";
    let expected: Vec<_> = expected.split_whitespace().collect();
    let mut found = names(&day["batch"][0]["properties"]);
    // Not every system says it.
    found.push("distribution_version".to_owned());
    found.sort();
    found.dedup();
    assert_eq!(found, expected);
}

#[test]
fn what_is_shown_is_what_is_sent() {
    let (home, makers) = (Home::new(), Makers::new());
    somebody(&home);
    home.text("usage all"); // makes the store
    let shown = makers.run(&home, "telemetry show");
    assert!(shown.contains("No crash waits to be sent."), "{shown}");
    let (_, shown) = shown.split_once("How Pacer is used.").unwrap();
    let (_, shown) = shown.split_once("/batch/\n").unwrap();
    let mut shown: Value = serde_json::from_str(shown).unwrap();
    let daemon = Daemon::answering(makers.command(&home, "daemon"));
    wait_for("the first day", || !makers.days().is_empty());
    drop(daemon);
    let mut sent = makers.days().remove(0);
    for batch in [&mut shown, &mut sent] {
        for event in batch["batch"].as_array_mut().unwrap() {
            for by_chance in ["uuid", "timestamp"] {
                assert!(event[by_chance].is_string());
                event[by_chance] = Value::Null;
            }
            let properties = event["properties"].as_object_mut().unwrap();
            // Those of this daemon's own life.
            for name in [
                "distinct_id",
                "memory_mb",
                "memory_most_mb",
                "daemon_starts",
                "times_ms",
                "store_mb",
                "commands",
            ] {
                properties.remove(name);
            }
        }
    }
    assert_eq!(shown, sent);
}

#[test]
fn each_switch_stops_its_own() {
    for (off, events, days) in [("crashes", 0, 1), ("usage", 1, 0)] {
        let (home, makers) = (Home::new(), Makers::new());
        let said = makers.run(&home, &format!("telemetry {off} off"));
        assert!(said.contains(": off."), "{said}");
        let daemon = Daemon::answering(makers.command(&home, "daemon"));
        let mut crashing = makers.command(&home, "usage");
        crashing
            .env("PACER_TEST_PANIC", "command")
            .output()
            .unwrap();
        wait_for("what is on", || makers.count() > 0);
        thread::sleep(Duration::from_millis(400));
        drop(daemon);
        let found = (makers.crashes().len(), makers.days().len());
        assert_eq!(found, (events, days), "{off}");
    }
}

/// No connection at all, whoever would make one: the servers see none, and the proxy for
/// everything else does not either.
#[test]
fn turned_off_there_is_no_connection() {
    let off: [(&str, &str); 4] = [
        ("PACER_TELEMETRY", "off"),
        ("DO_NOT_TRACK", "1"),
        ("switches", ""),
        ("no address", ""),
    ];
    for (name, value) in off {
        let (home, makers) = (Home::new(), Makers::new());
        somebody(&home);
        home.text("online limits off");
        home.text("online prices off");
        if name == "switches" {
            makers.run(&home, "telemetry crashes off");
            makers.run(&home, "telemetry usage off");
        }
        let connections = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        connections.set_nonblocking(true).unwrap();
        let proxy = format!("http://{}", connections.local_addr().unwrap());
        let command = |words: &str| {
            let mut command = match name {
                "no address" => home.command(words),
                _ => makers.command(&home, words),
            };
            // Now these are all that could be reached.
            command.env("ALL_PROXY", &proxy).env_remove("NO_PROXY");
            command.env(name.replace(' ', "_"), value);
            command
        };
        let daemon = Daemon::answering(command("daemon"));
        let mut crashing = command("usage");
        crashing
            .env("PACER_TEST_PANIC", "command")
            .output()
            .unwrap();
        command("usage").output().unwrap();
        thread::sleep(Duration::from_millis(700));
        drop(daemon);
        assert_eq!(makers.count(), 0, "{name}");
        assert!(connections.accept().is_err(), "{name}");
        // And nothing is kept for later.
        let noted = home.data().join("reports/noted.jsonl");
        assert!(!noted.exists(), "{name}");
    }
}

/// The service does not know what another shell has, so it goes on.
#[test]
fn what_is_said_is_what_the_service_does() {
    let (home, makers) = (Home::new(), Makers::new());
    somebody(&home);
    let said = |words: &str| {
        let mut command = makers.command(&home, words);
        let output = command.env("DO_NOT_TRACK", "1").output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let but = "DO_NOT_TRACK is set here. This command would send nothing, but the service does.\n\
               To turn it off everywhere: pacer telemetry off\n";
    {
        let _daemon = Daemon::answering(makers.command(&home, "daemon"));
        for words in ["telemetry", "telemetry show"] {
            let said = said(words);
            assert!(said.contains(but), "{said}");
            assert!(!said.contains("Nothing of this is sent"), "{said}");
        }
        wait_for("a day", || !makers.days().is_empty());
        assert!(!said("telemetry off").contains(but));
    }
    let count = makers.count();
    let _daemon = Daemon::answering(makers.command(&home, "daemon"));
    thread::sleep(Duration::from_millis(400));
    assert_eq!(makers.count(), count);

    // One that was started with the variable is not turned on by a switch.
    let home = Home::new();
    let mut command = makers.command(&home, "daemon");
    let _other = Daemon::answering({
        command.env("DO_NOT_TRACK", "1");
        command
    });
    let on = makers.run(&home, "telemetry on");
    assert!(
        on.contains("was started with DO_NOT_TRACK, so it sends nothing"),
        "{on}"
    );
}

#[test]
fn turned_off_what_waits_is_gone_at_once() {
    let home = Home::new();
    let makers = Makers::who_say(|| Reply::head("503 Service Unavailable"));
    let daemon = Daemon::answering(makers.command(&home, "daemon"));
    let mut crashing = makers.command(&home, "usage");
    crashing
        .env("PACER_TEST_PANIC", "command")
        .output()
        .unwrap();
    wait_for("both", || {
        !makers.crashes().is_empty() && !makers.days().is_empty()
    });
    drop(daemon);
    let state = || fs::read_to_string(home.data().join("reports/state.json")).unwrap();
    let who = |state: &str| serde_json::from_str::<Value>(state).unwrap()["id"].clone();
    let before = state();
    assert!(before.contains("core_daily") && before.contains("\"crash\""));
    makers.run(&home, "telemetry usage off");
    let after = state();
    assert!(
        !after.contains("core_daily") && after.contains("\"crash\""),
        "{after}"
    );
    assert!(who(&before).is_string() && who(&after).is_null());
    makers.run(&home, "telemetry crashes off");
    assert!(!state().contains("\"crash\""), "{}", state());
    let file = home.data().join("reports/state.json");
    let mode = std::os::unix::fs::PermissionsExt::mode(&fs::metadata(file).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_crash_of_a_command_says_where_and_not_with_what() {
    let (home, makers) = (Home::new(), Makers::new());
    let daemon = Daemon::answering(makers.command(&home, "daemon"));
    let mut crashing = makers.command(&home, "usage");
    let ended = crashing
        .env("PACER_TEST_PANIC", "command")
        .output()
        .unwrap();
    assert_eq!(ended.status.code(), Some(101));
    // Who typed it still sees it.
    assert!(String::from_utf8_lossy(&ended.stderr).contains("panicked at"));
    wait_for("the crash", || !makers.crashes().is_empty());
    drop(daemon);
    let crash = &makers.crashes()[0];
    assert_eq!(crash["tags"]["command"], "usage");
    assert_eq!(crash["tags"]["thread"], "main");
    let wrong = &crash["exception"]["values"][0];
    let value = wrong["value"].as_str().unwrap();
    assert!(
        value.starts_with("a list ended before its index at crates/pacer/src/reports.rs:"),
        "{value}"
    );
    let frames = wrong["stacktrace"]["frames"].as_array().unwrap();
    let names: Vec<_> = frames
        .iter()
        .map(|it| it["function"].as_str().unwrap())
        .collect();
    assert_eq!(names.first(), Some(&"pacer::main"));
    assert_eq!(names.last(), Some(&"pacer::reports::trial_panic"));
    let head = makers.sentry.last().unwrap();
    assert!(
        head.starts_with("POST /api/7/envelope/ HTTP/1.1\r\n"),
        "{head}"
    );
    assert!(head.contains("sentry_key=acmekey"), "{head}");
}

#[test]
fn a_crash_in_any_part_of_the_daemon_ends_it_and_the_next_one_tells() {
    for place in [
        "main",
        "errands",
        "renew",
        "reports",
        "signals",
        "zone in guest",
    ] {
        let thread = place.split(' ').next_back().unwrap();
        // Whoever asks can make that happen, and must not be able to end the daemon.
        let goes_on = thread == "guest";
        let (home, makers) = (Home::new(), Makers::new());
        let mut command = makers.command(&home, "daemon");
        command.env("PACER_TEST_PANIC", place);
        // One that has to be asked for something first, and those that end by themselves.
        let mut daemon = match place {
            "signals" | "zone in guest" => Daemon::answering(command),
            _ => Daemon::start(command),
        };
        if thread == "guest" {
            // Whoever asks gets no answer, and the next one may.
            let socket = home.data().join("pacer.sock");
            let mut guest = std::os::unix::net::UnixStream::connect(socket).unwrap();
            let question = "GET /v1/snapshot HTTP/1.1\r\nHost: localhost\r\n\r\n";
            let _ = std::io::Write::write_all(&mut guest, question.as_bytes());
            let _ = guest.read_to_end(&mut vec![]);
        }
        if place == "signals" {
            let id = daemon.0.id().to_string();
            Command::new("kill").args(["-TERM", &id]).status().unwrap();
        }
        if !goes_on {
            assert_eq!(daemon.wait_for_its_end(), Some(101), "{place}");
        }
        let noted = || {
            let folder = home.data().join("reports");
            let files = [
                "noted.jsonl",
                "noted-1.jsonl",
                "noted-2.jsonl",
                "state.json",
            ];
            let texts = files
                .iter()
                .filter_map(|file| fs::read_to_string(folder.join(file)).ok());
            texts.collect::<String>().contains("\"crash\"")
        };
        wait_for(place, || noted() || !makers.crashes().is_empty());
        let _next = match goes_on {
            true => daemon,
            false => Daemon::answering(makers.command(&home, "daemon")),
        };
        wait_for(place, || !makers.crashes().is_empty());
        let crash = &makers.crashes()[0];
        assert_eq!(crash["tags"]["command"], "daemon", "{place}");
        assert_eq!(crash["tags"]["thread"], thread, "{place}");
        // Through the standard library, which is around every thread, to where it went wrong.
        let frames = &crash["exception"]["values"][0]["stacktrace"]["frames"];
        let innermost = frames.as_array().and_then(|frames| frames.last()).unwrap();
        assert_eq!(
            innermost["function"], "pacer::reports::trial_panic",
            "{place}"
        );
        thread::sleep(Duration::from_millis(200));
        assert_eq!(makers.crashes().len(), 1, "{place}");
    }
}

#[test]
fn a_forecast_that_goes_wrong_ends_nothing_and_is_told_once_a_day() {
    const LENGTH: i64 = 5 * HOUR;
    for (place, step) in [
        ("forecast in forecasts", "work"),
        ("outlook in guest", "ask"),
    ] {
        // The daemon goes by the clock of this computer.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = i64::try_from(now.unwrap().as_millis()).unwrap();
        let (first, makers) = (now - 3 * LENGTH - LENGTH / 2, Makers::new());
        let mut world = World::at(first);
        for nth in 0..3 {
            world.pass(first + nth * LENGTH + 3 * HOUR - world.now);
            world.answer("s1", "acme", 50, first + (nth + 1) * LENGTH, &json!({}));
        }
        let open = first + 4 * LENGTH;
        world.pass(open - LENGTH + 2 * HOUR - world.now);
        world.answer("s1", "acme", 40, open, &json!({}));
        let mut command = makers.command(&world.home, "daemon");
        command.env("PACER_TEST_PANIC", place);
        let mut daemon = common::Daemon::telling(command, &world.home);
        let has = |daemon: &common::Daemon, percent: f64| {
            let all = daemon.json("/v1/limits");
            let windows = all["accounts"][0]["limits"].as_object().unwrap();
            windows.values().any(|it| it["usedPercent"] == percent)
        };
        let has_failed = |daemon: &common::Daemon| {
            let asked = daemon.json("/v1/limits/forecast");
            let rows = asked["forecasts"].as_array().unwrap().clone();
            rows.iter().any(|it| it["why"] == "failed")
        };
        wait_for(place, || has(&daemon, 40.0));
        wait_for(place, || has_failed(&daemon));
        daemon.log_until("panicked at");
        wait_for(place, || !makers.events().is_empty());
        // Once more, with other readings: it goes wrong again, and is not told again today.
        world.pass(10 * MINUTE);
        world.answer("s1", "acme", 45, open, &json!({}));
        wait_for(place, || has(&daemon, 45.0));
        wait_for(place, || has_failed(&daemon));
        daemon.log_until("panicked at");
        thread::sleep(Duration::from_millis(300));
        assert!(daemon.process.try_wait().unwrap().is_none(), "{place}");
        let events = makers.events();
        assert_eq!(events.len(), 1, "{place}: {events:?}");
        assert_eq!(events[0]["level"], "warning", "{place}");
        assert_eq!(events[0]["logentry"]["formatted"], "A forecast went wrong");
        assert_eq!(events[0]["tags"]["step"], step, "{place}");
        assert_eq!(events[0]["tags"]["file"], "crates/pacer/src/reports.rs");
        // Not a crash: none of the ten a day, and nothing that looks like falling over.
        let noted = fs::read_to_string(world.home.data().join("reports/noted.jsonl"));
        assert!(!noted.unwrap_or_default().contains("\"crash\""), "{place}");
        assert!(makers.crashes().is_empty(), "{place}");
    }
}

#[test]
fn a_daemon_that_falls_over_again_and_again_tells_ten_times() {
    let (home, makers) = (Home::new(), Makers::new());
    for _ in 0..14 {
        let mut command = makers.command(&home, "daemon");
        command.env("PACER_TEST_PANIC", "main");
        assert_eq!(Daemon::start(command).wait_for_its_end(), Some(101));
    }
    // The last of them told before it fell over itself.
    assert_eq!(makers.crashes().len(), 10);
    let ids = makers.events();
    let mut ids: Vec<_> = ids.iter().map(|it| it["event_id"].to_string()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 10);
}

#[test]
fn a_store_that_cannot_be_used_is_told_once() {
    let (home, makers) = (Home::new(), Makers::new());
    fs::create_dir_all(home.data()).unwrap();
    fs::write(home.data().join("store.sqlite"), MARKER.repeat(1000)).unwrap();
    for _ in 0..3 {
        // It stays, and looks again for as long as it has to.
        let mut command = makers.command(&home, "daemon");
        command.env("PACER_TEST_LOOK_AGAIN_MS", "50");
        let _daemon = Daemon::start(command);
        wait_for("the problem", || !makers.events().is_empty());
        thread::sleep(Duration::from_millis(300));
    }
    let events = makers.events();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        events[0]["logentry"]["formatted"],
        "The store cannot be used"
    );
    assert!(!makers.all().contains(MARKER));
}

#[test]
fn servers_that_are_slow_or_want_nothing_keep_nobody_waiting() {
    let slow = || Reply::Drips(Duration::from_millis(100));
    let full = || Reply::head("429 Too Many Requests\r\nRetry-After: 60");
    let too_large = || Reply::head("413 Content Too Large");
    for (name, makers) in [
        ("slow", Makers::who_say(slow)),
        ("full", Makers::who_say(full)),
        ("too large", Makers::who_say(too_large)),
    ] {
        let home = Home::new();
        somebody(&home);
        let daemon = Daemon::answering(makers.command(&home, "daemon"));
        let mut crashing = makers.command(&home, "usage");
        crashing
            .env("PACER_TEST_PANIC", "command")
            .output()
            .unwrap();
        wait_for(name, || !makers.days().is_empty());
        assert_eq!(home.requests(), 3, "{name}");
        thread::sleep(Duration::from_millis(400));
        drop(daemon);
        let ids: Vec<_> = makers
            .events()
            .iter()
            .map(|it| it["event_id"].to_string())
            .collect();
        assert_eq!(makers.days().len(), 1, "{name}");
        assert_eq!(
            ids.iter().collect::<HashSet<_>>().len(),
            ids.len(),
            "{name}"
        );
        if name == "full" {
            assert_eq!(ids.len(), 1);
        }
        let state = fs::read_to_string(home.data().join("reports/state.json")).unwrap();
        assert_eq!(
            state.contains("\"waiting\":[]"),
            name != "full",
            "{name}: {state}"
        );
    }
}

#[test]
fn a_server_that_is_gone_is_tried_once_and_the_rest_works() {
    let (home, makers) = (Home::new(), Makers::new());
    somebody(&home);
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = gone.local_addr().unwrap().port();
    drop(gone);
    let mut command = makers.command(&home, "daemon");
    command
        .env(
            "PACER_TEST_SENTRY_DSN",
            format!("https://acmekey@localhost:{port}/7"),
        )
        .env(
            "PACER_TEST_POSTHOG_HOST",
            format!("https://localhost:{port}"),
        );
    let daemon = Daemon::answering(command);
    let state = || fs::read_to_string(home.data().join("reports/state.json")).unwrap_or_default();
    wait_for("both to be tried", || {
        state().matches("\"until\":1").count() == 2
    });
    assert_eq!(home.requests(), 3);
    let before = state();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(state(), before);
    drop(daemon);
    // And when it is there again, it has not missed anything.
    let file = home.data().join("reports/state.json");
    fs::write(&file, before.replace("\"until\":1", "\"until\":0")).unwrap();
    let _daemon = Daemon::answering(makers.command(&home, "daemon"));
    wait_for("both", || {
        !makers.days().is_empty() && !makers.events().is_empty()
    });
}

/// A gate that the daemon runs for the small program (`pacer-gate`) is counted as the whole
/// program's is, by its code, once; one whose answer was cut off after it ran is counted by the
/// whole program, which runs it again, and not by the daemon too.
#[test]
fn a_gate_that_the_daemon_runs_is_counted_once_as_the_whole_programs() {
    if pacer_platform_native::files::user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let (home, makers) = (Home::new(), Makers::new());
    let told = home.path("told");
    let gate = |program: &Path, cut: bool| {
        let mut command = makers.command_of(&home, program, "gate --model opus");
        command
            .env("PACER_TEST_GATE_TOLD", &told)
            .env("PACER_TEST_GATE_HEAD_MS", "10000");
        if cut {
            command.env("PACER_TEST_RUN_UNSAID", "1");
        }
        command.output().unwrap().status.code().unwrap()
    };
    let gates = || -> BTreeMap<String, u64> {
        let state = fs::read_to_string(home.data().join("reports/state.json")).unwrap_or_default();
        let state: Value = serde_json::from_str(&state).unwrap_or(Value::Null);
        let codes = state["tally"]["commands"]["gate"].as_object().cloned();
        let codes = codes.unwrap_or_default().into_iter();
        codes.map(|(code, n)| (code, n.as_u64().unwrap())).collect()
    };
    let small = common::small_program();
    let daemon = Daemon::answering(makers.command(&home, "daemon"));
    // What came before the first day is told with it, and is gone from what is counted.
    wait_for("the first day", || !makers.days().is_empty());
    let code = gate(&small, false);
    assert_eq!(gate(Path::new(common::PACER), false), code);
    let both = BTreeMap::from([(code.to_string(), 2)]);
    wait_for("both counted", || gates() == both);
    drop(daemon);
    let mut cutting = makers.command(&home, "daemon");
    cutting.env("PACER_TEST_RUN_UNSAID", "1");
    let daemon = Daemon::answering(cutting);
    assert_eq!(gate(&small, true), code);
    let three = BTreeMap::from([(code.to_string(), 3)]);
    wait_for("the one that was run again", || gates() == three);
    // Long enough for a second to be counted, if there were one.
    thread::sleep(Duration::from_millis(400));
    drop(daemon);
    assert_eq!(gates(), three);
    let told = fs::read_to_string(&told).unwrap();
    let told: Vec<_> = told
        .lines()
        .map(|line| line.split('\t').next().unwrap())
        .collect();
    assert_eq!(told, ["ran", "whole: an answer cut short"]);
}

/// A gate that goes wrong in the daemon is not told by the daemon: it answers that it does not
/// run it, and the small program runs the whole program, which counts it once, and would tell
/// of it as its own if it went wrong there too. Told by the daemon as well, it was twice, and
/// as an end of the daemon, which went on.
#[test]
fn a_gate_that_goes_wrong_in_the_daemon_is_not_told_by_it() {
    if pacer_platform_native::files::user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let (home, makers) = (Home::new(), Makers::new());
    let told = home.path("told");
    let wrong = ("PACER_TEST_PANIC", "handed");
    let mut daemon = makers.command(&home, "daemon");
    daemon.env(wrong.0, wrong.1);
    let daemon = Daemon::answering(daemon);
    wait_for("the first day", || !makers.days().is_empty());
    let mut gate = makers.command_of(&home, &common::small_program(), "gate --model opus");
    gate.env("PACER_TEST_GATE_TOLD", &told)
        .env("PACER_TEST_GATE_HEAD_MS", "10000")
        .env(wrong.0, wrong.1);
    gate.output().unwrap();
    let told = fs::read_to_string(&told).unwrap();
    assert!(
        told.starts_with("whole: the daemon does not run it\t"),
        "{told}"
    );
    let gates = || {
        let state = fs::read_to_string(home.data().join("reports/state.json")).unwrap_or_default();
        let state: Value = serde_json::from_str(&state).unwrap_or(Value::Null);
        let codes = state["tally"]["commands"]["gate"].as_object().cloned();
        codes
            .unwrap_or_default()
            .values()
            .filter_map(Value::as_u64)
            .sum::<u64>()
    };
    wait_for("the whole program's", || gates() == 1);
    // Long enough for a crash to be told, if there were one.
    thread::sleep(Duration::from_millis(400));
    drop(daemon);
    assert_eq!(gates(), 1);
    assert!(makers.crashes().is_empty());
    let noted = ["noted.jsonl", "state.json"].map(|file| home.data().join("reports").join(file));
    let noted = noted
        .iter()
        .filter_map(|file| fs::read_to_string(file).ok());
    assert!(!noted.collect::<String>().contains("\"crash\""));
}

#[test]
fn without_a_daemon_nothing_is_sent_and_a_file_stays_small() {
    let (home, makers) = (Home::new(), Makers::new());
    // As one leaves it that ran here once.
    fs::create_dir_all(home.data().join("reports")).unwrap();
    for _ in 0..3 {
        let mut crashing = makers.command(&home, "status");
        crashing
            .env("PACER_TEST_PANIC", "command")
            .output()
            .unwrap();
        makers.run(&home, "status");
    }
    assert_eq!(makers.count(), 0);
    let noted = home.data().join("reports/noted.jsonl");
    let text = fs::read_to_string(&noted).unwrap();
    assert_eq!(text.lines().count(), 6, "{text}");
    fs::write(&noted, "x".repeat(200_000)).unwrap();
    makers.run(&home, "status");
    assert_eq!(fs::metadata(&noted).unwrap().len(), 200_000);
}

#[test]
fn a_build_of_anybodys_own_says_that_it_sends_nothing() {
    let home = Home::new();
    let said = home.text("telemetry");
    assert!(said.starts_with("This build sends nothing."), "{said}");
    let shown = home.text("telemetry show");
    assert!(shown.starts_with("This build sends nothing."), "{shown}");
    assert!(shown.contains("To https://sentry.example/"), "{shown}");
    assert!(!Path::new(&home.data().join("reports")).exists());
}
