//! A wait and an update of Pacer: it goes on as the new program, in the same process, where the
//! daemon runs that. By the real programs. That it ends as it would have, whatever it waits for
//! and whenever the update comes, is held by the cases of `src/gate/tests`, which run once more
//! with an update before each look.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{SystemTime, UNIX_EPOCH};

use common::{Daemon, Home, PACER, many, put_program, wait_for};
use serde_json::json;

const HOUR: i64 = 3_600;

/// In seconds.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(now.as_secs()).unwrap()
}

/// What the plugin passed on of an answer `ago` seconds before now.
fn answer(home: &Home, ago: i64, percent: i64, resets: i64) {
    let message = json!({
        "v": 1, "at": (now() - ago) * 1000, "session": "s1", "client": "2.1.353",
        "account": "acme", "model": "claude-opus-5-5", "status": 200,
        "limits": {
            "unified-status": "allowed",
            "unified-5h-utilization": (percent as f64 / 100.0).to_string(),
            "unified-5h-reset": resets.to_string(),
            "unified-7d-utilization": "0.2",
            "unified-7d-reset": (now() + 72 * HOUR).to_string(),
        },
    });
    let file = home.data().join(format!("inbox/plugin-{percent}.json"));
    fs::write(file, message.to_string()).unwrap();
}

/// Which file that is, as the system numbers it.
fn number(path: &Path) -> u64 {
    fs::metadata(path).unwrap().ino()
}

/// Puts a new file at `at`, as an update does, and says which it is.
fn install(at: &Path) -> u64 {
    let new = at.with_extension("new");
    put_program(Path::new(PACER), &new);
    fs::rename(new, at).unwrap();
    number(at)
}

/// A home with a program of its own, whose 5h limit is full.
fn at_the_limit() -> (Home, PathBuf, Daemon) {
    let home = Home::new();
    fs::create_dir_all(home.data().join("inbox")).unwrap();
    home.transcript("acme/s1.jsonl", &many(0..3));
    // Before what comes next: of two at one instant the higher counts.
    answer(&home, 2, 99, now() + 2 * HOUR);
    let program = home.path("bin/pacer");
    install(&program);
    let daemon = daemon_of(&program, &home, 99);
    (home, program, daemon)
}

/// One that has the limit at `percent`.
fn daemon_of(program: &Path, home: &Home, percent: i64) -> Daemon {
    let daemon = Daemon::of(program, home);
    let is_at = format!("\"usedPercent\" : {percent}");
    daemon.wait_until_up_to_date();
    wait_for("the reading", || {
        daemon.get("/v1/snapshot").contains(&is_at)
    });
    daemon
}

/// `pacer wait`, with a verdict on file and an output of its own.
struct Wait {
    child: Child,
    files: PathBuf,
}

impl Wait {
    fn start(home: &Home, program: &Path, name: &str, line: &str, began: Option<i64>) -> Self {
        let files = home.path(name);
        fs::create_dir_all(&files).unwrap();
        let mut command = home.command_of(program, line);
        let to = |file: &str| fs::File::create(files.join(file)).unwrap();
        command
            .env("PACE_STATE", files.join("state.json"))
            // The daemon is asked for as long as a busy machine takes to answer.
            .env("PACER_TEST_LOOK_PATIENCE_MS", "10000")
            .env("PACER_TEST_STORE_COUNTS", files.join("store"))
            .stdout(to("out"))
            .stderr(to("err"));
        if let Some(began) = began {
            command.env("PACE_BEGAN", (began * 1000).to_string());
        }
        let child = command.spawn().unwrap();
        let wait = Self { child, files };
        wait_for("its pause", || wait.read("state.json").contains("paused"));
        wait
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.files.join(file)).unwrap_or_default()
    }

    /// What it asked of a store of its own so far, in this program or the one before.
    fn asked_a_store(&self) -> usize {
        self.read("store").lines().count()
    }

    /// The number of the file that its process runs.
    fn runs(&self) -> u64 {
        let pid = self.child.id();
        if cfg!(target_os = "linux") {
            return number(Path::new(&format!("/proc/{pid}/exe")));
        }
        // Its own file is the first that a Mac tells of.
        let told = lsof(pid, &["-a", "-d", "txt", "-Fi"]);
        let node = told.lines().find_map(|line| line.strip_prefix('i'));
        node.map_or(0, |node| node.parse().unwrap())
    }

    /// The files that it has open, but for sockets and what is in memory.
    fn has_open(&self) -> Vec<String> {
        let pid = self.child.id();
        let all: Vec<String> = if cfg!(target_os = "linux") {
            let open = fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten();
            let to = open.filter_map(|open| fs::read_link(open.path()).ok());
            to.map(|to| to.display().to_string()).collect()
        } else {
            let told = lsof(pid, &["-a", "-d", "0-999", "-Fn"]);
            let names = told.lines().filter_map(|line| line.strip_prefix('n'));
            names.map(str::to_owned).collect()
        };
        let mut files: Vec<_> = all.into_iter().filter(|it| it.starts_with('/')).collect();
        files.sort();
        files
    }

    /// Waits for its end, and says how it ended and what it said.
    fn ends(mut self) -> (Option<i32>, String, String) {
        let mut ended = None;
        wait_for("its end", || {
            ended = self.child.try_wait().unwrap();
            ended.is_some()
        });
        (ended.unwrap().code(), self.read("out"), self.read("err"))
    }
}

impl Drop for Wait {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn lsof(pid: u32, words: &[&str]) -> String {
    let mut lsof = Command::new("/usr/sbin/lsof");
    let told = lsof.args(["-w", "-p", &pid.to_string()]).args(words);
    String::from_utf8(told.output().unwrap().stdout).unwrap()
}

/// How often the daemon was asked for a look.
fn looks(daemon: &Daemon) -> u64 {
    let asked = &daemon.json("/")["requests"]["socket"]["/v1/look"];
    asked.as_u64().unwrap_or(0)
}

/// By the names that an older wait asks for them with, which is no part of this build: what is
/// asked and these two fields are kept for good (`core/docs/api.md`, `/v1/look`).
#[test]
fn a_daemon_says_which_files_it_runs_and_keeps_as_the_first_version_reads_it() {
    let (home, program, daemon) = at_the_limit();
    let files = |path: &Path| {
        let file = fs::metadata(path).unwrap();
        json!([file.dev(), file.ino()])
    };
    let said = daemon.json("/v1/look?only=mark");
    assert_eq!(said["program"], files(&program));
    assert_eq!(said["file"], files(&home.data().join("store.sqlite")));
}

#[test]
fn a_wait_goes_on_as_the_build_that_took_the_place_of_its_own() {
    let (home, program, daemon) = at_the_limit();
    let old = number(&program);
    let wait = |name: &str, line: &str, began| Wait::start(&home, &program, name, line, began);
    let plain = wait("plain", "wait --interval 5", None);
    let line = "wait --through-next-pause --end-with-parent --interval 5";
    let armed = wait("armed", line, None);
    // Of a run that has to say whose its login is: it asks the store for each look, and is a wait
    // of an old build all the same.
    let of_a_run = wait("run", "wait --interval 5", Some(now()));
    let waits = [&plain, &armed, &of_a_run];
    assert_eq!(waits.map(Wait::runs), [old; 3]);

    let new = install(&program);
    drop(daemon);
    let daemon = daemon_of(&program, &home, 99);
    assert_ne!(old, new);
    wait_for("the waits to go on as the new program", || {
        waits.map(Wait::runs) == [new; 3]
    });
    // From here on the daemon tells it, and it has no store open. (What it asked one while there
    // was no daemon is counted by now: the old program wrote that.)
    let before = [plain.asked_a_store(), armed.asked_a_store()];
    let asked = looks(&daemon);
    wait_for("the waits to look", || looks(&daemon) >= asked + 6);
    let after = [plain.asked_a_store(), armed.asked_a_store()];
    assert_eq!(before, after, "it read a store");
    for wait in [&plain, &armed] {
        // What it was started with, and nothing of the program before.
        let own = ["err", "out"].map(|file| wait.files.join(file).display().to_string());
        assert_eq!(
            wait.has_open(),
            [&["/dev/null".to_owned()], &own[..]].concat()
        );
    }

    answer(&home, 0, 3, now() + 5 * HOUR);
    let (exit, out, err) = plain.ends();
    assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
    let lines: Vec<_> = out.lines().collect();
    // One wait, to whoever reads it.
    assert!(
        lines.len() == 2 && lines[0].contains("waiting") && lines[1].ends_with(". Resume."),
        "{out}"
    );
    let (exit, out, err) = armed.ends();
    assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
    let last = "Resume. Re-arm `pacer wait --through-next-pause` in the background.\n";
    assert!(out.lines().count() == 1 && out.ends_with(last), "{out}");
    let (exit, out, err) = of_a_run.ends();
    assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
    assert!(
        out.lines().count() == 2 && out.ends_with(". Resume.\n"),
        "{out}"
    );
}

/// What lies at the path proves nothing: here it is half a copy, or a whole one that the daemon
/// does not run. Then the wait stays what it is, and reads the store.
#[test]
fn a_wait_does_not_go_on_as_a_file_that_the_daemon_does_not_run() {
    let (home, program, daemon) = at_the_limit();
    let (other, old) = (home.path("elsewhere/pacer"), number(&program));
    install(&other);
    let wait = Wait::start(&home, &program, "wait", "wait --interval 5", None);
    drop(daemon);
    let half = program.with_extension("half");
    fs::write(&half, &fs::read(PACER).unwrap()[..100_000]).unwrap();
    fs::set_permissions(&half, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&half, &program).unwrap();
    let daemon = daemon_of(&other, &home, 99);
    let looks_on = |times: u64| {
        let asked = looks(&daemon);
        wait_for("the wait to look", || looks(&daemon) >= asked + times);
    };
    looks_on(4);
    assert_eq!(wait.runs(), old);
    install(&program);
    looks_on(4);
    assert_eq!(wait.runs(), old);
    assert!(wait.asked_a_store() > 0);

    answer(&home, 0, 3, now() + 5 * HOUR);
    let (exit, out, err) = wait.ends();
    assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
    assert!(
        out.lines().count() == 2 && out.ends_with(". Resume.\n"),
        "{out}"
    );
}

/// The daemon runs the very file, and it cannot be started all the same: here nobody may start it
/// any more. The wait goes on as it was, and says nothing of it.
#[test]
fn a_wait_that_cannot_go_on_as_the_new_program_goes_on_as_it_is() {
    let (home, program, daemon) = at_the_limit();
    let (other, old) = (home.path("elsewhere/pacer"), number(&program));
    install(&other);
    let wait = Wait::start(&home, &program, "wait", "wait --interval 5", None);
    drop(daemon);
    let daemon = daemon_of(&other, &home, 99);
    fs::set_permissions(&other, fs::Permissions::from_mode(0o644)).unwrap();
    fs::remove_file(&program).unwrap();
    fs::hard_link(&other, &program).unwrap();
    let asked = looks(&daemon);
    wait_for("the wait to look", || looks(&daemon) >= asked + 5);
    assert_eq!(wait.runs(), old);

    answer(&home, 0, 3, now() + 5 * HOUR);
    let (exit, out, err) = wait.ends();
    assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
    assert!(
        out.lines().count() == 2 && out.ends_with(". Resume.\n"),
        "{out}"
    );
}
