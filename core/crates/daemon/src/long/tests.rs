use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

use pacer_api::{About, WindowName, WindowNames};
use pacer_domain::{Fact, ModelId, Request, SessionId, Switcher, WriterId, Zone};
use pacer_ports::testing::{FlatRules, ManualClock, MemoryStore};
use pacer_ports::{Batch, Store, WriterRole};
use serde_json::{Value, json};

use super::*;
use crate::hub::Parts;
use crate::testing;
use crate::token::TokenFile;

/// 2026-03-07 12:00 UTC.
const NOW: i64 = 1_772_884_800_000;
const HOUR: i64 = 60 * 60 * 1000;

/// A connection that takes everything.
#[derive(Default)]
struct Taken(Vec<u8>);

impl Read for Taken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
}

impl Write for Taken {
    fn write(&mut self, piece: &[u8]) -> io::Result<usize> {
        self.0.extend(piece);
        Ok(piece.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Line for Taken {
    fn patience(&self, _: Duration) -> io::Result<()> {
        Ok(())
    }
}

struct World {
    store: Arc<MemoryStore>,
    hub: Arc<Hub>,
}

impl World {
    fn new(facts: impl IntoIterator<Item = Fact>) -> Self {
        let store = Arc::new(MemoryStore::with_id(WriterId::new("w1")));
        let names = WindowNames::new([WindowName {
            window: "week",
            field: "week",
            label: "Week",
            group: "weekly",
        }]);
        let hub = Hub::new(Parts {
            store: store.clone(),
            clock: Arc::new(ManualClock::at(UtcMs(NOW))),
            zone: Box::new(|_| Zone::fixed(-300)),
            names,
            about: About::new("0", "w1".to_owned(), &[]),
            token: TokenFile::of("/nowhere".as_ref()),
            switcher: Box::new(Switcher::default),
            say: Box::new(|_| {}),
        });
        let world = Self { store, hub };
        world.store(facts);
        world
    }

    fn store(&self, facts: impl IntoIterator<Item = Fact>) {
        let batch = Batch {
            facts: facts.into_iter().collect(),
            ..Batch::default()
        };
        let mut ledger = self.store.writer(WriterRole::Daemon).unwrap();
        ledger.apply(batch, &FlatRules::default()).unwrap();
    }

    /// The status and the body.
    fn ask(&self, target: &str) -> (u16, String) {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut line = Taken::default();
        answer(&mut line, &self.hub, Guest::Owner, path, query).unwrap();
        let text = String::from_utf8(line.0).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        (head[9..12].parse().unwrap(), body.to_owned())
    }

    fn json(&self, target: &str) -> Value {
        let (status, body) = self.ask(target);
        assert_eq!(status, 200, "{target}: {body}");
        serde_json::from_str(&body).unwrap()
    }

    /// Of each row of `/v1/usage`, what `fields` say.
    fn rows(&self, query: &str, fields: &[&str]) -> Value {
        let mut answer = self.json(&format!("/v1/usage?{query}"));
        let Value::Array(rows) = answer["rows"].take() else {
            panic!("no rows");
        };
        let of_row = |row: Value| fields.iter().map(|name| row[name].clone()).collect();
        rows.into_iter().map(of_row).collect::<Vec<Value>>().into()
    }
}

/// Five tokens of output, `hours` ago.
fn request(id: &str, hours: i64, session: &str, folder: &str) -> Request {
    let at = NOW - hours * HOUR;
    Request {
        session: Some(SessionId::new(session)),
        ..testing::request(&WriterId::new("w1"), id, at, Some(folder))
    }
}

fn link(session: &str, account: &str) -> Fact {
    let link = json!({ "provider": "agent-a", "writer": "w1", "at": NOW - 100 * HOUR,
        "account": format!("maker/{account}"), "session": session, "evidence": "response" });
    Fact::Account(serde_json::from_value(link).unwrap())
}

fn reading(minutes: i64, window: &str, percent: u32) -> Fact {
    let at = NOW - minutes * 60_000;
    let reading = json!({ "provider": "agent-a", "writer": "w1", "at": at, "source": "plugin",
        "account": "maker/acme", "window": window, "window_kind": "fixed",
        "length_ms": 7 * 24 * HOUR, "scope": "account", "fraction": f64::from(percent) / 100.0,
        "resets": NOW + HOUR });
    Fact::Limit(serde_json::from_value(reading).unwrap())
}

/// Somebody looked at `folder`, which is a repository of Acme's.
fn look(folder: &str) -> Fact {
    let look = json!({ "provider": "agent-a", "writer": "w1", "at": NOW, "folder": folder,
        "state": "repository", "repo": { "main": folder, "top": folder,
            "remotes": [{ "name": "origin", "address": "git.example/acme/app" }] } });
    Fact::Folder(serde_json::from_value(look).unwrap())
}

fn history() -> World {
    World::new([
        Fact::from(Request {
            client: Some("2.1.0".into()),
            ..request("r1", 30, "s1", "/w/acme")
        }),
        Request {
            client: Some("2.2.0".into()),
            ..request("r2", 2, "s1", "/w/acme")
        }
        .into(),
        Request {
            model: Some(ModelId::new(FlatRules::UNPRICED)),
            ..request("r3", 2, "s2", "/w/globex")
        }
        .into(),
        link("s1", "acme-1"),
        look("/w/acme"),
    ])
}

#[test]
fn an_answer_is_one_line_and_says_what_it_is_of() {
    let world = history();
    let (status, body) = world.ask("/v1/usage?from=2026-03-07&by=model&model=model-a");
    assert_eq!(status, 200);
    let expected = concat!(
        r#"{"schemaVersion":1,"generatedAt":"2026-03-07T12:00:00Z","revision":5,"#,
        r#""from":"2026-03-07T05:00:00Z","grain":"all","by":["model"],"rows":["#,
        r#"{"model":"model-a","requests":1,"sessions":1,"firstAt":"2026-03-07T10:00:00Z","#,
        r#""lastAt":"2026-03-07T10:00:00Z","input":0,"output":5,"cacheRead":0,"#,
        r#""cacheCreation5m":0,"cacheCreation1h":0,"costUSD":0.000000015,"cost":{"input":0,"#,
        r#""output":0.000000015,"cacheRead":0,"cacheCreation5m":0,"cacheCreation1h":0},"#,
        r#""unpriced":0}],"allUnderstood":true}"#,
    );
    assert_eq!(body, expected);
}

#[test]
fn rows_are_of_whatever_is_asked_for() {
    let world = history();
    let of = |query, fields: &[&str]| world.rows(query, fields);
    // Days are those of this computer, where it is earlier than in UTC.
    assert_eq!(
        of("grain=day", &["date", "requests", "sessions"]),
        json!([["2026-03-06", 1, 1], ["2026-03-07", 2, 2]])
    );
    assert_eq!(
        of("grain=month", &["month", "requests"]),
        json!([["2026-03", 3]])
    );
    assert_eq!(
        of("grain=hour&session=s1", &["at", "requests"]),
        json!([["2026-03-06T06:00:00Z", 1], ["2026-03-07T10:00:00Z", 1]])
    );
    assert_eq!(
        of("by=folder", &["folder", "output"]),
        json!([["/w/acme", 10], ["/w/globex", 5]])
    );
    assert_eq!(of("folder=/w", &["output"]), json!([]));
    // No price is not a price of zero.
    assert_eq!(
        of("by=model", &["model", "costUSD", "unpriced"]),
        json!([["model-a", 0.000_000_03, 0], ["model-unpriced", null, 1]])
    );
    assert_eq!(
        of(
            "by=agent&model=model-a&model=model-unpriced",
            &["agent", "requests"]
        ),
        json!([["agent-a", 3]])
    );
}

#[test]
fn what_nobody_is_known_for_can_be_asked_for() {
    let world = history();
    let of = |query, fields: &[&str]| world.rows(query, fields);
    assert_eq!(
        of("by=account", &["account", "requests"]),
        json!([["unattributed", 1], ["acme-1", 2]])
    );
    assert_eq!(
        of("account=acme-1", &["requests", "account"]),
        json!([[2, null]])
    );
    assert_eq!(
        of("account=unattributed&by=session", &["session", "requests"]),
        json!([["s2", 1]])
    );
    let sessions = world.json("/v1/usage?account=unattributed&by=session");
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 1);
    for (query, why) in [
        ("account=globex-9", "Known: acme-1, unattributed"),
        ("account=unattributed&account=acme-1", "no other account"),
        ("grain=week", "Known: all"),
        ("from=2026-03-08&to=2026-03-01", "before it begins"),
    ] {
        let (status, told) = world.ask(&format!("/v1/usage?{query}"));
        assert_eq!(status, 400);
        assert!(told.contains(why), "{told}");
    }
}

#[test]
fn ids_are_told_with_what_they_stand_for() {
    let world = history();
    let answer = world.json("/v1/usage?by=session&session=s1");
    assert_eq!(
        answer["sessions"],
        json!([{ "id": "s1", "client": "2.2.0", "model": "model-a", "project": "git:git.example/acme/app" }])
    );
    let acme = json!({ "id": "git:git.example/acme/app", "name": "acme", "path": "/w/acme",
        "repository": "https://git.example/acme/app" });
    assert_eq!(answer["projects"], json!([acme]));
    let answer = world.json("/v1/usage?by=project&project=git:git.example/acme/app");
    assert_eq!(answer["projects"], json!([acme]));
    assert_eq!(answer["rows"][0]["project"], "git:git.example/acme/app");
    assert_eq!(answer.get("sessions"), None);
}

#[test]
fn readings_come_as_they_were_told() {
    let world = World::new([
        reading(3000, "week", 10),
        reading(10, "week", 40),
        reading(5, "day", 7),
        reading(1, "week", 41),
    ]);
    let of = |query: &str| world.json(&format!("/v1/limits/readings?account=acme&{query}"));
    let answer = of("");
    assert_eq!(answer["account"], "acme");
    assert_eq!(answer["from"], "2026-03-06T12:00:00Z");
    assert_eq!(
        answer["readings"][0],
        json!({ "window": "week", "at": "2026-03-07T11:50:00Z", "usedPercent": 40,
            "resetsAt": "2026-03-07T13:00:00Z", "source": "plugin" })
    );
    assert_eq!(answer["readings"].as_array().unwrap().len(), 3);
    assert_eq!(
        answer["windows"],
        json!([
            { "identity": "day", "label": "day", "group": "weekly", "lengthSeconds": 604_800 },
            { "identity": "week", "label": "Week", "group": "weekly", "lengthSeconds": 604_800 }
        ])
    );
    let answer = of("from=2026-03-01&window=week&to=2026-03-07T11:59:00Z");
    assert_eq!(answer["readings"].as_array().unwrap().len(), 2);
    assert_eq!(answer["windows"].as_array().unwrap().len(), 1);
    let nobodys = world.json("/v1/limits/readings?account=unattributed");
    assert_eq!(
        (&nobodys["readings"], &nobodys["windows"]),
        (&json!([]), &json!([]))
    );
}

#[test]
fn a_long_answer_takes_several_looks_and_lacks_nothing() {
    let all = PAGE as i64 * 2 + 500;
    let percent = |minute: i64| (minute % 100) as u32;
    let readings = (1..=all).map(|minute| reading(minute, "week", percent(minute)));
    let world = World::new(readings);
    let answer = world.json("/v1/limits/readings?account=acme&from=2026-03-01");
    let told = answer["readings"].as_array().unwrap();
    let told: Vec<_> = told
        .iter()
        .map(|it| it["usedPercent"].as_f64().unwrap())
        .collect();
    let expected: Vec<_> = (1..=all).rev().map(|it| f64::from(percent(it))).collect();
    assert_eq!(told, expected);
}

#[test]
fn a_line_needs_the_ends_of_each_stretch_and_every_fall() {
    let told = [
        (59, "week", 10),
        (50, "week", 11),
        (40, "week", 12),
        (35, "week", 1),
        (34, "day", 5),
        (33, "week", 2),
        (31, "week", 3),
        (20, "week", 4),
    ];
    let world = World::new(told.map(|(ago, window, used)| reading(ago, window, used)));
    let of = |query: &str| {
        let answer = world.json(&format!(
            "/v1/limits/readings?account=acme&window=week{query}"
        ));
        let told = answer["readings"].as_array().unwrap().iter();
        let told = told.map(|it| it["usedPercent"].as_f64().unwrap());
        told.collect::<Vec<_>>()
    };
    assert_eq!(of("").len(), 7);
    // 11 is between 10 and 12. 12 is where it fell, and 2 between 1 and 3.
    assert_eq!(of("&stretch=1800"), [10.0, 12.0, 1.0, 3.0, 4.0]);
    assert_eq!(of("&stretch=60").len(), 7);
}

#[test]
fn what_changed_is_told_until_a_revision() {
    use pacer_api::Changed;
    use pacer_engine::{Freshness, News, State};
    use pacer_ports::{Revision, Topic};

    let world = history();
    let hear = |from, to, topics: &[Topic], looked| {
        let news = News {
            from: Revision(from),
            to: Revision(to),
            topics: topics.iter().copied().collect(),
            oldest: None,
            ends: None,
            read: None,
            looked,
        };
        let fresh = Freshness {
            state: State::CaughtUp,
            sources: vec![],
            folders_left: 0,
            news,
        };
        world.hub.hear(&fresh, vec![], 0);
    };
    let since = |revision: u64| {
        let changes = world.hub.changes_since(Some(Revision(revision)));
        (changes.revision, changes.topics)
    };
    let all = || Changed::ALL.to_vec();
    assert_eq!(world.hub.changes_since(None).topics, all());
    // What was before the first look is not known.
    hear(4, 6, &[Topic::Usage, Topic::Folders], 0);
    assert_eq!(since(3), (6, all()));
    assert_eq!(since(4), (6, vec![Changed::Usage]));
    assert_eq!(since(6), (6, vec![]));
    hear(6, 8, &[Topic::Limits], 1);
    assert_eq!(since(6), (8, vec![Changed::Limits, Changed::Projects]));
    let three = vec![Changed::Usage, Changed::Limits, Changed::Projects];
    assert_eq!(since(5), (8, three));
    // Somebody else wrote 9, and of a store that has come to 10 nothing can know 12.
    hear(9, 10, &[], 0);
    assert_eq!(since(8), (10, all()));
    assert_eq!(since(12), (10, all()));
    assert_eq!(since(9), (10, vec![]));
}
