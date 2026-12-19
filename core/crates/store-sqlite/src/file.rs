//! The file: making it, opening it, and bringing an older one up to date.

use std::fs::{DirBuilder, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_ports::{StoreError, StoreResult, WriterRole};
use rusqlite::{Connection, OpenFlags};

use crate::error::{Error, Result, UNREADABLE, io};
use crate::lock::{self, WriterLock, private};

const FILE: &str = "store.sqlite";
/// `Pacr`: tells a Pacer store from any other SQLite file.
const APPLICATION: i32 = 0x5061_6372;
pub const SCHEMA: u32 = 1;

/// Brings a store from version `from` to the one after it. Runs in the transaction
/// of all the steps that are needed, so a store has one version or the other.
///
/// A step that changes what counts, or that changes rows `usage` is made of, ends by
/// setting `meta.counting` to 0: the totals are then counted again (counting.rs).
pub struct Step {
    pub from: u32,
    pub run: fn(&Connection) -> Result<()>,
}

/// None yet: nobody has a store older than version 1.
pub const STEPS: &[Step] = &[];

pub fn path(folder: &Path) -> PathBuf {
    folder.join(FILE)
}

/// Makes the folder and the store in it, unless they are there.
pub fn make_if_missing(folder: &Path) -> StoreResult<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .recursive(true)
        .create(folder)
        .map_err(io("making the store's folder"))?;
    let path = path(folder);
    if !is_made(&path)? {
        let _alone = lock::only_maker(folder)?;
        // Another process may have made it while this one waited.
        if !is_made(&path)? {
            make(&path).map_err(|error| error.during("making the store"))?;
        }
    }
    Ok(())
}

/// Whether there is a store, of whatever version. A process that was killed while it
/// made one leaves an empty database.
fn is_made(path: &Path) -> StoreResult<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let look = || -> Result<bool> {
        let reader = read(path)?;
        // At one moment, or a store that is made between the two reads would look like
        // a database with tables and no mark of ours.
        let (application, tables): (i32, i64) = at_one_moment(&reader.db, |db| {
            let application = db.query_row("PRAGMA application_id", [], |row| row.get(0))?;
            let count = "SELECT count(*) FROM sqlite_schema";
            Ok((application, db.query_row(count, [], |row| row.get(0))?))
        })?;
        match (application, tables) {
            (APPLICATION, _) => Ok(true),
            (0, 0) => Ok(false),
            _ => Err(StoreError::Corrupt("the file is another program's database").into()),
        }
    };
    look().map_err(|error| error.during("opening the store"))
}

fn make(path: &Path) -> Result<()> {
    // Made here, because SQLite would let others read it. It gives the files it puts
    // beside it the same permissions. One that is there is left closed: closing it
    // would end the locks SQLite has on it in this process.
    match private(OpenOptions::new().write(true).create_new(true)).open(path) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        made => drop(made.map_err(io("making the store"))?),
    }
    let db = write(path)?;
    db.execute_batch("PRAGMA journal_mode = WAL; BEGIN IMMEDIATE;")?;
    db.execute_batch(include_str!("schema.sql"))?;
    // SQLite's own source of randomness is the system's.
    db.execute(
        "INSERT INTO meta VALUES (lower(hex(randomblob(16))), 0, ?1, NULL)",
        [crate::counting::COUNTING],
    )?;
    db.pragma_update(None, "application_id", APPLICATION)?;
    db.pragma_update(None, "user_version", SCHEMA)?;
    db.execute_batch("COMMIT")?;
    Ok(())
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
    let (Some(folder), Some(name)) = (path.parent(), path.to_str()) else {
        return Err(opened.err().unwrap_or(UNREADABLE));
    };
    let alone = WriterLock::take(folder, WriterRole::Command);
    let log = folder.join(format!("{FILE}-wal"));
    if failure.code != rusqlite::ErrorCode::CannotOpen
        || matches!(alone, Err(StoreError::Busy(_)))
        || log.exists()
    {
        return Err(opened.err().unwrap_or(UNREADABLE));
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
    // The log of a large batch is not kept at its size.
    db.execute_batch(
        "PRAGMA synchronous = NORMAL; PRAGMA cache_size = -16000; \
         PRAGMA journal_size_limit = 16000000;",
    )?;
    Ok(db)
}

fn open(path: &std::ffi::OsStr, flags: OpenFlags) -> Result<Connection> {
    let db = Connection::open_with_flags(Path::new(path), flags)?;
    // Not for the writer's right to write, which is a lock of ours. SQLite takes
    // short ones of its own when a log is begun or put away.
    db.busy_timeout(Duration::from_secs(5))?;
    db.set_prepared_statement_cache_capacity(64);
    // Opening reads nothing, so a file that cannot be read would show only later.
    db.query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0))?;
    Ok(db)
}

pub fn version(db: &Connection) -> Result<u32> {
    let version = db
        .prepare_cached("PRAGMA user_version")?
        .query_row([], |row| row.get(0))?;
    Ok(version)
}

/// Refuses any version but this one's.
pub fn check_version(db: &Connection) -> Result<()> {
    match version(db)? {
        SCHEMA => Ok(()),
        found if found > SCHEMA => Err(newer(found)),
        // Whoever writes next brings it up to date.
        found => Err(StoreError::Failed {
            what: "reading a store of an older Pacer, which only a writer can update,",
            code: i32::try_from(found).ok(),
        }
        .into()),
    }
}

fn newer(found: u32) -> Error {
    let supported = SCHEMA;
    StoreError::NewerSchema { found, supported }.into()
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
    let found = version(db)?;
    if found == SCHEMA {
        return Ok(());
    }
    if found > SCHEMA {
        return Err(newer(found));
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
