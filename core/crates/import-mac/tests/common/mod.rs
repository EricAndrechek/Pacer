//! An invented store of the Mac app in a folder of its own, and a store to fill from it.

// Each file of tests uses a part of this, and a helper that fails is a failed test.
#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{fs, io};

use pacer_domain::{
    Cost, Fact, FolderObservation, LimitReading, ModelId, PROJECT_RULES, ProjectId, ProviderId,
    Record, Request, UtcMs, WriterId, Zone, projects_of,
};
use pacer_import_mac::{
    AT_ONCE, Check, Error, OldStore, SetUp, Step, TakenIn, Target, TokenPlace, Transcripts as Read,
    check, set_up, take_in,
};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, Cursor, Deriver, Secret, Store, UsageSource, Views, WriterRole};
use pacer_source_claude::{Places, Transcripts};
use rusqlite::Connection;

/// 2026-03-07 12:00 UTC, which most of the rows are around.
pub const NOON: i64 = 1_772_884_800_000;
pub const MINUTE: i64 = 60_000;
pub const DAY: i64 = 24 * 60 * MINUTE;

pub const OPUS: &str = "claude-opus-4-5-20251101";

/// Simple prices, and projects by the real rule: what is a project here decides what somebody
/// joined.
#[derive(Default)]
pub struct Rules(FlatRules);

impl Deriver for Rules {
    fn cost_version(&self, provider: &ProviderId, model: &ModelId) -> u64 {
        self.0.cost_version(provider, model)
    }

    fn project_version(&self) -> u64 {
        PROJECT_RULES
    }

    fn cost(&self, request: &Request) -> Option<Cost> {
        self.0.cost(request)
    }

    fn projects(
        &self,
        writer: &WriterId,
        folder: &str,
        looks: &[&FolderObservation],
    ) -> Vec<(UtcMs, ProjectId)> {
        projects_of(writer, folder, looks)
    }
}

/// The token in `preferences.plist`.
pub const TOKEN: &str = "an-invented-token";

/// Where this Pacer has the token of its API.
#[derive(Default)]
pub struct Token {
    pub is: RefCell<Option<String>>,
    pub is_closed: Cell<bool>,
}

impl Token {
    pub fn is(&self, token: Option<&str>) -> bool {
        self.is.borrow().as_deref() == token
    }

    pub fn set(&self, token: Option<&str>) {
        self.is.replace(token.map(str::to_owned));
    }
}

impl TokenPlace for Token {
    fn read(&self) -> Result<Option<Secret>, String> {
        Ok(self.is.borrow().clone().map(Secret::new))
    }

    fn takes(&self, _: &Secret) -> bool {
        true
    }

    fn put(&self, token: &Secret) -> io::Result<()> {
        if self.is_closed.get() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.set(Some(token.expose()));
        Ok(())
    }
}

pub struct Mac {
    home: PathBuf,
    pub store: MemoryStore,
    pub token: Token,
    /// Whether all transcripts could be opened.
    pub read: Cell<Read>,
}

impl Mac {
    /// With the store of `testdata/mac-store`, and a transcript of one of its sessions.
    pub fn new() -> Self {
        let mac = Self::without_transcripts();
        mac.transcript(
            "s-here",
            &[
                answer("s-here", "2026-03-06T12:00:30.000", "10", 13, 500),
                answer("s-here", "2026-03-06T12:00:40.000", "11", 14, 24),
            ],
        );
        mac
    }

    pub fn without_transcripts() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "pacer-import-mac-tests-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let home = std::env::temp_dir().join(name);
        fs::create_dir_all(&home).unwrap();
        let mac = Self {
            home: fs::canonicalize(home).unwrap(),
            store: MemoryStore::with_id(WriterId::new("this-mac")),
            token: Token::default(),
            read: Cell::new(Read::All),
        };
        mac.change(include_str!("../../../../testdata/mac-store/store.sql"));
        let preferences = mac.preferences();
        fs::create_dir_all(preferences.parent().unwrap()).unwrap();
        let beside = include_bytes!("../../../../testdata/mac-store/preferences.plist");
        fs::write(preferences, beside).unwrap();
        mac
    }

    /// What the app kept beside its store.
    pub fn preferences(&self) -> PathBuf {
        let name = "YZXWMJ5VBY.com.ericandrechek.pacer.plist";
        self.home.join("Library/Preferences").join(name)
    }

    pub fn file(&self) -> PathBuf {
        self.home.join("pacer #1.sqlite")
    }

    /// Changes the old store, as the app could have.
    pub fn change(&self, sql: &str) {
        Connection::open(self.file())
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    /// What another program has in the home folder.
    pub fn file_at_home(&self, name: &str, text: &str) {
        let path = self.home.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn old(&self) -> OldStore {
        OldStore::open(&self.file(), &self.home).unwrap()
    }

    /// Writes a transcript and reads it.
    pub fn transcript(&self, session: &str, lines: &[String]) {
        let path = self
            .home
            .join(format!(".claude/projects/acme/{session}.jsonl"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, lines.concat()).unwrap();
        let places = Places {
            home: self.home.clone(),
            ..Places::default()
        };
        let source = Transcripts::new(places, self.store.id().clone());
        let mut ledger = self.store.writer(WriterRole::Command).unwrap();
        let known = ledger.checkpoints(&source.id(), None).unwrap();
        let pass = source.catch_up(None, &known, &mut |batch| {
            ledger.apply(batch, &Rules::default()).unwrap();
            Ok(())
        });
        pass.unwrap();
    }

    /// Stores this, as if it had been read somewhere.
    pub fn keep(&self, facts: Vec<Fact>) {
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        let mut ledger = self.store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &Rules::default()).unwrap();
    }

    pub fn take_in(&self) -> TakenIn {
        self.take_in_by(AT_ONCE, usize::MAX).unwrap()
    }

    /// With so few facts at once, for a machine that goes off after so many batches.
    pub fn take_in_by(&self, at_once: usize, batches: usize) -> Result<TakenIn, Error> {
        let mut left = batches;
        self.take_in_and_tell(at_once, &mut |step, _| {
            // Nothing is stored while it looks what is here.
            left -= usize::from(step != Step::Known);
            // From here on nothing more can be stored, as when the disk is gone.
            self.store.is_full.store(left == 0, Ordering::Relaxed);
        })
    }

    pub fn take_in_and_tell(
        &self,
        at_once: usize,
        tell: &mut dyn FnMut(Step, f64),
    ) -> Result<TakenIn, Error> {
        let mut ledger = self.store.writer(WriterRole::Command).unwrap();
        let mut target = Target {
            store: &self.store,
            ledger: &mut *ledger,
            rules: &Rules::default(),
            token: &self.token,
            read: self.read.get(),
            now: UtcMs(NOON),
            at_once,
        };
        take_in(&self.old(), &mut target, tell)
    }

    pub fn set_up(&self) -> SetUp {
        self.try_to_set_up().unwrap()
    }

    pub fn try_to_set_up(&self) -> Result<SetUp, Error> {
        let mut ledger = self.store.writer(WriterRole::Command).unwrap();
        let mut target = Target {
            store: &self.store,
            ledger: &mut *ledger,
            rules: &Rules::default(),
            token: &self.token,
            read: self.read.get(),
            now: UtcMs(NOON),
            at_once: AT_ONCE,
        };
        set_up(&self.old(), &mut target)
    }

    /// After what somebody set up is here too, as the command does it.
    pub fn check(&self) -> Check {
        self.set_up();
        self.check_as_it_is()
    }

    pub fn check_as_it_is(&self) -> Check {
        self.check_and_tell(&mut |_| {})
    }

    pub fn check_and_tell(&self, tell: &mut dyn FnMut(f64)) -> Check {
        let (old, rules, zone) = (self.old(), Rules::default(), Zone::utc());
        let read = self.read.get();
        check(&old, &self.store, &rules, &zone, &self.token, read, tell).unwrap()
    }

    pub fn facts(&self) -> Vec<Fact> {
        let records = self.store.records_after(Cursor::default(), usize::MAX);
        let facts = records
            .unwrap()
            .0
            .into_iter()
            .filter_map(|record| match record {
                Record::Fact(fact) => Some(fact),
                _ => None,
            });
        let mut facts: Vec<_> = facts.collect();
        facts.sort_by_key(Fact::key);
        facts
    }

    /// Those that came from the old store.
    pub fn requests(&self) -> Vec<Request> {
        let requests = self.facts().into_iter().filter_map(|fact| match fact {
            Fact::Request(request) if request.source.as_str() == "mac-store" => Some(request),
            _ => None,
        });
        let mut requests: Vec<_> = requests.collect();
        requests.sort_by_key(|request| (request.at, Fact::from(request.clone()).key()));
        requests
    }

    pub fn readings(&self) -> Vec<LimitReading> {
        let readings = self.facts().into_iter().filter_map(|fact| match fact {
            Fact::Limit(reading) => Some(reading),
            _ => None,
        });
        let mut readings: Vec<_> = readings.collect();
        readings.sort_by_key(|reading| (reading.at, reading.series()));
        readings
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

pub fn minutes_after_noon(minutes: i64) -> UtcMs {
    UtcMs(NOON + minutes * MINUTE)
}

/// One line of a finished answer, with its line end.
pub fn answer(session: &str, time: &str, id: &str, input: u64, output: u64) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{time}Z","sessionId":"{session}","cwd":"/work/acme/app","version":"2.1.60","requestId":"req_{id}","message":{{"id":"msg_{id}","model":"{OPUS}","stop_reason":"end_turn","usage":{{"input_tokens":{input},"output_tokens":{output}}}}}}}"#
    ) + "\n"
}
