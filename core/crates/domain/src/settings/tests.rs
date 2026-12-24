use serde_json::json;

use super::*;
use crate::{AccountId, ProjectId, ProviderId, SettingChange, SettingScope, UtcMs, WriterId};

fn examples() -> Vec<(SettingName, SettingChange, &'static str)> {
    let page = include_str!("../../../../docs/settings.md");
    let lines = page.lines().filter(|line| line.starts_with('{'));
    let read = |line| {
        let change: SettingChange = serde_json::from_str(line).expect(line);
        (SettingName::read(&change.key).expect(line), change, line)
    };
    lines.map(read).collect()
}

/// The shapes on that page are those that are stored, letter for letter.
#[test]
fn the_page_shows_settings_as_they_are_stored() {
    let examples = examples();
    assert_eq!(examples.len(), 22);
    for (name, change, line) in examples {
        let value = change.value.unwrap();
        let value = name
            .settle(&value)
            .unwrap_or_else(|why| panic!("{why}: {line}"));
        let again = name.change(Some(value), change.at, change.writer);
        assert_eq!(serde_json::to_string(&again).unwrap(), line);
    }
}

fn names() -> Vec<SettingName> {
    let mut names: Vec<_> = examples().into_iter().map(|(name, ..)| name).collect();
    names.extend(ONE_OF_EACH);
    names.sort();
    names.dedup();
    names
}

#[test]
fn the_page_has_every_name() {
    let page = include_str!("../../../../docs/settings.md");
    let words: std::collections::BTreeSet<_> = names().iter().map(SettingName::word).collect();
    assert_eq!(words.len(), 26);
    for word in words {
        let is_there = [format!("`{word}`"), format!("`{word}/")];
        assert!(is_there.iter().any(|it| page.contains(it)), "{word}");
    }
}

#[test]
fn every_word_is_listed_once_with_the_parts_it_takes() {
    let listed: Vec<_> = words().collect();
    let mut words: Vec<_> = listed.iter().map(|(word, _)| *word).collect();
    words.sort_unstable();
    words.dedup();
    assert_eq!(words.len(), listed.len());
    for name in names() {
        let parts = listed
            .iter()
            .find(|(word, _)| *word == name.word())
            .unwrap()
            .1;
        assert_eq!(parts, name.about().len(), "{name:?}");
    }
}

#[test]
fn a_name_comes_back_from_its_parts_and_from_the_store() {
    for name in names() {
        assert_eq!(SettingName::read(&name.key()), Some(name.clone()));
        assert_eq!(SettingName::of(name.word(), &name.about()), Ok(name));
    }
    let nobodys = SettingName::AlertsMutedUntil {
        agent: ProviderId::new("claude-code"),
        account: None,
        limit: "week".to_owned(),
    };
    assert_eq!(nobodys.key(), "alerts.muted_until/claude-code//week");
    assert_eq!(SettingName::read(&nobodys.key()), Some(nobodys));
}

#[test]
fn a_path_may_be_typed_as_it_is_and_is_stored_in_one_way() {
    let parts = |text: &str| text.split('/').map(str::to_owned).collect::<Vec<_>>();
    let typed = SettingName::of("project.color", &parts("git:github.com/acme/app"));
    let color = SettingName::ProjectColor(ProjectId::new("git:github.com/acme/app"));
    assert_eq!(typed, Ok(color.clone()));
    assert_eq!(
        color.key(),
        "project.color/git:github.com%2Facme%2Fapp",
        "in the store"
    );
    // As nobody here writes it: the other spelling is the setting.
    assert_eq!(
        SettingName::read("project.color/git:github.com/acme/app"),
        None
    );

    let (a, b) = (ProjectId::new("git:x/a"), ProjectId::new("git:x/b"));
    let pair = SettingName::ProjectPair(a.clone(), b.clone()).key();
    assert_eq!(SettingName::ProjectPair(b, a).key(), pair);
}

#[test]
fn what_is_no_name_is_said() {
    let refused = |word: &str, about: &[&str]| {
        let about: Vec<_> = about.iter().map(|part| (*part).to_owned()).collect();
        SettingName::of(word, &about).unwrap_err().to_string()
    };
    let none = "the name is none that a setting has";
    assert_eq!(refused("gate.safe_percent", &[]), none);
    assert_eq!(refused("alerts.on", &["w1"]), none);
    let short = "the name does not say all of what the setting is about";
    assert_eq!(refused("project.color", &[]), short);
    assert_eq!(refused("project.pair", &["git:x/a"]), short);
    let empty = "the name has an empty part";
    assert_eq!(refused("collection", &[""]), empty);
    assert_eq!(refused("alerts.muted_until", &["agent", "", ""]), empty);
}

#[test]
fn what_cannot_be_used_is_said_of_the_field_it_is_in() {
    let collection = SettingName::Collection("c1".to_owned());
    let folders = SettingName::CollectionFolders("c1".to_owned());
    let color = SettingName::ProjectColor(ProjectId::new("git:x/a"));
    let budget = SettingName::ProjectBudget(ProjectId::new("git:x/a"));
    let pair = SettingName::ProjectPair(ProjectId::new("git:x/a"), ProjectId::new("git:x/b"));
    let rule = SettingName::AlertRule("r1".to_owned());
    let limit = SettingName::AlertLimit {
        agent: ProviderId::new("claude-code"),
        limit: "week".to_owned(),
    };
    let muted = SettingName::AlertsMutedUntil {
        agent: ProviderId::new("claude-code"),
        account: Some(AccountId::new("anthropic/acme")),
        limit: "week".to_owned(),
    };
    let day_cost = SettingName::AlertDayCost;
    for (name, value, why) in [
        (
            &color,
            json!("#2f80ed"),
            "the value is not an object with fields",
        ),
        (&color, json!({}), "hex is missing"),
        (&color, json!({ "hex": null }), "hex is missing"),
        (
            &color,
            json!({ "hex": "blue" }),
            "hex is not a colour such as #2f80ed",
        ),
        (
            &color,
            json!({ "seed": "0123456789ABCDEF" }),
            "seed is not 16 hexadecimal digits such as 0123456789abcdef",
        ),
        (
            &color,
            json!({ "hex": "#2f80eg" }),
            "hex is not a colour such as #2f80ed",
        ),
        (
            &budget,
            json!({ "on": true }),
            "the budget has neither day_usd nor week_usd",
        ),
        (
            &budget,
            json!({ "day_usd": 0 }),
            "day_usd is not more than 0",
        ),
        (
            &budget,
            json!({ "day_usd": "20" }),
            "day_usd is not a number",
        ),
        (
            &budget,
            json!({ "day_usd": 20, "on": 1 }),
            "on is neither true nor false",
        ),
        (
            &pair,
            json!({ "project": "git:x/a", "other": "git:x/b" }),
            "one is missing",
        ),
        (
            &pair,
            json!({ "project": "git:x/a", "other": "git:x/a", "one": true }),
            "other is the same project",
        ),
        (
            &pair,
            json!({ "project": "git:x/a", "other": "git:x/c", "one": true }),
            "the value is about other projects than the name",
        ),
        (&collection, json!({ "name": " " }), "name is empty"),
        (
            &collection,
            json!({ "name": "Acme", "order": 1.5 }),
            "order is not a whole number",
        ),
        (
            &collection,
            json!({ "name": "Acme", "inside": "c2" }),
            "inside is not a list of texts",
        ),
        (
            &collection,
            json!({ "name": "Acme", "projects": [""] }),
            "projects has an empty one in it",
        ),
        (
            &folders,
            json!({ "folders": ["~/w"] }),
            "folders has one that is not a whole path",
        ),
        (
            &SettingName::DesktopFolders,
            json!({ "folders": ["~/Claude-Acme"] }),
            "folders has one that is not a whole path",
        ),
        (
            &limit,
            json!({ "at": [0] }),
            "at is not a list of whole numbers from 1 to 100",
        ),
        (
            &limit,
            json!({ "at": [75.5] }),
            "at is not a list of whole numbers from 1 to 100",
        ),
        (
            &rule,
            json!({ "name": "x", "metric": "moons", "above": 1 }),
            "metric is none of day_cost, week_cost and day_tokens",
        ),
        (
            &rule,
            json!({ "name": "x", "metric": "day_cost" }),
            "above is missing",
        ),
        (
            &rule,
            json!({ "name": "x", "metric": "day_tokens", "above": 1e19 }),
            "above is more than anybody can use",
        ),
        (
            &rule,
            json!({ "name": "x", "metric": "day_tokens", "above": u64::MAX }),
            "above is more than anybody can use",
        ),
        (
            &rule,
            json!({ "name": "x", "metric": "day_tokens", "above": -1e19 }),
            "above is not more than 0",
        ),
        (
            &budget,
            json!({ "week_usd": 1e300 }),
            "week_usd is more than anybody can use",
        ),
        (
            &rule,
            json!({ "name": "x", "metric": "day_cost", "above": 1, "account": "acme" }),
            "account does not say whose it is, as in anthropic/acme",
        ),
        (&day_cost, json!({ "on": true }), "usd is missing"),
        (
            &SettingName::AlertDaySummary,
            json!({ "hour": 24 }),
            "hour is not a number from 0 to 23",
        ),
        (
            &SettingName::AlertsOn,
            json!("yes"),
            "the value is neither true nor false",
        ),
        (
            &muted,
            json!("soon"),
            "the value is not a moment in milliseconds since 1970",
        ),
        (
            &SettingName::ApiPort,
            json!({ "port": 0 }),
            "port is not a number from 1 to 65535",
        ),
        (
            &SettingName::ApiPort,
            json!({ "address": "127.0.0.1:7223" }),
            "address is not an address or a name alone, such as 127.0.0.1",
        ),
        (
            &SettingName::MenuBar,
            json!({ "chips": ["icon"] }),
            "chips is not a list of values with fields",
        ),
        (
            &SettingName::MenuBar,
            json!({ "chips": [{}] }),
            "show is missing",
        ),
        (
            &SettingName::MenuBar,
            json!({ "chips": [{ "show": "used" }] }),
            "chips has one that shows how full a limit is and names none",
        ),
        (
            &SettingName::MenuBar,
            json!({ "rings": "week" }),
            "rings is not a list of texts",
        ),
        (
            &SettingName::MenuBar,
            json!({ "icon": 1 }),
            "icon is not a text",
        ),
        (
            &SettingName::TelemetryUsage,
            json!("off"),
            "the value is neither true nor false",
        ),
    ] {
        let refused = name.settle(&value).unwrap_err();
        assert_eq!(refused.to_string(), why, "{value}");
    }
}

#[test]
fn a_value_is_written_in_one_way_and_keeps_what_nobody_here_knows() {
    let settle = |name: SettingName, value| name.settle(&value).unwrap();
    let limit = SettingName::AlertLimit {
        agent: ProviderId::new("claude-code"),
        limit: "week".to_owned(),
    };
    assert_eq!(
        settle(limit, json!({ "at": [90, 75, 90], "sound": "bell" })),
        json!({ "on": true, "at": [75, 90], "sound": "bell" })
    );
    assert_eq!(
        settle(
            SettingName::Collection("c1".to_owned()),
            json!({ "name": "Acme", "hex": null, "projects": [], "icon": { "of": 1 } })
        ),
        json!({ "name": "Acme", "order": 0, "icon": { "of": 1 } })
    );
    let pair = SettingName::ProjectPair(ProjectId::new("git:x/a"), ProjectId::new("git:x/b"));
    let value = json!({ "project": "git:x/b", "other": "git:x/a", "one": true, "because": "fork" });
    assert_eq!(settle(pair, value.clone()), value);
    // A chip of a newer Pacer's, and a field that only one client has, are passed on.
    let menubar = json!({
        "chips": [{ "show": "moon", "phase": 3 }, { "show": "used", "limit": "week" }],
        "rings": [],
        "tray": { "dark": true }
    });
    assert_eq!(settle(SettingName::MenuBar, menubar.clone()), menubar);
    // None said is not none at all: the first is the client's own, the second shows nothing.
    assert_eq!(settle(SettingName::MenuBar, json!({})), json!({}));
}

#[test]
fn it_holds_here_or_everywhere_as_its_name_says() {
    let here = WriterId::new("w1");
    for (name, change, line) in examples() {
        assert_eq!(name.scope(&here), change.scope, "{line}");
    }
    assert_eq!(
        SettingName::OnlineLimits.scope(&here),
        SettingScope::Machine(here)
    );
}

#[test]
fn where_nobody_said_anything_there_is_a_rule_that_can_be_stored() {
    for name in names() {
        if let Some(value) = name.unless_said() {
            assert_eq!(name.settle(&value), Ok(value), "{name:?}");
        }
    }
    let at = |limit: &str| LimitAlert::unless_said(limit).at;
    assert_eq!(at("week"), [75]);
    assert!(at("week|Large|").is_empty());
    assert!(at("day||chat").is_empty());
}

#[test]
fn taking_it_back_is_a_change_of_the_same_setting() {
    let name = SettingName::AlertReset;
    let said = name.change(Some(json!({ "on": true })), UtcMs(1), WriterId::new("w1"));
    let back = name.change(None, UtcMs(2), WriterId::new("w2"));
    assert_eq!(said.clone().merge(back.clone()), back);
    assert_eq!(said.slot(), back.slot());
}

/// As the Mac app has it (`CollectionTests.swift`).
#[test]
fn a_folder_has_what_is_in_it_and_a_pattern_what_is_like_it() {
    for (folder, path, is_its) in [
        ("/w/acme", "/w/acme", true),
        ("/w/acme/", "/w/acme/app", true),
        ("/w/acme", "/w/acme-old", false),
        ("/w/acme", "/w", false),
        ("/", "/w/acme", true),
        ("", "/w/acme", false),
        ("C:\\w", "C:\\w\\acme", true),
        ("/w/*", "/w/acme", true),
        ("/w/*", "/w/acme/app", false),
        ("/w/**", "/w/acme/app", true),
        ("/w/**/web-*", "/w/web-a", true),
        ("/w/**/web-*", "/w/acme/x/web-a", true),
        ("/w/**/web-*", "/w/acme/web-a/src", false),
        ("/w/**/web-*", "/w/acme-web-a", false),
        ("/w/app?", "/w/app1", true),
        ("/w/app?", "/w/appé", true),
        ("/w/app?", "/w/app", false),
        ("/w/app?", "/w/app/", false),
        ("/w/a.b*", "/w/axb", false),
        ("/w/*-*", "/w/a-b-c", true),
    ] {
        assert_eq!(is_in(path, folder), is_its, "{folder} {path}");
    }
    let long = "/w/".to_owned() + &"a".repeat(2000);
    assert!(!is_in(&long, &("/w/".to_owned() + &"*a".repeat(50) + "b")));
}

#[test]
fn what_cannot_be_used_counts_as_not_said_and_turns_nothing_on() {
    let wrong = json!("sometimes");
    assert_eq!(
        SettingName::AlertDayCost.holding(Some(&wrong)),
        SettingName::AlertDayCost.unless_said()
    );
    assert_eq!(SettingName::OnlineLimits.holding(None), Some(json!(true)));
    let switches = [
        SettingName::OnlineLimits,
        SettingName::UpdateAutomatic,
        SettingName::TelemetryCrashes,
        SettingName::TelemetryUsage,
    ];
    for switch in switches {
        assert_eq!(switch.holding(Some(&wrong)), Some(json!(false)));
        assert_eq!(switch.holding(Some(&json!(true))), Some(json!(true)));
    }
    assert_eq!(SettingName::UpdateAutomatic.holding(None), None);
    // Both on where nobody said anything, as decided, and the same for every computer.
    for told in [SettingName::TelemetryCrashes, SettingName::TelemetryUsage] {
        assert_eq!(told.holding(None), Some(json!(true)));
        assert!(!told.is_of_this_computer());
    }
    assert_eq!(SettingName::MenuBar.holding(None), None);
}

#[test]
fn the_port_of_the_api_is_off_and_for_this_computer_where_nothing_was_said() {
    let name = SettingName::ApiPort;
    let usual = json!({ "address": "127.0.0.1", "on": false, "port": 7223 });
    assert_eq!(name.holding(None), Some(usual.clone()));
    // What a newer Pacer means by that nobody here knows, so nobody listens.
    assert_eq!(name.holding(Some(&json!({ "port": [1, 2] }))), Some(usual));
    assert_eq!(
        name.settle(&json!({})).unwrap(),
        json!({ "address": "127.0.0.1", "on": true, "port": 7223 })
    );
}

/// Whatever somebody calls their computer is theirs to say.
#[test]
fn an_address_is_whatever_can_be_one() {
    let at = |address: &str| ApiPort::read(&json!({ "address": address }));
    for (address, is_here, url) in [
        ("127.0.0.1", true, "http://127.0.0.1:7223"),
        (" localhost ", true, "http://localhost:7223"),
        ("::1", true, "http://[::1]:7223"),
        ("0.0.0.0", false, "http://0.0.0.0:7223"),
        ("::", false, "http://[::]:7223"),
        ("100.64.0.7", false, "http://100.64.0.7:7223"),
        ("mac.acme.example", false, "http://mac.acme.example:7223"),
        ("fe80::1%en0", false, "http://[fe80::1%en0]:7223"),
    ] {
        let port = at(address).unwrap();
        assert_eq!(port.is_for_this_computer(), is_here, "{address}");
        assert_eq!(port.url(), url);
    }
    for wrong in [
        "http://localhost",
        "localhost:1",
        "[::1]",
        "a b",
        "a\u{1}",
        "u@h",
    ] {
        assert!(at(wrong).is_err(), "{wrong}");
    }
}
