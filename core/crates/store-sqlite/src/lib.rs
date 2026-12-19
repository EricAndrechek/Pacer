//! The store in one SQLite file. Only this crate knows any SQL.
//!
//! - `file`, `lock`: the file, its version, and the right to write.
//! - `pack`, `texts`, `said`: what makes it small. Every text once, ids as bytes, and
//!   what a fact says that others say too as one number.
//! - `requests`, `limits`, `records`: facts as rows, and back, field for field.
//! - `counting`, `totals`, `sums`, `works`, `places`, `owners`: what facts add up to, changed by
//!   the difference with every fact. `rederive`: the same by new prices.
//! - `gaps`: what was written and is in no total.
//! - `ledger`, `answers`: what `pacer_ports` asks for.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::UNIX_EPOCH;

use pacer_domain::{
    AccountId, AccountLink, Extras, LimitId, LimitModel, LimitReading, MachineObservation,
    ProviderError, Record, SettingChange, SettingScope, StoreFile, UtcMs, WriterId, settle_errors,
};
use pacer_ports::{
    Answer, Cursor, FolderLooks, Ledger, Missed, Readings, Revision, SessionQuery, SessionSummary,
    Store, StoreResult, UsageQuery, UsageRow, Views, WriterRole,
};
use rusqlite::Connection;

mod answers;
mod clock;
mod counting;
mod error;
mod file;
mod gaps;
mod ledger;
mod limits;
mod lock;
mod number;
mod owners;
mod pack;
mod places;
mod records;
mod rederive;
mod requests;
mod said;
mod subject;
mod sums;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod texts;
mod totals;
mod works;

use crate::error::{Error, Result};
use crate::file::Reader;

pub use file::{SCHEMA, is_older};

/// Connections kept for the next question. Each holds up to 2 MB of pages.
const KEPT: usize = 2;

pub struct SqliteStore {
    folder: PathBuf,
    id: WriterId,
    was_older: bool,
    readers: Mutex<Vec<Reader>>,
}

impl SqliteStore {
    /// Whether there is one in this folder, for who does not want to make one.
    pub fn is_in(folder: &Path) -> bool {
        file::path(folder).exists()
    }

    /// Opens the store in this folder, and makes both when they are not there.
    ///
    /// Reads a few pages and checks no others: see [`SqliteStore::check`].
    pub fn open(folder: &Path) -> StoreResult<Self> {
        file::make_if_missing(folder)?;
        let store = Self {
            folder: folder.to_owned(),
            id: WriterId::new(""),
            was_older: false,
            readers: Mutex::default(),
        };
        // An older store opens too: a writer can bring it up to date.
        let (id, found) = store.read("opening the store", |db| {
            file::check_mark(db)?;
            let found = file::usable(db, file::STEPS)?;
            let id = db.query_row("SELECT id FROM meta", [], |row| row.get::<_, String>(0))?;
            Ok((id, found))
        })?;
        Ok(Self {
            id: WriterId::new(id),
            was_older: found < SCHEMA,
            ..store
        })
    }

    /// Whether it was of an older Pacer when it was opened. Nothing can be read before
    /// somebody who may write has brought it up to date.
    pub fn was_older(&self) -> bool {
        self.was_older
    }

    /// Reads the whole file and looks for damage. Takes about a second for each few
    /// hundred megabytes, so it is for a daemon's quiet hour or for someone who asks.
    /// Damage in the way of a question is found, and reported, without this.
    pub fn check(&self) -> StoreResult<()> {
        self.read("checking the store", file::check)
    }

    /// Answers from one moment of the store, whatever is written meanwhile.
    fn read<T>(
        &self,
        what: &'static str,
        work: impl FnOnce(&Connection) -> Result<T>,
    ) -> StoreResult<T> {
        let kept = self.readers().pop();
        let answer = || -> Result<T> {
            let reader = match kept {
                Some(reader) => reader,
                None => file::read(&file::path(&self.folder))?,
            };
            let answer = file::at_one_moment(&reader.db, work)?;
            let mut readers = self.readers();
            if reader.lasts && readers.len() < KEPT {
                readers.push(reader);
            }
            Ok(answer)
        };
        answer().map_err(|error| error.during(what))
    }

    fn readers(&self) -> MutexGuard<'_, Vec<Reader>> {
        self.readers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answer<T>(
        &self,
        what: &'static str,
        work: impl FnOnce(&Connection) -> Result<T>,
    ) -> StoreResult<Answer<T>> {
        self.read(what, |db| {
            file::check_version(db)?;
            let mut select = db.prepare_cached("SELECT changes FROM meta")?;
            let changes: i64 = select.query_row([], |row| row.get(0))?;
            let as_of = Revision(changes.cast_unsigned());
            Ok(Answer {
                as_of,
                value: work(db)?,
            })
        })
    }
}

impl Store for SqliteStore {
    fn id(&self) -> &WriterId {
        &self.id
    }

    fn file(&self) -> Option<StoreFile> {
        let about = file::path(&self.folder).metadata().ok()?;
        let made = about.created().ok();
        let made = made.and_then(|made| made.duration_since(UNIX_EPOCH).ok());
        let made = made.and_then(|since| i64::try_from(since.as_millis()).ok());
        #[cfg(unix)]
        let inode = Some(std::os::unix::fs::MetadataExt::ino(&about));
        #[cfg(not(unix))]
        let inode = None;
        Some(StoreFile {
            made: made.map(UtcMs),
            inode,
            extras: Extras::default(),
        })
    }

    fn writer(&self, role: WriterRole) -> StoreResult<Box<dyn Ledger + '_>> {
        let lock = lock::WriterLock::take(&self.folder, role)?;
        let open = || -> Result<Connection> {
            let db = file::write(&file::path(&self.folder))?;
            file::bring_up_to_date(&db, file::STEPS)?;
            Ok(db)
        };
        let db = open().map_err(|error: Error| error.during("opening the store to write"))?;
        Ok(Box::new(ledger::SqliteLedger::new(db, lock)))
    }
}

impl Views for SqliteStore {
    fn revision(&self) -> StoreResult<Revision> {
        Ok(self.answer("reading the revision", |_| Ok(()))?.as_of)
    }

    fn usage(&self, query: &UsageQuery) -> StoreResult<Answer<Vec<UsageRow>>> {
        self.answer("reading usage", |db| answers::usage(db, query))
    }

    fn latest_limits(
        &self,
        account: Option<&AccountId>,
        until: UtcMs,
    ) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.answer("reading limits", |db| limits::latest(db, account, until))
    }

    fn open_limits(&self, now: UtcMs) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.answer("reading limits", |db| limits::open(db, now))
    }

    fn limit_history(
        &self,
        limit: &LimitId,
        since: UtcMs,
    ) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.answer("reading limits", |db| limits::history(db, limit, since))
    }

    fn readings(
        &self,
        account: Option<&AccountId>,
        time: Range<UtcMs>,
        most: usize,
    ) -> StoreResult<Answer<Readings>> {
        self.answer("reading limits", |db| {
            limits::between(db, account, &time, most)
        })
    }

    fn sessions(&self, query: &SessionQuery) -> StoreResult<Answer<Vec<SessionSummary>>> {
        self.answer("reading sessions", |db| answers::sessions(db, query))
    }

    fn limit_models(&self) -> StoreResult<Answer<Vec<LimitModel>>> {
        self.answer("reading limits", limits::models)
    }

    fn account_links(&self) -> StoreResult<Answer<Vec<AccountLink>>> {
        self.answer("reading accounts", |db| {
            let links = records::of_kind(db, "account", i64::MIN)?;
            Ok(links.into_iter().map(records::Stored::link).collect())
        })
    }

    fn folders(&self) -> StoreResult<Answer<Vec<FolderLooks>>> {
        self.answer("reading folders", places::folders)
    }

    fn machines(&self) -> StoreResult<Answer<Vec<MachineObservation>>> {
        self.answer("reading machines", |db| {
            let machines = records::of_kind(db, "machine", i64::MIN)?;
            Ok(machines.into_iter().map(|one| one.fact).collect())
        })
    }

    fn errors(&self, since: UtcMs) -> StoreResult<Answer<Vec<ProviderError>>> {
        self.answer("reading errors", |db| {
            let errors = records::of_kind::<ProviderError>(db, "error", since.0)?;
            Ok(settle_errors(errors.into_iter().map(|one| one.fact)))
        })
    }

    fn gaps(&self) -> StoreResult<Answer<Vec<Missed>>> {
        self.answer("reading what is not counted", gaps::all)
    }

    fn setting(&self, key: &str, scope: &SettingScope) -> StoreResult<Option<SettingChange>> {
        let found = self.answer("reading a setting", |db| records::setting(db, key, scope))?;
        Ok(found.value)
    }

    fn settings(&self) -> StoreResult<Answer<Vec<SettingChange>>> {
        self.answer("reading the settings", records::settings)
    }

    fn records_after(&self, cursor: Cursor, limit: usize) -> StoreResult<(Vec<Record>, Cursor)> {
        let found = self.answer("reading records", |db| {
            let after = i64::try_from(cursor.0).unwrap_or(i64::MAX);
            let most = i64::try_from(limit).unwrap_or(i64::MAX);
            let mut found = records::after(db, after, most)?;
            let requests = requests::Reader::default().after(db, after, most)?;
            found.extend(
                requests
                    .into_iter()
                    .map(|one| (one.n, Record::Fact(one.request.into()))),
            );
            let readings = limits::Readings::default().after(db, after, most)?;
            found.extend(
                readings
                    .into_iter()
                    .map(|one| (one.n, Record::Fact(one.fact().into()))),
            );
            found.sort_by_key(|(n, _)| *n);
            found.truncate(limit);
            Ok(found)
        })?;
        let next = found
            .value
            .last()
            .map_or(cursor, |(n, _)| Cursor(n.cast_unsigned()));
        Ok((
            found.value.into_iter().map(|(_, record)| record).collect(),
            next,
        ))
    }
}
