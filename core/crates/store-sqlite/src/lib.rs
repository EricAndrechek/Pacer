//! The store in one SQLite file. Only this crate knows any SQL.
//!
//! - `file`, `lock`: the file, its version, and the right to write.
//! - `pack`, `texts`, `said`: what makes it small. Every text once, ids as bytes, and
//!   what a fact says that others say too as one number.
//! - `requests`, `limits`, `records`: facts as rows, and back, field for field.
//! - `own`: what the own thread of a session asked last, and where it began.
//! - `again`: what was read of the limits, for who asks for it again.
//! - `counting`, `totals`, `sums`, `works`, `places`, `owners`: what facts add up to, changed by
//!   the difference with every fact. `rederive`: the same by new prices.
//! - `gaps`: what was written and is in no total.
//! - `ledger`, `answers`: what `pacer_ports` asks for.

use std::io::ErrorKind;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::UNIX_EPOCH;

use pacer_domain::{
    AccountId, AccountLink, Extras, LimitId, LimitModel, LimitReading, MachineObservation,
    ProviderError, ProviderId, Record, SessionId, SettingChange, SettingScope, StoreFile, UtcMs,
    WriterId, settle_errors,
};
use pacer_ports::{
    Answer, CountedPage, Cursor, EndedLimit, FolderLooks, Ledger, Mark, Missed, OwnRequest,
    Readings, Revision, SessionQuery, SessionSummary, Store, StoreError, StoreResult, UsageQuery,
    UsageRow, Views, WriterRole,
};
use rusqlite::{Connection, OptionalExtension};

mod again;
mod answers;
mod clock;
mod counted;
mod counting;
mod error;
mod file;
mod gaps;
mod ledger;
mod limits;
mod lock;
mod number;
mod own;
mod owners;
mod pack;
mod places;
mod records;
mod rederive;
mod requests;
mod said;
mod subject;
mod sums;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(test)]
mod tests;
mod texts;
mod totals;
mod works;

use crate::again::{Again, Ends, Seen};
use crate::error::{Error, Result};
use crate::file::Reader;

pub use file::{SCHEMA, is_older};

/// Connections kept for the next question. Each holds up to 2 MB of pages.
const KEPT: usize = 2;

const ANOTHER_STORE: StoreError = StoreError::Failed {
    what: "writing to the store, as another one lies there now,",
    code: None,
};

/// See [`SqliteStore::limits_mark`]. Two that are equal saw the same readings and links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitsMark(i64, i64, Option<i64>);

/// As one word, for who tells another program what it saw.
impl std::fmt::Display for LimitsMark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self(readings, links, later) = self;
        write!(f, "{readings}.{links}")?;
        later.map_or(Ok(()), |later| write!(f, ".{later}"))
    }
}

pub struct SqliteStore {
    folder: PathBuf,
    id: WriterId,
    was_older: bool,
    /// The file that was opened ([`file::number`]).
    opened: Option<(u64, u64)>,
    readers: Mutex<Vec<(Reader, limits::Readings)>>,
    /// Where the records ended when [`SqliteStore::limits_mark`] last looked, and the newest
    /// link to an account among them: only what came since is looked at then.
    links_end: Mutex<Option<(i64, i64)>>,
    /// Only where somebody said so ([`SqliteStore::remember_limits`]).
    again: OnceLock<Arc<Again>>,
}

impl SqliteStore {
    /// Whether there is one in this folder, for who does not want to make one.
    pub fn is_in(folder: &Path) -> bool {
        file::path(folder).exists()
    }

    /// Whether what is in this folder is a store already, made whole: not an empty file, which
    /// [`SqliteStore::open`] would make into a new one, nor another program's database. For
    /// who only reads. Reads the file's first hundred bytes.
    pub fn is_whole_in(folder: &Path) -> bool {
        file::is_whole(&file::path(folder))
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
            // Before it is read: where another one takes its place now, that is noticed.
            opened: file::number(&file::path(folder)).ok(),
            readers: Mutex::default(),
            links_end: Mutex::default(),
            again: OnceLock::new(),
        };
        // An older store opens too: a writer can bring it up to date.
        let (id, found) = store.read("opening the store", |db, _| {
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

    /// The disk and number of the file that was opened, which is read from for as long as
    /// this is open, whatever lies at its path later. `None` where nobody said.
    pub fn opened(&self) -> Option<(u64, u64)> {
        self.opened
    }

    /// Whether it was of an older Pacer when it was opened. Nothing can be read before
    /// somebody who may write has brought it up to date.
    pub fn was_older(&self) -> bool {
        self.was_older
    }

    /// Whether the file that was opened does not lie at its path any more: it was moved or
    /// deleted, or there is another one. What is open goes on to be read from the old one.
    /// A disk that only does not answer says nothing.
    pub fn is_gone(&self) -> bool {
        match file::number(&file::path(&self.folder)) {
            Ok(there) => self.opened.is_some_and(|opened| opened != there),
            Err(error) => matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
        }
    }

    /// Reads the whole file and looks for damage. Takes about a second for each few
    /// hundred megabytes, so it is for a daemon's quiet hour or for someone who asks.
    /// Damage in the way of a question is found, and reported, without this.
    pub fn check(&self) -> StoreResult<()> {
        self.read("checking the store", |db, _| file::check(db))
    }

    /// Answers from one moment of the store, whatever is written meanwhile. What was read of
    /// limits on a connection is remembered with it, as nothing that it remembers is ever
    /// changed in the file that the connection has open.
    fn read<T>(
        &self,
        what: &'static str,
        work: impl FnOnce(&Connection, &mut limits::Readings) -> Result<T>,
    ) -> StoreResult<T> {
        let kept = self.readers().pop();
        let answer = || -> Result<T> {
            let (reader, mut readings) = match kept {
                Some(kept) => kept,
                None => (file::read(&file::path(&self.folder))?, Default::default()),
            };
            let answer = file::at_one_moment(&reader.db, |db| work(db, &mut readings))?;
            let mut readers = self.readers();
            if reader.lasts && readers.len() < KEPT {
                readers.push((reader, readings));
            }
            Ok(answer)
        };
        answer().map_err(|error| error.while_opening(what, || file::has_no_room(&self.folder)))
    }

    /// What moves whenever something is stored that the limits or the logins are read from: a
    /// reading, or a link to an account. A request moves neither, and nearly all that is ever
    /// stored is requests. For who waits for news of the limits and looks every few seconds,
    /// in every session: the ends of two tables, however much is in them.
    ///
    /// Nor does any other record move it. A daemon stores those of its own accord: what it
    /// finds in a folder that a session works in, what the machine is. While every record
    /// counted, each of them had everybody who waits look at once, whose later looks then all
    /// came as much sooner. The newest link is found among the records that came since the last
    /// time, which are few, and from the end of the table the first time.
    ///
    /// While something is dated later than `now`, as by a clock that was ahead, every change to
    /// the store moves it: such a date is put right where it is
    /// ([`pacer_ports::Ledger::clock_says`]), which the ends of the tables do not show.
    pub fn limits_mark(&self, now: UtcMs) -> StoreResult<LimitsMark> {
        self.read("looking for news of the limits", |db, _| {
            let sql = "SELECT coalesce((SELECT max(n) FROM reading), 0), \
                       coalesce((SELECT max(n) FROM record), 0)";
            let mut select = db.prepare_cached(sql)?;
            let (readings, records) = select.query_row([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let links = self.newest_link(db, records)?;
            let later = match clock::is_any_later(db, now)? {
                true => Some(db.query_row("SELECT changes FROM meta", [], |row| row.get(0))?),
                false => None,
            };
            Ok(LimitsMark(readings, links, later))
        })
    }

    /// The number of the newest link to an account, 0 without one, in a table whose newest
    /// record is `end`. By the table's own order and no index: the one by kind is in order of
    /// time, and would have every link read.
    fn newest_link(&self, db: &Connection, end: i64) -> Result<i64> {
        let mut known = self
            .links_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let links = match *known {
            Some((before, links)) if before == end => links,
            Some((before, links)) if before < end => {
                let sql = "SELECT max(n) FROM record NOT INDEXED \
                           WHERE n > ?1 AND kind = 'account'";
                let mut select = db.prepare_cached(sql)?;
                let newer: Option<i64> = select.query_row([before], |row| row.get(0))?;
                newer.unwrap_or(links)
            }
            // The first time, or after records were taken away.
            _ => {
                let sql = "SELECT n FROM record NOT INDEXED \
                           WHERE kind = 'account' ORDER BY n DESC LIMIT 1";
                let mut select = db.prepare_cached(sql)?;
                let newest: Option<i64> = select.query_row([], |row| row.get(0)).optional()?;
                newest.unwrap_or(0)
            }
        };
        *known = Some((end, links));
        Ok(links)
    }

    /// Keeps what is read of the limits from now on, while it holds: for a daemon, which is asked
    /// for the same by many, again and again (`again.rs`).
    pub fn remember_limits(&self) {
        self.again.get_or_init(Arc::default);
    }

    /// Gives back the pages that its connections keep of what they read, up to 2 MB each, and
    /// all connections but one: for who will ask nothing for a while and stays, as a command
    /// that waits does in every session.
    pub fn rest(&self) {
        if let Some(again) = self.again.get() {
            again.forget();
        }
        let mut readers = self.readers();
        readers.truncate(1);
        for (reader, _) in readers.iter() {
            // What cannot be given back stays where it was.
            let _ = reader.db.execute_batch("PRAGMA shrink_memory");
        }
    }

    fn readers(&self) -> MutexGuard<'_, Vec<(Reader, limits::Readings)>> {
        self.readers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answer<T>(
        &self,
        what: &'static str,
        work: impl FnOnce(&Connection) -> Result<T>,
    ) -> StoreResult<Answer<T>> {
        self.answer_with(what, |db, _, _| work(db))
    }

    fn limits<T>(
        &self,
        work: impl FnOnce(&Connection, &mut limits::Readings) -> Result<T>,
    ) -> StoreResult<Answer<T>> {
        self.answer_with("reading limits", |db, readings, _| work(db, readings))
    }

    /// The same, with what is remembered of the limits where anything is.
    fn limits_seen<T>(
        &self,
        work: impl FnOnce(&Connection, &mut limits::Readings, Option<&Seen>) -> Result<T>,
    ) -> StoreResult<Answer<T>> {
        self.answer_with("reading limits", |db, readings, change| {
            let again = self.again.get();
            let seen = again.map(|again| {
                let ends = || self.limits_end(db, &mut *readings, change);
                again.at(change, ends)
            });
            work(db, readings, seen.transpose()?.as_ref())
        })
    }

    fn limits_end(
        &self,
        db: &Connection,
        readings: &mut limits::Readings,
        change: i64,
    ) -> Result<Ends> {
        let sql = "SELECT coalesce((SELECT max(n) FROM reading), 0), \
                   coalesce((SELECT max(n) FROM record), 0), \
                   coalesce((SELECT max(at) FROM reading), 0), \
                   coalesce((SELECT max(at) FROM record WHERE kind = 'account'), 0)";
        let mut select = db.prepare_cached(sql)?;
        let (records, ends) = select.query_row([], |row| {
            let ends = Ends {
                readings: row.get(0)?,
                links: 0,
                last_reading: row.get(2)?,
                last_link: row.get(3)?,
                hidden: None,
            };
            Ok((row.get(1)?, ends))
        })?;
        let links = self.newest_link(db, records)?;
        // As clock.rs knows what is this computer's.
        let latest = readings.all(db, limits::select!("at = ?1"), &[&ends.last_reading])?;
        let mut is_ours = latest
            .iter()
            .all(|one| one.reading.writers().eq([&self.id]));
        for link in records::of_kind::<AccountLink>(db, "account", ends.last_link)? {
            is_ours &= link.fact.writer == self.id;
        }
        Ok(Ends {
            links,
            hidden: (!is_ours).then_some(change),
            ..ends
        })
    }

    /// `work` is told the number of the last change that it sees.
    fn answer_with<T>(
        &self,
        what: &'static str,
        work: impl FnOnce(&Connection, &mut limits::Readings, i64) -> Result<T>,
    ) -> StoreResult<Answer<T>> {
        self.read(what, |db, readings| {
            file::check_version(db)?;
            let mut select = db.prepare_cached("SELECT changes FROM meta")?;
            let changes: i64 = select.query_row([], |row| row.get(0))?;
            let as_of = Revision(changes.cast_unsigned());
            Ok(Answer {
                as_of,
                value: work(db, readings, changes)?,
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
            // What is written names this store's writer, and in another one nobody knows whose
            // logins those are. A copy of this one that was put back is this one.
            let id: String = db.query_row("SELECT id FROM meta", [], |row| row.get(0))?;
            if id != self.id.as_str() {
                return Err(ANOTHER_STORE.into());
            }
            file::bring_up_to_date(&db, file::STEPS)?;
            Ok(db)
        };
        let db = open().map_err(|error: Error| {
            let has_no_room = || file::has_no_room(&self.folder);
            error.while_opening("opening the store to write", has_no_room)
        })?;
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
        self.limits_seen(|db, readings, seen| match seen {
            Some(seen) => seen.latest(db, readings, account, until),
            None => limits::latest(db, readings, account, until),
        })
    }

    fn open_limits(&self, now: UtcMs) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.limits_seen(|db, readings, seen| match seen {
            Some(seen) => seen.open(db, readings, now),
            None => limits::open(db, readings, now),
        })
    }

    fn ended_limits(&self, ended: Range<UtcMs>) -> StoreResult<Answer<Vec<EndedLimit>>> {
        self.limits(|db, readings| limits::ended(db, readings, &ended))
    }

    fn counted(&self, time: Range<UtcMs>, most: usize) -> StoreResult<Answer<CountedPage>> {
        self.answer("reading the requests", |db| {
            counted::counted(db, &time, most)
        })
    }

    fn limit_history(
        &self,
        limit: &LimitId,
        since: UtcMs,
    ) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.limits_seen(|db, readings, seen| match seen {
            Some(seen) => seen.history(db, readings, limit, since),
            None => limits::history(db, readings, limit, since),
        })
    }

    fn limit_page(
        &self,
        limit: &LimitId,
        time: Range<UtcMs>,
        most: usize,
    ) -> StoreResult<Answer<Readings>> {
        self.limits(|db, readings| limits::page(db, readings, limit, &time, most))
    }

    fn readings(
        &self,
        account: Option<&AccountId>,
        time: Range<UtcMs>,
        most: usize,
    ) -> StoreResult<Answer<Readings>> {
        self.limits(|db, readings| limits::between(db, readings, account, &time, most))
    }

    fn sessions(&self, query: &SessionQuery) -> StoreResult<Answer<Vec<SessionSummary>>> {
        self.answer("reading sessions", |db| answers::sessions(db, query))
    }

    fn last_own_request(
        &self,
        agent: &ProviderId,
        session: &SessionId,
        until: UtcMs,
        marks: &[Mark],
    ) -> StoreResult<Answer<OwnRequest>> {
        self.answer("reading what a session asked", |db| {
            own::last(db, agent, session, until, marks)
        })
    }

    fn began_in(
        &self,
        agent: &ProviderId,
        session: &SessionId,
    ) -> StoreResult<Answer<Option<String>>> {
        self.answer("reading where a session began", |db| {
            own::began_in(db, agent, session)
        })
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
