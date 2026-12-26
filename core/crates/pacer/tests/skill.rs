//! The skill that agents read (`core/plugins/claude-agents/skills/pacer`): what it tells them
//! to run is there, and it does not make them plan with usage.

#![cfg(unix)]
// These start the program, and a helper that fails is a failed test.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Home, PACER};

const TEXTS: [&str; 4] = ["SKILL.md", "pacing.md", "planning.md", "reference.md"];
/// Every session reads one of these before it decides anything.
const FIRST: [&str; 2] = ["SKILL.md", "pacing.md"];

fn skill() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/claude-agents/skills/pacer")
}

fn text(name: &str) -> String {
    fs::read_to_string(skill().join(name)).unwrap()
}

/// Each word that stands after `mark`, up to what cannot be in one.
fn after<'a>(text: &'a str, mark: &str, in_word: fn(char) -> bool) -> BTreeSet<&'a str> {
    let rest = text.split(mark).skip(1);
    let words = rest.map(|rest| &rest[..rest.find(|c| !in_word(c)).unwrap_or(rest.len())]);
    words.filter(|word| !word.is_empty()).collect()
}

#[test]
fn every_command_and_option_that_it_names_is_there() {
    let home = Home::new();
    let mut help = BTreeMap::new();
    for name in TEXTS {
        let text = text(name);
        // As a command is written: alone, after `$` or after the folder of the skill.
        for before in ["`pacer ", "$ pacer ", "/pacer "] {
            for command in after(&text, before, |c| c.is_ascii_lowercase()) {
                let said = help.entry(command.to_owned());
                said.or_insert_with(|| home.text(&format!("{command} --help")));
            }
        }
    }
    let commands: Vec<_> = help.keys().map(String::as_str).collect();
    for command in [
        "gate", "status", "wait", "report", "accounts", "sessions", "mode",
    ] {
        assert!(commands.contains(&command), "{commands:?}");
    }
    for name in TEXTS {
        let text = text(name);
        for option in after(&text, "--", |c| c.is_ascii_lowercase() || c == '-') {
            // The line below the head of a table.
            if option.starts_with('-') {
                continue;
            }
            let is_there = help
                .values()
                .any(|help| help.contains(&format!("--{option}")));
            assert!(is_there, "{name} names --{option}");
        }
    }
}

#[test]
fn a_wrong_command_next_to_an_option_is_seen() {
    let home = Home::new();
    for name in TEXTS {
        for line in text(name).split(['`', '\n']) {
            let Some((_, words)) = line.split_once("pacer ") else {
                continue;
            };
            let mut words = words.split_whitespace();
            let command = words.next().unwrap_or_default();
            if !["gate", "status", "wait", "report", "setup", "feedback"].contains(&command) {
                continue;
            }
            let help = home.text(&format!("{command} --help"));
            for word in words.filter(|word| word.starts_with("--")) {
                assert!(help.contains(word), "{name}: pacer {command} has no {word}");
            }
        }
    }
}

#[test]
fn every_variable_that_it_names_is_read() {
    let mut source = String::new();
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut folders = vec![here.join("src"), here.join("../engine/src")];
    while let Some(folder) = folders.pop() {
        for found in fs::read_dir(folder).unwrap() {
            let path = found.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                source += &fs::read_to_string(path).unwrap();
            }
        }
    }
    for name in TEXTS {
        let text = text(name);
        for mark in ["PACE_", "PACER_"] {
            for rest in after(&text, mark, |c| c.is_ascii_uppercase() || c == '_') {
                let variable = format!("\"{mark}{rest}\"");
                assert!(source.contains(&variable), "{name} names {variable}");
            }
        }
    }
}

/// Agents that read "keep waves small enough" and "where you stand" kept them lean and took
/// weaker models whenever one login looked full, with others idle.
#[test]
fn what_is_read_first_is_no_budget() {
    for name in FIRST {
        let text = text(name);
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains("never picks the model"), "{name}");
        assert!(words.contains("fan-out width"), "{name}");
        let percent = words.match_indices('%').next();
        assert_eq!(percent, None, "a number in {name} is one to plan with");
        for wrong in [
            "small enough",
            "headroom you start",
            "where you stand",
            " lean ",
        ] {
            assert!(
                !words.to_lowercase().contains(wrong),
                "{name} says “{wrong}”"
            );
        }
    }
    // It is in the context of every session.
    assert!(text("pacing.md").lines().count() <= 30);
    assert!(text("pacing.md").contains("only when the user asks"));
    assert!(text("planning.md").contains("Read this only when informed pacing is on"));
    for name in TEXTS {
        assert!(
            !text(name).contains("--eta"),
            "{name}: there is no forecast yet"
        );
    }
}

/// What the plugin does for a session is told as it is, wherever the skill is read first: under
/// either of the names that it has, for a `claude -p` run too, which a turn that ends ends, and
/// with a wait of no process only where the daemon keeps the file.
#[test]
fn what_the_plugin_does_is_told_as_it_is() {
    for name in FIRST {
        let words = text(name).split_whitespace().collect::<Vec<_>>().join(" ");
        for said in ["`pacer-agents:pacer`", "`pacer:pacer`", "`claude -p`"] {
            assert!(words.contains(said), "{name} says nothing of {said}");
        }
        assert!(!words.contains("it wakes you"), "{name}");
    }
    let words = text("SKILL.md")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(words.contains("Where Pacer's daemon runs, the plugin waits inside Claude Code"));
    assert!(words.contains("A subagent is told to end with a report"));
    // A request that it holds waits six hours at the most, and runs a `sleep` meanwhile.
    assert!(words.contains("six hours at the most"));
    assert!(!words.contains("no process of its own"));
    // `pacing.md` is read where there is no plugin too: what the plugin does is said of it.
    let words = text("pacing.md")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(words.contains("In a session that gets them, the next three points are done for you"));
    assert!(words.contains("With the plugin, a `claude -p` run is not ended for a pause"));
}

#[test]
fn it_runs_the_pacer_beside_it_and_names_only_files_that_are_there() {
    // Where a plugin is changes with each version.
    for name in TEXTS.into_iter().filter(|name| *name != "pacing.md") {
        assert!(
            !text(name).contains("~/.claude/skills/pacer/pacer"),
            "{name}"
        );
        for file in after(&text(name), "](", |c| c.is_ascii_lowercase() || c == '.') {
            assert!(skill().join(file).is_file(), "{name} names {file}");
        }
    }
    assert!(text("SKILL.md").contains("${CLAUDE_SKILL_DIR}/pacer status --model"));
}

/// A gate and a status go to the small program beside the one it finds, where there is one,
/// and all else to that one.
#[test]
fn a_gate_and_a_status_go_to_the_small_program_beside_it() {
    let home = Home::new();
    let there = skill().join("pacer");
    let bin = home.path("bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(PACER, bin.join("pacer")).unwrap();
    let small = bin.join("pacer-gate");
    fs::write(&small, "#!/bin/sh\necho \"small $*\"\n").unwrap();
    fs::set_permissions(&small, fs::Permissions::from_mode(0o700)).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let run = |words: &[&str]| {
        let mut command = Command::new(&there);
        let command = command.args(words).env_clear().env("HOME", home.path(""));
        let done = command.env("PATH", &path).output().unwrap();
        String::from_utf8(done.stdout).unwrap()
    };
    assert_eq!(
        run(&["gate", "--model", "opus"]),
        "small gate --model opus\n"
    );
    assert_eq!(run(&["status"]), "small status\n");
    assert_eq!(run(&["--version"]), home.text("--version"));
    // Where there is none, or one that may not be run, the one it found.
    fs::set_permissions(&small, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!run(&["status", "--help"]).starts_with("small"));
    fs::remove_file(&small).unwrap();
    assert!(!run(&["status", "--help"]).starts_with("small"));
}

/// `sh` runs the skill's `pacer`, at `at`, in this home.
fn shim(home: &Home, at: &Path, path: &str) -> (Option<i32>, String) {
    let mut command = Command::new(at);
    let command = command.arg("--version").env_clear();
    let done = command.env("HOME", home.path("")).env("PATH", path);
    let done = done.output().unwrap();
    let out = String::from_utf8(done.stdout).unwrap();
    (done.status.code(), out)
}

/// On a computer with a Pacer of its own in `/usr/local/bin` or `/Applications` it finds that,
/// so that only what comes before them can be looked at.
#[test]
fn the_pacer_beside_it_finds_the_program() {
    let home = Home::new();
    let there = skill().join("pacer");
    let ours = home.text("--version");
    let link = home.path("Library/Application Support/Pacer/bin/pacer");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    // An app that is gone leaves a link that leads nowhere.
    symlink("/nowhere/Pacer.app/Contents/MacOS/pacerd", &link).unwrap();
    let bin = home.path("bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(PACER, bin.join("pacer")).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    assert_eq!(shim(&home, &there, &path), (Some(0), ours.clone()));
    fs::remove_file(&link).unwrap();
    symlink(PACER, &link).unwrap();
    assert_eq!(
        shim(&home, &there, "/usr/bin:/bin"),
        (Some(0), ours.clone())
    );
    // It does not run itself for ever.
    fs::remove_file(bin.join("pacer")).unwrap();
    symlink(&there, bin.join("pacer")).unwrap();
    assert_eq!(shim(&home, &there, &path), (Some(0), ours));
}

#[test]
fn setup_writes_it_so_that_it_can_be_run() {
    let home = Home::new();
    fs::create_dir(home.path(".claude")).unwrap();
    let set_up = || {
        let mut command = home.command("setup --yes --agents --no-service");
        command.env("PACER_SETUP_ONLY_IN", home.path(""));
        String::from_utf8(command.output().unwrap().stdout).unwrap()
    };
    let said = set_up();
    let plugins = home.data().join("plugins");
    let folders = fs::read_dir(&plugins).unwrap_or_else(|_| panic!("{said}"));
    let folders = folders.map(|found| found.unwrap().path());
    let mut agents = folders.filter(|path| path.join("skills").is_dir());
    let program = agents.next().unwrap().join("skills/pacer/pacer");
    let mode = fs::metadata(&program).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    fs::set_permissions(&program, fs::Permissions::from_mode(0o600)).unwrap();
    set_up();
    let mode = fs::metadata(&program).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700, "a second setup puts it right");
}
