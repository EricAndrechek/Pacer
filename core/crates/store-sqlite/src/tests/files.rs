//! The file itself: making it, opening it, and what is wrong with one.

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Barrier;

use pacer_domain::{SourceId, UtcMs, Zone};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{
    Batch, Checkpoint, Cursor, Dim, Filter, Grain, Ledger, Rederive, Revision, Store, StoreError,
    UsageQuery, Views, WriterRole,
};
use rusqlite::Connection;

use super::agreement::agree;
use super::dice::Dice;
use crate::SqliteStore;
use crate::counting::PACER;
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

/// Puts everything into the one file, as SQLite does now and then.
fn empty_the_log(folder: &Folder) {
    let left = "PRAGMA wal_checkpoint(TRUNCATE)";
    let busy: i64 = connect(folder)
        .query_row(left, [], |row| row.get(0))
        .unwrap();
    assert_eq!(busy, 0);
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

/// Whatever a process that was killed left of a store it had begun.
#[test]
fn a_store_that_was_only_begun_is_made_again() {
    let folder = Folder::new();
    let path = file::path(folder.path());
    for end in ["", "-journal", "-wal", "-shm"] {
        std::fs::write(folder.path().join(format!("new.sqlite{end}")), "left over").unwrap();
    }
    File::create(&path).unwrap(); // an empty one is none
    let mut whole = Vec::new();
    file::make_if_missing_and(folder.path(), &mut || {
        whole.push(path.metadata().unwrap().len() > 0);
    })
    .unwrap();
    // It is there all at once, with the last step.
    assert_eq!(whole.iter().position(|whole| *whole), Some(whole.len() - 1));
    let store = SqliteStore::open(folder.path()).unwrap();
    assert_eq!(store.revision(), Ok(Revision(0)));
    let files = std::fs::read_dir(folder.path()).unwrap();
    let mut left = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    assert!(left.all(|name| !name.starts_with("new.sqlite")));
}

/// As doctor says to do with a damaged one. The log that stayed behind was played into the
/// new store, which then had the old checkpoints and none of the facts.
#[test]
fn a_store_in_the_place_of_one_that_was_moved_away_has_nothing_of_it() {
    let folder = Folder::new();
    let (store, _) = filled(&folder);
    let log = file::path(folder.path()).with_extension("sqlite-wal");
    let was = std::fs::read(&log).unwrap();
    assert!(!was.is_empty());
    let away = folder.path().join("moved");
    std::fs::rename(file::path(folder.path()), away).unwrap();

    let new = SqliteStore::open(folder.path()).unwrap();
    new.check().unwrap();
    agree(&new, &MemoryStore::default(), &mut Dice::seeded(1, 600));
    let left = folder.path().join("store.sqlite-wal.left");
    assert_eq!(std::fs::read(&left).unwrap(), was);

    // And once more: each of them can have facts that nothing else has.
    let (again, _) = filled(&folder);
    let is = std::fs::read(&log).unwrap();
    assert!(!is.is_empty() && is != was);
    let away = folder.path().join("moved too");
    std::fs::rename(file::path(folder.path()), away).unwrap();
    SqliteStore::open(folder.path()).unwrap();
    assert_eq!(std::fs::read(&left).unwrap(), was);
    let second = folder.path().join("store.sqlite-wal.left-2");
    assert_eq!(std::fs::read(second).unwrap(), is);
    drop((store, new, again));
}

/// What was open went on to be read, and what came was written into the other one under the
/// name of this one.
#[cfg(unix)]
#[test]
fn a_store_knows_when_another_lies_in_its_place() {
    let folder = Folder::new();
    let (store, _) = filled(&folder);
    let path = file::path(folder.path());
    let away = folder.path().join("moved");
    assert!(!store.is_gone());
    std::fs::rename(&path, &away).unwrap();
    assert!(store.is_gone());
    assert!(store.writer(WriterRole::Daemon).is_err());
    assert!(!path.exists());
    std::fs::rename(&away, &path).unwrap();
    assert!(!store.is_gone());
    assert!(store.writer(WriterRole::Daemon).is_ok());

    // A copy that is put back is another file and the same store, so what comes is its own.
    empty_the_log(&folder);
    std::fs::copy(&path, &away).unwrap();
    std::fs::rename(&away, &path).unwrap();
    assert!(store.is_gone());
    assert!(store.writer(WriterRole::Daemon).is_ok());

    std::fs::rename(&path, &away).unwrap();
    let new = SqliteStore::open(folder.path()).unwrap();
    assert!(store.is_gone() && !new.is_gone());
    let refused = store.writer(WriterRole::Daemon).err().unwrap().to_string();
    assert!(refused.starts_with("writing to the store, as another one lies there now,"));
    assert!(new.writer(WriterRole::Daemon).is_ok());

    std::fs::remove_dir_all(folder.path()).unwrap();
    assert!(store.is_gone() && new.is_gone());
    assert!(new.writer(WriterRole::Daemon).is_err());
    assert!(!folder.path().exists());
}

/// For a reader that must not make one: the replay, given a folder.
#[test]
fn only_a_whole_store_is_one() {
    let folder = Folder::new();
    let path = file::path(folder.path());
    assert!(!SqliteStore::is_whole_in(folder.path()));
    File::create(&path).unwrap();
    assert!(!SqliteStore::is_whole_in(folder.path()));
    std::fs::write(&path, "SQLite format 3\0 and then nothing").unwrap();
    assert!(!SqliteStore::is_whole_in(folder.path()));
    // Another program's database.
    std::fs::remove_file(&path).unwrap();
    let other = Connection::open(&path).unwrap();
    other
        .execute_batch("CREATE TABLE notes (text TEXT)")
        .unwrap();
    drop(other);
    assert!(!SqliteStore::is_whole_in(folder.path()));
    std::fs::remove_file(&path).unwrap();
    drop(SqliteStore::open(folder.path()).unwrap());
    assert!(SqliteStore::is_whole_in(folder.path()));
}

#[test]
fn a_disk_with_room_is_not_full() {
    let folder = Folder::new();
    assert!(!file::has_no_room(folder.path()));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    assert!(!file::has_no_room(&folder.path().join("none")));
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
    let set = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let allow = |folder: &Folder, of_folder, of_files| {
        set(folder.path(), 0o700);
        for file in std::fs::read_dir(folder.path()).unwrap() {
            set(&file.unwrap().path(), of_files);
        }
        set(folder.path(), of_folder);
    };
    let (closed, usage) = (Folder::new(), Dice::new(vec![]).usage_query());
    let (store, memory) = filled(&closed);
    // A copy of one in use, whose last batches are still in the log.
    let in_use = Folder::new();
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    let mut right = memory.writer(WriterRole::Command).unwrap();
    for ledger in [&mut ledger, &mut right] {
        ledger
            .apply(Dice::seeded(99, 600).batch(10), &RULES)
            .unwrap();
    }
    copy(&closed, &in_use);
    let without_shared = Folder::new();
    copy(&closed, &without_shared);
    drop((ledger, right));
    drop(store);
    empty_the_log(&closed);
    for end in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(closed.path().join(format!("store.sqlite{end}")));
    }

    let right = memory.usage(&usage).unwrap();
    let ask = |folder: &Folder| {
        let store = SqliteStore::open(folder.path())?;
        match store.writer(WriterRole::Command).err() {
            Some(refused) => says_nothing_private(&refused, folder),
            None => assert!(folder.path().join("store.sqlite-wal").exists()),
        }
        store.usage(&usage)
    };
    for folder in [&closed, &in_use] {
        for of_files in [0o400, 0o600] {
            allow(folder, 0o500, of_files);
            if File::create(folder.path().join("x")).is_ok() {
                return; // root may write everywhere
            }
            assert_eq!(ask(folder), Ok(right.clone()), "{of_files:o}");
        }
    }
    // Without SQLite's shared file nobody can tell what in the log counts. It must not
    // answer as if the log were not there.
    let folder = without_shared;
    std::fs::remove_file(folder.path().join("store.sqlite-shm")).unwrap();
    allow(&folder, 0o500, 0o400);
    let refused = ask(&folder).unwrap_err();
    assert!(refused.to_string().contains("not closed"), "{refused}");
    for folder in [&folder, &closed, &in_use] {
        allow(folder, 0o700, 0o600);
        assert_eq!(ask(folder), Ok(right.clone()));
    }
}

fn copy(from: &Folder, to: &Folder) {
    for file in std::fs::read_dir(from.path()).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), to.path().join(file.file_name())).unwrap();
    }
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
        empty_the_log(&folder);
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

/// The first trial versions made stores whose facts lack what can no longer be known.
#[test]
fn a_store_of_a_trial_version_is_refused_and_left_as_it_is() {
    let folder = Folder::new();
    let (store, _) = filled(&folder);
    let db = connect(&folder);
    db.pragma_update(None, "user_version", 1).unwrap();
    let trial = Some(StoreError::TrialSchema { found: 1 });
    assert_eq!(store.revision().err(), trial);
    assert_eq!(store.writer(WriterRole::Daemon).err(), trial);
    assert_eq!(SqliteStore::open(folder.path()).err(), trial);
    assert_eq!(file::version(&db).unwrap(), 1);
}

/// An invented older version, which kept the time of a setting in seconds.
#[test]
fn a_writer_brings_an_older_store_up_to_date() {
    const OLDER: u32 = SCHEMA - 1;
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
    older.pragma_update(None, "user_version", OLDER).unwrap();

    // A step that fails leaves the store as it was, and so does a missing one.
    for steps in [
        &[Step {
            from: OLDER,
            run: fail_half_way,
        }][..],
        &[],
    ] {
        assert!(file::bring_up_to_date(&older, steps).is_err());
        assert_eq!(file::version(&older).unwrap(), OLDER);
    }
    file::bring_up_to_date(
        &older,
        &[Step {
            from: OLDER,
            run: to_milliseconds,
        }],
    )
    .unwrap();
    assert_eq!(file::version(&older).unwrap(), SCHEMA);
    agree(&store, &memory, &mut Dice::seeded(1, 800));
}

/// What the steps of `file.rs` made, undone. Sums of version 4 had one cost in them.
const BACK_TO_4: &str = "DROP TABLE usage; DROP TABLE reprice; \
     CREATE TABLE usage ( \
         slot INTEGER NOT NULL, work INTEGER NOT NULL, account INTEGER NOT NULL, \
         id INTEGER NOT NULL UNIQUE, items INTEGER NOT NULL, first INTEGER NOT NULL, \
         last INTEGER NOT NULL, requests INTEGER NOT NULL, cost INTEGER NOT NULL, \
         unpriced INTEGER NOT NULL, tokens BLOB NOT NULL, PRIMARY KEY (slot, work, account) \
     ) STRICT, WITHOUT ROWID; \
     CREATE INDEX usage_work ON usage (work); \
     CREATE TABLE reprice ( \
         used INTEGER PRIMARY KEY, upto INTEGER, cost INTEGER NOT NULL, \
         unpriced INTEGER NOT NULL \
     ) STRICT; \
     INSERT INTO usage VALUES (1, 1, 0, 1, 1, 900000, 900000, 1, 45, 0, x'00'); \
     PRAGMA user_version = 4;";
const BACK_TO_3: &str = "DROP INDEX reading_at; DROP INDEX reading_resets; DROP TABLE limit_model; \
     ALTER TABLE reading DROP COLUMN dated; \
     CREATE INDEX reading_open ON reading (at) WHERE open; PRAGMA user_version = 3;";
const BACK_TO_2: &str = "DROP TABLE gap; PRAGMA user_version = 2;";

/// Every column and every index there is.
fn layout(db: &Connection) -> Vec<String> {
    let sql = "SELECT about.name || ' ' || part.name || ' ' || part.type || part.\"notnull\" \
                   || part.pk \
               FROM sqlite_schema AS about, pragma_table_info(about.name) AS part \
               UNION ALL SELECT name FROM sqlite_schema WHERE type = 'index' ORDER BY 1";
    let mut all = db.prepare(sql).unwrap();
    let all = all.query_map([], |row| row.get(0)).unwrap();
    all.map(|one| one.unwrap()).collect()
}

/// What the trials before the first release made.
#[test]
fn a_store_of_version_2_goes_through_every_step() {
    let folder = Folder::new();
    let (store, _) = filled(&folder);
    let db = connect(&folder);
    let facts = || store.records_after(Cursor::default(), usize::MAX).unwrap();
    let (made_now, before) = (layout(&db), facts());
    let checkpoint = |source: &str| Checkpoint {
        source: SourceId::new(source),
        item: "a".into(),
        state: Some(vec![1]),
    };
    let batch = Batch {
        checkpoints: vec![checkpoint("transcript"), checkpoint("other")],
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    ledger.apply(batch, &RULES).unwrap();
    drop(ledger);
    for step in [BACK_TO_4, BACK_TO_3, BACK_TO_2] {
        db.execute_batch(step).unwrap();
    }
    assert!(store.gaps().is_err());

    drop(store.writer(WriterRole::Daemon).unwrap());
    assert_eq!(file::version(&db).unwrap(), SCHEMA);
    assert_eq!(layout(&db), made_now);
    assert_eq!(store.gaps().unwrap().value, []);
    assert_eq!(facts(), before);
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    ledger.rederive(&RULES, 1_000).unwrap();
    // What was read is read again, as only that can tell what was not understood in it.
    let left = |source| ledger.checkpoints(&SourceId::new(source), None).unwrap();
    assert_eq!(left("transcript"), []);
    assert!(left("other").contains(&checkpoint("other")));
    ledger
        .apply(Dice::seeded(3, 600).batch(10), &RULES)
        .unwrap();
}

#[test]
fn a_store_of_version_3_goes_on() {
    let folder = Folder::new();
    let (store, _) = filled(&folder);
    let db = connect(&folder);
    let limits = || store.latest_limits(None, UtcMs(i64::MAX));
    let (made_now, before) = (layout(&db), limits().unwrap());
    db.execute_batch(BACK_TO_4).unwrap();
    db.execute_batch(BACK_TO_3).unwrap();
    assert!(limits().is_err());

    drop(store.writer(WriterRole::Daemon).unwrap());
    assert_eq!(file::version(&db).unwrap(), SCHEMA);
    assert_eq!(layout(&db), made_now);
    assert_eq!(limits().unwrap(), before);
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    ledger.rederive(&RULES, 1_000).unwrap();
    ledger.clock_says(UtcMs(0), &RULES).unwrap();
    ledger
        .apply(Dice::seeded(3, 600).batch(10), &RULES)
        .unwrap();
}

/// Its totals do not say what each kind of token cost, and are made again.
#[test]
fn the_totals_of_a_store_of_version_4_are_counted_again() {
    let folder = Folder::new();
    let (store, memory) = filled(&folder);
    let db = connect(&folder);
    let made_now = layout(&db);
    db.execute_batch(BACK_TO_4).unwrap();

    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    assert_eq!(file::version(&db).unwrap(), SCHEMA);
    assert_eq!(layout(&db), made_now);
    let everything = UsageQuery {
        filter: Filter::default(),
        span: None,
        grain: Grain::Day,
        zone: Zone::utc(),
        by: vec![Dim::Model, Dim::Project],
        ..UsageQuery::default()
    };
    // Not that nothing was ever used.
    assert!(store.usage(&everything).is_err());
    assert_eq!(ledger.rederive(&RULES, 1), Ok(Rederive::Done));
    drop(ledger);
    let of = |views: &dyn Views| views.usage(&everything).unwrap().value;
    assert!(of(&store).iter().any(|row| row.usage.cost.output.0 > 0));
    assert_eq!(of(&store), of(&memory));
}

/// A daemon that still runs after an update, and a command of the new version.
#[test]
fn an_older_pacer_leaves_the_totals_of_a_newer_one_alone() {
    let folder = Folder::new();
    let (store, memory) = filled(&folder);
    let counted_by = |by: i64| {
        let db = connect(&folder);
        db.execute("UPDATE meta SET counted_by = ?1", [by]).unwrap();
    };
    let dearer = FlatRules {
        nano_per_token: 5,
        ..RULES
    };
    let batch = |seed| Dice::seeded(seed, 600).batch(10);
    let refused = |rules| {
        let before = store.revision();
        let mut ledger = store.writer(WriterRole::Daemon).unwrap();
        assert_eq!(
            ledger.rederive(rules, 1_000),
            Err(StoreError::CountedByNewer)
        );
        assert_eq!(
            ledger.apply(batch(50), rules),
            Err(StoreError::RulesChanged)
        );
        assert_eq!(store.revision(), before);
    };
    counted_by(PACER + 1);
    refused(&dearer);
    agree_while_held(&store, &memory); // it still answers

    // With the same rules it does not matter who writes.
    for mut ledger in [
        store.writer(WriterRole::Daemon).unwrap(),
        memory.writer(WriterRole::Daemon).unwrap(),
    ] {
        assert_eq!(ledger.rederive(&RULES, 1_000), Ok(Rederive::Done));
        ledger.apply(batch(50), &RULES).unwrap();
    }

    // Nor does the way of counting go back.
    let db = connect(&folder);
    db.execute("UPDATE meta SET counting = counting + 1", [])
        .unwrap();
    refused(&RULES);

    // The newer one, or the next, counts by its own rules. That is remembered from the first
    // step on, as an older one that came before the last would undo it.
    let remembered = || {
        let sql = "SELECT counted_by FROM meta";
        let now: i64 = db.query_row(sql, [], |row| row.get(0)).unwrap();
        assert_eq!(now, PACER);
    };
    for by in [PACER, PACER - 1] {
        counted_by(by);
        let mut ledger = store.writer(WriterRole::Daemon).unwrap();
        ledger.rederive(&dearer, 1).unwrap();
        drop(ledger);
        remembered();
        for mut ledger in [
            store.writer(WriterRole::Daemon).unwrap(),
            memory.writer(WriterRole::Daemon).unwrap(),
        ] {
            while ledger.rederive(&dearer, 1_000).unwrap() == Rederive::More {}
        }
        remembered();
        let all = Dice::new(vec![]).usage_query();
        let (found, right) = (store.usage(&all).unwrap(), memory.usage(&all).unwrap());
        assert_eq!(found.value, right.value);
        db.execute("UPDATE meta SET counting = 0", []).unwrap();
    }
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
        let refused = ledger.apply(many(0), &RULES).unwrap_err();
        assert_eq!(refused, StoreError::Full);
        assert_eq!(store.revision().unwrap(), before);
    }
    agree_while_held(&store, &memory);
    // It goes on when there is room.
    drop(ledger);
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    let mut right = memory.writer(WriterRole::Command).unwrap();
    let told = [ledger.apply(many(0), &RULES)];
    super::told_alike(&told, &[right.apply(many(0), &RULES)]);
    drop((ledger, right));
    agree(&store, &memory, &mut Dice::seeded(2, 800));
}

/// What a fill leaves. The last batch is a small one, as it is when files are read to
/// their end.
#[test]
fn a_fill_leaves_no_long_log() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    let log = folder.path().join("store.sqlite-wal");
    let size = || log.metadata().map_or(0, |log| log.len());
    let some = |n: i64, size: i64| Batch {
        facts: (0..size)
            .map(|i| super::dice::request_named(UtcMs(i), format!("{n}-{i}")).into())
            .collect(),
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    for n in 0..40 {
        ledger.apply(some(n, 600), &RULES).unwrap();
    }
    assert!(size() > 4_000_000, "{}", size()); // or this tests nothing
    ledger.apply(some(40, 1), &RULES).unwrap();
    assert!(size() < 200_000, "{}", size());
    ledger.apply(some(41, 600), &RULES).unwrap();
    drop(ledger);
    assert_eq!(size(), 0);
}

/// A daemon's commits change the same dozen pages each time. Each page in the log is written
/// into the store once, however often it changed there, so the log is emptied only once it
/// holds 4,000 pages, and grows by a few for each commit.
#[test]
fn what_a_daemon_takes_in_waits_in_the_log() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    let log = folder.path().join("store.sqlite-wal");
    // A page of 4 kB and what SQLite writes before it, after a header of 32 bytes.
    let pages = || {
        log.metadata()
            .map_or(0, |log| log.len().saturating_sub(32) / 4120)
    };
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let mut n = 0;
    let mut take_in = |ledger: &mut Box<dyn Ledger + '_>| {
        let request = super::dice::request_named(UtcMs(n), format!("r{n}"));
        n += 1;
        let batch = Batch {
            facts: vec![request.into()],
            ..Batch::default()
        };
        ledger.apply(batch, &RULES).unwrap();
    };
    for _ in 0..100 {
        take_in(&mut ledger);
    }
    assert!((100..=1_500).contains(&pages()), "{}", pages());
    // Past SQLite's 1,000 pages the log is still there, and at 4,000 it starts again.
    for _ in 0..2_000 {
        if pages() >= 3_900 {
            break;
        }
        take_in(&mut ledger);
    }
    assert!(pages() >= 3_900, "{}", pages());
    for _ in 0..200 {
        take_in(&mut ledger);
    }
    assert!(pages() < 4_100, "{}", pages());
}

/// A writer remembers the numbers of what it stored. Those of a batch that was taken
/// back mean nothing, or soon something else.
#[test]
fn a_batch_that_failed_is_forgotten() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    let memory = MemoryStore::default();
    let lock = crate::lock::WriterLock::take(folder.path(), WriterRole::Command).unwrap();
    let db = connect(&folder);
    db.execute_batch(
        "CREATE TEMP TRIGGER refuse BEFORE INSERT ON main.request WHEN new.at = 13 \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .unwrap();
    let mut ledger = crate::ledger::SqliteLedger::new(db, lock);
    let mut right = memory.writer(WriterRole::Command).unwrap();
    for seed in 0..6 {
        let batch = Dice::seeded(seed, 1_000).batch(12);
        let mut refused = Dice::seeded(seed + 1, 1_000).batch(12);
        let last = super::dice::request_named(UtcMs(13), "refused".to_owned());
        refused.facts.push(last.into());
        assert!(ledger.apply(refused, &RULES).is_err());
        let told = [ledger.apply(batch.clone(), &RULES)];
        super::told_alike(&told, &[right.apply(batch, &RULES)]);
    }
    drop((ledger, right));
    agree(&store, &memory, &mut Dice::seeded(3, 800));
}

fn agree_while_held(store: &SqliteStore, memory: &MemoryStore) {
    for seed in 0..20 {
        let query = Dice::seeded(seed, 60).usage_query();
        assert_eq!(store.usage(&query), memory.usage(&query));
    }
}
