//! What somebody set up in the app, and what of it is set here.

// A helper that fails is a failed test.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::fs;

use pacer_domain::settings::SettingName;
use pacer_domain::{Fact, ProjectId, SettingChange, UtcMs};
use pacer_import_mac::{Kind, Left};
use pacer_ports::{Batch, Store, Views, WriterRole};
use serde_json::{Value, json};

use common::{DAY, Mac, NOON, Rules};

const APP: &str = "git:git.example.com/acme/app";
const SITE: &str = "folder:this-mac:/work/globex/site";

fn project(id: &str) -> ProjectId {
    ProjectId::new(id)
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
            (Kind::Budget, 2),
            (Kind::Collection, 2),
            (Kind::Folders, 2),
            (Kind::Limit, 2),
            (Kind::Rule, 3),
            (Kind::Alert, 4),
        ]
    );
    assert_eq!(done.otherwise, 0);
    assert_eq!(done.left, [(Left::OfOneAccount, 1)].into());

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
            json!({"hex": "#2f80ed"}),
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
    ] {
        assert_eq!(value(&mac, &name), Some(expected), "{}", name.key());
    }
    // The app still says its alerts itself. And nobody has to say what holds anyway.
    assert_eq!(said(&mac).len(), 17);

    let check = mac.check_as_it_is();
    assert!(check.holds(), "{check:#?}");
    // The pair needs no word any more: they are one.
    assert_eq!(check.settings.there, 17);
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
    let before = said(&mac);
    let done = mac.set_up();
    // The pair is not even looked for.
    assert_eq!(done.otherwise, 3);
    let after = said(&mac);
    for name in &names {
        assert_eq!(after[&name.key()], before[&name.key()], "{}", name.key());
    }
    assert!(!after.contains_key(&SettingName::ProjectColor(project(APP)).key()));
    let check = mac.check_as_it_is();
    assert!(check.holds(), "{check:#?}");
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
    assert_eq!(done.left[&Left::InAnothers], 2);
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
    assert_eq!(done.left[&Left::OneRepository], 1);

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
    assert_eq!(done.left[&Left::Unreadable], 6);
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
    assert_eq!(done.stored.get(&Kind::Alert), None);
    assert_eq!(done.stored[&Kind::Limit], 1);
    assert!(mac.check_as_it_is().holds());
}
