//! This store and the one that counts from scratch give the same answers, whatever
//! is stored, improved, imported, worked out again or interrupted.

use std::path::PathBuf;

use pacer_domain::{Fact, SourceId, UtcMs, WriterId, write_record};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, Cursor, Ledger, Rederive, Store, Views, WriterRole};
use proptest::prelude::*;
use rusqlite::Connection;

use super::dice::{self, Dice};
use crate::SqliteStore;
use crate::file;
use crate::testing::Folder;

/// The store, opened again now and then.
struct Pair {
    folder: Folder,
    store: SqliteStore,
    memory: MemoryStore,
    rules: FlatRules,
}

impl Pair {
    fn new() -> Self {
        let folder = Folder::new();
        let store = SqliteStore::open(folder.path()).unwrap();
        Self {
            memory: MemoryStore::with_id(store.id().clone()),
            folder,
            store,
            rules: FlatRules::default(),
        }
    }

    /// As if this machine had said what the first writer did.
    fn said_here(&self, mut batch: Batch) -> Batch {
        let here = |writer: &mut WriterId| {
            if writer.as_str() == "w1" {
                *writer = self.store.id().clone();
            }
        };
        for fact in &mut batch.facts {
            match fact {
                Fact::Limit(reading) => here(&mut reading.writer),
                Fact::Account(link) => here(&mut link.writer),
                Fact::Request(request) => here(&mut request.writer),
                _ => {}
            }
        }
        batch
    }

    /// What was stored, with the clock asked before each batch.
    fn watched(&self, batches: &[(UtcMs, Batch)]) {
        let (mine, right) = self.both(|ledger| {
            let mut told = Vec::new();
            for (now, batch) in batches {
                told.push(ledger.clock_says(*now, &self.rules));
                told.push(ledger.apply(batch.clone(), &self.rules));
            }
            told
        });
        super::told_alike(&mine, &right);
    }

    fn both<T>(&self, mut work: impl FnMut(&mut dyn Ledger) -> T) -> (T, T) {
        let mine = work(&mut *self.store.writer(WriterRole::Command).unwrap());
        (
            mine,
            work(&mut *self.memory.writer(WriterRole::Daemon).unwrap()),
        )
    }

    /// By one writer, which remembers things from one batch to the next.
    fn apply(&self, batches: &[Batch], rules: &FlatRules) {
        let (mine, right) = self.both(|ledger| {
            let apply = |batch: &Batch| ledger.apply(batch.clone(), rules);
            batches.iter().map(apply).collect::<Vec<_>>()
        });
        super::told_alike(&mine, &right);
    }

    /// New rules in small steps, with batches between them that follow the old ones.
    fn rederive(&mut self, rules: FlatRules, step: usize, between: &[Batch]) {
        let mut ledger = self.store.writer(WriterRole::Command).unwrap();
        let mut memory = self.memory.writer(WriterRole::Command).unwrap();
        let mut between = between.iter();
        while ledger.rederive(&rules, step).unwrap() == Rederive::More {
            // Nothing shows yet.
            let all = Dice::new(vec![]).usage_query();
            assert_eq!(self.store.usage(&all), self.memory.usage(&all));
            if let Some(batch) = between.next() {
                let mine = ledger.apply(batch.clone(), &self.rules);
                let right = memory.apply(batch.clone(), &self.rules);
                super::told_alike(&[mine], &[right]);
            }
        }
        while memory.rederive(&rules, 1_000).unwrap() == Rederive::More {}
        self.rules = rules;
    }

    /// New rules begun and given up.
    fn begin(&self, rules: &FlatRules, steps: u8) {
        let mut ledger = self.store.writer(WriterRole::Command).unwrap();
        let begun = (0..steps).map(|_| ledger.rederive(rules, 1).unwrap());
        if begun.filter(|step| *step == Rederive::Done).count() > 0 {
            let mut memory = self.memory.writer(WriterRole::Command).unwrap();
            while memory.rederive(rules, 1_000).unwrap() == Rederive::More {}
            drop(memory);
            while ledger.rederive(&self.rules, 1_000).unwrap() == Rederive::More {}
            let mut memory = self.memory.writer(WriterRole::Command).unwrap();
            while memory.rederive(&self.rules, 1_000).unwrap() == Rederive::More {}
        }
    }

    fn open_again(&mut self) {
        self.store = SqliteStore::open(self.folder.path()).unwrap();
    }
}

/// Asks both everything, some of it at random.
pub fn agree(store: &SqliteStore, memory: &MemoryStore, dice: &mut Dice) {
    let (mine, right): (&dyn Views, &dyn Views) = (store, memory);
    macro_rules! same {
        ($question:expr) => {{
            let question = $question;
            let answer = question(mine);
            assert_eq!(answer, question(right));
            answer.unwrap()
        }};
    }
    same!(|store: &dyn Views| store.revision());
    for _ in 0..12 {
        let query = dice.usage_query();
        same!(|store: &dyn Views| store.usage(&query));
    }
    for _ in 0..4 {
        let mut query = dice.session_query();
        while let Some(last) = same!(|store: &dyn Views| store.sessions(&query))
            .value
            .last()
        {
            query.after = Some(last.place());
        }
    }
    for _ in 0..4 {
        let (agent, session, until) = dice.whose();
        let marks = dice::marks();
        same!(|store: &dyn Views| store.last_own_request(&agent, &session, until, &marks));
        same!(|store: &dyn Views| store.began_in(&agent, &session));
    }
    for _ in 0..3 {
        let (account, until) = dice.limits();
        let latest = same!(|store: &dyn Views| store.latest_limits(account.as_ref(), until));
        for reading in latest.value {
            let since = if dice.throw(2) == 0 {
                UtcMs(0)
            } else {
                reading.at
            };
            same!(|store: &dyn Views| store.limit_history(&reading.limit(), since));
        }
        let (stretch, most) = dice.stretch();
        let of = account.as_ref();
        let whole = same!(|store: &dyn Views| store.readings(of, stretch.clone(), usize::MAX));
        assert_eq!(whole.value.more_from, None);
        // Where a page ends is each store's own.
        for store in [mine, right] {
            let (mut paged, mut from) = (Vec::new(), Some(stretch.start));
            while let Some(start) = from {
                let page = store.readings(of, start..stretch.end, most).unwrap();
                paged.extend(page.value.readings);
                from = page.value.more_from;
            }
            assert_eq!(paged, whole.value.readings);
        }
        same!(|store: &dyn Views| store.open_limits(until));
        same!(|store: &dyn Views| store.ended_limits(stretch.clone()));
        same!(|store: &dyn Views| store.ended_limits(UtcMs(i64::MIN)..until));
        same!(|store: &dyn Views| store.errors(until));
    }
    same!(|store: &dyn Views| store.account_links());
    same!(|store: &dyn Views| store.limit_models());
    same!(|store: &dyn Views| store.folders());
    same!(|store: &dyn Views| store.machines());
    same!(|store: &dyn Views| store.gaps());
    same!(|store: &dyn Views| store.settings());
    for (key, scope) in dice::settings() {
        same!(|store: &dyn Views| store.setting(key, &scope));
    }
    assert_eq!(records(mine), records(right));
    let paths = [
        vec![],
        vec!["/w/a"],
        vec!["/w/a/"],
        vec!["/w", "/w/a/1.jsonl"],
        vec!["/w/x", "curs"],
    ];
    let paths = paths.map(|paths| paths.into_iter().map(PathBuf::from).collect::<Vec<_>>());
    let source = SourceId::new("transcript");
    for paths in paths.iter().map(Vec::as_slice).map(Some).chain([None]) {
        let found = store
            .writer(WriterRole::Command)
            .unwrap()
            .checkpoints(&source, paths);
        let ledger = memory.writer(WriterRole::Command).unwrap();
        assert_eq!(found, ledger.checkpoints(&source, paths));
    }
}

/// What the requests of a stretch are read by (`Reader::counted_between_in`): a counted copy
/// that has `settled` has its own time there.
fn settled_is_its_time(folder: &Folder) {
    let db = Connection::open(file::path(folder.path())).unwrap();
    let sql = "SELECT count(*) FROM request \
               WHERE used IS NOT NULL AND settled IS NOT NULL AND settled <> at";
    let other: i64 = db.query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(other, 0);
}

/// Everything stored, read in pages. The order within one batch is each store's own.
fn records(store: &dyn Views) -> Vec<String> {
    let (mut all, mut cursor) = (Vec::new(), Cursor::default());
    loop {
        let (page, next) = store.records_after(cursor, 7).unwrap();
        if page.is_empty() {
            assert_eq!(next, cursor);
            break;
        }
        all.extend(page.iter().map(write_record));
        cursor = next;
    }
    all.sort();
    all
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 200, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn agrees_with_a_count_from_scratch(
        batches in prop::collection::vec(
            (0u8..10, 0usize..12, prop::collection::vec(any::<u8>(), 0..600)), 1..10),
        questions in prop::collection::vec(any::<u8>(), 800),
    ) {
        let mut pair = Pair::new();
        let mut questions = Dice::new(questions);
        for (kind, facts, throws) in batches {
            let mut dice = Dice::new(throws);
            let rules = pair.rules;
            match kind {
                0..6 => {
                    let batches = [facts / 2, facts / 2, facts / 3].map(|facts| {
                        let batch = dice.batch(facts);
                        pair.said_here(batch)
                    });
                    if dice.throw(2) == 0 {
                        pair.apply(&batches, &rules);
                    } else {
                        pair.watched(&batches.map(|batch| (dice.clock(), batch)));
                    }
                }
                // Rules that may be others than the store's.
                6 => pair.apply(&[dice.batch(facts)], &dice.rules()),
                7 => {
                    let (new, step) = (dice.rules(), usize::from(dice.throw(4)));
                    let between = [dice.batch(facts), dice.batch(facts / 2)];
                    pair.rederive(new, step, &between);
                }
                8 => pair.begin(&dice.rules(), dice.throw(5)),
                _ => pair.open_again(),
            }
            let last = pair.store.revision().unwrap();
            prop_assert_eq!(last, pair.memory.revision().unwrap());
        }
        agree(&pair.store, &pair.memory, &mut questions);
        settled_is_its_time(&pair.folder);
    }

    /// One writer for all of them, as a daemon is for days. It remembers whose each session's
    /// work was from one batch to the next, and links keep coming between the requests and
    /// readings they are about: what it forgets of that must be what they change.
    #[test]
    fn knows_whose_work_it_was_while_links_come(
        batches in prop::collection::vec(
            (0usize..6, prop::collection::vec(any::<u8>(), 0..300)), 1..24),
        questions in prop::collection::vec(any::<u8>(), 800),
    ) {
        let pair = Pair::new();
        let batches: Vec<_> = batches
            .into_iter()
            .map(|(facts, throws)| pair.said_here(Dice::new(throws).links_and_work(facts)))
            .collect();
        pair.apply(&batches, &pair.rules);
        let last = pair.store.revision().unwrap();
        prop_assert_eq!(last, pair.memory.revision().unwrap());
        agree(&pair.store, &pair.memory, &mut Dice::new(questions));
    }
}
