//! What the store costs, counted, for the tests that hold Pacer to it (`core/docs/cost.md`).
//!
//! Counts only: SQLite's own counters say the same on any computer under any load, as a time
//! never does.
//!
//! - [`Meter`]: every statement run on one store by this process, on any thread and any
//!   connection, and what each took.
//! - [`COUNTS_TO`]: the same of another process, such as `pacer` started by a test, in a file.
//! - [`plan`]: how SQLite would run a statement, and [`scanned`] what it would read whole.
//! - [`log_frames`] and [`empty_log`]: how many pages were written.
//!
//! Only with the feature `testing`, which programs that people get are built without.

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use rusqlite::trace::{StmtRef, TraceEvent, TraceEventCodes};
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, StatementStatus, params_from_iter};

/// Names a file to which a process adds a line for every statement it ran on a store: for a
/// test that starts `pacer`, built for tests. A line is the name of the thread, the four
/// numbers of a [`Run`] and the statement, apart by tabs.
pub const COUNTS_TO: &str = "PACER_TEST_STORE_COUNTS";

/// What one statement did, or several together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Run {
    /// SQLite's steps (`SQLITE_STMTSTATUS_VM_STEP`): a few for each row it looked at, so
    /// they grow with what a statement reads, whatever it gives.
    pub steps: u64,
    /// The rows it went past in a table or an index that it read from one end
    /// (`SQLITE_STMTSTATUS_FULLSCAN_STEP`). A history read whole grows with the history.
    pub scanned: u64,
    /// The rows it gave.
    pub rows: u64,
    /// How often it sorted what it found.
    pub sorts: u64,
}

impl Run {
    fn add(&mut self, other: &Self) {
        self.steps += other.steps;
        self.scanned += other.scanned;
        self.rows += other.rows;
        self.sorts += other.sorts;
    }
}

/// Of every statement that was run, and of each.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// How many times any statement ran.
    pub statements: u64,
    pub all: Run,
    /// By what the statement says, with how many times it ran.
    pub each: BTreeMap<String, (u64, Run)>,
}

impl Counts {
    fn add(&mut self, sql: &str, run: &Run) {
        self.statements += 1;
        self.all.add(run);
        let (times, all) = self.each.entry(sql.to_owned()).or_default();
        *times += 1;
        all.add(run);
    }

    /// Those that took the most steps, a line each, for a test that fails to say why.
    pub fn dearest(&self, most: usize) -> String {
        let mut each: Vec<_> = self.each.iter().collect();
        each.sort_by_key(|(_, (_, run))| std::cmp::Reverse(run.steps));
        let lines = each.iter().take(most).map(|(sql, (times, run))| {
            let sql: String = sql.chars().take(160).collect();
            format!(
                "{times}× {} steps, {} scanned, {} rows: {sql}",
                run.steps, run.scanned, run.rows
            )
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// What another process wrote to its [`COUNTS_TO`] file from the byte `from` on, of the
    /// threads for which `of` says yes; and where that file ends now, for the next time.
    pub fn read(file: &Path, from: u64, of: impl Fn(&str) -> bool) -> std::io::Result<(Self, u64)> {
        let mut text = String::new();
        let mut opened = match File::open(file) {
            Ok(opened) => opened,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok((Self::default(), 0)),
            Err(error) => return Err(error),
        };
        opened.seek(SeekFrom::Start(from))?;
        opened.read_to_string(&mut text)?;
        // A line that is being written is counted the next time.
        let whole = text.rfind('\n').map_or(0, |end| end + 1);
        let mut counts = Self::default();
        for line in text[..whole].lines() {
            let mut parts = line.splitn(6, '\t');
            let thread = parts.next().unwrap_or_default();
            let mut number = || parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
            let run = Run {
                steps: number(),
                scanned: number(),
                rows: number(),
                sorts: number(),
            };
            let sql = parts.next().unwrap_or_default();
            if of(thread) {
                counts.add(sql, &run);
            }
        }
        Ok((counts, from + u64::try_from(whole).unwrap_or(u64::MAX)))
    }
}

/// Counts what is done to the store in a folder, from when it is made until it is dropped.
/// Only connections opened after it are counted: make it before the store is opened.
pub struct Meter {
    folder: PathBuf,
    counts: Arc<Mutex<Counts>>,
}

/// The folders that are counted, and where.
static METERED: Mutex<Vec<(PathBuf, Arc<Mutex<Counts>>)>> = Mutex::new(Vec::new());

impl Meter {
    pub fn on(folder: &Path) -> Self {
        let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
        let counts = Arc::new(Mutex::new(Counts::default()));
        locked(&METERED).push((folder.clone(), counts.clone()));
        Self { folder, counts }
    }

    /// What was counted since it began or since the last time, which is then forgotten.
    pub fn take(&self) -> Counts {
        std::mem::take(&mut *locked(&self.counts))
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        locked(&METERED).retain(|(folder, _)| *folder != self.folder);
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

enum Sink {
    Here(Arc<Mutex<Counts>>),
    File(&'static Mutex<File>),
}

impl Sink {
    fn add(&self, sql: &str, run: &Run) {
        match self {
            Self::Here(counts) => locked(counts).add(sql, run),
            Self::File(file) => {
                let thread = std::thread::current();
                let sql = sql.split_whitespace().collect::<Vec<_>>().join(" ");
                let Run {
                    steps,
                    scanned,
                    rows,
                    sorts,
                } = run;
                let line = format!(
                    "{}\t{steps}\t{scanned}\t{rows}\t{sorts}\t{sql}\n",
                    thread.name().unwrap_or("-")
                );
                // One write for each line, so that the lines of two threads stay whole.
                let _ = locked(file).write_all(line.as_bytes());
            }
        }
    }
}

/// The file of [`COUNTS_TO`], when this process was given one.
fn file() -> Option<&'static Mutex<File>> {
    static FILE: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    let file = FILE.get_or_init(|| {
        let path = std::env::var_os(COUNTS_TO).filter(|path| !path.is_empty())?;
        let file = OpenOptions::new().create(true).append(true).open(path);
        file.ok().map(Mutex::new)
    });
    file.as_ref()
}

/// The store's file that `path` opens: a URI for one that is opened as it lies.
fn store_folder(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    let file = match text.strip_prefix("file:") {
        Some(uri) => {
            let file = uri.split('?').next().unwrap_or(uri);
            PathBuf::from(
                file.replace("%3f", "?")
                    .replace("%23", "#")
                    .replace("%25", "%"),
            )
        }
        None => path.to_owned(),
    };
    let folder = file.parent()?;
    Some(folder.canonicalize().unwrap_or_else(|_| folder.to_owned()))
}

fn sink(path: &Path) -> Option<Sink> {
    if let Some(file) = file() {
        return Some(Sink::File(file));
    }
    let folder = store_folder(path)?;
    let metered = locked(&METERED);
    let (_, counts) = metered.iter().find(|(there, _)| *there == folder)?;
    Some(Sink::Here(counts.clone()))
}

/// Where a run began: SQLite's counters of a statement go on from one run to the next.
#[derive(Clone, Copy)]
struct Began {
    steps: i32,
    scanned: i32,
    sorts: i32,
    rows: u64,
}

fn began(statement: &StmtRef<'_>) -> Began {
    Began {
        steps: statement.get_status(StatementStatus::VmStep),
        scanned: statement.get_status(StatementStatus::FullscanStep),
        sorts: statement.get_status(StatementStatus::Sort),
        rows: 0,
    }
}

/// Counters that went past `i32::MAX` once still give the difference.
fn since(then: i32, now: i32) -> u64 {
    u64::from(now.cast_unsigned().wrapping_sub(then.cast_unsigned()))
}

/// Every connection of the store is opened through here (`file.rs`). It is counted where
/// the process was given a [`COUNTS_TO`] file, or a [`Meter`] is on its folder.
pub(crate) fn watched(mut db: Connection, path: &Path) -> Connection {
    let Some(sink) = sink(path) else {
        return db;
    };
    // A statement can run while another one does, as when rows are read one at a time.
    let mut running: HashMap<String, Vec<Began>> = HashMap::new();
    let events = TraceEventCodes::SQLITE_TRACE_STMT
        | TraceEventCodes::SQLITE_TRACE_ROW
        | TraceEventCodes::SQLITE_TRACE_PROFILE;
    let traced = db.trace_v2(
        events,
        Some(move |event: TraceEvent<'_>| match event {
            // What a trigger begins says so in a comment, and is part of its statement.
            TraceEvent::Stmt(statement, text) if !text.starts_with("--") => {
                let sql = statement.sql().into_owned();
                running.entry(sql).or_default().push(began(&statement));
            }
            TraceEvent::Row(statement) => {
                let sql = statement.sql();
                if let Some(run) = running.get_mut(&*sql).and_then(|runs| runs.last_mut()) {
                    run.rows += 1;
                }
            }
            TraceEvent::Profile(statement, _) => {
                let sql = statement.sql();
                let Some(then) = running.get_mut(&*sql).and_then(Vec::pop) else {
                    return;
                };
                let now = began(&statement);
                sink.add(
                    &sql,
                    &Run {
                        steps: since(then.steps, now.steps),
                        scanned: since(then.scanned, now.scanned),
                        rows: then.rows,
                        sorts: since(then.sorts, now.sorts),
                    },
                );
            }
            _ => {}
        }),
    );
    // Without a trace nothing is counted, and a test that expects counts says so.
    let _ = traced;
    db
}

/// How SQLite would run `sql` on the store in `folder`: what each line of `EXPLAIN QUERY PLAN`
/// says. Nothing for a statement that reads no rows, as `BEGIN`, a `PRAGMA` or one that makes
/// a table.
pub fn plan(folder: &Path, sql: &str) -> rusqlite::Result<Vec<String>> {
    let db =
        Connection::open_with_flags(crate::file::path(folder), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let said = sql.lines().map(str::trim);
    let said = said.filter(|line| !line.is_empty() && !line.starts_with("--"));
    let words = said.collect::<Vec<_>>().join(" ").to_ascii_uppercase();
    let has_none = [
        "BEGIN",
        "COMMIT",
        "END",
        "ROLLBACK",
        "PRAGMA",
        "SAVEPOINT",
        "RELEASE",
        "CREATE",
        "DROP",
        "ALTER",
        "ANALYZE",
        "VACUUM",
        "REINDEX",
    ];
    if has_none.iter().any(|word| words.starts_with(word)) {
        return Ok(vec![]);
    }
    let mut explain = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
    // The values do not change the plan: SQLite makes it before it has any.
    let values = std::iter::repeat_n(Value::Null, explain.parameter_count());
    let lines = explain.query_map(params_from_iter(values), |row| row.get::<_, String>(3))?;
    lines.collect()
}

/// The tables and indexes that a [`plan`] reads from one end, each with what it reads it by:
/// `("reading", "")`, `("reading", "USING INDEX reading_at")`.
pub fn scanned(plan: &[String]) -> Vec<(String, String)> {
    let scans = plan.iter().filter_map(|line| line.strip_prefix("SCAN "));
    let scans = scans.filter(|scan| !scan.starts_with("CONSTANT ROW"));
    scans
        .map(|scan| {
            let (table, by) = scan.split_once(' ').unwrap_or((scan, ""));
            (table.to_owned(), by.to_owned())
        })
        .collect()
}

/// The pages in the store's log, which is where SQLite writes each page that changed before it
/// is put into the store. After [`empty_log`], that is every page written since.
pub fn log_frames(folder: &Path) -> std::io::Result<u64> {
    let log = crate::file::path(folder).with_extension("sqlite-wal");
    let mut header = [0; 32];
    let mut file = match File::open(&log) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    if length < 32 {
        return Ok(0);
    }
    file.read_exact(&mut header)?;
    let page = u64::from(u32::from_be_bytes([
        header[8], header[9], header[10], header[11],
    ]));
    // Each page in the log has a header of 24 bytes, and the log one of 32.
    Ok((length - 32) / (page + 24))
}

/// Puts what is in the store's log into the store, and empties the log, so that
/// [`log_frames`] counts from here. Whether it could: not while somebody reads.
pub fn empty_log(folder: &Path) -> rusqlite::Result<bool> {
    let db = Connection::open(crate::file::path(folder))?;
    let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    Ok(busy == 0)
}
