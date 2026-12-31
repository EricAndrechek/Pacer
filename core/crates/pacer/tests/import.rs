//! `pacer import mac-store` as somebody types it, into a real store.

// A helper that fails is a failed test.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::PathBuf;

use common::{Daemon, Home, OPUS, wait_for};

/// Where the app has it, on a Mac.
const PLACE: &str = "Library/Group Containers/YZXWMJ5VBY.com.ericandrechek.pacer/pacer.sqlite";

fn home(also: &str) -> Home {
    let home = Home::new();
    let file = home.path(PLACE);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    pacer_import_mac::testing::make(&file, also).unwrap();
    // The transcript of one of its sessions is still there.
    let line = |id: u32, input: u32, output: u32| {
        format!(
            r#"{{"type":"assistant","timestamp":"2026-03-06T12:00:{}.000Z","sessionId":"s-here","cwd":"/work/acme/app","requestId":"req_{id}","message":{{"id":"msg_{id}","model":"{OPUS}","stop_reason":"end_turn","usage":{{"input_tokens":{input},"output_tokens":{output}}}}}}}"#,
            10 * id - 70
        )
    };
    home.transcript("acme/s-here.jsonl", &[line(10, 13, 500), line(11, 14, 24)]);
    home
}

/// Every file of the home with what is in it, but for the data folder.
fn files(home: &Home) -> Vec<(PathBuf, Vec<u8>)> {
    let mut folders = vec![home.path("")];
    let mut files = vec![];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true if path == home.data() => {}
                true => folders.push(path),
                false => files.push((path.clone(), fs::read(path).unwrap())),
            }
        }
    }
    files.sort();
    files
}

#[test]
fn it_takes_the_old_store_in_and_says_that_it_holds() {
    let home = home("");
    let before = files(&home);
    let said = home.text("import mac-store");
    assert!(
        said.contains("Taken in: 13 requests, 11 readings of limits, 8 logins and 2 folders."),
        "{said}"
    );
    assert!(said.contains("18 there, 14 the same here"), "{said}");
    // At the prices of this program, which are the app's. On one day the app had counted
    // what is left out here.
    assert!(
        said.contains("3 of 3 days of a model cost the same, $0.21 here and $0.21 there; 1 count"),
        "{said}"
    );
    assert!(
        said.ends_with("Everything is here that should be.\n"),
        "{said}"
    );
    assert_eq!(files(&home), before);

    // And every other command knows it.
    assert_eq!(home.requests(), 15);
    let by = home.json("usage all --by account");
    let names: Vec<_> = by["rows"].as_array().unwrap().iter().collect();
    assert_eq!(names.len(), 3, "{by}");

    let again = home.text("import mac-store");
    assert!(
        again.contains("Taken in: 0 requests, 0 readings"),
        "{again}"
    );
    assert_eq!(home.requests(), 15);
}

/// Their projects are known at once, and not when the folders are due again: in an hour with a
/// daemon, in a day without.
#[test]
fn folders_of_what_was_taken_in_are_looked_at_right_away() {
    for with_daemon in [false, true] {
        let home = home("");
        let site = home.path("code/site");
        fs::create_dir_all(&site).unwrap();
        home.git(&site, "init -q");
        home.git(
            &site,
            "remote add origin https://git.example/globex/site.git",
        );
        let sql = format!(
            "UPDATE ZTOKENSAMPLE SET ZPROJECTPATH = '{0}', ZORIGINALPROJECTPATH = '{0}' \
             WHERE ZSESSIONID = 's-gap'",
            site.display()
        );
        fs::remove_file(home.path(PLACE)).unwrap();
        pacer_import_mac::testing::make(&home.path(PLACE), &sql).unwrap();
        // The folders that were known were looked at just now.
        assert_eq!(home.requests(), 2);
        let daemon = with_daemon.then(|| Daemon::start(&home));
        if let Some(daemon) = &daemon {
            daemon.wait_until_up_to_date();
        }
        home.text("import mac-store");
        let by = home.json("usage all --by project");
        let projects: Vec<_> = by["rows"].as_array().unwrap().iter().collect();
        let is_site = |row: &&&serde_json::Value| row["project"] == "git:git.example/globex/site";
        assert_eq!(
            projects.iter().filter(is_site).count(),
            1,
            "{with_daemon}: {by}"
        );
    }
}

/// What somebody set up is said like anything that is set here, and the alerts stay off.
#[test]
fn it_sets_up_what_was_set_up_in_the_app() {
    let home = home("");
    let mine = r#"{"metric":"day_cost","above":5,"name":"Mine"}"#;
    home.text(&format!("config set alert.rule/r1 {mine}"));
    let said = home.text("import mac-store");
    let expected = "Set up as in the app: 1 pair of projects, 1 color, \
                    1 color of the app's own, 2 budgets, 2 collections, 2 lists of a collection's folders, 2 accounts that you named, 2 limits with \
                    alerts, 2 rules for alerts, 4 alerts for days or resets, 1 port of the local \
                    API, 1 token of the local API, 1 list of Claude Desktop's folders.";
    assert!(said.contains(expected), "{said}");
    assert!(
        said.contains("  1 that somebody set otherwise here, which counts\n"),
        "{said}"
    );
    let config = home.text("config");
    assert!(
        config.contains("Busy week") && config.contains("Mine"),
        "{config}"
    );
    assert!(!config.contains("Busy day"), "{config}");
    let again = home.text("import mac-store");
    assert!(!again.contains("Set up as in the app"), "{again}");
    assert_eq!(home.text("config"), config);
}

/// Where `pacer config token` has it, for nobody else to read, and in no answer.
#[test]
fn the_token_of_the_api_is_in_its_file_and_nowhere_else() {
    const TOKEN: &str = "an-invented-token";
    let home = home("");
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let file = home.data().join("api-token");
    for _ in 0..2 {
        let output = home.run("import mac-store");
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        assert_eq!(output.status.code(), Some(0), "{said}");
        let set = daemon.json("/v1/settings/api.port").to_string();
        assert!(set.contains("192.0.2.7"), "{set}");
        for told in [said, set, home.text("config"), home.text("config token")] {
            assert!(!told.contains(TOKEN), "{told}");
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), TOKEN);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
    // Every other file of Pacer's, the store with it. The token is found in its own.
    let mut with = vec![];
    for entry in fs::read_dir(home.data()).unwrap() {
        let path = entry.unwrap().path();
        let text = fs::read(&path).unwrap_or_default(); // a folder or a socket
        if text.windows(TOKEN.len()).any(|it| it == TOKEN.as_bytes()) {
            with.push(path);
        }
    }
    assert_eq!(with, [file]);

    // What somebody took away stays away, and is told.
    home.text("config token remove");
    let said = home.text("import mac-store");
    assert!(said.contains("which is open here without one"), "{said}");
    assert!(!home.data().join("api-token").exists());
}

#[test]
fn it_ends_with_3_when_something_is_missing() {
    let home = home("");
    home.text("import mac-store");
    // What nobody does: another request under the key of one that was taken in.
    let file = home.path(PLACE);
    fs::remove_file(&file).unwrap();
    pacer_import_mac::testing::make(
        &file,
        "UPDATE ZTOKENSAMPLE SET ZOUTPUTTOKENS = 1 WHERE Z_PK = 4",
    )
    .unwrap();
    let output = home.run("import mac-store");
    let said = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(3), "{said}");
    assert!(said.contains("1 WRONG"), "{said}");
    assert!(said.contains("do not delete the old store"), "{said}");
    // What would be missing would be taken in.
    assert!(said.contains("Run it again"), "{said}");
    assert!(home.text("import --help").contains("run it again"));
    // What was set up is here all the same, and whoever waits for that hears of it.
    let import = &Daemon::start(&home).json("/v1/store")["import"];
    let came = (&import["isWhole"], &import["hasSettings"]);
    assert_eq!(came, (&false.into(), &true.into()), "{import}");
}

/// The old store with one session in it, of which the first answer has no id there. Its
/// transcript has the same three answers.
fn one_session() -> Home {
    let home = home("DELETE FROM ZTOKENSAMPLE WHERE ZSESSIONID <> 's-here'");
    let line = |id: &str, name: u32, input: u32, output: u32| {
        format!(
            r#"{{"type":"assistant","timestamp":"2026-03-06T12:00:{name}.000Z","sessionId":"s-here","cwd":"/work/acme/app",{id}"message":{{"id":"msg_{name}","model":"{OPUS}","stop_reason":"end_turn","usage":{{"input_tokens":{input},"output_tokens":{output}}}}}}}"#
        )
    };
    let id = |id: u32| format!(r#""requestId":"req_{id}","#);
    let lines = [line("", 20, 12, 22), line(&id(10), 10, 13, 30)];
    let last = line(&id(11), 11, 14, 24);
    fs::remove_file(home.path(".claude/projects/acme/s-here.jsonl")).unwrap();
    home.transcript("acme/s-here.jsonl", &[&lines[..], &[last]].concat());
    home
}

/// Requests, and the tokens that went in and came out.
fn used(home: &Home) -> [u64; 3] {
    let total = &home.json("usage all")["total"];
    let number = |name: &str| total[name].as_u64().unwrap();
    ["requests", "input_tokens", "output_tokens"].map(number)
}

/// Rows without an id were taken in while the transcript that they are of could not be opened,
/// and counted a second time for good once it could.
#[cfg(unix)]
#[test]
fn what_a_closed_transcript_may_tell_is_not_taken_in_yet() {
    use std::os::unix::fs::PermissionsExt;

    for with_daemon in [false, true] {
        let home = one_session();
        assert_eq!(home.run("import mac-store").status.code(), Some(0));
        assert_eq!(used(&home), [3, 39, 76]);

        let home = one_session();
        let transcript = home.path(".claude/projects/acme/s-here.jsonl");
        let open = |yes: bool| {
            let mode = fs::Permissions::from_mode(if yes { 0o600 } else { 0 });
            fs::set_permissions(&transcript, mode).unwrap();
        };
        open(false);
        if fs::read(&transcript).is_ok() {
            return; // root may read anything
        }
        let daemon = with_daemon.then(|| Daemon::start(&home));
        for _ in 0..2 {
            let output = home.run("import mac-store");
            let said = String::from_utf8(output.stdout).unwrap();
            assert_eq!(output.status.code(), Some(3), "{said}");
            assert!(said.contains("  1 left out for now: "), "{said}");
            assert!(said.contains("could not be opened"), "{said}");
            assert_eq!(used(&home), [2, 27, 27]);
        }
        let told = |daemon: &Daemon| daemon.json("/v1/store")["import"].clone();
        if let Some(daemon) = &daemon {
            let import = told(daemon);
            assert_eq!(import["isWhole"], false, "{import}");
            let trouble = import["trouble"].as_str().unwrap();
            assert!(trouble.contains("could not be opened"), "{trouble}");
        }
        open(true);
        let output = home.run("import mac-store");
        let said = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(0), "{said}");
        assert_eq!(used(&home), [3, 39, 76]);
        if let Some(daemon) = &daemon {
            assert_eq!(told(daemon)["isWhole"], true);
        }
    }
}

/// The app had been told of a Desktop that nobody finds. What its agents did is in transcripts
/// there, so those are read before the old store is.
#[test]
fn a_claude_desktop_that_only_the_app_knew_of_is_read_first() {
    const PERSON: &str = "44444444-4444-4444-8444-444444444444";
    const ACCOUNT: &str = "22222222-2222-4222-8222-222222222222";
    let home = one_session();
    let agents = format!("Acme/Desk/local-agent-mode-sessions/{PERSON}/{ACCOUNT}");
    let there = home.path(&format!("{agents}/local_1/.claude/projects/-sessions"));
    fs::create_dir_all(&there).unwrap();
    let transcript = home.path(".claude/projects/acme/s-here.jsonl");
    fs::rename(transcript, there.join("s-here.jsonl")).unwrap();
    for _ in 0..2 {
        let said = home.text("import mac-store");
        assert!(said.contains("Everything is here"), "{said}");
        assert_eq!(used(&home), [3, 39, 76]);
    }
}

/// When they were all deleted, or only the old store came to a new computer, it is the only copy
/// that there is.
#[test]
fn without_any_transcripts_all_of_it_is_taken_in() {
    for with_folder in [false, true] {
        let home = home("");
        fs::remove_dir_all(home.path(".claude")).unwrap();
        if with_folder {
            fs::create_dir(home.path(".claude")).unwrap();
        }
        for _ in 0..2 {
            let said = home.text("import mac-store");
            assert!(said.contains("18 there, 16 the same here"), "{said}");
            assert!(!said.contains("without an id"), "{said}");
        }
        assert_eq!(home.requests(), 16);
        // Every other command still says that there are none.
        let said = home.json("usage all").to_string();
        assert!(said.contains("nothing_to_read"), "{said}");
    }
}

/// They are there, so nothing is known of what is in them.
#[cfg(unix)]
#[test]
fn a_closed_folder_of_transcripts_is_not_the_same_as_none() {
    use std::os::unix::fs::PermissionsExt;

    let home = home("");
    let open = |yes: bool| {
        let mode = fs::Permissions::from_mode(if yes { 0o700 } else { 0 });
        fs::set_permissions(home.path(".claude"), mode).unwrap();
    };
    open(false);
    let is_root = fs::read_dir(home.path(".claude")).is_ok();
    let output = home.run("import mac-store");
    open(true);
    if is_root {
        return; // root may read anything
    }
    let said = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        said.trim_end(),
        "pacer: The transcripts have to be read first, and were not: the folder with Claude Code \
         transcripts cannot be opened. Run it again once it can be read."
    );
    assert_eq!((output.status.code(), home.requests()), (Some(2), 2));

    let mut elsewhere = home.command("import mac-store");
    elsewhere.env("CLAUDE_CONFIG_DIR", home.path("nowhere"));
    let said = String::from_utf8(elsewhere.output().unwrap().stderr).unwrap();
    assert!(said.contains("CLAUDE_CONFIG_DIR names a folder"), "{said}");
    assert!(
        home.text("import mac-store")
            .contains("Everything is here that should be.")
    );
}

/// The first import had a login from the app that the app then found wrong. All that came after
/// it counted for that account for good.
#[test]
fn a_login_that_the_app_corrected_is_corrected_by_the_next_import() {
    let row = |id: u32, at: u32, account: &str| {
        format!(
            "INSERT INTO ZTOKENSAMPLE (Z_PK, ZDEDUPKEY, ZSAMPLEDAT, ZSESSIONID, ZMODEL, \
             ZACCOUNTID, ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, \
             ZCACHECREATION1HTOKENS) VALUES ({id}, 'msg_{id}:req_{id}', {at}, 's-{id}', '{OPUS}', \
             '{account}', 1, 2, 0, 0, 0);"
        )
    };
    let spans = |wrong_ends: &str| {
        format!(
            "DELETE FROM ZTOKENSAMPLE; UPDATE ZACCOUNTACTIVATION SET ZENDEDAT = 794613600 \
             WHERE Z_PK = 4; INSERT INTO ZACCOUNTACTIVATION (Z_PK, ZSTARTEDAT, ZENDEDAT, \
             ZACCOUNTID, ZSOURCE) VALUES (20, 794613600, {wrong_ends}, 'globex', 'observed');"
        )
    };
    let home = home(&(spans("NULL") + &row(50, 794_614_200, "globex")));
    fs::remove_dir_all(home.path(".claude/projects/acme")).unwrap();
    home.text("import mac-store");
    let accounts = || {
        let by = home.json("usage all --by account");
        let rows = by["rows"].as_array().unwrap().iter();
        let rows = rows.map(|row| {
            let requests = row["requests"].as_u64().unwrap();
            (row["account"].as_str().unwrap().to_owned(), requests)
        });
        rows.collect::<Vec<_>>()
    };
    assert_eq!(accounts(), [("anthropic/globex".to_owned(), 1)]);

    let corrected = "INSERT INTO ZACCOUNTACTIVATION (Z_PK, ZSTARTEDAT, ZACCOUNTID, ZSOURCE) \
                     VALUES (21, 794613600, 'acme', 'credential');";
    let rows = row(50, 794_614_200, "acme") + &row(51, 794_614_800, "acme");
    fs::remove_file(home.path(PLACE)).unwrap();
    let now = spans("794613600") + corrected + &rows;
    pacer_import_mac::testing::make(&home.path(PLACE), &now).unwrap();
    let said = home.text("import mac-store");
    assert!(said.contains("Corrected: 1 login that the app"), "{said}");
    assert_eq!(accounts(), [("anthropic/acme".to_owned(), 2)]);
    let said = home.text("import mac-store");
    assert!(!said.contains("Corrected"), "{said}");
    assert!(said.contains("0 logins and 0 folders"), "{said}");
    assert_eq!(accounts(), [("anthropic/acme".to_owned(), 2)]);
}

#[test]
fn without_an_old_store_nothing_is_made() {
    let home = Home::new();
    for line in ["import mac-store", "import mac-store notes.txt", "import"] {
        let output = home.run(line);
        assert_ne!(output.status.code(), Some(0), "{line}");
        let said = String::from_utf8(output.stderr).unwrap();
        assert!(said.starts_with("pacer: "), "{said}");
        assert!(!home.data().exists(), "{line}");
    }
    assert!(
        home.text("import --help")
            .starts_with("pacer import mac-store")
    );
}

/// What a window shows of it, and what it waits for before it offers to delete the old store.
#[test]
fn the_daemon_says_how_an_import_went() {
    let home = home("");
    let daemon = Daemon::start(&home);
    // It says so a moment after it says of each source that it is up to date.
    wait_for("all to be read", || {
        daemon.json("/v1/store")["isRead"] == true
    });
    let store = daemon.json("/v1/store");
    // Where it is, for "Show Database in Finder".
    assert_eq!(store["folder"], home.data().to_str().unwrap(), "{store}");
    assert!(store["bytes"].as_u64().unwrap() > 4096, "{store}");
    assert!(store["transcripts"]["files"].is_u64(), "{store}");
    assert!(
        store.get("import").is_none() && store.get("reading").is_none(),
        "{store}"
    );

    home.text("import mac-store");
    let import = &daemon.json("/v1/store")["import"];
    assert_eq!(import["isWhole"], true, "{import}");
    assert_eq!(import["hasSettings"], true, "{import}");
    assert_eq!(import["version"], env!("CARGO_PKG_VERSION"));
    assert!(import["endedAt"].as_str() >= import["beganAt"].as_str());
    assert!(
        import.get("doing").is_none() && import.get("trouble").is_none(),
        "{import}"
    );
    // What somebody had and is not here, for a window to say in its own words. Also after
    // another run, which stores nothing of it anew.
    let left = serde_json::json!([
        { "kind": "account_alert", "name": "Saga 70%" },
        { "kind": "desktop_transcripts", "name": "/work/initech/claude" },
        { "kind": "pace_alerts" },
    ]);
    assert_eq!(import["left"], left);
    home.text("import mac-store");
    assert_eq!(daemon.json("/v1/store")["import"]["left"], left);
    // By what somebody called them in the app.
    let accounts = &daemon.json("/v1/accounts")["accounts"];
    assert_eq!(accounts[0]["label"], "the big one", "{accounts}");

    // One that was killed: it neither ended nor runs.
    let half = r#"{"version":"1.0.0","began":1772798400000,"doing":"Requests","share":0.25}"#;
    fs::write(home.data().join("import.json"), half).unwrap();
    let import = &daemon.json("/v1/store")["import"];
    assert_eq!(import["beganAt"], "2026-03-06T12:00:00Z");
    for absent in ["doing", "share", "endedAt"] {
        assert!(import.get(absent).is_none(), "{import}");
    }
    // And one that runs.
    let lock = fs::File::open(home.data().join("import.lock")).unwrap();
    lock.lock().unwrap();
    let import = &daemon.json("/v1/store")["import"];
    assert_eq!(
        (&import["doing"], &import["share"]),
        (&"Requests".into(), &0.25.into())
    );
    drop(lock);

    fs::write(home.path(PLACE), "no store at all").unwrap();
    assert_ne!(
        home.run("import mac-store").status.code(),
        Some(0),
        "{import}"
    );
    let import = &daemon.json("/v1/store")["import"];
    assert_eq!(import["isWhole"], false, "{import}");
    assert!(import["trouble"].as_str().is_some(), "{import}");
    // That run did not come to it.
    assert!(import.get("left").is_none(), "{import}");
    assert_eq!(import["hasSettings"], false, "{import}");
}
