//! `pacer setup` as a person has it: what it shows, what it changes, and that all of it
//! comes back out, wherever it was interrupted. The service has tests of its own: in
//! `core/install/test`, as it takes a system with systemd, and for a Mac in `launchd.rs`.

// These tests start the program, and a helper that fails is a failed test.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use common::{Daemon, Home, OPUS, line};

const YES: &str = "setup --yes --no-service";
const REMOVE: &str = "setup --remove --yes";

/// Settings with everything a line of somebody's could trip over.
const SETTINGS: &str = "{\r\n\t\"model\": \"opus\",\r\n\t\"enabledPlugins\": {\"acme@globex\": true},\r\n\t\"statusLine\": {\"type\": \"command\", \"command\": \"input=$(cat); echo \\\"$input\\\" | jq -r '.model.id'\"}\r\n}\r\n";

/// `pacer`, which may change the settings of this home.
fn command(home: &Home, line: &str) -> Command {
    let mut command = home.command(line);
    command.env("PACER_SETUP_ONLY_IN", home.path(""));
    command
}

fn run(home: &Home, line: &str) -> Output {
    command(home, line).output().unwrap()
}

fn text(home: &Home, line: &str) -> String {
    common::answer(&run(home, line))
}

fn settings(home: &Home) -> PathBuf {
    home.path(".claude/settings.json")
}

fn with_settings(text: &str) -> Home {
    let home = Home::new();
    fs::create_dir(home.path(".claude")).unwrap();
    fs::write(settings(&home), text).unwrap();
    home
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// Every file and link below a folder, with what is in it and its mode.
fn all(folder: &Path) -> Vec<(PathBuf, u32, Vec<u8>)> {
    let mut found = vec![];
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let mode = fs::symlink_metadata(&path).unwrap().permissions().mode();
        if entry.file_type().unwrap().is_dir() {
            found.push((path.clone(), mode, vec![]));
            found.append(&mut all(&path));
        } else if entry.file_type().unwrap().is_symlink() {
            let to = fs::read_link(&path).unwrap();
            found.push((path, mode, to.to_string_lossy().into_owned().into_bytes()));
        } else {
            found.push((path.clone(), mode, fs::read(&path).unwrap()));
        }
    }
    found.sort();
    found
}

#[test]
fn without_a_terminal_it_only_shows() {
    let home = with_settings(SETTINGS);
    let before = all(&home.path(""));
    let asked = run(&home, "setup --no-service");
    let shown = String::from_utf8(asked.stdout).unwrap();
    assert_eq!(asked.status.code(), Some(2));
    assert!(shown.contains("~/.claude/settings.json"), "{shown}");
    assert!(
        shown.contains("+ \"enabledPlugins\": { \"pacer-readings@pacer-local\": true }"),
        "{shown}"
    );
    assert!(shown.contains("`pacer setup --yes`"), "{shown}");
    assert_eq!(all(&home.path("")), before);
}

/// What it says to a program, and its exit code.
fn told(home: &Home, words: &str) -> (Value, i32) {
    let output = run(home, &format!("setup --json --no-service {words}"));
    let said = String::from_utf8(output.stdout).unwrap();
    let said = serde_json::from_str(&said).unwrap();
    (said, output.status.code().unwrap())
}

#[test]
fn a_program_hears_what_would_change_and_has_done_just_what_it_asks_for() {
    let home = with_settings(SETTINGS);
    let before = all(&home.path(""));
    let (shown, code) = told(&home, "--limits --no-agents");
    assert_eq!((code, all(&home.path(""))), (0, before));
    let [change] = &shown["changes"].as_array().unwrap()[..] else {
        panic!("{shown}");
    };
    assert_eq!(change["path"], "~/.claude/settings.json");
    let adds = change["adds"].as_array().unwrap();
    let plugin = "\"enabledPlugins\": { \"pacer-readings@pacer-local\": true }";
    assert!(adds.contains(&plugin.into()), "{change}");
    assert_eq!(shown["limits"], serde_json::json!({ "on": false }));
    assert_eq!(shown["statuslineStep"], false);
    assert!(shown["ownFiles"].is_string() && shown["done"].is_null());
    assert_eq!(read(&settings(&home)), SETTINGS);

    // The same words with `--yes` do that, and nothing else.
    let (done, code) = told(&home, "--yes --limits --no-agents");
    assert_eq!((code, &done["done"]["isAll"]), (0, &true.into()), "{done}");
    assert_eq!(done["limits"]["on"], true);
    assert_eq!(done["agents"]["on"], false);
    assert_eq!(done["changes"], serde_json::json!([]));
    assert!(!read(&settings(&home)).contains("pacer-agents"));
    let changed = read(&settings(&home));
    let (again, _) = told(&home, "--yes --limits --no-agents");
    assert_eq!(again["done"]["isAll"], true);
    assert_eq!(read(&settings(&home)), changed);
}

#[test]
fn a_program_hears_whether_the_statusline_has_the_step() {
    for (line, has_step) in [
        ("'/acme/bin/pacer-statusline' '/acme'", false),
        (
            "[ -x '/acme/bin/pacer-statusline' ] && '/acme/bin/pacer-statusline' '/acme'; date",
            true,
        ),
    ] {
        let line = serde_json::json!({ "statusLine": { "type": "command", "command": line } });
        let (shown, _) = told(&with_settings(&line.to_string()), "");
        assert_eq!(shown["statuslineStep"], has_step, "{line}");
    }
}

#[test]
fn the_limits_can_be_left_out_and_had_again() {
    let home = with_settings(SETTINGS);
    let is_on = |home: &Home| {
        let json: Value = serde_json::from_str(&read(&settings(home))).unwrap();
        json["enabledPlugins"]["pacer-readings@pacer-local"].clone()
    };
    // Never there, and a setup that is not told otherwise goes on leaving it out.
    text(&home, "setup --yes --no-service --no-limits");
    assert_eq!(read(&settings(&home)), SETTINGS);
    text(&home, YES);
    assert_eq!(read(&settings(&home)), SETTINGS);

    let (on, _) = told(&home, "--yes --limits");
    assert_eq!(
        (&on["limits"]["on"], is_on(&home)),
        (&true.into(), true.into())
    );
    let (off, _) = told(&home, "--yes --no-limits");
    assert_eq!(
        (&off["limits"]["on"], is_on(&home)),
        (&false.into(), false.into())
    );
    text(&home, YES);
    assert_eq!(is_on(&home), false);
    // Nor is it in the way that the file says `false` now.
    told(&home, "--yes --limits");
    assert_eq!(is_on(&home), true);

    text(&home, REMOVE);
    assert_eq!(read(&settings(&home)), SETTINGS);
}

#[test]
fn a_program_hears_why_a_file_was_left_alone() {
    let home = with_settings("{ // mine\n}\n");
    let (said, code) = told(&home, "--yes --limits");
    let [by_hand] = &said["byHand"].as_array().unwrap()[..] else {
        panic!("{said}");
    };
    assert!(by_hand["why"].as_str().unwrap().contains("plain JSON"));
    assert!(by_hand["adds"].as_str().unwrap().contains("pacer-readings"));
    assert_eq!((code, &said["done"]["isAll"]), (2, &false.into()));
    assert_eq!(said["limits"]["on"], false);
}

#[test]
fn twice_is_once_and_removing_puts_every_byte_back() {
    let home = with_settings(SETTINGS);
    fs::set_permissions(settings(&home), fs::Permissions::from_mode(0o640)).unwrap();
    let before = all(&home.path(""));

    text(&home, YES);
    let changed = read(&settings(&home));
    let json: Value = serde_json::from_str(&changed).unwrap();
    assert_eq!(json["enabledPlugins"]["acme@globex"], true);
    assert_eq!(json["enabledPlugins"]["pacer-readings@pacer-local"], true);
    let folder = &json["extraKnownMarketplaces"]["pacer-local"]["source"]["path"];
    let folder = Path::new(folder.as_str().unwrap());
    let market: Value =
        serde_json::from_str(&read(&folder.join(".claude-plugin/marketplace.json"))).unwrap();
    let plugin = folder.join(market["plugins"][0]["source"].as_str().unwrap());
    assert!(plugin.join(".claude-plugin/plugin.json").is_file());

    let after = all(&home.path(""));
    let second = text(&home, YES);
    assert!(second.contains("nothing had to be changed"), "{second}");
    assert_eq!(all(&home.path("")), after);

    let removed = text(&home, REMOVE);
    assert!(removed.contains("Everything is as it was"), "{removed}");
    assert_eq!(all(&home.path("")), before);
    assert!(text(&home, REMOVE).contains("nothing to take back"));
    assert_eq!(all(&home.path("")), before);
}

#[test]
fn where_there_was_nothing_nothing_is_left() {
    let home = Home::new();
    text(&home, YES);
    assert!(settings(&home).is_file());
    text(&home, REMOVE);
    assert_eq!(all(&home.path("")), []);
}

/// The service makes these, and a person who has Pacer no more has no use for them. A
/// program without network code makes none, and does not know what another build has noted.
#[cfg(feature = "online")]
#[test]
fn what_the_service_has_made_goes_too_and_a_no_stays() {
    for said_no in [false, true] {
        let home = Home::new();
        text(&home, YES);
        home.transcript(
            "acme/one.jsonl",
            &[line("2026-03-01T10:00:00", "1", OPUS, "/w")],
        );
        assert_eq!(home.requests(), 1);
        fs::create_dir(home.path("data/reports")).unwrap();
        let made = [
            "prices.json",
            "prices-looked",
            "prices-trouble.json",
            "reports/state.json",
            // The tokens that Pacer kept.
            "tokens.json",
        ];
        // Whose work it was, which is as good as history.
        let kept = home.path("data/limits-asked.json");
        for file in made {
            fs::write(home.path("data").join(file), "{}").unwrap();
        }
        fs::write(&kept, "{}").unwrap();
        if said_no {
            text(&home, "telemetry usage off");
        }
        let removed = text(&home, REMOVE);
        let no = "What you turned off in `pacer telemetry` stays off.";
        assert_eq!(removed.contains(no), said_no, "{removed}");
        for file in made {
            assert!(!home.path("data").join(file).exists(), "{file}");
        }
        assert!(kept.exists());
        assert_eq!(home.path("data/reports").exists(), said_no);
        assert_eq!(home.path("data/reports/switches.json").exists(), said_no);
        assert_eq!(home.requests(), 1);
    }
}

#[test]
fn history_stays_and_so_does_what_claude_code_put_beside_the_settings() {
    let home = Home::new();
    text(&home, YES);
    home.transcript(
        "acme/one.jsonl",
        &[line("2026-03-01T10:00:00", "1", OPUS, "/w")],
    );
    assert_eq!(home.requests(), 1);
    let removed = text(&home, REMOVE);
    assert!(
        removed.contains("Your history stays in ~/data."),
        "{removed}"
    );
    assert!(!settings(&home).exists());
    assert_eq!(home.requests(), 1);
}

#[test]
fn what_changed_since_stays_when_ours_goes() {
    let home = with_settings("{\"model\":\"opus\"}");
    text(&home, YES);
    let mut json: Value = serde_json::from_str(&read(&settings(&home))).unwrap();
    json["model"] = "haiku".into();
    json["enabledPlugins"]["acme@globex"] = true.into();
    // As Claude Code writes it: all of it anew.
    fs::write(
        settings(&home),
        serde_json::to_string_pretty(&json).unwrap(),
    )
    .unwrap();
    text(&home, REMOVE);
    let left: Value = serde_json::from_str(&read(&settings(&home))).unwrap();
    assert_eq!(
        left,
        serde_json::json!({ "model": "haiku", "enabledPlugins": { "acme@globex": true } })
    );
}

/// What the settings still name has to be there, and the next try has to know of it.
#[test]
fn all_stays_while_the_settings_cannot_be_put_back() {
    let home = with_settings("{}");
    text(&home, YES);
    let ours = read(&settings(&home));
    fs::write(settings(&home), format!("// mine\n{ours}")).unwrap();
    let before = all(&home.path(""));
    let tried = run(&home, REMOVE);
    let shown = String::from_utf8(tried.stdout).unwrap();
    assert_eq!(tried.status.code(), Some(2), "{shown}");
    assert!(shown.contains("Take out everything there with"), "{shown}");
    assert!(shown.contains("All else stays and works until"), "{shown}");
    assert!(!shown.contains("would take this back"), "{shown}");
    assert_eq!(all(&home.path("")), before);

    fs::write(settings(&home), "// mine\n{}").unwrap();
    assert!(text(&home, REMOVE).contains("Everything is as it was"));
    assert!(!home.path("data/setup.json").exists());
    assert_eq!(read(&settings(&home)), "// mine\n{}");
}

/// Not even a line of it, and the person learns what to add.
#[test]
fn what_cannot_be_read_or_written_is_left_alone() {
    let with_comment = "{\n  // mine\n  \"model\": \"opus\"\n}\n";
    let broken = "{\"model\": ";
    for text in [with_comment, broken] {
        let home = with_settings(text);
        let done = run(&home, YES);
        let shown = String::from_utf8(done.stdout).unwrap();
        assert_eq!(done.status.code(), Some(2), "{shown}");
        assert!(shown.contains("stays as it is"), "{shown}");
        // It ends with what is left to do, not with a word that says all is well.
        assert!(!shown.contains("Done."), "{shown}");
        assert!(
            shown
                .contains("Not done yet: add the lines above to ~/.claude/settings.json yourself."),
            "{shown}"
        );
        assert!(
            shown.contains("\"pacer-readings@pacer-local\": true"),
            "{shown}"
        );
        assert_eq!(read(&settings(&home)), text);
    }

    // As NixOS has it: a link to a file that nobody may change.
    let home = Home::new();
    let store = home.path("store.json");
    fs::write(&store, "{}").unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o444)).unwrap();
    fs::create_dir(home.path(".claude")).unwrap();
    symlink(&store, settings(&home)).unwrap();
    let done = run(&home, YES);
    let shown = String::from_utf8(done.stdout).unwrap();
    assert_eq!(done.status.code(), Some(2), "{shown}");
    assert!(shown.contains("read-only"), "{shown}");
    assert_eq!(fs::read_link(settings(&home)).unwrap(), store);
    assert_eq!(read(&store), "{}");
    // And once the person did it, all is well.
    let added = fs::read_dir(home.path("data/plugins")).is_ok();
    assert!(added, "the files it names have to be there");
}

#[test]
fn a_link_stays_one() {
    let home = Home::new();
    fs::create_dir(home.path(".claude")).unwrap();
    fs::create_dir(home.path("dotfiles")).unwrap();
    fs::write(home.path("dotfiles/claude.json"), SETTINGS).unwrap();
    symlink("../dotfiles/claude.json", settings(&home)).unwrap();
    let before = all(&home.path(""));
    text(&home, YES);
    assert!(fs::symlink_metadata(settings(&home)).unwrap().is_symlink());
    assert!(read(&settings(&home)).contains("pacer-local"));
    text(&home, REMOVE);
    assert_eq!(all(&home.path("")), before);
}

/// The power fails at every point, in setup and in taking it back.
#[test]
fn ended_anywhere_every_file_is_whole_and_a_second_try_finishes() {
    for moment in ["locked", "copies", "record", "settings"] {
        let home = with_settings(SETTINGS);
        let before = all(&home.path(".claude"));
        let dies = |line: &str| {
            let mut command = command(&home, line);
            let ended = command.env("PACER_TEST_END_AT", moment).output().unwrap();
            assert!(ended.status.code().is_none(), "{moment}: {line}");
            let text = read(&settings(&home));
            assert!(serde_json::from_str::<Value>(&text).is_ok(), "{moment}");
        };
        dies(YES);
        // Taken back from there, and set up from there.
        text(&home, REMOVE);
        assert_eq!(all(&home.path(".claude")), before, "{moment}");
        dies(YES);
        text(&home, YES);
        assert!(
            text(&home, YES).contains("nothing had to be changed"),
            "{moment}"
        );
        if moment != "record" {
            dies(REMOVE);
        }
        text(&home, REMOVE);
        assert_eq!(all(&home.path("")).len(), before.len() + 1, "{moment}");
        assert_eq!(all(&home.path(".claude")), before, "{moment}");
    }
}

/// Every command brings the files of the version before up to its own, and a running
/// session still finds the ones it began with, for a month after they were replaced.
#[test]
fn after_an_update_the_files_follow() {
    let home = Home::new();
    text(&home, YES);
    let plugins = home.path("data/plugins");
    let old = plugins.join("pacer-readings-old");
    let now: Vec<_> = fs::read_dir(&plugins)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().unwrap() != ".claude-plugin")
        .collect();
    let left_days_ago = |name: &str, days: u64| {
        let folder = plugins.join(name);
        let manifest = folder.join(".claude-plugin/plugin.json");
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        let mut file = fs::OpenOptions::new();
        let file = file.append(true).create(true).open(manifest).unwrap();
        let ago = std::time::Duration::from_secs(days * 24 * 60 * 60);
        let at = std::time::SystemTime::now() - ago;
        file.set_modified(at).unwrap();
        folder
    };
    // As an older version would have left it.
    fs::rename(&now[0], &old).unwrap();
    left_days_ago("pacer-readings-old", 40);
    let replaced_lately = left_days_ago("pacer-readings-older", 29);
    let replaced_long_ago = left_days_ago("pacer-readings-oldest", 31);
    let half_written = left_days_ago(".new-1-pacer-readings-older", 1);
    let market = plugins.join(".claude-plugin/marketplace.json");
    let name = now[0].file_name().unwrap().to_str().unwrap();
    fs::write(&market, read(&market).replace(name, "pacer-readings-old")).unwrap();
    let record = home.path("data/setup.json");
    let of_an_older_version = || {
        let mut json: Value = serde_json::from_str(&read(&record)).unwrap();
        json["copies"]["version"] = "0.0.1".into();
        json["copies"]["mark"] = "old".into();
        json["copies"].as_object_mut().unwrap().remove("files");
        fs::write(&record, json.to_string()).unwrap();
    };
    of_an_older_version();

    text(&home, "usage");
    assert!(read(&market).contains(name));
    assert!(now[0].join("hooks/hooks.json").is_file());
    assert!(old.is_dir(), "a session that runs may still use it");
    assert!(
        replaced_lately.is_dir(),
        "a session that runs for weeks, too"
    );
    assert!(!replaced_long_ago.exists() && !half_written.exists());
    let shown = text(&home, YES);
    assert!(shown.contains("nothing had to be changed"), "{shown}");

    // It was written long ago, but the update after the one that replaced it comes at once.
    of_an_older_version();
    text(&home, "usage");
    assert!(old.is_dir(), "its month began when it was replaced");
}

/// Another program file that runs with the same data folder: a build for development, a
/// worktree's, a second Pacer beside the first. An update is due, but what setup brought is not
/// its to renew: it leaves every byte as it was. The program that brought it renews it.
#[test]
fn another_program_leaves_what_setup_brought_alone() {
    let home = Home::new();
    text(&home, YES);
    // As an older version of this program left it.
    let record = home.path("data/setup.json");
    let mut json: Value = serde_json::from_str(&read(&record)).unwrap();
    json["copies"]["version"] = "0.0.1".into();
    json["copies"]["mark"] = "old".into();
    fs::write(&record, json.to_string()).unwrap();
    // And one file is missing, which an update writes again.
    let plugins = home.path("data/plugins");
    let readings = fs::read_dir(&plugins)
        .unwrap()
        .flatten()
        .map(|entry| entry.path());
    let readings = readings.filter(|path| path.to_string_lossy().contains("pacer-readings-"));
    let hooks = readings.collect::<Vec<_>>()[0].join("hooks/hooks.json");
    fs::remove_file(&hooks).unwrap();
    let before = (all(&plugins), read(&record));

    let other = home.path("elsewhere/bin/pacer");
    common::put_program(Path::new(common::PACER), &other);
    for line in ["gate", "usage", "update --finish"] {
        home.command_of(&other, line).output().unwrap();
        assert_eq!((all(&plugins), read(&record)), before, "{line}");
    }

    home.command("gate").output().unwrap();
    assert!(hooks.is_file());
    let json: Value = serde_json::from_str(&read(&record)).unwrap();
    assert_eq!(json["copies"]["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn a_build_for_development_stays_below_its_folder() {
    let home = with_settings(SETTINGS);
    let before = all(&home.path(""));
    let other = Home::new();
    let mut without = home.command(YES);
    let mut elsewhere = home.command(YES);
    elsewhere.env("PACER_SETUP_ONLY_IN", other.path(""));
    for command in [&mut without, &mut elsewhere] {
        assert_eq!(command.output().unwrap().status.code(), Some(2));
        assert_eq!(all(&home.path("")), before);
    }
}

fn doctor(home: &Home) -> (i32, Value) {
    let output = run(home, "doctor --json");
    let json = serde_json::from_slice(&output.stdout).unwrap();
    (output.status.code().unwrap(), json)
}

/// What it says about one thing, the worst first.
fn about<'a>(report: &'a Value, about: &str) -> Vec<(&'a str, &'a str)> {
    let checks = report["checks"].as_array().unwrap().iter();
    let mut found: Vec<_> = checks
        .filter(|check| check["about"] == about)
        .map(|check| {
            (
                check["state"].as_str().unwrap(),
                check["text"].as_str().unwrap(),
            )
        })
        .collect();
    found.sort_by_key(|(state, _)| {
        ["unknown", "todo", "note", "ok"]
            .iter()
            .position(|it| it == state)
    });
    found
}

#[test]
fn doctor_finds_what_is_not_there_and_what_is() {
    let home = with_settings(SETTINGS);
    home.transcript(
        "acme/one.jsonl",
        &[line("2026-03-01T10:00:00", "1", OPUS, "/w")],
    );
    let before = all(&home.path(""));
    let (code, report) = doctor(&home);
    assert_eq!((code, &report["result"]), (1, &"todo".into()));
    assert_eq!(about(&report, "plugin")[0].0, "todo");
    assert_eq!(all(&home.path("")), before, "asking makes no store");

    text(&home, YES);
    text(&home, "usage");
    let (code, report) = doctor(&home);
    assert_eq!(code, 0, "{report:#}");
    assert_eq!(
        about(&report, "daemon")[0].0,
        if cfg!(target_os = "linux") {
            "note"
        } else {
            "ok"
        }
    );

    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let (code, report) = doctor(&home);
    assert_eq!(code, 0, "{report:#}");
    assert!(
        about(&report, "daemon")[0].1.contains("up to now"),
        "{report:#}"
    );
    fs::create_dir_all(home.path("other/projects")).unwrap();
    let mut elsewhere = command(&home, "doctor --json");
    elsewhere.env("CLAUDE_CONFIG_DIR", home.path("other"));
    let report: Value = serde_json::from_slice(&elsewhere.output().unwrap().stdout).unwrap();
    assert!(
        about(&report, "daemon")[0].1.contains("CLAUDE_CONFIG_DIR"),
        "{report:#}"
    );
    daemon.signal("-STOP");
    let (code, report) = doctor(&home);
    daemon.signal("-CONT");
    assert_eq!(code, 1);
    assert!(
        about(&report, "daemon")[0].1.contains("does not answer"),
        "{report:#}"
    );
    drop(daemon);

    fs::remove_dir_all(home.path("data/plugins")).unwrap();
    let (code, report) = doctor(&home);
    assert_eq!(code, 1);
    assert!(
        about(&report, "plugin")[0].1.contains("missing"),
        "{report:#}"
    );
    text(&home, YES);
    assert_eq!(doctor(&home).0, 0);
}

/// Milliseconds since 1970.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_millis().try_into().unwrap()
}

/// When its windows end, by the plugin's two ways of hearing of them. That they agree is
/// what tells that both are about one account.
const RESETS: (&str, i64) = ("2099-01-01T00:00:00.000Z", 4_070_908_800);

/// What the plugin leaves after an answer (`core/docs/inbox.md`).
fn reading(home: &Home, at: i64) {
    let message = serde_json::json!({
        "v": 1, "at": at, "session": "s1", "client": "2.1.330",
        "account": "0f0f0f0f-0000-4000-8000-00000000abcd", "status": 200,
        "limits": {
            "unified-5h-utilization": "0.25",
            "unified-5h-reset": RESETS.1.to_string(),
            "unified-7d-utilization": "0.77",
            "unified-7d-reset": RESETS.1.to_string(),
        },
    });
    fs::write(
        home.path("data/inbox/plugin-1-0f0f0f0f.json"),
        message.to_string(),
    )
    .unwrap();
}

/// What the plugin sends where it does not see the answers.
const USAGE: &str = include_str!("../../source-claude/src/readings/tests/usage-message.json");

#[test]
fn doctor_tells_who_reported_limits_and_gives_nobody_away() {
    let home = Home::new();
    text(&home, YES);
    text(&home, "usage");
    reading(&home, now() - 5 * 60_000);
    let (code, report) = doctor(&home);
    assert_eq!(code, 0, "{report:#}");
    let said = about(&report, "limits")[0];
    assert!(
        said.1.starts_with("Account 0f0f0f0f: 5h 25%, 7d 77%."),
        "{report:#}"
    );
    assert!(said.1.contains("5 min ago"), "{report:#}");
    assert_eq!(report["accounts"][0]["name"], "0f0f0f0f");
    let all = report.to_string() + &text(&home, "doctor");
    assert!(!all.contains("0f0f0f0f-"), "{all}");
}

/// The plugin says nothing whatever happens, so its silence has to be noticed, and then
/// the statusline is the way.
#[test]
fn silence_after_setup_is_noticed() {
    let home = Home::new();
    text(&home, YES);
    let record = home.path("data/setup.json");
    let mut json: Value = serde_json::from_str(&read(&record)).unwrap();
    json["readingsSince"] = (now() - 24 * 3_600_000).into();
    fs::write(&record, json.to_string()).unwrap();
    let an_hour_ago = now() / 1000 - 3600;
    let date = |format: &str| {
        let of = ["-u", "-r", &an_hour_ago.to_string(), format].map(str::to_owned);
        let gnu = ["-u", "-d", &format!("@{an_hour_ago}"), format].map(str::to_owned);
        let words = if cfg!(target_os = "macos") { of } else { gnu };
        let date = Command::new("date").args(words).output().unwrap();
        String::from_utf8(date.stdout).unwrap().trim().to_owned()
    };
    let time = date("+%Y-%m-%dT%H:%M:%S");
    home.transcript("acme/one.jsonl", &[line(&time, "1", OPUS, "/w")]);
    text(&home, "usage");
    let (code, report) = doctor(&home);
    assert_eq!(code, 1, "{report:#}");
    let said = about(&report, "limits")[0].1;
    assert!(said.contains("nothing came of it"), "{report:#}");

    // Where an organization keeps the answers from plugins, the statusline has no more.
    let mut usage: Value = serde_json::from_str(USAGE).unwrap();
    usage["at"] = (now() - 60 * 60_000).into();
    usage["session"] = "s1".into();
    for level in usage["usage"].as_array_mut().unwrap() {
        level["resetsAt"] = RESETS.0.into();
    }
    fs::write(home.path("data/inbox/usage-1-1.json"), usage.to_string()).unwrap();
    let (code, report) = doctor(&home);
    assert_eq!(code, 0, "{report:#}");
    let said = about(&report, "limits");
    assert!(said[0].1.ends_with("and not a model's own."), "{report:#}");
    assert!(
        said[1].1.contains("5h 41%, 7d 77%. Told by plugin-usage"),
        "{report:#}"
    );
    let shown = text(&home, YES);
    assert!(shown.contains("and not a model's own."), "{shown}");
    assert!(!shown.contains("statusline"), "{shown}");

    // Its answers are heard again, of a login whose windows are the same.
    reading(&home, now());
    let (_, report) = doctor(&home);
    let [(_, said)] = about(&report, "limits")[..] else {
        panic!("{report:#}")
    };
    assert!(said.starts_with("Account 0f0f0f0f: "), "{said}");
    assert!(!text(&home, YES).contains("model's own"));
}

#[test]
fn the_plugin_that_pauses_work_comes_and_goes_by_itself() {
    let home = with_settings(SETTINGS);
    let before = all(&home.path(""));
    let first = text(&home, YES);
    assert!(first.contains("`pacer setup --agents`"), "{first}");
    let without = read(&settings(&home));
    assert!(!without.contains("pacer-agents"));

    text(&home, "setup --yes --no-service --agents");
    let json: Value = serde_json::from_str(&read(&settings(&home))).unwrap();
    assert_eq!(json["enabledPlugins"]["pacer-agents@pacer-local"], true);
    // Setup without a word about it leaves it as it is.
    assert!(text(&home, YES).contains("nothing had to be changed"));

    text(&home, "setup --yes --no-service --no-agents");
    let json: Value = serde_json::from_str(&read(&settings(&home))).unwrap();
    assert_eq!(json["enabledPlugins"]["pacer-agents@pacer-local"], false);
    assert_eq!(json["enabledPlugins"]["pacer-readings@pacer-local"], true);

    text(&home, REMOVE);
    assert_eq!(all(&home.path("")), before);
}

/// Claude Code as far as its lists go. It must not be the one of whoever runs the tests.
const CLAUDE: &str = "#!/bin/sh
echo \"$* in ${CLAUDE_CONFIG_DIR-the usual folder}\" >>\"$HOME/asked\"
[ -e \"$HOME/broken\" ] && exit 1
echo '{\"acme\":{}}' >\"${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins/known_marketplaces.json\"
";

#[test]
fn claude_code_takes_us_out_of_its_own_lists() {
    for folder in [".claude", "other"] {
        let home = Home::new();
        let (bin, written) = (home.path("bin"), home.path("claude"));
        fs::write(&written, CLAUDE).unwrap();
        fs::set_permissions(&written, fs::Permissions::from_mode(0o755)).unwrap();
        common::put_program(&written, &bin.join("claude"));
        let run = |line: &str| {
            let mut command = command(&home, line);
            command.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
            if folder != ".claude" {
                command.env("CLAUDE_CONFIG_DIR", home.path(folder));
            }
            common::answer(&command.output().unwrap())
        };
        run(YES);
        // As a first session leaves it.
        let list = home.path(folder).join("plugins/known_marketplaces.json");
        fs::create_dir_all(list.parent().unwrap()).unwrap();
        fs::write(&list, "{\"pacer-local\":{},\"acme\":{}}").unwrap();

        fs::write(home.path("broken"), "").unwrap();
        let removed = run(REMOVE);
        assert!(removed.contains("Claude Code still has Pacer"), "{removed}");
        assert!(
            removed.contains("  claude plugin marketplace remove pacer-local\n"),
            "{removed}"
        );
        // Asked again, it is all that is left to do.
        fs::remove_file(home.path("broken")).unwrap();
        let removed = run(REMOVE);
        assert!(removed.contains("Claude Code's own list"), "{removed}");
        assert!(removed.contains("Everything is as it was"), "{removed}");
        assert_eq!(read(&list), "{\"acme\":{}}\n");
        assert!(run(REMOVE).contains("nothing to take back"));

        let asked = read(&home.path("asked"));
        let place = if folder == ".claude" {
            "the usual folder".to_owned()
        } else {
            home.path(folder).display().to_string()
        };
        let line = format!("plugin marketplace remove pacer-local in {place}\n");
        assert_eq!(asked, line.repeat(2));
    }
}

/// Where the service's file is, below a folder that others have things in too.
const UNIT: [&str; 2] = if cfg!(target_os = "macos") {
    ["Library/LaunchAgents", "com.ericandrechek.pacer.core.plist"]
} else {
    [".config", "systemd/user/pacer.service"]
};

fn unit(home: &Home) -> PathBuf {
    home.path(UNIT[0]).join(UNIT[1])
}

/// As setup writes it where a service can run, with these variables.
fn with_unit(home: &Home, environment: &[(&str, &str)]) -> PathBuf {
    let unit = unit(home);
    fs::create_dir_all(unit.parent().unwrap()).unwrap();
    let (mut text, start, end) = if cfg!(target_os = "macos") {
        let first =
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- Written by `pacer setup` -->\n";
        (first.to_owned(), ("<key>", "</key><string>"), "</string>")
    } else {
        let first = "# Written by `pacer setup`, which writes it again\n[Service]\n";
        (first.to_owned(), ("Environment=\"", "="), "\"")
    };
    for (name, value) in environment {
        text += &format!("{}{name}{}{value}{end}\n", start.0, start.1);
    }
    fs::write(&unit, text).unwrap();
    unit
}

#[test]
fn a_folder_for_settings_goes_again_only_where_setup_made_it() {
    for (made_it, has_more) in [(true, false), (true, true), (false, false)] {
        let home = Home::new();
        text(&home, YES);
        // As setup writes it down before it adds a service.
        let record = home.data().join("setup.json");
        let mut json: Value = serde_json::from_str(&read(&record)).unwrap();
        assert_eq!(json["madeConfig"], false, "no service, no folder");
        json["madeConfig"] = made_it.into();
        fs::write(&record, json.to_string()).unwrap();
        with_unit(&home, &[("PACER_DATA_DIR", home.data().to_str().unwrap())]);
        let folder = home.path(UNIT[0]);
        if has_more {
            fs::write(folder.join("acme"), "").unwrap();
        }
        text(&home, REMOVE);
        assert!(!unit(&home).exists() && !folder.join("systemd").exists());
        assert_eq!(folder.exists(), !made_it || has_more);
    }
}

#[test]
fn where_the_service_reads_and_this_shell_does_not_is_said_by_all_and_is_no_circle() {
    let home = Home::new();
    let work = home.path("work");
    let claude = [("CLAUDE_CONFIG_DIR", work.to_str().unwrap())];
    let of = |line: &str, environment: &[(&str, &str)]| {
        let mut command = command(&home, line);
        command.envs(environment.iter().copied());
        let output = command.output().unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        // However the lines are broken.
        let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
        (output.status.code().unwrap(), said)
    };
    home.add(
        "work/projects/acme/one.jsonl",
        &[line("2026-03-01T10:00:00", "1", OPUS, "/w")],
    );
    assert_eq!(of(YES, &claude).0, 0);
    let data = ("PACER_DATA_DIR", home.data());
    let data = (data.0, data.1.to_str().unwrap());
    with_unit(&home, &[data, claude[0]]);

    let both = "The service reads Claude Code's files in ~/work, as CLAUDE_CONFIG_DIR is set to \
                for it. This shell does not set that, so commands here look in ~/.claude.";
    let export = "export CLAUDE_CONFIG_DIR=\"$HOME\"/work";
    let (code, said) = of("doctor", &[]);
    assert_eq!(code, 1, "{said}");
    assert!(said.contains(&format!("!! {both}")), "{said}");
    assert!(said.contains(&format!("> {export} > CLAUDE_CONFIG_DIR= pacer setup")));
    assert!(
        said.contains("ok plugin") && !said.contains("does not turn it on"),
        "{said}"
    );
    for line in ["usage all", YES] {
        let (_, said) = of(line, &[]);
        assert!(said.contains(both), "{line}: {said}");
        assert!(said.contains(export), "{line}: {said}");
        assert!(
            said.contains("CLAUDE_CONFIG_DIR= pacer setup"),
            "{line}: {said}"
        );
    }

    // Both ways out lead out.
    let (code, said) = of("doctor", &claude);
    assert_eq!(
        (code, said.contains("The service reads")),
        (0, false),
        "{said}"
    );
    with_unit(&home, &[data]);
    assert!(!of("usage all", &[]).1.contains("The service"));
    assert!(!of("doctor", &[]).1.contains("The service"));

    // A shell that names another one: setup gives that to the service.
    let (code, said) = of("doctor", &claude);
    assert_eq!(code, 1);
    let both = "!! The service reads Claude Code's files in ~/.claude, and commands in this shell \
                look in ~/work, as CLAUDE_CONFIG_DIR is another. > pacer setup";
    assert!(said.contains(both), "{said}");

    // Pacer's own folder.
    with_unit(&home, &[]);
    let (_, said) = of("doctor", &[]);
    let one =
        "in this shell keep another one, in ~/data, as PACER_DATA_DIR is another. > pacer setup";
    assert!(said.contains(one), "{said}");
}

#[test]
fn a_shell_that_says_nothing_of_the_folder_changes_nothing_about_it() {
    let home = Home::new();
    let (data, claude) = (home.path("acme"), home.path("work"));
    let places = [
        ("PACER_DATA_DIR", data.to_str().unwrap()),
        ("CLAUDE_CONFIG_DIR", claude.to_str().unwrap()),
        ("TZ", "Europe/Berlin"),
    ];
    let of = |line: &str, environment: &[(&str, &str)]| {
        let mut command = command(&home, line);
        command.env_remove("PACER_DATA_DIR").env_remove("TZ");
        command.envs(environment.iter().copied());
        common::answer(&command.output().unwrap())
    };
    of(YES, &places);
    with_unit(&home, &places);
    let before = all(&home.path(""));

    let said = of(YES, &[]);
    assert!(said.contains("nothing had to be changed"), "{said}");
    assert!(
        said.contains("Kept from last time: PACER_DATA_DIR, CLAUDE_CONFIG_DIR, TZ.\n"),
        "{said}"
    );
    assert_eq!(all(&home.path("")), before);

    // Set to nothing it is not kept.
    let shown = command(&home, "setup --no-service")
        .env("PACER_DATA_DIR", "")
        .env("CLAUDE_CONFIG_DIR", "")
        // A test's home on a Mac has a long name, and the usual folder below it a longer one.
        .env("XDG_DATA_HOME", home.path(""))
        .output()
        .unwrap();
    let shown = String::from_utf8(shown.stdout).unwrap();
    assert!(
        shown.contains("settings, ~/.claude/settings.json"),
        "{shown}"
    );
    assert!(!shown.contains("PACER_DATA_DIR,"), "{shown}");

    // And it is found to be taken back.
    let said = of(REMOVE, &[]);
    assert!(said.contains("Everything is as it was"), "{said}");
    assert!(!claude.exists() && !data.join("setup.json").exists());
    assert!(!unit(&home).exists());
}

#[cfg(feature = "online")]
#[test]
fn a_variable_against_telemetry_turns_it_off_for_every_shell() {
    let switches = |home: &Home| {
        let text = fs::read_to_string(home.data().join("reports/switches.json"));
        text.unwrap_or_default()
    };
    let off = r#"{"crashes":false,"usage":false}"#;
    for (name, value) in [("DO_NOT_TRACK", "1"), ("PACER_TELEMETRY", "off")] {
        let home = Home::new();
        let of = |line: &str, value: &str| {
            let mut command = command(&home, line);
            common::answer(&command.env(name, value).output().unwrap())
        };
        let said = of(YES, value);
        assert!(
            said.contains(&format!(
                "as {name} says (`pacer telemetry on` undoes that)"
            )),
            "{said}"
        );
        assert_eq!(switches(&home), off);
        assert!(of(YES, value).contains("nothing had to be changed"));
        text(&home, YES);
        assert_eq!(switches(&home), off, "another shell");
    }
    // Plainly not a no.
    let home = Home::new();
    let mut command = command(&home, YES);
    command.env("DO_NOT_TRACK", "0").env("PACER_TELEMETRY", "");
    common::answer(&command.output().unwrap());
    assert_eq!(switches(&home), "");

    // A service of an earlier Pacer has it, and this shell does not.
    with_unit(&home, &[("DO_NOT_TRACK", "1")]);
    let said = text(&home, YES);
    assert!(said.contains("as DO_NOT_TRACK says"), "{said}");
    assert_eq!(switches(&home), off);
}

/// The copy beside the store holds the no, which is what is read before anything is sent: a
/// store that cannot take it too is said, and no reason to stop.
#[cfg(feature = "online")]
#[test]
fn a_store_that_cannot_take_the_no_does_not_stop_setup() {
    let home = Home::new();
    fs::create_dir_all(home.data()).unwrap();
    fs::write(home.data().join("store.sqlite"), "not a store").unwrap();
    let output = command(&home, YES)
        .env("DO_NOT_TRACK", "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        said.contains("Pacer tells its makers nothing from here, but that could not be stored"),
        "{said}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let switches = fs::read_to_string(home.data().join("reports/switches.json")).unwrap();
    assert_eq!(switches, r#"{"crashes":false,"usage":false}"#);
}
