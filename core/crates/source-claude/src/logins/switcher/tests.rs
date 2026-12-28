use pacer_domain::Zone;

use super::*;
use crate::logins::file::tests::{TOKEN, login};
use crate::transcript::testing::Folder;

pub const SECOND: &str = "sk-ant-oat01-MARKER-globex";

/// For the tests only: nothing here ever writes one.
pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let letters = bytes.chunks(3).flat_map(|three| {
        let held = [0, 1, 2].map(|nth| u32::from(three.get(nth).copied().unwrap_or(0)));
        let bits = held[0] << 16 | held[1] << 8 | held[2];
        [0, 1, 2, 3].map(|nth| match nth <= three.len() {
            true => LETTERS[(bits >> (18 - 6 * nth) & 63) as usize] as char,
            false => '=',
        })
    });
    letters.collect()
}

pub const ROSTER_TEXT: &str = r#"{
  "activeAccountNumber": 1, "lastUpdated": "2026-12-18T12:00:00Z", "sequence": [1, 2, 3],
  "accounts": {
    "1": {"email": "one@acme.example", "organizationUuid": "acme", "organizationName": "Acme"},
    "2": {"email": "two@globex.example", "organizationUuid": "globex", "organizationName": "Globex"},
    "3": {"email": "key@acme.example", "organizationUuid": null, "kind": "api"},
    "x": {"email": "x"}, "4": 7
  }}"#;

#[test]
fn it_numbers_its_accounts_and_gives_sessions_folders_of_their_own() {
    let home = Folder::new();
    let now = || now(home.path(), None);
    assert_eq!(now(), Switcher::default());
    let account = |name| AccountId::in_realm(REALM, name);
    home.file(".claude-swap-backup/sequence.json", ROSTER_TEXT);
    let numbers = [(account("acme"), 1), (account("globex"), 2)];
    assert_eq!(now().numbers, numbers.into());
    // On Linux it is in the other folder, which is looked into first.
    let twice = r#"{"accounts": {
        "12": {"organizationUuid": "acme"}, "3": {"organizationUuid": "acme"},
        "4": {"organizationUuid": "initech"}}}"#;
    home.file(".local/share/claude-swap/sequence.json", twice);
    let numbers = [(account("acme"), 3), (account("initech"), 4)];
    assert_eq!(now().numbers, numbers.into());

    for nothing in [".old/projects/x", "2-globex/settings.json"] {
        home.file(&format!(".claude-swap-backup/sessions/{nothing}"), "{}");
        assert!(!now().has_sessions_apart, "{nothing}");
    }
    let used = ".claude-swap-backup/sessions/2-globex/projects/acme/s1.jsonl";
    home.file(used, "{}");
    assert!(now().has_sessions_apart);
}

#[test]
fn its_accounts_logins_and_answers_are_read() {
    let home = Folder::new();
    home.file("swap/sequence.json", ROSTER_TEXT);
    let parked = |number, email: &str, text: &str| {
        let name = format!("swap/credentials/.creds-{number}-{email}.enc");
        home.file(&name, base64(text.as_bytes()));
    };
    parked(1, "one@acme.example", &login(TOKEN, ""));
    let plan = r#","subscriptionType":"team""#;
    parked(2, "two@globex.example", &login(SECOND, plan));
    parked(3, "key@acme.example", "sk-ant-api03-MARKER");
    home.file(
        "swap/cache/usage.json",
        r#"{"schemaVersion": 2, "accounts": {
        "1": {"organizationUuid": "acme", "fetchedAt": 1797595100.25, "lastAttemptAt": 1797595160.0,
              "nextPollAt": 1797595400.5, "claimUntil": null, "lastGood": {
                "five_hour": {"pct": 12.0, "resets_at": "2026-12-18T14:20:00+00:00"},
                "spend": {"pct": 50.0, "used": 1.0},
                "scoped": [{"name": "Saga", "pct": 7.0}, {"pct": 9.0}, 3]}},
        "2": {"organizationUuid": "another", "fetchedAt": 1797595100.0, "lastGood": null}}}"#,
    );
    let folder = home.path().join("swap");
    let seen = read(&folder, &Zone::utc()).unwrap();
    assert_eq!(seen.active, Some(1));
    let names: Vec<_> = seen
        .accounts
        .iter()
        .map(|it| {
            (
                it.number,
                it.account.as_ref().map(AccountId::as_str),
                it.name.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            (1, Some("anthropic/acme"), Some("Acme")),
            (2, Some("anthropic/globex"), Some("Globex")),
            (3, None, None),
        ]
    );
    let [one, two, key] = &seen.accounts[..] else {
        panic!()
    };
    let token = |account: &Account| {
        let login = account.login.as_ref();
        login
            .map(|login| login.token.expose().to_owned())
            .map_err(|why| *why)
    };
    assert_eq!(token(one).as_deref(), Ok(TOKEN));
    assert_eq!(token(two).as_deref(), Ok(SECOND));
    assert_eq!(token(key), Err(NoLogin::Unreadable));
    let plan = two.login.as_ref().ok().and_then(|login| login.plan.name());
    assert_eq!(plan.as_deref(), Some("Team"));

    let shared = one.shared.as_ref().unwrap();
    assert_eq!(
        shared.other,
        Other {
            asked: Some(UtcMs(1_797_595_160_000)),
            answered: Some(UtcMs(1_797_595_100_250)),
            next: Some(UtcMs(1_797_595_400_500)),
        }
    );
    let told: Vec<_> = shared
        .windows
        .iter()
        .map(|it| (&*it.name, it.percent))
        .collect();
    assert_eq!(told, [("five_hour", 12.0), ("spend", 50.0), ("Saga", 7.0)]);
    // The row is of whoever had the number before.
    assert_eq!(two.shared, None);

    home.file(
        "swap/cache/usage.json",
        r#"{"schemaVersion": 3, "accounts": {}}"#,
    );
    assert!(
        read(&folder, &Zone::utc()).unwrap().accounts[0]
            .shared
            .is_none()
    );
    home.file("swap/sequence.json", "{\"accounts\": ");
    assert!(read(&folder, &Zone::utc()).is_none());
}

#[test]
fn a_name_in_the_roster_leads_nowhere_else() {
    let home = Folder::new();
    home.file("swap/credentials/x.enc", "");
    home.file("secret.enc", base64(login(TOKEN, "").as_bytes()));
    let folder = home.path().join("swap");
    let login = parked(&folder, "1", Some("/../../../secret"));
    assert_eq!(login.err(), Some(NoLogin::Missing));
}

#[test]
fn switches_are_read_in_the_time_of_the_wall() {
    let home = Folder::new();
    let log = "2026-12-01 08:00:00,001 - INFO - Switched from account 1 to 2\n\
        2026-12-01 08:00:01,000 - INFO - Refreshed token for account 2\n\
        nonsense é Switched from account x to y\n\
        Switched from account 1 to 2\n\
        2026-12-18 13:30:00,500 - INFO - Switched from account 2 to 1 (auto)\n\
        2026-12-18 13:30:30,000 - INFO - Activated account 2 (forced, backup skipped)\n\
        2026-12-18 13:31:00,500 - INFO - Switched from account 1 to ";
    home.file("claude-swap.log", log);
    let file = home.path().join("claude-swap.log");
    let hours_east = |hours: i32| {
        let switches = switches(&file, &Zone::fixed(hours * 60));
        let told = switches.iter().map(|it| (it.at.0, it.to));
        told.collect::<Vec<_>>()
    };
    const HOUR: i64 = 3_600_000;
    let all = [
        (1_796_112_000_001, 2),
        (1_797_600_600_500, 1),
        (1_797_600_630_000, 2),
    ];
    for hours in [0, 1, -8] {
        let there = all.map(|(at, to)| (at - i64::from(hours) * HOUR, to));
        assert_eq!(hours_east(hours), there);
    }
}

#[test]
fn a_wall_shows_a_moment_that_is_found_again() {
    const HOUR: i64 = 3_600_000;
    // Summer ends an hour after `change`: the wall shows 01:00 to 02:00 twice.
    let change = UtcMs(1_792_890_000_000);
    let zone = Zone::with_changes(60, [(change, 0)]);
    let wall = |at: i64| {
        let at = UtcMs(at);
        UtcMs((zone.day_of(at).0 * 1440 + zone.minute_of_day(at)) * 60_000)
    };
    for minutes in (-40 * 60..40 * 60).step_by(7) {
        let at = change.0 + minutes * 60_000;
        let found = utc(wall(at), &zone).0;
        let is_second = (0..60).contains(&minutes);
        assert_eq!(found, at - if is_second { HOUR } else { 0 }, "{minutes}");
    }
}

#[test]
fn base64_is_what_it_was() {
    for text in ["", "a", "ab", "abc", "abcd", "{\"é\":1}\n"] {
        let coded = base64(text.as_bytes());
        assert_eq!(from_base64(coded.as_bytes()).unwrap(), text.as_bytes());
        assert_eq!(
            from_base64(format!("{coded}\n").as_bytes()).unwrap(),
            text.as_bytes()
        );
    }
    assert_eq!(from_base64(b"ab c"), None);
    assert_eq!(from_base64("é".as_bytes()), None);
}

#[test]
fn its_folder_is_where_the_system_keeps_such_things() {
    let home = Path::new("/home/acme");
    let first = |given: Option<&str>| {
        let given = given.map(OsString::from);
        folders(home, given.as_ref())[0].display().to_string()
    };
    let usual = "/home/acme/.local/share/claude-swap";
    assert_eq!(first(None), usual);
    assert_eq!(first(Some("")), usual);
    assert_eq!(first(Some("data")), usual);
    assert_eq!(first(Some("/data")), "/data/claude-swap");
}
