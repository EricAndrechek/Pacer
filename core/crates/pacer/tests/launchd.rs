//! `pacer setup` with a service, as on a Mac: that it comes, runs, is renewed and goes, and what
//! doctor says of it. With a `launchctl` of the tests' own (`launchctl` beside this), which
//! really starts what the file names.

// These tests start the program, and a helper that fails is a failed test.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]
#![cfg(target_os = "macos")]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

use common::{Home, PACER, put_program, wait_for};

const LABEL: &str = "com.ericandrechek.pacer.core";
/// The app's own, which setup neither adds nor takes away.
const OF_THE_APP: &str = "com.ericandrechek.pacer.engine";
const YES: &str = "setup --yes";
const REMOVE: &str = "setup --remove --yes";

/// Setup takes the first port that is free, and the service opens it a moment later. Two tests
/// at a time could both find the same one free, and the one that comes too late moves to
/// another when it is set up again.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// A home with a launchd of its own, in which no service outlives the test.
struct Mac {
    home: Home,
    program: PathBuf,
    /// Let go last, when the service has ended.
    _alone: MutexGuard<'static, ()>,
}

impl Mac {
    fn new() -> Self {
        // A test that failed has ended its service too.
        let alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        Self {
            home: home_with_launchctl(),
            program: PACER.into(),
            _alone: alone,
        }
    }

    fn command(&self, line: &str) -> Command {
        let mut command = self.home.command_of(&self.program, line);
        command
            .env("PACER_SETUP_ONLY_IN", self.home.path(""))
            .env("PATH", self.path(""));
        command
    }

    /// Nothing of whoever runs the tests is in it, with `first` in front.
    fn path(&self, first: &str) -> String {
        format!("{first}{}", path_of(&self.home))
    }

    fn run(&self, line: &str) -> (Option<i32>, String) {
        said(&self.command(line).output().unwrap())
    }

    fn text(&self, line: &str) -> String {
        common::answer(&self.command(line).output().unwrap())
    }

    fn launchctl(&self, word: &str, label: &str) -> Output {
        let id = Command::new("id").arg("-u").output().unwrap();
        let id = String::from_utf8(id.stdout).unwrap();
        let mut command = Command::new(self.home.path("bin/launchctl"));
        command.args([word, &format!("gui/{}/{label}", id.trim())]);
        command.output().unwrap()
    }

    fn shown(&self) -> Option<String> {
        self.shown_of(LABEL)
    }

    fn shown_of(&self, label: &str) -> Option<String> {
        let shown = self.launchctl("print", label);
        let is_there = shown.status.success();
        is_there.then(|| String::from_utf8(shown.stdout).unwrap())
    }

    fn bootstrap(&self, plist: &Path) {
        let mut command = Command::new(self.home.path("bin/launchctl"));
        command.arg("bootstrap").arg("gui/501").arg(plist);
        assert!(command.status().unwrap().success());
    }

    /// Has the engine of an app run as a login agent, as macOS does once that was opened.
    fn install_app(&self) {
        let program = self.home.path("Acme.app/Contents/MacOS/pacerd");
        put_program(Path::new(PACER), &program);
        let (data, log) = (self.home.data(), self.home.path("Acme.app/log"));
        let text = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
             <key>Label</key><string>{OF_THE_APP}</string>\
             <key>ProgramArguments</key><array><string>{}</string><string>daemon</string></array>\
             <key>EnvironmentVariables</key><dict>\
             <key>PACER_DATA_DIR</key><string>{}</string></dict>\
             <key>StandardErrorPath</key><string>{}</string></dict></plist>\n",
            program.display(),
            data.display(),
            log.display(),
        );
        let plist = self.home.path("Acme.app/Contents/engine.plist");
        fs::write(&plist, text).unwrap();
        self.bootstrap(&plist);
        wait_for("the app's engine", || self.is_in_own_home(OF_THE_APP));
        wait_for("its answer", || self.doctor()[0].0 == "ok");
    }

    /// Whether the service is in the home of the test, and not in that of whoever
    /// runs it, whose transcripts and logins it would take for its own.
    fn is_in_own_home(&self, label: &str) -> bool {
        let shown = self.shown_of(label).unwrap_or_default();
        let process = shown.lines().find_map(|it| it.strip_prefix("\tpid = "));
        let mut ps = Command::new("ps");
        ps.args(["-Eww", "-o", "command=", "-p", process.unwrap_or("0")]);
        let (_, runs) = said(&ps.output().unwrap());
        let bin = self.home.path("bin");
        runs.contains(&format!("HOME={} ", bin.parent().unwrap().display()))
    }

    /// The process of the service.
    fn process(&self) -> String {
        let shown = self.shown().unwrap();
        let mut lines = shown.lines().filter_map(|it| it.strip_prefix("\tpid = "));
        lines.next().unwrap().to_owned()
    }

    fn agents(&self) -> PathBuf {
        self.home.path("Library/LaunchAgents")
    }

    fn plist(&self) -> PathBuf {
        self.agents().join(format!("{LABEL}.plist"))
    }

    /// What doctor says of the service, each with what to type.
    fn doctor(&self) -> Vec<(String, String, Vec<String>)> {
        let output = self.command("doctor --json").output().unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let checks = report["checks"].as_array().unwrap().iter();
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let of = |check: &Value| {
            let run = check["run"].as_array().into_iter().flatten();
            let run = run.map(text).collect();
            (text(&check["state"]), text(&check["text"]), run)
        };
        checks
            .filter(|check| check["about"] == "daemon")
            .map(of)
            .collect()
    }

    /// What somebody has in their home, without what the tests put there.
    fn all(&self) -> Vec<(PathBuf, u32, Vec<u8>)> {
        let mut all = vec![];
        let mut folders = vec![self.home.path("")];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path == self.home.path("bin") {
                    continue;
                }
                let mode = entry.metadata().unwrap().permissions().mode();
                if path.is_dir() {
                    folders.push(path.clone());
                }
                let text = fs::read(&path).unwrap_or_default();
                all.push((path, mode, text));
            }
        }
        all.sort();
        all
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        for label in [LABEL, OF_THE_APP] {
            self.launchctl("bootout", label);
            wait_for("the end of the service", || self.shown_of(label).is_none());
        }
    }
}

fn home_with_launchctl() -> Home {
    let home = Home::new();
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/launchctl");
    put_program(&fake, &home.path("bin/launchctl"));
    home
}

fn path_of(home: &Home) -> String {
    format!(
        "{}:/usr/bin:/bin:/usr/sbin:/sbin",
        home.path("bin").display()
    )
}

fn said(output: &Output) -> (Option<i32>, String) {
    let text = [&output.stdout[..], &output.stderr].concat();
    (output.status.code(), String::from_utf8(text).unwrap())
}

/// As the system reads it, and not as it looks to us.
fn of_plist(file: &Path, key: &str) -> String {
    let mut command = Command::new("plutil");
    command.args(["-extract", key, "raw", "-o", "-"]).arg(file);
    let output = command.output().unwrap();
    assert!(output.status.success(), "{key}");
    let text = String::from_utf8(output.stdout).unwrap();
    text.trim_end().to_owned()
}

#[test]
fn it_comes_runs_and_goes_and_every_byte_is_as_before() {
    for has_agents in [true, false] {
        let mac = Mac::new();
        fs::create_dir_all(mac.home.path(".claude")).unwrap();
        fs::create_dir(mac.home.path("Library")).unwrap();
        fs::write(mac.home.path(".claude/settings.json"), "{\"a\": 1}").unwrap();
        if has_agents {
            fs::create_dir(mac.agents()).unwrap();
            fs::write(mac.agents().join("com.example.acme.plist"), "theirs").unwrap();
        }
        let before = mac.all();
        // What XML has signs for, and a shell.
        let data = mac.home.path("a & b's <c>");
        let of = |line: &str| {
            let mut command = mac.command(line);
            command.env("PACER_DATA_DIR", &data);
            common::answer(&command.output().unwrap())
        };

        let said = of(YES);
        let add = format!("  Add a background service, ~/Library/LaunchAgents/{LABEL}.plist\n");
        assert!(said.contains(&add), "{said}");
        assert!(said.contains("\nDone."), "{said}");
        let plist = mac.plist();
        let mode = fs::metadata(&plist).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(of_plist(&plist, "ProgramArguments.3"), PACER);
        let data_text = data.to_str().unwrap();
        let named = of_plist(&plist, "EnvironmentVariables.PACER_DATA_DIR");
        assert_eq!(named, data_text);
        let log = data.join("daemon.log");
        assert_eq!(of_plist(&plist, "StandardErrorPath"), log.to_str().unwrap());
        assert!(
            fs::read_to_string(&log)
                .unwrap()
                .starts_with("Answering at ")
        );
        let settings = fs::read_to_string(mac.home.path(".claude/settings.json")).unwrap();
        assert!(
            settings.contains("OTEL_LOGS_EXPORTER"),
            "it listens: {settings}"
        );

        // A shell that says nothing of the folder finds it, and has nothing to do.
        let process = mac.process();
        let mut again = mac.command(YES);
        let again = again.env_remove("PACER_DATA_DIR").output().unwrap();
        let again = common::answer(&again);
        assert!(again.contains("nothing had to be changed"), "{again}");
        assert_eq!(mac.process(), process);

        let said = of(REMOVE);
        assert!(said.contains("Everything is as it was"), "{said}");
        assert!(mac.shown().is_none());
        assert!(!log.exists());
        // The history is made by the service, and stays.
        assert!(said.contains("Your history stays in"), "{said}");
        fs::remove_dir_all(&data).unwrap();
        assert_eq!(mac.all(), before, "{has_agents}");
    }
}

#[test]
fn a_changed_file_is_read_also_where_setup_was_ended_in_between() {
    for moment in ["record", "let go", "service"] {
        let mac = Mac::new();
        mac.text(YES);
        let mut dies = mac.command(YES);
        dies.env("TZ", "Europe/Berlin");
        dies.env("PACER_TEST_END_AT", moment);
        assert_eq!(dies.output().unwrap().status.code(), None, "{moment}");

        let mut again = mac.command(YES);
        again.env("TZ", "Europe/Berlin");
        common::answer(&again.output().unwrap());
        let zone = of_plist(&mac.plist(), "EnvironmentVariables.TZ");
        assert_eq!(zone, "Europe/Berlin", "{moment}");
        let process = mac.process();
        let mut ps = Command::new("ps");
        ps.args(["-Eww", "-o", "command=", "-p", &process]);
        let (_, runs) = said(&ps.output().unwrap());
        assert!(runs.contains("TZ=Europe/Berlin"), "{moment}: {runs}");
        let doctor = mac.doctor();
        assert_eq!(doctor[0].0, "ok", "{moment}: {doctor:?}");
    }
}

#[test]
fn doctor_says_how_the_service_is_and_setup_mends_it() {
    let mut mac = Mac::new();
    // A copy, to be taken away.
    mac.program = mac.home.path("Acme/pacer");
    put_program(Path::new(PACER), &mac.program);
    let none = mac.doctor();
    assert!(none[0].1.starts_with("No background service."), "{none:?}");
    mac.text(YES);
    assert_eq!(mac.doctor()[0].0, "ok");

    // Turned off by hand. It runs until it is ended.
    mac.launchctl("disable", LABEL);
    let off = mac.doctor();
    let says = "It does not start by itself.".to_owned();
    let what = ("todo".to_owned(), says, vec!["pacer setup".to_owned()]);
    assert!(off.contains(&what), "{off:?}");
    mac.text(YES);
    assert_eq!(mac.doctor().len(), 1);

    // Its program is gone.
    let aside = mac.home.path("Acme/aside");
    fs::rename(&mac.program, &aside).unwrap();
    let gone = std::mem::replace(&mut mac.program, aside.clone());
    Command::new("kill").arg(mac.process()).status().unwrap();
    wait_for("the program to be missed", || {
        mac.shown().unwrap().contains("last exit code = 66")
    });
    let missing = mac.doctor();
    assert_eq!(
        missing[0].1,
        "It is not running (its program cannot be started). Commands work without it."
    );
    assert_eq!(missing[0].2, ["pacer setup"]);
    mac.text(YES);
    assert_eq!(
        of_plist(&mac.plist(), "ProgramArguments.3"),
        aside.to_str().unwrap()
    );
    assert_eq!(mac.doctor()[0].0, "ok");
    assert!(!gone.exists());

    // Somebody took it out of launchd.
    mac.launchctl("bootout", LABEL);
    wait_for("the end of the service", || mac.shown().is_none());
    let out = mac.doctor();
    assert!(out[0].1.starts_with("Its service is gone."), "{out:?}");
    mac.text(YES);
    assert_eq!(mac.doctor()[0].0, "ok");
}

/// launchd counts every start.
#[test]
fn doctor_tells_of_ends_that_nobody_meant() {
    let mac = Mac::new();
    mac.text(YES);
    let end = |how: &str| {
        let before = mac.process();
        let mut kill = Command::new("kill");
        kill.arg(how).arg(&before).status().unwrap();
        wait_for("the next start", || {
            let shown = mac.shown().unwrap();
            shown.contains("\tpid = ") && !shown.contains(&format!("\tpid = {before}\n"))
        });
        wait_for("its answer", || mac.doctor()[0].0 == "ok");
    };
    for _ in 0..6 {
        end("-TERM");
    }
    assert_eq!(mac.doctor().len(), 1, "{:?}", mac.doctor());
    for _ in 0..5 {
        end("-KILL");
    }
    let doctor = mac.doctor();
    assert_eq!(doctor[1].0, "todo", "{doctor:?}");
    assert_eq!(
        doctor[1].1,
        "It ended 5 times in the last day, and nobody had asked it to."
    );
    assert!(doctor[1].2[0].contains("daemon.log"), "{doctor:?}");
}

#[test]
fn another_daemon_in_the_folder_is_said_and_where_the_log_is() {
    let mac = Mac::new();
    let by_hand = common::Daemon::started(mac.command("daemon"), &mac.home);
    let (code, said) = mac.run(YES);
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("The background service ended: A daemon runs already for ~/data."),
        "{said}"
    );
    assert!(
        said.contains("  tail -n 20 \"$HOME\"/data/daemon.log\n"),
        "{said}"
    );
    drop(by_hand);
    // It is started again and again, until it can be.
    wait_for("the service", || mac.doctor()[0].0 == "ok");
}

#[test]
fn a_service_of_that_name_from_elsewhere_stays() {
    let mac = Mac::new();
    let other = mac.home.path("other.plist");
    let text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
         <key>Label</key><string>{LABEL}</string>\
         <key>ProgramArguments</key><array><string>/bin/sleep</string><string>60</string></array>\
         <key>StandardErrorPath</key><string>/dev/null</string></dict></plist>\n"
    );
    fs::write(&other, text).unwrap();
    mac.bootstrap(&other);
    wait_for("the other one", || {
        mac.shown().unwrap().contains("\tpid = ")
    });
    let process = mac.process();

    let (code, said) = mac.run(YES);
    assert_eq!(code, Some(2), "{said}");
    assert!(
        said.contains("could not be started: there is one of that name already, from"),
        "{said}"
    );
    assert!(!mac.plist().exists());
    let (code, said) = mac.run(REMOVE);
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(mac.process(), process);
}

#[test]
fn a_program_in_an_app_leaves_the_service_to_it() {
    let mut mac = Mac::new();
    mac.program = mac.home.path("Acme.app/Contents/MacOS/pacer");
    put_program(Path::new(PACER), &mac.program);
    let text = mac.text(YES);
    assert!(text.contains("this program is part of an app"), "{text}");
    assert!(!mac.agents().exists() && mac.shown().is_none());
    assert!(mac.home.path(".claude/settings.json").exists());
    let doctor = mac.doctor();
    assert!(doctor[0].1.contains("The app that"), "{doctor:?}");

    // As people type it: a link to it that the shell finds.
    let link = mac.home.path("bin/pacer");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&mac.program, &link).unwrap();
    let path = mac.path(&format!("{}:", mac.home.path("bin").display()));
    mac.program = link;
    let (code, text) = said(&mac.command(YES).env("PATH", &path).output().unwrap());
    assert_eq!(code, Some(0), "{text}");
    assert!(!mac.agents().exists() && mac.shown().is_none(), "{text}");
}

/// Two for one folder cannot be: the second would be started every ten seconds for ever.
#[test]
fn beside_the_engine_of_an_app_there_is_no_service() {
    let mac = Mac::new();
    fs::create_dir(mac.home.path("Library")).unwrap();
    mac.install_app();
    let text = mac.text(YES);
    assert!(
        text.contains("Pacer.app counts in the background already"),
        "{text}"
    );
    assert!(!text.contains("The service asks"), "{text}");
    assert!(text.contains("\nDone."), "{text}");
    assert!(!mac.agents().exists() && mac.shown().is_none());
    assert!(mac.home.path(".claude/settings.json").exists());
    assert_eq!(mac.doctor().len(), 1, "{:?}", mac.doctor());

    // For a folder that the app's engine does not keep there is one.
    let own = |line: &str| {
        let mut command = mac.command(line);
        command.env("PACER_DATA_DIR", mac.home.path("own"));
        said(&command.output().unwrap()).1
    };
    let text = own("setup");
    assert!(text.contains("  Add a background service, "), "{text}");

    let says = "“Keep counting in the background” in the app's Settings.";
    for again in [false, true] {
        let (_, text) = mac.run(REMOVE);
        assert!(text.contains(says), "{text}");
        assert_eq!(text.contains("nothing to take back"), again, "{text}");
        assert!(mac.shown_of(OF_THE_APP).is_some());
    }
}

/// As where setup ran before the app came, or the app's part was off for a while.
#[test]
fn a_service_that_an_app_keeps_from_running_is_taken_away() {
    let mac = Mac::new();
    fs::create_dir(mac.home.path("Library")).unwrap();
    mac.text(YES);
    mac.launchctl("bootout", LABEL);
    wait_for("the end of the service", || mac.shown().is_none());
    mac.install_app();
    mac.bootstrap(&mac.plist());

    let says = |check: &(String, String, Vec<String>)| {
        check.1.contains("started again every ten seconds") && check.2 == ["pacer setup"]
    };
    wait_for("doctor to see it", || mac.doctor().iter().any(says));
    let text = mac.text(YES);
    assert!(
        text.contains("  Take the background service away, ~/Library/LaunchAgents/"),
        "{text}"
    );
    assert!(text.contains("\nDone."), "{text}");
    assert!(!mac.agents().exists() && mac.shown().is_none());
    assert!(mac.shown_of(OF_THE_APP).is_some());
    assert_eq!(mac.doctor().len(), 1, "{:?}", mac.doctor());
    let again = mac.text(YES);
    assert!(again.contains("nothing had to be changed"), "{again}");
}

#[test]
fn where_pacer_is_another_program_it_stays_and_this_one_is_called_by_its_path() {
    let mut mac = Mac::new();
    mac.program = mac.home.path("Acme/pacer");
    put_program(Path::new(PACER), &mac.program);
    let other = mac.home.path("app/pacer");
    fs::create_dir(mac.home.path("app")).unwrap();
    fs::write(&other, "#!/bin/sh\nexit 9\n").unwrap();
    let path = mac.path(&format!("{}:", mac.home.path("app").display()));
    let of = |line: &str| {
        let mut command = mac.command(line);
        said(&command.env("PATH", &path).output().unwrap())
    };

    let (code, text) = of(YES);
    assert_eq!(code, Some(0), "{text}");
    for part in [
        "`pacer` is another program here, ~/app/pacer, and stays it.\n",
        "\n  ~/Acme/pacer\n",
        "\n  ~/Acme/pacer doctor    whether",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    assert!(
        !text.contains("pauses Claude"),
        "its own would be asked: {text}"
    );
    assert_eq!(fs::read(&other).unwrap(), b"#!/bin/sh\nexit 9\n");
    assert!(!mac.home.path(".local").exists(), "no link");
    fs::remove_dir_all(mac.home.path("data/plugins")).unwrap();
    let (_, text) = of("doctor");
    assert!(text.contains("> ~/Acme/pacer setup\n"), "{text}");
    assert!(
        text.contains("is another program here, ~/app/pacer."),
        "{text}"
    );
}

/// launchd takes a file from anywhere, so a build that is being tried out, and finds the real
/// `launchctl`, would start its service for whoever tries it. Here a second one stands in for
/// that.
#[test]
fn a_build_for_development_leaves_the_launchd_of_its_person_alone() {
    let (mac, real) = (Mac::new(), home_with_launchctl());
    for line in [YES, "doctor", REMOVE] {
        let mut command = mac.command(line);
        let (code, said) = said(&command.env("PATH", path_of(&real)).output().unwrap());
        assert_eq!(code, Some(0), "{line}: {said}");
        assert!(!said.contains("Add a background service"), "{said}");
        assert!(!mac.agents().exists());
    }
    assert!(!real.path("bin/launchd").exists(), "nobody asked it");
}

/// A test that is killed has no bootout: the loop of its service, which starts the daemon again
/// for ever, ends with the folder it is in, as when the home was removed.
#[test]
fn a_service_ends_with_its_folder_though_nobody_took_it_out() {
    let mac = Mac::new();
    mac.install_app();
    let service = mac.home.path("bin/launchd").join(OF_THE_APP);
    let loop_runs = |pid: &str| {
        let ps = Command::new("ps")
            .args(["-p", pid, "-o", "command="])
            .output()
            .unwrap();
        String::from_utf8_lossy(&ps.stdout).contains("keep")
    };
    let process = |name: &str| fs::read_to_string(service.join(name)).ok();
    let daemon = process("pid").unwrap();
    // The loop is the one that has the daemon as its child.
    let ps = Command::new("ps")
        .args(["-p", daemon.trim(), "-o", "ppid="])
        .output()
        .unwrap();
    let parent = String::from_utf8(ps.stdout).unwrap().trim().to_owned();
    assert!(loop_runs(&parent), "no loop of the service at {parent}");

    // As a killed test leaves it: no `ending`, and no home for the service to be in.
    fs::remove_dir_all(&service).unwrap();
    let start = Instant::now();
    while loop_runs(&parent) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "the loop of the service still runs ({parent}) after its folder is gone"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let gone = Command::new("kill")
        .args(["-0", daemon.trim()])
        .status()
        .unwrap();
    assert!(!gone.success(), "the daemon {daemon} still runs");
}
