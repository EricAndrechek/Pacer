use std::path::PathBuf;

use pacer_domain::UtcMs;
use pacer_ports::testing::MemoryStore;
use pacer_ports::{Batch, WriterRole};
use pacer_source_claude::{Last, NoLogin, Outcome};

use super::*;

fn parse(line: &str) -> Result<Task, Failure> {
    read(line.split_whitespace().map(OsString::from).collect())
}

#[test]
fn what_was_asked_is_read() {
    for (line, task) in [
        ("", Task::Show),
        ("--help", Task::Help),
        ("limits off", Task::Turn(Thing::Limits, false)),
        ("prices on", Task::Turn(Thing::Prices, true)),
    ] {
        assert_eq!(parse(line), Ok(task), "{line}");
    }
    for line in [
        "limits",
        "on",
        "all off",
        "limits maybe",
        "limits on off",
        "--limits",
        "off prices",
    ] {
        assert_eq!(parse(line).expect_err(line).code, 1, "{line}");
    }
    assert!(HELP.lines().all(|line| line.chars().count() <= 80));
}

#[test]
fn each_is_on_until_it_is_turned_off_by_itself() {
    let store = MemoryStore::default();
    assert!(Thing::Limits.is_on(&store) && Thing::Prices.is_on(&store));
    let set = |value: serde_json::Value, at| {
        let change = pacer_domain::SettingChange {
            key: Thing::Limits.key().to_owned(),
            scope: SettingScope::Machine(store.id().clone()),
            value: Some(value),
            at: UtcMs(at),
            writer: store.id().clone(),
            extras: Default::default(),
        };
        let batch = Batch {
            settings: vec![change],
            ..Batch::default()
        };
        let rules = pacer_ports::testing::FlatRules::default();
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &rules).unwrap();
    };
    set(false.into(), 1);
    assert!(!Thing::Limits.is_on(&store) && Thing::Prices.is_on(&store));
    set(true.into(), 2);
    assert!(Thing::Limits.is_on(&store));
    set("weekly".into(), 3);
    assert!(!Thing::Limits.is_on(&store));
}

#[test]
fn it_says_how_things_stand() {
    let login = |file: &str, state, plan: Option<&str>| LoginSeen {
        file: PathBuf::from(file),
        state,
        plan: plan.map(str::to_owned),
        until: None,
        last: plan.map(|_| Last {
            outcome: Outcome::TooOften,
            at: UtcMs(0),
        }),
    };
    let standing = |can, on, daemon_runs| Standing {
        can,
        on,
        daemon_runs,
        logins: vec![
            login(
                "/h/.config/claude/l",
                LoginState::Not(NoLogin::Missing),
                None,
            ),
            login("/h/.claude/l", LoginState::Usable, Some("Max 20x")),
        ],
        now: UtcMs(4 * 60_000),
        prices: Some(Day(20_000)),
        unanswered: None,
    };
    assert_eq!(
        says(&standing(true, [true, true], true)),
        "Limits: on.\n  /h/.claude/l has a login that can ask for limits (Max 20x).\n    \
         Last asked 4 min ago: Anthropic was asked too often, perhaps by other programs too. \
         Pacer waits and asks again.\n\
         Prices: on. The list here was checked on 2024-10-04.\n"
    );
    let said = says(&standing(true, [false, true], false));
    assert!(said.starts_with("Limits: off.\n"), "{said}");
    assert!(said.ends_with("The daemon asks for them, and none runs.\n"));
    let said = says(&standing(false, [true, true], true));
    assert!(said.starts_with("This Pacer was built without"), "{said}");
}

#[test]
fn that_nobody_answered_about_prices_is_said_until_somebody_does() {
    let folder = std::env::temp_dir().join(format!("pacer-unanswered-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let said = |on| {
        says(&Standing {
            can: true,
            on: [false, on],
            daemon_runs: true,
            logins: vec![],
            now: UtcMs(5 * 60_000),
            prices: Some(Day(20_000)),
            unanswered: Unanswered::read(&folder),
        })
    };
    let fine = "Limits: off.\nPrices: on. The list here was checked on 2024-10-04.\n";
    assert_eq!(said(true), fine);
    unanswered::note(&folder, UtcMs(0), Some(NO_SERVER));
    let expected = format!(
        "{fine}  Last looked 5 min ago: no server was reached. If this computer needs a proxy, \
         set HTTPS_PROXY where you run `pacer setup`, and run that again.\n"
    );
    assert_eq!(said(true), expected);
    assert!(!said(false).contains("Last looked"));
    unanswered::note(&folder, UtcMs(1), None);
    assert_eq!(said(true), fine);
    std::fs::remove_dir_all(folder).unwrap();
}
