//! The old store as a file: a Core Data database, where the entity `TokenSample` is the
//! table `ZTOKENSAMPLE` and its `sampledAt` the column `ZSAMPLEDAT`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_domain::UtcMs;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Params, Row};

use crate::error::{Error, Result};

/// Core Data counts seconds from 2001-01-01.
const EPOCH_MS: i64 = 978_307_200_000;

const PATIENCE: Duration = Duration::from_secs(10);

/// What is read of one entity.
pub struct Table {
    pub name: &'static str,
    /// What the app calls it, for people.
    pub entity: &'static str,
    /// Without one of these nothing is read at all.
    pub needed: &'static [&'static str],
    /// An older file can be without one of these. It is then as if the app had not known.
    pub more: &'static [&'static str],
}

pub const REQUESTS: Table = Table {
    name: "ZTOKENSAMPLE",
    entity: "TokenSample",
    needed: &[
        "ZSAMPLEDAT",
        "ZSESSIONID",
        "ZMODEL",
        "ZINPUTTOKENS",
        "ZOUTPUTTOKENS",
        "ZCACHEREADTOKENS",
        "ZCACHECREATION5MTOKENS",
        "ZCACHECREATION1HTOKENS",
    ],
    more: &[
        "ZDEDUPKEY",
        "ZTHINKINGTOKENS",
        "ZORIGINALPROJECTPATH",
        "ZCCVERSION",
        "ZSPEED",
        "ZINFERENCEGEO",
        "ZSOURCECOSTUSD",
        "ZACCOUNTID",
        "ZPROJECTPATH",
    ],
};
pub const WINDOWS: Table = Table {
    name: "ZRATELIMITSAMPLE",
    entity: "RateLimitSample",
    needed: &[],
    more: &[
        "ZSAMPLEDAT",
        "ZACCOUNTID",
        "ZSOURCE",
        "ZWINDOW",
        "ZUSEDPERCENTAGE",
        "ZRESETSAT",
    ],
};
pub const LIMITS: Table = Table {
    name: "ZUSAGELIMITSAMPLE",
    entity: "UsageLimitSample",
    needed: &[],
    more: &[
        "ZSAMPLEDAT",
        "ZACCOUNTID",
        "ZSOURCE",
        "ZKIND",
        "ZPERCENT",
        "ZRESETSAT",
        "ZMODELID",
        "ZMODELDISPLAYNAME",
        "ZSURFACE",
        "ZSEVERITY",
        "ZISACTIVE",
    ],
};
pub const EXTRA_USAGE: Table = Table {
    name: "ZEXTRAUSAGESAMPLE",
    entity: "ExtraUsageSample",
    needed: &[],
    more: &["ZSAMPLEDAT", "ZACCOUNTID", "ZSOURCE", "ZAMOUNTCENTS"],
};
pub const ARCHIVE: Table = Table {
    name: "ZACCOUNTUSAGEARCHIVE",
    entity: "AccountUsageArchive",
    needed: &[],
    more: &[
        "ZSAMPLEDAT",
        "ZACCOUNTID",
        "ZSOURCE",
        "ZKIND",
        "ZWINDOW",
        "ZUSEDPERCENTAGE",
        "ZRESETSAT",
        "ZLIMITKIND",
        "ZMODELID",
        "ZMODELDISPLAYNAME",
        "ZSURFACE",
        "ZSEVERITY",
        "ZISACTIVE",
        "ZAMOUNTCENTS",
    ],
};
pub const ACTIVATIONS: Table = Table {
    name: "ZACCOUNTACTIVATION",
    entity: "AccountActivation",
    needed: &[],
    more: &[
        "ZSTARTEDAT",
        "ZENDEDAT",
        "ZACCOUNTID",
        "ZROOTPATH",
        "ZSOURCE",
    ],
};
pub const ACCOUNTS: Table = Table {
    name: "ZACCOUNT",
    entity: "Account",
    needed: &[],
    more: &["ZID", "ZORGANIZATIONNAME"],
};
pub const PLANS: Table = Table {
    name: "ZZ002ACCOUNTPLANEVENT",
    entity: "AccountPlanEvent",
    needed: &[],
    more: &[
        "ZOBSERVEDAT",
        "ZACCOUNTID",
        "ZSUBSCRIPTIONTYPE",
        "ZRATELIMITTIER",
    ],
};
pub const FOLDERS: Table = Table {
    name: "ZPROJECTPATHPROBE",
    entity: "ProjectPathProbe",
    needed: &[],
    more: &["ZPROBEDAT", "ZPATH", "ZGITROOT", "ZORIGINURL"],
};
pub const DAYS: Table = Table {
    name: "ZDAILYAGGREGATE",
    entity: "DailyAggregate",
    needed: &[],
    more: &[
        "ZDATE",
        "ZMODEL",
        "ZINPUTTOKENS",
        "ZOUTPUTTOKENS",
        "ZCACHEREADTOKENS",
        "ZCACHECREATION5MTOKENS",
        "ZCACHECREATION1HTOKENS",
        "ZTOTALCOSTUSD",
    ],
};

const ALL: [&Table; 10] = [
    &REQUESTS,
    &WINDOWS,
    &LIMITS,
    &EXTRA_USAGE,
    &ARCHIVE,
    &ACTIVATIONS,
    &ACCOUNTS,
    &PLANS,
    &FOLDERS,
    &DAYS,
];

/// The Mac app's old store, open for reading. All that is read is of one moment, whatever
/// the app writes meanwhile.
pub struct OldStore {
    db: Connection,
    id: String,
    columns: BTreeMap<&'static str, BTreeSet<String>>,
}

impl OldStore {
    pub fn open(path: &Path) -> Result<Self> {
        let db = open(path)?;
        let id = db.query_row("SELECT Z_UUID FROM Z_METADATA", [], |row| row.get(0));
        let id = match id {
            // Every store of Core Data has it. So what has none is something else.
            Err(error)
                if error
                    .sqlite_error()
                    .is_none_or(|it| it.extended_code.get() == 1) =>
            {
                return Err(Error::NotTheApps);
            }
            id => id?,
        };
        let mut columns = BTreeMap::new();
        for table in ALL {
            let mut of = db.prepare("SELECT name FROM pragma_table_info(?1)")?;
            let of = of.query_map([table.name], |row| row.get::<_, String>(0))?;
            columns.insert(table.name, of.collect::<rusqlite::Result<BTreeSet<_>>>()?);
        }
        let old = Self { db, id, columns };
        if !old.has(&REQUESTS) {
            return Err(Error::NotTheApps);
        }
        for column in REQUESTS.needed {
            if !old.columns[REQUESTS.name].contains(*column) {
                return Err(Error::Lacks(column));
            }
        }
        Ok(old)
    }

    /// What Core Data calls this file. A copy has the same.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// What newer files have and this one does not, as the app calls it.
    pub fn lacks(&self) -> Vec<String> {
        let mut lacks = vec![];
        for table in ALL {
            if !self.has(table) {
                lacks.push(table.entity.to_owned());
                continue;
            }
            let columns = table.more.iter();
            let missing = columns.filter(|column| !self.columns[table.name].contains(**column));
            lacks.extend(missing.map(|column| {
                let column = column[1..].to_lowercase();
                format!("{}.{column}", table.entity)
            }));
        }
        lacks
    }

    pub(crate) fn has(&self, table: &Table) -> bool {
        self.columns
            .get(table.name)
            .is_some_and(|it| !it.is_empty())
    }

    pub(crate) fn can_say(&self, table: &Table, column: &str) -> bool {
        let columns = self.columns.get(table.name);
        columns.is_some_and(|columns| columns.contains(column))
    }

    /// The column, or nothing known where the file has none.
    pub(crate) fn column(&self, table: &Table, column: &str) -> String {
        if self.can_say(table, column) {
            column.to_owned()
        } else {
            "NULL".to_owned()
        }
    }

    /// All of them, separated by commas.
    pub(crate) fn columns(&self, table: &Table, columns: &[&str]) -> String {
        let columns = columns.iter().map(|column| self.column(table, column));
        columns.collect::<Vec<_>>().join(", ")
    }

    /// Until `each` says that it has enough.
    pub(crate) fn each(
        &self,
        sql: &str,
        params: impl Params,
        mut each: impl FnMut(&Row) -> Result<bool>,
    ) -> Result<()> {
        let mut statement = self.db.prepare(sql)?;
        let mut rows = statement.query(params)?;
        while let Some(row) = rows.next()? {
            if !each(row)? {
                break;
            }
        }
        Ok(())
    }
}

fn open(path: &Path) -> Result<Connection> {
    let what = "opening the old store";
    // Without its log the file is all there is, and the app is not running. Read like this,
    // SQLite makes no file beside it.
    let has_log = log(path).try_exists().unwrap_or(true);
    let name = path.to_str().ok_or(Error::Old { what, code: None })?;
    let name = name
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    let how = if has_log { "mode=ro" } else { "immutable=1" };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_URI;
    let opened = Connection::open_with_flags(format!("file:{name}?{how}"), flags).and_then(|db| {
        db.busy_timeout(PATIENCE)?;
        // Ended by dropping it: there is nothing to undo.
        db.execute_batch("PRAGMA query_only = 1; PRAGMA cache_size = -16000; BEGIN")?;
        db.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
        Ok(db)
    });
    opened.map_err(|error| {
        let code = error.sqlite_error().map(|error| error.extended_code.get());
        match code {
            Some(NOT_A_DATABASE) => Error::NotTheApps,
            code => Error::Old { what, code },
        }
    })
}

const NOT_A_DATABASE: i32 = 26;

fn log(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push("-wal");
    name.into()
}

// What a column holds, or nothing where it holds something else: the app wrote these, and a
// value in another form is no reason to lose the other rows.

pub fn text(row: &Row, column: usize) -> Result<Option<String>> {
    Ok(match row.get_ref(column)? {
        ValueRef::Text(text) => str::from_utf8(text).ok().map(str::to_owned),
        _ => None,
    })
}

pub fn filled(row: &Row, column: usize) -> Result<Option<String>> {
    Ok(text(row, column)?.filter(|text| !text.is_empty()))
}

pub fn int(row: &Row, column: usize) -> Result<Option<i64>> {
    Ok(match row.get_ref(column)? {
        ValueRef::Integer(number) => Some(number),
        _ => None,
    })
}

pub fn real(row: &Row, column: usize) -> Result<Option<f64>> {
    Ok(match row.get_ref(column)? {
        ValueRef::Integer(number) => Some(number as f64),
        ValueRef::Real(number) => Some(number),
        _ => None,
    })
}

pub fn time(row: &Row, column: usize) -> Result<Option<UtcMs>> {
    Ok(real(row, column)?.and_then(moment))
}

/// SQLite keeps a whole number of seconds as one. The app had read milliseconds.
fn moment(seconds: f64) -> Option<UtcMs> {
    // Beyond what any date is. `as` would make the largest number of it.
    let ms = (seconds * 1000.0).round();
    (ms.abs() < 1e15).then(|| UtcMs(ms as i64 + EPOCH_MS))
}

/// The same in SQL, for sums that this crate's own reading has no part in.
pub fn ms_of(column: &str) -> String {
    format!("(CAST(round({column} * 1000) AS INTEGER) + {EPOCH_MS})")
}

/// The other way, for a condition.
pub fn seconds(at: UtcMs) -> f64 {
    (at.0.saturating_sub(EPOCH_MS)) as f64 / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_come_out_to_the_millisecond() {
        for ms in [1_766_000_000_123, 1_766_000_000_000, 1_780_618_021_007] {
            assert_eq!(moment(seconds(UtcMs(ms))), Some(UtcMs(ms)));
        }
        assert_eq!(moment(0.0), Some(UtcMs(EPOCH_MS)));
        assert_eq!(moment(f64::NAN), None);
        assert_eq!(moment(f64::INFINITY), None);
        // The app's "since ever".
        assert!(moment(-63_114_076_800.0).unwrap().0 < 0);
    }
}
