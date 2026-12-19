//! What a first trial on a real computer found: texts, small things that were not right and
//! two that were something to do.

// These tests start the program, and a helper that fails is a failed test.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

use common::Home;

/// `pacer`, which may change the settings of this home.
fn command(home: &Home, line: &str) -> Command {
    let mut command = home.command(line);
    command.env("PACER_SETUP_ONLY_IN", home.path(""));
    command
}

fn shown(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn own_data(home: &Home) {
    fs::create_dir_all(home.data()).unwrap();
    fs::set_permissions(home.data(), fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn doctor_says_when_updates_have_failed_and_not_when_the_network_was_away_once() {
    let home = Home::new();
    own_data(&home);
    let trouble = |failures: u32, refused: bool| {
        let text = format!(
            r#"{{"since":0,"failures":{failures},"refused":{refused},"why":"what the server sent did not come from Pacer, so it was not installed"}}"#
        );
        fs::write(home.data().join("update-trouble.json"), text).unwrap();
        shown(&command(&home, "doctor --json").output().unwrap())
    };
    assert!(!trouble(1, false).contains("update itself"));
    let two = trouble(2, false);
    assert!(two.contains("not been able to update itself"), "{two}");
    let refused = trouble(1, true);
    assert!(refused.contains("did not come from Pacer"), "{refused}");
    assert!(refused.contains("install.sh"), "{refused}");
}
