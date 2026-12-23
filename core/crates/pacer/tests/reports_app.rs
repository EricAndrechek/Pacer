//! What the program in Pacer.app tells its makers. The switches for both are settings, which
//! the app shows; an app before that said at each of its starts what they are, as `pacerd
//! telemetry usage off`. Until something has said them once, nothing may leave this computer.

#![cfg(all(unix, feature = "online"))]
// These start the program and wait, and a helper that fails is a failed test.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::os::unix::fs::symlink;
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

    /// What the app does with each of its switches.
    fn app_says(&self, words: &str) {
        let mut command = self.of(&self.pacerd, &format!("telemetry {words}"));
        command.env("PACER_ASKED_BY", "app");
        common::answer(&command.output().unwrap());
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

    /// As long as several looks for something to send take.
    fn is_silent(&self) {
        let before = self.makers.count();
        thread::sleep(Duration::from_millis(700));
        assert_eq!(self.makers.count(), before);
    }
}

#[test]
fn until_the_app_has_spoken_nothing_is_sent_or_kept() {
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
    let (_, said) = mac.typed("telemetry");
    assert!(said.contains("Usage data: off."), "{said}");
    assert!(
        said.contains("Nothing is sent until Pacer's app has said once"),
        "{said}"
    );

    // The first word of one that is on, while the engine runs.
    mac.app_says("crashes on");
    assert_eq!(
        mac.kept("switches.json"),
        r#"{"crashes":true,"usage":false}"#
    );
    mac.is_silent();
    mac.app_says("usage on");
    wait_for("the first day", || !mac.makers.days().is_empty());
    mac.crash();
    wait_for("the crash", || !mac.makers.crashes().is_empty());
    let (_, said) = mac.typed("telemetry");
    assert!(!said.contains("Nothing is sent until"), "{said}");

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

#[test]
fn both_off_before_the_first_start_and_on_again() {
    let mac = Mac::new(Makers::new());
    mac.app_says("crashes off");
    mac.app_says("usage off");
    let engine = mac.engine();
    mac.crash();
    mac.is_silent();
    drop(engine);
    let _engine = mac.engine();
    mac.is_silent();
    assert_eq!(mac.makers.count(), 0);

    mac.app_says("crashes on");
    mac.app_says("usage on");
    wait_for("the first day", || !mac.makers.days().is_empty());
    // What went wrong while it was off is not told later.
    mac.is_silent();
    assert!(mac.makers.crashes().is_empty());
}

/// Of 0.9, where somebody had turned "Usage data" off and left the other on.
#[test]
fn after_an_update_usage_data_stays_off() {
    for is_running in [false, true] {
        let mac = Mac::new(Makers::new());
        let first = is_running.then(|| mac.engine());
        mac.app_says("usage off");
        mac.app_says("crashes on");
        let _engine = first.unwrap_or_else(|| mac.engine());
        mac.crash();
        wait_for("the crash", || !mac.makers.crashes().is_empty());
        mac.is_silent();
        assert!(mac.makers.days().is_empty());
    }
}

#[test]
fn turned_off_what_waits_is_gone_and_nothing_follows() {
    let mac = Mac::new(Makers::who_say(|| Reply::head("503 Service Unavailable")));
    mac.app_says("crashes on");
    mac.app_says("usage on");
    let engine = mac.engine();
    mac.crash();
    wait_for("both", || {
        !mac.makers.crashes().is_empty() && !mac.makers.days().is_empty()
    });
    let state = || mac.kept("state.json");
    let who = || serde_json::from_str::<Value>(&state()).unwrap()["id"].clone();
    let before = who();
    assert!(before.is_string());
    mac.app_says("crashes off");
    mac.app_says("usage off");
    let left: Value = serde_json::from_str(&state()).unwrap();
    assert_eq!(left["waiting"], json!([]));
    assert!(left["id"].is_null());
    mac.is_silent();
    drop(engine);

    // On again it is somebody new.
    mac.app_says("usage on");
    let _engine = mac.engine();
    wait_for("another id", || who().is_string());
    assert_ne!(who(), before);
}

/// They are settings, which the app follows: what is turned at a terminal is turned there.
#[test]
fn at_a_terminal_the_switches_are_the_apps_too() {
    let mac = Mac::new(Makers::new());
    let _engine = mac.engine();
    mac.app_says("crashes on");
    mac.app_says("usage on");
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
