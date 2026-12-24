use pacer_domain::{ModelId, RequestId, UtcMs};
use pacer_ports::testing::{FlatRules, MemoryStore, request};
use pacer_ports::{Batch, WriterRole};
use pacer_source_claude::{Last, NoLogin, Outcome, Place};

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
    let mut lines = HELP.lines().chain(HELP_KEYCHAIN.lines());
    assert!(lines.all(|line| line.chars().count() <= 80));
    // Where there is none, they are words like any other.
    let keychain = parse("keychain off");
    let desktop = parse("desktop on");
    match cfg!(target_os = "macos") {
        true => {
            assert_eq!(keychain, Ok(Task::Turn(Thing::Keychain, false)));
            assert_eq!(desktop, Ok(Task::Turn(Thing::Desktop, true)));
        }
        false => {
            assert!(keychain.unwrap_err().message().ends_with("or nothing."));
            assert!(desktop.unwrap_err().message().ends_with("or nothing."));
        }
    }
}

fn turn(store: &MemoryStore, thing: Thing, value: serde_json::Value, at: i64) {
    let name = thing.name();
    let batch = Batch {
        settings: vec![name.change(Some(value), UtcMs(at), store.id().clone())],
        ..Batch::default()
    };
    let rules = pacer_ports::testing::FlatRules::default();
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, &rules).unwrap();
}

#[test]
fn each_is_on_until_it_is_turned_off_by_itself() {
    let store = MemoryStore::default();
    assert!(Thing::Limits.is_on(&store) && Thing::Prices.is_on(&store));
    let set = |value, at| turn(&store, Thing::Limits, value, at);
    set(false.into(), 1);
    assert!(!Thing::Limits.is_on(&store) && Thing::Prices.is_on(&store));
    set(true.into(), 2);
    assert!(Thing::Limits.is_on(&store));
    set("weekly".into(), 3);
    assert!(!Thing::Limits.is_on(&store));
    // Claude Code's item brings up no dialog, and Claude Desktop's key does.
    assert!(Thing::Keychain.is_on(&store) && !Thing::Desktop.is_on(&store));
    assert_eq!(Thing::Desktop.since(&store), None);
    turn(&store, Thing::Desktop, true.into(), 4);
    assert!(Thing::Desktop.is_on(&store));
    assert_eq!(Thing::Desktop.since(&store), Some(UtcMs(4)));
    turn(&store, Thing::Desktop, false.into(), 5);
    assert_eq!(Thing::Desktop.since(&store), None);
}

#[test]
fn a_price_is_missed_while_something_is_used_that_has_none() {
    const HOUR: i64 = 60 * 60 * 1000;
    let now = UtcMs(1_797_595_200_000);
    let store = MemoryStore::default();
    let uses = |model: &str, id: &str, hours_ago: i64| {
        let mut request = request(now.0 - hours_ago * HOUR, RequestId::new(id, None), 10);
        request.model = Some(ModelId::new(model));
        let batch = Batch {
            facts: vec![request.into()],
            ..Batch::default()
        };
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &FlatRules::default()).unwrap();
    };
    assert!(!misses_a_price(&store, now));
    uses("model-a", "r1", 1);
    uses(FlatRules::UNPRICED, "r2", 60); // nobody looks at that day any more
    assert!(!misses_a_price(&store, now));
    uses(FlatRules::UNPRICED, "r3", 0);
    assert!(misses_a_price(&store, now));
}

#[test]
fn the_keychain_is_read_unless_somebody_turns_it_off() {
    let store = MemoryStore::default();
    assert!(Thing::Keychain.is_on(&store));
    let here = Locations {
        home: "/nonexistent/sam".into(),
        data: "/nonexistent/data".into(),
        usual_data: "/nonexistent/data".into(),
        config: "/nonexistent/config".into(),
        settings: "/nonexistent/config/pacer/settings.toml".into(),
    };
    let is_mac = cfg!(target_os = "macos");
    // Only where the home folder is that of whoever runs this.
    for store in [None, Some(&store as &dyn Store)] {
        let expected = is_mac.then_some(KeychainUse::OtherHome);
        assert_eq!(KeychainUse::find(&here, store), expected);
    }
    turn(&store, Thing::Keychain, false.into(), 1);
    assert!(!Thing::Keychain.is_on(&store));
    let expected = is_mac.then_some(KeychainUse::Off);
    assert_eq!(KeychainUse::find(&here, Some(&store)), expected);
    turn(&store, Thing::Keychain, "weekly".into(), 2);
    assert!(!Thing::Keychain.is_on(&store));
}

#[test]
fn it_says_how_things_stand() {
    let login = |file: &str, state, plan: Option<&str>| LoginSeen {
        place: Place::File(file.into()),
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
        keychain: None,
        desktop: None,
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
    let mut on_a_mac = standing(true, [true, true], false);
    on_a_mac.logins = vec![LoginSeen {
        place: Place::Keychain,
        state: LoginState::NotLooked,
        plan: None,
        until: None,
        last: None,
    }];
    on_a_mac.keychain = Some(KeychainUse::On);
    on_a_mac.desktop = Some(false);
    assert_eq!(
        says(&on_a_mac),
        "Limits: on.\n  Claude Code's item in the keychain was not looked at yet. The daemon does \
         that.\n\
         Prices: on. The list here was checked on 2024-10-04.\n\
         Keychain: on: the login that Claude Code keeps there is read.\n\
         Desktop: off.\n\
         The daemon asks for them, and none runs.\n"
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
            keychain: None,
            desktop: None,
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
