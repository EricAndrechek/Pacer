//! What the program in Pacer.app tells its makers. The switches for both are settings, which
//! the app shows, and where nobody turned one it is on. But somebody may have said no to an
//! older app, which only the app knows: until it has carried what its own were into the
//! settings, or said that there was nothing to carry (`PUT /v1/reports/carried`), nothing may
//! leave this computer.

#![cfg(all(unix, feature = "online"))]
// These start the program and wait, and a helper that fails is a failed test.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use common::makers::{Daemon, Makers};
use common::{Home, OPUS, PACER, line, wait_for};
use pacer_online::testing::Reply;
use serde_json::{Value, json};

/// A home with the app in it and nothing yet that Pacer has written.
struct Mac {
    home: Home,
    makers: Makers,
    pacerd: PathBuf,
    /// What people type, which is a link to it.
    pacer: PathBuf,
}

impl Mac {
    fn new(makers: Makers) -> Self {
        let home = Home::new();
        let pacerd = home.path("Acme.app/Contents/MacOS/pacerd");
        common::put_program(Path::new(PACER), &pacerd);
        let pacer = home.path("bin/pacer");
        fs::create_dir_all(pacer.parent().unwrap()).unwrap();
        symlink(&pacerd, &pacer).unwrap();
        let work = [line("2026-12-01T12:00:00.000", "1", OPUS, "/work/acme")];
        home.transcript("-work-acme/s1.jsonl", &work);
        Self {
            home,
            makers,
            pacerd,
            pacer,
        }
    }

    fn of(&self, program: &Path, words: &str) -> Command {
        let mut command = self.makers.command_of(&self.home, program, words);
        command.env("PACER_TEST_APP_VERSION", "1.2.3");
        command
    }

    /// The engine, as the app has macOS start it.
    fn engine(&self) -> Daemon {
        Daemon::answering(self.of(&self.pacerd, "daemon"))
    }

    /// What is answered at the engine's socket, which has to be there, as JSON.
    fn ask(&self, method: &str, path: &str, body: &str) -> Value {
        let answer = self.answer(method, path, body);
        assert!(answer.starts_with("HTTP/1.1 200 OK"), "{path}: {answer}");
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(body).unwrap()
    }

    /// The whole answer, whatever it is.
    fn answer(&self, method: &str, path: &str, body: &str) -> String {
        let mut line = UnixStream::connect(self.home.data().join("pacer.sock")).unwrap();
        let length = body.len();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {length}\r\n\r\n{body}"
        );
        line.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        let _ = line.read_to_string(&mut answer);
        answer
    }

    /// What the app does when one of its switches is turned, or once to carry an older app's.
    fn app_turns(&self, name: &str, on: bool) {
        self.ask(
            "PUT",
            &format!("/v1/settings/telemetry.{name}"),
            &on.to_string(),
        );
    }

    /// What the app says once it has carried its own, or found that it had none.
    fn app_carried(&self) {
        let answer = self.ask("PUT", "/v1/reports/carried", "");
        assert_eq!(answer, json!({ "schemaVersion": 1, "carried": true }));
    }

    /// A command that somebody typed goes wrong.
    fn crash(&self) {
        let mut crashing = self.of(&self.pacer, "usage");
        let ended = crashing.env("PACER_TEST_PANIC", "command").output();
        assert_eq!(ended.unwrap().status.code(), Some(101));
    }

    fn typed(&self, words: &str) -> (Option<i32>, String) {
        let output = self.of(&self.pacer, words).output().unwrap();
        let said = [output.stdout, output.stderr].concat();
        (output.status.code(), String::from_utf8(said).unwrap())
    }

    fn kept(&self, file: &str) -> String {
        fs::read_to_string(self.home.data().join("reports").join(file)).unwrap_or_default()
    }

    /// What waits to be sent, by kind (`crash`, `usage`, …).
    fn waiting(&self) -> Vec<String> {
        let state: Value = serde_json::from_str(&self.kept("state.json")).unwrap_or_default();
        let waiting = state["waiting"].as_array().cloned().unwrap_or_default();
        let kinds = waiting.iter().filter_map(|it| it["message"].as_object());
        kinds.flat_map(|it| it.keys().cloned()).collect()
    }

    /// The settings file, which is in the data folder here.
    fn settings_file(&self) -> PathBuf {
        self.home.data().join("settings.toml")
    }

    /// As long as several looks for something to send take.
    fn is_silent(&self) {
        let before = self.makers.count();
        thread::sleep(Duration::from_millis(700));
        assert_eq!(self.makers.count(), before);
    }
}

#[test]
fn until_the_app_has_carried_its_switches_nothing_is_sent_or_kept() {
    let mac = Mac::new(Makers::new());
    // It falls over at its start, which is what it would tell before anything else.
    let mut falling = mac.of(&mac.pacerd, "daemon");
    falling.env("PACER_TEST_PANIC", "main");
    assert_eq!(Daemon::start(falling).wait_for_its_end(), Some(101));
    let _engine = mac.engine();
    mac.crash();
    mac.is_silent();
    assert_eq!(mac.makers.count(), 0);
    assert_eq!(mac.kept("noted.jsonl") + &mac.kept("noted-1.jsonl"), "");
    let state: Value = serde_json::from_str(&mac.kept("state.json")).unwrap_or_default();
    assert!(state["id"].is_null(), "{state}");
    // What is done is shown, which is that nothing is sent, wherever it is asked.
    let (_, said) = mac.typed("telemetry");
    assert!(said.contains("Usage data: off."), "{said}");
    assert!(
        said.contains("Nothing is sent until Pacer's app has started once"),
        "{said}"
    );
    assert_eq!(mac.typed("config get telemetry.usage").1, "false\n");
    let settings = mac.ask("GET", "/v1/settings/telemetry.crashes", "");
    assert_eq!(settings["value"], json!(false), "{settings}");

    // Nothing to carry: what nobody turned is on, and is not written as if somebody had.
    mac.app_carried();
    wait_for("the first day", || !mac.makers.days().is_empty());
    mac.crash();
    wait_for("the crash", || !mac.makers.crashes().is_empty());
    let (_, said) = mac.typed("telemetry");
    assert!(!said.contains("Nothing is sent until"), "{said}");
    assert_eq!(mac.typed("config get telemetry.usage").1, "true\n");
    assert_eq!(mac.kept("switches.json"), "");
    let usage = mac.ask("GET", "/v1/settings/telemetry.usage", "");
    assert!(usage["saidAt"].is_null(), "{usage}");

    // Whose it is.
    let day = &mac.makers.days()[0]["batch"][0]["properties"];
    assert_eq!(day["installed"], "app");
    assert_eq!(day["app_version"], "1.2.3");
    assert_eq!(day["$lib"], "pacer-core");
    let crashes = mac.makers.crashes();
    assert_eq!(crashes.len(), 1);
    assert_eq!(crashes[0]["tags"]["app_version"], "1.2.3");
    let release = crashes[0]["release"].as_str().unwrap();
    assert!(release.starts_with("pacer-core@"), "{release}");
}

/// Of an older app, where somebody had turned both off.
#[test]
fn both_off_in_an_older_app_and_on_again() {
    let mac = Mac::new(Makers::new());
    let engine = mac.engine();
    mac.app_turns("crashes", false);
    mac.app_turns("usage", false);
    mac.app_carried();
    mac.crash();
    mac.is_silent();
    drop(engine);
    let _engine = mac.engine();
    mac.is_silent();
    assert_eq!(mac.makers.count(), 0);

    mac.app_turns("crashes", true);
    mac.app_turns("usage", true);
    wait_for("the first day", || !mac.makers.days().is_empty());
    // What went wrong while it was off is not told later.
    mac.is_silent();
    assert!(mac.makers.crashes().is_empty());
}

/// Of 0.9, where somebody had turned "Usage data" off and left the other as it was.
#[test]
fn after_an_update_usage_data_stays_off() {
    let mac = Mac::new(Makers::new());
    let _engine = mac.engine();
    mac.app_turns("usage", false);
    mac.app_carried();
    mac.crash();
    wait_for("the crash", || !mac.makers.crashes().is_empty());
    mac.is_silent();
    assert!(mac.makers.days().is_empty());
}

#[test]
fn turned_off_what_waits_is_gone_and_nothing_follows() {
    let mac = Mac::new(Makers::who_say(|| Reply::head("503 Service Unavailable")));
    let engine = mac.engine();
    mac.app_carried();
    mac.crash();
    wait_for("both", || {
        !mac.makers.crashes().is_empty() && !mac.makers.days().is_empty()
    });
    let state = || mac.kept("state.json");
    let who = || serde_json::from_str::<Value>(&state()).unwrap()["id"].clone();
    let before = who();
    assert!(before.is_string());
    // Gone once the engine says it is done, and not at its next look of the settings.
    mac.app_turns("crashes", false);
    mac.app_turns("usage", false);
    let left: Value = serde_json::from_str(&state()).unwrap();
    assert_eq!(left["waiting"], json!([]));
    assert!(left["id"].is_null());
    assert_eq!(
        mac.kept("switches.json"),
        r#"{"crashes":false,"usage":false}"#
    );
    mac.is_silent();
    drop(engine);

    // On again it is somebody new.
    let _engine = mac.engine();
    mac.app_turns("usage", true);
    wait_for("another id", || who().is_string());
    assert_ne!(who(), before);
}

/// "Off" in the app while the store cannot be written, as one that somebody else holds for
/// longer than the engine waits: the engine says so, and sends nothing under it all the same.
/// What waited under it is gone, and at its next start the "no" is stored, though the "yes"
/// it was told before is.
#[test]
fn an_off_that_the_store_refuses_holds_all_the_same() {
    let mac = Mac::new(Makers::who_say(|| Reply::head("503 Service Unavailable")));
    let engine = mac.engine();
    mac.app_turns("usage", true);
    mac.app_carried();
    // Sent and not taken, so that it waits.
    wait_for("a day waiting", || {
        !mac.makers.days().is_empty() && mac.waiting().contains(&"usage".to_owned())
    });

    // Whoever holds it, as the engine does while it writes.
    let writer = fs::File::options()
        .create(true)
        .append(true)
        .open(mac.home.data().join("writer.lock"))
        .unwrap();
    writer.lock().unwrap();
    let days = mac.makers.days().len();
    let answer = mac.answer("PUT", "/v1/settings/telemetry.usage", "false");
    assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
    assert_eq!(
        mac.kept("switches.json"),
        r#"{"crashes":true,"usage":false}"#
    );
    assert!(
        !mac.waiting().contains(&"usage".to_owned()),
        "{:?}",
        mac.waiting()
    );
    mac.is_silent();
    assert_eq!(mac.makers.days().len(), days);
    drop(writer);
    drop(engine);

    let _engine = mac.engine();
    wait_for("the no in the store", || {
        mac.typed("config get telemetry.usage").1 == "false\n"
    });
    let usage = mac.ask("GET", "/v1/settings/telemetry.usage", "");
    assert_eq!(usage["value"], json!(false), "{usage}");
    assert_eq!(
        mac.kept("switches.json"),
        r#"{"crashes":true,"usage":false}"#
    );
}

/// Every install of an app before this one has the copy beside the store, both on, and somebody
/// may have dotfiles that say yes. Until the app has carried its own, both are off all the same,
/// and nothing is sent: the app may know of a "no". It does, of usage data, and that holds, in
/// the file too.
#[test]
fn a_copy_and_a_file_that_say_yes_wait_for_the_app() {
    let mac = Mac::new(Makers::new());
    let reports = mac.home.data().join("reports");
    fs::create_dir_all(&reports).unwrap();
    fs::write(
        reports.join("switches.json"),
        r#"{"crashes":true,"usage":true}"#,
    )
    .unwrap();
    fs::write(mac.settings_file(), "[telemetry]\nusage = true\n").unwrap();
    let _engine = mac.engine();
    // Once the engine has looked at the file, which it has when it says where it is.
    wait_for("a look at the file", || {
        mac.ask("GET", "/v1/settings", "")["file"]["path"].is_string()
    });
    for name in ["crashes", "usage"] {
        let setting = mac.ask("GET", &format!("/v1/settings/telemetry.{name}"), "");
        assert_eq!(setting["value"], json!(false), "{setting}");
        let (_, said) = mac.typed(&format!("config get telemetry.{name}"));
        assert_eq!(said, "false\n", "{name}");
    }
    mac.crash();
    mac.is_silent();
    assert_eq!(mac.makers.count(), 0);

    // The app had a "no" to usage data.
    mac.app_turns("usage", false);
    mac.app_carried();
    mac.crash();
    wait_for("the crash", || !mac.makers.crashes().is_empty());
    mac.is_silent();
    assert!(mac.makers.days().is_empty());
    assert_eq!(
        mac.kept("switches.json"),
        r#"{"crashes":true,"usage":false}"#
    );
    wait_for("the no in the file", || {
        fs::read_to_string(mac.settings_file()).is_ok_and(|text| text.contains("usage = false"))
    });
    let text = fs::read_to_string(mac.settings_file()).unwrap();
    assert!(!text.contains("usage = true"), "{text}");
}

/// They are settings, which the app follows: what is turned at a terminal is turned there.
#[test]
fn at_a_terminal_the_switches_are_the_apps_too() {
    let mac = Mac::new(Makers::new());
    // One that takes what was noted only as it starts: else it takes it every 50 ms in a test,
    // and what is read here would be whatever was left.
    let mut engine = mac.of(&mac.pacerd, "daemon");
    engine.env("PACER_TEST_GLANCE_MS", "600000");
    let _engine = Daemon::answering(engine);
    mac.app_carried();
    // What the app does is not what somebody used.
    assert_eq!(mac.kept("noted.jsonl"), "");
    for (words, kept, said) in [
        ("off", r#"{"crashes":false,"usage":false}"#, "false\n"),
        ("usage on", r#"{"crashes":false,"usage":true}"#, "true\n"),
    ] {
        let (code, typed) = mac.typed(&format!("telemetry {words}"));
        assert_eq!(code, Some(0), "{words}: {typed}");
        assert_eq!(mac.kept("switches.json"), kept, "{words}");
        let (_, value) = mac.typed("config get telemetry.usage");
        assert_eq!(value, said, "{words}");
    }
    // By its own name too, which is how the skill for agents finds it without the link.
    let mut other = mac.of(&mac.pacerd, "telemetry crashes on");
    assert_eq!(other.output().unwrap().status.code(), Some(0));
    assert_eq!(
        mac.kept("switches.json"),
        r#"{"crashes":true,"usage":true}"#
    );
    let (code, said) = mac.typed("telemetry");
    assert_eq!(code, Some(0));
    assert!(mac.kept("noted.jsonl").contains("telemetry"));
    assert!(said.contains("Usage data: on."), "{said}");
    assert!(
        said.contains("in the app's Settings, under Privacy"),
        "{said}"
    );
    assert!(
        said.contains("`pacer telemetry off`\nturns both off there too"),
        "{said}"
    );
}
