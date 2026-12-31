//! The writer: batches of facts in, one transaction for each.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pacer_domain::{AccountLink, Fact, Record, SettingChange, SourceId, Usage, UtcMs};
use pacer_ports::{
    Batch, ChangeSet, Checkpoint, Deriver, Ledger, Rederive, Revision, StoreError, StoreResult,
    Topic,
};
use rusqlite::types::Value;
use rusqlite::{Connection, params};

use crate::again::Again;
use crate::counting::{COUNTING, Memory, Writing};
use crate::error::Result;
use crate::lock::WriterLock;
use crate::records::{self, Kept};
use crate::{clock, file, gaps, owners};

/// From so many facts and checkpoints on, a batch is part of a lot of work: the first
/// fill, or what weeks brought. What agents do while Pacer watches comes by the few.
const MANY: usize = 500;

pub struct SqliteLedger {
    db: Connection,
    memory: Memory,
    /// Whether it is set up for a lot of work.
    much: bool,
    /// Whether each transaction waits until it is on the disk.
    to_disk: bool,
    /// What the store that this writes for remembers of its limits.
    again: Option<Arc<Again>>,
    /// Let go of last, when the connection is closed.
    _lock: WriterLock,
}

impl SqliteLedger {
    pub fn new(db: Connection, lock: WriterLock) -> Self {
        Self {
            db,
            memory: Memory::default(),
            much: false,
            to_disk: false,
            again: None,
            _lock: lock,
        }
    }

    /// Writes for a store that remembers this.
    pub fn with(mut self, again: Option<Arc<Again>>) -> Self {
        self.again = again;
        self
    }

    /// To see what it did.
    #[cfg(test)]
    pub fn connection(&self) -> &Connection {
        &self.db
    }

    /// Whoever holds the writer for days must not keep what a fill needed.
    fn expect(&mut self, much: bool) -> StoreResult<()> {
        if self.much != much {
            file::expect(&self.db, much).map_err(|error| error.during("preparing to store"))?;
            if !much {
                file::empty_log(&self.db);
            }
            self.memory = Memory::default();
            self.much = much;
        }
        Ok(())
    }

    /// Asked of every batch, as it also says when the others need not wait any more.
    fn wait_for_disk(&mut self, wait: bool) -> StoreResult<()> {
        if self.to_disk != wait {
            let set = file::wait_for_disk(&self.db, wait);
            set.map_err(|error| error.during("preparing to store"))?;
            self.to_disk = wait;
        }
        Ok(())
    }

    fn transaction<T>(
        &mut self,
        what: &'static str,
        derive: &dyn Deriver,
        work: impl FnOnce(&mut Writing) -> Result<T>,
    ) -> StoreResult<T> {
        let Self { db, memory, .. } = self;
        let result = (|| {
            db.execute_batch("BEGIN IMMEDIATE")?;
            let n = db.query_row("SELECT changes FROM meta", [], |row| row.get(0))?;
            let done = ChangeSet::default();
            let result = work(&mut Writing {
                db,
                memory,
                derive,
                n,
                done,
                unheard: Vec::new(),
            })?;
            db.execute_batch("COMMIT")?;
            Ok(result)
        })();
        if result.is_err() {
            if !db.is_autocommit() {
                // Should this fail too, the next BEGIN does, and nothing is stored.
                let _ = db.execute_batch("ROLLBACK");
            }
            *memory = Memory::default();
        }
        result.map_err(|error: crate::error::Error| error.during(what))
    }
}

impl Drop for SqliteLedger {
    /// Leaves a short log, which the next one to open the store reads in a millisecond:
    /// a command that stored one line would wait ten for the disk.
    fn drop(&mut self) {
        if self.much {
            file::empty_log(&self.db);
        }
    }
}

impl Ledger for SqliteLedger {
    fn apply(&mut self, batch: Batch, derive: &dyn Deriver) -> StoreResult<ChangeSet> {
        batch.facts.iter().try_for_each(Fact::check)?;
        batch.settings.iter().try_for_each(SettingChange::check)?;
        self.expect(batch.facts.len() + batch.checkpoints.len() >= MANY)?;
        self.wait_for_disk(batch.only_copy)?;
        self.transaction("storing a batch", derive, |writing| writing.apply(batch))
    }

    fn clock_says(&mut self, now: UtcMs, derive: &dyn Deriver) -> StoreResult<ChangeSet> {
        let told = self.transaction("comparing dates with the clock", derive, |writing| {
            if !writing.follows()? {
                return Err(StoreError::RulesChanged.into());
            }
            if !clock::is_any_later(writing.db, now)? {
                return writing.written(BTreeSet::new());
            }
            writing.clock_says(now)
        })?;
        // Dates are put right where they are, and the tables can end where they did: another
        // computer's reading, of a clock that is further ahead, can be the latest still.
        if let Some(again) = self.again.as_ref().filter(|_| !told.topics.is_empty()) {
            again.forget();
        }
        Ok(told)
    }

    fn rederive(&mut self, derive: &dyn Deriver, requests: usize) -> StoreResult<Rederive> {
        let what = "working out the totals again";
        let follows = self.transaction(what, derive, |writing| {
            let follows = writing.follows()?;
            if !follows {
                writing.take_over()?;
            }
            Ok(follows)
        })?;
        if !follows {
            self.expect(true)?;
        }
        self.transaction(what, derive, |writing| writing.rederive(requests))
    }

    fn checkpoints(
        &self,
        source: &SourceId,
        changed: Option<&[PathBuf]>,
    ) -> StoreResult<Vec<Checkpoint>> {
        let found = match changed {
            None => checkpoints(&self.db, source, ""),
            Some(paths) => paths
                .iter()
                .map(|path| checkpoints_below(&self.db, source, path))
                .try_fold(Vec::new(), |mut all, found| {
                    all.extend(found?);
                    Ok(all)
                }),
        };
        let mut found = found
            .map_err(|error: crate::error::Error| error.during("reading where sources stopped"))?;
        // A path and a folder it is in can both have changed.
        found.sort_by(|one, other| one.item.cmp(&other.item));
        found.dedup_by(|one, other| one.item == other.item);
        Ok(found)
    }
}

/// Those whose item begins with this text.
fn checkpoints(db: &Connection, source: &SourceId, prefix: &str) -> Result<Vec<Checkpoint>> {
    // They sort from that text on, and before the same one with its last character one
    // higher. Before a blob, when there is no such text: every text sorts before it.
    let mut end = prefix.to_owned();
    let last = end
        .pop()
        .and_then(|last| char::from_u32(u32::from(last) + 1));
    let end = last.map_or(Value::Blob(vec![]), |last| {
        end.push(last);
        Value::Text(end)
    });
    let sql = "SELECT item, state FROM checkpoint WHERE source = ?1 AND item >= ?2 AND item < ?3";
    let mut select = db.prepare_cached(sql)?;
    let found = select.query_map(params![source.as_str(), prefix, end], |row| {
        Ok(Checkpoint {
            source: source.clone(),
            item: row.get(0)?,
            state: Some(row.get(1)?),
        })
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

/// The item at `path` and those below it.
fn checkpoints_below(db: &Connection, source: &SourceId, path: &Path) -> Result<Vec<Checkpoint>> {
    // Without a slash at its end and whatever else does not change which path it is.
    let path: PathBuf = path.components().collect();
    let Some(name) = path.to_str() else {
        return Ok(vec![]); // an item is text
    };
    if name.is_empty() {
        return checkpoints(db, source, "");
    }
    let mut found: Vec<_> = checkpoints(db, source, name)?;
    found.retain(|one| Path::new(&one.item).starts_with(&path));
    Ok(found)
}

impl Writing<'_> {
    /// Whether the sums follow the rules at hand.
    fn follows(&mut self) -> Result<bool> {
        let sql = "SELECT counting, projects FROM meta";
        let mut select = self.db.prepare_cached(sql)?;
        let (counting, projects): (i64, Option<i64>) =
            select.query_row([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let version = self.derive.project_version().cast_signed();
        let priced = self.memory.works.models(self.db)?.iter().all(|model| {
            model.requests == 0
                || model.version
                    == self
                        .derive
                        .cost_version(&model.provider, &model.name)
                        .cast_signed()
        });
        Ok(counting == COUNTING && projects.is_none_or(|known| known == version) && priced)
    }

    pub fn apply(&mut self, batch: Batch) -> Result<ChangeSet> {
        if !self.follows()? {
            return Err(StoreError::RulesChanged.into());
        }
        let mut topics = BTreeSet::new();

        // What tells whose and where the others are comes first.
        let tells = |fact: &Fact| matches!(fact, Fact::Account(_) | Fact::Folder(_));
        let (telling, others): (Vec<_>, Vec<_>) = batch.facts.into_iter().partition(tells);
        let (mut links, mut folders) = (Vec::new(), BTreeSet::new());
        for fact in telling {
            let of = Topic::of(&fact);
            if let Some(at) = self.record(Record::Fact(fact.clone()))? {
                topics.extend(of);
                match fact {
                    Fact::Account(link) => links.push(AccountLink { at, ..link }),
                    Fact::Folder(look) => drop(folders.insert(look.folder)),
                    _ => {}
                }
            }
        }
        self.memory.owners.learned(&links);
        for folder in folders {
            self.find_projects(Some(&folder))?;
        }
        for fact in others {
            let of = Topic::of(&fact);
            let changed = match fact {
                Fact::Request(request) => self.request(request)?,
                Fact::Limit(reading) => self.reading(reading)?,
                other => self.record(Record::Fact(other))?.is_some(),
            };
            if changed {
                topics.extend(of);
            }
            self.make_room()?;
        }
        self.move_unheard()?;
        for link in &links {
            let reach = owners::reach(self.db, link)?;
            self.follow(link, &reach)?;
        }
        self.settle_totals()?;
        for change in batch.settings {
            if self.record(Record::Setting(change))?.is_some() {
                topics.insert(Topic::Settings);
            }
        }
        for checkpoint in &batch.checkpoints {
            self.checkpoint(checkpoint)?;
        }
        for gaps in &batch.gaps {
            if gaps::keep(self.db, gaps)? {
                self.next();
                topics.insert(Topic::Gaps);
            }
        }
        self.written(topics)
    }

    /// Writes what was worked out, and says what changed.
    pub fn written(&mut self, topics: BTreeSet<Topic>) -> Result<ChangeSet> {
        self.memory.sums.write(self.db)?;
        self.memory.places.write(self.db)?;
        self.memory.works.write(self.db)?;
        let changes = self.db.prepare_cached("SELECT changes FROM meta")?;
        let before: i64 = { changes }.query_row([], |row| row.get(0))?;
        if self.n != before {
            let sql = "UPDATE meta SET changes = ?1, projects = coalesce(projects, ?2)";
            let projects = self.derive.project_version().cast_signed();
            self.db.prepare_cached(sql)?.execute([self.n, projects])?;
        }
        self.done.revision = Revision(self.n.cast_unsigned());
        self.done.topics = topics.into_iter().collect();
        Ok(std::mem::take(&mut self.done))
    }

    pub fn follow(&mut self, link: &AccountLink, reach: &Range<UtcMs>) -> Result<()> {
        self.move_requests(link, reach)?;
        self.move_readings(link, reach)
    }

    /// Stores a fact there are few of, or a setting. Says when it counts from, if that
    /// changed anything.
    fn record(&mut self, record: Record) -> Result<Option<UtcMs>> {
        let kept = records::keep(self.db, &mut self.memory.texts, self.n + 1, &record)?;
        let (at, record) = match kept {
            Kept::Same => {
                self.done.unchanged += 1;
                return Ok(None);
            }
            Kept::New => {
                self.done.added += 1;
                (records::at(&record), record)
            }
            Kept::Better { n, at, old, new } => {
                self.done.improved += 1;
                if let Record::Fact(Fact::Total(old)) = *old {
                    self.memory.totals.gone(n);
                    if let Some(used) = self.memory.totals.standing(self.db, n)? {
                        self.memory.totals.lay_down(self.db, n)?;
                        let usage = Usage::of_total(&old, None);
                        self.memory
                            .sums
                            .take(self.db, used, old.counted_at(), &usage)?;
                    }
                }
                (at, *new)
            }
        };
        let n = self.next();
        if let Record::Fact(Fact::Total(total)) = record {
            self.memory.totals.stored(n, total);
        }
        Ok(Some(at))
    }

    fn checkpoint(&self, checkpoint: &Checkpoint) -> Result<()> {
        let Checkpoint {
            source,
            item,
            state,
        } = checkpoint;
        match state {
            Some(state) => {
                let sql = "INSERT OR REPLACE INTO checkpoint VALUES (?1, ?2, ?3)";
                self.db
                    .prepare_cached(sql)?
                    .execute(params![source.as_str(), item, state])?
            }
            None => {
                let sql = "DELETE FROM checkpoint WHERE source = ?1 AND item = ?2";
                self.db
                    .prepare_cached(sql)?
                    .execute(params![source.as_str(), item])?
            }
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use pacer_ports::WriterRole;
    use pacer_ports::testing::FlatRules;

    use super::*;
    use crate::SqliteStore;
    use crate::testing::Folder;

    /// SQLite then waits for the disk when a transaction ends; that it keeps its word is
    /// tested by its makers. Transcripts come in thousands of batches and must not wait.
    #[test]
    fn only_what_nothing_else_has_waits_for_the_disk() {
        let folder = Folder::new();
        drop(SqliteStore::open(folder.path()).unwrap());
        let db = file::write(&file::path(folder.path())).unwrap();
        let lock = WriterLock::take(folder.path(), WriterRole::Command).unwrap();
        let mut ledger = SqliteLedger::new(db, lock);
        // NORMAL is 1 and FULL is 2. The other is a Mac's.
        let waits = |ledger: &SqliteLedger| -> (i64, bool) {
            let ask = "SELECT * FROM pragma_synchronous, pragma_fullfsync";
            let row = |row: &rusqlite::Row| Ok((row.get(0)?, row.get(1)?));
            ledger.db.query_row(ask, [], row).unwrap()
        };
        assert_eq!(waits(&ledger), (1, false));
        for only_copy in [true, true, false, true, false] {
            let batch = Batch {
                only_copy,
                ..Batch::default()
            };
            ledger.apply(batch, &FlatRules::default()).unwrap();
            assert_eq!(waits(&ledger), (1 + i64::from(only_copy), only_copy));
        }
    }
}
