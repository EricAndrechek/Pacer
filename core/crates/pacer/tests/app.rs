//! The program as it is in Pacer.app: called `pacerd` there, started by macOS or by the app,
//! and replaced together with the app.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use common::{Daemon, Home, PACER, wait_for};

const PLACE: &str = "Contents/MacOS/pacerd";

/// Without it macOS does not take the folder for an app, nor does the program.
const INFO: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
    <plist version=\"1.0\"><dict><key>CFBundleIdentifier</key>\
    <string>com.example.acme.unknown</string></dict></plist>\n";

/// An app with the program in it.
fn app(home: &Home, name: &str) -> PathBuf {
    let app = home.path(name);
    common::put_program(Path::new(PACER), &app.join(PLACE));
    fs::write(app.join("Contents/Info.plist"), INFO).unwrap();
    app
}

fn ends_well(process: &mut Child) {
    let mut ended = None;
    wait_for("the daemon to end", || {
        ended = process.try_wait().unwrap();
        ended.is_some()
    });
    assert_eq!(ended.unwrap().code(), Some(0));
}

#[test]
fn by_the_name_pacer_it_is_the_command_line() {
    let home = Home::new();
    let link = home.path("bin/pacer");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(app(&home, "Acme.app").join(PLACE), &link).unwrap();
    let version = common::answer(&home.command_of(&link, "--version").output().unwrap());
    assert_eq!(version, concat!("pacer ", env!("CARGO_PKG_VERSION"), "\n"));
    common::answer(&home.command_of(&link, "usage").output().unwrap());

    // It must never write into an app, however it was built.
    let updating = home.command_of(&link, "update").output().unwrap();
    assert_eq!(updating.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(updating.stderr).unwrap(),
        "pacer: This Pacer does not update itself. The app that it is a part of updates it.\n"
    );
}

/// Sparkle puts the new app where the old one was, and the old one somewhere else.
#[test]
fn it_ends_when_it_is_asked_to_when_its_app_is_replaced_and_when_that_is_taken_away() {
    let home = Home::new();
    let here = app(&home, "Acme.app");
    let mut daemon = Daemon::of(&here.join(PLACE), &home);
    daemon.signal("-TERM");
    ends_well(&mut daemon.process);

    let mut daemon = Daemon::of(&here.join(PLACE), &home);
    let next = app(&home, "Next.app");
    fs::rename(&here, home.path("Old.app")).unwrap();
    fs::rename(next, &here).unwrap();
    ends_well(&mut daemon.process);
    assert!(!daemon.socket.exists());

    let mut daemon = Daemon::of(&here.join(PLACE), &home);
    fs::rename(&here, home.path("Trash.app")).unwrap();
    ends_well(&mut daemon.process);
}

#[test]
fn in_the_background_it_has_a_log_and_is_still_the_process_that_was_started() {
    let home = Home::new();
    let program = app(&home, "Acme.app").join(PLACE);
    let started = || {
        let mut command = home.command_of(&program, "daemon --in-background --while-stdin-open");
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        command.stderr(Stdio::piped()).spawn().unwrap()
    };
    let mut first = started();
    let log = home.data().join("daemon.log");
    let says = |what: &str| fs::read_to_string(&log).is_ok_and(|log| log.contains(what));
    wait_for("the first one's word", || says("Answering at "));
    let mode = fs::metadata(&log).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    if cfg!(target_os = "macos") {
        assert_eq!(
            about(&first, "args="),
            format!("{} daemon --while-stdin-open", program.display())
        );
        // As low as what `taskpolicy -c utility` starts, where a program has 31. Not at every
        // moment: macOS lifts one that a more important one waits for.
        wait_for("a low priority", || {
            about(&first, "pri=").parse::<u32>().unwrap() <= 20
        });
    }

    // For one folder there is one, and whoever starts another can tell by its exit code.
    let already = || {
        let mut second = started();
        // Waiting for a process closes its input.
        let _open = second.stdin.take();
        assert_eq!(second.wait().unwrap().code(), Some(1));
        fs::read_to_string(&log).unwrap()
    };
    let word = format!(
        "pacer: A daemon runs already for {}.",
        home.data().display()
    );
    // launchd tries again for ever. What the first one said is not lost for that.
    let long = "What the first one said.\n".repeat(50_000);
    let mut file = File::options().append(true).open(&log).unwrap();
    file.write_all(long.as_bytes()).unwrap();
    // The first one may say something of its own meanwhile, after which it is news again.
    let is_said_once = |log: &str| {
        let lines: Vec<&str> = log.lines().map(common::untimed).collect();
        let again = lines.windows(2).any(|two| two == [&word, &word]);
        lines.contains(&&*word) && !again
    };
    let tries = [already(), already(), already()];
    assert!(tries.iter().all(|log| is_said_once(log)), "{}", tries[2]);
    assert!(says("Answering at ") && says(&long));
    file.write_all(b"Something else.\n").unwrap();
    let tries = [already(), already()];
    for log in tries {
        let (_, after) = log.split_once("Something else.\n").unwrap();
        assert!(is_said_once(after), "{after}");
    }

    // Whoever started it has ended, or wants it to end.
    drop(first.stdin.take());
    ends_well(&mut first);
    assert!(!home.data().join("pacer.sock").exists());
    let output = first.wait_with_output().unwrap();
    assert_eq!((output.stdout, output.stderr), (vec![], vec![]));
}

fn about(process: &Child, what: &str) -> String {
    let id = process.id().to_string();
    let said = Command::new("ps")
        .args(["-ww", "-o", what, "-p", &id])
        .output();
    String::from_utf8(said.unwrap().stdout)
        .unwrap()
        .trim()
        .to_owned()
}
