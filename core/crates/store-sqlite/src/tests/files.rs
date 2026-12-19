//! The file itself: making it, opening it, and what is wrong with one.

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Barrier;

use pacer_domain::UtcMs;
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, Revision, Store, StoreError, Views, WriterRole};
use rusqlite::Connection;

use super::agreement::agree;
use super::dice::Dice;
use crate::SqliteStore;
use crate::error::Result;
use crate::file::{self, SCHEMA, Step};
use crate::testing::Folder;

const RULES: FlatRules = FlatRules {
    nano_per_token: 3,
    nano_per_token_b: 3,
    by_remote: true,
};

/// A store with something in it, and the same in memory.
fn filled(folder: &Folder) -> (SqliteStore, MemoryStore) {
    let store = SqliteStore::open(folder.path()).unwrap();
    let memory = MemoryStore::default();
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    let mut right = memory.writer(WriterRole::Command).unwrap();
    for n in 0..40 {
        let batch = Dice::seeded(n, 600).batch(10);
        right.apply(batch.clone(), &RULES).unwrap();
        ledger.apply(batch, &RULES).unwrap();
    }
    drop((ledger, right));
    (store, memory)
}

fn connect(folder: &Folder) -> Connection {
    file::write(&file::path(folder.path())).unwrap()
}

/// Found with eight commands started at once on a new folder: one in a hundred read
/// half of a store that another was making, and took it for someone else's database.
#[test]
fn many_can_open_a_new_store_at_once() {
    const OPENERS: usize = 8;
    for _ in 0..60 {
        let folder = Folder::new();
        let start = Barrier::new(OPENERS);
        let open = || {
            start.wait();
            SqliteStore::open(folder.path()).map(|store| store.id().clone())
        };
        let ids: Vec<_> = std::thread::scope(|threads| {
            let openers: Vec<_> = (0..OPENERS).map(|_| threads.spawn(open)).collect();
            let joined = openers.into_iter().map(|opener| opener.join());
            joined.map(|id| id.unwrap()).collect()
        });
        let first = ids[0].clone().unwrap();
        assert!(ids.iter().all(|id| *id == Ok(first.clone())), "{ids:?}");
    }
}

/// A process that was killed right after it made the file, or before its first commit.
#[test]
fn a_store_that_was_only_begun_is_made() {
    let folder = Folder::new();
    File::create(file::path(folder.path())).unwrap();
    assert_eq!(
        SqliteStore::open(folder.path()).unwrap().revision(),
        Ok(Revision(0))
    );
}

#[cfg(unix)]
#[test]
fn only_its_owner_can_read_it() {
    use std::os::unix::fs::PermissionsExt;
    let outer = Folder::new();
    let folder = outer.path().join("a/b");
    let store = SqliteStore::open(&folder).unwrap();
    let _ledger = store.writer(WriterRole::Daemon).unwrap();
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&folder), 0o700);
    let files = std::fs::read_dir(&folder).unwrap();
    let files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
    assert!(files.len() >= 5, "{files:?}"); // the store, its log and the locks
    for file in files {
        assert_eq!(mode(&file), 0o600, "{file:?}");
    }
}

/// A backup, or another user's: it answers, and says that it cannot be written.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_can_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let allow = |folder: &Folder, of_folder, of_files| {
        let set = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        set(folder.path(), 0o700);
        for file in std::fs::read_dir(folder.path()).unwrap() {
            set(&file.unwrap().path(), of_files);
        }
        set(folder.path(), of_folder);
    };
    let folder = Folder::new();
    let (store, memory) = filled(&folder);
    drop(store);
    allow(&folder, 0o500, 0o400);
    if File::create(folder.path().join("x")).is_ok() {
        return; // root may write everywhere
    }
    let answered = SqliteStore::open(folder.path()).map(|store| {
        let usage = Dice::new(vec![]).usage_query();
        let answers = store.usage(&usage) == memory.usage(&usage);
        (answers, store.writer(WriterRole::Command).err())
    });
    allow(&folder, 0o700, 0o600);
    let (answers, refused) = answered.unwrap();
    assert!(answers);
    let refused = refused.unwrap();
    assert!(
        matches!(refused, StoreError::Failed { code: Some(_), .. }),
        "{refused:?}"
    );
    says_nothing_private(&refused, &folder);
}

fn says_nothing_private(error: &StoreError, folder: &Folder) {
    let name = folder.path().file_name().unwrap().to_str().unwrap();
    let text = format!("{error} {error:?}");
    assert!(!text.contains(name) && !text.contains('/'), "{text}");
}

#[test]
fn damage_is_reported_and_nothing_is_deleted() {
    let damage = |at: u64, with: &[u8]| {
        let folder = Folder::new();
        drop(filled(&folder));
        let path = file::path(folder.path());
        let mut file = OpenOptions::new().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(at)).unwrap();
        file.write_all(with).unwrap();
        drop(file);
        let size = path.metadata().unwrap().len();
        let found = SqliteStore::open(folder.path()).and_then(|store| store.check());
        let error = found.unwrap_err();
        assert!(matches!(error, StoreError::Corrupt(_)), "{error:?}");
        says_nothing_private(&error, &folder);
        // It refuses to write into one it can see is damaged, and leaves the file.
        assert_eq!(path.metadata().unwrap().len(), size);
    };
    damage(0, b"no database at all");
    damage(20 * 4096, &[0xa5; 3 * 4096]);
    let other = Folder::new();
    let db = Connection::open(file::path(other.path())).unwrap();
    db.execute_batch("CREATE TABLE theirs (x)").unwrap();
    let refused = SqliteStore::open(other.path()).err().unwrap();
    assert_eq!(
        refused,
        StoreError::Corrupt("the file is another program's database")
    );
}

#[test]
fn a_newer_store_is_refused_and_says_so() {
    let folder = Folder::new();
    let (store, _) = filled(&folder);
    let newer = Some(StoreError::NewerSchema {
        found: SCHEMA + 1,
        supported: SCHEMA,
    });
    connect(&folder)
        .pragma_update(None, "user_version", SCHEMA + 1)
        .unwrap();
    // One that was open before, too: another process brought it up to date.
    assert_eq!(store.revision().err(), newer);
    assert_eq!(store.writer(WriterRole::Daemon).err(), newer);
    assert_eq!(SqliteStore::open(folder.path()).err(), newer);
    // Whoever refused does not keep the lock.
    connect(&folder)
        .pragma_update(None, "user_version", SCHEMA)
        .unwrap();
    drop(store.writer(WriterRole::Daemon).unwrap());
}

/// An invented version 0, which kept the time of a setting in seconds.
#[test]
fn only_a_writer_brings_an_older_store_up_to_date() {
    fn to_milliseconds(db: &Connection) -> Result<()> {
        db.execute_batch("UPDATE record SET at = at * 1000 WHERE kind = 'setting'")?;
        Ok(())
    }
    fn fail_half_way(db: &Connection) -> Result<()> {
        to_milliseconds(db)?;
        db.execute_batch("DROP TABLE request; SELECT * FROM nothing")?;
        Ok(())
    }
    let folder = Folder::new();
    let (store, memory) = filled(&folder);
    let older = connect(&folder);
    let to_seconds = "UPDATE record SET at = at / 1000 WHERE kind = 'setting'";
    older.execute_batch(to_seconds).unwrap();
    older.pragma_update(None, "user_version", 0).unwrap();

    let refused = store.revision().err().unwrap();
    assert!(refused.to_string().contains("older Pacer"), "{refused}");
    assert_eq!(SqliteStore::open(folder.path()).unwrap().id(), store.id());

    // A step that fails leaves the store as it was, and so does a missing one.
    for steps in [
        &[Step {
            from: 0,
            run: fail_half_way,
        }][..],
        &[],
    ] {
        assert!(file::bring_up_to_date(&older, steps).is_err());
        assert_eq!(file::version(&older).unwrap(), 0);
    }
    file::bring_up_to_date(
        &older,
        &[Step {
            from: 0,
            run: to_milliseconds,
        }],
    )
    .unwrap();
    assert_eq!(file::version(&older).unwrap(), SCHEMA);
    agree(&store, &memory, &mut Dice::seeded(1, 800));
}

/// What a disk that is full does in the middle of a batch.
#[test]
fn a_full_disk_stores_nothing_of_a_batch() {
    let folder = Folder::new();
    let (store, memory) = filled(&folder);
    let lock = crate::lock::WriterLock::take(folder.path(), WriterRole::Command).unwrap();
    let db = connect(&folder);
    let pages: i64 = db
        .query_row("PRAGMA page_count", [], |row| row.get(0))
        .unwrap();
    db.pragma_update(None, "max_page_count", pages + 3).unwrap();
    let mut ledger = crate::ledger::SqliteLedger::new(db, lock);
    let many = |from: i64| Batch {
        facts: (from..from + 2_000)
            .map(|n| super::dice::request_named(UtcMs(n), format!("more-{n}")).into())
            .collect(),
        ..Batch::default()
    };
    let before = store.revision().unwrap();
    for _ in 0..2 {
        let refused = pacer_ports::Ledger::apply(&mut ledger, many(0), &RULES).unwrap_err();
        assert_eq!(
            refused,
            StoreError::Failed {
                what: "storing a batch",
                code: Some(13)
            }
        );
        assert_eq!(store.revision().unwrap(), before);
    }
    agree_while_held(&store, &memory);
    // It goes on when there is room, with nothing half done in what it remembers.
    drop(ledger);
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    let mut right = memory.writer(WriterRole::Command).unwrap();
    assert_eq!(ledger.apply(many(0), &RULES), right.apply(many(0), &RULES));
    drop((ledger, right));
    agree(&store, &memory, &mut Dice::seeded(2, 800));
}

fn agree_while_held(store: &SqliteStore, memory: &MemoryStore) {
    for seed in 0..20 {
        let query = Dice::seeded(seed, 60).usage_query();
        assert_eq!(store.usage(&query), memory.usage(&query));
    }
}
