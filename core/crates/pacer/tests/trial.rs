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

#[cfg(feature = "self-update")]
fn own_data(home: &Home) {
    fs::create_dir_all(home.data()).unwrap();
    fs::set_permissions(home.data(), fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(feature = "self-update")]
#[test]
fn doctor_says_when_updates_have_failed_and_not_when_the_network_was_away_once() {
    let home = Home::new();
    own_data(&home);
    let automatic = |word: &str| {
        let line = format!("update --automatic {word}");
        assert!(command(&home, &line).output().unwrap().status.success());
    };
    automatic("on");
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
    // Nobody looks any more, and what is written down is old.
    automatic("off");
    let off = trouble(5, true);
    assert!(!off.contains("update itself"), "{off}");
}

#[test]
fn an_unknown_word_is_echoed_without_the_codes_in_it() {
    let home = Home::new();
    let output = command(&home, "doctor")
        .arg("--x\u{1b}[31m\u{202e}")
        .output()
        .unwrap();
    let said = said(&output);
    assert!(said.contains("--x[31m"), "{said:?}");
    assert!(
        !said.contains('\u{1b}') && !said.contains('\u{202e}'),
        "{said:?}"
    );
}

#[test]
fn a_plugin_the_person_turned_off_stays_off_through_setup_and_remove() {
    let home = Home::new();
    fs::create_dir(home.path(".claude")).unwrap();
    let file = home.path(".claude/settings.json");
    let own = "{\n  \"enabledPlugins\": {\n    \"pacer-readings@pacer-local\": false\n  }\n}\n";
    fs::write(&file, own).unwrap();
    let output = command(&home, "setup --yes --no-service").output().unwrap();
    let text = shown(&output);
    assert!(
        text.contains("turned off in ~/.claude/settings.json, so Pacer leaves it off"),
        "{text}{}",
        said(&output)
    );
    assert!(fs::read_to_string(&file).unwrap().contains(": false"));
    assert!(!fs::read_to_string(&file).unwrap().contains(": true"));
    command(&home, "setup --remove --yes --no-service")
        .output()
        .unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), own);
}

#[test]
fn a_token_file_that_others_can_read_is_narrowed_when_it_is_the_persons_own() {
    let home = Home::new();
    let file = home.path("token");
    fs::write(&file, "acme-token\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let options = format!("--port 0 --token-file {}", file.display());
    let (_daemon, port) = common::Daemon::with(&home, &options);
    assert!(port.is_some());
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn an_older_program_does_not_put_back_what_a_newer_one_set_up_unless_it_is_told_to() {
    let home = Home::new();
    fs::create_dir(home.path(".claude")).unwrap();
    assert!(
        command(&home, "setup --yes --no-service")
            .output()
            .unwrap()
            .status
            .success()
    );
    // As if a version that does not exist yet had done it.
    let file = home.data().join("setup.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    record["copies"]["version"] = "99.0.0".into();
    fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();
    let before = fs::read(&file).unwrap();

    let output = command(&home, "setup --yes --no-service").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let said = said(&output);
    assert!(
        said.contains("what setup put in place before is of 99.0.0"),
        "{said}"
    );
    assert!(said.contains("--downgrade"), "{said}");
    assert_eq!(fs::read(&file).unwrap(), before);

    let output = command(&home, "setup --yes --no-service --downgrade")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", self::said(&output));
}

#[test]
fn what_the_gate_writes_in_the_pace_folder_is_for_the_person_alone() {
    let home = Home::new();
    let folder = home.path(".claude/pace");
    fs::create_dir_all(&folder).unwrap();
    let state = folder.join("state.json");
    // As an older version left it.
    fs::write(&state, "").unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o664)).unwrap();
    home.command("gate").output().unwrap();
    let mode = fs::metadata(&state).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    for entry in fs::read_dir(&folder).unwrap().flatten() {
        let mode = entry.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode & 0o077, 0, "{:?}", entry.file_name());
    }
}
