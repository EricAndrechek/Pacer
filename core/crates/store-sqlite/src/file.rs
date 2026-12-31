//! The file: making it, opening it, and bringing an older one up to date.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_ports::{StoreError, StoreResult, WriterRole};
use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::error::{Error, Result, UNREADABLE, io};
use crate::lock::{self, WriterLock, private};

const FILE: &str = "store.sqlite";
/// How long to wait for SQLite's own locks, which it takes for a moment when a log is
/// begun or put away. The right to write is a lock of ours.
const PATIENCE: Duration = Duration::from_secs(5);
/// A store that is being made.
const NEW: &str = "new.sqlite";
/// What SQLite puts beside a store while it is in use.
const LOG: [&str; 2] = ["-wal", "-shm"];
/// `Pacr`: tells a Pacer store from any other SQLite file.
const APPLICATION: i32 = 0x5061_6372;
pub const SCHEMA: u32 = 5;

/// Brings a store from version `from` to the one after it. Runs in the transaction
/// of all the steps that are needed, so a store has one version or the other.
///
/// A step that changes what counts, or that changes rows `usage` is made of, ends by
/// setting `meta.counting` to 0: the totals are then counted again (counting.rs), and
/// nobody is told any until that is done.
pub struct Step {
    pub from: u32,
    pub run: fn(&Connection) -> Result<()>,
}

/// Version 1 was never released, and its requests do not say who read them, so there is no
/// step from it.
pub const STEPS: &[Step] = &[
    Step {
        from: 2,
        run: from_2,
    },
    Step {
        from: 3,
        run: from_3,
    },
    Step {
        from: 4,
        run: from_4,
    },
];

/// A place for what is in no total. Version 2 had no more than how many lines that were, so
/// the transcripts are read once more from their start. Their facts are there already and
/// stay as they are; a transcript that is gone by now can say nothing.
fn from_2(db: &Connection) -> Result<()> {
    db.execute(
        "DELETE FROM checkpoint WHERE source = ?1",
        [pacer_domain::TRANSCRIPT],
    )?;
    db.execute_batch(
        "CREATE TABLE gap ( \
             source TEXT NOT NULL, item TEXT NOT NULL, slot INTEGER NOT NULL, \
             what TEXT NOT NULL, name TEXT NOT NULL, client TEXT NOT NULL, \
             provider TEXT NOT NULL, gone INTEGER NOT NULL, lines INTEGER NOT NULL, \
             PRIMARY KEY (source, item, slot, what, name, client) \
         ) STRICT, WITHOUT ROWID;",
    )?;
    Ok(())
}

/// Dates that a wrong clock gave, and the models of numbered limits. Nothing that a store
/// of version 3 has says that a limit is numbered, so there are none to fill in.
fn from_3(db: &Connection) -> Result<()> {
    db.execute_batch(
        "ALTER TABLE reading ADD COLUMN dated INTEGER; \
         DROP INDEX reading_open; \
         CREATE INDEX reading_at ON reading (at); \
         CREATE INDEX reading_resets ON reading (resets, series, at); \
         CREATE TABLE limit_model ( \
             provider TEXT NOT NULL, number TEXT NOT NULL, model TEXT NOT NULL, \
             PRIMARY KEY (provider, number, model) \
         ) STRICT, WITHOUT ROWID;",
    )?;
    Ok(())
}

/// What each kind of token cost, where there was one amount for all of them. Only the
/// requests say it, so every total is made again from those.
fn from_4(db: &Connection) -> Result<()> {
    db.execute_batch(
        "DROP TABLE usage; DROP TABLE reprice; \
         CREATE TABLE usage ( \
             slot INTEGER NOT NULL, work INTEGER NOT NULL, account INTEGER NOT NULL, \
             id INTEGER NOT NULL UNIQUE, items INTEGER NOT NULL, first INTEGER NOT NULL, \
             last INTEGER NOT NULL, requests INTEGER NOT NULL, unpriced INTEGER NOT NULL, \
             tokens BLOB NOT NULL, costs BLOB NOT NULL, PRIMARY KEY (slot, work, account) \
         ) STRICT, WITHOUT ROWID; \
         CREATE INDEX usage_work ON usage (work); \
         CREATE TABLE reprice ( \
             used INTEGER PRIMARY KEY, upto INTEGER, costs BLOB NOT NULL, \
             unpriced INTEGER NOT NULL \
         ) STRICT; \
         UPDATE meta SET counting = 0;",
    )?;
    Ok(())
}

pub fn path(folder: &Path) -> PathBuf {
    folder.join(FILE)
}

/// What tells this file from any other that had or gets its name: the disk and the number that
/// it has there.
pub fn number(path: &Path) -> std::io::Result<(u64, u64)> {
    let file = path.metadata()?;
    #[cfg(unix)]
    return Ok({
        use std::os::unix::fs::MetadataExt;
        (file.dev(), file.ino())
    });
    #[cfg(not(unix))]
    return Ok((0, 0));
}

/// Makes the folder and the store in it, unless they are there.
pub fn make_if_missing(folder: &Path) -> StoreResult<()> {
    make_if_missing_and(folder, &mut || {})
}

/// `pause` runs after each step of making one, for tests that stop it there.
pub fn make_if_missing_and(folder: &Path, pause: &mut dyn FnMut()) -> StoreResult<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .recursive(true)
        .create(folder)
        .map_err(io("making the store's folder"))?;
    if size(&path(folder))? == 0 {
        let _alone = lock::only_maker(folder)?;
        // Another process may have made it while this one waited.
        if size(&path(folder))? == 0 {
            make(folder, pause)
                .map_err(|error| error.while_opening("making the store", || has_no_room(folder)))?;
        }
    }
    Ok(())
}

/// Whether no file of some size can be made here for lack of room. Found out by making one,
/// as what the system says is free can be for others than this user.
pub fn has_no_room(folder: &Path) -> bool {
    let some = vec![1; 32 * 1024]; // as long as what SQLite wants to share
    let name = folder.join(format!("room-{}", std::process::id()));
    let file = private(OpenOptions::new().write(true).create_new(true)).open(&name);
    let made = file.and_then(|mut file| file.write_all(&some).and_then(|()| file.sync_all()));
    let _ = std::fs::remove_file(name);
    made.is_err_and(|error| {
        matches!(
            error.kind(),
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded
        )
    })
}

/// 0 for a file that is not there as for an empty one: neither has anything in it.
fn size(path: &Path) -> StoreResult<u64> {
    match path.metadata() {
        Ok(file) => Ok(file.len()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(0),
        Err(error) => Err(io("looking for the store")(error)),
    }
}

/// Makes a store under another name and gives it its own when it is complete. So a file
/// with that name is whole, and whoever opens it needs no write access to finish what a
/// killed process began. One that was begun has nothing in it, and is begun again.
fn make(folder: &Path, pause: &mut dyn FnMut()) -> Result<()> {
    for end in ["", "-journal", "-wal", "-shm"] {
        match std::fs::remove_file(folder.join(format!("{NEW}{end}"))) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(io("removing an unfinished store")(error).into());
            }
            _ => pause(),
        }
    }
    let new = folder.join(NEW);
    // Made here, because SQLite would let others read it. It gives the files it puts
    // beside it the same permissions.
    private(OpenOptions::new().write(true).create_new(true))
        .open(&new)
        .map_err(io("making the store"))?;
    pause();
    let db = open(new.as_os_str(), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    db.execute_batch(include_str!("schema.sql"))?;
    // SQLite's own source of randomness is the system's.
    db.execute(
        "INSERT INTO meta VALUES (lower(hex(randomblob(16))), 0, ?1, NULL, ?2)",
        [crate::counting::COUNTING, crate::counting::PACER],
    )?;
    db.pragma_update(None, "application_id", APPLICATION)?;
    db.pragma_update(None, "user_version", SCHEMA)?;
    pause();
    db.execute_batch("COMMIT")?;
    pause();
    let mode: String = db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    pause();
    db.close().map_err(|(_, error)| error)?;
    pause();
    if mode != "wal" {
        return Err(StoreError::Failed {
            what: "making the store, on a file system without shared memory,",
            code: None,
        }
        .into());
    }
    // Somebody moved a store away and not its log. SQLite would play that into this one,
    // which then says that everything was read and has nothing. It is kept, as it can have
    // facts that the moved store lacks.
    let aside = aside(folder);
    for end in LOG {
        let left = folder.join(format!("{FILE}{end}"));
        match std::fs::rename(&left, folder.join(format!("{FILE}{end}{aside}"))) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(io("setting aside the log of another store")(error).into());
            }
            _ => pause(),
        }
    }
    std::fs::rename(new, path(folder)).map_err(io("making the store"))?;
    pause();
    // Or a power cut could take the name back. Some file systems have no such thing.
    #[cfg(unix)]
    let _ = std::fs::File::open(folder).and_then(|folder| folder.sync_all());
    Ok(())
}

/// The end of the names that a log of another store gets, which no file here has yet: what
/// was set aside before is as much somebody's as this.
fn aside(folder: &Path) -> String {
    let mut end = ".left".to_owned();
    let mut number = 1_u32;
    let is_there = |end: &str| {
        let is_there = |log| folder.join(format!("{FILE}{log}{end}")).symlink_metadata();
        LOG.iter().any(|log| is_there(log).is_ok())
    };
    while is_there(&end) {
        number += 1;
        end = format!(".left-{number}");
    }
    end
}

/// Several reads as one: they see the store as it is at one moment, whatever another
/// process writes between them.
pub fn at_one_moment<T>(db: &Connection, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    db.execute_batch("BEGIN")?;
    let answer = read(db);
    if !db.is_autocommit() {
        db.execute_batch("ROLLBACK")?; // only ends it: nothing was written
    }
    answer
}

/// A connection that can only read.
pub struct Reader {
    pub db: Connection,
    /// Whether it sees what is written later, too, so that it can be used again.
    pub lasts: bool,
    /// Keeps writers away for as long as it is read, when they would not be noticed.
    _alone: Option<WriterLock>,
}

pub fn read(path: &Path) -> Result<Reader> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let opened = open(path.as_os_str(), flags);
    let Err(Error::Sql(rusqlite::Error::SqliteFailure(failure, _))) = &opened else {
        return Ok(Reader {
            db: opened?,
            lasts: true,
            _alone: None,
        });
    };
    // Reading while another process writes needs a file of SQLite's beside the store.
    // In a folder that cannot be written, a backup say, none can be made. The store can
    // then be read as it is, if nobody writes to it and no log says there is more.
    let refused = matches!(failure.code, ErrorCode::CannotOpen | ErrorCode::ReadOnly);
    let (true, Some(folder), Some(name)) = (refused, path.parent(), path.to_str()) else {
        return Err(opened.err().unwrap_or(UNREADABLE));
    };
    let alone = WriterLock::take(folder, WriterRole::Command);
    if matches!(alone, Err(StoreError::Busy(_))) {
        return Err(opened.err().unwrap_or(UNREADABLE));
    }
    if size(&folder.join(format!("{FILE}-wal")))? > 0 {
        return Err(StoreError::Failed {
            what: "reading a store that was not closed, in a folder that cannot be written,",
            code: Some(failure.extended_code.get()),
        }
        .into());
    }
    let escaped = name
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    let uri = format!("file:{escaped}?immutable=1");
    Ok(Reader {
        db: open(uri.as_ref(), flags | OpenFlags::SQLITE_OPEN_URI)?,
        lasts: false,
        _alone: alone.ok(), // a lock that cannot be made, no writer can have either
    })
}

/// The connection of whoever holds the lock.
pub fn write(path: &Path) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = open(path.as_os_str(), flags)?;
    // NORMAL: a crash of this program loses nothing. A power cut can lose the last
    // batches, with the checkpoints that say they were read, so they are read again.
    // For that the log must be on the disk before the store changes. A Mac only
    // promises that order when asked for a full sync, which the log needs rarely.
    db.execute_batch("PRAGMA checkpoint_fullfsync = 1")?;
    wait_for_disk(&db, false)?;
    expect(&db, false)?;
    Ok(db)
}

/// Whether the log is on the disk whenever something was stored, with all that was stored
/// before. A Mac has it there only after a full sync, and others do no other.
pub fn wait_for_disk(db: &Connection, wait: bool) -> Result<()> {
    db.execute_batch(if wait {
        "PRAGMA synchronous = FULL; PRAGMA fullfsync = 1;"
    } else {
        "PRAGMA synchronous = NORMAL; PRAGMA fullfsync = 0;"
    })?;
    Ok(())
}

/// Sets a writer up for a lot of work, or for little, when it gives the memory back.
///
/// SQLite moves what is in its log into the store every so many pages of 4 kB, and
/// waits for the disk then. In a fill the same pages change again and again, so doing
/// that rarely halves what is written. Nothing is at risk meanwhile: a batch in the
/// log is stored, and whoever opens the store next finds it there.
///
/// So it is with little, too: a daemon's commits change the same dozen pages each time,
/// and a third of them are counters that every commit writes again. Each page in the log
/// is written to the store once, however often it changed, so the store is written to a
/// quarter as often as with SQLite's 1,000 pages: once in 16 MB of log. What a power cut
/// can take back is `core/docs/store-writes.md`.
pub fn expect(db: &Connection, much: bool) -> Result<()> {
    db.execute_batch(if much {
        "PRAGMA cache_size = -16000; PRAGMA wal_autocheckpoint = 16000; \
         PRAGMA journal_size_limit = -1;"
    } else {
        "PRAGMA cache_size = -2000; PRAGMA wal_autocheckpoint = 4000; \
         PRAGMA journal_size_limit = 20000000; PRAGMA shrink_memory;"
    })?;
    Ok(())
}

/// Puts all that is in the log into the store. Waits for nobody: what a reader still
/// needs stays in the log until SQLite does this again.
pub fn empty_log(db: &Connection) {
    let _ = db.busy_timeout(Duration::ZERO);
    let _ = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    let _ = db.busy_timeout(PATIENCE);
}

fn open(path: &std::ffi::OsStr, flags: OpenFlags) -> Result<Connection> {
    let db = Connection::open_with_flags(Path::new(path), flags)?;
    #[cfg(feature = "testing")]
    let db = crate::testing::cost::watched(db, Path::new(path));
    db.busy_timeout(PATIENCE)?;
    db.set_prepared_statement_cache_capacity(64);
    // Opening reads nothing, so a file that cannot be read would show only later.
    db.query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0))?;
    Ok(db)
}

/// Whether the file at `path` begins as a store does: SQLite's header, with Pacer's mark in
/// it. A store is made under another name and only then given its own, so one that is
/// there and begins so is whole.
pub fn is_whole(path: &Path) -> bool {
    let mut header = [0; 100];
    let read = std::fs::File::open(path)
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut header));
    read.is_ok()
        && header.starts_with(b"SQLite format 3\0")
        && header[68..72] == APPLICATION.to_be_bytes()
}

/// Refuses a file that is no store of any version.
pub fn check_mark(db: &Connection) -> Result<()> {
    let mark: i32 = db.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    if mark != APPLICATION {
        return Err(StoreError::Corrupt("the file is another program's database").into());
    }
    Ok(())
}

pub fn version(db: &Connection) -> Result<u32> {
    let version = db
        .prepare_cached("PRAGMA user_version")?
        .query_row([], |row| row.get(0))?;
    Ok(version)
}

const OLDER: &str = "reading a store of an older Pacer, which only a writer can update,";

/// Whether the store is of an older Pacer, and nobody who may write has brought it up to
/// date yet.
pub fn is_older(error: &StoreError) -> bool {
    matches!(error, StoreError::Failed { what: OLDER, .. })
}

/// Refuses any version but this one's.
pub fn check_version(db: &Connection) -> Result<()> {
    match usable(db, STEPS)? {
        SCHEMA => Ok(()),
        // Whoever writes next brings it up to date.
        found => Err(StoreError::Failed {
            what: OLDER,
            code: i32::try_from(found).ok(),
        }
        .into()),
    }
}

/// The version of a store that can be read, if need be after a writer took `steps`.
pub fn usable(db: &Connection, steps: &[Step]) -> Result<u32> {
    let (found, supported) = (version(db)?, SCHEMA);
    if found > SCHEMA {
        return Err(StoreError::NewerSchema { found, supported }.into());
    }
    if found < steps.first().map_or(SCHEMA, |step| step.from) {
        return Err(StoreError::TrialSchema { found }.into());
    }
    Ok(found)
}

/// Reads every page and looks for damage.
pub fn check(db: &Connection) -> Result<()> {
    let found: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    // What it says can quote what is stored.
    match found.as_str() {
        "ok" => Ok(()),
        _ => Err(StoreError::Corrupt("SQLite found a damaged page").into()),
    }
}

/// Takes the steps a store needs to be of version [`SCHEMA`]: all of them or none.
pub fn bring_up_to_date(db: &Connection, steps: &[Step]) -> Result<()> {
    // Stays true until the transaction below: only whoever has the lock changes it.
    let found = usable(db, steps)?;
    if found == SCHEMA {
        return Ok(());
    }
    // Once in the life of a version, and the last chance to say so before it is all
    // written anew.
    check(db)?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    let done = take(db, steps, found);
    db.execute_batch(if done.is_ok() { "COMMIT" } else { "ROLLBACK" })?;
    done
}

fn take(db: &Connection, steps: &[Step], found: u32) -> Result<()> {
    for version in found..SCHEMA {
        let step = steps.iter().find(|step| step.from == version);
        let step = step.ok_or(StoreError::Failed {
            what: "updating a store of an unknown version",
            code: i32::try_from(version).ok(),
        })?;
        (step.run)(db)?;
    }
    db.pragma_update(None, "user_version", SCHEMA)?;
    Ok(())
}
