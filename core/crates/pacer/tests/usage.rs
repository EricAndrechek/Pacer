//! `pacer usage` from transcripts to the printed answer, with the real program.

mod common;

use std::fs::{self, File};
use std::time::{Duration, UNIX_EPOCH};

use common::{Home, OPUS, answer, line};
use pacer_ports::{Store, Views};
use pacer_store_sqlite::SqliteStore;
use serde_json::{Value, json};

/// Two days, two models, two folders.
fn some_work() -> Home {
    let home = Home::new();
    home.transcript(
        "acme/s1.jsonl",
        &[
            line("2026-03-01T12:00:00.000", "1", OPUS, "/work/acme"),
            line("2026-03-01T13:00:00.000", "2", "model-x", "/work/acme"),
            line("2026-03-02T23:30:00.000", "3", OPUS, "/work/globex"),
        ],
    );
    home
}

#[test]
fn the_first_run_reads_everything_and_the_next_only_what_is_new() {
    let home = some_work();
    let first = home.json("usage 2026-03");
    let usage = |requests: u64, cost: Value, unpriced: u64| {
        json!({
            "requests": requests,
            "input_tokens": requests * 10,
            "output_tokens": requests * 20,
            "cache_read_tokens": requests * 1000,
            "cache_write_5m_tokens": requests * 100,
            "cache_write_1h_tokens": requests * 200,
            "thinking_tokens": null,
            "cost_usd": cost,
            "unpriced_requests": unpriced,
        })
    };
    let day = |day: &str, mut usage: Value| {
        usage["day"] = day.into();
        usage
    };
    assert_eq!(
        first,
        json!({
            "schema": 1,
            "from": "2026-03-01",
            "to": "2026-03-31",
            "by": ["day"],
            "only": {},
            "rows": [
                day("2026-03-01", usage(2, json!(0.003675), 1)),
                day("2026-03-02", usage(1, json!(0.003675), 0)),
            ],
            "total": usage(3, json!(0.00735), 1),
            "unpriced_models": [{"model": "model-x", "requests": 1}],
            "up_to_date": true, "all_understood": true,
            "notes": [],
        })
    );
    assert_eq!(home.json("usage 2026-03"), first);

    home.transcript(
        "acme/s1.jsonl",
        &[line("2026-03-02T23:45:00.000", "4", OPUS, "/work/acme")],
    );
    home.transcript(
        "acme/s2.jsonl",
        &[
            // Another file tells again what is known already.
            line("2026-03-01T12:00:00.000", "1", OPUS, "/work/acme"),
            line("2026-03-03T12:00:00.000", "5", OPUS, "/work/acme"),
        ],
    );
    assert_eq!(home.requests(), 5);
}

/// It has the requests in it that are counted already.
#[test]
fn what_claude_code_says_a_session_cost_is_in_no_sum() {
    let home = some_work();
    let before = home.json("usage all");
    let state = r#"{"type":"cost-state","sessionId":"s1","startTime":1772366400000,"totalCostUSD":9.5,"modelUsage":{"claude-opus-4-5-20251101":{"inputTokens":500,"outputTokens":600,"costUSD":9.5}}}"#;
    home.transcript("acme/s1.jsonl", &[state.to_owned()]);
    assert_eq!(home.json("usage all"), before);
}

#[test]
fn a_table_for_people() {
    let home = some_work();
    assert_eq!(
        home.text("usage 2026-03 --by day,model"),
        "\
Usage from 2026-03-01 to 2026-03-31

                                                     Cache  Cache
Day, model                  Requests  Input  Output   read  write      Cost
2026-03-01                         2     20      40  2.00k    600   <$0.01+
  claude-opus-4-5-20251101         1     10      20  1.00k    300    <$0.01
  model-x                          1     10      20  1.00k    300  no price
2026-03-02                         1     10      20  1.00k    300    <$0.01
  claude-opus-4-5-20251101         1     10      20  1.00k    300    <$0.01
Total                              3     30      60  3.00k    900    $0.01+

No price is known for model-x (1 request), so the costs leave that out.
"
    );
}

#[test]
fn days_are_days_where_the_person_is() {
    let home = some_work();
    let days = |zone: &str| -> Vec<(String, u64)> {
        let mut command = home.command("usage all --by day --json");
        let answer = common::answer(&command.env("TZ", zone).output().unwrap());
        let answer: Value = serde_json::from_str(&answer).unwrap();
        let rows = answer["rows"].as_array().unwrap().iter();
        rows.map(|row| {
            (
                row["day"].as_str().unwrap().to_owned(),
                row["requests"].as_u64().unwrap(),
            )
        })
        .collect()
    };
    let expect = |days: &[(&str, u64)]| -> Vec<(String, u64)> {
        days.iter()
            .map(|(day, n)| ((*day).to_owned(), *n))
            .collect()
    };
    assert_eq!(
        days("UTC0"),
        expect(&[("2026-03-01", 2), ("2026-03-02", 1)])
    );
    // Kathmandu: 5:45 ahead.
    assert_eq!(
        days("<+0545>-5:45"),
        expect(&[("2026-03-01", 2), ("2026-03-03", 1)])
    );
    // 12:00 UTC is the day before, 13:00 is not: twelve and a half hours behind.
    assert_eq!(
        days("<-1230>12:30"),
        expect(&[("2026-02-28", 1), ("2026-03-01", 1), ("2026-03-02", 1)])
    );
    // A clock put forward at 2:00 on 2 March: 23:30 UTC is 23:30 before, and after
    // it half past midnight.
    assert_eq!(
        days("AAA0BBB,60/2,300/2"),
        expect(&[("2026-03-01", 2), ("2026-03-03", 1)])
    );
}

#[test]
fn the_title_says_which_days() {
    let home = some_work();
    for (words, title) in [
        ("all", "All usage"),
        ("2026-03-01", "Usage on 2026-03-01"),
        (
            "--since 2026-03-01 --until 2026-03-02",
            "Usage from 2026-03-01 to 2026-03-02",
        ),
        ("--until 2026-03-02", "Usage up to 2026-03-02"),
        ("all --model model-x", "All usage, only model model-x"),
    ] {
        let text = home.text(&format!("usage {words}"));
        assert_eq!(text.lines().next(), Some(title));
    }
}

#[test]
fn by_everything_there_is() {
    let home = some_work();
    home.transcript(
        "acme/s1.jsonl",
        &[r#"{"type":"custom-title","customTitle":"Fix the build","sessionId":"s1"}"#.to_owned()],
    );
    let first = |by: &str| home.json(&format!("usage all --by {by}"))["rows"][0].clone();
    assert_eq!(first("month")["month"], "2026-03");
    assert_eq!(first("model")["model"], OPUS);
    assert_eq!(first("session")["session"], "s1");
    assert_eq!(first("session")["session_name"], "Fix the build");
    assert_eq!(first("provider")["provider_name"], "Claude Code");
    assert_eq!(first("account")["account"], Value::Null);
    let project = first("project");
    assert!(project["project"].is_string(), "{project}");
    let names = home.text("usage all --by project");
    assert!(
        names.contains("acme") && names.contains("globex"),
        "{names}"
    );
}

#[test]
fn only_what_was_asked_for() {
    let home = some_work();
    let count = |words: &str| home.json(&format!("usage all {words}"))["total"]["requests"].clone();
    assert_eq!(count("--model opus"), 2);
    assert_eq!(count("--model opus --model model-x"), 3);
    assert_eq!(count("--project globex"), 1);
    assert_eq!(count("--project globex --model model-x"), 0);
    assert_eq!(
        home.json("usage all --model opus")["only"],
        json!({"model": [OPUS]})
    );

    let wrong = home.run("usage all --model opsu");
    assert_eq!(wrong.status.code(), Some(1));
    assert!(wrong.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&wrong.stderr),
        format!("pacer: There is no model “opsu”. There is {OPUS}, model-x.\n")
    );
}

#[test]
fn a_command_that_makes_no_sense_leaves_nothing_behind() {
    let home = some_work();
    for line in ["usage --frob", "usage 31.12.2026", "frob", "usage --top no"] {
        let output = home.run(line);
        assert_eq!(output.status.code(), Some(1), "{line}");
        assert!(output.stdout.is_empty());
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(said.lines().count(), 1, "{said}");
    }
    assert!(!home.data().exists());
    assert_eq!(home.text("--version"), "pacer 0.1.0\n");
    assert!(home.text("--help").contains("pacer usage"));
    assert!(!home.data().exists());
}

/// One folder, cleared and used for another repository: what was done in each stays its
/// own. A repository that only got another address takes its history along.
#[test]
fn a_folder_used_for_another_repository_leaves_the_history_to_the_first() {
    let home = Home::new();
    let place = home.path("work");
    let begin = || {
        fs::create_dir(&place).unwrap();
        home.git(&place, "init -q");
    };
    let session = |time: &str, name: &str| {
        let line = line(time, name, OPUS, place.to_str().unwrap());
        let line = line.replace(r#""s1""#, &format!(r#""{name}""#));
        home.transcript(&format!("work/{name}.jsonl"), &[line]);
    };
    let projects = || -> Vec<_> {
        let found = home.json("usage all --by project");
        let rows = found["rows"].as_array().unwrap().iter();
        let mut rows: Vec<_> = rows
            .map(|row| {
                (
                    row["project"].to_string(),
                    row["requests"].as_u64().unwrap(),
                )
            })
            .collect();
        rows.sort();
        rows
    };
    let (acme, globex) = (
        r#""git:git.example/acme/web""#,
        r#""git:git.example/globex/app""#,
    );

    begin();
    let then = UNIX_EPOCH + Duration::from_secs(1_772_000_000); // February 2026
    let made = File::options()
        .append(true)
        .open(place.join(".git/description"));
    made.unwrap().set_modified(then).unwrap();
    home.git(&place, "remote add origin https://git.example/acme/app.git");
    session("2026-03-01T12:00:00.000", "s1");
    assert_eq!(home.requests(), 1);
    home.git(
        &place,
        "remote set-url origin https://git.example/acme/web.git",
    );
    session("2026-03-02T12:00:00.000", "s2");
    assert_eq!(projects(), [(acme.into(), 2)]);

    fs::remove_dir_all(&place).unwrap();
    begin();
    home.git(
        &place,
        "remote add origin https://git.example/globex/app.git",
    );
    session("2096-03-03T12:00:00.000", "s3"); // after now, whenever this is run
    assert_eq!(projects(), [(acme.into(), 2), (globex.into(), 1)]);
}

/// The store keeps its id when it is copied, so it says when it was in which file.
#[test]
fn a_copied_store_says_that_it_is_a_copy() {
    let home = some_work();
    let machines = |data: &str| {
        let store = SqliteStore::open(&home.path(data)).unwrap();
        let machines = store.machines().unwrap().value;
        assert!(machines.iter().all(|it| it.writer == *store.id()));
        machines
    };
    assert_eq!(home.requests(), 3);
    assert_eq!(home.requests(), 3);
    let [first] = &machines("data")[..] else {
        panic!("once, as nothing changed");
    };
    assert!(first.store.is_some() && first.kind.is_some());
    assert_eq!(first.pacer.as_deref(), Some(env!("CARGO_PKG_VERSION")));

    // A store that is only moved is still the same.
    fs::rename(home.data(), home.path("moved")).unwrap();
    fs::create_dir(home.data()).unwrap();
    for file in fs::read_dir(home.path("moved")).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), home.data().join(file.file_name())).unwrap();
    }
    for (data, times) in [("moved", 1), ("data", 2), ("data", 2)] {
        let mut command = home.command("usage all");
        command.env("PACER_DATA_DIR", home.path(data));
        answer(&command.output().unwrap());
        let found = machines(data);
        assert_eq!(found.len(), times, "{data}");
        assert_eq!(&found[0], first);
        let file = |nth: usize| found[nth].store.clone();
        assert!(times == 1 || file(1) != file(0));
    }
}
