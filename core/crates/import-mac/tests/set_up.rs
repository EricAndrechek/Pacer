//! What somebody set up in the app, and what of it is set here.

// A helper that fails is a failed test.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;

use pacer_domain::settings::SettingName;
use pacer_domain::{AccountId, Fact, ProjectId, SettingChange, UtcMs};
use pacer_import_mac::{Error, Kind, Left};
use pacer_ports::{Batch, Store, Views, WriterRole};
use serde_json::{Value, json};

use common::{DAY, Mac, NOON, Rules, TOKEN};

const APP: &str = "git:git.example.com/acme/app";
const SITE: &str = "folder:this-mac:/work/globex/site";
/// What the app's `pacerFNV1a` gives for `app` and `site`, which it had written down of them.
const SEED_OF_APP: &str = "f86888009b0399d1";
const SEED_OF_SITE: &str = "7be91b9424ed4425";

fn project(id: &str) -> ProjectId {
    ProjectId::new(id)
}

/// Of the app's account with this id.
fn name_of(account: &str) -> SettingName {
    SettingName::AccountName(AccountId::in_realm("anthropic", account))
}

/// Everything that was ever said in this store, by name.
fn said(mac: &Mac) -> BTreeMap<String, SettingChange> {
    let all = mac.store.settings().unwrap().value.into_iter();
    all.map(|change| (change.key.clone(), change)).collect()
}

fn value(mac: &Mac, name: &SettingName) -> Option<Value> {
    said(mac).remove(&name.key())?.value
}

/// Somebody says it here, with `pacer config`.
fn say(mac: &Mac, name: &SettingName, value: Option<Value>, at: UtcMs) {
    let value = value.map(|value| name.settle(&value).unwrap());
    let batch = Batch {
        settings: vec![name.change(value, at, mac.store.id().clone())],
        ..Batch::default()
    };
    let mut ledger = mac.store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, &Rules::default()).unwrap();
}

/// What the app's projects are here, each once.
fn projects(mac: &Mac) -> BTreeMap<String, Vec<String>> {
    let all = mac.check_as_it_is().projects.into_iter();
    all.map(|(project, here)| {
        let here = here.into_keys().flatten();
        (project, here.map(|id| id.to_string()).collect())
    })
    .collect()
}

/// More work, in these folders, that the app counts for these projects.
fn work(mac: &Mac, of: &[(&str, &str)]) {
    for (number, (folder, project)) in of.iter().enumerate() {
        let id = 100 + number;
        mac.change(&format!(
            "INSERT INTO ZTOKENSAMPLE (Z_PK, ZDEDUPKEY, ZSAMPLEDAT, ZSESSIONID, ZMODEL, \
             ZORIGINALPROJECTPATH, ZPROJECTPATH, ZACCOUNTID, ZINPUTTOKENS, ZOUTPUTTOKENS, \
             ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, ZCACHECREATION1HTOKENS) VALUES \
             ({id}, 'msg_{id}:req_{id}', {}, 's-more', 'claude-opus-4-5-20251101', '{folder}', \
             '{project}', 'acme', 1, 1, 0, 0, 0)",
            794_404_800 + id
        ));
    }
}

#[test]
fn everything_has_a_setting_here() {
    let mac = Mac::new();
    mac.take_in();
    let done = mac.set_up();
    let stored: Vec<_> = done.stored.into_iter().collect();
    assert_eq!(
        stored,
        [
            (Kind::Pair, 1),
            (Kind::Color, 1),
            (Kind::Seed, 1),
            (Kind::Budget, 2),
            (Kind::Collection, 2),
            (Kind::Folders, 2),
            (Kind::Name, 2),
            (Kind::Limit, 2),
            (Kind::Rule, 3),
            (Kind::Alert, 4),
            (Kind::Port, 1),
            (Kind::Token, 1),
            (Kind::Desktops, 1),
        ]
    );
    assert_eq!(done.otherwise, 0);
    let only = |name: &str| vec![Some(name.to_owned())];
    let left = [
        (Left::OfOneAccount, only("Saga 70%")),
        (Left::OfDesktops, only("/work/initech/claude")),
        (Left::Pace, vec![None]),
    ];
    assert_eq!(done.left, left.into());

    let home = mac.file().parent().unwrap().display().to_string();
    let old_site = "folder:this-mac:/work/globex/old-site";
    let limit = |limit: &str| SettingName::AlertLimit {
        agent: pacer_source_claude::provider(),
        limit: limit.to_owned(),
    };
    let shortest = mac.readings().iter().map(|it| it.identity()).min().unwrap();
    for (name, expected) in [
        (
            SettingName::ProjectPair(project(old_site), project(SITE)),
            json!({"project": old_site, "other": SITE, "one": true}),
        ),
        (
            SettingName::ProjectColor(project(APP)),
            json!({"hex": "#2f80ed", "seed": SEED_OF_APP}),
        ),
        (
            SettingName::ProjectColor(project(SITE)),
            json!({"seed": SEED_OF_SITE}),
        ),
        (
            SettingName::ProjectBudget(project(APP)),
            json!({"on": true, "day_usd": 20.0, "week_usd": 80.5}),
        ),
        (
            SettingName::ProjectBudget(project(SITE)),
            json!({"on": false, "week_usd": 50.0}),
        ),
        (
            SettingName::Collection("c1".to_owned()),
            json!({"name": "Clients", "hex": "#eb5757", "order": 2, "projects": [APP],
                   "inside": ["c2"], "except": ["folder:this-mac:/private/tmp/try"]}),
        ),
        (
            SettingName::Collection("c2".to_owned()),
            json!({"name": "Globex", "order": 1}),
        ),
        (
            SettingName::CollectionFolders("c1".to_owned()),
            json!({"folders": [format!("{home}/clients"), "/private/tmp"]}),
        ),
        // The other pattern was like no folder in the app either.
        (
            SettingName::CollectionFolders("c2".to_owned()),
            json!({"folders": ["/**/globex/*"]}),
        ),
        (limit(&shortest), json!({"on": true, "at": [80, 90]})),
        (
            limit("weekly_scoped|Saga|"),
            json!({"on": true, "at": [50, 90]}),
        ),
        (
            SettingName::AlertRule("r1".to_owned()),
            json!({"name": "Busy day", "on": true, "metric": "day_cost", "above": 100.0}),
        ),
        (
            SettingName::AlertRule("r2".to_owned()),
            json!({"name": "Busy week", "on": false, "metric": "week_cost", "above": 300.5,
                   "account": "anthropic/acme"}),
        ),
        (
            SettingName::AlertRule("r3".to_owned()),
            json!({"name": "Today's uncached tokens", "on": true, "metric": "day_tokens",
                   "above": 1_000_000.0}),
        ),
        (SettingName::AlertDayCost, json!({"on": true, "usd": 120.5})),
        (SettingName::AlertReset, json!({"on": true})),
        (SettingName::AlertEarlyReset, json!({"on": false})),
        (
            SettingName::AlertDaySummary,
            json!({"on": false, "hour": 20}),
        ),
        (name_of("acme"), json!({"name": "the big one"})),
        (name_of("globex"), json!({"name": "the other one"})),
        (
            SettingName::ApiPort,
            json!({"on": true, "port": 7300, "address": "192.0.2.7"}),
        ),
        (
            SettingName::DesktopFolders,
            json!({"folders": [format!("{home}/Acme/Desk"), "/work/globex/desk",
                               "/work/initech/desk"]}),
        ),
    ] {
        assert_eq!(value(&mac, &name), Some(expected), "{}", name.key());
    }
    // The app still says its alerts itself. And nobody has to say what holds anyway.
    assert_eq!(said(&mac).len(), 22);
    assert!(mac.token.is(Some(TOKEN)));

    let check = mac.check_as_it_is();
    assert!(check.holds(), "{check:#?}");
    // The pair needs no word any more: they are one. And the token is in none of them. Alerts
    // from the readings alone are what holds anyway.
    assert_eq!(check.settings.there, 24);
    assert!(!format!("{:?}", said(&mac)).contains(TOKEN));
}

#[test]
fn a_second_run_changes_nothing() {
    let mac = Mac::new();
    mac.take_in();
    mac.set_up();
    let (before, revision) = (said(&mac), mac.store.revision().unwrap());
    assert_eq!(mac.set_up().stored, BTreeMap::new());
    assert_eq!(mac.store.revision().unwrap(), revision);
    mac.take_in();
    assert_eq!(mac.set_up().stored, BTreeMap::new());
    assert_eq!(said(&mac), before);
}

/// Whenever it was, and also that something is taken back.
#[test]
fn what_was_said_here_stays() {
    const OLD: &str = "git:git.example.com/acme/first";
    let mac = Mac::new();
    mac.take_in();
    let names = [
        SettingName::ProjectPair(
            project("folder:this-mac:/work/globex/old-site"),
            project(SITE),
        ),
        // Under another name of the project.
        SettingName::ProjectColor(project(OLD)),
        SettingName::ProjectPair(project(OLD), project(APP)),
        SettingName::Collection("c1".to_owned()),
        SettingName::AlertReset,
    ];
    let values = [
        Some(
            json!({"project": "folder:this-mac:/work/globex/old-site", "other": SITE,
                    "one": false}),
        ),
        Some(json!({"hex": "#000000"})),
        Some(json!({"project": OLD, "other": APP, "one": true})),
        None,
        Some(json!({"on": false})),
    ];
    for (name, value) in names.iter().zip(values) {
        say(&mac, name, value, UtcMs(1));
    }
    let mut before = said(&mac);
    let done = mac.set_up();
    // The pair is not even looked for.
    assert_eq!(done.otherwise, 3);
    let after = said(&mac);
    // The colour stays too, and gets the one thing that nobody could say here.
    let color = before.get_mut(&names[1].key()).unwrap();
    color.value = Some(json!({"hex": "#000000", "seed": SEED_OF_APP}));
    color.at = UtcMs(2);
    for name in &names {
        assert_eq!(after[&name.key()], before[&name.key()], "{}", name.key());
    }
    assert!(!after.contains_key(&SettingName::ProjectColor(project(APP)).key()));
    let check = mac.check_as_it_is();
    assert!(check.holds(), "{check:#?}");
}

/// The first import is from before there were seeds. The second is of the same old store, some
/// days later.
#[test]
fn a_second_import_adds_the_seeds_and_changes_nothing_that_was_set_since() {
    let (first, mac) = (Mac::new(), Mac::new());
    first.take_in();
    first.set_up();
    mac.take_in();
    let home = |mac: &Mac| mac.file().parent().unwrap().display().to_string();
    let without_seeds = said(&first).into_values().filter_map(|mut change| {
        let value = change
            .value?
            .to_string()
            .replace(&home(&first), &home(&mac));
        let mut value: Value = serde_json::from_str(&value).unwrap();
        value.as_object_mut()?.remove("seed");
        let is_empty = value == json!({});
        change.value = Some(value);
        (!is_empty).then_some(change)
    });
    let batch = Batch {
        settings: without_seeds.collect(),
        ..Batch::default()
    };
    let mut ledger = mac.store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, &Rules::default()).unwrap();
    drop(ledger);
    let color = |id: &str| SettingName::ProjectColor(project(id));
    assert_eq!(value(&mac, &color(APP)), Some(json!({"hex": "#2f80ed"})));
    assert_eq!(value(&mac, &color(SITE)), None);

    let later = UtcMs(NOON + DAY);
    let app = json!({"hex": "#111111"});
    say(&mac, &color(APP), Some(app), later);
    let mine = json!({"name": "mine"});
    say(&mac, &name_of("acme"), Some(mine), later);
    let budget = SettingName::ProjectBudget(project(APP));
    say(&mac, &budget, None, later);
    let before = said(&mac);

    let facts = |mac: &Mac| (mac.requests(), mac.readings());
    let stored = facts(&mac);
    mac.take_in();
    assert_eq!(facts(&mac), stored);
    let done = mac.set_up();
    assert_eq!(done.stored, [(Kind::Seed, 2)].into());
    assert_eq!(done.otherwise, 3);
    let mut after = said(&mac);
    let seeded = |after: &mut BTreeMap<String, SettingChange>, id: &str| {
        after.remove(&color(id).key()).unwrap().value
    };
    let app = json!({"hex": "#111111", "seed": SEED_OF_APP});
    assert_eq!(seeded(&mut after, APP), Some(app));
    assert_eq!(
        seeded(&mut after, SITE),
        Some(json!({"seed": SEED_OF_SITE}))
    );
    let mut others = before;
    others.remove(&color(APP).key());
    assert_eq!(after, others);

    // And a third one finds nothing to do, also of a colour that was taken back since.
    assert!(mac.check_as_it_is().holds());
    let revision = mac.store.revision().unwrap();
    assert_eq!(mac.set_up().stored, BTreeMap::new());
    assert_eq!(mac.store.revision().unwrap(), revision);
    say(&mac, &color(SITE), None, UtcMs(NOON + 2 * DAY));
    assert_eq!(mac.set_up().stored, [(Kind::Seed, 1)].into());
    let site = value(&mac, &color(SITE));
    assert_eq!(site, Some(json!({"seed": SEED_OF_SITE})));
}

/// Two copies of a repository were two projects in the app, and are one here. That has the
/// colour of the one with most work, as it is what somebody knows it by.
#[test]
fn the_seed_is_of_the_project_with_most_of_the_work() {
    const COPY: &str = "/work/acme/copy";
    let mac = Mac::new();
    work(&mac, &[(COPY, COPY); 50]);
    mac.change(
        "INSERT INTO ZPROJECTPATHPROBE (Z_PK, ZPROBEDAT, ZPATH, ZGITROOT, ZORIGINURL) VALUES \
         (9, 794590200, '/work/acme/copy', '/work/acme/copy', 'git@git.example.com:acme/app.git')",
    );
    // The app had not written down what it makes the colour of. Then that is the folder.
    mac.change(
        "INSERT INTO ZPROJECTMETA (Z_PK, ZPROJECTPATH, ZCOLORHEX, ZUPDATEDAT) VALUES \
         (9, '/work/acme/copy', NULL, 794590400)",
    );
    mac.take_in();
    mac.set_up();
    assert_eq!(projects(&mac)[COPY], [APP]);
    let color = value(&mac, &SettingName::ProjectColor(project(APP)));
    let of_copy = "11868aafbe5bbdd4";
    assert_eq!(color, Some(json!({"hex": "#2f80ed", "seed": of_copy})));
}

/// Until it is gone the app can still be changed, and the import be run again.
#[test]
fn what_was_changed_in_the_app_since_is_set_anew() {
    let mac = Mac::new();
    mac.take_in();
    mac.set_up();
    say(
        &mac,
        &SettingName::AlertRule("r1".to_owned()),
        Some(json!({"name": "Mine", "metric": "day_cost", "above": 5})),
        UtcMs(NOON + DAY),
    );
    mac.change("UPDATE ZALERTRULE SET ZTHRESHOLDVALUE = 7 WHERE Z_PK IN (1, 3)");
    assert!(!mac.check_as_it_is().holds());
    let done = mac.set_up();
    assert_eq!((done.stored, done.otherwise), ([(Kind::Rule, 1)].into(), 1));
    let above =
        |id: &str| value(&mac, &SettingName::AlertRule(id.to_owned())).unwrap()["above"].clone();
    assert_eq!((above("r1"), above("r3")), (json!(5.0), json!(7.0)));
    assert!(mac.check_as_it_is().holds());
}

#[test]
fn a_project_of_the_apps_is_one_here() {
    let mac = Mac::new();
    work(
        &mac,
        &[
            // Folders that somebody joined, or that had no repository by the time it looked.
            ("/work/globex/old-site", "/work/globex/site"),
            ("/work/globex/site/api", "/work/globex/site"),
            ("/work/globex/site/api", "/work/globex/site"),
            // Gone, like the project it was joined with, where there never was any work.
            ("/work/initech/a", "/work/initech/all"),
            ("/work/initech/b", "/work/initech/all"),
        ],
    );
    mac.take_in();
    assert_eq!(projects(&mac)["/work/globex/site"].len(), 3);
    assert!(!mac.check_as_it_is().holds());
    assert_eq!(mac.set_up().stored[&Kind::Pair], 4);
    let projects = projects(&mac);
    assert_eq!(projects["/work/globex/site"], [SITE]);
    assert_eq!(projects["/work/acme/app"], [APP]);
    assert_eq!(
        projects["/work/initech/all"],
        ["folder:this-mac:/work/initech/all"]
    );
    assert!(mac.check_as_it_is().holds());
}

/// What is joined cannot say which part of it is whose. So where it would take another of the
/// app's projects along, it stays in several, and is told.
#[test]
fn two_projects_of_the_apps_do_not_become_one() {
    let mac = Mac::new();
    work(
        &mac,
        &[
            ("/work/globex/lib/.worktrees/fix", "/work/globex/site"),
            ("/work/globex/lib", "/work/globex/lib"),
            // What agents of Claude Desktop did, which somebody counted for a project.
            ("/sessions/calm-heron", "/work/globex/lib"),
        ],
    );
    mac.take_in();
    let done = mac.set_up();
    let both = ["/work/globex/lib", "/work/globex/site"].map(|it| Some(it.to_owned()));
    assert_eq!(done.left[&Left::InAnothers], both);
    let projects = projects(&mac);
    assert_eq!(projects["/work/globex/site"].len(), 2);
    assert_eq!(projects["/work/globex/lib"].len(), 2);
    assert!(mac.check_as_it_is().holds());
}

#[test]
fn what_somebody_took_apart_stays_apart_where_it_has_two_names() {
    let mac = Mac::new();
    // Two copies of one repository that the app was not to join: one of them has had another
    // address since, which is only a new name for this core.
    mac.change(
        "INSERT INTO ZPROJECTPATHPROBE (Z_PK, ZPROBEDAT, ZPATH, ZGITROOT, ZORIGINURL, \
         ZAUTOMERGEREJECTED) VALUES \
         (11, 794404900, '/work/acme/copy', '/work/acme/copy', 'https://git.example.com/acme/app.git', 1), \
         (12, 794404900, '/work/acme/app', '/work/acme/app', 'https://git.example.com/acme/app.git', 0)",
    );
    mac.take_in();
    let done = mac.set_up();
    assert_eq!(
        done.left[&Left::OneRepository],
        [Some("/work/acme/copy".to_owned())]
    );

    let mac = Mac::new();
    mac.change(
        "INSERT INTO ZPROJECTPATHPROBE (Z_PK, ZPROBEDAT, ZPATH, ZGITROOT, ZORIGINURL, \
         ZAUTOMERGEREJECTED) VALUES \
         (11, 794404900, '/work/acme/copy', '/work/acme/copy', 'https://git.example.com/acme/app.git', 1), \
         (12, 794404900, '/work/acme/app', '/work/acme/app', 'https://git.example.com/acme/app.git', 0)",
    );
    mac.take_in();
    let renamed = mac.facts().into_iter().find_map(|fact| match fact {
        Fact::Folder(look) if look.folder == "/work/acme/copy" => Some(look),
        _ => None,
    });
    let mut renamed = renamed.unwrap();
    renamed.at = UtcMs(NOON);
    let repository = renamed.repository.as_mut().unwrap();
    repository.made = Some(UtcMs(NOON - 1_000_000_000));
    let mut before = renamed.clone();
    before.at = UtcMs(NOON - 1);
    let new = pacer_domain::RemoteAddress::parse("https://git.example.com/acme/copy.git");
    renamed.repository.as_mut().unwrap().remotes[0].address = new;
    mac.keep(vec![before.into(), renamed.into()]);
    assert_eq!(mac.set_up().left.get(&Left::OneRepository), None);
    let copy = project("git:git.example.com/acme/copy");
    let pair = value(&mac, &SettingName::ProjectPair(copy, project(APP)));
    assert_eq!(pair.unwrap()["one"], json!(false));
}

#[test]
fn what_cannot_be_is_left_out() {
    let mac = Mac::new();
    mac.change(
        "UPDATE ZPROJECTMETA SET ZCOLORHEX = 'blue' WHERE Z_PK = 1;
         UPDATE ZPROJECTBUDGET SET ZDAILYLIMITUSD = -1 WHERE Z_PK = 1;
         UPDATE ZPROJECTBUDGET SET ZWEEKLYLIMITUSD = NULL WHERE Z_PK = 2;
         UPDATE ZPROJECTCOLLECTION SET ZEXCLUDEPATHSJSON = CAST('{' AS BLOB) WHERE Z_PK = 1;
         UPDATE ZALERTRULE SET ZMETRIC = 'moon_phase' WHERE Z_PK = 1;
         UPDATE ZALERTRULE SET ZACCOUNTID = 'default' WHERE Z_PK = 2;
         UPDATE ZALERTRULE SET ZTHRESHOLDVALUE = 250 WHERE Z_PK = 4;
         UPDATE ZALERTRULE SET ZENABLED = 0 WHERE Z_PK = 5;
         UPDATE ZALERTRULE SET ZCREATEDAT = -63114076800 WHERE Z_PK = 3;
         UPDATE ZPROJECTPATHALIAS SET ZCANONICALPATH = ZSOURCEPATH;",
    );
    mac.take_in();
    let done = mac.set_up();
    // A budget of nothing is none, and no mistake.
    let left = done.left[&Left::Unreadable].iter().flatten();
    let expected = [
        "git.example.com/acme/app",
        "git.example.com/acme/app",
        "Clients",
        "Busy day",
        "Busy week",
        "Saga 90%",
    ];
    assert_eq!(left.collect::<Vec<_>>(), expected);
    assert_eq!(done.stored.get(&Kind::Budget), None);
    assert_eq!(done.stored.get(&Kind::Pair), None);
    // Every one that was switched off is kept for when somebody switches them on.
    let saga = SettingName::AlertLimit {
        agent: pacer_source_claude::provider(),
        limit: "weekly_scoped|Saga|".to_owned(),
    };
    assert_eq!(
        value(&mac, &saga),
        Some(json!({"on": false, "at": [50, 99]}))
    );
    assert!(mac.check_as_it_is().holds());
}

#[test]
fn a_store_without_its_preferences_is_taken_as_it_is() {
    let mac = Mac::new();
    fs::remove_file(mac.preferences()).unwrap();
    assert!(!mac.old().has_preferences());
    mac.take_in();
    let done = mac.set_up();
    for kind in [Kind::Alert, Kind::Port, Kind::Token, Kind::Desktops] {
        assert_eq!(done.stored.get(&kind), None);
    }
    assert_eq!(done.stored[&Kind::Limit], 1);
    assert!(mac.token.is(None));
    assert!(mac.check_as_it_is().holds());
}

/// The app had one name for each account, whoever gave it.
#[test]
fn only_what_somebody_called_an_account_is_its_name() {
    let mac = Mac::new();
    mac.change(
        "INSERT INTO ZACCOUNT (Z_PK, ZID, ZORGANIZATIONID, ZDISPLAYNAME, ZEMAILADDRESS) VALUES \
         (3, 'initech', 'initech', 'Claude account (max)', 'alex@initech.example'), \
         (4, 'hooli', 'hooli', 'Account ooli', NULL), \
         (5, 'umbrella', 'umbrella', 'Account 5', NULL), \
         (6, 'stark', 'stark', '', NULL), \
         (7, 'wayne', 'wayne', NULL, NULL), \
         (8, 'default', NULL, 'somebody', NULL), \
         (9, 'soylent', 'soylent', 'green', NULL);",
    );
    // What it would be told by is not in the store: the switcher's own list is.
    let roster = r#"{"accounts": {
        "1": {"organizationUuid": "soylent", "alias": "green"},
        "2": {"organizationUuid": "acme", "alias": "work"},
        "3": {"organizationUuid": "globex", "organizationName": "the other one"}}}"#;
    mac.file_at_home(".claude-swap-backup/sequence.json", roster);
    mac.take_in();
    let done = mac.set_up();
    assert_eq!(done.stored[&Kind::Name], 3);
    assert_eq!(done.left[&Left::OfTheSwitcher], [Some("green".to_owned())]);
    // Of one that no server had named there is no account here.
    assert_eq!(done.left[&Left::Unreadable], [Some("somebody".to_owned())]);
    let names: Vec<_> = ["acme", "globex", "umbrella"]
        .map(|id| value(&mac, &name_of(id)).unwrap()["name"].clone())
        .into();
    assert_eq!(names, ["the big one", "the other one", "Account 5"]);
    assert!(mac.check_as_it_is().holds());
}

/// Of one that the app has changed since, what it has now. Of one that somebody gave here,
/// that, whenever it was, and also that it was taken back.
#[test]
fn a_name_that_was_given_here_stays() {
    let mac = Mac::new();
    mac.take_in();
    mac.set_up();
    assert_eq!(said(&mac)[&name_of("acme").key()].at, UtcMs(0));
    mac.change("UPDATE ZACCOUNT SET ZDISPLAYNAME = ZDISPLAYNAME || '!'");
    assert_eq!(mac.check_as_it_is().settings.missing, 2);
    let mine = Some(json!({"name": "mine"}));
    say(&mac, &name_of("acme"), mine.clone(), UtcMs(NOON));
    let done = mac.set_up();
    assert_eq!((done.stored, done.otherwise), ([(Kind::Name, 1)].into(), 1));
    assert_eq!(value(&mac, &name_of("acme")), mine);
    let other = value(&mac, &name_of("globex"));
    assert_eq!(other, Some(json!({"name": "the other one!"})));
    say(&mac, &name_of("globex"), None, UtcMs(NOON));
    assert_eq!(mac.set_up().otherwise, 2);
    assert_eq!(value(&mac, &name_of("globex")), None);
    assert!(mac.check_as_it_is().holds());
}

/// The token is in a file that does not say who wrote it.
#[test]
fn the_token_comes_with_the_port_and_only_once() {
    let mac = Mac::new();
    mac.take_in();
    let missing = mac.check_as_it_is().settings.missing;
    let without_token = |mac: &Mac| {
        let done = mac.set_up();
        assert_eq!(done.stored.get(&Kind::Token), None);
        assert!(mac.check_as_it_is().holds());
        done
    };

    // One that is there stays, and the port is as in the app all the same.
    let mine = Mac::new();
    mine.take_in();
    mine.token.set(Some("mine"));
    assert_eq!(mine.check_as_it_is().settings.missing, missing - 1);
    let done = without_token(&mine);
    assert_eq!((done.stored[&Kind::Port], done.otherwise), (1, 1));
    assert!(mine.token.is(Some("mine")));

    // Where a run was ended between the two.
    mac.token.set(Some(TOKEN));
    let done = without_token(&mac);
    assert_eq!((done.stored[&Kind::Port], done.otherwise), (1, 0));
    assert_eq!(without_token(&mac).stored, BTreeMap::new());

    // Taken away here, or never wanted.
    mac.token.set(None);
    assert_eq!(without_token(&mac).left[&Left::Token], [None]);
    assert!(mac.token.is(None));
    let open = Mac::new();
    open.take_in();
    let port = json!({"port": 7400});
    say(&open, &SettingName::ApiPort, Some(port), UtcMs(NOON));
    let done = without_token(&open);
    assert_eq!((done.otherwise, done.left[&Left::Token].len()), (1, 1));
    assert!(open.token.is(None));
    say(&open, &SettingName::ApiPort, None, UtcMs(NOON + 1));
    assert_eq!(without_token(&open).left.get(&Left::Token), None);
}

/// With the port and no token it would be open to everybody.
#[test]
fn a_port_without_its_token_is_not_set() {
    let mac = Mac::new();
    mac.take_in();
    mac.token.is_closed.set(true);
    let error = mac.try_to_set_up().unwrap_err();
    assert_eq!(error, Error::Token(ErrorKind::PermissionDenied));
    assert!(!error.to_string().contains(TOKEN));
    assert_eq!(value(&mac, &SettingName::ApiPort), None);
    assert!(!mac.check_as_it_is().holds());
    mac.token.is_closed.set(false);
    assert_eq!(mac.set_up().stored[&Kind::Token], 1);
    assert!(mac.check_as_it_is().holds());
}
