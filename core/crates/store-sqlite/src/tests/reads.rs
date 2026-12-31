//! What the writer reads to take something in: by an index, and as much in a store of a
//! million readings as in one of a hundred thousand. A daemon takes in a request every few
//! seconds and a plugin's message with nearly every answer, for weeks.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use pacer_domain::{
    AccountId, AccountLink, Evidence, Extras, Fact, FolderObservation, FolderState, LimitReading,
    ProviderId, Request, SessionId, SourceId, UtcMs, WriterId,
};
use pacer_ports::testing::FlatRules;
use pacer_ports::{Batch, Ledger, Rederive, Store, WriterRole};
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use rusqlite::types::Value;
use rusqlite::{Connection, StatementStatus, params, params_from_iter};

use super::dice::{self, Dice, START};
use crate::SqliteStore;
use crate::file;
use crate::ledger::SqliteLedger;
use crate::limits::{self, Readings};
use crate::lock::WriterLock;
use crate::testing::Folder;

/// The tables of facts: each holds hundreds of thousands of rows after a few months.
const FACTS: [&str; 3] = ["reading", "request", "record"];

const MINUTE: i64 = 60_000;

/// What each statement did, while it was asked to listen.
#[derive(Default)]
pub struct Heard {
    /// Every statement the writer ran, as it was written.
    all: BTreeSet<String>,
    /// Where SQLite's count of steps was when each began, by statement.
    begun: HashMap<String, Vec<i64>>,
    pub listening: bool,
    pub ran: Ran,
}

/// For each statement: how often it ran, and the steps of SQLite's machine it took. Each row it
/// looks at takes a few.
pub type Ran = BTreeMap<String, (u32, i64)>;

impl Heard {
    fn hear(&mut self, event: &TraceEvent<'_>) {
        let steps = |statement: &rusqlite::trace::StmtRef<'_>| {
            i64::from(statement.get_status(StatementStatus::VmStep))
        };
        match event {
            TraceEvent::Stmt(statement, _) => {
                let sql = statement.sql().into_owned();
                self.begun
                    .entry(sql.clone())
                    .or_default()
                    .push(steps(statement));
                self.all.insert(sql);
            }
            TraceEvent::Profile(statement, _) => {
                let sql = statement.sql();
                // SQLite counts from when the statement was made, over every time it ran.
                let begun = self.begun.get_mut(&*sql).and_then(Vec::pop);
                if let Some(begun) = begun.filter(|_| self.listening) {
                    let ran = self.ran.entry(sql.into_owned()).or_default();
                    *ran = (ran.0 + 1, ran.1 + steps(statement) - begun);
                }
            }
            _ => {}
        }
    }
}

/// Has a connection tell what it runs.
pub fn listen(db: &mut Connection) -> Arc<Mutex<Heard>> {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let into = Arc::clone(&heard);
    let events = TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE;
    let hear = move |event: TraceEvent<'_>| {
        into.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .hear(&event);
    };
    db.trace_v2(events, Some(hear)).unwrap();
    heard
}

/// A writer of the store in `folder` that tells what it ran, with nothing in its memory yet.
struct Writer {
    ledger: SqliteLedger,
    heard: Arc<Mutex<Heard>>,
    rules: FlatRules,
}

impl Writer {
    fn of(folder: &Path) -> Self {
        let lock = WriterLock::take(folder, WriterRole::Daemon).unwrap();
        let mut db = file::write(&file::path(folder)).unwrap();
        let heard = listen(&mut db);
        Self {
            ledger: SqliteLedger::new(db, lock),
            heard,
            rules: FlatRules::default(),
        }
    }

    fn heard(&self) -> MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn apply(&mut self, facts: Vec<Fact>) {
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        self.ledger.apply(batch, &self.rules).unwrap();
    }

    /// What the statements did to take these in.
    fn counted(&mut self, facts: Vec<Fact>) -> Ran {
        self.heard().listening = true;
        self.apply(facts);
        let mut heard = self.heard();
        heard.listening = false;
        std::mem::take(&mut heard.ran)
    }
}

pub fn link(session: &str, account: &str, at: i64) -> Fact {
    AccountLink {
        provider: ProviderId::new("claude-code"),
        writer: WriterId::new("w1"),
        at: UtcMs(at),
        account: Some(AccountId::in_realm("anthropic", account)),
        session: Some(SessionId::new(session)),
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    }
    .into()
}

pub fn request(session: &str, at: i64) -> Fact {
    let request = dice::request_named(UtcMs(at), format!("req-{session}-{at}"));
    Request {
        session: Some(SessionId::new(session)),
        ..request
    }
    .into()
}

fn limit_reading(session: &str, at: i64, account: Option<&str>) -> LimitReading {
    LimitReading {
        session: Some(SessionId::new(session)),
        at: UtcMs(at),
        account: account.map(|account| AccountId::in_realm("anthropic", account)),
        ..Dice::new(vec![]).reading()
    }
}

/// As a plugin tells it, with the account; as a statusline does, without.
pub fn reading(session: &str, at: i64, account: Option<&str>) -> Fact {
    limit_reading(session, at, account).into()
}

/// A plugin's word that the answers of a session are not heard any more.
fn unheard(session: &str, at: i64) -> Fact {
    LimitReading {
        source: SourceId::new("plugin-usage"),
        unheard: true,
        ..limit_reading(session, at, None)
    }
    .into()
}

/// The work of a session from `at` on: a link to acme, readings that name no account, one that
/// says the session is not heard, and requests.
fn worked(session: &str, at: i64) -> Vec<Fact> {
    let mut facts = vec![link(session, "acme", at)];
    facts.extend((1..5).map(|minute| reading(session, at + minute * MINUTE, None)));
    facts.push(unheard(session, at + 30 * MINUTE));
    facts.extend((0..8).map(|step| request(session, at + step * 2 * MINUTE)));
    facts
}

/// So many readings in all, of a few thousand other sessions, put in as SQL: made one by one
/// they would take minutes. Copies of the readings there are, so that each is one that could
/// have been stored, and before them in time.
fn fill(folder: &Path, readings: i64) {
    const SESSIONS: i64 = 5_000;
    let db = Connection::open(file::path(folder)).unwrap();
    db.execute_batch("PRAGMA cache_size = -200000").unwrap();
    let one = |sql: &str| -> i64 { db.query_row(sql, [], |row| row.get(0)).unwrap() };
    let (open, unheard) = (
        one("SELECT max(n) FROM reading WHERE open = 1"),
        one("SELECT max(n) FROM reading WHERE open = 2"),
    );
    let more = readings - one("SELECT count(*) FROM reading");
    let count = "WITH RECURSIVE k(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM k WHERE i + 1 < ?1)";
    let sessions = format!("{count} INSERT INTO text (text) SELECT 'other-' || i FROM k");
    db.execute(&sessions, [SESSIONS]).unwrap();
    let first = one("SELECT id FROM text WHERE text = 'other-0'");
    let last = one("SELECT changes FROM meta");
    let sql = "CREATE TEMP TABLE one AS SELECT * FROM reading WHERE n IN (?1, ?2)";
    db.execute(sql, [open, unheard]).unwrap();
    let copies = format!(
        "{count} INSERT INTO reading SELECT ?2 + 1 + i, -1 - i, series, said, ?3 + i % ?4, \
         ?5 - 1000 * (i + 1), fraction, resets, rest, open, dated \
         FROM k JOIN temp.one ON one.n = CASE WHEN i % 20 = 0 THEN ?6 ELSE ?7 END"
    );
    let values = params![more, last, first, SESSIONS, START, unheard, open];
    db.execute(&copies, values).unwrap();
    db.execute("UPDATE meta SET changes = (SELECT max(n) FROM reading)", [])
        .unwrap();
    assert_eq!(one("SELECT count(*) FROM reading"), readings);
}

/// What three take-ins ran on a store of so many readings, by a writer that has nothing in
/// its memory yet: one request of a session the store knows; what a plugin sends with an
/// answer, a link that says again whose another session is and a reading; and a request of
/// the first session again.
fn take_ins(readings: i64) -> [Ran; 3] {
    let folder = Folder::new();
    drop(SqliteStore::open(folder.path()).unwrap());
    {
        let mut writer = Writer::of(folder.path());
        for n in 0..10 {
            writer.apply(worked(&format!("s{n}"), START + n * MINUTE));
        }
    }
    fill(folder.path(), readings);
    let mut writer = Writer::of(folder.path());
    let later = START + 60 * MINUTE;
    let first = writer.counted(vec![request("s3", later)]);
    // While the other session works: what it did since is looked at again.
    let (s5, working) = ("s5", START + 12 * MINUTE);
    let inbox = vec![
        link(s5, "acme", working),
        reading(s5, working, Some("acme")),
    ];
    let inbox = writer.counted(inbox);
    let again = writer.counted(vec![request("s3", later + 1_000)]);
    [first, inbox, again]
}

fn steps(ran: &Ran) -> i64 {
    ran.values().map(|(_, steps)| steps).sum()
}

fn runs(ran: &Ran, of: &str) -> u32 {
    let of = ran.iter().filter(|(sql, _)| sql.contains(of));
    of.map(|(_, (runs, _))| runs).sum()
}

/// Reading the whole table of readings for every session it was asked about made each request
/// 144 M instructions on a store of 168,000 readings, and a plugin's message 505 M.
#[test]
fn a_take_in_reads_as_much_however_many_readings_there_are() {
    let some = take_ins(100_000);
    let many = take_ins(1_000_000);
    assert_eq!(
        some, many,
        "steps for each statement, by 100,000 and 1,000,000 readings"
    );
    let [request, inbox, again] = &some;
    // Reading the whole table took three steps for each reading: 300,000 for every session
    // looked up, and 3,000,000 in the larger store.
    let most = [
        ("a request", request, 1_000),
        ("a plugin's message", inbox, 2_000),
    ];
    for (what, ran, most) in most {
        assert!(steps(ran) < most, "{what}: {} steps: {ran:#?}", steps(ran));
    }
    // The link was about another session: whose the first one's work is, is still known.
    for looked_up in ["FROM record WHERE about = ?1 AND kind = ?2", "open = 2"] {
        assert_eq!(runs(again, looked_up), 0, "{looked_up}: {again:#?}");
    }
    assert_eq!(runs(request, "open = 2"), 1, "{request:#?}");
}

/// Which windows are open is asked for every gate, every `pacer status` and every look of a
/// `pacer wait`, in every session. It was answered by going past every reading that tells of
/// one: 313,302 steps on the owner's store on 2026-12-24, where 22,353 readings told of 26
/// windows. Now it goes from one window to the next in the index.
#[test]
fn the_open_limits_are_found_however_many_readings_tell_of_them() {
    const HOUR: i64 = 60 * MINUTE;
    let asked = |readings: i64| {
        let folder = Folder::new();
        drop(SqliteStore::open(folder.path()).unwrap());
        let last = LimitReading {
            resets: Some(UtcMs(START + 5 * HOUR)),
            ..limit_reading("s1", START, Some("acme"))
        };
        Writer::of(folder.path()).apply(vec![last.clone().into()]);
        {
            // The same window read every second before that, put in as SQL as in `fill`.
            let db = Connection::open(file::path(folder.path())).unwrap();
            db.execute_batch("CREATE TEMP TABLE one AS SELECT * FROM reading")
                .unwrap();
            let copies = "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < ?1) \
                          INSERT INTO reading SELECT n + i, -i, series, said, session, \
                          at - 1000 * i, fraction, resets, rest, open, dated FROM k JOIN temp.one";
            db.execute(copies, [readings - 1]).unwrap();
            db.execute("UPDATE meta SET changes = (SELECT max(n) FROM reading)", [])
                .unwrap();
        }
        let mut reader = file::read(&file::path(folder.path())).unwrap();
        let heard = listen(&mut reader.db);
        heard.lock().unwrap().listening = true;
        // Before any of them, at the last one, and when the window is over.
        let nows = [START - readings * 1000, START, START + 5 * HOUR];
        let open =
            nows.map(|now| limits::open(&reader.db, &mut Readings::default(), UtcMs(now)).unwrap());
        assert_eq!(open, [vec![], vec![last], vec![]]);
        let ran = std::mem::take(&mut heard.lock().unwrap().ran);
        steps(&ran)
    };
    let (few, many) = (asked(10), asked(20_000));
    assert_eq!(
        few, many,
        "steps with 10 readings of a window and with 20,000"
    );
    assert!(few < 600, "{few} steps");
}

/// What a daemon finds in a folder that a session works in, as it looks there of its own
/// accord.
fn folder_seen(folder: &str, at: i64) -> Fact {
    FolderObservation {
        provider: ProviderId::new("claude-code"),
        writer: WriterId::new("w1"),
        at: UtcMs(at),
        folder: folder.to_owned(),
        state: FolderState::Gone,
        temporary: false,
        repository: None,
        extras: Extras::default(),
    }
    .into()
}

/// What everybody who waits looks for every 2 s moves with a reading and with a link to an
/// account, which the limits and the logins are read from, and with nothing else. While every
/// record moved it, a daemon that had looked at a session's folder had every wait look at
/// once, and all its later looks came as much sooner: one recorded case in six ended a second
/// late beside a daemon on a loaded machine.
#[test]
fn only_readings_and_links_are_news_of_the_limits() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    let mark = |store: &SqliteStore| store.limits_mark(UtcMs(START + 24 * 60 * MINUTE));
    let mark = |store: &SqliteStore| mark(store).unwrap();
    let mut writer = Writer::of(folder.path());
    writer.apply(worked("s1", START));
    let before = mark(&store);

    writer.apply(vec![request("s1", START + 40 * MINUTE)]);
    assert_eq!(mark(&store), before, "a request");
    writer.apply(vec![folder_seen("/w/acme", START + 41 * MINUTE)]);
    assert_eq!(mark(&store), before, "what is in a folder");

    writer.apply(vec![link("s2", "globex", START + 42 * MINUTE)]);
    let linked = mark(&store);
    assert_ne!(linked, before, "a link to an account");
    writer.apply(vec![folder_seen("/w/globex", START + 43 * MINUTE)]);
    assert_eq!(mark(&store), linked, "what is in a folder, after a link");
    // Whoever looks for the first time finds the same, from the end of the table.
    let another = SqliteStore::open(folder.path()).unwrap();
    assert_eq!(mark(&another), linked);

    writer.apply(vec![reading("s2", START + 44 * MINUTE, Some("globex"))]);
    assert_ne!(mark(&store), linked, "a reading");
    assert_eq!(mark(&another), mark(&store));
}

/// A plugin says whose a session is with nearly every answer. Where that is what was known, it
/// moves no request, sum or reading to another account, and writes none again.
#[test]
fn a_link_that_says_what_was_known_writes_only_itself() {
    let folder = Folder::new();
    drop(SqliteStore::open(folder.path()).unwrap());
    let mut writer = Writer::of(folder.path());
    writer.apply(worked("s1", START));
    // The session was said to be unheard at 30 minutes: a reading after that, naming no
    // account, has none until a link says whose again. A request stays with acme.
    let mut later: Vec<_> = (1..60)
        .map(|minute| request("s1", START + minute * MINUTE))
        .collect();
    later.extend((5..10).map(|minute| reading("s1", START + minute * MINUTE, None)));
    writer.apply(later);
    let (moved, sums) = (
        "UPDATE request SET used",
        "INTO usage (slot, work, account, id",
    );
    for minute in [5, 6, 40] {
        let before = writer.ledger.connection().total_changes();
        let ran = writer.counted(vec![link("s1", "acme", START + minute * MINUTE)]);
        let changed = writer.ledger.connection().total_changes() - before;
        // The link's record, and the number of the last change.
        assert_eq!(changed, 2, "{ran:#?}");
        // It did look at the work it could be about.
        assert!(runs(&ran, "FROM request WHERE used = ?1") > 0, "{ran:#?}");
        assert_eq!(runs(&ran, moved) + runs(&ran, sums), 0, "{ran:#?}");
    }
}

/// Every statement that the writer runs finds the facts it needs by an index: a store holds
/// hundreds of thousands of each, and one take-in needs a few. A scan reads every page of the
/// table, and the store is mostly those tables.
#[test]
fn the_writer_finds_facts_by_an_index() {
    let folder = Folder::new();
    let here = SqliteStore::open(folder.path()).unwrap().id().clone();
    let mut writer = Writer::of(folder.path());
    let said_here = |mut batch: Batch| {
        for fact in &mut batch.facts {
            let writer = match fact {
                Fact::Limit(reading) => &mut reading.writer,
                Fact::Account(link) => &mut link.writer,
                Fact::Request(request) => &mut request.writer,
                _ => continue,
            };
            if writer.as_str() == "w1" {
                *writer = here.clone();
            }
        }
        batch
    };
    let rules = writer.rules;
    for seed in 0..80 {
        let mut dice = Dice::seeded(seed, 4_000);
        let facts = usize::from(dice.throw(16));
        let batch = said_here(match seed % 3 {
            0 => dice.links_and_work(facts),
            _ => dice.batch(facts),
        });
        writer.ledger.clock_says(dice.clock(), &rules).unwrap();
        writer.ledger.apply(batch, &rules).unwrap();
    }
    // A lot at once, as a first fill.
    let many = said_here(Dice::seeded(80, 100_000).batch(600));
    writer.ledger.apply(many, &rules).unwrap();
    // Counted again by other rules, with batches between.
    let other = Dice::seeded(81, 10).rules();
    let mut between = (82..86).map(|seed| said_here(Dice::seeded(seed, 4_000).batch(8)));
    while writer.ledger.rederive(&other, 3).unwrap() == Rederive::More {
        if let Some(batch) = between.next() {
            writer.ledger.apply(batch, &rules).unwrap();
        }
    }
    for seed in 86..90 {
        let batch = said_here(Dice::seeded(seed, 4_000).links_and_work(12));
        writer.ledger.apply(batch, &other).unwrap();
    }
    let all = writer.heard().all.clone();
    drop(writer);

    let db = Connection::open(file::path(folder.path())).unwrap();
    let mut scans = Vec::new();
    let asks = ["SELECT", "INSERT", "UPDATE", "DELETE", "WITH", "REPLACE"];
    for sql in &all {
        let first = sql.split_whitespace().next().unwrap_or_default();
        if !asks.iter().any(|ask| first.eq_ignore_ascii_case(ask)) {
            continue;
        }
        let mut plan = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        // The plan is made without the values: none are given.
        let values = vec![Value::Null; plan.parameter_count()];
        let steps = plan.query_map(params_from_iter(values), |row| row.get::<_, String>(3));
        let steps = steps.unwrap();
        for step in steps {
            let step = step.unwrap();
            let mut words = step.split_whitespace();
            let is_scan = words.next() == Some("SCAN");
            if is_scan && words.next().is_some_and(|table| FACTS.contains(&table)) {
                scans.push(format!("{sql}\n    {step}"));
            }
        }
    }
    assert!(scans.is_empty(), "{}", scans.join("\n"));
    // Those that look up whose a session was, among them.
    for needed in ["open = 2", "about = ?1 AND kind", "INSERT INTO reading"] {
        assert!(all.iter().any(|sql| sql.contains(needed)), "{needed}");
    }
}
