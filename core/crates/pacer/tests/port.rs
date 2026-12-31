//! The API at a port, for the programs that people have beside Pacer: opened, moved and closed
//! while the daemon runs, and who is answered there.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use common::ports::{ask, free, get, is_closed, parts, request};
use common::{Daemon, Home, OPUS, line, wait_for};

/// One that looks again at once whether it can have the port, so that no test waits for it.
fn daemon(home: &Home) -> Daemon {
    let mut command = home.command("daemon");
    command.env("PACER_TEST_PORT_AGAIN_MS", "50");
    let daemon = Daemon::started(command, home);
    daemon.wait_until_up_to_date();
    daemon
}

fn home() -> Home {
    let home = Home::new();
    let noon = "2026-03-01T12:00:00.000";
    home.transcript("acme/s1.jsonl", &[line(noon, "1", OPUS, "/work/acme")]);
    home
}

/// At the socket. What is set is so when the answer comes.
fn set(daemon: &Daemon, value: &Value) -> Value {
    let request = request("PUT", "/v1/settings/api.port", "", &value.to_string());
    let answer = daemon.ask(&request);
    let (status, body) = parts(&answer);
    assert_eq!(status, 200, "{answer}");
    serde_json::from_str(body).unwrap()
}

fn token(daemon: &Daemon, method: &str, body: &str) -> (u16, String) {
    let answer = daemon.ask(&request(method, "/v1/api-token", "", body));
    let (status, body) = parts(&answer);
    (status, body.to_owned())
}

/// `pacer config token set`, with this as its input.
fn typed_in(home: &Home, token: &str) -> Output {
    let mut command = home.command("config token set");
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut process = command.stderr(Stdio::piped()).spawn().unwrap();
    let mut input = process.stdin.take().unwrap();
    input.write_all(token.as_bytes()).unwrap();
    drop(input);
    process.wait_with_output().unwrap()
}

/// What the daemon said until it ended.
fn log(mut daemon: Daemon) -> String {
    daemon.signal("-TERM");
    daemon.process.wait().unwrap();
    daemon.log()
}

/// Somebody who is told news at the port, until it ends.
fn listener(port: u16, path: &str) -> TcpStream {
    let mut line = TcpStream::connect(("127.0.0.1", port)).unwrap();
    line.write_all(request("GET", path, "", "").as_bytes())
        .unwrap();
    line.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut first = [0; 15];
    line.read_exact(&mut first).unwrap();
    assert_eq!(&first, b"HTTP/1.1 200 OK");
    line
}

#[test]
fn it_opens_moves_and_closes_while_the_daemon_runs() {
    let home = home();
    let (first, second) = (free(), free());
    let running = daemon(&home);
    let before = running.json("/v1/settings/api.port");
    assert_eq!(
        before["value"],
        json!({ "address": "127.0.0.1", "on": false, "port": 7223 })
    );
    assert_eq!(before["port"], json!({ "asksForToken": false }));

    let start = Instant::now();
    let open = set(&running, &json!({ "port": first }));
    assert!(start.elapsed() < Duration::from_secs(2));
    let at = |port: u16| format!("http://127.0.0.1:{port}");
    assert_eq!(open["port"]["at"], at(first), "{open}");
    assert_eq!(running.json("/")["port"]["at"], at(first));
    for path in ["/v1/usage/daily?days=3650", "/v1/usage/models", "/healthz"] {
        let (status, body) = get(first, path, "");
        let is_not_when = |line: &&str| !line.contains("\"generatedAt\"");
        let what = |body: &str| -> String { body.lines().filter(is_not_when).collect() };
        assert_eq!((status, what(&body)), (200, what(&running.get(path))));
    }
    let snapshot: Value = serde_json::from_str(&get(first, "/v1/snapshot", "").1).unwrap();
    assert_eq!(snapshot["cost"], running.json("/v1/snapshot")["cost"]);

    // Elsewhere: what was there is gone, also for those who waited for news there.
    let mut told = ["/v1/stream", "/v1/changes"].map(|path| listener(first, path));
    let start = Instant::now();
    let moved = set(&running, &json!({ "port": second }));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(moved["port"]["at"], at(second));
    assert!(is_closed(first));
    for line in &mut told {
        let mut rest = String::new();
        line.read_to_string(&mut rest).unwrap();
    }
    assert_eq!(get(second, "/healthz", "").0, 200);

    // From a terminal, and after the daemon was started again.
    home.text("config set api.port off");
    assert!(is_closed(second));
    let said = home.text("config set api.port on");
    assert!(
        said.ends_with(&format!("    It answers at {}.\n", at(second))),
        "{said}"
    );
    let said = log(running);
    let of = |what: &str, port| format!("{what} {}.\n", at(port));
    assert_eq!(
        said,
        of("Answering at", first)
            + &of("No longer answering at", first)
            + &of("Answering at", second)
            + &of("No longer answering at", second)
            + &of("Answering at", second)
    );
    assert!(is_closed(second));
    let said = home.text("config");
    assert!(
        said.contains("No daemon answers, and nothing else opens that port."),
        "{said}"
    );
    let _again = daemon(&home);
    wait_for("the port", || !is_closed(second));
}

#[test]
fn a_port_that_is_taken_is_said_once_and_had_when_it_is_free() {
    let home = home();
    let other = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = other.local_addr().unwrap().port();
    let daemon = daemon(&home);
    let taken = format!("Port {port} is taken by another program.");
    let is_taken = |port: &Value| {
        assert_eq!(port["trouble"], taken);
        assert!(port["at"].is_null());
    };
    is_taken(&set(&daemon, &json!({ "port": port }))["port"]);
    is_taken(&daemon.json("/")["port"]);
    let all = daemon.json("/v1/settings");
    let mut settings = all["settings"].as_array().unwrap().iter();
    is_taken(&settings.find(|it| it["name"] == "api.port").unwrap()["port"]);
    assert_eq!(all["settings"], home.json("config")["settings"]);
    let said = home.text("config");
    assert!(said.contains(&format!("    {taken}\n")), "{said}");
    let doctor = home.run("doctor --json");
    let doctor: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    let line = |checks: &Value| -> Value {
        let checks = checks["checks"].as_array().unwrap();
        let ours = checks.iter().find(|check| check["about"] == "port");
        ours.unwrap().clone()
    };
    let line = line(&doctor);
    assert_eq!(line["state"], "todo");
    assert!(line["text"].as_str().unwrap().starts_with(&taken));

    // It looked at it many times by now.
    std::thread::sleep(Duration::from_millis(500));
    drop(other);
    wait_for("the port", || {
        daemon.json("/v1/settings/api.port")["port"]["at"].is_string()
    });
    assert_eq!(get(port, "/healthz", "").0, 200);
    let said = log(daemon);
    assert_eq!(said.matches(&taken).count(), 1, "{said}");
    assert!(said.ends_with(&format!("Answering at http://127.0.0.1:{port}.\n")));
}

#[test]
fn an_address_is_whatever_this_computer_has() {
    let home = home();
    let daemon = daemon(&home);
    let port = free();
    // By name.
    let named = set(&daemon, &json!({ "port": port, "address": "localhost" }));
    assert_eq!(named["port"]["at"], format!("http://localhost:{port}"));
    assert_eq!(get(port, "/healthz", "").0, 200);

    // One for examples (RFC 5737), as of a network that is not there at the moment: it is
    // kept, and waited for.
    let gone = set(&daemon, &json!({ "port": port, "address": "192.0.2.1" }));
    assert_eq!(gone["value"]["address"], "192.0.2.1");
    let trouble = gone["port"]["trouble"].as_str().unwrap();
    assert!(
        trouble.contains("none of this computer's at the moment"),
        "{trouble}"
    );
    assert!(is_closed(port));
    // Others can get to such an address. It is said, and not asked about.
    let said = home.text("config get api.port");
    assert!(said.contains("192.0.2.1"), "{said}");
    let said = home.text("config");
    let sentence = "Without a token, whoever can reach that address can read what you used";
    assert!(said.contains(sentence), "{said}");
    // What goes into an issue does not have it.
    let doctor = home.run("doctor").stdout;
    assert!(!String::from_utf8(doctor).unwrap().contains("192.0.2"));

    // What is none is refused, and what was set stays.
    let wrong = request("PUT", "/v1/settings/api.port", "", r#"{"port":70000}"#);
    let answer = daemon.ask(&wrong);
    let (status, why) = parts(&answer);
    assert_eq!(status, 400);
    assert!(
        why.contains("port is not a number from 1 to 65535"),
        "{why}"
    );
    let now = daemon.json("/v1/settings/api.port");
    assert_eq!(now["value"], gone["value"]);
}

/// Through a proxy, by another name of this computer, or from a page that somebody has made
/// for themselves: where a request comes from is nothing that Pacer has a say in.
#[test]
fn nobody_is_refused_for_where_they_come_from() {
    let home = home();
    let daemon = daemon(&home);
    let port = free();
    set(&daemon, &json!({ "port": port }));
    for headers in [
        "Host: pacer.acme.example\r\n",
        "Host: localhost\r\nOrigin: https://dash.acme.example\r\n",
        "Host: localhost\r\nOrigin: null\r\n",
        "Host: localhost\r\nAuthorization: Bearer of-something-else\r\n",
        "",
    ] {
        for path in ["/v1/snapshot", "/v1/usage/daily?days=7", "/v1/usage/models"] {
            assert_eq!(get(port, path, headers).0, 200, "{headers}");
        }
    }
    // But for what people set up, and only there. It is told to nobody without a token.
    for path in [
        "/v1/settings",
        "/v1/projects",
        "/v1/collections",
        "/v1/store",
        "/v1/tokens",
    ] {
        let (status, why) = get(port, path, "");
        assert_eq!(status, 403);
        assert!(why.contains("pacer config token"), "{why}");
    }
}

/// A title says what a conversation is about, and Claude Code makes one by itself.
#[test]
fn what_a_session_is_called_is_told_to_nobody_without_a_token() {
    let home = home();
    let titled = |kind: &str, field: &str, name: &str, session: &str| {
        json!({ "type": kind, field: name, "sessionId": session, "timestamp": "2026-03-01T12:00:01.000Z" })
            .to_string()
    };
    let noon = "2026-03-01T12:00:00.000";
    let by_a_model = titled("ai-title", "aiTitle", "Leave the company", "s1");
    home.transcript("acme/s1.jsonl", &[by_a_model]);
    let by_a_person = titled("custom-title", "customTitle", "My divorce", "s2");
    let other = line(noon, "2", OPUS, "/work/acme").replace("\"s1\"", "\"s2\"");
    home.transcript("acme/s2.jsonl", &[other, by_a_person]);
    let daemon = daemon(&home);
    let port = free();
    set(&daemon, &json!({ "port": port }));
    let names = |answer: &str| {
        let answer: Value = serde_json::from_str(answer).unwrap();
        let sessions = answer["sessions"].as_array().unwrap().iter();
        let names = sessions.map(|it| it["name"].as_str().map(str::to_owned));
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    };
    let by_session = "/v1/usage?by=session";
    let both = ["Leave the company", "My divorce"].map(|name| Some(name.to_owned()));
    assert_eq!(names(&daemon.get(by_session)), both);
    let (status, answer) = get(port, by_session, "");
    assert_eq!((status, names(&answer)), (200, vec![None, None]));
    let paths = daemon.json("/")["endpoints"].as_array().unwrap().clone();
    assert!(paths.len() > 12);
    for path in paths.iter().map(|path| path.as_str().unwrap()) {
        // Those end only when somebody goes.
        if !["/v1/stream", "/v1/changes"].contains(&path) {
            for query in ["", "?id=s1", "?by=session,project", "?within=1e10"] {
                let answer = get(port, &format!("{path}{query}"), "").1;
                assert!(!answer.contains("divorce") && !answer.contains("company"));
            }
        }
    }

    assert_eq!(
        token(&daemon, "PUT", &format!(r#"{{"token":"{TOKEN}"}}"#)).0,
        200
    );
    let right = format!("Authorization: Bearer {TOKEN}\r\n");
    let (status, answer) = get(port, by_session, &right);
    assert_eq!((status, names(&answer)), (200, both.to_vec()));
    assert_eq!(get(port, "/v1/store", &right).0, 200);
}

const TOKEN: &str = "acme-token-1234";
const OTHER: &str = "globex-token-5678";

#[test]
fn a_token_is_asked_for_from_the_moment_there_is_one() {
    let home = home();
    let daemon = daemon(&home);
    wait_for("the file of paused sessions", || {
        daemon.json("/")["roomFile"].is_string()
    });
    let port = free();
    set(&daemon, &json!({ "port": port }));
    let with = |token: &str| format!("Authorization: Bearer {token}\r\n");
    let status = |path: &str, headers: &str| get(port, path, headers).0;
    assert_eq!(token(&daemon, "GET", "").1, no_token());
    let mut told = listener(port, "/v1/stream");

    // As the app sets it. Who listened without one is told nothing more.
    let sent = format!(r#"{{"token":" {TOKEN} "}}"#);
    let (said, body) = token(&daemon, "PUT", &sent);
    assert_eq!((said, body.contains("\"isSet\" : true")), (200, true));
    told.read_to_string(&mut String::new()).unwrap();
    let is_open = |right: &str| {
        for path in ["/v1/snapshot", "/v1/stream?", "/v1/accounts"] {
            assert_eq!(status(path, ""), 401, "{path}");
        }
        assert_eq!(status("/v1/snapshot", &with("acme")), 401);
        assert_eq!(status("/v1/snapshot", &with(right)), 200);
        assert_eq!(status("/v1/settings", &with(right)), 200);
        // For whoever looks whether it is there.
        assert_eq!(status("/healthz", ""), 200);
        let about: Value = serde_json::from_str(&get(port, "/", "").1).unwrap();
        assert_eq!(about["port"]["asksForToken"], true);
        // Who asks what is for who has it.
        assert!(about.get("requests").is_none(), "{about}");
        let about: Value = serde_json::from_str(&get(port, "/", &with(right)).1).unwrap();
        assert!(about["requests"]["port"]["/v1/snapshot"].as_u64() > Some(0));
        // A path of this computer's, where paused sessions wait: for the commands at the socket.
        assert!(about.get("roomFile").is_none(), "{about}");
        assert!(daemon.json("/")["roomFile"].is_string());
    };
    is_open(TOKEN);
    let file = home.data().join("api-token");
    let mode = || fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(), 0o600);

    // From a terminal, where it is not repeated either.
    let said = common::answer(&typed_in(&home, &format!("{OTHER}\n")));
    assert!(said.starts_with("There is a token, in "), "{said}");
    assert_eq!(mode(), 0o600);
    is_open(OTHER);
    assert_eq!(status("/v1/snapshot", &with(TOKEN)), 401);
    let refused = typed_in(&home, "two\nlines\n");
    assert_eq!(refused.status.code(), Some(1));
    let why = String::from_utf8(refused.stderr).unwrap();
    assert!(why.contains("Nothing was changed") && !why.contains("two"));
    is_open(OTHER);

    // It is changed at the socket alone: who has it at the port could keep others out. Nor
    // does anybody there say for the app that it has carried its switches of reports.
    for path in ["/v1/api-token", "/v1/reports/carried"] {
        for method in ["GET", "PUT", "DELETE"] {
            let request = request(method, path, &with(OTHER), &sent);
            assert_eq!(parts(&ask(port, &request)).0, 403, "{path} {method}");
        }
    }
    // But the port itself, which the answer still comes through.
    let off = request(
        "PUT",
        "/v1/settings/api.port",
        &with(OTHER),
        r#"{"on":false}"#,
    );
    assert_eq!(parts(&ask(port, &off)).0, 200);
    assert!(is_closed(port));
    set(&daemon, &json!({ "port": port }));

    let made = home.text("config token make");
    let chance = fs::read_to_string(&file).unwrap();
    assert_eq!(chance.len(), 32);
    is_open(&chance);
    assert!(!made.contains(&chance));

    home.text("config token remove");
    assert!(!file.exists());
    assert_eq!(status("/v1/snapshot", ""), 200);
    assert_eq!(status("/v1/settings", ""), 403);
    token(&daemon, "PUT", &sent);
    assert_eq!(token(&daemon, "DELETE", "").1, no_token());
    assert_eq!(status("/v1/snapshot", ""), 200);
}

fn no_token() -> String {
    "{\n  \"isSet\" : false,\n  \"schemaVersion\" : 1\n}".to_owned()
}

#[test]
fn a_token_is_in_no_answer_no_log_and_no_other_file() {
    let home = home();
    let daemon = daemon(&home);
    let port = free();
    set(&daemon, &json!({ "port": port }));
    let mut all = String::new();
    let sent = format!(r#"{{"token":"{TOKEN}"}}"#);
    all += &token(&daemon, "PUT", &sent).1;
    // What is wrong with one does not repeat it.
    for wrong in [
        format!(r#"{{"token":"{TOKEN}\n{TOKEN}"}}"#),
        format!(r#"{{"tokens":"{TOKEN}"}}"#),
        format!(r#"{{"token":{{"{TOKEN}":1}}}}"#),
        TOKEN.to_owned(),
        format!(r#"{{"token":"{}"}}"#, TOKEN.repeat(300)),
        format!(r#"{{"token":"{}"}}"#, TOKEN.repeat(3000)),
    ] {
        let (status, why) = token(&daemon, "PUT", &wrong);
        assert!([400, 413].contains(&status), "{status}: {why}");
        all += &why;
    }
    let headers = format!("Authorization: Bearer {TOKEN}\r\n");
    for path in ["/", "/metrics", "/v1/settings", "/v1/settings/api.port"] {
        all += &daemon.get(path);
        all += &get(port, path, &headers).1;
    }
    all += &token(&daemon, "GET", "").1;
    for command in [
        "config",
        "config --json",
        "config get api.port",
        "config token",
        "config token --json",
        "doctor",
        "doctor --json",
    ] {
        let output = home.run(command);
        all += &String::from_utf8(output.stdout).unwrap();
        all += &String::from_utf8(output.stderr).unwrap();
    }
    all += &log(daemon);
    assert!(all.contains("\"asksForToken\" : true"));
    assert!(!all.contains(TOKEN), "{all}");

    // Nor in the store, which is copied and goes elsewhere.
    let holds = |file: &Path| {
        let bytes = fs::read(file).unwrap_or_default();
        bytes
            .windows(TOKEN.len())
            .any(|some| some == TOKEN.as_bytes())
    };
    let files = fs::read_dir(home.data()).unwrap().flatten();
    let files: Vec<_> = files.map(|file| file.path()).collect();
    assert!(files.iter().any(|file| file.ends_with("store.sqlite")));
    let with: Vec<_> = files.iter().filter(|file| holds(file)).collect();
    assert_eq!(with, [&home.data().join("api-token")]);
}

/// It was made to keep others out, and it is not for Pacer to let them in.
#[test]
fn a_token_that_cannot_be_used_lets_nobody_in_and_is_said() {
    let home = home();
    fs::create_dir_all(home.data()).unwrap();
    let file = home.data().join("api-token");
    fs::write(&file, "by-hand\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let daemon = daemon(&home);
    let port = free();
    set(&daemon, &json!({ "port": port }));
    let with = "Authorization: Bearer by-hand\r\n";
    assert_eq!(get(port, "/v1/snapshot", with).0, 200);
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    fs::write(&file, "\n").unwrap();
    for headers in ["", with, "Authorization: Bearer \r\n"] {
        assert_eq!(get(port, "/v1/snapshot", headers).0, 503);
    }
    let now = daemon.json("/v1/settings/api.port");
    let trouble = now["port"]["trouble"].as_str().unwrap();
    assert!(trouble.contains("api-token in Pacer's data folder, is empty"));
    let said = home.text("config");
    assert!(said.contains(trouble), "{said}");
    let doctor = home.run("doctor").stdout;
    let doctor = String::from_utf8(doctor).unwrap();
    assert!(doctor.contains("!!  port"), "{doctor}");
}

/// A hundred that say nothing, more than a door lets in. The owner's socket has places of its
/// own.
#[test]
fn a_program_that_fills_the_port_takes_no_place_at_the_socket() {
    let home = home();
    let daemon = daemon(&home);
    let port = free();
    set(&daemon, &json!({ "port": port }));
    token(&daemon, "PUT", r#"{"token":"acme-token"}"#);
    let mut silent: Vec<_> = (0..100)
        .map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap())
        .collect();
    // Nor at the port from anybody who says what they want.
    let start = Instant::now();
    for _ in 0..4 {
        let answer = daemon.ask("GET /healthz HTTP/1.1\r\n\r\n");
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert_eq!(get(port, "/healthz", "").0, 200);
    }
    // Not only once they have waited for too long.
    assert!(start.elapsed() < Duration::from_secs(2));
    // The places come back after a short time, without anyone asking for them.
    silent.rotate_right(1);
    let mut told = String::new();
    let _ = silent[0].read_to_string(&mut told);
    assert!(told.starts_with("HTTP/1.1 408"), "{told}");
    let took = start.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
}

/// Nobody's, and of the form of a login's.
const LOGIN: &str = "sk-ant-oat01-MARKER-sent-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
#[cfg(feature = "online")]
const TYPED: &str = "sk-ant-oat01-MARKER-typed-in-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// `pacer` with these words, and this as its input.
#[cfg(feature = "online")]
fn typed(home: &Home, words: &str, input: &str) -> Output {
    let mut command = home.command(words);
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut process = command.stderr(Stdio::piped()).spawn().unwrap();
    let mut given = process.stdin.take().unwrap();
    given.write_all(input.as_bytes()).unwrap();
    drop(given);
    process.wait_with_output().unwrap()
}

/// A login's token is somebody's credential, and the port can be reached by every program and
/// every web page on this computer.
#[test]
fn tokens_are_added_and_taken_away_at_the_socket_alone() {
    let home = home();
    let daemon = daemon(&home);
    let port = free();
    set(&daemon, &json!({ "port": port }));
    let sent = format!(r#"{{"token":"{LOGIN}"}}"#);
    let mut said = String::new();
    for (method, path) in [("POST", "/v1/tokens"), ("DELETE", "/v1/tokens/3f2a9c")] {
        let answer = ask(port, &request(method, path, "", &sent));
        let (status, why) = parts(&answer);
        assert_eq!(status, 403, "{method}");
        assert!(why.contains("pacer.sock"), "{why}");
        said += &answer;
    }
    let wrong = daemon.ask(&request("PUT", "/v1/tokens", "", "{}"));
    assert_eq!(parts(&wrong).0, 405);
    assert!(wrong.contains("Allow: GET, POST"), "{wrong}");

    // The command takes it from the input alone, and says nothing of it.
    let refused = home.run(&format!("tokens add {LOGIN}"));
    assert_eq!(refused.status.code(), Some(1));
    said += &String::from_utf8_lossy(&refused.stderr);

    // Without the code that asks, nothing can be added.
    #[cfg(not(feature = "online"))]
    {
        assert_eq!(daemon.json("/v1/tokens")["canAdd"], false);
        let answer = daemon.ask(&request("POST", "/v1/tokens", "", &sent));
        assert_eq!(parts(&answer).0, 409, "{answer}");
        said += &answer;
    }
    // At the socket, once the daemon has looked at them. Nobody can be reached from a test.
    #[cfg(feature = "online")]
    {
        wait_for("a look at the tokens", || {
            daemon.json("/v1/tokens")["canAdd"] == true
        });
        assert_eq!(daemon.json("/v1/tokens")["tokens"], json!([]));
        let answer = daemon.ask(&request("POST", "/v1/tokens", "", &sent));
        let (status, why) = parts(&answer);
        assert_eq!(status, 502, "{answer}");
        assert!(why.contains("could not be reached"), "{why}");
        said += &answer;
        let gone = daemon.ask(&request("DELETE", "/v1/tokens/3f2a9c", "", ""));
        assert_eq!(parts(&gone).0, 404, "{gone}");

        let output = typed(&home, "tokens add", &format!("{TYPED}\n"));
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let why = String::from_utf8_lossy(&output.stderr);
        assert!(why.contains("Anthropic could not be reached"), "{why}");
        said += &why;
        // Asked with a moment ago.
        let again = typed(&home, "tokens add", TYPED);
        assert!(String::from_utf8_lossy(&again.stderr).contains("five minutes"));
        said += &String::from_utf8_lossy(&again.stderr);
        let listed = home.text("tokens");
        assert!(
            listed.starts_with("The daemon asks with no token now."),
            "{listed}"
        );
    }
    assert!(!said.contains("MARKER"), "{said}");
    let log = log(daemon);
    assert!(!log.contains("MARKER"), "{log}");
}
