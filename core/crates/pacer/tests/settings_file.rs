//! The settings file (`core/docs/settings.md`, "The file"), through the program itself: what
//! is set from any door is in it, and what somebody writes there holds.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use common::{Daemon, Home, wait_for};
use serde_json::{Value, json};

fn file(home: &Home) -> PathBuf {
    home.data().join("settings.toml")
}

fn text(home: &Home) -> String {
    fs::read_to_string(file(home)).unwrap_or_default()
}

fn get(home: &Home, name: &str) -> Value {
    serde_json::from_str(&home.text(&format!("config get {name}"))).unwrap()
}

#[test]
fn what_is_typed_is_in_the_file_and_what_is_written_there_holds() {
    let home = Home::new();
    home.text("config set alert.reset off");
    assert!(
        text(&home).contains("\n[alert.reset]\non = false\n"),
        "{}",
        text(&home)
    );
    assert_eq!(
        home.text("config path"),
        format!("{}\n", file(&home).display())
    );
    assert_eq!(
        home.json("config path")["path"],
        file(&home).display().to_string()
    );

    // A hand edit, with a comment of its own.
    let edited = text(&home).replace("on = false", "on = true # in the mornings");
    fs::write(file(&home), &edited).unwrap();
    assert_eq!(get(&home, "alert.reset"), json!({ "on": true }));
    home.text("config set alert.day_cost usd=50");
    let now = text(&home);
    assert!(now.contains("on = true # in the mornings\n"), "{now}");
    assert!(
        now.contains("[alert.day_cost]\non = false\nusd = 50.0\n"),
        "{now}"
    );

    // A line taken out changes nothing, and is written again.
    let without = now.replace("[alert.reset]\non = true # in the mornings\n", "");
    fs::write(file(&home), &without).unwrap();
    let listed = home.json("config");
    let said = listed["settings"].as_array().unwrap().iter();
    let reset = said.clone().find(|it| it["name"] == "alert.reset").unwrap();
    assert_eq!(reset["value"], json!({ "on": true }), "{reset}");
    assert!(
        text(&home).contains("[alert.reset]\non = true\n"),
        "{}",
        text(&home)
    );
    assert_eq!(listed["file"]["path"], file(&home).display().to_string());
    // Taking one back is what `unset` is for.
    home.text("config unset alert.reset");
    assert!(!text(&home).contains("[alert.reset]"), "{}", text(&home));
}

#[test]
fn what_cannot_be_used_is_shown_by_its_line_and_left_where_it_is() {
    let home = Home::new();
    home.text("config set alert.day_cost usd=50");
    let broken =
        text(&home).replace("usd = 50.0", "usd = \"lots\"") + "\n[alert.reset]\non = false\n";
    fs::write(file(&home), &broken).unwrap();
    let line = broken
        .lines()
        .position(|it| it == "[alert.day_cost]")
        .unwrap()
        + 1;
    let listed = home.text("config");
    let said = format!("    Line {line}, alert.day_cost: usd is not a number.\n");
    assert!(listed.contains(&said), "{listed}");
    assert!(listed.contains("All that is set is kept in "), "{listed}");
    // The rest holds, and so does what was set before.
    assert_eq!(get(&home, "alert.reset"), json!({ "on": false }));
    assert_eq!(
        get(&home, "alert.day_cost"),
        json!({ "on": false, "usd": 50.0 })
    );
    assert_eq!(text(&home), broken);
    let problems = &home.json("config")["file"]["problems"];
    assert_eq!(problems[0]["line"], line);
    assert_eq!(problems[0]["name"], "alert.day_cost");

    // One that cannot be read at all changes nothing, and is not written over.
    fs::write(file(&home), "[alert.reset\n").unwrap();
    home.text("config set alerts.on off");
    assert_eq!(text(&home), "[alert.reset\n");
    assert_eq!(get(&home, "alert.reset"), json!({ "on": false }));
    assert_eq!(get(&home, "alerts.on"), json!(false));
    // Nor one that is not there any more, which is written anew.
    fs::remove_file(file(&home)).unwrap();
    home.text("config");
    assert!(
        text(&home).contains("[alert.reset]\non = false\n"),
        "{}",
        text(&home)
    );
    fs::write(file(&home), "").unwrap();
    home.text("config");
    assert!(
        text(&home).contains("[alert.reset]\non = false\n"),
        "{}",
        text(&home)
    );
}

#[test]
fn each_computer_has_a_table_of_its_own() {
    let home = Home::new();
    let mut set = home.command("config set alerts.on off");
    set.env("PACER_TEST_COMPUTER", "Acme laptop");
    common::answer(&set.output().unwrap());
    assert!(
        text(&home).contains("[computer.\"Acme laptop\".alerts]\non = false\n"),
        "{}",
        text(&home)
    );
}

#[test]
fn a_link_into_a_dotfiles_folder_stays_one() {
    let home = Home::new();
    let dotfiles = home.path("dotfiles/pacer");
    fs::create_dir_all(&dotfiles).unwrap();
    fs::write(
        dotfiles.join("settings.toml"),
        "# Mine.\n[alert.reset]\non = false\n",
    )
    .unwrap();
    home.text("config");
    fs::create_dir_all(file(&home).parent().unwrap()).unwrap();
    fs::remove_file(file(&home)).unwrap();
    symlink(dotfiles.join("settings.toml"), file(&home)).unwrap();
    assert_eq!(get(&home, "alert.reset"), json!({ "on": false }));
    home.text("config set alert.early_reset off");
    assert!(fs::symlink_metadata(file(&home)).unwrap().is_symlink());
    let mine = fs::read_to_string(dotfiles.join("settings.toml")).unwrap();
    assert!(
        mine.starts_with("# Mine.\n[alert.reset]\non = false\n"),
        "{mine}"
    );
    assert!(mine.contains("[alert.early_reset]\non = false\n"), "{mine}");
}

#[test]
fn the_daemon_writes_what_is_set_and_takes_in_what_is_written() {
    let home = Home::new();
    let daemon = Daemon::start(&home);
    wait_for("the file", || file(&home).exists());
    home.text("config set alert.reset off");
    wait_for("the setting in the file", || {
        text(&home).contains("on = false")
    });
    let written = text(&home);
    fs::write(file(&home), written.replace("on = false", "on = true")).unwrap();
    wait_for("what was written to hold", || {
        let all = daemon.json("/v1/settings");
        let all = all["settings"].as_array().unwrap().clone();
        all.iter()
            .any(|it| it["name"] == "alert.reset" && it["value"] == json!({ "on": true }))
    });
    let all = daemon.json("/v1/settings");
    assert_eq!(all["file"]["path"], file(&home).display().to_string());
    assert!(all["file"]["problems"].is_null(), "{all}");
    // What it cannot use is said there too.
    fs::write(file(&home), "[alert.reset]\non = 3\n").unwrap();
    wait_for("the problem", || {
        let file = &daemon.json("/v1/settings")["file"];
        file["problems"][0]["problem"] == "the value is neither true nor false"
            || file["problems"][0]["problem"] == "on is neither true nor false"
    });
    assert_eq!(get(&home, "alert.reset"), json!({ "on": true }));
}

/// On a Mac launchd starts the daemon, with other variables than a shell has: the file it keeps
/// is the one, and a command names that one and writes no other.
#[test]
fn a_command_names_the_file_that_the_daemon_keeps() {
    let home = Home::new();
    let daemon = Daemon::start(&home);
    // Written, and said: it writes the file a moment before it says where that is.
    wait_for("the file", || {
        file(&home).exists() && daemon.json("/v1/settings")["file"]["path"].is_string()
    });
    let other = home.path("elsewhere");
    let of = |line: &str| {
        let mut command = home.command(line);
        command.env("PACER_CONFIG_DIR", &other);
        command.output().unwrap()
    };
    let said = of("config path");
    let path = String::from_utf8(said.stdout).unwrap();
    assert_eq!(path, format!("{}\n", file(&home).display()));
    let warned = String::from_utf8(said.stderr).unwrap();
    assert!(warned.contains("The daemon keeps this one"), "{warned}");
    assert!(warned.contains("elsewhere"), "{warned}");
    common::answer(&of("config set alert.reset off"));
    wait_for("the setting in its file", || {
        text(&home).contains("on = false")
    });
    let listed: Value = serde_json::from_slice(&of("config --json").stdout).unwrap();
    assert_eq!(listed["file"]["path"], file(&home).display().to_string());
    let trouble = listed["file"]["trouble"].as_str().unwrap();
    assert!(trouble.contains("The daemon keeps this one"), "{trouble}");
    assert!(!other.join("settings.toml").exists());
    drop(daemon);
}

#[cfg(feature = "online")]
#[test]
fn the_switches_of_telemetry_are_settings_in_the_file() {
    let home = Home::new();
    let switches = || fs::read_to_string(home.data().join("reports/switches.json")).unwrap();
    home.text("config");
    home.text("telemetry usage off");
    assert_eq!(switches(), r#"{"crashes":true,"usage":false}"#);
    assert_eq!(get(&home, "telemetry.usage"), json!(false));
    assert!(
        text(&home).contains("[telemetry]\nusage = false\n"),
        "{}",
        text(&home)
    );
    // From the file, as another computer's dotfiles would bring it.
    let turned = text(&home).replace("usage = false", "usage = true\ncrashes = false");
    fs::write(file(&home), turned).unwrap();
    home.text("config");
    assert_eq!(switches(), r#"{"crashes":false,"usage":true}"#);
    home.text("telemetry on");
    assert_eq!(switches(), r#"{"crashes":true,"usage":true}"#);
    assert!(text(&home).contains("crashes = true\n"), "{}", text(&home));
}
