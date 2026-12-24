//! `pacer daemon`, as a process of its own.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use common::{Daemon, Home, OPUS, line, many, wait_for};
use pacer_source_claude::API_WINDOWS;
use serde_json::{Value, json};

const FIRST: &str = "2026-03-01T12:00:00.000";
const SECOND: &str = "2026-03-01T12:00:05.000";

fn cost(daemon: &Daemon) -> f64 {
    daemon.json("/v1/snapshot")["cost"]["allTimeUSD"]
        .as_f64()
        .unwrap()
}

/// What a stream tells.
struct Events(Box<dyn Iterator<Item = String>>);

impl Events {
    fn of(daemon: &Daemon, path: &str) -> Self {
        let mut stream = UnixStream::connect(&daemon.socket).unwrap();
        let request = format!("GET {path} HTTP/1.1\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut told = BufReader::new(stream).lines().map(Result::unwrap);
        let head: Vec<_> = told.by_ref().take_while(|line| !line.is_empty()).collect();
        assert!(head.contains(&"Content-Type: text/event-stream".to_owned()));
        Self(Box::new(told))
    }

    /// The next one, which has to have that name.
    fn next(&mut self, name: &str) -> Value {
        let lines = self.0.by_ref();
        let event: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
        assert_eq!(event[0], format!("event: {name}"));
        let data = event[1..].iter();
        let data = data.map(|line| line.strip_prefix("data: ").unwrap());
        serde_json::from_str(&data.collect::<String>()).unwrap()
    }
}

#[test]
fn a_new_line_is_stored_and_told_at_once() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &[line(FIRST, "1", OPUS, "/work/acme")]);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    assert!((cost(&daemon) - 0.003_675).abs() < 1e-9);

    let mut events = Events::of(&daemon, "/v1/stream");
    let mut next = || events.next("snapshot");
    assert_eq!(next()["cost"]["allTimeUSD"], 0.003_675);

    // To a file there was, then to one in a folder that there was not.
    let start = Instant::now();
    home.transcript("acme/s1.jsonl", &[line(SECOND, "2", OPUS, "/work/acme")]);
    assert_eq!(next()["cost"]["allTimeUSD"], 0.007_35);
    home.transcript(
        "globex/s2.jsonl",
        &[line(SECOND, "3", OPUS, "/work/globex")],
    );
    assert_eq!(next()["cost"]["allTimeUSD"], 0.011_025);
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// As a window does: it asks once, and again when it hears that it has to.
#[test]
fn whoever_shows_something_hears_when_to_ask_again() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &[line(FIRST, "1", OPUS, "/work/acme")]);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    daemon.wait_until_it_looked_for_logins();
    let asked = |query: &str| daemon.json(&format!("/v1/usage?{query}"));
    let revision = |answer: &Value| answer["revision"].as_u64().unwrap();
    let is_about = |event: &Value, topic: &str| {
        let topics = event["topics"].as_array().unwrap();
        topics.contains(&json!(topic))
    };

    let mut events = Events::of(&daemon, "/v1/changes");
    let first = events.next("changes");
    assert_eq!(first["topics"].as_array().unwrap().len(), 7);
    let before = asked("by=model");
    assert_eq!(before["rows"][0]["requests"], 1);

    home.transcript("acme/s1.jsonl", &[line(SECOND, "2", OPUS, "/work/acme")]);
    let event = events.next("changes");
    assert!(
        is_about(&event, "usage") && !is_about(&event, "limits"),
        "{event}"
    );
    let after = asked("by=model&model=claude-opus-4-5-20251101");
    assert_eq!(after["rows"][0]["requests"], 2);
    assert!(revision(&after) >= revision(&event) && revision(&event) > revision(&before));

    // Whoever was away hears the same.
    let since = format!("/v1/changes?since={}", revision(&before));
    let missed = Events::of(&daemon, &since).next("changes");
    assert!(
        is_about(&missed, "usage") && !is_about(&missed, "settings"),
        "{missed}"
    );
    // What is in the way of limits has no revision, so who comes back asks for them again.
    let since = format!("/v1/changes?since={}", revision(&missed));
    assert_eq!(
        Events::of(&daemon, &since).next("changes")["topics"],
        json!(["limits"])
    );

    let refused = daemon.ask("GET /v1/changes?from=1 HTTP/1.1\r\n\r\n");
    assert!(refused.starts_with("HTTP/1.1 400 "), "{refused}");
    let refused = daemon.ask("GET /v1/usage?grain=week HTTP/1.1\r\n\r\n");
    assert!(
        refused.contains("Known: all, month, day, hour, quarter"),
        "{refused}"
    );
}

/// What the plugin leaves after an answer: a quarter of a limit.
fn leave_a_reading(home: &Home) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.unwrap();
    let reading = json!({
        "v": 1,
        "at": now.as_millis() as u64,
        "session": "s1",
        "client": "2.1.330",
        "account": "0a1b2c3d-0000-4000-8000-000000000001",
        "model": OPUS,
        "status": 200,
        "limits": {
            "unified-5h-utilization": "0.25",
            "unified-5h-reset": (now.as_secs() + 3600).to_string(),
            "unified-5h-status": "allowed",
        },
    });
    let name = format!("inbox/plugin-s1-{}.json", now.as_millis());
    fs::write(home.data().join(name), reading.to_string()).unwrap();
}

fn knows_the_reading(daemon: &Daemon) -> bool {
    let field = API_WINDOWS[0].field;
    daemon.json("/v1/snapshot")["limits"][field]["usedPercent"] == 25
}

#[test]
fn a_reading_left_in_the_inbox_is_taken_in() {
    let home = Home::new();
    let inbox = home.data().join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    home.transcript("acme/s1.jsonl", &[]);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    assert_eq!(daemon.json("/v1/snapshot")["limits"], json!({"scoped": []}));

    leave_a_reading(&home);
    wait_for("the reading", || knows_the_reading(&daemon));
    wait_for("an empty inbox", || {
        let left = fs::read_dir(&inbox).unwrap().flatten();
        left.filter(|it| it.path().is_file()).count() == 0
    });
}

/// As where the app starts it, and somebody goes through setup after that, or begins to use
/// Claude Code.
#[test]
fn what_it_reads_can_come_after_it() {
    let home = Home::new();
    let daemon = Daemon::start(&home);
    daemon.wait_until_it_looked_for_logins();
    assert_eq!(daemon.json("/")["upToDate"], json!([]));

    fs::create_dir_all(home.data().join("inbox")).unwrap();
    leave_a_reading(&home);
    home.transcript("acme/s1.jsonl", &[line(FIRST, "1", OPUS, "/work/acme")]);
    wait_for("the reading", || knows_the_reading(&daemon));
    wait_for("the request", || cost(&daemon) > 0.0);
    daemon.wait_until_up_to_date();
}

#[test]
fn a_command_answers_the_same_with_a_daemon_and_without() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..50));
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let questions = [
        "usage all --json --by day,project",
        "usage all",
        "usage --by model",
    ];
    let with = questions.map(|question| home.text(question));
    drop(daemon);
    assert_eq!(with, questions.map(|question| home.text(question)));
    assert!(with[0].contains("\"requests\": 50") || with[0].contains("\"requests\":50"));
}

/// What the daemon could not open is not something it answers for: it does not say that it
/// has everything, so a command reads for itself and says what it comes upon, as without one.
#[test]
fn a_command_beside_a_daemon_says_what_could_not_be_opened() {
    let home = Home::new();
    for file in ["acme/s1.jsonl", "acme/s2.jsonl"] {
        home.transcript(file, &[line(FIRST, file, OPUS, "/work/acme")]);
    }
    let closed = home.path(".claude/projects/acme/s2.jsonl");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&closed).is_ok() {
        return; // root may read anything
    }
    let daemon = Daemon::start(&home);
    wait_for("the request", || cost(&daemon) > 0.0);
    let json = home.json("usage all");
    assert_eq!(json["total"]["requests"], 1);
    assert_eq!(json["notes"][0]["code"], "not_opened");
    assert!(
        json["notes"][0]["text"]
            .as_str()
            .unwrap()
            .contains("could not be opened"),
        "{json}"
    );
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o600)).unwrap();
    drop(daemon);
}

/// For somebody who reads the log over days. Where the system does not say, it is not there.
#[test]
fn the_log_has_the_memory_from_the_start() {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return;
    }
    let home = Home::new();
    let mut daemon = Daemon::start(&home);
    let log = daemon.log_until(" MB at the most.");
    let line = log
        .lines()
        .find(|line| line.starts_with("Memory: "))
        .unwrap();
    assert!(line.contains(" MB in use, "), "{line}");
}

#[test]
fn a_command_that_reads_another_folder_looks_for_itself() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..5));
    home.add("other/projects/acme/s2.jsonl", &many(5..7));
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let mut command = home.command("usage all --json");
    command.env("CLAUDE_CONFIG_DIR", home.path("other"));
    let text = common::answer(&command.output().unwrap());
    let json: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["total"]["requests"], 7);
}

#[test]
fn there_is_one_for_a_folder_and_a_killed_one_is_no_obstacle() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..10));
    let mut first = Daemon::start(&home);
    let second = home.run("daemon");
    // The service is told not to start it again, over and over, for as long as the first runs.
    assert_eq!(second.status.code(), Some(1));
    let said = String::from_utf8(second.stderr).unwrap();
    assert!(said.contains("A daemon runs already for "), "{said}");
    first.get("/healthz");

    first.process.kill().unwrap();
    first.process.wait().unwrap();
    assert!(first.socket.exists());
    assert_eq!(home.requests(), 10);
    let next = Daemon::start(&home);
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(next.get("/healthz"), format!("ok {version}\n"));
}

fn ends(daemon: &mut Daemon) {
    let mut ended = None;
    wait_for("the daemon to end", || {
        ended = daemon.process.try_wait().unwrap();
        ended.is_some()
    });
    assert_eq!(ended.unwrap().code(), Some(0));
}

/// Also while somebody writes there.
fn remove(folder: &Path) {
    wait_for("the folder to go", || {
        let _ = fs::remove_dir_all(folder);
        !folder.exists()
    });
}

/// What Pacer itself says to do with a damaged store. The daemon went on to answer from the
/// one that was moved away, for ever and as if it had everything.
#[test]
fn it_ends_when_its_store_was_moved_away() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..10));
    let mut daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let store = home.data().join("store.sqlite");
    fs::rename(&store, home.path("moved")).unwrap();
    home.transcript("acme/s1.jsonl", &many(10..12));
    // It may still say that it has everything, and that of another store.
    assert_eq!(home.requests(), 12);
    ends(&mut daemon);
    assert!(!daemon.socket.exists());
    let log = daemon.log();
    let says = "The store was moved, deleted or replaced while this daemon had it open, so it \
                ends now. A service starts it again with the store that is there then; without \
                a service, start it yourself.\n";
    assert!(log.ends_with(says), "{log}");

    let next = Daemon::start(&home);
    next.wait_until_up_to_date();
    assert_eq!(next.json("/v1/usage")["rows"][0]["requests"], 12);
}

/// With all that is in it, and another daemon is there before this one knows.
#[test]
fn it_leaves_alone_what_was_made_where_its_folder_was() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..10));
    let mut first = Daemon::start(&home);
    first.wait_until_up_to_date();
    remove(&home.data());
    let next = Daemon::start(&home);
    ends(&mut first);
    next.wait_until_up_to_date();
    assert_eq!(next.json("/v1/usage")["rows"][0]["requests"], 10);

    // Nobody makes a folder that was on a disk which is gone.
    let mut last = next;
    remove(&home.data());
    ends(&mut last);
    assert!(!home.data().exists());
}

#[test]
fn it_is_for_its_owner_alone() {
    let home = Home::new();
    let daemon = Daemon::start(&home);
    let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(daemon.socket.clone()), 0o600);
    assert_eq!(mode(home.data()), 0o700);
}

#[test]
fn it_ends_within_a_second_whatever_it_is_doing() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..20_000));
    for wait in [0, 50, 200, 1_000] {
        let mut daemon = Daemon::start(&home);
        thread::sleep(Duration::from_millis(wait));
        // Someone who listens does not keep it.
        let mut stream = UnixStream::connect(&daemon.socket).unwrap();
        stream
            .write_all(b"GET /v1/stream HTTP/1.1\r\n\r\n")
            .unwrap();
        let start = Instant::now();
        daemon.signal("-TERM");
        let ended = daemon.process.wait().unwrap();
        let took = start.elapsed();
        assert!(
            took < Duration::from_millis(1_500),
            "{wait} ms in: {took:?}"
        );
        assert_eq!(ended.code(), Some(0));
        assert!(!daemon.socket.exists());
        assert_eq!(daemon.log(), "");
    }
    assert_eq!(home.requests(), 20_000);
}

#[test]
fn killed_at_any_moment_it_goes_on_where_it_was() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..10_000));
    for wait in [5, 30, 80, 150, 300, 500] {
        let mut daemon = Daemon::start(&home);
        home.transcript("acme/s2.jsonl", &many(10_000..10_000 + wait));
        thread::sleep(Duration::from_millis(wait.into()));
        daemon.process.kill().unwrap();
        daemon.process.wait().unwrap();
    }
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let question = "usage all --json --by day,model";
    let with_daemon = home.text(question);
    drop(daemon);

    let fresh = Home::new();
    fresh.transcript("acme/s1.jsonl", &many(0..10_500));
    assert_eq!(with_daemon, fresh.text(question));
}

#[test]
fn half_huge_slow_and_many_requests_do_not_hurt_it() {
    let home = Home::new();
    let daemon = Daemon::start(&home);
    let connect = || UnixStream::connect(&daemon.socket).unwrap();
    let status = |answer: &str| answer.split(' ').nth(1).map(str::to_owned);

    // Half of one, and nobody there any more.
    connect().write_all(b"GET /v1/snap").unwrap();
    assert_eq!(status(&daemon.ask("nonsense\r\n\r\n")).unwrap(), "400");
    assert_eq!(
        status(&daemon.ask("POST / HTTP/1.1\r\n\r\n")).unwrap(),
        "405"
    );
    assert_eq!(
        status(&daemon.ask("GET /nope HTTP/1.1\r\n\r\n")).unwrap(),
        "404"
    );
    let mut huge = connect();
    // It stops reading at some point, and need not have taken it all.
    let _ = huge.write_all(format!("GET / HTTP/1.1\r\nx: {}", "y".repeat(80_000)).as_bytes());
    let mut answer = String::new();
    let _ = huge.read_to_string(&mut answer);
    assert_eq!(status(&answer).unwrap(), "431");

    // More than it lets in, none of which says a whole sentence.
    let mut silent: Vec<_> = (0..100).map(|_| connect()).collect();
    for line in &mut silent {
        let _ = line.write_all(b"GET /");
    }
    let start = Instant::now();
    wait_for("an answer", || {
        daemon
            .ask("GET /healthz HTTP/1.1\r\n\r\n")
            .starts_with("HTTP/1.1 200")
    });
    assert!(start.elapsed() < Duration::from_secs(15));
    let mut answer = String::new();
    let _ = silent[0].read_to_string(&mut answer);
    assert_eq!(status(&answer).unwrap(), "408");
}

/// What a daemon that answered them may have in memory on Linux, where the system says it of
/// another process: a test build, once what it freed is given back.
///
/// Each thread that allocates while another does gets an arena of glibc's to itself. With glibc
/// 2.43 on arm64 an arena holds 2 MB from its first use, however little of it is used: malloc's
/// memory comes in huge pages there (`glibc.malloc.hugetlb` decides it). The daemon keeps the
/// arenas to two (`pacer_platform_native::memory::keep_in_few_places`). On 8-core Linux boxes,
/// three runs each on 2026-12-24:
///
/// - arm64 with two arenas: 32.6 to 34.2 MB before the burst, 34.9 MB at its fullest, 31.2 to
///   31.9 MB after. With as many as glibc makes by itself (main, and this with
///   `MALLOC_ARENA_MAX=64`): 59.5 to 60.9 MB before, 71.8 MB at its fullest, 67.7 to 68.5 MB
///   after; and 30.5 MB after with `GLIBC_TUNABLES=glibc.malloc.hugetlb=0` as well.
/// - amd64, where the arenas hold no huge pages: 38.4 to 39.6 MB after and 42.2 MB at its
///   fullest, with two arenas or with all.
///
/// The burst's 10,000 asks took as long either way: 925 to 951 ms with two arenas against 905
/// to 955 ms on arm64, 843 to 846 ms against 823 to 825 ms on amd64. The limit is one and a
/// half times the fullest with two arenas, and under what arm64 holds when the arenas are
/// back: there the test fails without the two.
const RESIDENT_KB: u64 = 64_000;

/// What the daemon holds in memory, as the system says on Linux.
fn resident_kb(daemon: &Daemon) -> u64 {
    let process = daemon.process.id();
    let status = fs::read_to_string(format!("/proc/{process}/status")).unwrap();
    let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:"));
    line.unwrap()
        .trim()
        .strip_suffix(" kB")
        .unwrap()
        .parse()
        .unwrap()
}

/// How many threads the daemon has, as the system says.
fn threads(daemon: &Daemon) -> usize {
    let process = daemon.process.id().to_string();
    if cfg!(target_os = "linux") {
        let status = fs::read_to_string(format!("/proc/{process}/status")).unwrap();
        let line = status
            .lines()
            .find_map(|line| line.strip_prefix("Threads:"));
        return line.unwrap().trim().parse().unwrap();
    }
    // A line for each thread, under one line of headings.
    let listed = Command::new("ps").args(["-M", "-p", &process]).output();
    String::from_utf8(listed.unwrap().stdout)
        .unwrap()
        .lines()
        .count()
        - 1
}

/// Eight at a time: each is answered on one of a few threads, those made for the burst end once
/// they have had nothing to do for a while, and what they took is given back.
#[test]
fn ten_thousand_requests_leave_neither_threads_nor_memory_behind() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..2_000));
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let before = threads(&daemon);
    let paths = [
        "/",
        "/healthz",
        "/v1/snapshot",
        "/v1/limits",
        "/v1/sessions",
        "/v1/usage?grain=day&by=model",
        "/v1/usage/daily",
        "/metrics",
    ];
    thread::scope(|scope| {
        for client in 0..8 {
            let daemon = &daemon;
            scope.spawn(move || {
                for n in 0..1_250 {
                    daemon.get(paths[(n + client) % paths.len()]);
                }
            });
        }
    });
    let socket = daemon.json("/")["requests"]["socket"].clone();
    let asked: u64 = socket
        .as_object()
        .unwrap()
        .values()
        .flat_map(Value::as_u64)
        .sum();
    assert!(asked > 10_000, "{socket}");
    // Four stay.
    wait_for("the threads of the burst to end", || {
        threads(&daemon) <= before + 4
    });
    if cfg!(target_os = "linux") {
        // Given back once it has been quiet for a moment, and not within ten seconds of the
        // last time.
        wait_for("memory to be given back", || {
            resident_kb(&daemon) < RESIDENT_KB
        });
    }
}

/// The app's script compiles one in: two engines of one version are told apart by it.
#[test]
fn which_of_two_builds_is_the_newer_one_is_told_where_it_is_known() {
    let home = Home::new();
    let daemon = Daemon::start(&home);
    assert!(daemon.json("/").get("build").is_none());
    drop(daemon);
    let mut command = home.command("daemon");
    command.env("PACER_TEST_BUILD", "1766300000");
    let daemon = Daemon::started(command, &home);
    assert_eq!(daemon.json("/")["build"], 1_766_300_000);
    let mut asked = home.command("--version");
    let said = asked
        .env("PACER_TEST_BUILD", "1766300000")
        .output()
        .unwrap();
    let said = String::from_utf8(said.stdout).unwrap();
    assert_eq!(
        said,
        concat!("pacer ", env!("CARGO_PKG_VERSION"), "\nbuild 1766300000\n")
    );
}
