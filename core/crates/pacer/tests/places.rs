//! Places that are not what they seem: a folder from wherever the program was started, one
//! that others can change, a pipe where a file should be.

// These tests start the program, and a helper that fails is a failed test.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::Home;

/// `pacer`, which may change the settings of this home.
fn command(home: &Home, line: &str) -> Command {
    let mut command = home.command(line);
    command.env("PACER_SETUP_ONLY_IN", home.path(""));
    command
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn shown(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_relative_data_folder_is_refused_by_every_command_and_nothing_is_made() {
    let home = Home::new();
    let here = home.path("work");
    fs::create_dir(&here).unwrap();
    for line in [
        "usage",
        "setup --yes --statusline",
        "doctor",
        "daemon",
        "update --automatic on",
    ] {
        for relative in [".pacer", "pacer", "../x"] {
            let mut run = command(&home, line);
            let output = run
                .env("PACER_DATA_DIR", relative)
                .current_dir(&here)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{line} {relative}");
            assert_eq!(
                said(&output),
                "pacer: PACER_DATA_DIR is not a whole path. Set it to one that starts with /, or \
                 unset it.\n",
                "{line} {relative}"
            );
        }
    }
    assert_eq!(fs::read_dir(&here).unwrap().count(), 0);
    assert!(!home.path(".claude").exists());
}

#[test]
fn setup_refuses_a_folder_that_others_may_write_in_and_says_what_to_type() {
    let home = Home::new();
    fs::create_dir(home.data()).unwrap();
    fs::set_permissions(home.data(), fs::Permissions::from_mode(0o777)).unwrap();
    let output = command(&home, "setup --yes --no-service").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let said = said(&output);
    assert_eq!(said.lines().count(), 1, "{said}");
    assert!(
        said.contains("Others on this computer may write in"),
        "{said}"
    );
    assert!(said.contains("`chmod 700 "), "{said}");
    assert!(!home.path(".claude").exists());
    assert_eq!(fs::read_dir(home.data()).unwrap().count(), 0);

    // Doctor says the same, with the command to type.
    let doctor = command(&home, "doctor").output().unwrap();
    let doctor = shown(&doctor);
    assert!(
        doctor.contains("Others on this computer may write in"),
        "{doctor}"
    );
    assert!(doctor.contains("> chmod 700 "), "{doctor}");

    // Taking back is never in the way.
    let back = command(&home, "setup --remove --yes").output().unwrap();
    assert!(back.status.success(), "{}", said_of(&back));
}

fn said_of(output: &Output) -> String {
    format!("{}{}", said(output), shown(output))
}

#[test]
fn a_folder_that_no_daemon_can_answer_in_is_refused_before_anything_is_written() {
    let home = Home::new();
    let long = home.path(&"a".repeat(100));
    let mut run = command(&home, "setup --yes");
    let output = run.env("PACER_DATA_DIR", &long).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let refused = said(&output);
    assert_eq!(refused.lines().count(), 1, "{refused}");
    assert!(
        refused.contains("is too long a path for the socket"),
        "{refused}"
    );
    assert!(
        refused.contains("Set PACER_DATA_DIR to a folder with a shorter one."),
        "{refused}"
    );
    assert!(!home.path(".claude").exists() && !long.exists());

    // Somebody who starts it all the same: with 1, after which no service tries again. All
    // else works there.
    let mut run = command(&home, "daemon");
    let output = run.env("PACER_DATA_DIR", &long).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", said_of(&output));
    let mut run = command(&home, "usage");
    let output = run.env("PACER_DATA_DIR", &long).output().unwrap();
    assert!(output.status.success(), "{}", said_of(&output));
}

#[test]
fn setup_refuses_a_folder_that_can_be_swapped_from_above() {
    let home = Home::new();
    let open = home.path("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
    let mut run = command(&home, "setup --yes --no-service");
    let output = run
        .env("PACER_DATA_DIR", open.join("pacer"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let said = said(&output);
    assert!(said.contains("can change"), "{said}");
    assert!(said.contains("put their own there"), "{said}");
    assert!(said.contains("PACER_DATA_DIR"), "{said}");
    assert!(!open.join("pacer").exists());

    // With the sticky bit, as /tmp has it, a folder of one's own is safe.
    fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
    let mut run = command(&home, "setup --yes --no-service");
    let output = run
        .env("PACER_DATA_DIR", open.join("pacer"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", said_of(&output));
    assert_eq!(mode(&open.join("pacer")), 0o700);
}

#[test]
fn a_home_that_others_may_write_in_is_named_with_the_command_that_closes_it() {
    let home = Home::new();
    let own = home.path("");
    let before = mode(&own);
    fs::set_permissions(&own, fs::Permissions::from_mode(0o777)).unwrap();
    let setup = |home: &Home| {
        let mut run = command(home, "setup --yes --no-service");
        run.env("PACER_DATA_DIR", home.path("pacer"))
            .output()
            .unwrap()
    };
    let output = setup(&home);
    assert_eq!(output.status.code(), Some(2));
    let refused = said(&output);
    assert!(refused.contains("Others can change ~, and"), "{refused}");
    assert!(refused.contains("Type `chmod go-w ~`, or"), "{refused}");

    // Doctor too, though there is no folder of Pacer's yet.
    let mut run = command(&home, "doctor");
    let doctor = run
        .env("PACER_DATA_DIR", home.path("pacer"))
        .output()
        .unwrap();
    assert_eq!(doctor.status.code(), Some(1));
    assert!(
        shown(&doctor).contains("> chmod go-w ~\n"),
        "{}",
        shown(&doctor)
    );

    // And that is all it takes.
    fs::set_permissions(&own, fs::Permissions::from_mode(0o755)).unwrap();
    let output = setup(&home);
    assert!(output.status.success(), "{}", said_of(&output));
    fs::set_permissions(&own, fs::Permissions::from_mode(before)).unwrap();
}

#[test]
fn a_folder_of_somebody_else_is_refused_by_setup_and_doctor_without_a_chmod() {
    let home = Home::new();
    // Whatever is not the person's own and is there: not for a program run by root.
    let others = Path::new("/usr");
    if fs::metadata(others).unwrap().uid() == fs::metadata(home.path("")).unwrap().uid() {
        return;
    }
    let mut run = command(&home, "setup --yes --no-service");
    let output = run.env("PACER_DATA_DIR", others).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let said = said(&output);
    assert!(said.contains("belongs to another user"), "{said}");
    assert!(!said.contains("chmod"), "{said}");
    assert!(!home.path(".claude").exists());

    let mut run = command(&home, "doctor");
    let doctor = shown(&run.env("PACER_DATA_DIR", others).output().unwrap());
    assert!(doctor.contains("belongs to another user"), "{doctor}");
    assert!(!doctor.contains("chmod"), "{doctor}");
}

#[test]
fn a_folder_that_others_may_look_into_is_the_persons_to_narrow() {
    let home = Home::new();
    fs::create_dir(home.data()).unwrap();
    fs::set_permissions(home.data(), fs::Permissions::from_mode(0o755)).unwrap();
    // Only to show: nothing changes.
    command(&home, "setup --no-service").output().unwrap();
    assert_eq!(mode(&home.data()), 0o755);

    let output = command(&home, "setup --yes --no-service").output().unwrap();
    assert!(output.status.success(), "{}", said_of(&output));
    assert_eq!(mode(&home.data()), 0o700);
    let doctor = shown(&command(&home, "doctor").output().unwrap());
    assert!(!doctor.contains("look into"), "{doctor}");
}

#[test]
fn doctor_says_when_a_path_outside_the_home_folder_is_written_in_full() {
    let home = Home::new();
    let inside = home.path("inside");
    fs::create_dir(&inside).unwrap();
    // The data folder is not below this home, and others may write in it.
    fs::create_dir(home.data()).unwrap();
    fs::set_permissions(home.data(), fs::Permissions::from_mode(0o777)).unwrap();
    let mut run = command(&home, "doctor");
    let doctor = shown(&run.env("HOME", &inside).output().unwrap());
    assert!(
        doctor.contains(&home.data().display().to_string()),
        "{doctor}"
    );
    assert!(
        doctor.ends_with(
            "Paths outside your home folder are written in full, so that you can act on them: \
             read them before you paste this into an issue.\n"
        ),
        "{doctor}"
    );

    // With the folder below the home, all is short, and there is nothing to say.
    let mut run = command(&home, "doctor");
    let doctor = shown(
        &run.env("PACER_DATA_DIR", home.path("own"))
            .output()
            .unwrap(),
    );
    assert!(!doctor.contains("Paths outside"), "{doctor}");
}

/// Runs `pacer` and ends it if it takes more than `seconds`.
fn within(mut run: Command, seconds: u64) -> Option<Output> {
    let mut child = run
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(seconds) {
        if child.try_wait().unwrap().is_some() {
            return Some(child.wait_with_output().unwrap());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    None
}

#[test]
fn a_pipe_where_a_settings_file_should_be_is_not_a_file_at_once() {
    for name in ["settings.json", "remote-settings.json"] {
        let home = Home::new();
        fs::create_dir(home.path(".claude")).unwrap();
        let pipe = home.path(".claude").join(name);
        assert!(
            Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        let done = within(command(&home, "setup --yes --no-service"), 10);
        let done = done.unwrap_or_else(|| panic!("setup waits for a pipe called {name}"));
        let all = said_of(&done);
        if name == "settings.json" {
            assert!(all.contains("it is not a file"), "{all}");
            assert_eq!(done.status.code(), Some(2), "{all}");
        }
        let doctor = within(command(&home, "doctor"), 10);
        assert!(doctor.is_some(), "doctor waits for a pipe called {name}");
    }
}
